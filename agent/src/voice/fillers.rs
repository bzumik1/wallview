use std::sync::Arc;
use std::time::{Duration, Instant};

const DUE_AFTER_STT_END: Duration = Duration::from_millis(400);

pub struct Filler {
    pub text: String,
    pub samples: Arc<[i16]>,
}

pub struct FillerSet {
    pub key: String,
    pub files: Vec<Filler>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    Off,
    NoSet,
    Blocked,
    NotDue,
}

impl Skip {
    pub fn label(self) -> &'static str {
        match self {
            Skip::Off => "off",
            Skip::NoSet => "no_set",
            Skip::Blocked => "blocked",
            Skip::NotDue => "not_due",
        }
    }
}

pub fn filler_due(stt_end: Instant) -> Instant {
    stt_end + DUE_AFTER_STT_END
}

#[derive(Default)]
pub struct FillerRun {
    stt_end: Option<Instant>,
    blocked: bool,
    settled: bool,
    pub played: bool,
    skipped: Option<Skip>,
}

impl FillerRun {
    pub fn stt_ended(&mut self, now: Instant) {
        self.stt_end.get_or_insert(now);
    }

    pub fn block(&mut self) {
        self.blocked = true;
    }

    pub fn skip(&mut self, reason: Skip) {
        self.skipped = Some(reason);
    }

    pub fn skip_reason(&self) -> Skip {
        self.skipped.unwrap_or(if self.blocked || self.played { Skip::Blocked } else { Skip::NotDue })
    }

    pub fn take_due(&mut self, now: Instant) -> bool {
        if self.settled || self.blocked || self.stt_end.map(filler_due).is_none_or(|due| now < due) {
            return false;
        }
        self.settled = true;
        true
    }
}

pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Random {
        Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % bound.max(1) as u64) as usize
    }

    fn shuffle(&mut self, items: &mut [usize]) {
        for last in (1..items.len()).rev() {
            items.swap(last, self.below(last + 1));
        }
    }
}

#[derive(Default)]
pub struct Bag {
    items: Vec<usize>,
    last: Option<usize>,
}

impl Bag {
    pub fn draw(&mut self, set: &FillerSet, random: &mut Random) -> Option<usize> {
        let last = self.last;
        let fresh = |items: &[usize]| items.iter().position(|item| Some(*item) != last);
        let position = fresh(&self.items).or_else(|| {
            self.items = (0..set.files.len()).collect();
            random.shuffle(&mut self.items);
            fresh(&self.items)
        })?;
        let drawn = self.items.remove(position);
        self.last = Some(drawn);
        Some(drawn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(files: usize) -> FillerSet {
        let file = |index: usize| Filler { text: format!("{index}"), samples: Arc::from([0i16; 4]) };
        FillerSet { key: "0123456789abcdef".into(), files: (0..files).map(file).collect() }
    }

    #[test]
    fn a_filler_is_due_once_and_only_while_nothing_blocks_it() {
        let start = Instant::now();
        let at = |milliseconds: u64| start + Duration::from_millis(milliseconds);
        let due = |block_at: Option<u64>| {
            let mut run = FillerRun::default();
            run.stt_ended(at(450));
            (0..3000).step_by(50).filter(|&now| {
                if block_at.is_some_and(|block_at| now >= block_at) {
                    run.block();
                }
                run.take_due(at(now))
            })
            .collect::<Vec<u64>>()
        };
        assert_eq!(due(None), [850]);
        for local_intent_end in [350, 400, 500, 610] {
            assert_eq!(due(Some(local_intent_end)), Vec::<u64>::new(), "{local_intent_end}");
        }
        for gemini_intent_end in [1387, 1500, 1675] {
            assert_eq!(due(Some(gemini_intent_end)), [850], "{gemini_intent_end}");
        }
        assert!(!FillerRun::default().take_due(at(5000)), "no filler without the end of speech to text");
        let mut run = FillerRun::default();
        assert_eq!(run.skip_reason(), Skip::NotDue);
        run.block();
        assert_eq!(run.skip_reason(), Skip::Blocked);
        run.skip(Skip::NoSet);
        assert_eq!(run.skip_reason(), Skip::NoSet);
    }

    #[test]
    fn the_bag_never_repeats_in_a_row_and_plays_every_phrase_once_per_round() {
        let set = set(6);
        let mut bag = Bag::default();
        let mut random = Random::new(7);
        let mut last = None;
        let mut round = Vec::new();
        for _ in 0..1000 {
            if round.len() == set.files.len() {
                round.clear();
            }
            let drawn = bag.draw(&set, &mut random).unwrap();
            assert_ne!(Some(drawn), last);
            assert!(!round.contains(&drawn), "{drawn} twice in {round:?}");
            last = Some(drawn);
            round.push(drawn);
        }
    }

    #[test]
    fn a_set_with_one_phrase_left_in_a_bag_still_does_not_repeat_it() {
        let set = set(2);
        let mut bag = Bag::default();
        let mut random = Random::new(3);
        let drawn: Vec<usize> = (0..20).map(|_| bag.draw(&set, &mut random).unwrap()).collect();
        assert!(drawn.windows(2).all(|pair| pair[0] != pair[1]), "{drawn:?}");
    }
}
