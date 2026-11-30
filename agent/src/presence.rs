use std::fs::{self, File};
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::device::Device;

const SETTINGS_FILE: &str = "/data/wallview/presence";
const TICK: Duration = Duration::from_millis(100);
const MOST_SENSITIVE_RISE: f64 = 2.0;
const LEAST_SENSITIVE_RISE: f64 = 1000.0;
const RELEASE_FRACTION: f64 = 0.5;
const BASELINE_FOLLOW: f64 = 0.01;
pub const HOLD: Duration = Duration::from_secs(1);
pub const STUCK: Duration = Duration::from_secs(600);
const FAILURES_BEFORE_RESET: u32 = 10;
const PROXIMITY_SCALE: &str = "0.1";
pub const INTEGRATION_TIMES: [&str; 7] = ["0.011840", "0.005920", "0.002960", "0.001480", "0.000741", "0.000370", "0.000185"];
pub const BASELINE_CEILING: f64 = 1600.0;
const NOISE_MARGIN: f64 = 2.0;
const SETTLE: Duration = Duration::from_millis(400);
const CALIBRATION_SAMPLES: usize = 10;
const MINIMUM_CALIBRATION_SAMPLES: usize = 5;
pub const MINIMUM_SENSITIVITY: u32 = 1;
pub const MAXIMUM_SENSITIVITY: u32 = 100;
pub const DEFAULT_SENSITIVITY: u32 = 50;

pub fn rise_for(sensitivity: u32) -> f64 {
    let sensitivity = sensitivity.clamp(MINIMUM_SENSITIVITY, MAXIMUM_SENSITIVITY);
    let fraction = (MAXIMUM_SENSITIVITY - sensitivity) as f64 / (MAXIMUM_SENSITIVITY - MINIMUM_SENSITIVITY) as f64;
    MOST_SENSITIVE_RISE * (LEAST_SENSITIVE_RISE / MOST_SENSITIVE_RISE).powf(fraction)
}

pub fn rise_with_noise(sensitivity: u32, noise: f64) -> f64 {
    rise_for(sensitivity) + NOISE_MARGIN * noise.clamp(0.0, rise_for(DEFAULT_SENSITIVITY))
}

#[derive(Debug, PartialEq)]
pub struct Calibration {
    pub integration_time: &'static str,
    pub baseline: f64,
    pub noise: f64,
}

