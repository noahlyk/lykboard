//! Analog knobs: pairs of keys that turn something up and down, a step per press and then a rate that follows how
//! deep the keys are. Nothing is classified by time: there is no tap-versus-hold, no delay.
//!
//! Each entry of `KNOBS` is one pair: what its two ends send and which tuning (`TUNES`) it runs. A keymap binds any
//! key to either end (`Action::Knob`, by `code`). Pairs share nothing but the pulse that presses a usage, so their
//! steps take turns.
//!
//! A step is a short press of a consumer usage (volume, brightness) or of a key (the arrows), one wheel notch
//! (scroll; relative, so no press and release), or one step of the board's own LED brightness (nothing is sent to the
//! host; it stops at both ends, and like the other LED keys it changes RAM only: `leds save` keeps it). The keyboard report's other keys are not touched, so a held Shift
//! arrives with a volume step (the OS can bind Shift+VolumeUp to the microphone); while Shift is held the volume pair
//! runs the `mic` tuning.
//!
//! For each pair:
//!
//! - **Press.** Crossing the actuation point is one step, always. The key is up again above its release point (not
//!   when rapid trigger says so, `keep_down`), so noise at actuation gives nothing more.
//! - **Depth.** `Tune::curve(depth)` steps per second: zero down to `zero`, then growing smoothly from zero to `rate`
//!   at `full` (as the `power` of the way there: higher is finer at the shallow end and steeper at the top). Rate
//!   times time is summed; each whole step is sent. A press may be as slow, and rest as long, as it likes in the
//!   shallow part: one step. The mapping is the same every time: no momentum, nothing runs on after the key.
//! - **Onset.** A repeat spins up: the rate is also scaled by `Tune::spin_up`, from 0 as the key enters the repeat zone
//!   (deeper than `zero`) to 1 after `onset` ms (to the power `shape`; `onset` 0: at once). So one tap is one step, and
//!   a held key's next steps come at shrinking gaps. It runs on while the key stays in the zone, whatever the depth
//!   does there, and starts over once the key is back in the shallow part or let go.
//! - **Lifting.** The rate of a rising key is scaled by how its speed compares with the speed its spring returns it
//!   at (`KnobSettings::speeds`, per key): `lift_factor`, close to 1 for a finger in control, falling steeply near
//!   `knee` percent of the spring speed and 0 from there on (the finger has let go). Speed is read over
//!   `KNOB_SPEED_MS`.
//! - **Hold.** A due repeat step (never the press) is sent `hold` ms later. By then a release has shown itself and the
//!   step is dropped with the sum. No step goes out in the first `hold` ms after a key
//!   of the pair starts rising (more than `KNOB_HOLD_FALL` in `KNOB_SPEED_MS`): a spring has cancelled it by then, a
//!   finger easing off has not. So a release is silent unless it begins in the last millisecond before a step.
//! - **Both keys.** One rocker: the net rate is `curve(up) - curve(down)` (the deepest key of each), its sign the
//!   direction. Equal depths, or both shallow, are zero.
//! - **The sum is forgotten** when the net rate is zero, changes sign, or a key is let go.
//! - **Stab** (`Tune::stab`; `KNOB_STAB_RISE` = 0 turns it off everywhere). A very hard stroke adds one step to its
//!   press (part of the press: it goes out even if the key is already on its way up).

use crate::engine::Engine;
use crate::hid::{consumer, key};
use crate::keymap::Keyboard;
use crate::keytable::NUM_KEYS;
use crate::settings::{
    KNOB_FULL_DEPTH, KNOB_HOLD_FALL, KNOB_HOLD_MS, KNOB_KNEE_PERCENT, KNOB_MAX_RATE, KNOB_ONSET_MS,
    KNOB_PULSE_MS, KNOB_SPEED_MS, KNOB_STAB_BASE_MS, KNOB_STAB_MS, KNOB_STAB_RISE, KNOB_ZERO_DEPTH,
    TRAVEL_FULL,
};

/// Press and stab steps of one end that may wait for their turn.
const MAX_OWED: u8 = 4;
/// One step in the accumulator: thousandths of a step per second, times milliseconds.
const STEP: u32 = 1_000_000;
/// The longest gap between scans that is summed.
const MAX_DT_MS: u32 = 10;

