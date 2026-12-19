//! The depth-stroke engine: an evidence model for which steno keys are in a stroke and when it ends.
//!
//! Deterministic: the same depths at the same times with the same settings give the same strokes, always. No clock but
//! the one passed in, no random numbers, no learning unless `adapt` is on. Plain words: `docs/USAGE.md`
//! ("Depth strokes"), the maintainers' note: `firmware/docs/depth-strokes.md`. The explainer page
//! `docs/steno-depth-explainer.html` runs a port of [`DepthStroke::step`] (kept in step by `tests/golden.rs`).
//!
//! # Per key, a state machine with hysteresis
//!
//! `Idle` -> `Candidate` (past `brush_depth` of its reach: evidence starts to count) -> `Down` (evidence passed the
//! acceptance line: the key is in the stroke) -> `Rising` (it fell `fall_margin` below its peak at `commit_velocity`
//! or faster and stayed falling; a rebound cancels it) -> `Latched`/`Idle` (committed with its stroke, held keys wait
//! until they come back up). A candidate that drops back is a graze and leaves nothing.
//!
//! # Evidence
//!
//! `E = n + speed bonus + dwell`, in thousandths:
//! - `n`: the deepest depth of the press as a fraction of that key's *reach* (the depth it normally gets to; a stretch
//!   key's is below 100 %), at most 1000.
//! - speed bonus: `v_gain` x the fastest the key came down (as a fraction of its reach per ms, at most 100), at most
//!   [`VEL_BONUS_CAP`]. A fast, firm press that stops short counts; a slow drift gains nothing.
//! - dwell: a key that stays put (not rising, not falling) gains up to [`DWELL_CAP`] over [`DWELL_CAP`] ms, but only
//!   once it is most of the way to the line, so a resting finger never gets there.
//!
//! The key is in when `E` reaches the *acceptance line*: `line_base` on its own. Once a firm key (one that reached
//! `line_base`) is in or arriving, the other keys of the stroke face a lower line: it drops `line_slope` for each key
//! already in or arriving, down to `line_floor`. That is the chord-size loosening; the floor and the firm-key
//! requirement are the guard against a lone light touch riding along with a strong chord (it needs `E >= line_floor`
//! and a firm key within the grouping window).
//!
//! # Strokes
//!
//! The first key past `line_base` opens a stroke and a grouping window (`grace_ms`, tightened to three times the recent chord
//! spread when adapting, never longer). Keys inside it join. A key that lands after it (or, `Ambiguous::Window`,
//! well after the first and much slower) ends the stroke and starts the next, as does any key that lands while keys of
//! the stroke are rising (rollover). The stroke commits when a key's release is confirmed and the window is over (or
//! every key of the stroke is going up): all its keys get their key-up in one scan, so `Capture` sends it once. Keys
//! still down are latched. The join key (`+`) is a holder: it never opens a stroke and is not committed with one.
//!
//! `no_std`, no allocation, fixed memory (see the size test), one [`DepthStroke::step`] per scan.

#![allow(
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::missing_const_for_fn,
    clippy::needless_range_loop
)]

use crate::capture::{StenoMap, bit};
use steno_common::keytable::NUM_KEYS;
use steno_common::strokecfg::{Ambiguous, DepthStrokeCfg};

/// Window over which a key's speed is read (one reading per window).
pub const VEL_WINDOW_US: u32 = 1000;
/// A falling key counts as let go once it has kept falling this long (a bottom-out rebound is shorter).
pub const LIFT_CONFIRM_US: u32 = 1500;
/// A key that rises this far above the lowest point of its fall has bounced: the fall is cancelled.
pub const BOUNCE_BAND: u16 = 25;
/// Most evidence a fast press can buy.
pub const VEL_BONUS_CAP: i32 = 250;
/// Most evidence a key gains by staying put, and the ms it takes.
pub const DWELL_CAP: i32 = 40;
/// Narrowest grouping window the adaptation will use.
pub const MIN_WINDOW_US: u32 = 6_000;
const WINDOW_MARGIN_US: u32 = 3_000;
/// Strokes before a learned reach is used.
pub const ENVELOPE_MIN_STROKES: u8 = 6;
/// Decision traces kept, entries per trace.
pub const TRACES: usize = 4;
pub const TRACE_KEYS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Candidate,
    Down,
    Rising,
    Latched,
}

/// What was learned about a key (only with `adapt`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Envelope {
    /// Typical peak depth of a stroke press, thousandths of travel.
    pub peak: u16,
    pub n: u8,
}

