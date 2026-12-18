use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::time::{Duration, Instant};

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_region, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_subcompositor, wl_subsurface,
    wl_surface, wl_touch,
};
use wayland_client::{delegate_noop, Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::presentation_time::client::{wp_presentation, wp_presentation_feedback};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

use crate::fade;
use crate::gesture;
use crate::sheetmath::{self, joined, Rows};
use crate::touch::Contact;

pub const WIDTH: i32 = 480;
pub const HEIGHT: i32 = 480;
const STRIDE: i32 = WIDTH * 4;
const BUFFER_BYTES: usize = (STRIDE * HEIGHT) as usize;
const BUFFERS: usize = 2;
const SOLID_BYTES: usize = 4;
const SHEET_ROWS: i32 = HEIGHT + 1;
pub const SHEET_PAINTED: Rows = (0, HEIGHT as u32);
const SHEET_BYTES: usize = (STRIDE * SHEET_ROWS) as usize;
const SHEET_FRAME_TIMEOUT_NS: u64 = 100_000_000;
const CONFIGURE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    Frame,
    Presented(u64),
    Discarded,
    Callback(u64),
    Feedback { serial: u64, presented: bool },
    Released,
    SheetCallback(u64),
    SheetPresented { at: u64 },
    SheetDiscarded,
    Touch(Contact),
    Closed,
}

pub fn now_ns() -> u64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) };
    time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64
}

#[derive(Default)]
pub struct State {
    events: Vec<Event>,
    busy: [bool; BUFFERS],
    sheet_busy: [bool; BUFFERS],
    configure: Option<u32>,
    size: Option<(i32, i32)>,
    clock: Option<u32>,
    touch: Option<wl_touch::WlTouch>,
}

struct Window {
    viewport: Option<wp_viewport::WpViewport>,
    solid: bool,
    strip: bool,
    surface: wl_surface::WlSurface,
    xdg_surface: xdg_surface::XdgSurface,
    toplevel: xdg_toplevel::XdgToplevel,
}

pub(crate) struct Memory {
    address: *mut u8,
    size: usize,
}

impl Memory {
    fn buffer(&mut self, index: usize) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.address.add(index * BUFFER_BYTES), BUFFER_BYTES) }
    }

    fn sheet(&mut self, index: usize) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.address.add(index * SHEET_BYTES), SHEET_BYTES) }
    }

    pub(crate) fn bytes(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.address, self.size) }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        unsafe { libc::munmap(self.address.cast(), self.size) };
    }
}

struct Solid;

struct SheetBuffer(usize);

struct SheetSerial(u64);

struct Layer {
    surface: wl_surface::WlSurface,
    viewport: wp_viewport::WpViewport,
    subsurface: wl_subsurface::WlSubsurface,
}

struct Layers {
    scrim: Layer,
    sheet: Layer,
}

#[derive(Default)]
struct SheetBuffers {
    current: Option<usize>,
    attach: Option<usize>,
    stale: [Option<Rows>; BUFFERS],
    unflushed: Option<Rows>,
}

impl SheetBuffers {
    fn ready(&self) -> bool {
        self.current.is_some() || self.attach.is_some()
    }

    fn prepare(&mut self, dirty: Option<Rows>, busy: [bool; BUFFERS]) -> Option<(usize, Rows)> {
        self.unflushed = if self.ready() { joined(self.unflushed, dirty) } else { Some(SHEET_PAINTED) };
        let changed = self.unflushed?;
        let free = |index: usize| !busy[index] && Some(index) != self.current;
        let index = self.attach.filter(|index| free(*index)).or_else(|| (0..BUFFERS).find(|&index| free(index)))?;
        for stale in &mut self.stale {
            *stale = joined(*stale, Some(changed));
        }
        self.unflushed = None;
        self.attach = Some(index);
        Some((index, self.stale[index].take().unwrap_or(SHEET_PAINTED)))
    }

    fn commit(&mut self) -> Option<(usize, Rows)> {
        let index = self.attach.take()?;
        let damage = self.current.and_then(|shown| self.stale[shown]).unwrap_or(SHEET_PAINTED);
        self.current = Some(index);
        Some((index, damage))
    }
}

struct Drawer {
    subcompositor: wl_subcompositor::WlSubcompositor,
    buffers: Vec<wl_buffer::WlBuffer>,
    memory: Memory,
    scrim_buffers: Vec<wl_buffer::WlBuffer>,
    _scrim_memory: Memory,
    clear: wl_buffer::WlBuffer,
    _clear_memory: Memory,
    layers: Option<Layers>,
    sheet: SheetBuffers,
    scrim_level: Option<usize>,
    serial: u64,
    committed: Option<(gesture::Frame, bool)>,
    pending: Option<(u64, u64)>,
}