/// The two ends of a pair.
pub const UP: usize = 0;
pub const DOWN: usize = 1;

/// How a pair behaves: how a key's depth becomes a repeat rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tune {
    /// No repeat down to this scaled depth.
    pub zero: u16,
    /// `rate` from this depth on.
    pub full: u16,
    /// Steps per second at `full`.
    pub rate: u16,
    /// Shape between them: the way from `zero` to `full` to this power (1 to 4).
    pub power: u8,
    /// A rising key counts as let go from this percentage of its spring-return speed (10 to 100).
    pub knee: u8,
    /// Spin-up time of the repeat in ms, 0: none.
    pub onset: u16,
    /// Its shape, in halves: the share of `onset` that has passed to the power `shape_halves / 2` (2 to 8: linear,
    /// 1.5, square, ... fourth).
    pub shape_halves: u8,
    /// A due repeat step waits this many ms (0 to 10) before it is sent, so that a release can still cancel it. If a
    /// key of the pair is on its way up then, it waits as long again for the release to show (`take`).
    pub hold: u8,
    /// A very hard stroke adds a step.
    pub stab: bool,
}

/// The longest `Tune::onset`.
pub const MAX_ONSET_MS: u16 = 5000;
/// The longest `Tune::hold`.
pub const MAX_HOLD_MS: u8 = 10;
/// The highest `Tune::rate`: a step down and up fits it.
pub const MAX_RATE: u16 = (1000 / (2 * KNOB_PULSE_MS)) as u16;

impl Tune {
    pub const DEFAULT: Self = Self {
        zero: KNOB_ZERO_DEPTH,
        full: KNOB_FULL_DEPTH,
        rate: KNOB_MAX_RATE,
        power: 2,
        knee: KNOB_KNEE_PERCENT,
        onset: KNOB_ONSET_MS,
        shape_halves: 2,
        hold: KNOB_HOLD_MS,
        stab: true,
    };

    /// Repeat rate of a key resting at scaled depth `depth`, in thousandths of a step per second.
    pub const fn curve(self, depth: u16) -> u32 {
        if depth <= self.zero {
            return 0;
        }
        let d = if depth > self.full { self.full } else { depth };
        let x = (d - self.zero) as u64;
        let range = (self.full - self.zero) as u64;
        (self.rate as u64 * 1000 * x.pow(self.power as u32) / range.pow(self.power as u32)) as u32
    }

    /// What is left of the rate for a key that rose by `fall` over the last `KNOB_SPEED_MS`, in 1/1024: `1 - v^4`,
    /// with `v` its speed as a share of `knee` percent of `spring` (units per ms).
    pub const fn lift_factor(self, fall: u16, spring: u8) -> u32 {
        let spring = crate::refs::spring_or_default(spring);
        // both in hundredths of a unit per ms
        let v = fall as u64 * 100 / KNOB_SPEED_MS as u64;
        let cut = spring as u64 * self.knee as u64;
        if v >= cut {
            return 0;
        }
        let r = v * 1024 / cut;
        (1024 - ((r * r * r * r) >> 30)) as u32
    }

    /// What there is of the rate `since` ms after the key entered the repeat zone, in 1/1024.
    pub const fn spin_up(self, since: u32) -> u32 {
        if since >= self.onset as u32 {
            return 1024;
        }
        // the share of the onset that has passed and its square root, both in 1/1024
        let x = since as u64 * 1024 / self.onset as u64;
        let whole = self.shape_halves as u32 / 2;
        let y = x.pow(whole) >> (10 * (whole - 1));
        if self.shape_halves.is_multiple_of(2) {
            y as u32
        } else {
            ((y * (x * 1024).isqrt()) >> 10) as u32
        }
    }

    pub const fn validate(self) -> Result<(), &'static str> {
        if self.zero >= self.full || self.full > TRAVEL_FULL {
            return Err("zero must lie below full, full at most 1000");
        }
        if self.rate == 0 || self.rate > MAX_RATE {
            return Err("rate must be 1..=125 steps per second");
        }
        if self.power == 0 || self.power > 4 {
            return Err("power must be 1..=4");
        }
        if self.knee < 10 || self.knee > 100 {
            return Err("knee must be 10..=100 percent");
        }
        if self.onset > MAX_ONSET_MS || self.shape_halves < 2 || self.shape_halves > 8 {
            return Err("onset must be 0..=5000 ms, shape 1..=4 in halves");
        }
        if self.hold > MAX_HOLD_MS {
            return Err("hold must be 0..=10 ms");
        }
        Ok(())
    }
}

