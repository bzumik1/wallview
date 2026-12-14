#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::time::Duration;

use crate::motion::{Motion, Source};
use crate::voice::{Badge, Chip, Look, Overlay};
use crate::voice_render::{self, Area, Label};

pub const BUFFERS: usize = 2;
const FRAME_FALLBACK: Duration = Duration::from_millis(100);
const BUSY_RETRY: Duration = Duration::from_millis(4);
const CHIP_OUT: u64 = 150;
const WORDS_OUT: u64 = 300;

pub struct Stage {
    motion: Motion,
    overlay: Overlay,
    label: Option<Label>,
    badge: Option<Label>,
    solid: bool,
    worded: Look,
    pending: Option<(u64, Option<Label>)>,
    under: Option<Vec<u8>>,
    drawn: [Area; BUFFERS],
    filled: [bool; BUFFERS],
    shown: Area,
    awaiting: Option<(u64, u64)>,
    worst: Duration,
    frames: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Painted {
    pub damage: Area,
    pub labelled: bool,
}

impl Stage {
    pub fn enter(overlay: Overlay, label: Option<Label>, under: Option<Vec<u8>>, seed: u64, now: u64) -> Option<Stage> {
        let look = overlay.look.clone()?;
        let mut motion = Motion::new(look.pose, seed, now);
        if !look.chip.is_some_and(Chip::listens) {
            motion.label_appear(now);
        }
        Some(Stage {
            solid: under.as_deref().is_some_and(solid),
            motion,
            overlay,
            label,
            badge: None,
            worded: look,
            pending: None,
            under,
            drawn: [Area::EMPTY; BUFFERS],
            filled: [false; BUFFERS],
            shown: Area::EMPTY,
            awaiting: None,
            worst: Duration::ZERO,
            frames: 0,
        })
    }

    pub fn overlay(&self) -> &Overlay {
        &self.overlay
    }

    pub fn set_badge(&mut self, badge: Option<&Label>) {
        if self.badge.as_ref() != badge {
            self.badge = badge.cloned();
            self.filled = [false; BUFFERS];
        }
    }

    pub fn show(&mut self, overlay: Overlay, label: Option<Label>, now: u64) {
        let Some(look) = overlay.look.clone() else {
            return;
        };
        let resumed = self.motion.leaving();
        let same = self.overlay.look.as_ref().is_some_and(|old| old.chip == look.chip && old.words == look.words);
        self.motion.show(look.pose, now);
        if overlay.listening_run.is_none() {
            self.motion.microphone_closed(now);
        }
        self.overlay = overlay;
        if resumed {
            if look.chip.is_some_and(Chip::listens) {
                self.motion.label_now();
                self.swap(label, look);
            } else if (self.worded.chip, &self.worded.words) == (look.chip, &look.words) || !self.motion.label_shows(now) {
                self.swap(label, look);
            } else {
                self.relabel(label, look, now);
            }
        } else if !same {
            self.relabel(label, look, now);
        } else if let Some((_, next)) = &mut self.pending {
            *next = label;
        } else {
            self.label = label;
        }
        self.filled = [false; BUFFERS];
    }

    pub fn confirms(&self, badge: Option<Badge>) -> Option<Badge> {
        badge.filter(|_| !self.motion.leaving())
    }

    fn swap(&mut self, label: Option<Label>, look: Look) {
        self.label = label;
        self.worded = look;
        self.pending = None;
    }

    fn relabel(&mut self, label: Option<Label>, look: Look, now: u64) {
        let listens = |look: &Look| look.chip.is_some_and(Chip::listens);
        let thinks = matches!(look.chip, None | Some(Chip::Thinking | Chip::ThinkingLong));
        let worded = self.worded.words.is_some();
        if listens(&look) {
            self.motion.label_now();
            self.swap(label, look);
        } else if listens(&self.worded) || self.label.is_none() || (worded && !thinks) {
            self.motion.label_in(now, 0);
            self.swap(label, look);
        } else {
            let out = if worded { WORDS_OUT } else { CHIP_OUT };
            self.motion.label_in(now, out);
            self.pending = Some((now + out, label));
        }
    }

