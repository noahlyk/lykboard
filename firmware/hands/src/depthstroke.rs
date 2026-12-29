//! The depth-stroke engine: which steno keys are in a stroke, and when it is over, judged on the whole hand.
//!
//! Plain words: `docs/USAGE.md` ("Depth strokes"); every rule with its reason, every constant, the proofs:
//! `firmware/docs/depth-strokes.md`. The explainer `docs/steno-depth-explainer.html` runs a port of
//! [`DepthStroke::step`], kept in step by `tests/golden.rs`.
//!
//! # What it sees
//!
//! For every key, from its measured reference frame (`steno_common::refs`: rest and held-down noise, spring speed) and
//! its reach (`DepthStrokeCfg`): its depth, its speed, how far it has fallen from its deepest point. The only absolute
//! line is the key's regular depth (its reach, less the noise of a held key); everything else is a comparison between
//! two explanations or a quantity of the hand itself, in the key's own units. The few universal constants are in
//! [`Tuning`] and are the same for every hand.
//!
//! # A key arrives
//!
//! A press arrives when it gets as deep as the pulse of the hand asks of it: its regular depth when nothing is going on,
//! the depth of the lightest key of the stroke being made when one is open (a gentle stroke is coherent as a whole; a
//! lone light touch beside a firm chord is not). It may arrive a little early, by the distance it still has to stop in
//! (its speed times the stopping time measured on the owner's presses), when it is already slowing down: speed never
//! penalises, and a fast press shows its intent sooner. Keys that are held still together and add up to one regular
//! press (a gentle chord) arrive together. A resolved key has a weight, its engagement `q`, thousandths.
//!
//! # The stroke is a pulse of the hand
//!
//! The hand's *release score* `Z` is the weighted share of the open stroke that is letting go:
//! `Z = sum(q_k c_k) / sum(q_k)`, where `c_k` compares two explanations of the key's motion: a lift against settling
//! (`c = beyond / (beyond + margin)` for the fall beyond the noise of a held key, one half when it has fallen as far as a held key settles) and a finger that has
//! let go against one in control (`c = v / (v + knee)`, one half at the knob's knee speed of the key's own spring).
//! The stroke is sealed when `Z` reaches one half: as much of the hand has gone up as is still down. All its keys go
//! out together and the keys still held become ghosts, which belong to no stroke until they have been let go. One
//! finger lifting early cannot reach one half unless it carries half the weight; a general release always does; a
//! laggard cannot delay it. A key that arrives while the stroke is unsealed joins it, however slowly; one that arrives
//! after the seal starts the next. No clock decides anything between keys.
//!
//! `no_std`, no allocation, fixed memory (see the size test), integer maths, one [`DepthStroke::step`] per scan.

#![allow(
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_possible_truncation,
    clippy::missing_const_for_fn,
    clippy::needless_range_loop
)]

use crate::capture::{StenoMap, bit};
use steno_common::keytable::NUM_KEYS;
use steno_common::refs::{Refs, spring_or_default};
use steno_common::settings::{KNOB_KNEE_PERCENT, KNOB_SPEED_MS};
use steno_common::strokecfg::DepthStrokeCfg;

const _: () = assert!(NUM_KEYS <= 128, "the open set is a u128");

/// The speed reference is refreshed this often; the older of the two kept is 1 to 2 windows old, never younger than the
/// knob's speed window.
pub const SPEED_WINDOW_US: u32 = KNOB_SPEED_MS as u32 * 1000;
/// Decision traces kept, entries per trace.
pub const TRACES: usize = 4;
pub const TRACE_KEYS: usize = 12;
const REJECTS: usize = 6;

/// The universal constants of the engine.
///
/// Numbers in the key's own units (its reach, its spring's traverse time), the same for a beginner and an elite typist,
/// fixed in the firmware. They are not settings. Their derivation, and what labelled data
/// would freeze them by optimisation, is in `firmware/docs/depth-strokes.md`; tests and the development scoring tool may
/// run others through [`DepthStroke::step_tuned`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tuning {
    /// How far a held key settles from its deepest point, thousandths of its reach (the margin of a lift).
    pub settle_pm: u16,
    /// How long a finger takes to stop, thousandths of the time its spring would take to return the whole travel
    /// (200: a fifth: 2 ms at a spring of 100 per ms).
    pub stop_pm: u16,
}

