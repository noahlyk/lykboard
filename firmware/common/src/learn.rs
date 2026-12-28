//! A key's range (rest and bottom) learned on the fly, for a key with no calibration.
//!
//! One implementation, used by the full firmware (`frontend`, every key when there is no valid calibration page) and
//! the one-key proof-of-concept image (`steno-poc`, `docs/poc-one-key.md`):
//!
//! - [`Baseline`]: rest = the mean of a hands-off run of readings, rest noise = their peak-to-peak spread.
//! - [`RestLimits`]: whether that rest is one a working sensor gives. A key whose rest is not credible never learns.
//! - [`Learner`]: the key's direction and span (|bottom - rest|), learned from whole presses, never from single
//!   readings. Rest itself is tracked by the caller (`frontend`: slow drift at rest, never while pressed).
//!
//! # Why not "the deepest reading seen"
//!
//! The first learner took the bottom as the reading farthest from rest since plug-in, and its direction from the
//! first reading 200 LSB either way. One spike (the filter passes half a single-scan glitch), a bump, a magnet near
//! the board or one unusually hard press stretched the span for good, so ordinary presses no longer reached a deep
//! actuation point (the steno slot's 900 / 850 needs every press within 10 % of the learned bottom) until a replug;
//! and one glitch the wrong way before the first press fixed the direction backwards, so the key never pressed.
//!
//! # What the learner does instead
//!
//! It is fed once per visit (`frontend`: every 76 scans, 9.5 ms) with the lowest and highest filtered reading since
//! the last visit, the *window*. The level the key *held* for a whole window is the window's lowest reading along the
//! press direction, so a spike or a mux settling glitch (one scan) never counts, only a level held for 9.5 ms does.
//!
//! - **Presses, not readings.** A press starts when the held level is `start` away from rest (a fifth of the span in
//!   use, 100..=300 LSB: twice the noisiest credible rest, above neighbour cross-talk), and ends when a whole window
//!   is back within half of that. It counts only if it held `start` for at least [`MIN_HELD_VISITS`] windows (a real
//!   press goes down, stays, comes back up), lasted at most [`MAX_PRESS_VISITS`] (a resting finger or a held key is
//!   not a keystroke), and fewer than [`CROWD_KEYS`] keys were in a press with it (a bump, a hand on the board or a
//!   magnet moves many keys at once; a steno chord is at most a dozen). Its *peak* is the deepest held level.
//! - **Bottom from typical presses.** The last [`RING`] accepted peaks are kept; the span is their lower median (the
//!   4th smallest of 8), so up to half of them can be outliers (hard bottom-outs, glitches) without moving it, and at
//!   least five of the last eight presses reach full depth. Once [`CONFIDENT_PRESSES`] presses are in, it rises by at
//!   most an eighth per press; it may fall at once (falling only makes presses reach further).
//! - **Self-healing.** Old peaks leave the ring, so an over-extended span comes back to what presses reach within a
//!   few presses (four presses that all fall short pull it down to the deepest of them, so they reach full depth).
//! - **Sanity bounds.** The span in use stays within [`SPAN_MIN`]..=[`SPAN_MAX`] (the calibration's minimum swing,
//!   and the SC4702's full swing under the Jade magnet plus margin), within the distance from rest to the ADC rail the
//!   key moves toward, and, once [`MEDIAN_KEYS`] keys are confident, within a quarter to twice the board's median
//!   span (the sensors and magnets are all alike). A key held to a bound is reported as [`LearnState::Clamped`].
//! - **Direction.** Unknown until the first accepted press, which sets it; two accepted presses in a row the other
//!   way turn it round (a bump that looked like a press cannot lock a key backwards). While it is unknown the depth
//!   is read either way, past a dead zone of [`EITHER_DEAD`] (the band within which a key may have been slightly held
//!   at plug-in), so a small offset never reads as a press.
//! - **Fast start.** Before any press the span is [`DEFAULT_SPAN`], about half a real key's, so the first keystroke
//!   types (even at a 900 actuation point) and a light touch does not.
//!
//! - **Measured on the way.** The rest noise (peak to peak over the quiet windows, biased toward the larger ones),
//!   the held-down noise (the windows near the bottom of each press) and the spring speed (80 % to 20 % of the
//!   travel, timed scan by scan by `frontend` for the keys in a press, as the calibration procedure times it).
//! - **Lock-in.** Once eight presses in the learned direction agree (the middle four within 12.5 % of the span), no
//!   press the other way is pending, the key is inside the sanity bounds and both noises are measured
//!   ([`Learner::lock_ready`]), the key locks at the second smallest of the eight peaks: it becomes a calibrated key,
//!   the firmware stores it (`app/src/autocal.rs`, batched and rarely) and learning stops. A locked key (also one
//!   calibrated by hand) is only watched: [`UNLOCK_PRESSES`] presses in a row that peak below [`SHORT_PM`] of its span,
//!   two the other way, or a rest level that sat at the drift limit for half a minute (`frontend`) send it back to
//!   learning, starting from those presses, so a stale calibration fixes itself instead of losing keystrokes.
//!
//! A stored calibration (locked in, or the manual one) is used as it is at the next plug-in; `calib wipe` sends a key
//! back to learning.