/// Indices into `TUNES`.
pub mod tune {
    pub const VOLUME: usize = 0;
    /// The volume pair while Shift is held.
    pub const MIC: usize = 1;
    pub const BRIGHTNESS: usize = 2;
    pub const SCROLL: usize = 3;
    pub const HSCROLL: usize = 4;
    pub const ARROWS: usize = 5;
    /// The board's own LED brightness.
    pub const LED: usize = 6;
}
pub const NUM_TUNES: usize = 7;
pub const TUNE_NAMES: [&str; NUM_TUNES] = [
    "volume",
    "mic",
    "brightness",
    "scroll",
    "hscroll",
    "arrows",
    "led",
];

/// The default tunings, by `tune` index.
pub const TUNES: [Tune; NUM_TUNES] = [
    Tune::DEFAULT,
    Tune {
        rate: 10,
        ..Tune::DEFAULT
    },
    Tune {
        rate: 10,
        ..Tune::DEFAULT
    },
    Tune {
        zero: 450,
        full: 950,
        rate: 40,
        onset: 300,
        stab: false,
        ..Tune::DEFAULT
    },
    Tune {
        zero: 450,
        full: 950,
        rate: 30,
        onset: 300,
        stab: false,
        ..Tune::DEFAULT
    },
    // arrows: a press is one arrow, the repeat only well down, fine at first and fast at the bottom
    Tune {
        zero: 750,
        full: 950,
        rate: 120,
        power: 3,
        onset: 300,
        shape_halves: 4,
        stab: false,
        ..Tune::DEFAULT
    },
    // the LEDs have 42 fine steps from the bottom to the top (`LedConfig::KNOB_STEP`, 4 each), and the shown brightness
    // glides between them: about 1.5 s for the whole sweep at full depth, one step for a light tap
    Tune {
        rate: 28,
        stab: false,
        ..Tune::DEFAULT
    },
];

/// What one step of one end of a pair is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// A consumer usage, pressed and released.
    Consumer(u16),
    /// A keyboard usage, pressed and released.
    Key(u8),
    /// A wheel notch: positive is away from the user.
    Wheel(i8),
    /// A horizontal notch: positive is right.
    Pan(i8),
    /// A step of the board's LED brightness: positive is brighter.
    Led(i8),
}

