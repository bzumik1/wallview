use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};

use crate::touch::Contact;
use crate::wayland::{copy_pixmap, now_ns, Event, Presenter};

fn log(line: std::fmt::Arguments) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{} {line}", now_ns());
}

fn drop_to(uid: u32) -> Result<(), String> {
    let result = unsafe {
        if libc::setgroups(0, std::ptr::null()) != 0 || libc::setgid(uid) != 0 || libc::setuid(uid) != 0 {
            -1
        } else {
            0
        }
    };
    if result != 0 {
        return Err(format!("drop to {uid}: {}", std::io::Error::last_os_error()));
    }
    Ok(())
}

fn record(events: &[Event], who: &str) {
    for event in events {
        match event {
            Event::Frame => log(format_args!("{who} frame")),
            Event::Presented(at) => log(format_args!("{who} presented {at}")),
            Event::Discarded => log(format_args!("{who} discarded")),
            Event::Released | Event::Callback(_) | Event::Feedback { .. } => {}
            Event::Touch(Contact::Down { x, y, .. }) => log(format_args!("{who} touch-down {x:.0} {y:.0}")),
            Event::Touch(Contact::Up { .. }) => log(format_args!("{who} touch-up")),
            Event::Touch(_) => {}
            Event::Closed => log(format_args!("{who} closed")),
        }
    }
}

pub fn ui(pixmap: &tiny_skia::Pixmap, uid: Option<u32>, cycles: u32, shown: Duration, hidden: Duration) -> Result<(), String> {
    if let Some(uid) = uid {
        drop_to(uid)?;
    }
    let mut presenter = Presenter::connect()?;
    log(format_args!("ui globals {}", presenter.globals.join(",")));
    for cycle in 0..cycles {
        log(format_args!("ui map {cycle}"));
        presenter.map()?;
        if !presenter.present(|target| copy_pixmap(pixmap, 255, target), true)? {
            return Err("no free buffer to map the UI".into());
        }
        log(format_args!("ui committed"));
        let until = Instant::now() + shown;
        'shown: while Instant::now() < until {
            let events = presenter.wait(until.saturating_duration_since(Instant::now()))?;
            record(&events, "ui");
            if events.iter().any(|event| matches!(event, Event::Touch(Contact::Up { .. }))) {
                break 'shown;
            }
        }
        presenter.unmap()?;
        log(format_args!("ui unmapped"));
        let until = Instant::now() + hidden;
        while Instant::now() < until {
            record(&presenter.wait(until.saturating_duration_since(Instant::now()))?, "ui");
        }
    }
    Ok(())
}

pub fn browser(uid: Option<u32>, duration: Duration) -> Result<(), String> {
    if let Some(uid) = uid {
        drop_to(uid)?;
    }
    let mut presenter = Presenter::connect()?;
    log(format_args!("browser globals {}", presenter.globals.join(",")));
    presenter.map()?;
    let mut shade = 0u8;
    let fill = |shade: u8| move |target: &mut [u8]| target.fill(shade);
    if !presenter.present(fill(shade), true)? {
        return Err("no free buffer for the first frame".into());
    }
    let until = Instant::now() + duration;
    let mut pending = false;
    while Instant::now() < until {
        let events = presenter.wait(until.saturating_duration_since(Instant::now()).min(Duration::from_millis(100)))?;
        record(&events, "browser");
        if events.contains(&Event::Frame) || pending {
            shade = shade.wrapping_add(4);
            pending = !presenter.present(fill(shade), true)?;
        }
    }
    Ok(())
}

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const BTN_TOUCH: u16 = 0x14a;
const ABS_X: u16 = 0;
const ABS_Y: u16 = 1;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;
const INPUT_PROP_DIRECT: libc::c_ulong = 1;
const UI_SET_EVBIT: libc::c_ulong = 0x4004_5564;
const UI_SET_KEYBIT: libc::c_ulong = 0x4004_5565;
const UI_SET_ABSBIT: libc::c_ulong = 0x4004_5567;
const UI_SET_PROPBIT: libc::c_ulong = 0x4004_556e;
const UI_DEV_SETUP: libc::c_ulong = 0x405c_5503;
const UI_ABS_SETUP: libc::c_ulong = 0x401c_5504;
const UI_DEV_CREATE: libc::c_ulong = 0x5501;
const UI_DEV_DESTROY: libc::c_ulong = 0x5502;
const RANGE: i32 = 479;