#[derive(Clone, Copy, Debug)]
struct Track {
    phase: Phase,
    d: u16,
    ref_d: u16,
    ref_t: u32,
    /// Speed over the last window, thousandths of travel per ms (rising positive).
    v: i16,
    /// Candidate: deepest depth, fastest rise, since when; evidence now.
    cpeak: u16,
    vmax: i16,
    t_cand: u32,
    e: u16,
    /// The line it was held to, and when it made it.
    line: u16,
    t_reg: u32,
    /// In the stroke: deepest depth of the press.
    peak: u16,
    lift_t: u32,
    lift_min: u16,
    env: Envelope,
}

impl Track {
    const fn new() -> Self {
        Self {
            phase: Phase::Idle,
            d: 0,
            ref_d: 0,
            ref_t: 0,
            v: 0,
            cpeak: 0,
            vmax: 0,
            t_cand: 0,
            e: 0,
            line: 0,
            t_reg: 0,
            peak: 0,
            lift_t: 0,
            lift_min: 0,
            env: Envelope { peak: 0, n: 0 },
        }
    }

    const fn is_in(&self) -> bool {
        matches!(self.phase, Phase::Down | Phase::Rising)
    }

    const fn lifted(&self, now: u32) -> bool {
        matches!(self.phase, Phase::Rising) && now.wrapping_sub(self.lift_t) >= LIFT_CONFIRM_US
    }
}

/// Why a key is in the trace of a stroke.
pub mod why {
    /// In the stroke.
    pub const IN: u8 = 1 << 0;
    /// Let go (rising) when the stroke committed.
    pub const RISING: u8 = 1 << 1;
    /// Evidence stayed under the acceptance line: touched, not pressed.
    pub const BELOW_LINE: u8 = 1 << 2;
    /// Landed too late (or while the stroke was rising): it starts the next stroke.
    pub const NEXT: u8 = 1 << 3;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TraceKey {
    pub key: u8,
    pub why: u8,
    /// Evidence (thousandths) at the decision.
    pub evidence: u16,
    /// Normalised peak (thousandths of the key's reach).
    pub depth: u16,
    /// Fastest press, thousandths of travel per ms.
    pub speed: i16,
    /// Ms after the first key of the stroke.
    pub at_ms: i16,
    /// The line it was held to.
    pub line: u16,
}

/// Which keys a stroke took and why.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trace {
    /// Commit time, us.
    pub t_us: u32,
    pub window_us: u32,
    pub n: u8,
    pub keys: [TraceKey; TRACE_KEYS],
}

const NO_TRACE: Trace = Trace {
    t_us: 0,
    window_us: 0,
    n: 0,
    keys: [TraceKey {
        key: 0,
        why: 0,
        evidence: 0,
        depth: 0,
        speed: 0,
        at_ms: 0,
        line: 0,
    }; TRACE_KEYS],
};

/// A key that touched and left: (key, evidence, normalised depth, speed, when us)
type Reject = (u8, u16, u16, i16, u32);

/// The engine for the steno keys. One per keyboard, stepped every scan while steno runs.
#[derive(Clone, Debug)]
pub struct DepthStroke {
    keys: [Track; NUM_KEYS],
    out: [bool; NUM_KEYS],
    primed: bool,
    open: bool,
    first_t: u32,
    window_us: u32,
    last_reg_t: u32,
    n_keys: u8,
    spread_us: u32,
    was_on: bool,
    rejects: [Reject; 6],
    n_rejects: u8,
    traces: [Trace; TRACES],
    trace_head: u8,
    trace_len: u8,
    /// Strokes committed since the reset (wraps).
    pub strokes: u32,
}

impl Default for DepthStroke {
    fn default() -> Self {
        Self::new()
    }
}

impl DepthStroke {
    pub const fn new() -> Self {
        Self {
            keys: [Track::new(); NUM_KEYS],
            out: [false; NUM_KEYS],
            primed: false,
            open: false,
            first_t: 0,
            window_us: 0,
            last_reg_t: 0,
            n_keys: 0,
            spread_us: 0,
            was_on: false,
            rejects: [(0, 0, 0, 0, 0); 6],
            n_rejects: 0,
            traces: [NO_TRACE; TRACES],
            trace_head: 0,
            trace_len: 0,
            strokes: 0,
        }
    }

    /// Forgets the stroke in progress and every key's state (power cycle of the engine, profile switch, calibration).
    /// What was learned stays; [`Self::reset_envelope`] clears it. A single branch when there is nothing to forget.
    pub fn reset_state(&mut self) {
        if !self.primed {
            return;
        }
        for t in &mut self.keys {
            let env = t.env;
            *t = Track::new();
            t.env = env;
        }
        self.out = [false; NUM_KEYS];
        self.primed = false;
        self.open = false;
        self.n_keys = 0;
        self.n_rejects = 0;
    }