impl Tuning {
    pub const FROZEN: Self = Self {
        settle_pm: 60,
        stop_pm: 200,
    };

    /// The stopping time of a key with spring speed `spring` (thousandths of travel per ms), in microseconds.
    pub const fn stop_us(&self, spring: u8) -> u32 {
        1_000_000 / (if spring == 0 { 1 } else { spring as u32 }) * self.stop_pm as u32 / 1000
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Back at rest (armed).
    Idle,
    /// Past the touch level, not yet a press.
    Candidate,
    /// Arrived (a member of the open stroke, or the join key).
    Down,
    /// Was in a sealed stroke (or down at start) and still held: a ghost.
    Latched,
}

/// How a key arrived / why it did not.
pub mod how {
    /// Reached the depth asked of it.
    pub const DEPTH: u8 = 1;
    /// Slowing down, with its stopping distance reaching the depth asked of it.
    pub const PROJECTED: u8 = 2;
    /// Held still with others, together one regular press.
    pub const GROUP: u8 = 3;
    /// Touched and left: never got the depth asked of it.
    pub const SHALLOW: u8 = 4;
}

#[derive(Clone, Copy, Debug)]
struct Track {
    phase: Phase,
    how: u8,
    d: u16,
    /// Candidate / plateau: the deepest depth since the press began.
    peak: u16,
    /// Latched: the lowest since.
    low: u16,
    /// Engagement: the deepest of the press between its touch level and its regular depth, thousandths (its weight).
    q: u16,
    /// How deep the hand asked it to be (thousandths of its reach) when it arrived.
    ask: u16,
    /// Speed references: the older and the newer depth with its time.
    r0d: u16,
    r1d: u16,
    r0t: u32,
    r1t: u32,
}

impl Track {
    const fn new() -> Self {
        Self {
            phase: Phase::Idle,
            how: 0,
            d: 0,
            peak: 0,
            low: 0,
            q: 0,
            ask: 0,
            r0d: 0,
            r1d: 0,
            r0t: 0,
            r1t: 0,
        }
    }
}

/// The depths (thousandths of travel) a key's rules are made of, from its reach and its reference frame. Public so
/// that the calibration tool can print what the engine uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Levels {
    /// The key's reach.
    pub reach: u16,
    /// Touch: below this nothing is happening. A fifth of the reach, at least the rest-noise guard.
    pub lo: u16,
    /// Depth at which an arriving press may be judged by its speed: two fifths of the reach.
    pub mid: u16,
    /// The regular depth: the reach less the held-down guard.
    pub regular: u16,
    /// Rest-noise guard and held-down guard.
    pub gr: u16,
    pub gh: u16,
    /// How far a lift must fall from the plateau to count as much as settling: the owner's settling, at least the
    /// held-down guard.
    pub margin: u16,
}

impl Levels {
    pub fn of(cfg: &DepthStrokeCfg, refs: &steno_common::refs::KeyRefs, k: usize) -> Self {
        Self::tuned(&Tuning::FROZEN, cfg, refs, k)
    }