    pub fn resumes(&self) -> bool {
        self.motion.leaving()
    }

    pub fn leave(&mut self, under: Option<Vec<u8>>, now: u64) {
        if self.motion.leaving() {
            if self.under != under {
                self.solid = under.as_deref().is_some_and(solid);
                self.under = under;
                self.filled = [false; BUFFERS];
            }
            return;
        }
        self.motion.leave(now);
        self.pending = None;
        if self.overlay.look.as_ref().and_then(|look| look.chip).is_some_and(|chip| chip.listens()) {
            self.label = None;
        }
        self.solid = under.as_deref().is_some_and(solid);
        self.under = under;
        self.filled = [false; BUFFERS];
    }

    pub fn leaving(&self) -> bool {
        self.motion.leaving()
    }

    pub fn gone(&self, now: u64) -> bool {
        self.motion.gone(now)
    }

    pub fn opaque(&self, now: u64) -> bool {
        self.solid || self.motion.covers(now)
    }

    pub fn level(&mut self, source: Source, level: u8, at: u64) {
        self.motion.level(source, level, at);
    }

    pub fn filler(&mut self, at: u64, until: u64, levels: Vec<u8>, now: u64) {
        self.motion.filler(at, until, levels, now);
    }

    pub fn due(&self, now: u64) -> bool {
        self.awaiting.is_none_or(|(_, since)| now >= since + FRAME_FALLBACK.as_millis() as u64)
    }

    pub fn wait(&self, now: u64) -> Duration {
        match self.awaiting {
            Some((_, since)) => Duration::from_millis((since + FRAME_FALLBACK.as_millis() as u64).saturating_sub(now)),
            None => BUSY_RETRY,
        }
    }

    pub fn callback(&mut self, serial: u64) {
        if self.awaiting.is_some_and(|(awaited, _)| serial >= awaited) {
            self.awaiting = None;
        }
    }

    pub fn committed(&mut self, serial: u64, now: u64, took: Duration) {
        self.awaiting = Some((serial, now));
        self.worst = self.worst.max(took);
        self.frames += 1;
    }

    pub fn summary(&self) -> String {
        format!("{} frames, the longest {} ms", self.frames, self.worst.as_millis())
    }