pub fn missing_for_control_centre(globals: &[String]) -> Option<&'static str> {
    ["wl_subcompositor", "wp_viewporter"].into_iter().find(|name| !globals.iter().any(|global| global == name))
}

fn build_drawer(
    shm: &wl_shm::WlShm,
    subcompositor: wl_subcompositor::WlSubcompositor,
    handle: &QueueHandle<State>,
) -> Result<Drawer, String> {
    let (fd, memory) = shared_memory(SHEET_BYTES * BUFFERS)?;
    let pool = shm.create_pool(fd.as_fd(), (SHEET_BYTES * BUFFERS) as i32, handle, ());
    let buffers = (0..BUFFERS)
        .map(|index| {
            pool.create_buffer(
                (index * SHEET_BYTES) as i32,
                WIDTH,
                SHEET_ROWS,
                STRIDE,
                wl_shm::Format::Argb8888,
                handle,
                SheetBuffer(index),
            )
        })
        .collect();
    pool.destroy();
    let (fd, mut scrim_memory) = shared_memory(SOLID_BYTES * sheetmath::SCRIM_LEVELS)?;
    for (level, bytes) in scrim_memory.bytes().as_chunks_mut::<SOLID_BYTES>().0.iter_mut().enumerate() {
        bytes.copy_from_slice(&[0, 0, 0, sheetmath::scrim_alpha(level)]);
    }
    let pool = shm.create_pool(fd.as_fd(), (SOLID_BYTES * sheetmath::SCRIM_LEVELS) as i32, handle, ());
    let scrim_buffers = (0..sheetmath::SCRIM_LEVELS)
        .map(|level| pool.create_buffer((level * SOLID_BYTES) as i32, 1, 1, SOLID_BYTES as i32, wl_shm::Format::Argb8888, handle, Solid))
        .collect();
    pool.destroy();
    let (fd, mut clear_memory) = shared_memory(SOLID_BYTES)?;
    clear_memory.bytes().fill(0);
    let pool = shm.create_pool(fd.as_fd(), SOLID_BYTES as i32, handle, ());
    let clear = pool.create_buffer(0, 1, 1, SOLID_BYTES as i32, wl_shm::Format::Argb8888, handle, Solid);
    pool.destroy();
    Ok(Drawer {
        subcompositor,
        buffers,
        memory,
        scrim_buffers,
        _scrim_memory: scrim_memory,
        clear,
        _clear_memory: clear_memory,
        layers: None,
        sheet: SheetBuffers::default(),
        scrim_level: None,
        serial: 0,
        committed: None,
        pending: None,
    })
}

#[derive(Clone, Copy)]
enum Content {
    Buffer(usize),
    Solid(u8),
}

pub struct Presenter {
    queue: EventQueue<State>,
    handle: QueueHandle<State>,
    state: State,
    compositor: wl_compositor::WlCompositor,
    wm_base: xdg_wm_base::XdgWmBase,
    presentation: Option<wp_presentation::WpPresentation>,
    viewporter: Option<wp_viewporter::WpViewporter>,
    drawer: Option<Drawer>,
    buffers: Vec<wl_buffer::WlBuffer>,
    memory: Memory,
    solids: Vec<wl_buffer::WlBuffer>,
    _solid_memory: Memory,
    window: Option<Window>,
    serial: u64,
    damage: Option<(i32, i32, i32, i32)>,
    last: Option<Content>,
    pub globals: Vec<String>,
}

