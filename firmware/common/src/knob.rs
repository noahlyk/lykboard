//! Analog knobs: pairs of keys that turn something up and down, a step per press and then a rate that follows how
//! deep the keys are. Nothing is classified by time: there is no tap-versus-hold, no delay.
//!
//! Each entry of `KNOBS` is one pair: the usage of its up end, of its down end, and its curve. A keymap binds any key
//! to either usage (`Action::Knob`). Pairs share nothing but the consumer report's one slot, so their steps take turns.
//! The default curve and the other numbers are `KNOB_*` in `settings`.
//!
//! The step goes out in the consumer report; the keyboard report is not touched, so a held Shift arrives with it
//! (the OS can bind Shift+VolumeUp to the microphone).
//!
//! For each pair:
//!
//! - **Press.** Crossing the actuation point is one step, always. The key is up again above its release point (not
//!   when rapid trigger says so, `keep_down`), so noise at actuation gives nothing more.
//! - **Depth.** `Curve::rate(depth)` steps per second: zero down to `zero` (about half travel), then growing smoothly
//!   from zero to `max_rate` at `full`. Rate times time is summed; each whole step is sent. A press may be as slow,
//!   and rest as long, as it likes in the shallow part: one step.
//! - **Both keys.** One rocker: the net rate is `rate(up) - rate(down)` (the deepest key of each), its sign the
//!   direction. Equal depths, or both shallow, are zero.
//! - **The sum is forgotten** when the net rate is zero, changes sign, or a key is let go.
//! - **Rising keys are silent.** Each held key has a gate (`Gate`). It closes when the key is more than
//!   `KNOB_NOISE` above the deepest it was, and opens when the key goes down by that much again, or has not risen
//!   further for `KNOB_SETTLE_MS`: the rate is then that of the new depth. While either key's gate is closed the
//!   pair sums nothing and sends no repeat step. So letting go sends nothing. The limits: a step due within the
//!   first `KNOB_NOISE` of a lift still goes out, and a lift slower than one depth unit in `KNOB_SETTLE_MS` counts
//!   as holding.
//! - **Stab** (optional, `KNOB_STAB_RISE` = 0 turns it off). A very hard stroke adds one step to its press (part of
//!   the press: it goes out even if the key is already on its way up).
//!
//! A scroll wheel would be another kind of output (relative notches on the mouse interface, no press and release);
//! only consumer usages are done here.

use crate::engine::Engine;
use crate::hid::consumer;
use crate::keymap::Keyboard;
use crate::keytable::NUM_KEYS;
use crate::settings::{
    KNOB_FULL_DEPTH, KNOB_MAX_RATE, KNOB_NOISE, KNOB_PULSE_MS, KNOB_SETTLE_MS, KNOB_STAB_BASE_MS,
    KNOB_STAB_MS, KNOB_STAB_RISE, KNOB_ZERO_DEPTH,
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

/// How a key's depth becomes a repeat rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Curve {
    /// No repeat down to this scaled depth.
    pub zero: u16,
    /// `max_rate` from this depth on.
    pub full: u16,
    /// Steps per second.
    pub max_rate: u32,
}

impl Curve {
    pub const DEFAULT: Self = Self {
        zero: KNOB_ZERO_DEPTH,
        full: KNOB_FULL_DEPTH,
        max_rate: KNOB_MAX_RATE,
    };

    /// Repeat rate of a key at scaled depth `depth`, in thousandths of a step per second: the square of the way from
    /// `zero` to `full`.
    pub const fn rate(&self, depth: u16) -> u32 {
        if depth <= self.zero {
            return 0;
        }
        let d = if depth > self.full { self.full } else { depth };
        let x = (d - self.zero) as u32;
        let range = (self.full - self.zero) as u32;
        // u64: an override may have a high rate over a wide range
        (self.max_rate as u64 * 1000 * (x * x) as u64 / (range * range) as u64) as u32
    }