pub fn calibrate(mut measure: impl FnMut(&'static str) -> Option<Vec<f64>>) -> Option<Calibration> {
    let mut fallback = None;
    for integration_time in INTEGRATION_TIMES {
        let Some(samples) = measure(integration_time).filter(|samples| samples.len() >= MINIMUM_CALIBRATION_SAMPLES) else {
            continue;
        };
        let highest = samples.iter().cloned().fold(f64::MIN, f64::max);
        let lowest = samples.iter().cloned().fold(f64::MAX, f64::min);
        let calibration = Calibration { integration_time, baseline: highest, noise: highest - lowest };
        if highest <= BASELINE_CEILING {
            return Some(calibration);
        }
        fallback = Some(calibration);
    }
    fallback
}

fn calibrate_sensor(device: &Device) -> f64 {
    if !device.set_light_sensor("in_proximity_scale", PROXIMITY_SCALE) {
        eprintln!("wallview-agent: presence: cannot set the proximity gain, keeping the driver's settings");
        return 0.0;
    }
    let calibration = calibrate(|integration_time| {
        if !device.set_light_sensor("in_proximity_integration_time", integration_time) {
            return None;
        }
        thread::sleep(SETTLE);
        let mut samples = Vec::with_capacity(CALIBRATION_SAMPLES);
        for _ in 0..CALIBRATION_SAMPLES {
            if let Some(raw) = device.proximity() {
                samples.push(raw);
            }
            thread::sleep(TICK);
        }
        Some(samples)
    });
    match calibration {
        Some(calibration) => {
            device.set_light_sensor("in_proximity_integration_time", calibration.integration_time);
            eprintln!(
                "wallview-agent: presence: proximity gain scale {PROXIMITY_SCALE}, integration time {} s, baseline {}, noise {}",
                calibration.integration_time, calibration.baseline, calibration.noise
            );
            calibration.noise
        }
        None => {
            eprintln!("wallview-agent: presence: proximity calibration failed, keeping the driver's integration time");
            0.0
        }
    }
}

fn parse_sensitivity(text: &str) -> u32 {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .find(|(name, _)| name.trim() == "sensitivity")
        .and_then(|(_, value)| value.trim().parse::<u32>().ok())
        .unwrap_or(DEFAULT_SENSITIVITY)
        .clamp(MINIMUM_SENSITIVITY, MAXIMUM_SENSITIVITY)
}

#[derive(Default)]
pub struct Detector {
    baseline: Option<f64>,
    near: bool,
    near_since: Option<Instant>,
    last_near: Option<Instant>,
}

impl Detector {
    pub fn update(&mut self, raw: f64, rise: f64, now: Instant) -> bool {
        let baseline = self.baseline.map_or(raw, |baseline| baseline.min(raw));
        let signal = raw - baseline;
        if signal >= rise || (self.near && signal >= rise * RELEASE_FRACTION) {
            if !self.near {
                self.near_since = Some(now);
            }
            self.near = true;
            self.last_near = Some(now);
        } else if self.near && self.last_near.is_none_or(|last| now.duration_since(last) >= HOLD) {
            self.near = false;
            self.near_since = None;
        }
        let stuck = self.near_since.is_some_and(|since| now.duration_since(since) >= STUCK);
        self.baseline = Some(if self.near && !stuck { baseline } else { baseline + (raw - baseline) * BASELINE_FOLLOW });
        self.near
    }
}

struct State {
    sensitivity: u32,
    near: Option<bool>,
}

struct Shared {
    state: Mutex<State>,
    store: Mutex<()>,
    changes: AtomicU64,
}

#[derive(Clone)]
pub struct Presence {
    shared: Arc<Shared>,
}

impl Presence {
    pub fn load() -> Self {
        let sensitivity = fs::read_to_string(SETTINGS_FILE).map_or(DEFAULT_SENSITIVITY, |text| parse_sensitivity(&text));
        Presence {
            shared: Arc::new(Shared {
                state: Mutex::new(State { sensitivity, near: None }),
                store: Mutex::new(()),
                changes: AtomicU64::new(0),
            }),
        }
    }

    pub fn sensitivity(&self) -> u32 {
        self.shared.state.lock().unwrap().sensitivity
    }

    pub fn changes(&self) -> u64 {
        self.shared.changes.load(Ordering::SeqCst)
    }

    pub fn near(&self) -> Option<bool> {
        self.shared.state.lock().unwrap().near
    }

    pub fn set_sensitivity(&self, sensitivity: u32) {
        let sensitivity = sensitivity.clamp(MINIMUM_SENSITIVITY, MAXIMUM_SENSITIVITY);
        let _store = self.shared.store.lock().unwrap();
        if self.sensitivity() == sensitivity {
            return;
        }
        let temporary = format!("{SETTINGS_FILE}.new");
        let stored = File::create(&temporary)
            .and_then(|mut file| {
                file.write_all(format!("sensitivity={sensitivity}\n").as_bytes())?;
                file.sync_all()
            })
            .and_then(|_| fs::rename(&temporary, SETTINGS_FILE));
        match stored {
            Ok(()) => self.shared.state.lock().unwrap().sensitivity = sensitivity,
            Err(error) => {
                let _ = fs::remove_file(&temporary);
                eprintln!("wallview-agent: presence: cannot store the sensitivity: {error}");
            }
        }
        self.shared.changes.fetch_add(1, Ordering::SeqCst);
    }

    fn set_near(&self, near: Option<bool>) {
        self.shared.state.lock().unwrap().near = near;
    }
}

pub fn run(device: Device) {
    let presence = device.presence.clone();
    let noise = calibrate_sensor(&device);
    let mut detector = Detector::default();
    let mut failures = 0;
    loop {
        match device.proximity() {
            Some(raw) => {
                failures = 0;
                presence.set_near(Some(detector.update(raw, rise_with_noise(presence.sensitivity(), noise), Instant::now())));
            }
            None if failures + 1 >= FAILURES_BEFORE_RESET => {
                failures = FAILURES_BEFORE_RESET;
                detector = Detector::default();
                presence.set_near(None);
            }
            None => failures += 1,
        }
        thread::sleep(TICK);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(detector: &mut Detector, start: Instant, samples: &[(u64, f64)], rise: f64) -> Vec<bool> {
        samples.iter().map(|(millis, raw)| detector.update(*raw, rise, start + Duration::from_millis(*millis))).collect()
    }

    #[test]
    fn sensitivity_maps_to_a_rise_that_falls_as_sensitivity_grows() {
        assert_eq!(rise_for(MAXIMUM_SENSITIVITY), MOST_SENSITIVE_RISE);
        assert!((rise_for(MINIMUM_SENSITIVITY) - LEAST_SENSITIVE_RISE).abs() < 1e-9);
        assert!(rise_for(DEFAULT_SENSITIVITY) < 97.0);
        assert!(rise_for(60) < rise_for(40));
        assert_eq!(rise_for(0), rise_for(MINIMUM_SENSITIVITY));
        assert_eq!(rise_for(500), rise_for(MAXIMUM_SENSITIVITY));
    }

    #[test]
    fn calibration_takes_the_longest_time_whose_baseline_stays_below_the_ceiling() {
        let mut tried = Vec::new();
        let calibration = calibrate(|time| {
            tried.push(time);
            let baseline = match time {
                "0.011840" => 6000.0,
                "0.005920" => 3000.0,
                _ => 1500.0,
            };
            Some(vec![baseline, baseline + 4.0, baseline + 1.0, baseline, baseline + 2.0])
        });
        assert_eq!(calibration, Some(Calibration { integration_time: "0.002960", baseline: 1504.0, noise: 4.0 }));
        assert_eq!(tried, ["0.011840", "0.005920", "0.002960"]);
    }

    #[test]
    fn calibration_falls_back_to_the_shortest_time_that_answered() {
        let calibration = calibrate(|time| if time == "0.000185" { None } else { Some(vec![60000.0; MINIMUM_CALIBRATION_SAMPLES]) });
        assert_eq!(calibration.map(|calibration| calibration.integration_time), Some("0.000370"));
    }

    #[test]
    fn calibration_without_readings_gives_up() {
        assert_eq!(calibrate(|_| Some(Vec::new())), None);
        assert_eq!(calibrate(|_| Some(vec![3.0; MINIMUM_CALIBRATION_SAMPLES - 1])), None);
        assert_eq!(calibrate(|_| None), None);
    }

    #[test]
    fn noise_raises_the_rise() {
        assert_eq!(rise_with_noise(DEFAULT_SENSITIVITY, 0.0), rise_for(DEFAULT_SENSITIVITY));
        assert_eq!(rise_with_noise(DEFAULT_SENSITIVITY, 10.0), rise_for(DEFAULT_SENSITIVITY) + 20.0);
        assert_eq!(rise_with_noise(DEFAULT_SENSITIVITY, -5.0), rise_for(DEFAULT_SENSITIVITY));
        assert_eq!(rise_with_noise(DEFAULT_SENSITIVITY, 5000.0), 3.0 * rise_for(DEFAULT_SENSITIVITY));
    }

    #[test]
    fn settings_parse_with_default_and_clamp() {
        assert_eq!(parse_sensitivity("sensitivity=70\n"), 70);
        assert_eq!(parse_sensitivity(""), DEFAULT_SENSITIVITY);
        assert_eq!(parse_sensitivity("sensitivity=abc"), DEFAULT_SENSITIVITY);
        assert_eq!(parse_sensitivity("sensitivity=0"), MINIMUM_SENSITIVITY);
        assert_eq!(parse_sensitivity("sensitivity=250"), MAXIMUM_SENSITIVITY);
    }

    #[test]
    fn rise_above_the_baseline_is_near_not_the_absolute_value() {
        let mut detector = Detector::default();
        let start = Instant::now();
        assert_eq!(feed(&mut detector, start, &[(0, 300.0), (100, 300.0), (200, 330.0)], 20.0), [false, false, true]);
    }

    #[test]
    fn baseline_follows_down_at_once() {
        let mut detector = Detector::default();
        let start = Instant::now();
        assert_eq!(feed(&mut detector, start, &[(0, 300.0), (100, 3.0), (200, 30.0)], 20.0), [false, false, true]);
    }

    #[test]
    fn slow_drift_is_absorbed_into_the_baseline() {
        let mut detector = Detector::default();
        let start = Instant::now();
        let drift: Vec<(u64, f64)> = (0..3000).map(|tick| (tick * 100, 3.0 + tick as f64 * 0.01)).collect();
        assert!(feed(&mut detector, start, &drift, 20.0).iter().all(|near| !near));
    }

    #[test]
    fn a_short_wave_stays_near_for_the_hold_time() {
        let mut detector = Detector::default();
        let start = Instant::now();
        let near = feed(&mut detector, start, &[(0, 3.0), (100, 60.0), (200, 3.0), (900, 3.0), (1100, 3.0), (1200, 3.0)], 20.0);
        assert_eq!(near, [false, true, true, true, false, false]);
    }

    #[test]
    fn hysteresis_keeps_near_until_the_signal_falls_below_half() {
        let mut detector = Detector::default();
        let start = Instant::now();
        let near = feed(&mut detector, start, &[(0, 3.0), (100, 30.0), (1500, 15.0), (3000, 14.0), (4500, 12.0)], 20.0);
        assert_eq!(near, [false, true, true, true, false]);
    }

    #[test]
    fn a_lasting_step_releases_after_the_stuck_time() {
        let mut detector = Detector::default();
        let start = Instant::now();
        let ticks = (STUCK.as_millis() as u64 / 100) + 1200;
        let object: Vec<(u64, f64)> = std::iter::once((0, 3.0)).chain((1..ticks).map(|tick| (tick * 100, 60.0))).collect();
        let near = feed(&mut detector, start, &object, 20.0);
        assert!(near[1..(STUCK.as_millis() as usize / 100)].iter().all(|near| *near));
        assert!(!near.last().unwrap());
    }

    #[test]
    fn baseline_does_not_rise_while_near() {
        let mut detector = Detector::default();
        let start = Instant::now();
        let hand: Vec<(u64, f64)> = std::iter::once((0, 3.0)).chain((1..600).map(|tick| (tick * 100, 60.0))).collect();
        assert!(feed(&mut detector, start, &hand, 20.0)[1..].iter().all(|near| *near));
    }
}