    /// Forgets what was learned: every key's reach and the chord spread.
    pub fn reset_envelope(&mut self) {
        for t in &mut self.keys {
            t.env = Envelope::default();
        }
        self.spread_us = 0;
    }

    pub fn reset(&mut self) {
        self.reset_state();
        self.reset_envelope();
        self.trace_len = 0;
        self.strokes = 0;
    }

    pub fn envelope(&self, key: usize) -> Envelope {
        self.keys.get(key).map_or_else(Envelope::default, |t| t.env)
    }

    pub const fn spread_us(&self) -> u32 {
        self.spread_us
    }

    /// The virtual key states of the last step (in a stroke, rising or not).
    pub const fn keys(&self) -> &[bool; NUM_KEYS] {
        &self.out
    }

    pub fn phase(&self, key: usize) -> Phase {
        self.keys[key].phase
    }

    /// Evidence now of a key that is a candidate, for views.
    pub fn evidence(&self, key: usize) -> u16 {
        self.keys[key].e
    }

    /// Something is going on: a key is a candidate, in a stroke or held after one. Profile switches wait for this.
    pub fn busy(&self) -> bool {
        self.keys.iter().any(|t| t.phase != Phase::Idle)
    }

    /// Number of decision traces waiting (the newest [`TRACES`]).
    pub const fn traces_waiting(&self) -> usize {
        self.trace_len as usize
    }

    /// The oldest trace waiting, once.
    pub fn take_trace(&mut self) -> Option<Trace> {
        if self.trace_len == 0 {
            return None;
        }
        let i = (self.trace_head as usize + TRACES - self.trace_len as usize) % TRACES;
        self.trace_len -= 1;
        Some(self.traces[i])
    }

    const fn holder(map: &StenoMap, k: usize) -> bool {
        map.bits(k) == bit::JOIN
    }

    fn reach(cfg: &DepthStrokeCfg, t: &Track, k: usize) -> i32 {
        let r = i32::from(cfg.reach_of(k));
        if cfg.adapt && t.env.n >= ENVELOPE_MIN_STROKES {
            // never more than a fifth below what the profile says
            (i32::from(t.env.peak) + 40).clamp(r * 4 / 5, r)
        } else {
            r
        }
    }

    fn floor_of(cfg: &DepthStrokeCfg, reach: i32) -> u16 {
        (i32::from(cfg.brush_depth) * reach / 1000) as u16
    }

    fn window(&self, cfg: &DepthStrokeCfg) -> u32 {
        let base = u32::from(cfg.grace_ms) * 1000;
        if cfg.adapt && self.spread_us != 0 {
            (3 * self.spread_us + WINDOW_MARGIN_US).clamp(MIN_WINDOW_US.min(base), base)
        } else {
            base
        }
    }

    /// Whether a key that made its line `dt` after the first belongs to the stroke: by the window alone (speed is
    /// already in the evidence, and halving the window for slower keys split real chords in the simulator).
    const fn joins(&self, dt: u32) -> bool {
        dt <= self.window_us
    }