use crate::bootkey::FALLBACK_DELTA;
use crate::calib::{ADC_MAX, KeyCal, MIN_SPAN, NOISY_REST_P2P};
use crate::settings::TRAVEL_FULL;

/// Mean and peak-to-peak spread of a run of readings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Baseline {
    sum: u32,
    n: u32,
    lo: u16,
    hi: u16,
}

impl Default for Baseline {
    fn default() -> Self {
        Self::new()
    }
}

impl Baseline {
    pub const fn new() -> Self {
        Self {
            sum: 0,
            n: 0,
            lo: ADC_MAX,
            hi: 0,
        }
    }

    /// Adds one reading (clamped to the ADC range).
    pub fn add(&mut self, raw: u16) {
        let s = raw.min(ADC_MAX);
        self.sum += u32::from(s);
        self.n += 1;
        self.lo = self.lo.min(s);
        self.hi = self.hi.max(s);
    }

    pub const fn count(&self) -> u32 {
        self.n
    }

    /// The mean, rounded (0 with no reading).
    pub const fn level(&self) -> u16 {
        let n = if self.n == 0 { 1 } else { self.n };
        ((self.sum + self.n / 2) / n) as u16
    }

    /// Peak-to-peak spread; `u16::MAX` with no reading (nothing measured is not quiet).
    pub const fn noise(&self) -> u16 {
        if self.n == 0 {
            u16::MAX
        } else {
            self.hi - self.lo
        }
    }
}

/// Where a working, untouched sensor rests and how still it is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RestLimits {
    /// Lowest credible rest level, inclusive.
    pub min: u16,
    /// Highest credible rest level, inclusive.
    pub max: u16,
    /// Largest credible rest noise (peak to peak), inclusive.
    pub max_noise: u16,
}

/// Mid-scale of the 12-bit ADC: a Hall sensor's output with no field.
pub const MID_SCALE: u16 = 2048;

/// Lowest rest level taken as a fitted sensor (the proof-of-concept image's `FITTED_REST`, from the first board:
/// fitted keys rest at about 1400-1750, empty sockets float at about 430-1100).
pub const FITTED_REST_MIN: u16 = 1300;

impl RestLimits {
    /// The full firmware, for keys with no calibration (applied to the raw readings averaged at power-up):
    ///
    /// - level [`FITTED_REST_MIN`]..=2648 (mid-scale + `bootkey::FALLBACK_DELTA`). Measured on the first board
    ///   (2026-12, `poc/src/lib.rs`): a fitted SC4702 under a Jade magnet rests at about 1400-1750 and bottoms out at
    ///   about 300-400 (the reading falls), an empty socket floats at about 430-1100, a GND-tied input reads 0. The
    ///   old lower edge (mid-scale - 600 = 1448) disabled fitted keys resting at 1400-1447 until the board was
    ///   calibrated. The upper edge is not measured (no key rests above mid-scale on that board).
    /// - noise at most `calib::NOISY_REST_P2P` (48 LSB p2p, raw): the calibration flags a key above it as noisy.
    pub const FIRMWARE: Self = Self {
        min: FITTED_REST_MIN,
        max: MID_SCALE + FALLBACK_DELTA,
        max_noise: NOISY_REST_P2P,
    };

    /// Rests that are not at either rail: more than `margin` counts from 0 and from 4095, any noise up to `max_noise`.
    pub const fn off_the_rails(margin: u16, max_noise: u16) -> Self {
        Self {
            min: margin + 1,
            max: ADC_MAX - margin - 1,
            max_noise,
        }
    }

    pub const fn level_ok(&self, level: u16) -> bool {
        level >= self.min && level <= self.max
    }

    pub const fn noise_ok(&self, noise: u16) -> bool {
        noise <= self.max_noise
    }

    /// A rest a working sensor gives: the key may learn its range from it.
    pub const fn credible(&self, level: u16, noise: u16) -> bool {
        self.level_ok(level) && self.noise_ok(noise)
    }
}