    const fn valid(self) -> bool {
        // a step down and up fits the fastest repeat
        self.zero < self.full && self.max_rate > 0 && 2 * KNOB_PULSE_MS * self.max_rate <= 1000
    }
}

/// One pair.
#[derive(Clone, Copy, Debug)]
pub struct Knob {
    /// The consumer usages of its ends, `[UP]` and `[DOWN]`.
    pub usages: [u16; 2],
    /// Their names, as `lykboard-calib` spells them.
    pub names: [&'static str; 2],
    pub curve: Curve,
}

/// Every pair there is. Another one is another entry; give it its own `curve` if the default does not suit it.
pub const KNOBS: [Knob; 2] = [
    Knob {
        usages: [consumer::VOLUME_UP, consumer::VOLUME_DOWN],
        names: ["volup", "voldown"],
        curve: Curve::DEFAULT,
    },
    Knob {
        usages: [consumer::BRIGHTNESS_UP, consumer::BRIGHTNESS_DOWN],
        names: ["briup", "bridown"],
        curve: Curve::DEFAULT,
    },
];
pub const NUM_KNOBS: usize = KNOBS.len();

/// The pair and the end (`UP`, `DOWN`) that send `usage`.
pub const fn find(usage: u16) -> Option<(usize, usize)> {
    let mut k = 0;
    while k < NUM_KNOBS {
        let mut end = 0;
        while end < 2 {
            if KNOBS[k].usages[end] == usage {
                return Some((k, end));
            }
            end += 1;
        }
        k += 1;
    }
    None
}

/// The usage called `name` (`Knob::names`).
pub fn by_name(name: &str) -> Option<u16> {
    KNOBS
        .iter()
        .flat_map(|k| k.names.into_iter().zip(k.usages))
        .find_map(|(n, u)| (n == name).then_some(u))
}

/// The name of `usage`.
pub fn name(usage: u16) -> Option<&'static str> {
    find(usage).map(|(k, end)| KNOBS[k].names[end])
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
    pub fn hold(&mut self, usage: u16, key: u8, depth: u16) {
        if let Some((k, end)) = find(usage) {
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

/// Whether a held key is on its way up.
#[derive(Clone, Copy, Debug)]
struct Gate {
    key: u8,
    closed: bool,
    /// Open: the deepest the key has been. Closed: the shallowest.
    mark: u16,
    /// Closed: when `mark` was last passed.
    since: u32,
}

impl Gate {
    /// The gate after this scan; `gate` is the one of the last scan.
    const fn next(gate: Option<Self>, key: u8, depth: u16, now: u32) -> Self {
        let fresh = Self {
            key,
            closed: false,
            mark: depth,
            since: now,
        };
        let Some(mut g) = gate else {
            return fresh;
        };
        if g.key != key {
            return fresh;
        }
        if !g.closed {
            if depth.saturating_add(KNOB_NOISE) < g.mark {
                g.closed = true;
                g.mark = depth;
                g.since = now;
            } else if depth > g.mark {
                g.mark = depth;
            }
        } else if depth < g.mark {
            g.mark = depth;
            g.since = now;
        } else if depth > g.mark.saturating_add(KNOB_NOISE)
            || now.wrapping_sub(g.since) >= KNOB_SETTLE_MS
        {
            return fresh;
        }
        g
    }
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
    /// The gate of the key held at each end; `None`: no key.
    gate: [Option<Gate>; 2],
    /// Press and stab steps to send.
    owed: [u8; 2],
    stab: Option<Stab>,
}

impl Pair {
    const IDLE: Self = Self {
        sum: 0,
        dir: UP,
        gate: [None; 2],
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

    fn read_stab(&mut self, depths: &[u16; NUM_KEYS], now: u32) {
        let Some(mut s) = self.stab else {
            return;
        };
        s.peak = s.peak.max(depths[s.key]);
        if now.wrapping_sub(s.at) < KNOB_STAB_MS {
            self.stab = Some(s);
            return;
        }
        self.stab = None;
        if s.peak - s.base >= KNOB_STAB_RISE {
            self.owe(s.end);
        }
    }

    /// Adds `dt` milliseconds of the net rate.
    fn sum_up(&mut self, input: &PairInput, curve: Curve, dt: u32, now: u32) {
        let let_go = (0..2).any(|e| self.gate[e].is_some() && input.held[e].is_none());
        for (gate, held) in self.gate.iter_mut().zip(input.held) {
            *gate = held.map(|(key, depth)| Gate::next(*gate, key, depth, now));
        }
        let [up, down] = input.held.map(|h| h.map_or(0, |(_, d)| curve.rate(d)));
        let dir = if down > up { DOWN } else { UP };
        let net = up.abs_diff(down);
        if let_go || net == 0 || dir != self.dir {
            self.sum = 0;
        }
        self.dir = dir;
        if !let_go && !self.rising() {
            // never more than one step in store
            self.sum = (self.sum + net * dt).min(STEP);
        }
    }

    /// A held key's gate is closed.
    fn rising(&self) -> bool {
        self.gate.iter().flatten().any(|g| g.closed)
    }

    /// Takes the end to step next, if one is due.
    fn take(&mut self) -> Option<usize> {
        if let Some(end) = (0..2).find(|&e| self.owed[e] > 0) {
            self.owed[end] -= 1;
            Some(end)
        } else if self.sum >= STEP && !self.rising() {
            self.sum = 0;
            Some(self.dir)
        } else {
            None
        }
    }
}

/// Turns the held knob keys into consumer presses and releases. One `step` per scan.
#[derive(Clone, Copy, Debug)]
pub struct Knobs {
    history: History,
    pairs: [Pair; NUM_KNOBS],
    /// The usage that is down, since when.
    down: Option<(u16, u32)>,
    /// When the last step came up; `None` once the gap is over.
    up_since: Option<u32>,
    /// The pair whose turn it is.
    turn: usize,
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
        }
    }

    pub const fn reset(&mut self) {
        *self = Self::new();
    }

    /// One scan at time `now` (milliseconds), after the engine's: the usage that is down now, 0 for none.
    pub fn step(&mut self, input: &KnobInput, engine: &Engine, now: u32) -> u16 {
        let depths = engine.scaled();
        for (pair, i) in self.pairs.iter_mut().zip(&input.0) {
            pair.presses(i, depths, &self.history, now);
            pair.read_stab(depths, now);
        }
        let dt = self.history.push(depths, now).min(MAX_DT_MS);
        for ((pair, i), knob) in self.pairs.iter_mut().zip(&input.0).zip(&KNOBS) {
            pair.sum_up(i, knob.curve, dt, now);
        }
        self.pulse(now);
        self.down.map_or(0, |(u, _)| u)
    }

    /// Ends the step that is down, and starts the next one that is due: the pairs take turns.
    fn pulse(&mut self, now: u32) {
        if let Some((_, since)) = self.down
            && now.wrapping_sub(since) >= KNOB_PULSE_MS
        {
            self.down = None;
            self.up_since = Some(now);
        }
        if self
            .up_since
            .is_some_and(|t| now.wrapping_sub(t) >= KNOB_PULSE_MS)
        {
            self.up_since = None;
        }
        if self.down.is_some() || self.up_since.is_some() {
            return;
        }
        for n in 0..NUM_KNOBS {
            let k = (self.turn + n) % NUM_KNOBS;
            if let Some(end) = self.pairs[k].take() {
                self.down = Some((KNOBS[k].usages[end], now));
                self.turn = (k + 1) % NUM_KNOBS;
                return;
            }
        }
    }
}

const _: () = {
    let mut k = 0;
    while k < NUM_KNOBS {
        assert!(KNOBS[k].curve.valid(), "a knob's curve");
        k += 1;
    }
    assert!(KNOB_STAB_BASE_MS >= 1);
};
