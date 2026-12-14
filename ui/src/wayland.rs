use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::time::{Duration, Instant};

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_region, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface, wl_touch,
};
use wayland_client::{delegate_noop, Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::presentation_time::client::{wp_presentation, wp_presentation_feedback};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

use crate::fade;
use crate::touch::Contact;

pub const WIDTH: i32 = 480;
pub const HEIGHT: i32 = 480;
const STRIDE: i32 = WIDTH * 4;
const BUFFER_BYTES: usize = (STRIDE * HEIGHT) as usize;
const BUFFERS: usize = 2;
const SOLID_BYTES: usize = 4;
const CONFIGURE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    Frame,
    Presented(u64),
    Discarded,
    Callback(u64),
    Feedback { serial: u64, presented: bool },
    Released,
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
    configure: Option<u32>,
    size: Option<(i32, i32)>,
    clock: Option<u32>,
    touch: Option<wl_touch::WlTouch>,
}

struct Window {
    viewport: Option<wp_viewport::WpViewport>,
    solid: bool,
    surface: wl_surface::WlSurface,
    xdg_surface: xdg_surface::XdgSurface,
    toplevel: xdg_toplevel::XdgToplevel,
}

struct Memory {
    address: *mut u8,
    size: usize,
}

impl Memory {
    fn buffer(&mut self, index: usize) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.address.add(index * BUFFER_BYTES), BUFFER_BYTES) }
    }

    fn bytes(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.address, self.size) }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        unsafe { libc::munmap(self.address.cast(), self.size) };
    }
}

struct Solid;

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

fn shared_memory(size: usize) -> Result<(OwnedFd, Memory), String> {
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
    pub fn connect() -> Result<Presenter, String> {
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

    pub fn map(&mut self) -> Result<(), String> {
        let surface = self.compositor.create_surface(&self.handle, ());
        let xdg_surface = self.wm_base.get_xdg_surface(&surface, &self.handle, ());
        let toplevel = xdg_surface.get_toplevel(&self.handle, ());
        toplevel.set_app_id("wallview-ui".into());
        surface.commit();
        self.state.configure = None;
        self.state.size = None;
        let window = Window { viewport: None, solid: false, surface, xdg_surface, toplevel };
        let deadline = Instant::now() + CONFIGURE_TIMEOUT;
        let mut held = std::mem::take(&mut self.state.events);
        while self.state.configure.is_none() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.state.events = held;
                destroy(window);
                return Err(format!("no configure within {} ms", CONFIGURE_TIMEOUT.as_millis()));
            }
            held.extend(self.wait(left)?);
        }
        self.state.events = held;
        let serial = self.state.configure.take().unwrap_or_default();
        let mut window = window;
        match self.destination(false) {
            Ok(destination) => self.set_destination(&mut window, destination),
            Err(error) => {
                destroy(window);
                return Err(error);
            }
        }
        window.xdg_surface.ack_configure(serial);
        self.window = Some(window);
        Ok(())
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
            match self.destination(window.solid) {
                Ok(destination) => self.set_destination(&mut window, destination),
                Err(error) => {
                    destroy(window);
                    return Err(error);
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
        self.window.is_some()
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
            destroy(window);
        }
        self.last = None;
        self.queue.flush().map_err(|error| format!("wayland: {error}"))
    }

    pub fn present(&mut self, fill: impl FnOnce(&mut [u8]), opaque: bool) -> Result<bool, String> {
        if self.window.is_none() {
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
        if self.window.is_none() {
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
        if self.window.is_none() {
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
                    destroy(window);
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
        Ok((events, other_ready))
    }
}

fn destroy(window: Window) {
    if let Some(viewport) = window.viewport {
        viewport.destroy();
    }
    window.toplevel.destroy();
    window.xdg_surface.destroy();
    window.surface.destroy();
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