#[repr(C)]
struct Setup {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
    name: [u8; 80],
    ff_effects_max: u32,
}

#[repr(C)]
struct AbsSetup {
    code: u16,
    value: i32,
    minimum: i32,
    maximum: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32,
}

#[repr(C)]
struct InputEvent {
    seconds: libc::c_long,
    microseconds: libc::c_long,
    kind: u16,
    code: u16,
    value: i32,
}

fn control(fd: &OwnedFd, request: libc::c_ulong, argument: libc::c_ulong) -> Result<(), String> {
    if unsafe { libc::ioctl(fd.as_raw_fd(), request as libc::Ioctl, argument) } < 0 {
        return Err(format!("uinput ioctl {request:#x}: {}", std::io::Error::last_os_error()));
    }
    Ok(())
}

fn emit(fd: &OwnedFd, events: &[(u16, u16, i32)]) -> Result<(), String> {
    for &(kind, code, value) in events.iter().chain(&[(EV_SYN, 0, 0)]) {
        let event = InputEvent { seconds: 0, microseconds: 0, kind, code, value };
        let size = std::mem::size_of::<InputEvent>();
        let written = unsafe { libc::write(fd.as_raw_fd(), (&event as *const InputEvent).cast(), size) };
        if written != size as isize {
            return Err(format!("uinput write: {}", std::io::Error::last_os_error()));
        }
    }
    Ok(())
}

fn touch_device() -> Result<OwnedFd, String> {
    let raw = unsafe { libc::open(c"/dev/uinput".as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    if raw < 0 {
        return Err(format!("/dev/uinput: {}", std::io::Error::last_os_error()));
    }
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    control(&fd, UI_SET_EVBIT, EV_KEY as libc::c_ulong)?;
    control(&fd, UI_SET_EVBIT, EV_ABS as libc::c_ulong)?;
    control(&fd, UI_SET_KEYBIT, BTN_TOUCH as libc::c_ulong)?;
    control(&fd, UI_SET_PROPBIT, INPUT_PROP_DIRECT)?;
    for code in [ABS_X, ABS_Y, ABS_MT_SLOT, ABS_MT_POSITION_X, ABS_MT_POSITION_Y, ABS_MT_TRACKING_ID] {
        control(&fd, UI_SET_ABSBIT, code as libc::c_ulong)?;
        let maximum = match code {
            ABS_MT_SLOT => 0,
            ABS_MT_TRACKING_ID => 65535,
            _ => RANGE,
        };
        let setup = AbsSetup { code, value: 0, minimum: 0, maximum, fuzz: 0, flat: 0, resolution: 0 };
        control(&fd, UI_ABS_SETUP, &setup as *const AbsSetup as libc::c_ulong)?;
    }
    let label = b"WallView spike touch";
    let mut name = [0u8; 80];
    name[..label.len()].copy_from_slice(label);
    let setup = Setup { bustype: 0x06, vendor: 0, product: 0, version: 1, name, ff_effects_max: 0 };
    control(&fd, UI_DEV_SETUP, &setup as *const Setup as libc::c_ulong)?;
    control(&fd, UI_DEV_CREATE, 0)?;
    Ok(fd)
}

pub fn taps(x: i32, y: i32, count: u32, interval: Duration) -> Result<(), String> {
    let fd = touch_device()?;
    std::thread::sleep(Duration::from_secs(2));
    for tap in 0..count {
        emit(
            &fd,
            &[
                (EV_ABS, ABS_MT_SLOT, 0),
                (EV_ABS, ABS_MT_TRACKING_ID, tap as i32 % 65536),
                (EV_ABS, ABS_MT_POSITION_X, x),
                (EV_ABS, ABS_MT_POSITION_Y, y),
                (EV_KEY, BTN_TOUCH, 1),
                (EV_ABS, ABS_X, x),
                (EV_ABS, ABS_Y, y),
            ],
        )?;
        log(format_args!("tap down {tap}"));
        std::thread::sleep(Duration::from_millis(40));
        emit(&fd, &[(EV_ABS, ABS_MT_TRACKING_ID, -1), (EV_KEY, BTN_TOUCH, 0)])?;
        log(format_args!("tap up {tap}"));
        std::thread::sleep(interval);
    }
    control(&fd, UI_DEV_DESTROY, 0)
}