    /// One scan. `depth` is the calibrated depth of every key (thousandths of travel after the dead zones), `now_us`
    /// a free-running microsecond clock. Returns the virtual key states of the steno keys: feed their edges to
    /// `Capture`, key-ups first.
    pub fn step(
        &mut self,
        cfg: &DepthStrokeCfg,
        map: &StenoMap,
        depth: &[u16; NUM_KEYS],
        now_us: u32,
    ) -> &[bool; NUM_KEYS] {
        if cfg.enabled != self.was_on {
            self.reset_state();
            self.was_on = cfg.enabled;
        }
        if !self.primed {
            // Whatever is already down stays out of it until it has come back up
            for k in 0..NUM_KEYS {
                let floor = Self::floor_of(cfg, i32::from(cfg.reach_of(k))) / 2;
                let t = &mut self.keys[k];
                t.d = depth[k];
                t.ref_d = depth[k];
                t.ref_t = now_us;
                t.v = 0;
                t.phase = if map.is_steno(k) && depth[k] >= floor {
                    Phase::Latched
                } else {
                    Phase::Idle
                };
            }
            self.primed = true;
        }
        let dt_first = now_us.wrapping_sub(self.first_t);
        let in_window = self.open && dt_first <= self.window_us;
        // Pass 1: depth, speed, the per-key state machine, evidence of the candidates
        let mut firm = in_window; // an open stroke has a firm key by construction
        let mut crowd = if in_window { i32::from(self.n_keys) } else { 0 };
        for k in 0..NUM_KEYS {
            if !map.is_steno(k) {
                continue;
            }
            let reach = Self::reach(cfg, &self.keys[k], k);
            let floor_d = Self::floor_of(cfg, reach);
            let t = &mut self.keys[k];
            t.d = (u32::from(t.d) + u32::from(depth[k])).div_ceil(2) as u16;
            let dt = now_us.wrapping_sub(t.ref_t);
            if dt >= VEL_WINDOW_US {
                let dv = i32::from(t.d) - i32::from(t.ref_d);
                t.v = (dv * 1000 / dt.min(1_000_000) as i32).clamp(-2000, 2000) as i16;
                t.ref_d = t.d;
                t.ref_t = now_us;
            }
            match t.phase {
                Phase::Idle | Phase::Candidate => {
                    if t.d >= floor_d {
                        if t.phase == Phase::Idle {
                            t.phase = Phase::Candidate;
                            t.cpeak = t.d;
                            t.vmax = t.v.max(0);
                            t.t_cand = now_us;
                        }
                        t.cpeak = t.cpeak.max(t.d);
                        t.vmax = t.vmax.max(t.v);
                        let n = (i32::from(t.cpeak) * 1000 / reach).min(1000);
                        let vn = (i32::from(t.vmax.max(0)) * 1000 / reach).min(100);
                        let bonus = (i32::from(cfg.v_gain) * vn).min(VEL_BONUS_CAP);
                        let dwell = if i32::from(t.v).abs() < 6
                            && n + DWELL_CAP >= i32::from(cfg.line_base)
                        {
                            (now_us.wrapping_sub(t.t_cand) / 1000).min(DWELL_CAP as u32) as i32
                        } else {
                            0
                        };
                        t.e = (n + bonus + dwell).min(2000) as u16;
                        if i32::from(t.e) >= i32::from(cfg.line_base) {
                            firm = true;
                        }
                        if t.e >= cfg.line_floor {
                            crowd += 1;
                        }
                    } else if t.phase == Phase::Candidate && t.d < floor_d / 2 {
                        // Dropped back: a touch. Remember it for the trace.
                        if t.e >= 100 && !Self::holder(map, k) {
                            let slot = (self.n_rejects as usize).min(self.rejects.len() - 1);
                            let n = (i32::from(t.cpeak) * 1000 / reach).min(1000) as u16;
                            self.rejects[slot] = (k as u8, t.e, n, t.vmax, now_us);
                            if (self.n_rejects as usize) < self.rejects.len() {
                                self.n_rejects += 1;
                            }
                        }
                        t.phase = Phase::Idle;
                        t.e = 0;
                    }
                }
                Phase::Down | Phase::Rising => {
                    t.peak = t.peak.max(t.d);
                    if t.phase == Phase::Rising {
                        t.lift_min = t.lift_min.min(t.d);
                        if t.d >= t.lift_min.saturating_add(BOUNCE_BAND) {
                            t.phase = Phase::Down;
                        }
                    }
                    let fell = t.d.saturating_add(u16::from(cfg.fall_margin)) <= t.peak
                        && i32::from(t.v) <= -i32::from(cfg.commit_velocity);
                    if t.phase == Phase::Down && (fell || t.d < floor_d) {
                        t.phase = Phase::Rising;
                        t.lift_t = now_us;
                        t.lift_min = t.d;
                        if t.d < floor_d {
                            // Back under nothing: no need to wait and see
                            t.lift_t = now_us.wrapping_sub(LIFT_CONFIRM_US);
                        }
                    }
                }
                Phase::Latched => {
                    if t.d < floor_d / 2 {
                        t.phase = Phase::Idle;
                    }
                }
            }
        }
        // Pass 2: which candidates pass their line now
        let mut want = [false; NUM_KEYS];
        let mut line = [0u16; NUM_KEYS];
        let mut any_want = false;
        let loosened = (i32::from(cfg.line_base) - i32::from(cfg.line_slope) * (crowd - 1).max(0))
            .max(i32::from(cfg.line_floor));
        for k in 0..NUM_KEYS {
            let t = &mut self.keys[k];
            if t.phase != Phase::Candidate {
                continue;
            }
            let a = if firm && (in_window || !self.open) {
                loosened
            } else {
                i32::from(cfg.line_base)
            };
            line[k] = a as u16;
            t.line = a as u16;
            if i32::from(t.e) >= a {
                want[k] = true;
                any_want = true;
            }
        }
        // The stroke in progress: committed before a new press starts the next one
        let mut next_keys = [false; NUM_KEYS];
        if self.open {
            let mut any_lift = false;
            let mut all_lifted = true;
            let mut rising = false;
            for k in 0..NUM_KEYS {
                let t = &self.keys[k];
                if !Self::holder(map, k) && t.is_in() {
                    rising |= t.phase == Phase::Rising;
                    if t.lifted(now_us) {
                        any_lift = true;
                    } else {
                        all_lifted = false;
                    }
                }
            }
            let mut joiner = false;
            let mut late = false;
            for k in 0..NUM_KEYS {
                if !want[k] || Self::holder(map, k) {
                    continue;
                }
                let joins = self.joins(dt_first);
                let split = match cfg.ambiguous {
                    Ambiguous::Window => !joins,
                    Ambiguous::JoinOld => !joins && rising,
                    Ambiguous::JoinNew => dt_first > 0,
                };
                if split {
                    // The next stroke's key has to make the line on its own
                    if i32::from(self.keys[k].e) >= i32::from(cfg.line_base) {
                        late = true;
                        next_keys[k] = true;
                    } else {
                        want[k] = false;
                    }
                } else {
                    joiner = true;
                }
            }
            if !joiner && ((any_lift && (dt_first >= self.window_us || all_lifted)) || late) {
                self.commit(cfg, map, now_us, &next_keys, &line);
            }
        }
        // A holder that has been let go is simply up
        for k in 0..NUM_KEYS {
            if Self::holder(map, k) {
                let floor_d = Self::floor_of(cfg, i32::from(cfg.reach_of(k))) / 2;
                let t = &mut self.keys[k];
                if t.is_in() && t.lifted(now_us) {
                    t.phase = if t.d >= floor_d {
                        Phase::Latched
                    } else {
                        Phase::Idle
                    };
                }
            }
        }
        if any_want {
            for k in 0..NUM_KEYS {
                if !want[k] {
                    continue;
                }
                let holder = Self::holder(map, k);
                let t = &mut self.keys[k];
                t.phase = Phase::Down;
                t.peak = t.d;
                t.t_reg = now_us;
                if holder {
                    continue;
                }
                if self.open {
                    self.n_keys = self.n_keys.saturating_add(1);
                    self.last_reg_t = now_us;
                } else {
                    self.open = true;
                    self.first_t = now_us;
                    self.last_reg_t = now_us;
                    self.n_keys = 1;
                    self.window_us = self.window(cfg);
                }
            }
        }
        for k in 0..NUM_KEYS {
            self.out[k] = self.keys[k].is_in();
        }
        &self.out
    }

