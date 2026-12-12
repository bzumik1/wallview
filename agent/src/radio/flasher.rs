use std::io;
use std::thread;
use std::time::{Duration, Instant};

use super::bootloader::{self, Upload};
use super::images::Firmware;
use super::link::Link;
use super::{ezsp, router, spinel};

const LAUNCH_DELAY: Duration = if cfg!(test) { Duration::from_millis(20) } else { Duration::from_secs(3) };
const BOOTLOADER_PROBES: usize = 4;
const UPLOAD_ATTEMPTS: usize = 2;
const VERIFY_WINDOW: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Running {
    Ezsp(ezsp::Info),
    Spinel(String),
    Router(String),
    Bootloader(String),
    Silent,
}

impl Running {
    pub fn firmware(&self) -> Option<Firmware> {
        match self {
            Running::Ezsp(_) => Some(Firmware::ZigbeeNcp),
            Running::Spinel(_) => Some(Firmware::OpenThreadRcp),
            Running::Router(_) => Some(Firmware::ZigbeeRouter),
            Running::Bootloader(_) | Running::Silent => None,
        }
    }

    pub fn version(&self) -> String {
        match self {
            Running::Ezsp(info) => info.stack_version.clone(),
            Running::Spinel(version) | Running::Router(version) => version.clone(),
            Running::Bootloader(_) | Running::Silent => String::new(),
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Running::Ezsp(info) => format!("EmberZNet {} (EZSP {})", info.stack_version, info.protocol),
            Running::Spinel(version) => format!("OpenThread RCP {version}"),
            Running::Router(version) => format!("Zigbee router {version}"),
            Running::Bootloader(version) => format!("Gecko Bootloader v{version}, no application running"),
            Running::Silent => "No answer".into(),
        }
    }
}

pub struct Payload {
    pub firmware: Firmware,
    pub name: String,
    pub data: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Installed(Running),
    FellBack { running: Running, error: String },
    NotStarted { running: Running, error: String },
    Stuck { running: Running, error: String },
}

pub enum Step<'a> {
    Entering,
    Uploading(&'a str, u8),
    Starting,
}

pub fn probe_firmware(link: &mut dyn Link, firmware: Firmware) -> io::Result<Option<Running>> {
    Ok(match firmware {
        Firmware::ZigbeeNcp => ezsp::probe(link)?.map(Running::Ezsp),
        Firmware::OpenThreadRcp => spinel::probe(link)?.map(Running::Spinel),
        Firmware::ZigbeeRouter => router::probe(link)?.map(Running::Router),
    })
}

pub fn probe(link: &mut dyn Link, hint: Option<Firmware>) -> io::Result<Running> {
    if let Some(version) = bootloader::probe(link)? {
        return Ok(Running::Bootloader(version));
    }
    let mut order = vec![Firmware::ZigbeeNcp, Firmware::OpenThreadRcp, Firmware::ZigbeeRouter];
    if let Some(hint) = hint {
        order.retain(|firmware| *firmware != hint);
        order.insert(0, hint);
    }
    for firmware in order {
        if let Some(running) = probe_firmware(link, firmware)? {
            return Ok(running);
        }
    }
    Ok(Running::Silent)
}

fn enter(link: &mut dyn Link, running: &Running) -> io::Result<Result<String, String>> {
    match running {
        Running::Bootloader(version) => return Ok(Ok(version.clone())),
        Running::Ezsp(_) => {
            if let Err(error) = ezsp::launch_bootloader(link)? {
                return Ok(Err(error));
            }
        }
        Running::Spinel(_) => spinel::enter_bootloader(link)?,
        Running::Router(_) => {
            if !router::enter_bootloader(link)? {
                return Ok(Err("the Zigbee router did not restart into the bootloader".into()));
            }
        }
        Running::Silent => return Ok(Err("the radio does not answer, so its bootloader cannot be started".into())),
    }
    thread::sleep(LAUNCH_DELAY);
    for _ in 0..BOOTLOADER_PROBES {
        if let Some(version) = bootloader::probe(link)? {
            return Ok(Ok(version));
        }
    }
    Ok(Err("the bootloader did not start".into()))
}

fn verify(link: &mut dyn Link, payload: &Payload, version: &str) -> io::Result<Result<Running, Outcome>> {
    if !bootloader::run(link)? {
        let error = format!("the bootloader found no application after uploading {}", payload.name);
        return Ok(Err(Outcome::Stuck { running: Running::Bootloader(version.to_string()), error }));
    }
    let deadline = Instant::now() + VERIFY_WINDOW;
    while Instant::now() < deadline {
        if let Some(running) = probe_firmware(link, payload.firmware)? {
            return Ok(Ok(running));
        }
    }
    let running = probe(link, Some(payload.firmware))?;
    if running.firmware() == Some(payload.firmware) {
        return Ok(Ok(running));
    }
    let error = format!("{} was installed but does not answer", payload.name);
    Ok(Err(Outcome::Stuck { running, error }))
}

pub fn install(link: &mut dyn Link, target: &Payload, fallback: Option<&Payload>, running: &Running, progress: &mut dyn FnMut(Step)) -> io::Result<Outcome> {
    progress(Step::Entering);
    let version = match enter(link, running)? {
        Ok(version) => version,
        Err(error) => {
            let now = probe(link, running.firmware())?;
            match now {
                Running::Bootloader(version) => version,
                running => return Ok(Outcome::NotStarted { running, error }),
            }
        }
    };
    let fallback = fallback.filter(|fallback| fallback.data != target.data);
    let mut errors: Vec<String> = Vec::new();
    for payload in std::iter::once(target).chain(fallback) {
        for _ in 0..UPLOAD_ATTEMPTS {
            match bootloader::upload(link, &payload.data, &mut |percent| progress(Step::Uploading(&payload.name, percent)))? {
                Upload::Complete => {
                    progress(Step::Starting);
                    return Ok(match verify(link, payload, &version)? {
                        Err(outcome) => outcome,
                        Ok(running) if std::ptr::eq(payload, target) => Outcome::Installed(running),
                        Ok(running) => Outcome::FellBack { running, error: errors.join("; ") },
                    });
                }
                Upload::Failed(error) => {
                    crate::log_warning!("radio: uploading {} failed: {error}", payload.name);
                    errors.push(format!("{}: {error}", payload.name));
                }
            }
        }
    }
    let error = format!("{}; the radio waits in the bootloader", errors.join("; "));
    Ok(Outcome::Stuck { running: Running::Bootloader(version), error })
}
