pub const SHEET: f64 = 320.0;
pub const STRIP: f64 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slider {
    Brightness,
    Volume,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Slider(Slider),
    Auto,
    Segment(usize),
    Mute,
    DisplayOff,
    Close,
    Info,
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Area {
    const fn new(x: f64, y: f64, width: f64, height: f64) -> Area {
        Area { x, y, width, height }
    }

    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }
}

pub const MARGIN: f64 = 12.0;
pub const CONTENT: f64 = 296.0;
pub const AUTO: Area = Area::new(224.0, 6.0, 84.0, 44.0);
pub const BRIGHTNESS: Area = Area::new(MARGIN, 52.0, CONTENT, 56.0);
pub const VOLUME: Area = Area::new(MARGIN, 116.0, CONTENT, 48.0);
pub const VOICE: Area = Area::new(MARGIN, 172.0, CONTENT, 48.0);
pub const MUTE: Area = Area::new(MARGIN, 228.0, 144.0, 44.0);
pub const DISPLAY_OFF: Area = Area::new(164.0, 228.0, 144.0, 44.0);
pub const CLOSE: Area = Area::new(112.0, 276.0, 96.0, 44.0);
pub const INFO: Area = Area::new(276.0, 276.0, 44.0, 44.0);
pub const SEGMENTS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    cuts: Option<[f64; SEGMENTS - 1]>,
    wake_word: bool,
}

impl Default for Layout {
    fn default() -> Layout {
        let third = VOICE.width / SEGMENTS as f64;
        Layout { wake_word: true, cuts: Some([VOICE.x + third, VOICE.x + 2.0 * third]) }
    }
}

impl Layout {
    pub fn segments(cells: [Area; SEGMENTS]) -> Layout {
        let cut = |left: Area, right: Area| (left.x + left.width + right.x) / 2.0;
        Layout { wake_word: true, cuts: Some([cut(cells[0], cells[1]), cut(cells[1], cells[2])]) }
    }

    pub fn without_wake_word(self) -> Layout {
        Layout { wake_word: false, ..self }
    }

    pub fn without_segments() -> Layout {
        Layout { wake_word: true, cuts: None }
    }

    fn segment_at(&self, x: f64) -> Target {
        match self.cuts {
            Some(cuts) if !self.wake_word && x >= cuts[1] => Target::Nothing,
            Some(cuts) => Target::Segment(cuts.iter().filter(|cut| x >= **cut).count()),
            None => Target::Nothing,
        }
    }
}

pub fn target_at(layout: &Layout, x: f64, y: f64) -> Target {
    if BRIGHTNESS.contains(x, y) {
        Target::Slider(Slider::Brightness)
    } else if VOLUME.contains(x, y) {
        Target::Slider(Slider::Volume)
    } else if AUTO.contains(x, y) {
        Target::Auto
    } else if VOICE.contains(x, y) {
        layout.segment_at(x)
    } else if MUTE.contains(x, y) {
        Target::Mute
    } else if DISPLAY_OFF.contains(x, y) {
        Target::DisplayOff
    } else if CLOSE.contains(x, y) {
        Target::Close
    } else if INFO.contains(x, y) {
        Target::Info
    } else {
        Target::Nothing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_control_is_found_at_its_centre_and_the_gaps_are_nothing() {
        let layout = Layout::default();
        let target_at = |x, y| target_at(&layout, x, y);
        let centre = |area: Area| (area.x + area.width / 2.0, area.y + area.height / 2.0);
        let found = |area: Area| target_at(centre(area).0, centre(area).1);
        assert_eq!(found(BRIGHTNESS), Target::Slider(Slider::Brightness));
        assert_eq!(found(VOLUME), Target::Slider(Slider::Volume));
        assert_eq!(found(AUTO), Target::Auto);
        assert_eq!(found(MUTE), Target::Mute);
        assert_eq!(found(DISPLAY_OFF), Target::DisplayOff);
        assert_eq!(found(CLOSE), Target::Close);
        assert_eq!(found(INFO), Target::Info);
        assert_eq!(target_at(20.0, 20.0), Target::Nothing);
        assert_eq!(target_at(160.0, 112.0), Target::Nothing);
        assert_eq!(target_at(160.0, 224.0), Target::Nothing);
        assert_eq!(target_at(160.0, 274.0), Target::Nothing);
        assert_eq!(target_at(160.0, 172.0), Target::Segment(1));
        assert_eq!(target_at(13.0, 200.0), Target::Segment(0));
        assert_eq!(target_at(307.0, 200.0), Target::Segment(2));
    }

    #[test]
    fn the_targets_keep_to_the_sheet_and_do_not_overlap() {
        let areas = [AUTO, BRIGHTNESS, VOLUME, VOICE, MUTE, DISPLAY_OFF, CLOSE, INFO];
        for (index, area) in areas.iter().enumerate() {
            assert!(area.x >= 0.0 && area.y >= 0.0 && area.x + area.width <= SHEET && area.y + area.height <= SHEET);
            for other in &areas[index + 1..] {
                let apart = area.x + area.width <= other.x
                    || other.x + other.width <= area.x
                    || area.y + area.height <= other.y
                    || other.y + other.height <= area.y;
                assert!(apart, "{area:?} overlaps {other:?}");
            }
        }
    }

    #[test]
    fn segments_are_found_by_the_edges_the_painter_used() {
        let cell = |x: f64, width: f64| Area::new(x, 177.0, width, 38.0);
        let layout = Layout::segments([cell(17.0, 60.0), cell(81.0, 120.0), cell(205.0, 90.0)]);
        let at = |x: f64| target_at(&layout, x, 190.0);
        assert_eq!(at(17.0), Target::Segment(0));
        assert_eq!(at(78.9), Target::Segment(0));
        assert_eq!(at(79.1), Target::Segment(1));
        assert_eq!(at(202.9), Target::Segment(1));
        assert_eq!(at(203.1), Target::Segment(2));
        assert_eq!(at(300.0), Target::Segment(2));
    }

    #[test]
    fn a_muted_row_has_no_segments() {
        assert_eq!(target_at(&Layout::without_segments(), 160.0, 190.0), Target::Nothing);
        assert_eq!(target_at(&Layout::without_segments(), 160.0, 140.0), Target::Slider(Slider::Volume));
    }
}
