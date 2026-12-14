#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::VecDeque;

use crate::voice::Pose;

pub const CENTRE: (f32, f32) = (240.0, 210.0);
pub const EYE_WIDTH: f32 = 60.0;
pub const EYE_HEIGHT: f32 = 108.0;
pub const EYE_SPACING: f32 = 60.0;
pub const LINE_HEIGHT: f32 = 9.0;
const CLOSED: f32 = LINE_HEIGHT / EYE_HEIGHT;

pub const CYAN: [u8; 3] = [34, 211, 238];
const BLUE: [u8; 3] = [10, 132, 255];
const VIOLET: [u8; 3] = [139, 92, 246];
const GREY: [u8; 3] = [148, 163, 184];
const EYE_COLORS: [[u8; 3]; 3] = [[120, 227, 244], [232, 246, 255], [183, 155, 248]];
const EYE_COLORS_GREY: [[u8; 3]; 3] = [[196, 205, 218], [220, 226, 234], [176, 186, 204]];

pub const BACKDROP_IN: u64 = 400;
pub const BACKDROP_OUT_AFTER: u64 = 120;
pub const BACKDROP_OUT: u64 = 350;
const EYES_IN_AFTER: u64 = 40;
const EYES_IN: u64 = 300;
const OPEN_AFTER: u64 = 60;
const OPEN_IN: u64 = 420;
const GLOW_IN: u64 = 360;
const ANTICIPATE: u64 = 60;
const CLOSE_OUT: u64 = 150;
const EYES_OUT_AFTER: u64 = 120;
const WAKING_SINK: f32 = 10.0;
const DROWSY_SINK: f32 = 9.0;
const BLINK_LAG: u64 = 8;
const EYES_OUT: u64 = 170;
const LABEL_IN: u64 = 150;
const LABEL_OUT: u64 = 150;

const BAND_REST: f32 = 0.45;
const BAND_LISTENING: f32 = 0.6;
const BAND_SPEAKING: f32 = 0.3;

const RISE: f32 = -21.0;
const RISE_FOR: u64 = 260;
const SACCADE_FIRST: u64 = 450;
const SACCADE_RESUME: u64 = 250;
const DART: u64 = 190;
const SACCADE_HOLDS: [u64; 4] = [1100, 1450, 950, 1600];
const SACCADE_TARGETS: [f32; 4] = [21.0, -18.0, 10.5, -21.0];
const SACCADE_LAG: i64 = 8;
const SACCADE_GAP: f32 = 4.5;
const SACCADE_DIP: f32 = 3.75;

const FILLER_RISE: f32 = -10.5;
const FILLER_SQUINT: f32 = 0.86;
const FILLER_QUIET: u64 = 150;

const SPRING_FREQUENCY: f32 = 28.0;
const SPRING_DAMPING: f32 = 0.85;
const HALO_ATTACK: f32 = 80.0;
const HALO_RELEASE: f32 = 300.0;
const SOUND_LEAD: u64 = 50;
const LEVEL_BLOCK: u64 = 32;
const LEVEL_KEPT: u64 = 64;
const LEVEL_WIRE: (f32, f32) = (-70.0, -10.0);
const LEVEL_IN: (f32, f32) = (-54.0, -12.0);
const LEVEL_OUT: (f32, f32) = (-46.0, -10.0);
const LEVEL_SHAPE: f32 = 1.35;
const MAX_LEVELS: usize = 128;

const BLINK_CLOSE: u64 = 70;
const BLINK_HOLD: u64 = 24;
const BLINK_OPEN: u64 = 110;
const BLINK_SHUT: f32 = 0.08;
const BLINK_LASTS: u64 = BLINK_CLOSE + BLINK_HOLD + BLINK_OPEN;
const DRIFT: f32 = 0.618;
const LEAN: f32 = 0.14;
pub const ERROR_SQUINT: f32 = 0.36;
const BLINK_POSTPONE: u64 = 300;
const BLINK_TALL_ENOUGH: f32 = 30.0;
const DOUBLE_BLINK_GAP: u64 = 120;
const GLANCE_FOR: u64 = 320;
const FIRST_GLANCE: u64 = 500;
const FACING_REACH: f32 = 10.0;
const FACING_MOST: f32 = 1.8;
const SHAKE: [(f32, u64); 6] = [(-5.0, 90), (14.0, 130), (-12.0, 170), (8.0, 160), (-4.0, 150), (0.0, 140)];
const SHAKE_AFTER: u64 = 90;
const PEEK_FROM: f32 = 0.1;
const PEEK_FOR: f32 = 0.3;
const PEEK_OTHER_EYE: f32 = 0.55;
const LONGEST_STEP: u64 = 100;

#[derive(Clone, Copy, Debug)]
pub enum Ease {
    Enter,
    Exit,
    Move,
    Spring,
    Smooth,
}

impl Ease {
    pub fn at(self, progress: f32) -> f32 {
        let progress = progress.clamp(0.0, 1.0);
        match self {
            Ease::Enter => bezier([0.2, 0.8, 0.2, 1.0], progress),
            Ease::Exit => bezier([0.4, 0.0, 1.0, 1.0], progress),
            Ease::Move => bezier([0.45, 0.0, 0.55, 1.0], progress),
            Ease::Spring => bezier([0.34, 1.56, 0.64, 1.0], progress),
            Ease::Smooth => progress * progress * (3.0 - 2.0 * progress),
        }
    }
}

fn bezier([x1, y1, x2, y2]: [f32; 4], progress: f32) -> f32 {
    if progress <= 0.0 || progress >= 1.0 {
        return progress;
    }
    let curve = |a: f32, b: f32, t: f32| 3.0 * a * (1.0 - t) * (1.0 - t) * t + 3.0 * b * (1.0 - t) * t * t + t * t * t;
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..20 {
        let middle = (low + high) / 2.0;
        if curve(x1, x2, middle) < progress {
            low = middle;
        } else {
            high = middle;
        }
    }
    curve(y1, y2, (low + high) / 2.0)
}

#[derive(Clone, Copy, Debug)]
struct Step {
    start: u64,
    length: u64,
    from: f32,
    to: f32,
    ease: Ease,
}

#[derive(Clone, Debug, Default)]
struct Track {
    base: f32,
    steps: Vec<Step>,
}

impl Track {
    fn at(&self, now: u64) -> f32 {
        let mut value = self.base;
        for step in &self.steps {
            if now < step.start {
                break;
            }
            value = if now >= step.start + step.length {
                step.to
            } else {
                step.from + (step.to - step.from) * step.ease.at((now - step.start) as f32 / step.length as f32)
            };
        }
        value
    }

    fn jump(&mut self, to: f32) {
        self.base = to;
        self.steps.clear();
    }

    fn to(&mut self, start: u64, length: u64, to: f32, ease: Ease) {
        let from = self.at(start);
        self.steps.retain(|step| step.start < start);
        self.steps.push(Step { start, length: length.max(1), from, to, ease });
    }

    fn target(&self) -> f32 {
        self.steps.last().map_or(self.base, |step| step.to)
    }

    fn moving(&self, now: u64) -> bool {
        self.steps.iter().any(|step| now < step.start + step.length && (step.from - step.to).abs() > f32::EPSILON)
    }