    pub fn tuned(
        tun: &Tuning,
        cfg: &DepthStrokeCfg,
        refs: &steno_common::refs::KeyRefs,
        k: usize,
    ) -> Self {
        let r = u32::from(cfg.reach_of(k));
        let gr = u32::from(refs.rest_guard());
        let gh = u32::from(refs.held_guard()).max(gr);
        let lo = (r / 5).max(gr);
        let mid = (r * 2 / 5).max(lo + gr);
        let regular = r.saturating_sub(gh).max(mid + gr);
        let margin = gh.max(u32::from(tun.settle_pm) * r / 1000);
        let c = |x: u32| x.min(1000) as u16;
        Self {
            reach: c(r),
            lo: c(lo),
            mid: c(mid),
            regular: c(regular),
            gr: c(gr),
            gh: c(gh),
            margin: c(margin),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TraceKey {
    pub key: u8,
    /// A [`how`] code.
    pub how: u8,
    /// Deepest depth, thousandths of the key's reach.
    pub peak: u16,
    /// The depth the hand asked of this key when it arrived (or, for a touch that left, when it left), thousandths of
    /// its reach.
    pub ask: u16,
    /// How far it had let go when the stroke was sealed, thousandths (its share in `Z`).
    pub release: u16,
}

/// Which keys a stroke took.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trace {
    /// Commit time, us.
    pub t_us: u32,
    /// The release score `Z` that sealed it, thousandths (500 or more).
    pub z: u16,
    /// Keys in the stroke.
    pub n: u8,
    /// Touches that left since the last stroke (not arrived), then listed after the keys in the stroke.
    pub left: u8,
    pub keys: [TraceKey; TRACE_KEYS],
}

const NO_KEY: TraceKey = TraceKey {
    key: 0,
    how: 0,
    peak: 0,
    ask: 0,
    release: 0,
};

const NO_TRACE: Trace = Trace {
    t_us: 0,
    z: 0,
    n: 0,
    left: 0,
    keys: [NO_KEY; TRACE_KEYS],
};

/// The engine for the steno keys. One per keyboard, stepped every scan while steno runs.
#[derive(Clone, Debug)]
pub struct DepthStroke {
    keys: [Track; NUM_KEYS],
    out: [bool; NUM_KEYS],
    primed: bool,
    was_on: bool,
    /// Keys that arrived since the last seal (never the join key).
    open: u128,
    /// The release score of the open stroke, thousandths.
    z: u16,
    rejects: [TraceKey; REJECTS],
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

const fn mask(k: usize) -> u128 {
    1u128 << k
}

impl DepthStroke {
    pub const fn new() -> Self {
        Self {
            keys: [Track::new(); NUM_KEYS],
            out: [false; NUM_KEYS],
            primed: false,
            was_on: false,
            open: 0,
            z: 0,
            rejects: [NO_KEY; REJECTS],
            n_rejects: 0,
            traces: [NO_TRACE; TRACES],
            trace_head: 0,
            trace_len: 0,
            strokes: 0,
        }
    }

    /// Forgets the stroke in progress and every key's state (power cycle of the engine, profile switch, calibration).
    /// A single branch when there is nothing to forget.
    pub fn reset_state(&mut self) {
        if !self.primed {
            return;
        }
        self.keys = [Track::new(); NUM_KEYS];
        self.out = [false; NUM_KEYS];
        self.primed = false;
        self.open = 0;
        self.z = 0;
        self.n_rejects = 0;
    }

    pub fn reset(&mut self) {
        self.reset_state();
        self.trace_len = 0;
        self.strokes = 0;
    }

    /// The virtual key states of the last step (arrived and not yet sealed).
    pub const fn keys(&self) -> &[bool; NUM_KEYS] {
        &self.out
    }

    pub fn phase(&self, key: usize) -> Phase {
        self.keys[key].phase
    }

    /// The keys of the stroke being made.
    pub const fn open(&self) -> u128 {
        self.open
    }

    /// The release score `Z` of the stroke being made, thousandths (0 when none): the stroke is sealed at 500.
    pub const fn score(&self) -> u16 {
        self.z
    }

    /// Something is going on: a key is a candidate, arrived or held after its stroke. Profile switches wait for this.
    pub fn busy(&self) -> bool {
        // not primed: every key is `Track::new()` (reset or never stepped), so idle without a look at each
        self.primed && self.keys.iter().any(|t| t.phase != Phase::Idle)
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

    /// Rise over the newest window and the one before it: (rise, us) of each, for slowing-down and landing estimates.
    fn windows(t: &Track, now: u32) -> Option<((i32, u32), (i32, u32))> {
        let new_us = now.wrapping_sub(t.r1t);
        let old_us = t.r1t.wrapping_sub(t.r0t);
        if old_us < SPEED_WINDOW_US || new_us == 0 {
            return None;
        }
        Some((
            (i32::from(t.d) - i32::from(t.r1d), new_us),
            (i32::from(t.r1d) - i32::from(t.r0d), old_us),
        ))
    }

    /// Where the key will stop if it stops as the owner's presses do: its depth plus the stopping time at its present
    /// speed (rising only; the newest window when it is long enough to read, else the one before), and whether it is
    /// already slowing down (the newest window is not faster than the one before, by more than the noise of a held key
    /// explains: a depth noise of `gh` over a window of `un` is a speed noise of `gh / un`).
    fn landing(t: &Track, now: u32, stop_us: u32, gh: u16) -> Option<(u32, bool)> {
        let ((rn, un), (ro, uo)) = Self::windows(t, now)?;
        let (rise, over) = if un >= SPEED_WINDOW_US / 2 {
            (rn, un)
        } else {
            (ro, uo)
        };
        let ahead = i64::from(rise.max(0)) * i64::from(stop_us) / i64::from(over.max(1));
        let slowing = i64::from(rn) * i64::from(uo)
            <= i64::from(ro) * i64::from(un) + i64::from(gh) * i64::from(uo);
        Some((u32::from(t.d) + ahead as u32, slowing))
    }

    /// How fast the key has been falling over the last window or two, as a share of the knob's knee speed of its own
    /// spring (thousandths: 1000 is the knee).
    fn fall_ratio(t: &Track, now: u32, spring: u8) -> u32 {
        let age = u64::from(now.wrapping_sub(t.r0t));
        if age < u64::from(SPEED_WINDOW_US) || t.r0d <= t.d {
            return 0;
        }
        let fall = u64::from(t.r0d - t.d);
        let knee = u64::from(spring) * u64::from(KNOB_KNEE_PERCENT);
        (fall * 1000 * 100 * 1000 / (knee.max(1) * age)).min(100_000) as u32
    }

    /// A key's engagement: the deepest it has got between its touch level and its regular depth, thousandths.
    fn engagement(peak: u16, lv: &Levels) -> u16 {
        let span = u32::from(lv.regular.saturating_sub(lv.lo)).max(1);
        (u32::from(peak.saturating_sub(lv.lo)) * 1000 / span).clamp(1, 1000) as u16
    }

    /// How far a member has let go, thousandths. Two comparisons of explanations of the same motion, whichever is
    /// stronger: a lift against settling, `(fall - noise) / (fall - noise + margin)`, and (once it has fallen further than the noise of a
    /// held key) a finger that has let go against one in control, `v / (v + knee)`.
    fn released(t: &Track, lv: &Levels, now: u32, spring: u8) -> u16 {
        if u32::from(t.d) + u32::from(lv.gr) <= u32::from(lv.lo) {
            // back at rest: all of it has let go
            return 1000;
        }
        let fall = u32::from(t.peak - t.d);
        // only the fall beyond what the noise of a held key can do counts
        let beyond = fall.saturating_sub(u32::from(lv.gh));
        let by_depth = beyond * 1000 / (beyond + u32::from(lv.margin)).max(1);
        if fall < u32::from(lv.gh) {
            return by_depth as u16;
        }
        let v = Self::fall_ratio(t, now, spring);
        let by_speed = v * 1000 / (v + 1000);
        by_depth.max(by_speed) as u16
    }

    fn reject(&mut self, k: usize, peak: u16, reach: u16, ask: u16) {
        let slot = (self.n_rejects as usize).min(REJECTS - 1);
        self.rejects[slot] = TraceKey {
            key: k as u8,
            how: how::SHALLOW,
            peak: (u32::from(peak) * 1000 / u32::from(reach.max(1))).min(1000) as u16,
            ask,
            release: 0,
        };
        if (self.n_rejects as usize) < REJECTS {
            self.n_rejects += 1;
        }
    }

    /// One scan. `depth` is the calibrated depth of every key (thousandths of travel after the dead zones), `refs` the
    /// reference frame of every key, `now_us` a free-running microsecond clock. Returns the virtual key states of the
    /// steno keys: feed their edges to `Capture`, key-ups first.
    pub fn step(
        &mut self,
        cfg: &DepthStrokeCfg,
        refs: &Refs,
        map: &StenoMap,
        depth: &[u16; NUM_KEYS],
        now_us: u32,
    ) -> &[bool; NUM_KEYS] {
        self.step_tuned(&Tuning::FROZEN, cfg, refs, map, depth, now_us)
    }

    /// [`Self::step`] with other universal constants (tests, the development scoring tool).
    pub fn step_tuned(
        &mut self,
        tun: &Tuning,
        cfg: &DepthStrokeCfg,
        refs: &Refs,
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
                let lv = Levels::tuned(tun, cfg, &refs[k], k);
                let t = &mut self.keys[k];
                t.d = depth[k];
                t.r0d = depth[k];
                t.r1d = depth[k];
                t.r0t = now_us;
                t.r1t = now_us;
                t.low = depth[k];
                t.phase = if map.is_steno(k) && depth[k] + lv.gr > lv.lo {
                    Phase::Latched
                } else {
                    Phase::Idle
                };
            }
            self.primed = true;
        }
        let mut joiners = 0u128;
        for k in 0..NUM_KEYS {
            if map.is_steno(k) && Self::holder(map, k) {
                joiners |= mask(k);
            }
        }
        // Pass A: depth, speed references, and the hand: the open stroke's weights, release and amplitude
        let (mut num, mut den) = (0u64, 0u64);
        // amplitude of the lightest member, thousandths of its reach (1000 when no stroke is open)
        let mut floor_pm = 1000u32;
        let mut holder_up = 0u128;
        for k in 0..NUM_KEYS {
            if !map.is_steno(k) {
                continue;
            }
            let lv = Levels::tuned(tun, cfg, &refs[k], k);
            let spring = spring_or_default(refs[k].spring);
            let t = &mut self.keys[k];
            t.d = depth[k];
            if now_us.wrapping_sub(t.r1t) >= SPEED_WINDOW_US {
                t.r0d = t.r1d;
                t.r0t = t.r1t;
                t.r1d = t.d;
                t.r1t = now_us;
            }
            if t.phase == Phase::Down {
                t.peak = t.peak.max(t.d);
                t.q = t.q.max(Self::engagement(t.peak, &lv));
                if self.open & mask(k) != 0 {
                    let c = Self::released(t, &lv, now_us, spring);
                    num += u64::from(t.q) * u64::from(c);
                    den += u64::from(t.q);
                    let amp = u32::from(t.peak) * 1000 / u32::from(lv.reach.max(1));
                    floor_pm = floor_pm.min(amp);
                } else if t.peak - t.d >= lv.margin {
                    // the join key is no part of any stroke: it is up when it has been let go
                    holder_up |= mask(k);
                }
            }
        }
        self.z = num.checked_div(den).unwrap_or(0) as u16;
        let open_pulse = self.open != 0 && num * 2 < den * 1000;
        // Pass B: the keys that are not in anything yet
        let mut arrived = 0u128;
        let mut still = 0u128;
        let mut amps = [0u32; NUM_KEYS];
        for k in 0..NUM_KEYS {
            if !map.is_steno(k) {
                continue;
            }
            let lv = Levels::tuned(tun, cfg, &refs[k], k);
            let t = &mut self.keys[k];
            if t.phase == Phase::Latched {
                t.low = t.low.min(t.d);
                if u32::from(t.d) + u32::from(lv.gr) <= u32::from(lv.lo) {
                    t.phase = Phase::Idle;
                } else if u32::from(t.d) >= u32::from(t.low) + u32::from(lv.margin) {
                    // lifted by the settling and pressed again: a new press
                    t.phase = Phase::Candidate;
                    t.peak = t.d;
                }
            }
            if t.phase == Phase::Idle && t.d >= lv.lo {
                t.phase = Phase::Candidate;
                t.peak = t.d;
            }
            if t.phase != Phase::Candidate {
                continue;
            }
            t.peak = t.peak.max(t.d);
            // what the pulse of the hand asks of this key: its regular depth, or as deep (in its own range) as the
            // lightest key of the stroke being made
            let ask_pm = if open_pulse { floor_pm.min(1000) } else { 1000 };
            let ask = (u32::from(lv.reach) * ask_pm / 1000)
                .saturating_sub(u32::from(lv.gh))
                .max(u32::from(lv.mid) + u32::from(lv.gr))
                .min(u32::from(lv.regular));
            let ask_of_reach = (ask * 1000 / u32::from(lv.reach.max(1))) as u16;
            let mut got = 0;
            if u32::from(t.d) >= ask {
                got = how::DEPTH;
            } else if t.d >= lv.mid
                && let Some((land, slowing)) = Self::landing(
                    t,
                    now_us,
                    tun.stop_us(spring_or_default(refs[k].spring)),
                    lv.gh,
                )
                && slowing
                && land >= ask
            {
                got = how::PROJECTED;
            }
            if got != 0 {
                t.phase = Phase::Down;
                t.how = got;
                t.ask = ask_of_reach;
                t.q = Self::engagement(t.peak, &lv);
                arrived |= mask(k);
            } else if u32::from(t.d) + u32::from(lv.gr) <= u32::from(lv.lo) {
                let peak = t.peak;
                t.phase = Phase::Idle;
                self.reject(k, peak, lv.reach, ask_of_reach);
            } else if t.d.abs_diff(t.r0d) <= lv.gr
                && t.d.abs_diff(t.r1d) <= lv.gr
                && t.d >= lv.mid
                && joiners & mask(k) == 0
            {
                // held still (it has moved no more than the noise of an empty key over the last two windows), part way: a
                // candidate for a gentle chord. A press slower than that guard per window is not told from still.
                still |= mask(k);
                amps[k] = (u32::from(t.d) * 1000 / u32::from(lv.reach.max(1))).min(1000);
            }
        }
        // A gentle chord: keys held still together that add up to one regular press arrive together. The floor is the
        // largest amplitude such that the keys at least that deep sum to a regular press, so that the lightest of them is as
        // deep as the pulse they make (no key is dragged in by the others that is lighter than the pulse).
        if still.count_ones() >= 2 {
            let mut floor = 0u32;
            for j in 0..NUM_KEYS {
                if still & mask(j) == 0 {
                    continue;
                }
                let sum: u32 = (0..NUM_KEYS)
                    .filter(|&k| still & mask(k) != 0 && amps[k] >= amps[j])
                    .map(|k| amps[k])
                    .sum();
                if sum >= 1000 && amps[j] > floor {
                    floor = amps[j];
                }
            }
            if floor > 0 {
                for k in 0..NUM_KEYS {
                    if still & mask(k) != 0 && amps[k] >= floor {
                        let lv = Levels::tuned(tun, cfg, &refs[k], k);
                        let t = &mut self.keys[k];
                        t.phase = Phase::Down;
                        t.how = how::GROUP;
                        t.ask = floor as u16;
                        t.q = Self::engagement(t.peak, &lv);
                        arrived |= mask(k);
                    }
                }
            }
        }
        // The seal: half of the hand's weight has let go. All of the stroke goes out together, and only then do the keys
        // that arrived in this scan start the next one (key-ups before key-downs, as `Capture` expects).
        if self.open != 0 && num * 2 >= den * 1000 {
            self.commit(*tun, cfg, refs, now_us);
        }
        for k in 0..NUM_KEYS {
            if holder_up & mask(k) != 0 {
                let lv = Levels::tuned(tun, cfg, &refs[k], k);
                let t = &mut self.keys[k];
                t.phase = if u32::from(t.d) + u32::from(lv.gr) > u32::from(lv.lo) {
                    Phase::Latched
                } else {
                    Phase::Idle
                };
                t.low = t.d;
            }
        }
        self.open |= arrived & !joiners;
        for k in 0..NUM_KEYS {
            self.out[k] = self.keys[k].phase == Phase::Down;
        }
        &self.out
    }

    /// Seals the stroke: every key of it is let go (key-up edges in `out`), the ones still held become ghosts.
    fn commit(&mut self, tun: Tuning, cfg: &DepthStrokeCfg, refs: &Refs, now_us: u32) {
        let mut tr = NO_TRACE;
        tr.t_us = now_us;
        tr.z = self.z;
        let mut bits = self.open;
        while bits != 0 {
            let k = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let lv = Levels::tuned(&tun, cfg, &refs[k], k);
            let t = &mut self.keys[k];
            if (tr.n as usize) < TRACE_KEYS {
                tr.keys[tr.n as usize] = TraceKey {
                    key: k as u8,
                    how: t.how,
                    peak: (u32::from(t.peak) * 1000 / u32::from(lv.reach.max(1))).min(1000) as u16,
                    ask: t.ask,
                    release: Self::released(t, &lv, now_us, spring_or_default(refs[k].spring)),
                };
                tr.n += 1;
            }
            t.phase = if u32::from(t.d) + u32::from(lv.gr) > u32::from(lv.lo) {
                Phase::Latched
            } else {
                Phase::Idle
            };
            t.low = t.d;
        }
        let room = TRACE_KEYS - tr.n as usize;
        let left = (self.n_rejects as usize).min(room);
        for i in 0..left {
            tr.keys[tr.n as usize + i] = self.rejects[i];
        }
        tr.left = left as u8;
        self.n_rejects = 0;
        self.open = 0;
        self.z = 0;
        self.strokes = self.strokes.wrapping_add(1);
        self.traces[self.trace_head as usize] = tr;
        self.trace_head = ((self.trace_head as usize + 1) % TRACES) as u8;
        self.trace_len = (self.trace_len + 1).min(TRACES as u8);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_is_small_and_fixed() {
        assert!(
            core::mem::size_of::<DepthStroke>() <= 4000,
            "{}",
            core::mem::size_of::<DepthStroke>()
        );
    }
}