    /// Ends the stroke: every key of it is let go (key-up edges in `out`), the ones still held are latched.
    fn commit(
        &mut self,
        cfg: &DepthStrokeCfg,
        map: &StenoMap,
        now_us: u32,
        next: &[bool; NUM_KEYS],
        line: &[u16; NUM_KEYS],
    ) {
        let mut tr = NO_TRACE;
        tr.t_us = now_us;
        tr.window_us = self.window_us;
        let put = |tr: &mut Trace, e: TraceKey| {
            if (tr.n as usize) < TRACE_KEYS {
                tr.keys[tr.n as usize] = e;
                tr.n += 1;
            }
        };
        let at = |t: u32, first: u32| (t.wrapping_sub(first) as i32 / 1000) as i16;
        let mut keys_in = 0u8;
        for k in 0..NUM_KEYS {
            if Self::holder(map, k) {
                continue;
            }
            let reach = Self::reach(cfg, &self.keys[k], k);
            let floor_d = Self::floor_of(cfg, reach) / 2;
            let t = &mut self.keys[k];
            let norm = (i32::from(t.peak.max(t.cpeak)) * 1000 / reach).min(1000) as u16;
            let mut entry = TraceKey {
                key: k as u8,
                why: 0,
                evidence: t.e,
                depth: norm,
                speed: t.vmax,
                at_ms: at(if t.is_in() { t.t_reg } else { t.t_cand }, self.first_t),
                line: if t.is_in() { t.line } else { line[k] },
            };
            if next[k] {
                entry.why = why::NEXT;
                entry.at_ms = at(now_us, self.first_t);
                put(&mut tr, entry);
                continue;
            }
            if t.phase == Phase::Candidate && t.e >= 100 {
                entry.why = why::BELOW_LINE;
                put(&mut tr, entry);
            }
            if !t.is_in() {
                continue;
            }
            keys_in += 1;
            entry.why = why::IN
                | if t.phase == Phase::Rising {
                    why::RISING
                } else {
                    0
                };
            put(&mut tr, entry);
            if cfg.adapt {
                let e = &mut t.env;
                if e.n == 0 {
                    e.peak = t.peak;
                } else {
                    e.peak =
                        (i32::from(e.peak) + (i32::from(t.peak) - i32::from(e.peak)) / 16) as u16;
                }
                e.n = e.n.saturating_add(1);
            }
            t.phase = if t.d >= floor_d {
                Phase::Latched
            } else {
                Phase::Idle
            };
            t.e = 0;
        }
        for i in 0..self.n_rejects as usize {
            let (k, e, n, v, since) = self.rejects[i];
            put(
                &mut tr,
                TraceKey {
                    key: k,
                    why: why::BELOW_LINE,
                    evidence: e,
                    depth: n,
                    speed: v,
                    at_ms: at(since, self.first_t),
                    line: cfg.line_base,
                },
            );
        }
        self.n_rejects = 0;
        if cfg.adapt && keys_in >= 2 {
            let spread = self.last_reg_t.wrapping_sub(self.first_t).min(100_000);
            self.spread_us = if self.spread_us == 0 {
                spread.max(1)
            } else {
                (self.spread_us * 3 + spread) / 4
            };
        }
        self.open = false;
        self.n_keys = 0;
        self.strokes = self.strokes.wrapping_add(1);
        self.traces[self.trace_head as usize] = tr;
        self.trace_head = ((self.trace_head as usize + 1) % TRACES) as u8;
        self.trace_len = (self.trace_len + 1).min(TRACES as u8);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn at(id: &str) -> usize {
        match steno_common::keytable::key_index(id) {
            Some(i) => i,
            None => panic!("no such key"),
        }
    }
    const S: usize = at("R4C2");
    const T: usize = at("R3C3");
    const K: usize = at("R4C3");
    const P: usize = at("R3C4");
    const W: usize = at("R4C4");
    const JOIN_KEY: usize = at("R3C6");

    struct Rig {
        ds: DepthStroke,
        map: StenoMap,
        depth: [u16; NUM_KEYS],
        now: u32,
        cfg: DepthStrokeCfg,
    }

    impl Rig {
        fn new() -> Self {
            let mut cfg = DepthStrokeCfg::OFF;
            cfg.enabled = true;
            cfg.reach = [100; NUM_KEYS];
            Self {
                ds: DepthStroke::new(),
                map: StenoMap::LYK,
                depth: [0; NUM_KEYS],
                now: 1_000_000,
                cfg,
            }
        }
        fn ramp(&mut self, key: usize, to: u16, us: u32) {
            let from = self.depth[key];
            let n = (us / 125).max(1);
            for i in 1..=n {
                self.depth[key] = (i32::from(from)
                    + (i32::from(to) - i32::from(from)) * i as i32 / n as i32)
                    as u16;
                self.tick();
            }
        }
        fn tick(&mut self) {
            self.now = self.now.wrapping_add(125);
            self.ds.step(&self.cfg, &self.map, &self.depth, self.now);
        }
        fn hold(&mut self, us: u32) {
            for _ in 0..us / 125 {
                self.tick();
            }
        }
        fn down(&self, k: usize) -> bool {
            self.ds.keys()[k]
        }
    }

    #[test]
    fn a_fast_firm_press_counts_long_before_ninety_percent() {
        let mut r = Rig::new();
        let mut at_press = None;
        for i in 0..80 {
            r.depth[S] = (i * 25).min(1000);
            r.tick();
            if r.down(S) && at_press.is_none() {
                at_press = Some(r.depth[S]);
            }
        }
        let d = at_press.expect("counted");
        assert!((380..=700).contains(&d), "counted at {d}");
    }

    #[test]
    fn a_slow_graze_a_resting_finger_and_a_fast_flick_are_not_presses() {
        let mut r = Rig::new();
        r.ramp(S, 500, 60_000);
        r.hold(40_000);
        r.ramp(S, 0, 60_000);
        assert!(!r.down(S) && !r.ds.busy());
        let mut r = Rig::new();
        r.ramp(T, 270, 30_000); // rests at 27 %
        r.hold(500_000);
        assert!(!r.down(T));
        let mut r = Rig::new();
        r.ramp(T, 420, 3_000); // a flick that goes fast but not far
        r.hold(30_000);
        r.ramp(T, 0, 6_000);
        assert!(!r.down(T), "a fast shallow flick is not a press");
        // slow but deep counts
        let mut r = Rig::new();
        r.ramp(S, 900, 120_000);
        assert!(r.down(S));
    }

    #[test]
    fn a_stretch_key_that_never_gets_floored_counts_by_its_own_reach() {
        let mut r = Rig::new();
        r.ramp(T, 700, 6_000);
        r.hold(40_000);
        assert!(r.down(T), "700 is firm at reach 100");
        let mut r = Rig::new();
        r.ramp(T, 600, 30_000);
        r.hold(40_000);
        assert!(!r.down(T), "600 slow is not firm at reach 100");
        let mut r2 = Rig::new();
        r2.cfg.reach[T] = 65;
        r2.ramp(T, 600, 30_000);
        r2.hold(40_000);
        assert!(r2.down(T), "but it is at reach 65");
    }

    #[test]
    fn a_big_chord_loosens_the_line_but_a_lone_light_touch_stays_out() {
        // one firm key and three that only get to 54 %: together they make it, the 54 % keys alone do not.
        // The mechanism is tunable; the presets are mild now, so this test sets the stronger loosening and speed credit itself.
        let mut r = Rig::new();
        r.cfg.line_slope = 30;
        r.cfg.v_gain = 4;
        r.ramp(S, 1000, 2_000);
        for _ in 0..110 {
            for key in [T, K, P] {
                r.depth[key] = (r.depth[key] + 5).min(540);
            }
            r.tick();
        }
        r.hold(30_000);
        assert!(r.down(S) && r.down(T) && r.down(K) && r.down(P));
        let mut lone = Rig::new();
        lone.cfg.line_slope = 30;
        lone.cfg.v_gain = 4;
        for _ in 0..110 {
            lone.depth[T] = (lone.depth[T] + 5).min(540);
            lone.tick();
        }
        lone.hold(60_000);
        assert!(
            !lone.down(T),
            "no firm key: 57 % at that speed is not enough alone"
        );
        // a light touch (35 %) next to a strong chord is rejected
        let mut r = Rig::new();
        r.cfg.line_slope = 30;
        r.cfg.v_gain = 4;
        r.ramp(S, 1000, 6_000);
        r.ramp(T, 1000, 6_000);
        r.ramp(W, 350, 8_000);
        r.hold(40_000);
        assert!(r.down(S) && r.down(T) && !r.down(W));
    }

    #[test]
    fn keys_inside_the_window_are_one_stroke_and_the_commit_releases_them_together() {
        let mut r = Rig::new();
        r.ramp(S, 1000, 6_000);
        r.ramp(T, 1000, 6_000);
        r.hold(30_000);
        assert!(r.down(S) && r.down(T));
        let mut both_up = false;
        for _ in 0..200 {
            r.depth[S] = r.depth[S].saturating_sub(10);
            r.tick();
            if !r.down(S) {
                assert!(!r.down(T), "the whole stroke is committed together");
                both_up = true;
                break;
            }
        }
        assert!(both_up);
        r.hold(5_000);
        assert!(!r.down(T) && r.ds.busy(), "T is latched");
        assert_eq!(r.ds.strokes, 1);
    }

    #[test]
    fn a_key_after_the_window_ends_the_stroke_and_starts_the_next() {
        let mut r = Rig::new();
        r.ramp(S, 1000, 5_000);
        r.hold(30_000);
        r.ramp(K, 1000, 5_000);
        assert!(!r.down(S) && r.down(K));
    }

    #[test]
    fn rollover_a_rising_key_does_not_join_the_key_that_lands() {
        let mut r = Rig::new();
        r.cfg.ambiguous = steno_common::strokecfg::Ambiguous::JoinOld;
        r.ramp(S, 1000, 5_000);
        r.hold(30_000);
        // S starts up (slowly enough to see) while K lands
        r.ramp(S, 700, 3_000);
        r.ramp(K, 1000, 4_000);
        assert!(!r.down(S), "S went with the first stroke");
        assert!(r.down(K), "K started the next");
        assert_eq!(r.ds.strokes, 1);
    }

    #[test]
    fn the_policies_differ_only_for_a_held_key_that_is_not_rising() {
        use steno_common::strokecfg::Ambiguous;
        for (amb, k_joins) in [
            (Ambiguous::Window, false),
            (Ambiguous::JoinOld, true),
            (Ambiguous::JoinNew, false),
        ] {
            let mut r = Rig::new();
            r.cfg.ambiguous = amb;
            r.ramp(S, 1000, 5_000);
            r.hold(40_000);
            r.ramp(K, 1000, 5_000);
            assert_eq!(r.ds.strokes == 0, k_joins, "{amb:?}");
            assert!(r.down(K));
            assert_eq!(r.down(S), k_joins, "{amb:?}");
        }
    }

    #[test]
    fn a_bounce_is_not_a_release_but_a_lift_is() {
        let mut r = Rig::new();
        r.ramp(S, 1000, 5_000);
        r.hold(30_000);
        r.ramp(S, 940, 1_000);
        r.ramp(S, 1000, 1_000);
        r.hold(2_000);
        assert!(r.down(S));
        r.ramp(S, 0, 8_000);
        assert!(!r.down(S));
    }

    #[test]
    fn a_slow_settling_is_not_an_end_but_a_slow_release_ends_under_the_floor() {
        let mut r = Rig::new();
        r.ramp(S, 1000, 5_000);
        r.hold(30_000);
        r.ramp(S, 900, 200_000); // settling: slow, small
        assert!(r.down(S));
        r.ramp(S, 320, 400_000);
        assert!(r.down(S));
        r.ramp(S, 150, 20_000);
        r.hold(2_000);
        assert!(!r.down(S));
    }

    #[test]
    fn the_join_key_is_a_holder_and_stays_down_across_strokes() {
        let mut r = Rig::new();
        r.ramp(JOIN_KEY, 1000, 5_000);
        r.hold(40_000);
        assert!(r.down(JOIN_KEY));
        r.ramp(S, 1000, 5_000);
        r.hold(30_000);
        r.ramp(S, 0, 6_000);
        assert!(!r.down(S) && r.down(JOIN_KEY));
        r.ramp(T, 1000, 5_000);
        r.hold(30_000);
        r.ramp(T, 0, 6_000);
        assert!(!r.down(T) && r.down(JOIN_KEY));
        r.ramp(JOIN_KEY, 0, 8_000);
        assert!(!r.down(JOIN_KEY) && !r.ds.busy());
    }

    #[test]
    fn held_at_start_is_ignored_and_reset_leaves_nothing_stuck() {
        let mut r = Rig::new();
        r.depth[S] = 900;
        r.hold(10_000);
        assert!(!r.down(S) && r.ds.busy());
        r.ramp(S, 0, 5_000);
        assert!(!r.ds.busy());
        r.ramp(S, 1000, 8_000);
        assert!(r.down(S));
        r.ds.reset_state();
        r.hold(1_000);
        assert!(!r.down(S), "still physically down: latched");
        r.depth = [0; NUM_KEYS];
        r.hold(5_000);
        assert!(!r.ds.busy());
    }

    #[test]
    fn the_trace_says_who_was_in_who_was_not_and_why() {
        let mut r = Rig::new();
        r.ramp(S, 1000, 6_000);
        r.ramp(T, 1000, 6_000);
        r.ramp(W, 350, 8_000); // touched
        r.hold(30_000);
        r.ramp(W, 0, 5_000);
        r.ramp(S, 0, 6_000);
        r.ramp(T, 0, 6_000);
        let tr = r.ds.take_trace().expect("a trace");
        assert!(r.ds.take_trace().is_none());
        let get = |k: usize| {
            tr.keys[..tr.n as usize]
                .iter()
                .find(|e| e.key as usize == k)
                .copied()
        };
        assert!(get(S).unwrap().why & why::IN != 0);
        assert!(get(T).unwrap().why & why::IN != 0);
        let w = get(W).expect("the touch is in the trace");
        assert_eq!(w.why, why::BELOW_LINE);
        assert!(w.evidence < r.cfg.line_base);
    }

    #[test]
    fn learning_is_off_by_default_slow_bounded_and_resettable() {
        let mut r = Rig::new();
        for _ in 0..10 {
            r.ramp(S, 700, 4_000);
            r.hold(40_000);
            r.ramp(S, 0, 6_000);
            r.hold(5_000);
        }
        assert_eq!(r.ds.envelope(S), Envelope::default(), "adapt is off");
        r.cfg.adapt = true;
        for _ in 0..30 {
            r.ramp(S, 700, 4_000);
            r.hold(40_000);
            r.ramp(S, 0, 6_000);
            r.hold(5_000);
        }
        let e = r.ds.envelope(S);
        assert_eq!(e.n, 30);
        assert!((600..=720).contains(&e.peak), "{}", e.peak);
        let reach = DepthStroke::reach(&r.cfg, &r.ds.keys[S], S);
        assert!(
            (800..=1000).contains(&reach),
            "never more than a fifth below: {reach}"
        );
        r.ds.reset_envelope();
        assert_eq!(r.ds.envelope(S), Envelope::default());
    }

    #[test]
    fn memory_is_small_and_fixed() {
        assert!(
            core::mem::size_of::<DepthStroke>() <= 4500,
            "{}",
            core::mem::size_of::<DepthStroke>()
        );
    }
}