    pub fn paint(&mut self, index: usize, target: &mut [u8], now: u64) -> Painted {
        if self.pending.as_ref().is_some_and(|(at, _)| now >= *at) {
            if let (Some((_, label)), Some(look)) = (self.pending.take(), self.overlay.look.clone()) {
                self.swap(label, look);
            }
        }
        let figure = self.motion.figure(now);
        let label = self.label.as_ref().map(|label| (label, figure.label));
        let content = voice_render::content(&figure, self.label.as_ref());
        let full = !self.filled[index] || figure.backdrop < 1.0;
        let damage = if full { Area::WHOLE } else { content.union(self.shown) };
        let repaint = if full { Area::WHOLE } else { content.union(self.drawn[index]) };
        voice_render::paint(&figure, label, self.under.as_deref(), repaint, target);
        if let Some(badge) = &self.badge {
            let alpha = if self.motion.leaving() { figure.backdrop } else { 1.0 };
            voice_render::stamp(badge, alpha, repaint, target);
        }
        self.filled[index] = figure.backdrop >= 1.0;
        self.drawn[index] = content;
        self.shown = if full { Area::WHOLE } else { content };
        let badged = self.badge.is_some() && self.overlay.listening_run.is_none();
        Painted { damage, labelled: badged || label.is_some_and(|(_, alpha)| alpha >= 1.0) }
    }
}

fn solid(picture: &[u8]) -> bool {
    picture.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == u8::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::BACKDROP_IN;
    use crate::voice::{Chip, Look, Pose};
    use crate::voice_render::BUFFER_BYTES;

    fn listening() -> Overlay {
        let look = Look { pose: Pose::Listening, chip: Some(Chip::Listening), words: None };
        Overlay { look: Some(look), badge: None, listening_run: Some(1) }
    }

    fn whole(stage: &mut Stage, at: u64) -> Vec<u8> {
        let mut target = vec![0; BUFFER_BYTES];
        stage.paint(0, &mut target, at);
        target
    }

    #[test]
    fn two_buffers_painted_in_turn_show_what_a_fresh_one_would() {
        let mut stage = Stage::enter(listening(), None, None, 5, 1_000).expect("a look");
        let mut same = Stage::enter(listening(), None, None, 5, 1_000).expect("a look");
        let mut buffers = [vec![7; BUFFER_BYTES], vec![9; BUFFER_BYTES]];
        for frame in 0..90 {
            let at = 1_000 + frame * 33;
            let index = frame as usize % BUFFERS;
            let painted = stage.paint(index, &mut buffers[index], at);
            assert!(buffers[index] == whole(&mut same, at), "frame {frame}");
            same.filled = [false; BUFFERS];
            if at < 1_000 + BACKDROP_IN {
                assert_eq!(painted.damage, Area::WHOLE, "frame {frame}");
            } else if frame > 20 {
                assert!(painted.damage != Area::WHOLE && !painted.damage.is_empty(), "frame {frame}");
            }
        }
    }

    #[test]
    fn a_frame_waits_for_its_callback_but_not_for_ever() {
        let mut stage = Stage::enter(listening(), None, None, 1, 1_000).expect("a look");
        assert!(stage.due(1_000));
        stage.committed(4, 1_000, Duration::from_millis(3));
        assert!(!stage.due(1_050));
        stage.callback(3);
        assert!(!stage.due(1_050));
        stage.callback(4);
        assert!(stage.due(1_050));
        stage.committed(5, 1_050, Duration::from_millis(9));
        assert!(stage.due(1_150));
        assert_eq!(stage.summary(), "2 frames, the longest 9 ms");
    }

    fn showing(chip: Option<Chip>, words: Option<&str>) -> Overlay {
        let pose = if chip.is_some_and(Chip::listens) { Pose::Listening } else { Pose::Thinking };
        let look = Look { pose, chip, words: words.map(str::to_string) };
        Overlay { look: Some(look), badge: None, listening_run: chip.is_some_and(Chip::listens).then_some(1) }
    }

    fn text() -> Option<Label> {
        let mut pixmap = tiny_skia::Pixmap::new(8, 8)?;
        pixmap.fill(tiny_skia::Color::WHITE);
        Label::cut(&pixmap)
    }

    fn label_at(stage: &mut Stage, at: u64) -> f32 {
        whole(stage, at);
        stage.motion.figure(at).label
    }

    #[test]
    fn the_listening_chip_is_there_at_once_and_others_fade() {
        let mut stage = Stage::enter(showing(Some(Chip::Listening), None), text(), None, 1, 1_000).expect("a look");
        assert_eq!(label_at(&mut stage, 1_000), 1.0);
        stage.show(showing(None, Some("lights on")), text(), 2_000);
        assert_eq!(label_at(&mut stage, 2_000), 0.0);
        assert!(label_at(&mut stage, 2_080) > 0.3);
        assert_eq!(label_at(&mut stage, 2_200), 1.0);
        stage.show(showing(Some(Chip::Thinking), None), text(), 3_000);
        assert!(stage.pending.is_some() && label_at(&mut stage, 3_150) > 0.2);
        assert_eq!(label_at(&mut stage, 3_300), 0.0);
        assert!(stage.pending.is_none());
        assert_eq!(label_at(&mut stage, 3_500), 1.0);
        stage.show(showing(Some(Chip::Listening), None), text(), 4_000);
        assert_eq!(label_at(&mut stage, 4_000), 1.0);
        let mut refused = Stage::enter(showing(Some(Chip::Busy), None), text(), None, 1, 1_000).expect("a look");
        assert_eq!(label_at(&mut refused, 1_000), 0.0);
        assert!(label_at(&mut refused, 1_200) < 0.6);
        assert_eq!(label_at(&mut refused, 1_400), 1.0);
    }

    #[test]
    fn a_chip_that_comes_back_after_the_eyes_left_fades_in() {
        let mut stage = Stage::enter(showing(Some(Chip::Busy), None), text(), None, 1, 1_000).expect("a look");
        whole(&mut stage, 3_000);
        stage.leave(None, 3_000);
        whole(&mut stage, 3_320);
        stage.show(showing(Some(Chip::Busy), None), text(), 3_320);
        assert_eq!(label_at(&mut stage, 3_320), 0.0);
        assert_eq!(label_at(&mut stage, 3_720), 1.0);
    }

    #[test]
    fn the_badge_stays_while_the_chip_changes() {
        let mut stage = Stage::enter(showing(Some(Chip::Busy), None), text(), None, 1, 1_000).expect("a look");
        stage.set_badge(text().as_ref());
        let mut target = vec![0; BUFFER_BYTES];
        assert!(stage.paint(0, &mut target, 1_000).labelled);
        assert_eq!(target[..4], [255; 4]);
        stage.show(showing(Some(Chip::Timer), None), text(), 3_000);
        assert!(whole(&mut stage, 3_000)[..4] == [255; 4]);
        stage.set_badge(None);
        assert_eq!(stage.paint(0, &mut target, 3_016).damage, Area::WHOLE);
        assert_ne!(target[..4], [255; 4]);
    }

    #[test]
    fn a_leaving_screen_fades_its_badge_and_confirms_none() {
        let badge = Some(Badge { id: Some(3) });
        let mut stage = Stage::enter(showing(Some(Chip::Busy), None), text(), None, 1, 1_000).expect("a look");
        stage.set_badge(text().as_ref());
        whole(&mut stage, 3_000);
        assert_eq!(stage.confirms(badge), badge);
        stage.leave(None, 3_000);
        assert_eq!(stage.confirms(badge), None);
        assert_eq!(whole(&mut stage, 3_500)[..4], [0; 4]);
    }

    #[test]
    fn another_chip_on_an_early_reopen_waits_for_the_old_one_to_fade() {
        let mut stage = Stage::enter(showing(Some(Chip::Busy), None), text(), None, 1, 1_000).expect("a look");
        whole(&mut stage, 3_000);
        stage.leave(None, 3_000);
        whole(&mut stage, 3_016);
        stage.show(showing(Some(Chip::Timer), None), text(), 3_032);
        assert!(stage.pending.is_some() && label_at(&mut stage, 3_040) > 0.5);
        assert_eq!(label_at(&mut stage, 3_400), 1.0);
    }

    #[test]
    fn a_translucent_picture_below_is_not_opaque() {
        let faded = [0, 0, 0, 128].repeat(BUFFER_BYTES / 4);
        let stage = Stage::enter(listening(), None, Some(faded), 1, 1_000).expect("a look");
        assert!(!stage.opaque(1_100) && stage.opaque(1_000 + BACKDROP_IN));
    }

    #[test]
    fn leaving_over_another_screen_ends_on_its_picture() {
        let mut stage = Stage::enter(listening(), None, None, 1, 1_000).expect("a look");
        whole(&mut stage, 3_000);
        assert!(stage.opaque(3_000));
        let clock = [1, 2, 3, 255].repeat(BUFFER_BYTES / 4);
        stage.leave(Some(clock.clone()), 3_000);
        assert!(stage.leaving() && stage.opaque(3_100) && !stage.gone(3_100));
        assert!(stage.gone(3_600));
        assert!(whole(&mut stage, 3_600) == clock);
    }
}