/// One pair.
#[derive(Clone, Copy, Debug)]
pub struct Knob {
    /// Its ends, `[UP]` and `[DOWN]` (right and left for the horizontal ones).
    pub out: [Output; 2],
    /// Their names, as `lykboard-calib` spells them, and their key legends.
    pub names: [&'static str; 2],
    pub legends: [&'static str; 2],
    /// Its `tune` index, and the one while Shift is held.
    pub tune: usize,
    pub shift_tune: usize,
}

const fn pair(
    out: [Output; 2],
    names: [&'static str; 2],
    legends: [&'static str; 2],
    tune: usize,
) -> Knob {
    Knob {
        out,
        names,
        legends,
        tune,
        shift_tune: tune,
    }
}

/// Every pair there is. A key's code is `2 * pair + end` (`code`), so new pairs go at the end.
pub const KNOBS: [Knob; 7] = [
    Knob {
        shift_tune: tune::MIC,
        ..pair(
            [
                Output::Consumer(consumer::VOLUME_UP),
                Output::Consumer(consumer::VOLUME_DOWN),
            ],
            ["volup", "voldown"],
            ["Vol+", "Vol-"],
            tune::VOLUME,
        )
    },
    pair(
        [
            Output::Consumer(consumer::BRIGHTNESS_UP),
            Output::Consumer(consumer::BRIGHTNESS_DOWN),
        ],
        ["briup", "bridown"],
        ["Br+", "Br-"],
        tune::BRIGHTNESS,
    ),
    pair(
        [Output::Wheel(1), Output::Wheel(-1)],
        ["scrollup", "scrolldown"],
        ["Scr\u{2191}", "Scr\u{2193}"],
        tune::SCROLL,
    ),
    pair(
        [Output::Pan(1), Output::Pan(-1)],
        ["scrollright", "scrollleft"],
        ["Scr\u{2192}", "Scr\u{2190}"],
        tune::HSCROLL,
    ),
    pair(
        [Output::Key(key::UP), Output::Key(key::DOWN)],
        ["up", "down"],
        ["\u{2191}", "\u{2193}"],
        tune::ARROWS,
    ),
    pair(
        [Output::Key(key::RIGHT), Output::Key(key::LEFT)],
        ["right", "left"],
        ["\u{2192}", "\u{2190}"],
        tune::ARROWS,
    ),
    pair(
        [Output::Led(1), Output::Led(-1)],
        ["ledup", "leddown"],
        ["LED+", "LED-"],
        tune::LED,
    ),
];
pub const NUM_KNOBS: usize = KNOBS.len();

/// The key codes of the pairs' ends.
pub mod codes {
    pub const VOL_UP: u8 = 0;
    pub const VOL_DOWN: u8 = 1;
    pub const BRI_UP: u8 = 2;
    pub const BRI_DOWN: u8 = 3;
    pub const SCROLL_UP: u8 = 4;
    pub const SCROLL_DOWN: u8 = 5;
    pub const SCROLL_RIGHT: u8 = 6;
    pub const SCROLL_LEFT: u8 = 7;
    pub const ARROW_UP: u8 = 8;
    pub const ARROW_DOWN: u8 = 9;
    pub const ARROW_RIGHT: u8 = 10;
    pub const ARROW_LEFT: u8 = 11;
    pub const LED_UP: u8 = 12;
    pub const LED_DOWN: u8 = 13;
}

/// The PC's knobs with a key held (`KnobOut::meter`).
fn host_meters(input: &KnobInput, shift: bool) -> u8 {
    use steno_leds::knob_ui::MeterKnob;
    let held = |code: u8| {
        find(code).is_some_and(|(pair, _)| input.0[pair].held.iter().any(Option::is_some))
    };
    let mut bits = 0;
    let mut set = |k: MeterKnob| {
        if let Some(i) = k.host_index() {
            bits |= 1 << i;
        }
    };
    if held(codes::VOL_UP) {
        set(if shift {
            MeterKnob::Mic
        } else {
            MeterKnob::Volume
        });
    }
    if held(codes::BRI_UP) {
        set(MeterKnob::Display);
    }
    bits
}

/// The pair and the end (`UP`, `DOWN`) of a key code.
pub const fn find(code: u8) -> Option<(usize, usize)> {
    let (k, end) = (code as usize / 2, code as usize % 2);
    if k < NUM_KNOBS { Some((k, end)) } else { None }
}

/// The code of the end called `name` (`Knob::names`).
pub fn by_name(name: &str) -> Option<u8> {
    (0..2 * NUM_KNOBS as u8).find(|&c| self::name(c) == Some(name))
}

/// The name of an end.
pub fn name(code: u8) -> Option<&'static str> {
    find(code).map(|(k, end)| KNOBS[k].names[end])
}

/// Keeps every held knob key down in `down` while it is past its release point. It only ever adds to `down`.
pub fn keep_down(down: &mut [bool; NUM_KEYS], kb: &Keyboard, engine: &Engine) {
    if !kb.knob_active() {
        return;
    }
    for (i, d) in down.iter_mut().enumerate() {
        if kb.is_knob(i) {
            *d |= engine.above_release(i);
        }
    }
}

/// What the keys of one pair ask for this scan.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PairInput {
    /// A key of this end that went down since the last scan. Noted at the key's press, so a tap is never lost.
    pub pressed: [Option<u8>; 2],
    /// The deepest held key of this end and its scaled depth.
    pub held: [Option<(u8, u16)>; 2],
}

/// What the knob keys ask for this scan, per entry of `KNOBS`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KnobInput(pub [PairInput; NUM_KNOBS]);

impl KnobInput {
    /// Nothing pressed, nothing held.
    pub const IDLE: Self = Self(
        [PairInput {
            pressed: [None; 2],
            held: [None; 2],
        }; NUM_KNOBS],
    );

    /// Adds a held key.
    pub fn hold(&mut self, code: u8, key: u8, depth: u16) {
        if let Some((k, end)) = find(code) {
            let held = &mut self.0[k].held[end];
            if held.is_none_or(|(_, d)| depth > d) {
                *held = Some((key, depth));
            }
        }
    }
}

/// The depths of the last `KNOB_STAB_BASE_MS` milliseconds, one snapshot each: where a stroke started.
#[derive(Clone, Copy, Debug)]
struct History {
    depths: [[u16; NUM_KEYS]; KNOB_STAB_BASE_MS],
    next: usize,
    at: u32,
    primed: bool,
}

impl History {
    const fn new() -> Self {
        Self {
            depths: [[0; NUM_KEYS]; KNOB_STAB_BASE_MS],
            next: 0,
            at: 0,
            primed: false,
        }
    }

    /// How far `key` is above the deepest it was in the last `KNOB_SPEED_MS`.
    fn fall(&self, key: usize, depth: u16) -> u16 {
        (1..=KNOB_SPEED_MS + 1)
            .map(|k| self.depths[(self.next + KNOB_STAB_BASE_MS - k) % KNOB_STAB_BASE_MS][key])
            .max()
            .unwrap_or(0)
            .saturating_sub(depth)
    }

    /// The shallowest `key` was.
    fn low(&self, key: usize) -> u16 {
        self.depths.iter().fold(u16::MAX, |lo, d| lo.min(d[key]))
    }

    /// Takes this scan in; returns the milliseconds since the last one.
    const fn push(&mut self, depths: &[u16; NUM_KEYS], now: u32) -> u32 {
        if !self.primed {
            // no past yet: nothing has moved
            self.depths = [*depths; KNOB_STAB_BASE_MS];
            self.primed = true;
            self.at = now;
        }
        let dt = now.wrapping_sub(self.at);
        if dt > 0 {
            self.depths[self.next] = *depths;
            self.next = (self.next + 1) % KNOB_STAB_BASE_MS;
            self.at = now;
        }
        dt
    }
}

/// What the knobs run on: the tunings and every key's spring-return speed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KnobSettings {
    pub tunes: [Tune; NUM_TUNES],
    /// Units of travel per ms a key rises at when let go, by key; 0: not measured (`KNOB_SPRING_SPEED`).
    pub speeds: [u8; NUM_KEYS],
}

impl KnobSettings {
    pub const DEFAULT: Self = Self {
        tunes: TUNES,
        speeds: [0; NUM_KEYS],
    };
}

impl Default for KnobSettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// What the knobs send this scan: `consumer` and `key` are down now (0: none), `wheel` and `pan` are notches to move,
/// `led` the steps of the board's LED brightness.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KnobOut {
    pub consumer: u16,
    pub key: u8,
    pub wheel: i8,
    pub pan: i8,
    pub led: i8,
    /// The deepest held key of each end of the LED brightness pair (`UP`, `DOWN`; scaled depth, 0: none), for the
    /// board's end-of-range blink.
    pub led_held: [u16; 2],
    /// The PC's knobs with a key held, as bits of `steno_leds::knob_ui::MeterKnob::host_index`: the volume pair (the
    /// microphone with Shift held, as its tuning) and the display brightness pair, for the board's meter of their
    /// level.
    pub meter: u8,
}