    fn prune(&mut self, now: u64) {
        while self.steps.first().is_some_and(|step| now >= step.start + step.length) {
            self.base = self.steps.remove(0).to;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Param {
    Backdrop,
    Eyes,
    Label,
    Open,
    Scale,
    Rise,
    Squint,
    Asymmetry,
    Tilt,
    Raise,
    Dim,
    Grey,
    Band,
    Glow,
    Red,
    Green,
    Blue,
    HaloIn,
    HaloOut,
    HaloRing,
    Glance,
    Bob,
    LevelHeight,
    FillerBob,
    Frozen,
    Sway,
    FloatX,
    FloatY,
    FloatPeriod,
    Breath,
    Widen,
    Rock,
    Pulse,
    PulseSwing,
    PulsePeriod,
    Roll,
    RollPeriod,
    Hop,
    GlanceX,
    GlanceY,
    Turn,
    Cock,
    Peek,
    Shake,
}

const PARAMS: usize = Param::Shake as usize + 1;

#[derive(Clone, Copy, Debug)]
struct Mood {
    float: (f32, f32),
    float_period: f32,
    breath: f32,
    widen: f32,
    rock: f32,
    pulse: (f32, f32),
    pulse_period: f32,
    glance: (f32, f32),
    glance_every: (u64, u64),
    blink_every: (u64, u64),
    roll: (f32, f32),
    turn: f32,
    cock: f32,
    hop: f32,
    asymmetry: f32,
    peek: f32,
}

fn mood(pose: Pose) -> Mood {
    let calm = Mood {
        float: (3.5, 4.5),
        float_period: 3.2,
        breath: 0.035,
        widen: 0.0,
        rock: 0.0,
        pulse: (0.06, 0.12),
        pulse_period: 2.8,
        glance: (10.0, 4.0),
        glance_every: (1200, 2600),
        blink_every: (2600, 5200),
        roll: (2.0, 5.2),
        turn: 0.06,
        cock: 3.0,
        hop: 0.0,
        asymmetry: 0.0,
        peek: 0.0,
    };
    match pose {
        Pose::Wake => calm,
        Pose::Listening => Mood {
            float: (3.0, 4.0),
            breath: 0.045,
            pulse: (0.0, 0.08),
            glance: (15.0, 5.0),
            glance_every: (900, 2200),
            roll: (4.0, 4.6),
            turn: 0.07,
            cock: 4.0,
            asymmetry: 0.06,
            ..calm
        },
        Pose::Thinking => Mood {
            float: (3.0, 4.0),
            float_period: 2.6,
            pulse: (0.05, 0.14),
            pulse_period: 1.8,
            glance: (0.0, 0.0),
            blink_every: (3800, 6500),
            roll: (2.5, 3.4),
            turn: 0.05,
            asymmetry: 0.06,
            ..calm
        },
        Pose::Speaking | Pose::Announcement => Mood {
            float: (5.0, 4.0),
            float_period: 2.6,
            breath: 0.03,
            pulse: (0.0, 0.08),
            glance: (10.0, 4.0),
            glance_every: (900, 2000),
            roll: (4.5, 1.7),
            cock: 4.0,
            ..calm
        },
        Pose::Timer => Mood {
            float: (0.0, 3.5),
            float_period: 1.0,
            breath: 0.035,
            pulse: (0.0, 0.12),
            pulse_period: 1.0,
            roll: (4.0, 1.0),
            turn: 0.04,
            cock: 2.0,
            hop: 14.0,
            ..calm
        },
        Pose::Error => Mood {
            float: (3.0, 6.0),
            float_period: 3.4,
            breath: 0.14,
            pulse: (0.05, 0.12),
            pulse_period: 4.4,
            glance: (12.0, 5.0),
            glance_every: (1400, 2600),
            blink_every: (2400, 4800),
            roll: (3.0, 4.5),
            turn: 0.02,
            asymmetry: 0.03,
            ..calm
        },
        Pose::Unreachable => Mood {
            float: (10.0, 3.0),
            float_period: 4.6,
            breath: 0.1,
            pulse: (0.04, 0.14),
            pulse_period: 3.4,
            glance: (18.0, 9.0),
            glance_every: (900, 1900),
            blink_every: (2800, 5600),
            roll: (5.0, 5.8),
            turn: 0.05,
            asymmetry: 0.04,
            ..calm
        },
        Pose::MicrophoneOff | Pose::VoiceOff => Mood {
            float: (4.0, 6.0),
            float_period: 3.8,
            breath: 0.0,
            widen: 0.1,
            rock: 4.0,
            pulse: (0.0, 0.0),
            pulse_period: 3.8,
            glance: (5.0, 2.0),
            glance_every: (2400, 4200),
            roll: (4.0, 7.6),
            turn: 0.0,
            cock: 4.0,
            peek: 0.3,
            ..calm
        },
        Pose::Busy => Mood {
            float: (2.5, 3.5),
            float_period: 1.4,
            breath: 0.05,
            pulse: (0.05, 0.12),
            pulse_period: 2.0,
            glance: (16.0, 2.0),
            glance_every: (600, 1300),
            hop: 6.0,
            blink_every: (2000, 3800),
            roll: (2.5, 2.8),
            turn: 0.07,
            cock: 4.0,
            asymmetry: 0.05,
            ..calm
        },
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Eye {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub tilt: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Figure {
    pub backdrop: f32,
    pub label: f32,
    pub opacity: f32,
    pub eyes: [Eye; 2],
    pub colors: [[u8; 3]; 3],
    pub band: f32,
    pub glow: [u8; 3],
    pub glow_alpha: f32,
    pub tilted: f32,
    pub halo: f32,
    pub halo_outer: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Microphone,
    Speech,
}

#[derive(Clone, Debug)]
struct Filler {
    at: u64,
    until: u64,
    levels: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Follower {
    value: f32,
    speed: f32,
}

impl Follower {
    fn spring(&mut self, target: f32, seconds: f32) {
        let pull = SPRING_FREQUENCY * SPRING_FREQUENCY * (target - self.value);
        self.speed += (pull - 2.0 * SPRING_DAMPING * SPRING_FREQUENCY * self.speed) * seconds;
        self.value += self.speed * seconds;
    }

    fn slow(&mut self, target: f32, milliseconds: f32) {
        let tau = if target > self.value { HALO_ATTACK } else { HALO_RELEASE };
        self.value += (target - self.value) * (1.0 - (-milliseconds / tau).exp());
    }
}

#[derive(Debug)]
pub struct Motion {
    tracks: [Track; PARAMS],
    pose: Pose,
    born: u64,
    last: u64,
    leaving: Option<u64>,
    seed: u32,
    idle: bool,
    float_phase: f32,
    drift_phase: f32,
    pulse_phase: f32,
    roll_phase: f32,
    sway_since: u64,
    saccade_since: u64,
    saccade_direction: f32,
    frozen: [f32; 2],
    frozen_lean: [f32; 2],
    frozen_dip: f32,
    blink_at: u64,
    blink_since: Option<u64>,
    blink_twice: bool,
    glance_from: (f32, f32),
    glance_to: (f32, f32),
    glance_since: u64,
    glance_at: u64,
    microphone: VecDeque<(u64, u8)>,
    speech: VecDeque<(u64, u8)>,
    filler: Option<Filler>,
    eye_in: Follower,
    eye_out: Follower,
    halo_in: Follower,
    halo_out: Follower,
}

fn wire_to_level(raw: u8, (low, high): (f32, f32)) -> f32 {
    let decibels = LEVEL_WIRE.0 + f32::from(raw) / 255.0 * (LEVEL_WIRE.1 - LEVEL_WIRE.0);
    ((decibels - low) / (high - low)).clamp(0.0, 1.0).powf(LEVEL_SHAPE)
}

fn heard_at(levels: &VecDeque<(u64, u8)>, at: u64) -> Option<u8> {
    levels.iter().rev().find(|(start, _)| *start <= at).filter(|(start, _)| at < start + LEVEL_KEPT).map(|(_, level)| *level)
}

fn lid(elapsed: u64) -> f32 {
    if elapsed >= BLINK_LASTS {
        1.0
    } else if elapsed < BLINK_CLOSE {
        1.0 - (1.0 - BLINK_SHUT) * Ease::Exit.at(elapsed as f32 / BLINK_CLOSE as f32)
    } else {
        let opened = elapsed.saturating_sub(BLINK_CLOSE + BLINK_HOLD) as f32 / BLINK_OPEN as f32;
        BLINK_SHUT + (1.0 - BLINK_SHUT) * Ease::Enter.at(opened)
    }
}

fn peeking(phase: f32) -> f32 {
    let along = (phase - PEEK_FROM) / PEEK_FOR;
    if !(0.0..1.0).contains(&along) {
        return 0.0;
    }
    (along * std::f32::consts::PI).sin().powi(2)
}

fn opens_eyes(pose: Pose) -> bool {
    matches!(pose, Pose::Wake | Pose::Listening | Pose::Announcement | Pose::Timer)
}

fn resting_glow(pose: Pose) -> ([u8; 3], f32) {
    match pose {
        Pose::Wake | Pose::Listening => (CYAN, 0.7),
        Pose::Thinking => (BLUE, 0.7),
        Pose::Speaking | Pose::Announcement => (VIOLET, 0.75),
        Pose::Timer => (VIOLET, 0.7),
        Pose::Error | Pose::Busy => (GREY, 0.5),
        Pose::Unreachable => (GREY, 0.4),
        Pose::MicrophoneOff | Pose::VoiceOff => (GREY, 0.0),
    }
}

impl Motion {
    pub fn new(pose: Pose, seed: u64, now: u64) -> Motion {
        let mut motion = Motion {
            tracks: std::array::from_fn(|_| Track::default()),
            pose,
            born: now,
            last: now,
            leaving: None,
            seed: (seed as u32 ^ (seed >> 32) as u32).wrapping_mul(2_654_435_761) | 1,
            idle: true,
            float_phase: 0.0,
            drift_phase: 0.0,
            pulse_phase: 0.0,
            roll_phase: 0.0,
            sway_since: now,
            saccade_since: now,
            saccade_direction: 1.0,
            frozen: [0.0; 2],
            frozen_lean: [0.0; 2],
            frozen_dip: 0.0,
            blink_at: now + 1800,
            blink_since: None,
            blink_twice: false,
            glance_from: (0.0, 0.0),
            glance_to: (0.0, 0.0),
            glance_since: now,
            glance_at: now + 900,
            microphone: VecDeque::new(),
            speech: VecDeque::new(),
            filler: None,
            eye_in: Follower::default(),
            eye_out: Follower::default(),
            halo_in: Follower::default(),
            halo_out: Follower::default(),
        };
        motion.appear(pose, now);
        motion
    }

    #[cfg(test)]
    pub fn pose(&self) -> Pose {
        self.pose
    }

    pub fn still(pose: Pose) -> Figure {
        let mut motion = Motion::new(pose, 1, 0);
        motion.idle = false;
        motion.settle(10_000);
        motion.figure(10_000)
    }

    fn settle(&mut self, now: u64) {
        for track in &mut self.tracks {
            let target = track.target();
            track.jump(target);
        }
        self.last = now;
        self.saccade_since = now;
        self.blink_at = now + 60_000;
    }

    fn track(&mut self, param: Param) -> &mut Track {
        &mut self.tracks[param as usize]
    }

    fn value(&self, param: Param, now: u64) -> f32 {
        self.tracks[param as usize].at(now)
    }

    fn set(&mut self, param: Param, to: f32, now: u64, length: u64, ease: Ease) {
        self.track(param).to(now, length, to, ease);
    }

    fn set_in(&mut self, param: Param, to: f32, now: u64, length: u64) {
        self.set(param, to, now, length, Ease::Move);
    }

    fn jump(&mut self, param: Param, to: f32) {
        self.track(param).jump(to);
    }

    fn glow_to(&mut self, color: [u8; 3], alpha: f32, now: u64, length: u64) {
        for (param, channel) in [Param::Red, Param::Green, Param::Blue].into_iter().zip(color) {
            self.set_in(param, f32::from(channel), now, length);
        }
        self.set_in(Param::Glow, alpha, now, length);
    }

    fn random(&mut self, below: u64) -> u64 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        u64::from(self.seed) % below.max(1)
    }

    fn appear(&mut self, pose: Pose, now: u64) {
        for track in &mut self.tracks {
            track.jump(0.0);
        }
        let defaults = [
            (Param::Label, 1.0),
            (Param::Scale, 1.0),
            (Param::Squint, 1.0),
            (Param::Raise, 1.0),
            (Param::Dim, 1.0),
            (Param::Band, BAND_REST),
            (Param::Open, 1.0),
        ];
        for (param, value) in defaults {
            self.jump(param, value);
        }
        let (color, alpha) = resting_glow(pose);
        for (param, channel) in [Param::Red, Param::Green, Param::Blue].into_iter().zip(color) {
            self.jump(param, f32::from(channel));
        }
        self.born = now;
        self.pose = pose;
        self.leaving = None;
        self.blink_since = None;
        self.set(Param::Backdrop, 1.0, now, BACKDROP_IN, Ease::Smooth);
        self.apply(pose, None, now);
        if opens_eyes(pose) {
            self.jump(Param::Open, CLOSED);
            self.set(Param::Open, 1.0, now + OPEN_AFTER, OPEN_IN, Ease::Spring);
            if self.tracks[Param::Rise as usize].target() == 0.0 {
                self.jump(Param::Rise, WAKING_SINK);
                self.set(Param::Rise, 0.0, now + OPEN_AFTER + 40, OPEN_IN, Ease::Spring);
            }
            self.jump(Param::Glow, 0.0);
            self.set(Param::Glow, alpha, now + OPEN_AFTER, GLOW_IN, Ease::Enter);
            self.set(Param::Eyes, 1.0, now + EYES_IN_AFTER, EYES_IN, Ease::Smooth);
        } else {
            let open = self.tracks[Param::Open as usize].target();
            for (index, track) in self.tracks.iter_mut().enumerate() {
                if index != Param::Backdrop as usize && index != Param::Eyes as usize {
                    let target = track.target();
                    track.jump(target);
                }
            }
            self.jump(Param::Open, open);
            self.set(Param::Eyes, 1.0, now, BACKDROP_IN, Ease::Smooth);
            match pose {
                Pose::Error => self.shake(1.0, now + EYES_IN),
                Pose::Unreachable => self.shake(0.7, now + EYES_IN),
                Pose::Busy => self.shake(0.6, now + EYES_IN),
                _ => {}
            }
            if pose == Pose::Busy {
                self.jump(Param::Squint, 1.0);
                self.set(Param::Squint, 0.72, now + 80, 100, Ease::Enter);
                self.track(Param::Squint).steps.push(Step { start: now + 180, length: 140, from: 0.72, to: 0.76, ease: Ease::Move });
            }
        }
    }

    pub fn show(&mut self, pose: Pose, now: u64) {
        let fading = self.leaving.is_some();
        if !fading && pose == self.pose {
            return;
        }
        if fading {
            self.advance(now);
            if self.value(Param::Eyes, now) <= 0.001 {
                let backdrop = self.value(Param::Backdrop, now);
                self.appear(pose, now);
                self.label_appear(now);
                self.jump(Param::Backdrop, backdrop);
                self.set(Param::Backdrop, 1.0, now, BACKDROP_IN, Ease::Smooth);
                return;
            }
            self.leaving = None;
            self.set(Param::Backdrop, 1.0, now, BACKDROP_IN, Ease::Smooth);
            self.set(Param::Eyes, 1.0, now, EYES_IN, Ease::Smooth);
            self.set(Param::Label, 1.0, now, LABEL_OUT, Ease::Enter);
        }
        let previous = self.pose;
        self.pose = pose;
        self.apply(pose, Some(previous), now);
    }

    fn freeze_gaze(&mut self, now: u64) {
        let glance = self.value(Param::Glance, now);
        let frozen = self.value(Param::Frozen, now);
        let dip = glance * self.saccade_dip(now) + frozen * self.frozen_dip;
        let saccades = [-1.0_f32, 1.0].map(|side| glance * self.gaze(now, side));
        let sway = self.sway(now);
        for (held, saccade) in self.frozen.iter_mut().zip(saccades) {
            *held = frozen * *held + saccade + sway;
        }
        for (held, saccade) in self.frozen_lean.iter_mut().zip(saccades) {
            *held = frozen * *held + saccade;
        }
        self.frozen_dip = dip;
        self.jump(Param::Glance, 0.0);
        self.jump(Param::Sway, 0.0);
        self.jump(Param::Frozen, 1.0);
    }

    fn rest_the_pose(&mut self, keep_rise: bool, now: u64) {
        self.freeze_gaze(now);
        self.set_in(Param::Scale, 1.0, now, 240);
        if !keep_rise {
            self.set_in(Param::Rise, 0.0, now, 240);
        }
        self.set_in(Param::Tilt, 0.0, now, 90);
        self.set_in(Param::Squint, 1.0, now, 240);
        self.set_in(Param::Asymmetry, 0.0, now, 240);
        self.set_in(Param::Band, BAND_REST, now, 300);
        self.set_in(Param::Grey, 0.0, now, 300);
        self.set_in(Param::Dim, 1.0, now, 240);
        for halo in [Param::HaloIn, Param::HaloOut, Param::HaloRing] {
            self.set(halo, 0.0, now, 200, Ease::Exit);
        }
        self.set_in(Param::Bob, 0.0, now, 200);
        self.set_in(Param::LevelHeight, 0.0, now, 200);
        self.set_in(Param::Frozen, 0.0, now, 240);
        self.set_in(Param::FillerBob, 0.0, now, 200);
        self.set_in(Param::Shake, 0.0, now, 150);
        self.filler = None;
    }

    fn take_mood(&mut self, pose: Pose, now: u64) {
        let mood = mood(pose);
        let values = [
            (Param::FloatX, mood.float.0),
            (Param::FloatY, mood.float.1),
            (Param::FloatPeriod, mood.float_period),
            (Param::Breath, mood.breath),
            (Param::Widen, mood.widen),
            (Param::Rock, mood.rock),
            (Param::Pulse, mood.pulse.0),
            (Param::PulseSwing, mood.pulse.1),
            (Param::PulsePeriod, mood.pulse_period),
            (Param::GlanceX, mood.glance.0),
            (Param::GlanceY, mood.glance.1),
            (Param::Turn, mood.turn),
            (Param::Cock, mood.cock),
            (Param::Roll, mood.roll.0),
            (Param::RollPeriod, mood.roll.1),
            (Param::Hop, mood.hop),
            (Param::Peek, mood.peek),
        ];
        for (param, value) in values {
            if now == self.born {
                self.jump(param, value);
            } else {
                self.set_in(param, value, now, 400);
            }
        }
        self.blink_at = self.blink_at.min(now + mood.blink_every.1);
    }

    fn apply(&mut self, pose: Pose, previous: Option<Pose>, now: u64) {
        let was_open = previous.is_some() && self.value(Param::Open, now) > 0.9;
        let was_tilted = self.value(Param::Tilt, now) > 0.1;
        let rising = previous.is_some() && pose == Pose::Thinking;
        self.rest_the_pose(rising, now);
        self.take_mood(pose, now);
        let (color, alpha) = resting_glow(pose);
        let fade = match pose {
            Pose::Thinking | Pose::Speaking | Pose::Announcement | Pose::Timer => 400,
            _ => 300,
        };
        self.glow_to(color, alpha, now, fade);
        self.set_in(Param::Asymmetry, mood(pose).asymmetry, now, 300);
        match pose {
            Pose::Wake => {
                if was_open {
                    self.set(Param::Raise, 1.1, now, 100, Ease::Enter);
                    self.track(Param::Raise).steps.push(Step { start: now + 100, length: 160, from: 1.1, to: 1.0, ease: Ease::Move });
                }
            }
            Pose::Listening => {
                self.set(Param::Scale, 0.97, now, 80, Ease::Move);
                self.track(Param::Scale).steps.push(Step { start: now + 80, length: 240, from: 0.97, to: 1.06, ease: Ease::Spring });
                self.set_in(Param::Band, BAND_LISTENING, now, 300);
                self.set(Param::HaloIn, 1.0, now, 200, Ease::Enter);
                self.set_in(Param::LevelHeight, 1.0, now, 200);
                self.blink_at = now + 2000 + self.random(2500);
                self.glance_at = now + FIRST_GLANCE;
            }
            Pose::Thinking => {
                let listened = matches!(previous, Some(Pose::Wake | Pose::Listening));
                let dip = if listened { 250 } else { 0 };
                if listened {
                    self.set_in(Param::Rise, 9.0, now, 90);
                    self.track(Param::Rise).steps.push(Step { start: now + 90, length: 160, from: 9.0, to: 0.0, ease: Ease::Move });
                    let from = self.value(Param::Rise, now + dip);
                    self.track(Param::Rise).steps.push(Step { start: now + dip, length: RISE_FOR, from, to: RISE, ease: Ease::Move });
                } else {
                    self.set_in(Param::Rise, RISE, now, RISE_FOR);
                }
                self.saccade_since = now + dip + RISE_FOR + SACCADE_FIRST;
                self.saccade_direction = 1.0;
                self.set_in(Param::Squint, 0.74, now, 300);
                self.jump(Param::Glance, 1.0);
            }
            Pose::Speaking | Pose::Announcement => {
                if previous.is_some() {
                    self.bounce(now);
                }
                self.set_in(Param::Band, BAND_SPEAKING, now, 300);
                self.set(Param::HaloOut, 1.0, now, 240, Ease::Enter);
                self.set_in(Param::Bob, 1.0, now, 240);
            }
            Pose::Timer => {
                self.set(Param::HaloRing, 1.0, now, 300, Ease::Enter);
                self.sway_since = now + if previous.is_none() { OPEN_AFTER + OPEN_IN } else { 0 };
                self.set_in(Param::Sway, 1.0, self.sway_since, 300);
            }
            Pose::Error => {
                self.set(Param::Squint, ERROR_SQUINT, now, 240, Ease::Enter);
                self.set_in(Param::Tilt, 15.0, now + 90, 200);
                self.set_in(Param::Rise, 9.0, now, 240);
                self.set_in(Param::Grey, 1.0, now, 300);
                self.shake(1.0, now);
            }
            Pose::Unreachable => {
                self.set_in(Param::Squint, 0.6, now, 260);
                self.set_in(Param::Dim, 0.6, now, 260);
                self.set_in(Param::Grey, 1.0, now, 300);
                self.shake(0.7, now);
            }
            Pose::MicrophoneOff | Pose::VoiceOff => {
                self.set(Param::Open, CLOSED, now, 200, Ease::Exit);
                self.set_in(Param::Grey, 1.0, now, 300);
            }
            Pose::Busy => {
                self.set_in(Param::Grey, 1.0, now, 300);
                self.set(Param::Squint, 0.72, now, 100, Ease::Enter);
                self.track(Param::Squint).steps.push(Step { start: now + 100, length: 140, from: 0.72, to: 0.76, ease: Ease::Move });
                self.shake(0.6, now);
            }
        }
        if was_tilted && pose != Pose::Error {
            self.set_in(Param::Squint, self.tracks[Param::Squint as usize].target(), now + 90, 240);
        }
        if !matches!(pose, Pose::MicrophoneOff | Pose::VoiceOff) && self.tracks[Param::Open as usize].target() < 1.0 {
            self.set_in(Param::Open, 1.0, now, 200);
        }
    }

    fn shake(&mut self, amount: f32, now: u64) {
        let mut start = now + SHAKE_AFTER;
        for (offset, length) in SHAKE {
            self.set_in(Param::Shake, offset * amount, start, length);
            start += length;
        }
    }

    fn bounce(&mut self, now: u64) {
        self.set(Param::Raise, 0.9, now, 90, Ease::Move);
        self.track(Param::Raise).steps.push(Step { start: now + 90, length: 280, from: 0.9, to: 1.0, ease: Ease::Spring });
    }

    pub fn leave(&mut self, now: u64) {
        if self.leaving.is_some() {
            return;
        }
        self.advance(now);
        self.freeze_gaze(now);
        self.leaving = Some(now);
        self.filler = None;
        let glance = self.glance(now);
        self.glance_from = glance;
        self.glance_to = glance;
        self.set_in(Param::Tilt, 0.0, now, 90);
        let open = self.value(Param::Open, now);
        if open > CLOSED + 0.001 {
            self.set(Param::Open, open * 1.07, now, ANTICIPATE, Ease::Move);
            self.set(Param::Open, CLOSED, now + ANTICIPATE, CLOSE_OUT, Ease::Exit);
            self.set_in(Param::Rise, self.value(Param::Rise, now) + DROWSY_SINK, now, ANTICIPATE + CLOSE_OUT);
            self.set(Param::Eyes, 0.0, now + EYES_OUT_AFTER, EYES_OUT, Ease::Smooth);
        } else {
            self.set(Param::Eyes, 0.0, now, EYES_OUT, Ease::Smooth);
        }
        for halo in [Param::HaloIn, Param::HaloOut, Param::HaloRing, Param::Pulse, Param::PulseSwing] {
            self.set(halo, 0.0, now, 200, Ease::Exit);
        }
        self.set(Param::Label, 0.0, now, LABEL_OUT, Ease::Exit);
        self.set(Param::Backdrop, 0.0, now + BACKDROP_OUT_AFTER, BACKDROP_OUT, Ease::Smooth);
    }

    pub fn leaving(&self) -> bool {
        self.leaving.is_some()
    }

    pub fn gone(&self, now: u64) -> bool {
        self.leaving.is_some_and(|since| now >= since + BACKDROP_OUT_AFTER + BACKDROP_OUT)
    }

    pub fn covers(&self, now: u64) -> bool {
        self.leaving.is_none() && self.value(Param::Backdrop, now) >= 1.0
    }

    pub fn label_shows(&self, now: u64) -> bool {
        self.value(Param::Label, now) > 0.0
    }

    pub fn label_now(&mut self) {
        self.jump(Param::Label, 1.0);
    }

    pub fn label_appear(&mut self, now: u64) {
        self.jump(Param::Label, 0.0);
        self.set(Param::Label, 1.0, now, BACKDROP_IN, Ease::Smooth);
    }

    pub fn label_in(&mut self, now: u64, after_out: u64) {
        if after_out == 0 {
            self.jump(Param::Label, 0.0);
        } else {
            self.set(Param::Label, 0.0, now, after_out, Ease::Exit);
        }
        self.track(Param::Label).steps.push(Step { start: now + after_out, length: LABEL_IN, from: 0.0, to: 1.0, ease: Ease::Enter });
    }

    pub fn level(&mut self, source: Source, level: u8, at: u64) {
        let levels = match source {
            Source::Microphone => &mut self.microphone,
            Source::Speech => &mut self.speech,
        };
        if levels.len() >= MAX_LEVELS {
            levels.pop_front();
        }
        levels.push_back((at, level));
    }

    pub fn microphone_closed(&mut self, now: u64) {
        self.microphone.clear();
        if self.tracks[Param::LevelHeight as usize].target() > 0.0 {
            self.set_in(Param::LevelHeight, 0.0, now, 200);
            self.set(Param::HaloIn, 0.0, now, 200, Ease::Exit);
        }
    }

    pub fn filler(&mut self, at: u64, until: u64, levels: Vec<u8>, now: u64) {
        if self.pose != Pose::Thinking || self.leaving.is_some() || until <= now {
            return;
        }
        let elapsed = now.saturating_sub(self.saccade_since);
        self.freeze_gaze(now);
        if now > self.saccade_since {
            let last = self.saccade_step(elapsed as i64).1;
            self.saccade_direction = -self.saccade_direction * last.signum();
        }
        self.filler = Some(Filler { at, until, levels });
        self.set(Param::Frozen, 0.0, now, 110, Ease::Enter);
        self.set(Param::Rise, FILLER_RISE, now, 110, Ease::Enter);
        self.set_in(Param::Squint, FILLER_SQUINT, now, 140);
        self.set_in(Param::Asymmetry, 0.0, now, 140);
        self.set(Param::FillerBob, 1.0, now, 80, Ease::Enter);
        let back = until + FILLER_QUIET;
        self.track(Param::Rise).steps.push(Step { start: back, length: 300, from: FILLER_RISE, to: RISE, ease: Ease::Move });
        self.track(Param::Squint).steps.push(Step { start: back, length: 300, from: FILLER_SQUINT, to: 0.74, ease: Ease::Move });
        self.track(Param::Asymmetry).steps.push(Step { start: back, length: 300, from: 0.0, to: 0.06, ease: Ease::Move });
        self.track(Param::FillerBob).steps.push(Step { start: back, length: 200, from: 1.0, to: 0.0, ease: Ease::Move });
        self.saccade_since = back + 300 + SACCADE_RESUME;
        self.track(Param::Glance).steps.push(Step { start: back, length: 1, from: 0.0, to: 1.0, ease: Ease::Move });
    }

    fn saccade_step(&self, elapsed: i64) -> (f32, f32, f32) {
        if elapsed < 0 {
            return (0.0, 0.0, 1.0);
        }
        let mut start = 0;
        let mut from = 0.0;
        let mut index = 0;
        loop {
            let to = SACCADE_TARGETS[index % SACCADE_TARGETS.len()];
            let length = (DART + SACCADE_HOLDS[index % SACCADE_HOLDS.len()]) as i64;
            if elapsed < start + length {
                return (from, to, ((elapsed - start) as f32 / DART as f32).min(1.0));
            }
            start += length;
            from = to;
            index += 1;
        }
    }

    fn saccade(&self, elapsed: i64) -> f32 {
        let (from, to, progress) = self.saccade_step(elapsed);
        from + (to - from) * Ease::Enter.at(progress)
    }

    fn saccade_dip(&self, now: u64) -> f32 {
        let (from, to, progress) = self.saccade_step(now as i64 - self.saccade_since as i64);
        if progress < 1.0 && (from - to).abs() > 0.0 {
            SACCADE_DIP * (std::f32::consts::PI * Ease::Enter.at(progress)).sin()
        } else {
            0.0
        }
    }

    fn gaze(&self, now: u64, side: f32) -> f32 {
        let elapsed = now as i64 - self.saccade_since as i64;
        let lead = self.saccade_direction * self.saccade(elapsed);
        let trail = self.saccade_direction * self.saccade(elapsed - SACCADE_LAG);
        if side * (lead - trail) >= 0.0 {
            lead
        } else {
            lead - (lead - trail).clamp(-SACCADE_GAP, SACCADE_GAP)
        }
    }

    fn sway(&self, now: u64) -> f32 {
        let gain = self.value(Param::Sway, now);
        if gain <= 0.0 {
            return 0.0;
        }
        6.0 * gain * (now.saturating_sub(self.sway_since) as f32 / 1000.0 * std::f32::consts::TAU).sin()
    }

    fn glance(&self, now: u64) -> (f32, f32) {
        let progress = Ease::Spring.at(now.saturating_sub(self.glance_since) as f32 / GLANCE_FOR as f32);
        (
            self.glance_from.0 + (self.glance_to.0 - self.glance_from.0) * progress,
            self.glance_from.1 + (self.glance_to.1 - self.glance_from.1) * progress,
        )
    }

    fn look_around(&mut self, now: u64) {
        if now < self.glance_at {
            return;
        }
        let mood = mood(self.pose);
        let amount = (self.value(Param::GlanceX, now), self.value(Param::GlanceY, now));
        self.glance_from = self.glance(now);
        let back = self.glance_to != (0.0, 0.0) && self.random(3) == 0;
        self.glance_to = if back {
            (0.0, 0.0)
        } else {
            let side = if self.glance_to.0 > 0.0 { -1.0 } else { 1.0 };
            let across = amount.0 * (0.55 + self.random(46) as f32 / 100.0);
            let up = amount.1 * (self.random(201) as f32 / 100.0 - 1.0);
            (side * across, up)
        };
        self.glance_since = now;
        self.glance_at = now + mood.glance_every.0 + self.random(mood.glance_every.1 - mood.glance_every.0);
    }

    fn open_height(&self, now: u64) -> f32 {
        EYE_HEIGHT * self.value(Param::Open, now) * self.value(Param::Squint, now)
    }

    fn blinking(&mut self, now: u64) -> [f32; 2] {
        if self.blink_since.is_none() && now >= self.blink_at && self.leaving.is_none() {
            let moving = [Param::Rise, Param::Scale, Param::Open, Param::Squint, Param::Raise, Param::Tilt]
                .into_iter()
                .any(|param| self.tracks[param as usize].moving(now));
            if moving || self.open_height(now) < BLINK_TALL_ENOUGH {
                self.blink_at = now + BLINK_POSTPONE;
            } else {
                self.blink_since = Some(now);
            }
        }
        let Some(since) = self.blink_since else {
            return [1.0; 2];
        };
        let elapsed = now.saturating_sub(since);
        if elapsed >= BLINK_LASTS + BLINK_LAG {
            self.blink_since = None;
            let every = mood(self.pose).blink_every;
            self.blink_twice = !self.blink_twice && self.random(4) == 0;
            self.blink_at = now + if self.blink_twice { DOUBLE_BLINK_GAP } else { every.0 + self.random(every.1 - every.0) };
            return [1.0; 2];
        }
        [lid(elapsed), lid(elapsed.saturating_sub(BLINK_LAG))]
    }

    fn filler_level(&self, at: u64) -> f32 {
        let Some(filler) = &self.filler else {
            return 0.0;
        };
        if at < filler.at || at >= filler.until {
            return 0.0;
        }
        let block = ((at - filler.at) / LEVEL_BLOCK) as usize;
        filler.levels.get(block).map_or(0.0, |raw| wire_to_level(*raw, LEVEL_OUT))
    }

    fn advance(&mut self, now: u64) {
        let elapsed = now.saturating_sub(self.last).min(LONGEST_STEP);
        self.last = now.max(self.last);
        if elapsed == 0 {
            return;
        }
        let seconds = elapsed as f32 / 1000.0;
        self.float_phase = (self.float_phase + seconds / self.value(Param::FloatPeriod, now).max(0.5)).fract();
        self.drift_phase = (self.drift_phase + DRIFT * seconds / self.value(Param::FloatPeriod, now).max(0.5)).fract();
        self.pulse_phase = (self.pulse_phase + seconds / self.value(Param::PulsePeriod, now).max(0.5)).fract();
        self.roll_phase = (self.roll_phase + seconds / self.value(Param::RollPeriod, now).max(0.5)).fract();
        let microphone = heard_at(&self.microphone, now).map_or(0.0, |raw| wire_to_level(raw, LEVEL_IN));
        let speaking = matches!(self.pose, Pose::Speaking | Pose::Announcement | Pose::Timer);
        let heard = |at| if speaking { heard_at(&self.speech, at).map_or(0.0, |raw| wire_to_level(raw, LEVEL_OUT)) } else { 0.0 };
        let ahead = heard(now + SOUND_LEAD) + self.filler_level(now + SOUND_LEAD);
        let present = heard(now);
        let mut left = seconds;
        while left > 0.0 {
            let step = left.min(0.008);
            self.eye_in.spring(microphone, step);
            self.eye_out.spring(ahead.min(1.0), step);
            left -= step;
        }
        self.halo_in.slow(microphone, elapsed as f32);
        self.halo_out.slow(present, elapsed as f32);
        for levels in [&mut self.microphone, &mut self.speech] {
            while levels.front().is_some_and(|(at, _)| at + LEVEL_KEPT + LEVEL_BLOCK < now) {
                levels.pop_front();
            }
        }
    }

    pub fn figure(&mut self, now: u64) -> Figure {
        self.advance(now);
        if self.idle && self.leaving.is_none() {
            self.look_around(now);
        }
        let blink = if self.idle { self.blinking(now) } else { [1.0; 2] };
        let idle = if self.idle { 1.0 } else { 0.0 };
        let tau = std::f32::consts::TAU;
        let (float_sine, float_cosine) = (self.float_phase * tau).sin_cos();
        let pulse_sine = (self.pulse_phase * tau).sin();
        let eye_in = self.eye_in.value.clamp(0.0, 1.0);
        let eye_out = self.eye_out.value.clamp(0.0, 1.0);
        let level_height = self.value(Param::LevelHeight, now);
        let bob = self.value(Param::Bob, now);
        let filler_bob = self.value(Param::FillerBob, now);
        let breath = idle * self.value(Param::Breath, now) * float_cosine * (1.0 - eye_in * level_height);
        let lift = (self.float_phase * tau).sin().abs();
        let stretch = idle * self.value(Param::Hop, now) * (lift - 0.5) / 100.0;
        let taller = 1.0 + 0.12 * eye_in * level_height + 0.15 * eye_out * bob + 0.08 * eye_out * filler_bob + breath + stretch;
        let narrower = 1.0 - 0.05 * eye_in * level_height - 0.06 * eye_out * bob - 0.03 * eye_out * filler_bob
            + idle * self.value(Param::Widen, now) * float_cosine
            - 0.7 * stretch;
        let float =
            (idle * self.value(Param::FloatX, now) * (self.drift_phase * tau).sin(), idle * self.value(Param::FloatY, now) * float_sine);
        let glance = self.glance(now);
        let glance = (idle * glance.0, idle * glance.1);
        let scale = self.value(Param::Scale, now);
        let peek = idle * self.value(Param::Peek, now) * peeking(self.roll_phase);
        let lids = [(blink[0], peek), (blink[1], PEEK_OTHER_EYE * peek)]
            .map(|(lid, peek)| (self.value(Param::Open, now) + peek) * self.value(Param::Raise, now) * lid);
        let squint = self.value(Param::Squint, now);
        let asymmetry = self.value(Param::Asymmetry, now);
        let thinking = self.value(Param::Glance, now);
        let frozen = self.value(Param::Frozen, now);
        let sway = self.sway(now);
        let dip = thinking * self.saccade_dip(now) + frozen * self.frozen_dip;
        let rise = self.value(Param::Rise, now) + dip - 10.5 * eye_out * bob - 4.5 * eye_out * filler_bob;
        let tilt = self.value(Param::Tilt, now);
        let rock = idle * self.value(Param::Rock, now) * float_sine;
        let saccades = [-1.0_f32, 1.0].map(|side| if thinking > 0.0 { thinking * self.gaze(now, side) } else { 0.0 });
        let gaze: [f32; 2] = std::array::from_fn(|eye| saccades[eye] + frozen * self.frozen[eye] + sway);
        let leans: [f32; 2] = std::array::from_fn(|eye| LEAN * (saccades[eye] + frozen * self.frozen_lean[eye]));
        let hop = idle * self.value(Param::Hop, now) * lift;
        let roll = idle * self.value(Param::Roll, now) * (self.roll_phase * tau).sin();
        let shake = self.value(Param::Shake, now);
        let facing = ((glance.0 + (gaze[0] + gaze[1]) / 2.0) / FACING_REACH).clamp(-FACING_MOST, FACING_MOST);
        let turn = facing * self.value(Param::Turn, now);
        let cock = facing * self.value(Param::Cock, now);
        let eyes = [-1.0_f32, 1.0].map(|side| {
            let index = usize::from(side > 0.0);
            let stretch = lids[index];
            let squash = (1.0 + 0.12 * (1.0 - stretch)).clamp(0.94, 1.12);
            let height = EYE_HEIGHT * scale * stretch * (squint - side * asymmetry) * taller * (1.0 + side * turn);
            Eye {
                x: CENTRE.0 + side * EYE_SPACING * scale + gaze[index] + glance.0 + float.0 + shake,
                y: CENTRE.1 + rise + glance.1 + float.1 + side * (roll + leans[index] - cock) - hop,
                width: EYE_WIDTH * scale * narrower * squash * (1.0 + 0.4 * side * turn),
                height: height.max(LINE_HEIGHT),
                tilt: side * tilt + rock,
            }
        });
        let grey = self.value(Param::Grey, now);
        let colors = std::array::from_fn(|stop| {
            std::array::from_fn(|channel| {
                let from = f32::from(EYE_COLORS[stop][channel]);
                (from + (f32::from(EYE_COLORS_GREY[stop][channel]) - from) * grey).round() as u8
            })
        });
        let dim = self.value(Param::Dim, now);
        let shown = self.value(Param::Eyes, now);
        let halo_in = self.value(Param::HaloIn, now);
        let pulse = idle * (self.value(Param::Pulse, now) + self.value(Param::PulseSwing, now) * (0.5 + 0.5 * pulse_sine));
        let halo = halo_in * (0.25 + 0.75 * self.halo_in.value)
            + self.value(Param::HaloOut, now) * (0.15 + 0.6 * self.halo_out.value)
            + self.value(Param::HaloRing, now) * (0.2 + 0.45 * self.halo_out.value)
            + pulse;
        for track in &mut self.tracks {
            track.prune(now);
        }
        let channel = |motion: &Motion, param| motion.value(param, now).round().clamp(0.0, 255.0) as u8;
        Figure {
            backdrop: self.value(Param::Backdrop, now),
            label: self.value(Param::Label, now),
            opacity: (dim * shown).clamp(0.0, 1.0),
            eyes,
            colors,
            band: self.value(Param::Band, now),
            glow: [channel(self, Param::Red), channel(self, Param::Green), channel(self, Param::Blue)],
            glow_alpha: (self.value(Param::Glow, now) * dim * shown * (1.0 + idle * 0.12 * pulse_sine)).clamp(0.0, 1.0),
            tilted: (tilt / 15.0).clamp(0.0, 1.0),
            halo: (halo * shown).clamp(0.0, 1.0),
            halo_outer: 1.0 - halo_in * 0.4 * (1.0 - self.halo_in.value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POSES: [Pose; 11] = [
        Pose::Wake,
        Pose::Listening,
        Pose::Thinking,
        Pose::Speaking,
        Pose::Announcement,
        Pose::Timer,
        Pose::Error,
        Pose::Unreachable,
        Pose::MicrophoneOff,
        Pose::VoiceOff,
        Pose::Busy,
    ];
    const START: u64 = 1_000_000;
    const SECOND: usize = 63;

    fn run(motion: &mut Motion, from: u64, to: u64) -> Vec<Figure> {
        (from..=to).step_by(16).map(|at| motion.figure(at)).collect()
    }

    fn moved(a: &Figure, b: &Figure) -> f32 {
        a.eyes
            .iter()
            .zip(&b.eyes)
            .map(|(a, b)| (a.x - b.x).abs().max((a.y - b.y).abs()).max((a.width - b.width).abs()).max((a.height - b.height).abs()))
            .fold(0.0, f32::max)
    }

    fn stillest(frames: &[Figure]) -> f32 {
        frames
            .windows(SECOND)
            .map(|window| window.iter().map(|frame| moved(&window[0], frame)).fold(0.0, f32::max))
            .fold(f32::MAX, f32::min)
    }

    #[test]
    fn no_pose_ever_stands_still() {
        for pose in POSES {
            for seed in 1..6 {
                let mut motion = Motion::new(pose, seed, START);
                let frames = run(&mut motion, START, START + 30_000);
                let least = stillest(&frames[60..]);
                assert!(least >= 2.5, "{pose:?} seed {seed}: {least} px in a second");
            }
        }
    }

    #[test]
    fn the_eyes_stay_alive_after_any_change_of_pose() {
        for from in POSES {
            for to in POSES {
                let mut motion = Motion::new(from, 4, START);
                run(&mut motion, START, START + 1_500);
                motion.show(to, START + 1_504);
                let frames = run(&mut motion, START + 1_504, START + 8_000);
                let least = stillest(&frames);
                assert!(least >= 2.5, "{from:?} to {to:?}: {least} px in a second");
            }
        }
    }

    #[test]
    fn a_listening_face_cocks_its_head_to_both_sides() {
        let mut motion = Motion::new(Pose::Listening, 2, START);
        let frames = run(&mut motion, START + 16, START + 20_000);
        let taller: Vec<f32> = frames[60..].iter().map(|frame| frame.eyes[1].height - frame.eyes[0].height).collect();
        assert!(taller.iter().any(|difference| *difference > 14.0), "{taller:?}");
        assert!(taller.iter().any(|difference| *difference < -14.0), "{taller:?}");
    }

    #[test]
    fn a_refusal_shakes_the_head_once() {
        for pose in [Pose::Error, Pose::Unreachable, Pose::Busy] {
            let mut motion = Motion::new(Pose::Listening, 1, START);
            run(&mut motion, START, START + 1_000);
            motion.show(pose, START + 1_000);
            let middle: Vec<f32> =
                run(&mut motion, START + 1_000, START + 2_100).iter().map(|frame| (frame.eyes[0].x + frame.eyes[1].x) / 2.0).collect();
            let turns = middle.windows(3).filter(|at| (at[1] - at[0]) * (at[2] - at[1]) < 0.0).count();
            assert!(turns >= 3, "{pose:?}: {turns} turns");
        }
    }

    #[test]
    fn the_eyes_widen_before_they_close_to_leave() {
        let mut motion = Motion::new(Pose::Wake, 1, START);
        motion.blink_at = u64::MAX;
        run(&mut motion, START, START + 2_000);
        let resting = motion.figure(START + 2_000).eyes[0].height;
        motion.leave(START + 2_000);
        let frames = run(&mut motion, START + 2_000, START + 2_208);
        let tallest = frames.iter().map(|frame| frame.eyes[0].height).fold(0.0, f32::max);
        assert!(tallest > resting + 2.0, "{tallest} {resting}");
        assert!(frames.last().expect("frames").eyes[0].height < 20.0);
    }

    #[test]
    fn the_eyes_rise_into_place_when_they_wake() {
        let mut motion = Motion::new(Pose::Wake, 1, START);
        let sunk = motion.figure(START + 16).eyes[0].y;
        let woken = motion.figure(START + 700).eyes[0].y;
        assert!(sunk > woken + 4.0, "{sunk} {woken}");
    }

    #[test]
    fn one_eye_blinks_a_little_after_the_other() {
        let mut motion = Motion::new(Pose::Wake, 1, START);
        run(&mut motion, START, START + 1_000);
        motion.blink_at = START + 1_000;
        let frames = run(&mut motion, START + 1_000, START + 1_200);
        assert!(frames.iter().any(|frame| (frame.eyes[0].height - frame.eyes[1].height).abs() > 10.0));
    }

    #[test]
    fn a_change_of_pose_never_jumps() {
        for from in POSES {
            for to in POSES {
                let mut motion = Motion::new(from, 3, START);
                motion.blink_at = u64::MAX;
                let mut frames = run(&mut motion, START, START + 1_500);
                motion.show(to, START + 1_504);
                frames.extend(run(&mut motion, START + 1_504, START + 3_000));
                for pair in frames.windows(2) {
                    assert!(moved(&pair[0], &pair[1]) <= 34.0, "{from:?} to {to:?}: {}", moved(&pair[0], &pair[1]));
                    assert!((pair[0].opacity - pair[1].opacity).abs() <= 0.12, "{from:?} to {to:?}");
                    assert!((pair[0].backdrop - pair[1].backdrop).abs() <= 0.08, "{from:?} to {to:?}");
                }
            }
        }
    }

    #[test]
    fn the_screen_fades_in_like_the_screensaver() {
        for pose in POSES {
            let mut motion = Motion::new(pose, 1, START);
            let first = motion.figure(START);
            assert_eq!((first.backdrop, first.opacity), (0.0, 0.0), "{pose:?}");
            assert!(!motion.covers(START + BACKDROP_IN - 20), "{pose:?}");
            assert!((motion.figure(START + 200).backdrop - 0.5).abs() < 0.02, "{pose:?}");
            let frames = run(&mut motion, START + 208, START + BACKDROP_IN + 16);
            assert!(frames.windows(2).all(|pair| pair[0].backdrop <= pair[1].backdrop), "{pose:?}");
            assert!(motion.covers(START + BACKDROP_IN), "{pose:?}");
        }
    }

    #[test]
    fn the_screen_leaves_with_the_eyes_first_and_then_the_backdrop() {
        for pose in POSES {
            let mut motion = Motion::new(pose, 1, START);
            run(&mut motion, START, START + 2_000);
            motion.leave(START + 2_000);
            let early = motion.figure(START + 2_100);
            assert_eq!(early.backdrop, 1.0, "{pose:?}");
            assert!(!motion.covers(START + 2_100));
            let frames = run(&mut motion, START + 2_100, START + 2_480);
            assert!(frames.windows(2).all(|pair| pair[0].backdrop >= pair[1].backdrop), "{pose:?}");
            let last = motion.figure(START + 2_470);
            assert_eq!((last.backdrop, last.opacity, last.halo), (0.0, 0.0, 0.0), "{pose:?}");
            assert!(motion.gone(START + 2_470) && !motion.gone(START + 2_460));
        }
    }

    #[test]
    fn a_run_that_comes_while_leaving_goes_on_from_where_it_is() {
        let mut motion = Motion::new(Pose::Speaking, 1, START);
        run(&mut motion, START, START + 2_000);
        motion.leave(START + 2_000);
        let before = motion.figure(START + 2_064);
        motion.show(Pose::Wake, START + 2_064);
        let after = motion.figure(START + 2_080);
        assert!(!motion.leaving());
        assert!((before.backdrop - after.backdrop).abs() < 0.08 && moved(&before, &after) < 12.0);
        let mut late = Motion::new(Pose::Speaking, 1, START);
        run(&mut late, START, START + 2_000);
        late.leave(START + 2_000);
        let before = late.figure(START + 2_300);
        late.show(Pose::Wake, START + 2_300);
        let after = late.figure(START + 2_316);
        assert!((before.backdrop - after.backdrop).abs() < 0.08, "{} {}", before.backdrop, after.backdrop);
    }

    #[test]
    fn an_interrupted_entry_or_exit_never_blinks() {
        for pose in POSES {
            for left_after in [32, 80, 200, 600, 2_000] {
                for back_after in [16, 64, 128, 144, 240, 320, 400] {
                    let mut motion = Motion::new(pose, 3, START);
                    motion.blink_at = u64::MAX;
                    let left = START + left_after;
                    let mut frames = run(&mut motion, START, left);
                    motion.leave(left);
                    frames.extend(run(&mut motion, left, left + back_after));
                    motion.show(Pose::Wake, left + back_after);
                    motion.blink_at = u64::MAX;
                    frames.extend(run(&mut motion, left + back_after, left + back_after + 800));
                    for pair in frames.windows(2) {
                        let case = format!("{pose:?} left after {left_after}, back after {back_after}");
                        assert!((pair[0].backdrop - pair[1].backdrop).abs() <= 0.12, "{case}: backdrop");
                        assert!((pair[0].opacity - pair[1].opacity).abs() <= 0.2, "{case}: opacity");
                        if pair[0].opacity > 0.05 && pair[1].opacity > 0.05 {
                            assert!(moved(&pair[0], &pair[1]) <= 34.0, "{case}: {}", moved(&pair[0], &pair[1]));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_level_that_comes_before_the_speaking_pose_is_kept() {
        let mut motion = Motion::new(Pose::Thinking, 1, START);
        run(&mut motion, START, START + 1_000);
        motion.level(Source::Speech, 200, START + 1_100);
        motion.show(Pose::Speaking, START + 1_008);
        assert_eq!(heard_at(&motion.speech, START + 1_100), Some(200));
    }

    #[test]
    fn a_sleeping_face_peeks_and_dozes_off_again() {
        for pose in [Pose::MicrophoneOff, Pose::VoiceOff] {
            let mut motion = Motion::new(pose, 1, START);
            let frames = run(&mut motion, START, START + 4_000);
            let widest = frames.iter().map(|frame| frame.eyes[0].height).fold(0.0, f32::max);
            assert!((30.0..50.0).contains(&widest), "{pose:?}: {widest}");
            assert!(frames.iter().all(|frame| frame.eyes[1].height <= frame.eyes[0].height + 0.5), "{pose:?}");
            assert!(frames.last().is_some_and(|frame| frame.eyes[0].height < 12.0), "{pose:?}");
        }
    }

    #[test]
    fn a_sleeping_face_has_no_halo() {
        for pose in [Pose::MicrophoneOff, Pose::VoiceOff] {
            let mut motion = Motion::new(pose, 1, START);
            let frames = run(&mut motion, START, START + 8_000);
            assert!(frames.iter().all(|frame| frame.halo == 0.0), "{pose:?}");
            let mut motion = Motion::new(Pose::Speaking, 1, START);
            run(&mut motion, START, START + 1_500);
            motion.show(pose, START + 1_504);
            let frames = run(&mut motion, START + 1_504, START + 9_000);
            assert!(frames[SECOND..].iter().all(|frame| frame.halo == 0.0), "Speaking to {pose:?}");
        }
    }

    #[test]
    fn the_eyes_open_from_lines_and_overshoot_a_little() {
        let mut motion = Motion::new(Pose::Wake, 1, START);
        let first = motion.figure(START + 50);
        assert!(first.eyes[0].height < 12.0, "{}", first.eyes[0].height);
        let tallest = run(&mut motion, START + 50, START + 600).iter().map(|frame| frame.eyes[0].height).fold(0.0, f32::max);
        assert!(tallest > EYE_HEIGHT * 1.04 && tallest < EYE_HEIGHT * 1.2, "{tallest}");
    }

    #[test]
    fn the_eyes_blink() {
        for pose in [Pose::Wake, Pose::Listening, Pose::Thinking, Pose::Speaking, Pose::Error, Pose::Unreachable, Pose::Busy] {
            let mut motion = Motion::new(pose, 2, START);
            let heights: Vec<f32> = run(&mut motion, START + 16, START + 20_000).iter().map(|frame| frame.eyes[0].height).collect();
            let resting = heights[100..].iter().copied().fold(0.0, f32::max);
            let shut = heights[100..].iter().filter(|height| **height < resting * 0.4).count();
            assert!(shut >= 3, "{pose:?}: {shut} shut frames of {resting}");
        }
    }

    #[test]
    fn the_listening_eyes_and_halo_follow_the_microphone() {
        let tallest = |level: u8| {
            let mut motion = Motion::new(Pose::Listening, 1, START);
            run(&mut motion, START, START + 1_000);
            for block in 0..30 {
                motion.level(Source::Microphone, level, START + 1_000 + block * LEVEL_BLOCK);
            }
            let frames = run(&mut motion, START + 1_000, START + 1_500);
            let last = frames.last().copied().expect("frames");
            (last.eyes[0].height, last.halo)
        };
        let (quiet, loud) = (tallest(0), tallest(250));
        assert!(loud.0 > quiet.0 + 8.0, "{quiet:?} {loud:?}");
        assert!(loud.1 > quiet.1 + 0.5, "{quiet:?} {loud:?}");
    }

    #[test]
    fn the_speaking_eyes_lead_the_sound() {
        let mut motion = Motion::new(Pose::Speaking, 1, START);
        run(&mut motion, START, START + 1_000);
        let at = START + 1_200;
        for block in 0..10 {
            motion.level(Source::Speech, 250, at + block * LEVEL_BLOCK);
        }
        let mut still = Motion::new(Pose::Speaking, 1, START);
        run(&mut still, START, START + 1_000);
        let spoken = run(&mut motion, START + 1_016, at + 30);
        let silent = run(&mut still, START + 1_016, at + 30);
        assert!(spoken.last().unwrap().eyes[0].y < silent.last().unwrap().eyes[0].y - 3.0);
    }

    #[test]
    fn a_filler_word_turns_the_thinking_eyes_to_the_person_and_back() {
        let mut motion = Motion::new(Pose::Thinking, 1, START);
        run(&mut motion, START, START + 2_000);
        motion.filler(START + 2_080, START + 2_900, vec![220; 26], START + 2_000);
        let frames = run(&mut motion, START + 2_000, START + 2_600);
        let saying = frames.last().unwrap();
        let middle = (saying.eyes[0].x + saying.eyes[1].x) / 2.0;
        assert!((middle - CENTRE.0).abs() < 5.0, "{middle}");
        assert!(saying.eyes[0].y > CENTRE.1 - 20.0, "{}", saying.eyes[0].y);
        let after = run(&mut motion, START + 2_600, START + 3_600);
        assert!(after.last().unwrap().eyes[0].y < CENTRE.1 - 15.0);
    }

    #[test]
    fn the_error_eyes_tilt_only_once_wider_than_tall() {
        let mut motion = Motion::new(Pose::Listening, 1, START);
        run(&mut motion, START, START + 1_000);
        motion.show(Pose::Error, START + 1_000);
        for frame in run(&mut motion, START + 1_000, START + 2_000) {
            for eye in frame.eyes {
                assert!(eye.tilt.abs() < 3.0 || eye.width > eye.height, "{eye:?}");
            }
        }
        let tilted = motion.figure(START + 2_000);
        assert!(tilted.eyes[0].tilt < -10.0 && tilted.eyes[1].tilt > 10.0);
        assert_eq!(motion.pose(), Pose::Error);
    }

    fn assert_continuous(frames: &[Figure], case: &str) {
        for pair in frames.windows(2) {
            if pair[0].opacity <= 0.05 || pair[1].opacity <= 0.05 {
                continue;
            }
            for (before, after) in pair[0].eyes.iter().zip(&pair[1].eyes) {
                let shift = (before.x - after.x).abs().max((before.y - after.y).abs());
                let opened = (before.height - after.height).abs();
                assert!(shift <= 1.5, "{case}: moved {shift} px in a millisecond");
                assert!(opened <= 5.0, "{case}: opened {opened} px in a millisecond");
            }
        }
    }

    fn every_millisecond(motion: &mut Motion, from: u64, to: u64) -> Vec<Figure> {
        (from..=to).map(|at| motion.figure(at)).collect()
    }

    #[test]
    fn the_eyes_never_jump_when_a_cycle_wraps() {
        for pose in POSES {
            let mut motion = Motion::new(pose, 1, START);
            let frames = every_millisecond(&mut motion, START, START + 16_000);
            assert_continuous(&frames, &format!("{pose:?}"));
        }
    }

    #[test]
    fn a_change_of_pose_keeps_the_eyes_where_they_are() {
        for from in POSES {
            for to in POSES {
                for at in [START + 900, START + 2_100] {
                    let mut motion = Motion::new(from, 3, START);
                    motion.blink_at = u64::MAX;
                    run(&mut motion, START, at - 16);
                    let mut frames = every_millisecond(&mut motion, at - 15, at);
                    motion.show(to, at);
                    frames.extend(every_millisecond(&mut motion, at + 1, at + 700));
                    assert_continuous(&frames, &format!("{from:?} to {to:?} at {}", at - START));
                }
            }
        }
    }

    #[test]
    fn a_blink_goes_on_through_leaving_and_a_change_of_pose() {
        for pose in POSES {
            for into in [20, 70, 100, 150] {
                for leaves in [true, false] {
                    let mut motion = Motion::new(pose, 2, START);
                    motion.blink_at = u64::MAX;
                    run(&mut motion, START, START + 1_984);
                    motion.blink_since = Some(START + 2_000 - into);
                    let mut frames = every_millisecond(&mut motion, START + 1_985, START + 2_000);
                    if leaves {
                        motion.leave(START + 2_000);
                    } else {
                        motion.show(Pose::Thinking, START + 2_000);
                    }
                    frames.extend(every_millisecond(&mut motion, START + 2_001, START + 2_400));
                    assert_continuous(&frames, &format!("{pose:?} {into} ms into a blink, leaves {leaves}"));
                }
            }
        }
    }

    #[test]
    fn a_face_that_cuts_in_refusing_shakes_its_head() {
        for pose in [Pose::Error, Pose::Unreachable, Pose::Busy] {
            let motion = Motion::new(pose, 1, START);
            let widest = (START..START + 1_500).step_by(16).map(|at| motion.value(Param::Shake, at).abs()).fold(0.0, f32::max);
            assert!(widest > 5.0, "{pose:?}: {widest}");
        }
    }

    #[test]
    fn both_eyes_shut_together_in_a_blink() {
        let mut motion = Motion::new(Pose::Wake, 1, START);
        run(&mut motion, START, START + 992);
        motion.blink_at = START + 1_000;
        let frames = every_millisecond(&mut motion, START + 1_000, START + 1_300);
        let apart = frames.iter().map(|frame| (frame.eyes[0].height - frame.eyes[1].height).abs()).fold(0.0, f32::max);
        let together = frames.iter().filter(|frame| frame.eyes.iter().all(|eye| eye.height < 12.0)).count();
        assert!(apart < 32.0, "{apart} px apart");
        assert!(together >= 16, "{together} ms shut together");
    }

    #[test]
    fn the_gaze_stops_when_leaving() {
        let mut motion = Motion::new(Pose::Wake, 1, START);
        motion.glance_at = START + 1_000;
        run(&mut motion, START, START + 1_088);
        motion.leave(START + 1_100);
        assert_ne!(motion.glance(START + 1_100), (0.0, 0.0));
        assert_eq!(motion.glance(START + 1_100), motion.glance(START + 1_400));
    }

    #[test]
    fn a_filler_word_cut_short_keeps_the_eyes_where_they_are() {
        for cut in [30, 90, 400, 1_000] {
            for leaves in [true, false] {
                let mut motion = Motion::new(Pose::Thinking, 1, START);
                motion.blink_at = u64::MAX;
                run(&mut motion, START, START + 1_984);
                motion.filler(START + 2_050, START + 2_900, vec![220; 26], START + 2_000);
                let mut frames = every_millisecond(&mut motion, START + 1_985, START + 2_000 + cut);
                if leaves {
                    motion.leave(START + 2_000 + cut);
                    frames.extend(every_millisecond(&mut motion, START + 2_001 + cut, START + 2_100 + cut));
                    motion.show(Pose::Listening, START + 2_100 + cut);
                    frames.extend(every_millisecond(&mut motion, START + 2_101 + cut, START + 2_600 + cut));
                } else {
                    motion.show(Pose::Speaking, START + 2_000 + cut);
                    frames.extend(every_millisecond(&mut motion, START + 2_001 + cut, START + 2_600 + cut));
                }
                assert_continuous(&frames, &format!("cut after {cut}, leaves {leaves}"));
            }
        }
    }

    #[test]
    fn a_still_pose_is_the_same_every_time() {
        for pose in POSES {
            assert_eq!(Motion::still(pose), Motion::still(pose), "{pose:?}");
        }
    }
}