/// Span before any press, LSB.
///
/// About half the span a fitted key showed on the first board (rest 1400-1750, bottom 300-400), three times
/// `MIN_SPAN`. A full press of a normal key reaches full depth, so the first keystroke types
/// at any actuation point; a light touch (under about a quarter of a real key's travel) does not reach a typing one.
pub const DEFAULT_SPAN: u16 = 600;
/// Smallest span in use: the calibration's minimum swing of a working key (`calib::MIN_SPAN`).
pub const SPAN_MIN: u16 = MIN_SPAN;
/// Largest span in use.
///
/// The SC4702's whole swing at the Jade's 68 mT is 1687 LSB (`docs/wireless-noise-study.md`),
/// magnets vary by +-10 %; 2000 leaves margin over that and is about 1.5 x the first board's keys.
pub const SPAN_MAX: u16 = 2000;
/// Accepted press peaks kept per key.
pub const RING: usize = 8;
/// Accepted presses (in the learned direction) after which the span counts as confident: from then on it rises by at
/// most an eighth per press.
pub const CONFIDENT_PRESSES: u8 = 3;
/// Once confident, the span rises by at most `span / RISE_DIV` per accepted press.
pub const RISE_DIV: u16 = 8;
/// A press starts at `span / START_DIV` from rest, clamped to `START_MIN..=START_MAX`, and ends when a whole window is
/// back within half of that.
pub const START_DIV: u16 = 5;
/// Twice the noisiest credible rest (48 LSB p2p), half of `MIN_SPAN`.
pub const START_MIN: u16 = 100;
pub const START_MAX: u16 = 300;
/// Windows (visits) a press must hold `start` to count: 2 x 9.5 ms in the full firmware. A glitch, a mux settling
/// error or a bump of a few milliseconds is not a press.
pub const MIN_HELD_VISITS: u8 = 2;
/// Windows after which a press no longer counts (200 x 9.5 ms = 1.9 s): a resting finger or a held key.
pub const MAX_PRESS_VISITS: u8 = 200;
/// Accepted presses in a row against the learned direction that turn it round (a locked key: unlock it).
pub const FLIP_PRESSES: u8 = 2;
/// Confident keys needed before the board's median span bounds the others (a quarter to twice the median).
pub const MEDIAN_KEYS: u8 = 8;
/// A press during which more than this many keys were in a press is not learned from (a bump, a hand on the board,
/// a magnet). A steno chord is at most a dozen keys.
pub const CROWD_KEYS: u8 = 20;
/// While the direction is unknown, the depth counts only past this distance from rest either way (the frontend's
/// `SETTLE_BAND`: a key slightly held at plug-in is let go by at most that much).
pub const EITHER_DEAD: u16 = 150;
/// Locking: the middle half of the eight kept peaks (3rd to 6th smallest) must lie within `1 / LOCK_SPREAD_DIV` of
/// the span (12.5 %): the presses agree.
pub const LOCK_SPREAD_DIV: u16 = 8;
/// Locking: rest windows seen (quiet, not in a press), so the rest noise is measured: 200 x 9.5 ms = 1.9 s in all.
pub const LOCK_QUIET_WINDOWS: u16 = 200;
/// Locking: presses whose held-down noise was measured.
pub const LOCK_BOTTOM_PRESSES: u8 = 3;
/// Locked: a press that peaks below this share of the span (thousandths) falls short of a deep actuation point ...
pub const SHORT_PM: u32 = 850;
/// ... and this many in a row unlock the key: it learns again, starting from those presses.
pub const UNLOCK_PRESSES: u8 = 3;

const _: () = assert!(
    SPAN_MIN > EITHER_DEAD
        && DEFAULT_SPAN >= SPAN_MIN
        && DEFAULT_SPAN <= SPAN_MAX
        && START_MIN <= START_MAX
        && CONFIDENT_PRESSES as usize <= RING
        && RING == 8
        && FLIP_PRESSES >= 1
        && UNLOCK_PRESSES >= 1
        && SPAN_MAX <= ADC_MAX
);

/// The direction a key moves the reading when pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// Not learned yet (no accepted press).
    Unknown,
    Rising,
    Falling,
}

impl Way {
    pub const fn of(c: &KeyCal) -> Self {
        if c.bottom >= c.rest {
            Self::Rising
        } else {
            Self::Falling
        }
    }
}