/// A press whose speed is still being read.
#[derive(Clone, Copy, Debug)]
struct Stab {
    end: usize,
    key: usize,
    base: u16,
    peak: u16,
    at: u32,
}

/// The running state of one pair.
#[derive(Clone, Copy, Debug)]
struct Pair {
    /// The sum towards the next repeat step, and its direction (`UP`, `DOWN`).
    sum: u32,
    dir: usize,
    /// A repeat step that is due and not sent yet: since when.
    due: Option<u32>,
    /// Since when a held key of the pair has been on its way up.
    lifting: Option<u32>,
    /// Whether a key was held at each end.
    held: [bool; 2],
    /// Since when the key at each end has been in the repeat zone.
    entered: [Option<u32>; 2],
    /// Press and stab steps to send.
    owed: [u8; 2],
    stab: Option<Stab>,
}

impl Pair {
    const IDLE: Self = Self {
        sum: 0,
        dir: UP,
        due: None,
        lifting: None,
        held: [false; 2],
        entered: [None; 2],
        owed: [0; 2],
        stab: None,
    };

    fn owe(&mut self, end: usize) {
        self.owed[end] = (self.owed[end] + 1).min(MAX_OWED);
    }

    fn presses(
        &mut self,
        input: &PairInput,
        depths: &[u16; NUM_KEYS],
        history: &History,
        now: u32,
    ) {
        for (end, key) in input.pressed.into_iter().enumerate() {
            let Some(key) = key.map(usize::from) else {
                continue;
            };
            self.owe(end);
            let depth = depths[key];
            let base = if history.primed {
                history.low(key).min(depth)
            } else {
                depth
            };
            self.stab = (KNOB_STAB_RISE > 0).then_some(Stab {
                end,
                key,
                base,
                peak: depth,
                at: now,
            });
        }
    }

