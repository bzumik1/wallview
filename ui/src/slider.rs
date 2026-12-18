use crate::reported::Curve;

pub const TRACK: f64 = 296.0;
pub const MIN_FILL: f64 = 48.0;
const TRAVEL: f64 = TRACK - MIN_FILL;
#[cfg(any(target_os = "linux", test))]
const BRIGHTNESS_STEP: f64 = 0.05;
#[cfg(any(target_os = "linux", test))]
const VOLUME_STEP: i32 = 5;
#[cfg(any(target_os = "linux", test))]
const VOLUME_ZERO_BELOW: f64 = MIN_FILL / 2.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Scale {
    Brightness(Curve),
    Volume,
}

fn perceived(curve: Curve, fraction: f64) -> f64 {
    match curve {
        Curve::Linear => fraction.sqrt(),
        Curve::Perceptual => fraction,
    }
}

#[cfg(any(target_os = "linux", test))]
fn fraction(curve: Curve, perceived: f64) -> f64 {
    match curve {
        Curve::Linear => perceived * perceived,
        Curve::Perceptual => perceived,
    }
}

fn brightness_position(curve: Curve, percent: u8) -> f64 {
    let floor = perceived(curve, 0.01);
    ((perceived(curve, f64::from(percent.clamp(1, 100)) / 100.0) - floor) / (1.0 - floor)).clamp(0.0, 1.0)
}

#[cfg(any(target_os = "linux", test))]
fn brightness_at(curve: Curve, position: f64) -> u8 {
    let floor = perceived(curve, 0.01);
    let level = floor + position.clamp(0.0, 1.0) * (1.0 - floor);
    (fraction(curve, level) * 100.0).round().clamp(1.0, 100.0) as u8
}

impl Scale {
    pub fn fill(self, value: u8) -> f64 {
        match self {
            Scale::Brightness(curve) => MIN_FILL + TRAVEL * brightness_position(curve, value),
            Scale::Volume if value == 0 => 0.0,
            Scale::Volume => MIN_FILL + TRAVEL * (f64::from(value.min(100)) - 1.0) / 99.0,
        }
    }

    #[cfg(any(target_os = "linux", test))]
    pub fn value_at(self, edge: f64) -> u8 {
        let position = ((edge - MIN_FILL) / TRAVEL).clamp(0.0, 1.0);
        match self {
            Scale::Brightness(curve) => brightness_at(curve, position),
            Scale::Volume if edge < VOLUME_ZERO_BELOW => 0,
            Scale::Volume => (1.0 + position * 99.0).round() as u8,
        }
    }

    #[cfg(any(target_os = "linux", test))]
    pub fn step(self, value: u8, up: bool) -> u8 {
        match self {
            Scale::Brightness(curve) => {
                let position = brightness_position(curve, value) + if up { BRIGHTNESS_STEP } else { -BRIGHTNESS_STEP };
                let moved = brightness_at(curve, position);
                match (up, moved.cmp(&value)) {
                    (true, std::cmp::Ordering::Less | std::cmp::Ordering::Equal) => value.saturating_add(1).min(100),
                    (false, std::cmp::Ordering::Greater | std::cmp::Ordering::Equal) => value.saturating_sub(1).max(1),
                    _ => moved,
                }
            }
            Scale::Volume => (i32::from(value) + if up { VOLUME_STEP } else { -VOLUME_STEP }).clamp(0, 100) as u8,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCALES: [Scale; 3] = [Scale::Brightness(Curve::Linear), Scale::Brightness(Curve::Perceptual), Scale::Volume];

    #[test]
    fn the_ends_of_the_track_are_the_ends_of_the_range() {
        for curve in [Curve::Linear, Curve::Perceptual] {
            let scale = Scale::Brightness(curve);
            assert_eq!(scale.fill(1), MIN_FILL);
            assert_eq!(scale.fill(100), TRACK);
            assert_eq!(scale.value_at(0.0), 1);
            assert_eq!(scale.value_at(MIN_FILL), 1);
            assert_eq!(scale.value_at(TRACK), 100);
            assert_eq!(scale.value_at(TRACK + 40.0), 100);
        }
        assert_eq!(Scale::Volume.fill(0), 0.0);
        assert_eq!(Scale::Volume.fill(1), MIN_FILL);
        assert_eq!(Scale::Volume.fill(100), TRACK);
        assert_eq!(Scale::Volume.value_at(0.0), 0);
        assert_eq!(Scale::Volume.value_at(23.9), 0);
        assert_eq!(Scale::Volume.value_at(24.0), 1);
        assert_eq!(Scale::Volume.value_at(TRACK), 100);
    }

    #[test]
    fn the_fill_of_a_value_gives_the_same_value_back() {
        for scale in SCALES {
            let first = if scale == Scale::Volume { 0 } else { 1 };
            for value in first..=100 {
                assert_eq!(scale.value_at(scale.fill(value)), value, "{scale:?} at {value}");
            }
        }
    }

    #[test]
    fn the_fill_only_grows_with_the_value() {
        for scale in SCALES {
            let mut last = -1.0;
            for value in 0..=100 {
                let fill = scale.fill(value);
                assert!(fill >= last, "{scale:?} at {value}");
                last = fill;
            }
        }
    }

    #[test]
    fn a_linear_backlight_gives_the_dark_end_as_much_travel_as_the_bright_end() {
        let scale = Scale::Brightness(Curve::Linear);
        let middle = scale.fill(25);
        assert!((middle - (MIN_FILL + TRAVEL * (0.5 - 0.1) / 0.9)).abs() < 1e-9);
        assert!(scale.fill(25) > scale.fill(10) && scale.fill(10) > scale.fill(1));
        assert_eq!(Scale::Brightness(Curve::Perceptual).value_at(MIN_FILL + TRAVEL / 2.0), 51);
    }

    #[test]
    fn a_step_always_moves_the_value_and_stops_at_the_ends() {
        for scale in SCALES {
            for value in 0..=100u8 {
                let low = if scale == Scale::Volume { 0 } else { 1 };
                let up = scale.step(value.max(low), true);
                let down = scale.step(value.max(low), false);
                assert!(up >= value.max(low) && down <= value.max(low));
                if value < 100 {
                    assert!(up > value.max(low), "{scale:?} up from {value}");
                }
                if value > low {
                    assert!(down < value, "{scale:?} down from {value}");
                }
            }
        }
        assert_eq!(Scale::Volume.step(32, true), 37);
        assert_eq!(Scale::Volume.step(2, false), 0);
        assert_eq!(Scale::Volume.step(98, true), 100);
    }

    #[test]
    fn a_brightness_step_is_five_percent_of_the_track() {
        for curve in [Curve::Linear, Curve::Perceptual] {
            let scale = Scale::Brightness(curve);
            let moved = scale.fill(scale.step(50, true)) - scale.fill(50);
            assert!((moved - 0.05 * TRAVEL).abs() < 4.0, "{curve:?} moved {moved}");
        }
    }
}