/// How far the learner trusts a key's range (`LearnStatus`; 1-3 also in `KeyStatus` flag bits 6-7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum LearnState {
    /// Fewer than `CONFIDENT_PRESSES` accepted presses: the default span or a first estimate.
    Learning = 1,
    /// Enough presses, and the span is the key's own estimate.
    Confident = 2,
    /// The key's own estimate is outside the sanity bounds (priors, rail, board median); the bound is used.
    Clamped = 3,
    /// Locked in: calibrated (learned and saved, or the manual calibration). Only watched for presses that fall short
    /// and for a rest that wandered off.
    Locked = 4,
}

impl LearnState {
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::Learning),
            2 => Some(Self::Confident),
            3 => Some(Self::Clamped),
            4 => Some(Self::Locked),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Learning => "learning",
            Self::Confident => "confident",
            Self::Clamped => "clamped",
            Self::Locked => "locked",
        }
    }
}

/// Smallest and largest span a key may use (before the rail limit, which the learner applies itself).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub floor: u16,
    pub ceil: u16,
}

impl Bounds {
    /// The physical priors alone.
    pub const PRIOR: Self = Self {
        floor: SPAN_MIN,
        ceil: SPAN_MAX,
    };

    /// The priors, narrowed by the board's median span (of the confident keys) when there is one: a quarter to twice
    /// it.
    pub const fn with_median(median: Option<u16>) -> Self {
        let Some(m) = median else {
            return Self::PRIOR;
        };
        let floor = if m / 4 > SPAN_MIN { m / 4 } else { SPAN_MIN };
        let twice = m.saturating_mul(2);
        let ceil = if twice < SPAN_MAX { twice } else { SPAN_MAX };
        Self {
            floor,
            ceil: if ceil < floor { floor } else { ceil },
        }
    }
}

/// A press in progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Press {
    /// `Unknown`: no press in progress.
    way: Way,
    /// Deepest level held for a whole window, LSB from rest.
    peak: u16,
    /// Windows that held `start` or more.
    held: u8,
    /// Windows since the press started.
    visits: u8,
    /// Too many keys were in a press at once at some point.
    crowded: bool,
    /// Sum and count of the peak-to-peak spread of the windows near the peak (the held-down noise).
    bottom_sum: u32,
    bottom_n: u8,
}

impl Press {
    const NONE: Self = Self {
        way: Way::Unknown,
        peak: 0,
        held: 0,
        visits: 0,
        crowded: false,
        bottom_sum: 0,
        bottom_n: 0,
    };
}

/// What the learner measured of a key besides its range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Measured {
    /// Rest noise, peak to peak LSB over a window (biased toward the larger windows), 0 before any.
    pub rest_noise: u16,
    /// Quiet rest windows seen (saturating).
    pub quiet: u16,
    /// Held-down noise, peak to peak LSB over a window near the bottom of a press, 0 before any.
    pub bottom_noise: u16,
    /// Presses it was measured on (saturating).
    pub bottoms: u8,
    /// The three fastest spring returns (80 % to 20 % of travel), in scans, fastest first; `u8::MAX`: none.
    pub returns: [u8; 3],
}

impl Measured {
    const NONE: Self = Self {
        rest_noise: 0,
        quiet: 0,
        bottom_noise: 0,
        bottoms: 0,
        returns: [u8::MAX; 3],
    };

    /// Spring speed in thousandths of travel per millisecond at `scan_hz`, from the second fastest return (one odd one
    /// does not count); 0: none timed. The calibration's `release_speed` in the same units.
    pub const fn spring_speed(&self, scan_hz: u32) -> u8 {
        let scans = if self.returns[1] == u8::MAX {
            self.returns[0]
        } else {
            self.returns[1]
        };
        if scans == u8::MAX || scans == 0 {
            return 0;
        }
        let units = (RETURN_FROM_PM - RETURN_TO_PM) as u32 * (scan_hz / 1000);
        let v = units / scans as u32;
        if v > 255 { 255 } else { v as u8 }
    }
}

/// A spring return is timed from this share of the travel (thousandths) down to `RETURN_TO_PM`, as the calibration
/// does (`calib::RELEASE_FROM` / `RELEASE_TO`) ...
pub const RETURN_FROM_PM: u16 = 800;
pub const RETURN_TO_PM: u16 = 200;
/// ... and counts when it took this many scans (1 to 12 ms at 8 kHz): slower is a finger easing off.
pub const RETURN_SCANS: core::ops::RangeInclusive<u8> = 8..=96;