    fn read_stab(&mut self, depths: &[u16; NUM_KEYS], enabled: bool, now: u32) {
        let Some(mut s) = self.stab else {
            return;
        };
        s.peak = s.peak.max(depths[s.key]);
        if now.wrapping_sub(s.at) < KNOB_STAB_MS {
            self.stab = Some(s);
            return;
        }
        self.stab = None;
        if enabled && s.peak - s.base >= KNOB_STAB_RISE {
            self.owe(s.end);
        }
    }

    /// Adds `dt` milliseconds of the net rate.
    fn sum_up(
        &mut self,
        input: &PairInput,
        tune: Tune,
        speeds: &[u8; NUM_KEYS],
        history: &History,
        dt: u32,
        now: u32,
    ) {
        let held = input.held.map(|h| h.is_some());
        let let_go = (0..2).any(|e| self.held[e] && !held[e]);
        self.held = held;
        let mut rates = [0; 2];
        for ((rate, entered), held) in rates.iter_mut().zip(&mut self.entered).zip(input.held) {
            let Some((key, depth)) = held.filter(|&(_, d)| d > tune.zero) else {
                *entered = None;
                continue;
            };
            let key = usize::from(key);
            let since = now.wrapping_sub(*entered.get_or_insert(now));
            let factor = tune.lift_factor(history.fall(key, depth), speeds[key]);
            *rate = tune.curve(depth) * tune.spin_up(since) / 1024 * factor / 1024;
        }
        let [up, down] = rates;
        let dir = if down > up { DOWN } else { UP };
        let net = up.abs_diff(down);
        if let_go || net == 0 || dir != self.dir {
            self.sum = 0;
            self.due = None;
        }
        self.dir = dir;
        let rising = input
            .held
            .iter()
            .flatten()
            .any(|&(key, depth)| history.fall(usize::from(key), depth) > KNOB_HOLD_FALL);
        self.lifting = rising.then(|| self.lifting.unwrap_or(now));
        if !let_go {
            // never more than one whole step in store
            self.sum = (self.sum + net * dt).min(2 * STEP - 1);
            if self.sum >= STEP && self.due.is_none() {
                // the fraction stays, so the rate and the step times come out right
                self.sum -= STEP;
                self.due = Some(now);
            }
        }
    }

    /// Takes the end to step next, if one is due: a press at once, a repeat after its `hold`.
    fn take(&mut self, hold: u8, now: u32) -> Option<usize> {
        if let Some(end) = (0..2).find(|&e| self.owed[e] > 0) {
            self.owed[end] -= 1;
            return Some(end);
        }
        let hold = u32::from(hold);
        let rising = self.lifting.is_some_and(|t| now.wrapping_sub(t) < hold);
        if now.wrapping_sub(self.due?) < hold || rising {
            return None;
        }
        self.due = None;
        Some(self.dir)
    }
}

/// Turns the held knob keys into steps. One `step` per scan.
#[derive(Clone, Copy, Debug)]
pub struct Knobs {
    history: History,
    pairs: [Pair; NUM_KNOBS],
    /// The usage that is down, since when.
    down: Option<(Output, u32)>,
    /// When the last step came up; `None` once the gap is over.
    up_since: Option<u32>,
    /// The pair whose turn it is.
    turn: usize,
    /// How long a step is down, and up after: `KNOB_PULSE_MS` on USB, the link's interval over a slower one.
    pulse_ms: u32,
}

impl Default for Knobs {
    fn default() -> Self {
        Self::new()
    }
}