pub(crate) fn shared_memory(size: usize) -> Result<(OwnedFd, Memory), String> {
    let fd = unsafe { libc::memfd_create(c"wallview-ui".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(format!("memfd_create: {}", std::io::Error::last_os_error()));
    }
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    if unsafe { libc::ftruncate(fd.as_raw_fd(), size as libc::off_t) } != 0 {
        return Err(format!("ftruncate: {}", std::io::Error::last_os_error()));
    }
    let address =
        unsafe { libc::mmap(std::ptr::null_mut(), size, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd.as_raw_fd(), 0) };
    if address == libc::MAP_FAILED {
        return Err(format!("mmap: {}", std::io::Error::last_os_error()));
    }
    Ok((fd, Memory { address: address.cast(), size }))
}

impl Presenter {
    pub fn connect(control_centre: bool) -> Result<Presenter, String> {
        let connection = Connection::connect_to_env().map_err(|error| format!("wayland: {error}"))?;
        let (globals, queue) = registry_queue_init::<State>(&connection).map_err(|error| format!("wayland registry: {error}"))?;
        let handle = queue.handle();
        let names = globals.contents().clone_list().into_iter().map(|global| global.interface).collect();
        let compositor = globals.bind(&handle, 4..=6, ()).map_err(|error| format!("wl_compositor: {error}"))?;
        let shm: wl_shm::WlShm = globals.bind(&handle, 1..=1, ()).map_err(|error| format!("wl_shm: {error}"))?;
        let wm_base = globals.bind(&handle, 1..=5, ()).map_err(|error| format!("xdg_wm_base: {error}"))?;
        let presentation = globals.bind(&handle, 1..=1, ()).ok();
        let viewporter = globals.bind(&handle, 1..=1, ()).ok();
        let _seat: Option<wl_seat::WlSeat> = globals.bind(&handle, 1..=7, ()).ok();
        let subcompositor: Option<wl_subcompositor::WlSubcompositor> =
            if control_centre && viewporter.is_some() { globals.bind(&handle, 1..=1, ()).ok() } else { None };
        let drawer = match subcompositor {
            Some(subcompositor) => Some(build_drawer(&shm, subcompositor, &handle)?),
            None => None,
        };
        let (fd, memory) = shared_memory(BUFFER_BYTES * BUFFERS)?;
        let pool = shm.create_pool(fd.as_fd(), (BUFFER_BYTES * BUFFERS) as i32, &handle, ());
        let buffers = (0..BUFFERS)
            .map(|index| {
                let offset = (index * BUFFER_BYTES) as i32;
                pool.create_buffer(offset, WIDTH, HEIGHT, STRIDE, wl_shm::Format::Argb8888, &handle, index)
            })
            .collect();
        pool.destroy();
        let (fd, mut solid_memory) = shared_memory(SOLID_BYTES * fade::LEVELS)?;
        for (level, pixel) in solid_memory.bytes().as_chunks_mut::<SOLID_BYTES>().0.iter_mut().enumerate() {
            pixel.copy_from_slice(&[0, 0, 0, fade::level_alpha(level)]);
        }
        let pool = shm.create_pool(fd.as_fd(), (SOLID_BYTES * fade::LEVELS) as i32, &handle, ());
        let solids = (0..fade::LEVELS)
            .map(|level| {
                pool.create_buffer((level * SOLID_BYTES) as i32, 1, 1, SOLID_BYTES as i32, wl_shm::Format::Argb8888, &handle, Solid)
            })
            .collect();
        pool.destroy();
        let mut presenter = Presenter {
            queue,
            handle,
            state: State::default(),
            compositor,
            wm_base,
            presentation,
            viewporter,
            drawer,
            buffers,
            memory,
            solids,
            _solid_memory: solid_memory,
            window: None,
            serial: 0,
            damage: None,
            last: None,
            globals: names,
        };
        presenter.roundtrip()?;
        Ok(presenter)
    }

    fn roundtrip(&mut self) -> Result<(), String> {
        self.queue.roundtrip(&mut self.state).map(|_| ()).map_err(|error| format!("wayland: {error}"))
    }

    fn new_window(&mut self) -> Result<(Window, u32), String> {
        let surface = self.compositor.create_surface(&self.handle, ());
        let xdg_surface = self.wm_base.get_xdg_surface(&surface, &self.handle, ());
        let toplevel = xdg_surface.get_toplevel(&self.handle, ());
        toplevel.set_app_id("wallview-ui".into());
        surface.commit();
        self.state.configure = None;
        self.state.size = None;
        let window = Window { viewport: None, solid: false, strip: false, surface, xdg_surface, toplevel };
        let deadline = Instant::now() + CONFIGURE_TIMEOUT;
        let mut held = std::mem::take(&mut self.state.events);
        while self.state.configure.is_none() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.state.events = held;
                self.discard(window);
                return Err(format!("no configure within {} ms", CONFIGURE_TIMEOUT.as_millis()));
            }
            held.extend(self.wait(left)?);
        }
        self.state.events = held;
        let serial = self.state.configure.take().unwrap_or_default();
        self.add_layers(&window);
        Ok((window, serial))
    }

    fn add_layers(&mut self, window: &Window) {
        let (Some(drawer), Some(viewporter)) = (self.drawer.as_mut(), self.viewporter.as_ref()) else {
            return;
        };
        let layer = || {
            let surface = self.compositor.create_surface(&self.handle, ());
            let viewport = viewporter.get_viewport(&surface, &self.handle, ());
            let subsurface = drawer.subcompositor.get_subsurface(&surface, &window.surface, &self.handle, ());
            let none = self.compositor.create_region(&self.handle, ());
            surface.set_input_region(Some(&none));
            none.destroy();
            Layer { surface, viewport, subsurface }
        };
        let scrim = layer();
        let sheet = layer();
        sheet.subsurface.place_above(&scrim.surface);
        drawer.layers = Some(Layers { scrim, sheet });
    }

    pub fn map(&mut self) -> Result<(), String> {
        if let Some(mut window) = self.window.take() {
            if window.strip {
                window.strip = false;
                window.surface.set_input_region(None);
                self.last = None;
                self.damage = None;
                match self.destination(false) {
                    Ok(destination) => self.set_destination(&mut window, destination),
                    Err(error) => {
                        self.discard(window);
                        return Err(error);
                    }
                }
            }
            self.window = Some(window);
            return Ok(());
        }
        let (mut window, serial) = self.new_window()?;
        match self.destination(false) {
            Ok(destination) => self.set_destination(&mut window, destination),
            Err(error) => {
                self.discard(window);
                return Err(error);
            }
        }
        window.xdg_surface.ack_configure(serial);
        self.window = Some(window);
        Ok(())
    }

    pub fn show_strip(&mut self, frame: gesture::Frame) -> Result<(), String> {
        let Some(clear) = self.drawer.as_ref().map(|drawer| drawer.clear.clone()) else {
            return Ok(());
        };
        let mut window = match self.window.take() {
            Some(window) if window.strip => {
                self.window = Some(window);
                return Ok(());
            }
            Some(window) => window,
            None => {
                let (window, serial) = self.new_window()?;
                window.xdg_surface.ack_configure(serial);
                window
            }
        };
        window.strip = true;
        window.solid = false;
        window.surface.attach(Some(&clear), 0, 0);
        window.surface.damage_buffer(0, 0, 1, 1);
        window.surface.set_opaque_region(None);
        self.last = None;
        self.damage = None;
        self.window = Some(window);
        self.commit_layers(frame).map(|_| ())
    }

    pub fn striped(&self) -> bool {
        self.window.as_ref().is_some_and(|window| window.strip)
    }

    fn destination(&self, solid: bool) -> Result<Option<(i32, i32)>, String> {
        if solid {
            return Ok(Some(self.surface_size()));
        }
        match self.state.size {
            Some((0, 0)) | None | Some((WIDTH, HEIGHT)) => Ok(None),
            Some((width, height)) if width > 0 && height > 0 && self.viewporter.is_some() => Ok(Some((width, height))),
            Some((width, height)) if width > 0 && height > 0 => {
                Err(format!("configured to {width}x{height} without wp_viewporter, buffers are {WIDTH}x{HEIGHT}"))
            }
            Some((width, height)) => Err(format!("configured to {width}x{height}")),
        }
    }

    fn set_destination(&self, window: &mut Window, destination: Option<(i32, i32)>) {
        match (destination, &window.viewport, &self.viewporter) {
            (Some((width, height)), Some(viewport), _) => viewport.set_destination(width, height),
            (Some((width, height)), None, Some(viewporter)) => {
                let viewport = viewporter.get_viewport(&window.surface, &self.handle, ());
                viewport.set_destination(width, height);
                window.viewport = Some(viewport);
            }
            (None, Some(viewport), _) => viewport.set_destination(-1, -1),
            _ => {}
        }
    }

    fn surface_size(&self) -> (i32, i32) {
        match self.state.size {
            Some((width, height)) if width > 0 && height > 0 => (width, height),
            _ => (WIDTH, HEIGHT),
        }
    }

    fn reconfigure(&mut self) -> Result<(), String> {
        let Some(mut window) = self.window.take() else {
            return Ok(());
        };
        if let Some(serial) = self.state.configure.take() {
            if !window.strip {
                match self.destination(window.solid) {
                    Ok(destination) => self.set_destination(&mut window, destination),
                    Err(error) => {
                        self.discard(window);
                        return Err(error);
                    }
                }
            }
            window.xdg_surface.ack_configure(serial);
            window.surface.commit();
        }
        self.window = Some(window);
        Ok(())
    }

    pub fn configured_size(&self) -> Option<(i32, i32)> {
        self.state.size
    }

    pub fn mapped(&self) -> bool {
        self.window.as_ref().is_some_and(|window| !window.strip)
    }

    pub fn serial(&self) -> u64 {
        self.serial
    }

    pub fn has_feedback(&self) -> bool {
        self.presentation.is_some()
    }

    pub fn clock_monotonic(&self) -> bool {
        self.presentation.is_some() && self.state.clock == Some(libc::CLOCK_MONOTONIC as u32)
    }

    pub fn unmap(&mut self) -> Result<(), String> {
        if let Some(window) = self.window.take() {
            self.discard(window);
        }
        self.last = None;
        self.queue.flush().map_err(|error| format!("wayland: {error}"))
    }

    pub fn present(&mut self, fill: impl FnOnce(&mut [u8]), opaque: bool) -> Result<bool, String> {
        if !self.mapped() {
            return Ok(false);
        }
        let Some(index) = self.state.busy.iter().position(|busy| !busy) else {
            return Ok(false);
        };
        fill(self.memory.buffer(index));
        self.state.busy[index] = true;
        self.last = Some(Content::Buffer(index));
        let buffer = self.buffers[index].clone();
        self.commit(&buffer, false, opaque)?;
        Ok(true)
    }

    pub fn present_part(&mut self, fill: impl FnOnce(usize, &mut [u8]) -> (i32, i32, i32, i32), opaque: bool) -> Result<bool, String> {
        if !self.mapped() {
            return Ok(false);
        }
        let Some(index) = self.state.busy.iter().position(|busy| !busy) else {
            return Ok(false);
        };
        self.damage = Some(fill(index, self.memory.buffer(index)));
        self.state.busy[index] = true;
        self.last = Some(Content::Buffer(index));
        let buffer = self.buffers[index].clone();
        self.commit(&buffer, false, opaque)?;
        Ok(true)
    }

    pub fn snapshot(&mut self) -> Option<Vec<u8>> {
        self.window.as_ref()?;
        match self.last? {
            Content::Buffer(index) => Some(self.memory.buffer(index).to_vec()),
            Content::Solid(alpha) => Some([0, 0, 0, alpha].repeat(BUFFER_BYTES / 4)),
        }
    }

    pub fn present_solid(&mut self, alpha: u8, opaque: bool) -> Result<bool, String> {
        if !self.mapped() {
            return Ok(false);
        }
        let level = fade::nearest_level(alpha);
        if self.viewporter.is_none() {
            let alpha = fade::level_alpha(level);
            return self.present(|target| target.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| *pixel = [0, 0, 0, alpha]), opaque);
        }
        let buffer = self.solids[level].clone();
        self.last = Some(Content::Solid(fade::level_alpha(level)));
        self.commit(&buffer, true, opaque)?;
        Ok(true)
    }

    fn commit(&mut self, buffer: &wl_buffer::WlBuffer, solid: bool, opaque: bool) -> Result<(), String> {
        let Some(mut window) = self.window.take() else {
            return Ok(());
        };
        if window.solid != solid {
            match self.destination(solid) {
                Ok(destination) => self.set_destination(&mut window, destination),
                Err(error) => {
                    self.discard(window);
                    return Err(error);
                }
            }
            window.solid = solid;
        }
        let surface = &window.surface;
        surface.attach(Some(buffer), 0, 0);
        let (x, y, width, height) = self.damage.take().unwrap_or(if solid { (0, 0, 1, 1) } else { (0, 0, WIDTH, HEIGHT) });
        surface.damage_buffer(x, y, width, height);
        let region = self.compositor.create_region(&self.handle, ());
        if opaque {
            let (width, height) = self.surface_size();
            region.add(0, 0, width.max(WIDTH), height.max(HEIGHT));
        }
        surface.set_opaque_region(Some(&region));
        region.destroy();
        self.serial += 1;
        surface.frame(&self.handle, self.serial);
        if let Some(presentation) = &self.presentation {
            presentation.feedback(surface, &self.handle, self.serial);
        }
        surface.commit();
        self.window = Some(window);
        self.queue.flush().map_err(|error| format!("wayland: {error}"))
    }

    fn discard(&mut self, window: Window) {
        if let Some(layers) = self.drawer.as_mut().and_then(|drawer| {
            drawer.committed = None;
            drawer.pending = None;
            drawer.sheet = SheetBuffers::default();
            drawer.scrim_level = None;
            drawer.layers.take()
        }) {
            for layer in [layers.sheet, layers.scrim] {
                layer.viewport.destroy();
                layer.subsurface.destroy();
                layer.surface.destroy();
            }
        }
        if let Some(viewport) = window.viewport {
            viewport.destroy();
        }
        window.toplevel.destroy();
        window.xdg_surface.destroy();
        window.surface.destroy();
    }

    pub fn control_centre_available(&self) -> bool {
        self.drawer.is_some()
    }

    pub fn sheet_paint(&mut self, dirty: Option<Rows>, fill: impl FnOnce(&mut [u8], Rows)) {
        let Some(drawer) = self.drawer.as_mut() else { return };
        if let Some((index, rows)) = drawer.sheet.prepare(dirty, self.state.sheet_busy) {
            fill(drawer.memory.sheet(index), rows);
        }
    }

    pub fn sheet_waiting(&self) -> bool {
        self.drawer.as_ref().is_some_and(|drawer| drawer.pending.is_some())
    }

    pub fn sheet_expire(&mut self, now_ns: u64) -> Option<u64> {
        let drawer = self.drawer.as_mut()?;
        let (serial, since) = drawer.pending?;
        if now_ns.saturating_sub(since) <= SHEET_FRAME_TIMEOUT_NS {
            return None;
        }
        drawer.pending = None;
        Some(serial)
    }

    fn sheet_presentable(&self) -> bool {
        let Some(window) = &self.window else {
            return false;
        };
        if !window.strip && self.last.is_none() {
            return false;
        }
        self.drawer.as_ref().is_some_and(|drawer| drawer.layers.is_some() && drawer.pending.is_none())
    }

    pub fn sheet_unpresented(&self) -> bool {
        self.sheet_presentable() && self.drawer.as_ref().is_some_and(|drawer| drawer.sheet.attach.is_some())
    }

    pub fn sheet_present(&mut self, frame: gesture::Frame) -> Result<bool, String> {
        if !self.sheet_presentable() {
            return Ok(false);
        }
        let covering = self.window.as_ref().is_some_and(|window| !window.strip);
        let Some(drawer) = &self.drawer else {
            return Ok(false);
        };
        if frame.edge > 0 && (!drawer.sheet.ready() || drawer.sheet.unflushed.is_some()) {
            return Ok(false);
        }
        if (frame.edge == 0 || drawer.sheet.attach.is_none()) && drawer.committed == Some((frame, covering)) {
            return Ok(false);
        }
        self.commit_layers(frame).map(|()| true)
    }

    pub fn sheet_close_now(&mut self) -> Result<bool, String> {
        let closed = gesture::Frame { edge: 0, full: false };
        let Some(window) = &self.window else {
            return Ok(false);
        };
        let covering = !window.strip;
        let Some(drawer) = &mut self.drawer else {
            return Ok(false);
        };
        drawer.pending = None;
        if drawer.layers.is_none() || drawer.committed.is_none_or(|(frame, _)| frame == closed) {
            return Ok(false);
        }
        if covering && self.last.is_none() {
            return Ok(false);
        }
        self.commit_layers(closed).map(|()| true)
    }

    fn commit_layers(&mut self, frame: gesture::Frame) -> Result<(), String> {
        let Some(mut window) = self.window.take() else {
            return Ok(());
        };
        let covering = !window.strip;
        let geometry = sheetmath::layers(frame.edge, frame.full, covering);
        if let Some(area) = geometry.parent {
            self.set_destination(&mut window, Some((area.width, area.height)));
        }
        let Some(drawer) = self.drawer.as_mut() else {
            self.window = Some(window);
            return Ok(());
        };
        let Some(layers) = drawer.layers.as_ref() else {
            self.window = Some(window);
            return Ok(());
        };
        if let Some((index, (top, bottom))) = (frame.edge > 0).then(|| drawer.sheet.commit()).flatten() {
            layers.sheet.surface.attach(Some(&drawer.buffers[index]), 0, 0);
            layers.sheet.surface.damage_buffer(0, top as i32, WIDTH, (bottom - top) as i32);
            self.state.sheet_busy[index] = true;
        }
        let crop = geometry.crop;
        layers.sheet.viewport.set_source(0.0, f64::from(crop.source_y), f64::from(WIDTH), f64::from(crop.height));
        layers.sheet.viewport.set_destination(WIDTH, crop.height);
        let opaque = self.compositor.create_region(&self.handle, ());
        if geometry.opaque_height > 0 {
            opaque.add(0, 0, WIDTH, geometry.opaque_height);
        }
        layers.sheet.surface.set_opaque_region(Some(&opaque));
        opaque.destroy();
        layers.sheet.subsurface.set_position(0, 0);
        match geometry.scrim {
            Some(scrim) => {
                if drawer.scrim_level != Some(scrim.level) {
                    layers.scrim.surface.attach(Some(&drawer.scrim_buffers[scrim.level]), 0, 0);
                    layers.scrim.surface.damage_buffer(0, 0, 1, 1);
                }
                layers.scrim.viewport.set_destination(WIDTH, scrim.height);
                layers.scrim.subsurface.set_position(0, scrim.top);
            }
            None => {
                if drawer.scrim_level.is_some() {
                    layers.scrim.surface.attach(None, 0, 0);
                }
            }
        }
        drawer.scrim_level = geometry.scrim.map(|scrim| scrim.level);
        if let Some(area) = geometry.parent {
            let input = self.compositor.create_region(&self.handle, ());
            input.add(area.x, area.y, area.width, area.height);
            window.surface.set_input_region(Some(&input));
            input.destroy();
        }
        let shows = frame.edge > 0 && drawer.sheet.current.is_some();
        if shows {
            drawer.serial += 1;
            layers.sheet.surface.frame(&self.handle, SheetSerial(drawer.serial));
            if let Some(presentation) = &self.presentation {
                presentation.feedback(&layers.sheet.surface, &self.handle, SheetSerial(drawer.serial));
            }
        }
        layers.scrim.surface.commit();
        layers.sheet.surface.commit();
        window.surface.commit();
        drawer.pending = shows.then(|| (drawer.serial, now_ns()));
        drawer.committed = Some((frame, covering));
        self.window = Some(window);
        self.queue.flush().map_err(|error| format!("wayland: {error}"))
    }

    pub fn wait(&mut self, timeout: Duration) -> Result<Vec<Event>, String> {
        self.wait_with(timeout, None, false).map(|(events, _)| events)
    }

    pub fn wait_with(&mut self, timeout: Duration, other: Option<RawFd>, writing: bool) -> Result<(Vec<Event>, bool), String> {
        self.queue.flush().map_err(|error| format!("wayland: {error}"))?;
        let mut other_ready = false;
        let pending = std::mem::take(&mut self.state.events);
        let timeout = if pending.is_empty() { timeout } else { Duration::ZERO };
        if let Some(guard) = self.queue.prepare_read() {
            let mut fds = vec![libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 }];
            if let Some(fd) = other {
                let events = if writing { libc::POLLIN | libc::POLLOUT } else { libc::POLLIN };
                fds.push(libc::pollfd { fd, events, revents: 0 });
            }
            let milliseconds = timeout.as_micros().div_ceil(1000).min(i32::MAX as u128) as i32;
            if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, milliseconds) } > 0 {
                other_ready = fds.get(1).is_some_and(|fd| fd.revents != 0);
                if fds[0].revents & (libc::POLLHUP | libc::POLLERR) != 0 && fds[0].revents & libc::POLLIN == 0 {
                    return Err("wayland: the compositor closed the connection".into());
                }
                if fds[0].revents != 0 {
                    guard.read().map_err(|error| format!("wayland: {error}"))?;
                }
            }
        }
        self.queue.dispatch_pending(&mut self.state).map_err(|error| format!("wayland: {error}"))?;
        self.reconfigure()?;
        let mut events = pending;
        events.append(&mut self.state.events);
        for event in &events {
            if let (Event::SheetCallback(serial), Some(drawer)) = (event, self.drawer.as_mut()) {
                if drawer.pending.is_some_and(|(pending, _)| *serial >= pending) {
                    drawer.pending = None;
                }
            }
        }
        Ok((events, other_ready))
    }
}