/// One key's learned direction and span (see the module comment). Rest is the caller's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Learner {
    way: Way,
    /// The key's own estimate, LSB.
    est: u16,
    /// The span in use: `est` within the bounds (a locked key: the calibrated span).
    span: u16,
    clamped: bool,
    /// Peaks of the last accepted presses in `way`, LSB (a ring, `n` of them valid).
    peaks: [u16; RING],
    n: u8,
    head: u8,
    /// Accepted presses since the start (any direction), saturating.
    presses: u16,
    /// Accepted presses in a row the other way, and their peaks.
    against: u8,
    against_peaks: [u16; FLIP_PRESSES as usize],
    /// Locked in (calibrated): the range is fixed, presses are only watched.
    locked: bool,
    /// Locked: presses in a row that fell short, and their peaks.
    short: u8,
    short_peaks: [u16; UNLOCK_PRESSES as usize],
    /// A locked key turned back to learning since the caller last asked (`take_unlocked`).
    unlocked: bool,
    press: Press,
    measured: Measured,
}

impl Default for Learner {
    fn default() -> Self {
        Self::new()
    }
}

impl Learner {
    /// Nothing learned: direction unknown, `DEFAULT_SPAN`.
    pub const fn new() -> Self {
        Self {
            way: Way::Unknown,
            est: DEFAULT_SPAN,
            span: DEFAULT_SPAN,
            clamped: false,
            peaks: [0; RING],
            n: 0,
            head: 0,
            presses: 0,
            against: 0,
            against_peaks: [0; FLIP_PRESSES as usize],
            locked: false,
            short: 0,
            short_peaks: [0; UNLOCK_PRESSES as usize],
            unlocked: false,
            press: Press::NONE,
            measured: Measured::NONE,
        }
    }

    /// A key with a calibration (learned and saved, or the manual one): locked at its range, only watched.
    pub const fn locked_at(c: &KeyCal) -> Self {
        let mut l = Self::new();
        l.way = Way::of(c);
        l.est = c.span();
        l.span = c.span();
        l.locked = true;
        l.measured.rest_noise = c.noise;
        l.measured.bottom_noise = c.noise_bottom;
        l
    }

    pub const fn way(&self) -> Way {
        self.way
    }

    /// The span in use, LSB (never 0: at least `SPAN_MIN`, the default, or the calibrated one).
    pub const fn span(&self) -> u16 {
        self.span
    }

    /// The key's own estimate before the bounds, LSB.
    pub const fn estimate(&self) -> u16 {
        self.est
    }

    /// Accepted presses since the start, saturating.
    pub const fn presses(&self) -> u16 {
        self.presses
    }

    /// Accepted peaks in the learned direction that the span comes from (at most `RING`).
    pub const fn samples(&self) -> u8 {
        self.n
    }

    pub const fn measured(&self) -> &Measured {
        &self.measured
    }

    pub const fn locked(&self) -> bool {
        self.locked
    }

    /// Enough presses in the learned direction for the board's median (or locked).
    pub const fn confident(&self) -> bool {
        self.locked || self.n >= CONFIDENT_PRESSES
    }

    pub const fn state(&self) -> LearnState {
        if self.locked {
            LearnState::Locked
        } else if self.n == 0 {
            LearnState::Learning
        } else if self.clamped {
            LearnState::Clamped
        } else if self.n >= CONFIDENT_PRESSES {
            LearnState::Confident
        } else {
            LearnState::Learning
        }
    }

    /// A press is in progress (and not yet too long to count): for the crowd count.
    pub const fn in_press(&self) -> bool {
        !matches!(self.press.way, Way::Unknown) && self.press.visits <= MAX_PRESS_VISITS
    }

    /// Distance from rest at which a press starts, LSB.
    pub const fn start(&self) -> u16 {
        let s = self.span / START_DIV;
        if s < START_MIN {
            START_MIN
        } else if s > START_MAX {
            START_MAX
        } else {
            s
        }
    }

    /// Shallowest peak that counts as a press, LSB: `SPAN_MIN` (a working key's smallest swing), and once the span
    /// is confident a third of it (a finger resting on the key is a touch, not a press).
    pub const fn min_peak(&self) -> u16 {
        let third = self.span / 3;
        if self.confident() && third > SPAN_MIN {
            third
        } else {
            SPAN_MIN
        }
    }

    /// The key went back from locked to learning since the last call.
    pub const fn take_unlocked(&mut self) -> bool {
        let u = self.unlocked;
        self.unlocked = false;
        u
    }