impl Knobs {
    pub const fn new() -> Self {
        Self {
            history: History::new(),
            pairs: [Pair::IDLE; NUM_KNOBS],
            down: None,
            up_since: None,
            turn: 0,
            pulse_ms: KNOB_PULSE_MS,
        }
    }

    pub const fn reset(&mut self) {
        let pulse_ms = self.pulse_ms;
        *self = Self::new();
        self.pulse_ms = pulse_ms;
    }

    /// Steps stay down, and apart, at least `ms` (never less than `KNOB_PULSE_MS`). The repeat rate is capped by it:
    /// steps that cannot go out are dropped, not saved up, so nothing runs on after the key.
    pub const fn set_pulse_ms(&mut self, ms: u32) {
        self.pulse_ms = if ms > KNOB_PULSE_MS {
            ms
        } else {
            KNOB_PULSE_MS
        };
    }

    /// One scan at time `now` (milliseconds), after the engine's, with Shift held or not.
    pub fn step(
        &mut self,
        input: &KnobInput,
        engine: &Engine,
        settings: &KnobSettings,
        shift: bool,
        now: u32,
    ) -> KnobOut {
        let depths = engine.scaled();
        let tune = KNOBS.map(|k| settings.tunes[if shift { k.shift_tune } else { k.tune }]);
        for ((pair, i), t) in self.pairs.iter_mut().zip(&input.0).zip(tune) {
            pair.presses(i, depths, &self.history, now);
            pair.read_stab(depths, t.stab, now);
        }
        let dt = self.history.push(depths, now).min(MAX_DT_MS);
        for ((pair, i), t) in self.pairs.iter_mut().zip(&input.0).zip(tune) {
            pair.sum_up(i, t, &settings.speeds, &self.history, dt, now);
        }
        let mut out = KnobOut::default();
        if let Some((pair, _)) = find(codes::LED_UP) {
            out.led_held = input.0[pair].held.map(|h| h.map_or(0, |(_, d)| d.max(1)));
        }
        out.meter = host_meters(input, shift);
        let hold = tune.map(|t| t.hold);
        self.notches(hold, &mut out, now);
        self.pulse(hold, now);
        match self.down {
            Some((Output::Consumer(u), _)) => out.consumer = u,
            Some((Output::Key(u), _)) => out.key = u,
            _ => {}
        }
        out
    }

    /// The wheel and LED pairs: a step is a count, not a press, so it goes out at once.
    fn notches(&mut self, hold: [u8; NUM_KNOBS], out: &mut KnobOut, now: u32) {
        for (k, (pair, knob)) in self.pairs.iter_mut().zip(&KNOBS).enumerate() {
            if matches!(knob.out[UP], Output::Consumer(_) | Output::Key(_)) {
                continue;
            }
            while let Some(end) = pair.take(hold[k], now) {
                match knob.out[end] {
                    Output::Wheel(n) => out.wheel = out.wheel.saturating_add(n),
                    Output::Pan(n) => out.pan = out.pan.saturating_add(n),
                    Output::Led(n) => out.led = out.led.saturating_add(n),
                    Output::Consumer(_) | Output::Key(_) => {}
                }
            }
        }
    }

    /// Ends the step that is down, and starts the next one that is due: the pairs take turns.
    fn pulse(&mut self, hold: [u8; NUM_KNOBS], now: u32) {
        if let Some((_, since)) = self.down
            && now.wrapping_sub(since) >= self.pulse_ms
        {
            self.down = None;
            self.up_since = Some(now);
        }
        if self
            .up_since
            .is_some_and(|t| now.wrapping_sub(t) >= self.pulse_ms)
        {
            self.up_since = None;
        }
        if self.down.is_some() || self.up_since.is_some() {
            return;
        }
        for n in 0..NUM_KNOBS {
            let k = (self.turn + n) % NUM_KNOBS;
            if let Some(end) = self.pairs[k].take(hold[k], now) {
                self.down = Some((KNOBS[k].out[end], now));
                self.turn = (k + 1) % NUM_KNOBS;
                return;
            }
        }
    }
}

const _: () = {
    let mut t = 0;
    while t < NUM_TUNES {
        assert!(TUNES[t].validate().is_ok(), "a default tuning");
        t += 1;
    }
    assert!(KNOB_SPEED_MS >= 1 && KNOB_SPEED_MS < KNOB_STAB_BASE_MS);
};
