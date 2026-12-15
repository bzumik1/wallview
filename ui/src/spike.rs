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
            Event::Released
            | Event::Callback(_)
            | Event::Feedback { .. }
            | Event::SheetCallback(_)
            | Event::SheetPresented { .. }
            | Event::SheetDiscarded => {}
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
    let mut presenter = Presenter::connect(false)?;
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
    let mut presenter = Presenter::connect(false)?;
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

fn touch_device(slots: i32) -> Result<OwnedFd, String> {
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
            ABS_MT_SLOT => slots - 1,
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
    let fd = touch_device(1)?;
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

struct Step {
    at: Duration,
    slot: i32,
    kind: char,
    x: i32,
    y: i32,
}

fn parse_trace(text: &str) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        let bad = || format!("trace line {}: {line}", number + 1);
        let [at, slot, kind, x, y] = fields[..] else {
            return Err(bad());
        };
        let kind = kind.chars().next().filter(|kind| "dmu".contains(*kind)).ok_or_else(bad)?;
        let step = Step {
            at: Duration::from_micros((at.parse::<f64>().map_err(|_| bad())? * 1000.0) as u64),
            slot: slot.parse().map_err(|_| bad())?,
            kind,
            x: x.parse::<i32>().map_err(|_| bad())?.clamp(0, RANGE),
            y: y.parse::<i32>().map_err(|_| bad())?.clamp(0, RANGE),
        };
        if !(0..2).contains(&step.slot) || steps.last().is_some_and(|last: &Step| last.at > step.at) {
            return Err(bad());
        }
        steps.push(step);
    }
    Ok(steps)
}

pub fn replay(path: &std::path::Path) -> Result<(), String> {
    let steps = parse_trace(&std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?)?;
    let fd = touch_device(2)?;
    std::thread::sleep(Duration::from_secs(2));
    let start = Instant::now();
    let mut held = [false; 2];
    let mut tracking = 0;
    for step in &steps {
        let due = start + step.at;
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
        let late = Instant::now().saturating_duration_since(due).as_micros();
        let mut events = vec![(EV_ABS, ABS_MT_SLOT, step.slot)];
        let slot = step.slot as usize;
        match step.kind {
            'd' => {
                tracking += 1;
                held[slot] = true;
                events.extend([
                    (EV_ABS, ABS_MT_TRACKING_ID, tracking % 65536),
                    (EV_ABS, ABS_MT_POSITION_X, step.x),
                    (EV_ABS, ABS_MT_POSITION_Y, step.y),
                ]);
                if held.iter().filter(|held| **held).count() == 1 {
                    events.extend([(EV_KEY, BTN_TOUCH, 1), (EV_ABS, ABS_X, step.x), (EV_ABS, ABS_Y, step.y)]);
                }
                log(format_args!("replay down {} {} {} late {late}", step.slot, step.x, step.y));
            }
            'm' => {
                events.extend([(EV_ABS, ABS_MT_POSITION_X, step.x), (EV_ABS, ABS_MT_POSITION_Y, step.y)]);
                if slot == 0 {
                    events.extend([(EV_ABS, ABS_X, step.x), (EV_ABS, ABS_Y, step.y)]);
                }
            }
            _ => {
                held[slot] = false;
                events.push((EV_ABS, ABS_MT_TRACKING_ID, -1));
                if !held.iter().any(|held| *held) {
                    events.push((EV_KEY, BTN_TOUCH, 0));
                }
                log(format_args!("replay up {} late {late}", step.slot));
            }
        }
        emit(&fd, &events)?;
    }
    std::thread::sleep(Duration::from_millis(500));
    log(format_args!("replay done {}", steps.len()));
    control(&fd, UI_DEV_DESTROY, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trace_is_parsed_in_order_and_bad_lines_are_refused() {
        let steps = parse_trace("# comment\n0 0 d 240 3\n8.5 0 m 240 16\n16 0 u 240 16\n").unwrap();
        assert_eq!(steps.len(), 3);
        assert_eq!((steps[1].at, steps[1].kind, steps[1].y), (Duration::from_micros(8500), 'm', 16));
        assert!(parse_trace("0 0 x 1 1").is_err());
        assert!(parse_trace("0 2 d 1 1").is_err());
        assert!(parse_trace("10 0 d 1 1\n5 0 u 1 1").is_err());
        assert!(parse_trace("0 0 d 1").is_err());
    }
}