    /// One timed spring return (`RETURN_FROM_PM` to `RETURN_TO_PM` of the span), in scans.
    pub const fn spring_return(&mut self, scans: u8) {
        if scans < *RETURN_SCANS.start() || scans > *RETURN_SCANS.end() {
            return;
        }
        let mut x = scans;
        let mut i = 0;
        while i < 3 {
            if x < self.measured.returns[i] {
                core::mem::swap(&mut self.measured.returns[i], &mut x);
            }
            i += 1;
        }
    }

    /// Everything needed to lock in is there: eight presses in the learned direction that agree within 12.5 %, no
    /// press the other way pending, inside the sanity bounds, the rest noise and the held-down noise measured.
    pub fn lock_ready(&self) -> bool {
        if self.locked
            || matches!(self.way, Way::Unknown)
            || self.n as usize != RING
            || self.against != 0
            || self.clamped
            || self.measured.quiet < LOCK_QUIET_WINDOWS
            || self.measured.bottoms < LOCK_BOTTOM_PRESSES
        {
            return false;
        }
        let v = self.sorted();
        v[5] - v[2] <= v[3] / LOCK_SPREAD_DIV
    }

    /// Locks in at the second smallest kept peak (seven of the eight presses reached it, the eighth was within the
    /// 12.5 % spread of the middle ones), within the bounds and the rail. Returns the calibration entry to store.
    pub fn lock(&mut self, rest: u16, bounds: Bounds) -> Option<KeyCal> {
        if !self.lock_ready() {
            return None;
        }
        self.est = self.sorted()[1];
        self.apply(rest, bounds);
        self.locked = true;
        self.short = 0;
        let mut c = self.cal(rest)?;
        c.noise = self.measured.rest_noise;
        c.noise_bottom = self.measured.bottom_noise.max(1);
        Some(c)
    }

    /// One visit: `lo` and `hi` are the lowest and highest (filtered) reading since the last one, `rest` the rest
    /// level in use now, `crowd` whether more than `CROWD_KEYS` keys are in a press. True when the direction or the
    /// span in use changed.
    pub fn visit(&mut self, lo: u16, hi: u16, rest: u16, crowd: bool, bounds: Bounds) -> bool {
        let before = (self.way, self.span);
        let (lo, hi) = (lo.min(ADC_MAX), hi.min(ADC_MAX));
        // the level held for the whole window, each way
        let up_held = lo.saturating_sub(rest);
        let down_held = rest.saturating_sub(hi);
        let start = self.start();
        if matches!(self.press.way, Way::Unknown) {
            let (way, held) = if up_held >= start {
                (Way::Rising, up_held)
            } else if down_held >= start {
                (Way::Falling, down_held)
            } else {
                (Way::Unknown, 0)
            };
            if matches!(way, Way::Unknown) {
                // a quiet window at rest: the rest noise
                if hi.abs_diff(rest) < start / 2 && lo.abs_diff(rest) < start / 2 {
                    self.quiet_window(hi - lo);
                }
            } else {
                self.press = Press {
                    way,
                    peak: held,
                    held: 1,
                    visits: 1,
                    crowded: crowd,
                    ..Press::NONE
                };
            }
        } else {
            let p = &mut self.press;
            // held: the shallowest point of the window; deepest: its deepest point
            let (held, deepest) = match p.way {
                Way::Rising => (up_held, hi.saturating_sub(rest)),
                _ => (down_held, rest.saturating_sub(lo)),
            };
            p.visits = p.visits.saturating_add(1);
            if held >= start {
                p.held = p.held.saturating_add(1);
                // near the deepest held so far, after the first window: leaning on the key
                if u32::from(held) * 8 >= u32::from(p.peak) * 7 && p.bottom_n < u8::MAX {
                    p.bottom_sum += u32::from(hi - lo);
                    p.bottom_n += 1;
                }
            }
            p.peak = p.peak.max(held);
            p.crowded |= crowd;
            if deepest < start / 2 {
                let done = *p;
                self.press = Press::NONE;
                if done.held >= MIN_HELD_VISITS
                    && done.visits <= MAX_PRESS_VISITS
                    && !done.crowded
                    && done.peak >= self.min_peak()
                {
                    if done.bottom_n > 0 {
                        self.bottom_window((done.bottom_sum / u32::from(done.bottom_n)) as u16);
                    }
                    self.accept(done.way, done.peak);
                }
            }
        }
        if !self.locked {
            self.apply(rest, bounds);
        }
        (self.way, self.span) != before
    }

