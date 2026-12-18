#[cfg(any(target_os = "linux", test))]
use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Voice {
    Off,
    Button,
    WakeWord,
}

impl Voice {
    #[cfg(any(target_os = "linux", test))]
    pub fn from_key(key: &str) -> Option<Voice> {
        match key {
            "off" => Some(Voice::Off),
            "button" => Some(Voice::Button),
            "wake-word" | "panel-wake-word" => Some(Voice::WakeWord),
            _ => None,
        }
    }

    #[cfg(any(target_os = "linux", test))]
    pub fn key(self) -> &'static str {
        match self {
            Voice::Off => "off",
            Voice::Button => "button",
            Voice::WakeWord => "wake-word",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Curve {
    Linear,
    Perceptual,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Adjusted {
    No,
    Up,
    Down,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg(any(target_os = "linux", test))]
pub struct Reported {
    pub brightness: u8,
    pub auto: bool,
    pub adjusted: Adjusted,
    pub minimum: u8,
    pub maximum: u8,
    pub curve: Curve,
    pub volume: u8,
    pub voice: Voice,
    pub wake_word: bool,
    pub muted: bool,
}

#[cfg(any(target_os = "linux", test))]
fn percent(value: &Value, pointer: &str) -> Option<u8> {
    u8::try_from(value.pointer(pointer)?.as_u64()?).ok().filter(|percent| *percent <= 100)
}

#[cfg(any(target_os = "linux", test))]
impl Reported {
    #[cfg(test)]
    fn parse(line: &str) -> Option<Reported> {
        Self::from_state(&crate::facts::Facts::state(line)?)
    }

    pub fn from_state(value: &Value) -> Option<Reported> {
        let curve = match value.pointer("/display/curve")?.as_str()? {
            "linear" => Curve::Linear,
            "perceptual" => Curve::Perceptual,
            _ => return None,
        };
        let level = match value.pointer("/display/auto_level")? {
            Value::Null => None,
            _ => Some(percent(value, "/display/auto_level")?),
        };
        let direction = value.pointer("/display/adjustment")?.as_str()?;
        let brightness = percent(value, "/display/brightness")?;
        let adjusted = match direction {
            "up" if level.is_some_and(|level| level != brightness) => Adjusted::Up,
            "down" if level.is_some_and(|level| level != brightness) => Adjusted::Down,
            "none" | "up" | "down" => Adjusted::No,
            _ => return None,
        };
        let (minimum, maximum) = (percent(value, "/display/minimum")?, percent(value, "/display/maximum")?);
        Some(Reported {
            brightness,
            auto: value.pointer("/display/auto")?.as_bool()?,
            adjusted,
            minimum: minimum.max(1),
            maximum: maximum.max(minimum.max(1)),
            curve,
            volume: percent(value, "/voice/volume")?,
            voice: Voice::from_key(value.pointer("/voice/mode")?.as_str()?)?,
            wake_word: value.pointer("/voice/wake_word_mode").and_then(Value::as_str).and_then(Voice::from_key) == Some(Voice::WakeWord),
            muted: value.pointer("/voice/muted")?.as_bool()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = r#"{"type":"state","display":{"on":true,"brightness":34,"auto":true,"auto_level":30,"adjustment":"none","minimum":5,"maximum":80,"curve":"linear"},"voice":{"mode":"panel-wake-word","muted":false,"volume":32}}"#;

    #[test]
    fn reads_the_controls_of_a_state_line() {
        let reported = Reported::parse(LINE).expect("a state");
        assert_eq!(
            reported,
            Reported {
                brightness: 34,
                auto: true,
                adjusted: Adjusted::No,
                minimum: 5,
                maximum: 80,
                curve: Curve::Linear,
                volume: 32,
                voice: Voice::WakeWord,
                wake_word: false,
                muted: false
            }
        );
    }

    #[test]
    fn only_a_known_remembered_mode_enables_wake_word() {
        for (mode, enabled) in
            [("null", false), ("\"off\"", false), ("\"other\"", false), ("\"wake-word\"", true), ("\"panel-wake-word\"", true)]
        {
            let line = LINE.replace("\"volume\":32", &format!("\"volume\":32,\"wake_word_mode\":{mode}"));
            assert_eq!(Reported::parse(&line).unwrap().wake_word, enabled);
        }
    }

    #[test]
    fn an_adjustment_shows_only_while_the_brightness_differs_from_plain_auto() {
        let up = LINE.replace("\"adjustment\":\"none\"", "\"adjustment\":\"up\"").replace("\"auto_level\":30", "\"auto_level\":34");
        assert_eq!(Reported::parse(&up).expect("a state").adjusted, Adjusted::No);
        let up = up.replace("\"auto_level\":34", "\"auto_level\":20");
        assert_eq!(Reported::parse(&up).expect("a state").adjusted, Adjusted::Up);
        let down = up.replace("\"adjustment\":\"up\"", "\"adjustment\":\"down\"");
        assert_eq!(Reported::parse(&down).expect("a state").adjusted, Adjusted::Down);
        let unknown = up.replace("\"auto_level\":20", "\"auto_level\":null");
        assert_eq!(Reported::parse(&unknown).expect("a state").adjusted, Adjusted::No);
    }

    #[test]
    fn a_line_without_every_control_shows_nothing() {
        for cut in [
            "\"auto\":true,",
            "\"auto_level\":30,",
            "\"adjustment\":\"none\",",
            "\"curve\":\"linear\"",
            "\"volume\":32",
            "\"muted\":false,",
        ] {
            let broken = LINE.replace(cut, "");
            assert_eq!(Reported::parse(&broken), None, "without {cut}");
        }
        assert_eq!(Reported::parse(&LINE.replace("\"state\"", "\"hello\"")), None);
        assert_eq!(Reported::parse(&LINE.replace("\"panel-wake-word\"", "\"loud\"")), None);
        assert_eq!(Reported::parse(&LINE.replace("\"volume\":32", "\"volume\":101")), None);
        assert_eq!(Reported::parse("not json"), None);
    }

    #[test]
    fn the_limits_stay_inside_one_to_a_hundred_and_in_order() {
        let wide = LINE.replace("\"minimum\":5,\"maximum\":80", "\"minimum\":0,\"maximum\":0");
        let reported = Reported::parse(&wide).expect("a state");
        assert_eq!((reported.minimum, reported.maximum), (1, 1));
        let swapped = LINE.replace("\"minimum\":5,\"maximum\":80", "\"minimum\":60,\"maximum\":20");
        let reported = Reported::parse(&swapped).expect("a state");
        assert_eq!((reported.minimum, reported.maximum), (60, 60));
    }

    #[test]
    fn voice_keys_round_trip_for_the_three_segments() {
        for voice in [Voice::Off, Voice::Button, Voice::WakeWord] {
            assert_eq!(Voice::from_key(voice.key()), Some(voice));
        }
    }
}