pub fn copy_pixmap(pixmap: &tiny_skia::Pixmap, alpha: u8, target: &mut [u8]) {
    fade::premultiply(pixmap.data(), alpha, target);
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for State {
    fn event(_: &mut Self, base: &xdg_wm_base::XdgWmBase, event: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            base.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for State {
    fn event(state: &mut Self, _: &xdg_surface::XdgSurface, event: xdg_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_surface::Event::Configure { serial } = event {
            state.configure = Some(serial);
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for State {
    fn event(state: &mut Self, _: &xdg_toplevel::XdgToplevel, event: xdg_toplevel::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            xdg_toplevel::Event::Configure { width, height, .. } => state.size = Some((width, height)),
            xdg_toplevel::Event::Close => state.events.push(Event::Closed),
            _ => {}
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, usize> for State {
    fn event(state: &mut Self, _: &wl_buffer::WlBuffer, event: wl_buffer::Event, index: &usize, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_buffer::Event::Release = event {
            state.busy[*index] = false;
            state.events.push(Event::Released);
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, SheetBuffer> for State {
    fn event(
        state: &mut Self,
        _: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        buffer: &SheetBuffer,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            state.sheet_busy[buffer.0] = false;
            state.events.push(Event::Released);
        }
    }
}

impl Dispatch<wl_callback::WlCallback, SheetSerial> for State {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        serial: &SheetSerial,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            state.events.push(Event::SheetCallback(serial.0));
        }
    }
}

impl Dispatch<wp_presentation_feedback::WpPresentationFeedback, SheetSerial> for State {
    fn event(
        state: &mut Self,
        _: &wp_presentation_feedback::WpPresentationFeedback,
        event: wp_presentation_feedback::Event,
        _: &SheetSerial,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wp_presentation_feedback::Event::Presented { tv_sec_hi, tv_sec_lo, tv_nsec, .. } => {
                let seconds = ((tv_sec_hi as u64) << 32) | tv_sec_lo as u64;
                state.events.push(Event::SheetPresented { at: seconds * 1_000_000_000 + tv_nsec as u64 });
            }
            wp_presentation_feedback::Event::Discarded => state.events.push(Event::SheetDiscarded),
            _ => {}
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, Solid> for State {
    fn event(_: &mut Self, _: &wl_buffer::WlBuffer, _: wl_buffer::Event, _: &Solid, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<wl_callback::WlCallback, u64> for State {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        serial: &u64,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            state.events.push(Event::Frame);
            state.events.push(Event::Callback(*serial));
        }
    }
}

impl Dispatch<wp_presentation_feedback::WpPresentationFeedback, u64> for State {
    fn event(
        state: &mut Self,
        _: &wp_presentation_feedback::WpPresentationFeedback,
        event: wp_presentation_feedback::Event,
        serial: &u64,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wp_presentation_feedback::Event::Presented { tv_sec_hi, tv_sec_lo, tv_nsec, .. } => {
                let seconds = ((tv_sec_hi as u64) << 32) | tv_sec_lo as u64;
                state.events.push(Event::Presented(seconds * 1_000_000_000 + tv_nsec as u64));
                state.events.push(Event::Feedback { serial: *serial, presented: true });
            }
            wp_presentation_feedback::Event::Discarded => {
                state.events.push(Event::Discarded);
                state.events.push(Event::Feedback { serial: *serial, presented: false });
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(state: &mut Self, seat: &wl_seat::WlSeat, event: wl_seat::Event, _: &(), _: &Connection, handle: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(capabilities) } = event {
            match (capabilities.contains(wl_seat::Capability::Touch), state.touch.take()) {
                (true, None) => state.touch = Some(seat.get_touch(handle, ())),
                (true, touch) => state.touch = touch,
                (false, Some(touch)) => {
                    if touch.version() >= 3 {
                        touch.release();
                    }
                    state.events.push(Event::Touch(Contact::Cancel));
                }
                (false, None) => {}
            }
        }
    }
}

impl Dispatch<wl_touch::WlTouch, ()> for State {
    fn event(state: &mut Self, _: &wl_touch::WlTouch, event: wl_touch::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let contact = match event {
            wl_touch::Event::Down { id, x, y, .. } => Contact::Down { id, x, y },
            wl_touch::Event::Motion { id, x, y, .. } => Contact::Motion { id, x, y },
            wl_touch::Event::Up { id, .. } => Contact::Up { id },
            wl_touch::Event::Cancel => Contact::Cancel,
            _ => return,
        };
        state.events.push(Event::Touch(contact));
    }
}

delegate_noop!(State: ignore wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_surface::WlSurface);
delegate_noop!(State: ignore wl_subcompositor::WlSubcompositor);
delegate_noop!(State: ignore wl_subsurface::WlSubsurface);
delegate_noop!(State: ignore wl_region::WlRegion);
delegate_noop!(State: ignore wp_viewporter::WpViewporter);
delegate_noop!(State: ignore wp_viewport::WpViewport);
impl Dispatch<wp_presentation::WpPresentation, ()> for State {
    fn event(
        state: &mut Self,
        _: &wp_presentation::WpPresentation,
        event: wp_presentation::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_presentation::Event::ClockId { clk_id } = event {
            state.clock = Some(clk_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sheet_buffers_busy_preserves_each_change_until_release() {
        let mut sheet = SheetBuffers::default();
        assert_eq!(sheet.prepare(None, [false, false]), Some((0, SHEET_PAINTED)));
        assert_eq!(sheet.commit(), Some((0, SHEET_PAINTED)));
        assert_eq!(sheet.prepare(Some((78, 168)), [true, false]), Some((1, SHEET_PAINTED)));
        assert_eq!(sheet.commit(), Some((1, (78, 168))));
        assert_eq!(sheet.prepare(Some((168, 252)), [true, true]), None);
        assert_eq!(sheet.prepare(Some((252, 336)), [true, true]), None);
        assert_eq!(sheet.commit(), None);
        assert_eq!(sheet.prepare(None, [true, false]), None);
        assert_eq!(sheet.prepare(None, [false, true]), Some((0, (78, 336))));
        assert_eq!(sheet.commit(), Some((0, (168, 336))));
        assert_eq!(sheet.prepare(None, [false, false]), None);
    }

    #[test]
    fn a_language_change_while_waiting_replaces_the_whole_pending_sheet() {
        let mut sheet = SheetBuffers::default();
        sheet.prepare(None, [false, false]);
        sheet.commit();
        sheet.prepare(Some((78, 168)), [true, false]);
        assert_eq!(sheet.prepare(Some(SHEET_PAINTED), [true, false]), Some((1, SHEET_PAINTED)));
        assert_eq!(sheet.commit(), Some((1, SHEET_PAINTED)));
        assert_eq!(sheet.commit(), None);
    }
}