    /// Rest noise: rises a quarter of the way to a larger window, falls a sixteenth of the way to a smaller one (a
    /// high quantile of the windows, without keeping them).
    const fn quiet_window(&mut self, p2p: u16) {
        let m = &mut self.measured;
        if m.quiet == 0 {
            m.rest_noise = p2p;
        } else if p2p > m.rest_noise {
            m.rest_noise += (p2p - m.rest_noise).div_ceil(4);
        } else {
            m.rest_noise -= (m.rest_noise - p2p) / 16;
        }
        m.quiet = m.quiet.saturating_add(1);
    }

    /// Held-down noise of one press: the mean of its windows near the bottom, smoothed over presses.
    const fn bottom_window(&mut self, p2p: u16) {
        let m = &mut self.measured;
        if m.bottoms == 0 {
            m.bottom_noise = p2p;
        } else if p2p > m.bottom_noise {
            m.bottom_noise += (p2p - m.bottom_noise).div_ceil(4);
        } else {
            m.bottom_noise -= (m.bottom_noise - p2p) / 8;
        }
        m.bottoms = m.bottoms.saturating_add(1);
    }

    /// Learns from one accepted press.
    fn accept(&mut self, way: Way, peak: u16) {
        self.presses = self.presses.saturating_add(1);
        if self.locked {
            if way == self.way {
                self.against = 0;
                if u32::from(peak) * 1000 < u32::from(self.span) * SHORT_PM {
                    self.short_peaks[self.short as usize] = peak;
                    self.short += 1;
                    if self.short >= UNLOCK_PRESSES {
                        // the calibration no longer fits how the key is pressed: learn again from those presses
                        self.locked = false;
                        self.unlocked = true;
                        self.short = 0;
                        self.n = 0;
                        self.head = 0;
                        let peaks = self.short_peaks;
                        for p in peaks {
                            self.push(p);
                        }
                        self.est = self.lower_median();
                    }
                } else {
                    self.short = 0;
                }
                return;
            }
        } else if self.way == way || matches!(self.way, Way::Unknown) {
            self.way = way;
            self.against = 0;
            let was_confident = self.confident();
            self.push(peak);
            let target = self.lower_median();
            self.est = if was_confident && target > self.est {
                target.min(self.est.saturating_add(self.est / RISE_DIV))
            } else {
                target
            };
            return;
        }
        // the other way: a bump or a backwards start; enough of them in a row turn the key round
        self.against_peaks[self.against as usize] = peak;
        self.against += 1;
        if self.against >= FLIP_PRESSES {
            if self.locked {
                self.locked = false;
                self.unlocked = true;
            }
            self.way = way;
            self.n = 0;
            self.head = 0;
            self.against = 0;
            self.short = 0;
            let peaks = self.against_peaks;
            for p in peaks {
                self.push(p);
            }
            self.est = self.lower_median();
        }
    }

    /// Back to learning from scratch in the same direction (a locked key whose rest wandered off): the span stays
    /// until presses say otherwise.
    pub const fn unlock(&mut self) {
        if self.locked {
            self.locked = false;
            self.unlocked = true;
        }
        self.n = 0;
        self.head = 0;
        self.short = 0;
        self.against = 0;
    }

    const fn push(&mut self, peak: u16) {
        self.peaks[self.head as usize] = peak;
        self.head = if self.head as usize + 1 == RING {
            0
        } else {
            self.head + 1
        };
        if (self.n as usize) < RING {
            self.n += 1;
        }
    }

    /// The kept peaks, smallest first (the first `n` are valid).
    fn sorted(&self) -> [u16; RING] {
        let n = self.n as usize;
        let mut v = self.peaks;
        // insertion sort: at most 8 values, once per accepted press
        for i in 1..n {
            let mut j = i;
            while j > 0 && v[j - 1] > v[j] {
                v.swap(j - 1, j);
                j -= 1;
            }
        }
        v
    }

    /// The `(n - 1) / 2`-th smallest kept peak (the one peak, the smaller of two, the 4th smallest of 8).
    fn lower_median(&self) -> u16 {
        let n = self.n as usize;
        if n == 0 {
            return self.est;
        }
        self.sorted()[(n - 1) / 2]
    }

    /// Applies new bounds (the board's median moved); true when the span in use changed. A locked key keeps its own.
    pub const fn rebound(&mut self, rest: u16, bounds: Bounds) -> bool {
        if self.locked {
            return false;
        }
        let before = self.span;
        self.apply(rest, bounds);
        self.span != before
    }

