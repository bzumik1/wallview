use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::time::Duration;

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_region, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface, wl_touch,
};
use wayland_client::{delegate_noop, Connection, Dispatch, EventQueue, QueueHandle, WEnum};
use wayland_protocols::wp::presentation_time::client::{wp_presentation, wp_presentation_feedback};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

pub const WIDTH: i32 = 480;
pub const HEIGHT: i32 = 480;
const STRIDE: i32 = WIDTH * 4;
const BUFFER_BYTES: usize = (STRIDE * HEIGHT) as usize;
const BUFFERS: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    Frame,
    Presented(u64),
    Discarded,
    TouchDown(f64, f64),
    TouchUp,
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
    touch: Option<wl_touch::WlTouch>,
}

struct Window {
    surface: wl_surface::WlSurface,
    xdg_surface: xdg_surface::XdgSurface,
    toplevel: xdg_toplevel::XdgToplevel,
}

struct Memory {
    address: *mut u8,
}

impl Memory {
    fn buffer(&mut self, index: usize) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.address.add(index * BUFFER_BYTES), BUFFER_BYTES) }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        unsafe { libc::munmap(self.address.cast(), BUFFER_BYTES * BUFFERS) };
    }
}

pub struct Presenter {
    queue: EventQueue<State>,
    handle: QueueHandle<State>,
    state: State,
    compositor: wl_compositor::WlCompositor,
    wm_base: xdg_wm_base::XdgWmBase,
    presentation: Option<wp_presentation::WpPresentation>,
    buffers: Vec<wl_buffer::WlBuffer>,
    memory: Memory,
    window: Option<Window>,
    pub globals: Vec<String>,
}

fn shared_memory() -> Result<(OwnedFd, Memory), String> {
    let size = BUFFER_BYTES * BUFFERS;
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
    Ok((fd, Memory { address: address.cast() }))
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
        let _seat: Option<wl_seat::WlSeat> = globals.bind(&handle, 1..=7, ()).ok();
        let (fd, memory) = shared_memory()?;
        let pool = shm.create_pool(fd.as_fd(), (BUFFER_BYTES * BUFFERS) as i32, &handle, ());
        let buffers = (0..BUFFERS)
            .map(|index| {
                let offset = (index * BUFFER_BYTES) as i32;
                pool.create_buffer(offset, WIDTH, HEIGHT, STRIDE, wl_shm::Format::Argb8888, &handle, index)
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
            buffers,
            memory,
            window: None,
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
        while self.state.configure.is_none() {
            self.queue.blocking_dispatch(&mut self.state).map_err(|error| format!("wayland: {error}"))?;
        }
        xdg_surface.ack_configure(self.state.configure.take().unwrap_or_default());
        self.window = Some(Window { surface, xdg_surface, toplevel });
        Ok(())
    }

    pub fn unmap(&mut self) -> Result<(), String> {
        if let Some(window) = self.window.take() {
            window.toplevel.destroy();
            window.xdg_surface.destroy();
            window.surface.destroy();
        }
        self.queue.flush().map_err(|error| format!("wayland: {error}"))
    }

    pub fn present(&mut self, fill: impl FnOnce(&mut [u8]), opaque: bool) -> Result<bool, String> {
        let Some(window) = &self.window else {
            return Ok(false);
        };
        let Some(index) = self.state.busy.iter().position(|busy| !busy) else {
            return Ok(false);
        };
        fill(self.memory.buffer(index));
        self.state.busy[index] = true;
        let surface = &window.surface;
        surface.attach(Some(&self.buffers[index]), 0, 0);
        surface.damage_buffer(0, 0, WIDTH, HEIGHT);
        let region = self.compositor.create_region(&self.handle, ());
        if opaque {
            region.add(0, 0, WIDTH, HEIGHT);
        }
        surface.set_opaque_region(Some(&region));
        region.destroy();
        surface.frame(&self.handle, ());
        if let Some(presentation) = &self.presentation {
            presentation.feedback(surface, &self.handle, ());
        }
        surface.commit();
        self.queue.flush().map_err(|error| format!("wayland: {error}"))?;
        Ok(true)
    }

    pub fn wait(&mut self, timeout: Duration) -> Result<Vec<Event>, String> {
        self.queue.flush().map_err(|error| format!("wayland: {error}"))?;
        if let Some(guard) = self.queue.prepare_read() {
            let mut poll = libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let milliseconds = timeout.as_millis().min(i32::MAX as u128) as i32;
            if unsafe { libc::poll(&mut poll, 1, milliseconds) } > 0 {
                guard.read().map_err(|error| format!("wayland: {error}"))?;
            }
        }
        self.queue.dispatch_pending(&mut self.state).map_err(|error| format!("wayland: {error}"))?;
        Ok(std::mem::take(&mut self.state.events))
    }
}

pub fn copy_pixmap(pixmap: &tiny_skia::Pixmap, target: &mut [u8]) {
    for (source, target) in pixmap.data().as_chunks::<4>().0.iter().zip(target.as_chunks_mut::<4>().0) {
        target.copy_from_slice(&[source[2], source[1], source[0], 255]);
    }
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
        if let xdg_toplevel::Event::Close = event {
            state.events.push(Event::Closed);
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, usize> for State {
    fn event(state: &mut Self, _: &wl_buffer::WlBuffer, event: wl_buffer::Event, index: &usize, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_buffer::Event::Release = event {
            state.busy[*index] = false;
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for State {
    fn event(state: &mut Self, _: &wl_callback::WlCallback, event: wl_callback::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_callback::Event::Done { .. } = event {
            state.events.push(Event::Frame);
        }
    }
}

impl Dispatch<wp_presentation_feedback::WpPresentationFeedback, ()> for State {
    fn event(
        state: &mut Self,
        _: &wp_presentation_feedback::WpPresentationFeedback,
        event: wp_presentation_feedback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wp_presentation_feedback::Event::Presented { tv_sec_hi, tv_sec_lo, tv_nsec, .. } => {
                let seconds = ((tv_sec_hi as u64) << 32) | tv_sec_lo as u64;
                state.events.push(Event::Presented(seconds * 1_000_000_000 + tv_nsec as u64));
            }
            wp_presentation_feedback::Event::Discarded => state.events.push(Event::Discarded),
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(state: &mut Self, seat: &wl_seat::WlSeat, event: wl_seat::Event, _: &(), _: &Connection, handle: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(capabilities) } = event {
            if capabilities.contains(wl_seat::Capability::Touch) && state.touch.is_none() {
                state.touch = Some(seat.get_touch(handle, ()));
            }
        }
    }
}

impl Dispatch<wl_touch::WlTouch, ()> for State {
    fn event(state: &mut Self, _: &wl_touch::WlTouch, event: wl_touch::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_touch::Event::Down { x, y, .. } => state.events.push(Event::TouchDown(x, y)),
            wl_touch::Event::Up { .. } => state.events.push(Event::TouchUp),
            _ => {}
        }
    }
}

delegate_noop!(State: ignore wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_surface::WlSurface);
delegate_noop!(State: ignore wl_region::WlRegion);
delegate_noop!(State: ignore wp_presentation::WpPresentation);
