#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ClockStyle {
    #[default]
    Digits,
    Analog,
}

impl ClockStyle {
    pub const ALL: [ClockStyle; 2] = [ClockStyle::Digits, ClockStyle::Analog];

    pub fn key(self) -> &'static str {
        match self {
            ClockStyle::Digits => "digits",
            ClockStyle::Analog => "analog",
        }
    }

    pub fn from_key(key: &str) -> ClockStyle {
        ClockStyle::ALL.into_iter().find(|style| style.key() == key).unwrap_or_default()
    }

    pub fn sweeps(self, night: bool) -> bool {
        self == ClockStyle::Analog && !night
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_style_is_found_by_its_key() {
        for style in ClockStyle::ALL {
            assert_eq!(ClockStyle::from_key(style.key()), style);
        }
    }

    #[test]
    fn an_unknown_key_is_the_digits() {
        assert_eq!(ClockStyle::from_key("roman"), ClockStyle::Digits);
        assert_eq!(ClockStyle::from_key(""), ClockStyle::Digits);
        assert_eq!(ClockStyle::default(), ClockStyle::Digits);
    }

    #[test]
    fn only_the_analog_day_clock_moves_between_minutes() {
        assert!(ClockStyle::Analog.sweeps(false));
        assert!(!ClockStyle::Analog.sweeps(true));
        assert!(!ClockStyle::Digits.sweeps(false));
        assert!(!ClockStyle::Digits.sweeps(true));
    }
}