    /// The span in use from the estimate, the bounds and the rail.
    const fn apply(&mut self, rest: u16, bounds: Bounds) {
        let rest = if rest > ADC_MAX { ADC_MAX } else { rest };
        let rail = match self.way {
            Way::Rising => ADC_MAX - rest,
            Way::Falling => rest,
            Way::Unknown => {
                if rest > ADC_MAX - rest {
                    rest
                } else {
                    ADC_MAX - rest
                }
            }
        };
        let floor = bounds.floor;
        let mut ceil = if bounds.ceil < rail {
            bounds.ceil
        } else {
            rail
        };
        if ceil < floor {
            ceil = floor;
        }
        let span = if self.est < floor {
            floor
        } else if self.est > ceil {
            ceil
        } else {
            self.est
        };
        self.clamped = span != self.est;
        self.span = span;
    }

    /// Distance of a reading from `rest` toward a press and the full-depth distance, LSB: along the learned direction
    /// (the other way is rest), or either way past `EITHER_DEAD` while the direction is unknown.
    pub const fn along(&self, reading: u16, rest: u16) -> (u16, u16) {
        let reading = if reading > ADC_MAX { ADC_MAX } else { reading };
        match self.way {
            Way::Rising => (reading.saturating_sub(rest), self.span),
            Way::Falling => (rest.saturating_sub(reading), self.span),
            Way::Unknown => (
                reading.abs_diff(rest).saturating_sub(EITHER_DEAD),
                self.span - EITHER_DEAD,
            ),
        }
    }

    /// Depth of a reading, 0..=`TRAVEL_FULL` (`frontend` computes the same with a reciprocal).
    pub const fn depth(&self, reading: u16, rest: u16) -> u16 {
        let (moved, full) = self.along(reading, rest);
        let d = moved as u32 * TRAVEL_FULL as u32 / full as u32;
        if d > TRAVEL_FULL as u32 {
            TRAVEL_FULL
        } else {
            d as u16
        }
    }

    /// The range as a calibration entry from a rest level (noise as measured), once the direction is known.
    pub const fn cal(&self, rest: u16) -> Option<KeyCal> {
        let bottom = match self.way {
            Way::Unknown => return None,
            Way::Rising => rest.saturating_add(self.span),
            Way::Falling => rest.saturating_sub(self.span),
        };
        Some(KeyCal {
            rest,
            bottom: if bottom > ADC_MAX { ADC_MAX } else { bottom },
            noise: self.measured.rest_noise,
            noise_bottom: self.measured.bottom_noise,
        })
    }
}

/// The board's median span of the confident keys, from a histogram (`MEDIAN_BIN` LSB per bin), kept up to date as
/// keys change their estimate: no sort on the scan path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpanMedian {
    bins: [u8; MEDIAN_BINS],
    count: u8,
    median: Option<u16>,
}

/// Histogram bin width, LSB (a median within 32 LSB of the true one is plenty for a quarter-to-twice bound).
pub const MEDIAN_BIN: u16 = 64;
const MEDIAN_BINS: usize = (SPAN_MAX / MEDIAN_BIN) as usize + 1;
/// A key's entry in the histogram: none.
pub const NO_BIN: u8 = u8::MAX;

impl Default for SpanMedian {
    fn default() -> Self {
        Self::new()
    }
}

impl SpanMedian {
    pub const fn new() -> Self {
        Self {
            bins: [0; MEDIAN_BINS],
            count: 0,
            median: None,
        }
    }

    /// The bin of a key's estimate (`NO_BIN` for a key that is neither confident nor locked).
    pub const fn bin_of(l: &Learner) -> u8 {
        if !l.confident() {
            return NO_BIN;
        }
        let e = if l.est > SPAN_MAX { SPAN_MAX } else { l.est };
        (e / MEDIAN_BIN) as u8
    }

    /// Moves one key from bin `old` to bin `new` (either may be `NO_BIN`).
    pub fn change(&mut self, old: u8, new: u8) {
        if old == new {
            return;
        }
        if old != NO_BIN {
            self.bins[old as usize] -= 1;
            self.count -= 1;
        }
        if new != NO_BIN {
            self.bins[new as usize] += 1;
            self.count += 1;
        }
        self.median = if self.count < MEDIAN_KEYS {
            None
        } else {
            let half = self.count.div_ceil(2);
            let mut seen = 0u8;
            let mut at = 0;
            for (i, &b) in self.bins.iter().enumerate() {
                seen += b;
                if seen >= half {
                    at = i;
                    break;
                }
            }
            Some(at as u16 * MEDIAN_BIN + MEDIAN_BIN / 2)
        };
    }

    /// The median span of the confident keys, once there are `MEDIAN_KEYS` of them.
    pub const fn median(&self) -> Option<u16> {
        self.median
    }

    pub const fn bounds(&self) -> Bounds {
        Bounds::with_median(self.median)
    }
}
