//! Front end of the scan: raw ADC reading -> filtered reading -> calibrated depth, for every key, plus rest tracking.
//!
//! This is the per-key part of the hot path, so it is one pass over a flat array with no division and no branch on
//! the calibration kind: at construction every key is reduced to a rest level, a direction and a reciprocal of its
//! span. `depth` equals `calib::KeyCalibration::distance` of `filter::Ema` exactly (tested for every span and
//! every reading), it is only cheaper.
//!
//! # Rest tracking
//!
//! A Hall sensor's rest output moves with temperature (the sensor's offset and the magnet both drift), and the
//! calibration page was written at one temperature. Without correction a warm board reads every key as slightly
//! pressed or slightly lifted, which eats the top dead zone and shifts every actuation point. So the rest level
//! follows the reading while the key is at rest:
//!
//! - within `window` of the current rest level (the key is up, this is drift or noise): follow slowly, time constant
//!   about `2^DRIFT_SLOW_SHIFT` visits (5 s);
//! - beyond the window on the side a key cannot physically reach (above rest): the rest level is wrong, follow fast
//!   (`2^DRIFT_FAST_SHIFT` visits, 0.15 s);
//! - beyond the window on the pressed side: the key is being pressed, hold still.
//!
//! The span is kept (an offset drift moves rest and bottom together) and the correction is limited to `limit` either
//! way from the calibrated rest, so a key that is held down for an hour cannot walk its own rest level away. One key
//! is visited per scan, round robin (each key every 76 scans = 9.5 ms), so tracking costs the hot path a constant
//! handful of instructions, not a pass over the keys. At power-up the offset starts from the rest reading taken
//! during boot when that is within the limit. Every constant here is a starting point to tune on the bench.
//!
//! # Keys without a calibration: travel learned on the fly
//!
//! With no valid calibration page every key whose power-up rest is credible (`learn::RestLimits::FIRMWARE`: near
//! mid-scale and quiet; the others are `Disabled` by `Calibration::fallback` and never type) learns its travel while
//! it is used (`learn::Travel`, the same learner as the one-key image): rest = the power-up reading, bottom = the
//! filtered reading farthest from it, the direction fixed once that is `MIN_SPAN` away, the bottom only growing.
//! Until then the key has no travel (depth 0, it cannot press). Once learned, its rest and bottom are turned into the
//! same rest, direction and span reciprocal a calibrated key has, so its depth is exactly `KeyCal::distance` of the
//! learned entry and actuation, rapid trigger, profiles and steno use it unchanged; rest tracking then works as for a
//! calibrated key. The hot path only keeps each key's lowest and highest filtered reading (two min/max, no branch);
//! the learner runs on the key's round-robin visit (every 9.5 ms) from those. Nothing learned is stored.
//!
//! # A key held at plug-in, without a calibration
//!
//! Uncalibrated keys take their rest level from the power-up reading and learn their travel from it, so a key held
//! at plug-in would learn its travel the wrong way round when it is let go and then read pressed at rest. The sensors are all alike: a key whose
//! power-up reading is more than `SETTLE_BAND` from the median of all of them is not trusted. It sends nothing until
//! its reading has come back near the median and stayed there (it was let go), which then is its rest level (and it
//! starts learning from there). A key that only rests a little off the others (within `bootkey::FALLBACK_DELTA`) is
//! also settled by its first full press, which goes further from the median than where it rested. With a single
//! credible key (a partly built board) the median is that key, so this guard does nothing there.

use crate::bootkey::FALLBACK_DELTA;
use crate::calib::{Calibration, KeyCal, KeyCalibration, MIN_SPAN};
use crate::keytable::NUM_KEYS;
use crate::learn::Travel;
use crate::settings::{
    DRIFT_FAST_SHIFT, DRIFT_SLOW_SHIFT, DRIFT_TRACKING, FILTER_SHIFT, TRAVEL_FULL,
};

/// Fractional bits of the filter accumulator (as `filter::Ema`).
const FRAC: u32 = 8;
/// Fractional bits of the drift offset: enough that the slow follower does not stall short of its target.
const OFF_FRAC: u32 = 16;
/// The slow window is the span divided by this (3 % of travel), at least `MIN_WINDOW` LSB.
const WINDOW_DIV: u16 = 32;
const MIN_WINDOW: u16 = 3;
/// The correction is limited to the span divided by this (12.5 % of travel).
const LIMIT_DIV: u16 = 8;
/// Uncalibrated: a power-up reading this far from the median is not taken as rest. Below `MIN_SPAN`, so a key held
/// less than this at plug-in cannot learn its direction from being let go.
const SETTLE_BAND: u16 = 150;
/// Visits (9.5 ms each) a reading must hold still to count as a release.
const SETTLE_VISITS: u8 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dir {
    /// The reading rises as the key goes down.
    Rising,
    Falling,
    /// No travel (not learned yet, or disabled): the span reciprocal is 0, so the direction does not matter.
    Either,
}

impl Dir {
    const fn of(c: KeyCal) -> Self {
        if c.bottom >= c.rest {
            Self::Rising
        } else {
            Self::Falling
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct KeyFront {
    /// Filter accumulator, Q8.
    acc: i32,
    /// `ceil(TRAVEL_FULL * 2^32 / span)`
    recip: u64,
    /// Rest level in use now (calibrated rest + drift offset).
    rest: u16,
    dir: Dir,
    /// Calibrated rest, the centre the offset is limited around.
    rest0: u16,
    /// Drift offset, Q16 LSB.
    offset: i32,
    window: u16,
    limit: u16,
    /// `Some` while the rest level is not trusted: the key sends nothing.
    unsettled: Option<Unsettled>,
    /// Lowest and highest filtered reading since the key's last visit: what the learner sees.
    lo: u16,
    hi: u16,
    /// A key without a calibration: its travel, learned on the fly. `None`: calibrated or disabled.
    learn: Option<Travel>,
}

#[derive(Clone, Copy, Debug)]
struct Unsettled {
    median: u16,
    last: u16,
    still: u8,
}

impl KeyFront {
    const fn new(cal: KeyCalibration) -> Self {
        let (rest, span, dir, learn) = match cal {
            KeyCalibration::Calibrated(c) => (c.rest, c.span(), Dir::of(c), None),
            // no travel until it is learned
            KeyCalibration::Fallback { rest } => {
                (rest, 0, Dir::Either, Some(Travel::firmware(rest)))
            }
            // span 0: depth 0 whatever the reading
            KeyCalibration::Disabled => (0, 0, Dir::Either, None),
        };
        let mut k = Self {
            acc: (rest as i32) << FRAC,
            recip: 0,
            rest,
            dir,
            rest0: rest,
            offset: 0,
            window: MIN_WINDOW,
            limit: 0,
            unsettled: None,
            lo: rest,
            hi: rest,
            learn,
        };
        k.set_span(span);
        k
    }

    /// Reciprocal, rest-tracking window and limit for a span. Span 0 cannot come out of a valid page; the key then
    /// reads 0 for ever, as `KeyCal::distance` does (and an unlearned key has span 0).
    const fn set_span(&mut self, span: u16) {
        self.recip = if span == 0 {
            0
        } else {
            ((TRAVEL_FULL as u64) << 32).div_ceil(span as u64)
        };
        let window = span / WINDOW_DIV;
        self.window = if window < MIN_WINDOW {
            MIN_WINDOW
        } else {
            window
        };
        self.limit = span / LIMIT_DIV;
    }

    /// One visit of a key that is learning its travel: feeds the learner the extremes since the last visit and, when
    /// the travel is first learned or has grown, takes it over as the key's rest, direction and span.
    fn learn(&mut self) {
        let Some(t) = self.learn.as_mut() else {
            return;
        };
        let before = t.travel();
        t.feed(self.lo);
        t.feed(self.hi);
        if t.travel() != before
            && let Some(c) = t.cal()
        {
            self.dir = Dir::of(c);
            self.set_span(c.span());
        }
    }

    /// Holds the key silent if its (uncalibrated) rest is far from the median of all of them.
    const fn distrust(&mut self, median: u16) {
        if self.rest0.abs_diff(median) > SETTLE_BAND {
            self.recip = 0;
            self.unsettled = Some(Unsettled {
                median,
                last: self.rest0,
                still: 0,
            });
        }
    }

    /// One visit of an unsettled key: has it been let go?
    const fn settle(&mut self) {
        let now = self.filtered();
        let Some(u) = self.unsettled.as_mut() else {
            return;
        };
        u.still = if now.abs_diff(u.last) <= self.window {
            u.still.saturating_add(1)
        } else {
            0
        };
        u.last = now;
        let (off, boot_off) = (now.abs_diff(u.median), self.rest0.abs_diff(u.median));
        let released = off <= SETTLE_BAND && u.still >= SETTLE_VISITS;
        // pressed from where it rested at power-up, so that was rest after all
        let pressed = boot_off <= FALLBACK_DELTA && off >= boot_off + MIN_SPAN;
        if released || pressed {
            if released {
                self.rest0 = now;
                self.rest = now;
                self.offset = 0;
                if self.learn.is_some() {
                    self.learn = Some(Travel::firmware(now));
                }
            }
            // the depth comes back once the learner has a travel (the press that settled it teaches it at once)
            self.unsettled = None;
        }
    }

    #[inline]
    const fn filtered(&self) -> u16 {
        ((self.acc + (1 << (FRAC - 1))) >> FRAC) as u16
    }

    #[inline]
    const fn depth(&self, reading: u16) -> u16 {
        let moved = match self.dir {
            Dir::Rising => reading.saturating_sub(self.rest),
            Dir::Falling => self.rest.saturating_sub(reading),
            Dir::Either => reading.abs_diff(self.rest),
        };
        let d = (moved as u64 * self.recip) >> 32;
        if d > TRAVEL_FULL as u64 {
            TRAVEL_FULL
        } else {
            d as u16
        }
    }

    /// One rest-tracking step from the current filtered reading.
    fn track(&mut self, slow: u8, fast: u8) {
        let err = self.filtered() as i32 - self.rest as i32;
        // Positive = toward a press.
        let toward_press = match self.dir {
            Dir::Rising => err,
            Dir::Falling => -err,
            Dir::Either => err.abs(),
        };
        let window = self.window as i32;
        let shift = if toward_press > window {
            return; // pressed
        } else if toward_press < -window {
            fast
        } else {
            slow
        };
        let target = (self.filtered() as i32 - self.rest0 as i32) << OFF_FRAC;
        let limit = (self.limit as i32) << OFF_FRAC;
        self.offset = (self.offset + ((target - self.offset) >> shift)).clamp(-limit, limit);
        self.rest =
            (self.rest0 as i32 + ((self.offset + (1 << (OFF_FRAC - 1))) >> OFF_FRAC)) as u16;
    }

    const fn seed(&mut self, boot_rest: u16) {
        let off = boot_rest as i32 - self.rest0 as i32;
        if off.abs() <= self.limit as i32 {
            self.offset = off << OFF_FRAC;
            self.rest = boot_rest;
        }
    }
}

/// Filter, calibration and rest tracking for every key.
#[derive(Clone, Debug)]
pub struct Frontend {
    keys: [KeyFront; NUM_KEYS],
    primed: bool,
    cursor: u8,
    tracking: bool,
    /// `FILTER_SHIFT` and the drift shifts at the present scan rate (`set_rate`).
    filter_shift: u8,
    slow_shift: u8,
    fast_shift: u8,
}

impl Frontend {
    /// For a calibration; `boot_rest` (the rest readings averaged at power-up) seeds the drift offsets.
    pub fn new(cal: &Calibration, boot_rest: Option<&[u16; NUM_KEYS]>) -> Self {
        let mut keys = [KeyFront::new(KeyCalibration::Fallback { rest: 0 }); NUM_KEYS];
        for (i, k) in keys.iter_mut().enumerate() {
            *k = KeyFront::new(cal.keys[i]);
            if let Some(r) = boot_rest
                && DRIFT_TRACKING
            {
                k.seed(r[i]);
            }
        }
        let mut s = Self {
            keys,
            primed: false,
            cursor: 0,
            tracking: DRIFT_TRACKING,
            filter_shift: FILTER_SHIFT,
            slow_shift: DRIFT_SLOW_SHIFT,
            fast_shift: DRIFT_FAST_SHIFT,
        };
        s.distrust_outliers(cal);
        s
    }

    /// Uncalibrated keys whose rest level cannot be right (see the module comment).
    fn distrust_outliers(&mut self, cal: &Calibration) {
        let mut rests = [0u16; NUM_KEYS];
        let mut n = 0;
        for k in &cal.keys {
            if let KeyCalibration::Fallback { rest } = k {
                rests[n] = *rest;
                n += 1;
            }
        }
        if n == 0 {
            return;
        }
        rests[..n].sort_unstable();
        let median = rests[n / 2];
        for (k, c) in self.keys.iter_mut().zip(&cal.keys) {
            if matches!(c, KeyCalibration::Fallback { .. }) {
                k.distrust(median);
            }
        }
    }

    /// Takes over a new calibration (after `calib` saved one). Filters keep their history; drift offsets start at 0,
    /// the page was measured just now.
    pub fn set_calibration(&mut self, cal: &Calibration) {
        for (i, k) in self.keys.iter_mut().enumerate() {
            let acc = k.acc;
            *k = KeyFront::new(cal.keys[i]);
            k.acc = acc;
            k.lo = k.filtered();
            k.hi = k.lo;
        }
        self.distrust_outliers(cal);
    }

    /// Rest tracking on or off (off while the calibration procedure runs: it measures the rest itself).
    pub const fn set_tracking(&mut self, on: bool) {
        self.tracking = on && DRIFT_TRACKING;
    }

    /// Scans now come `2^slower` times less often than the `SCAN_HZ` the constants are for (0: at that rate). The
    /// drift followers keep roughly their time constants, and below full rate the filter is off: it would add a whole
    /// scan period of lag, and the board's RC filter has long settled between scans.
    pub const fn set_rate(&mut self, slower: u8) {
        self.filter_shift = if slower == 0 { FILTER_SHIFT } else { 0 };
        self.slow_shift = DRIFT_SLOW_SHIFT.saturating_sub(slower);
        self.fast_shift = DRIFT_FAST_SHIFT.saturating_sub(slower);
    }

    /// One scan: `raw[i]` is key i's ADC reading, `depths[i]` becomes its travel, 0..=`TRAVEL_FULL`.
    #[inline]
    pub fn process(&mut self, raw: &[u16; NUM_KEYS], depths: &mut [u16; NUM_KEYS]) {
        if !self.primed {
            // The first reading is taken as-is; the filter has no history to smooth it with.
            for (k, &r) in self.keys.iter_mut().zip(raw) {
                k.acc = (r as i32) << FRAC;
                k.lo = r;
                k.hi = r;
            }
            self.primed = true;
        }
        let shift = self.filter_shift;
        for ((k, &r), d) in self.keys.iter_mut().zip(raw).zip(depths.iter_mut()) {
            k.acc += (((r as i32) << FRAC) - k.acc) >> shift;
            let f = k.filtered();
            k.lo = k.lo.min(f);
            k.hi = k.hi.max(f);
            *d = k.depth(f);
        }
        // One key a scan, round robin
        let c = self.cursor as usize;
        let k = &mut self.keys[c];
        if k.unsettled.is_some() {
            k.settle();
        } else {
            k.learn();
            if self.tracking {
                k.track(self.slow_shift, self.fast_shift);
            }
        }
        k.lo = k.filtered();
        k.hi = k.lo;
        self.cursor = if c + 1 == NUM_KEYS { 0 } else { c as u8 + 1 };
    }

    /// Filtered reading of a key (what the depth was computed from).
    pub const fn filtered(&self, key: usize) -> u16 {
        self.keys[key].filtered()
    }

    /// Rest level in use for a key now.
    pub const fn rest(&self, key: usize) -> u16 {
        self.keys[key].rest
    }

    /// The travel a key without a calibration has learned so far, as a calibration entry (rest, bottom; noise not
    /// measured), once it has reached `MIN_SPAN`. `None` for calibrated and disabled keys and before that.
    pub fn learned(&self, key: usize) -> Option<KeyCal> {
        self.keys[key].learn.and_then(|t| t.cal())
    }

    /// The key learns its travel on the fly (no calibration, credible rest), learned yet or not.
    pub const fn learning(&self, key: usize) -> bool {
        self.keys[key].learn.is_some()
    }

    /// How far the rest level has moved from the calibrated one, LSB.
    pub const fn drift(&self, key: usize) -> i16 {
        (self.keys[key].rest as i32 - self.keys[key].rest0 as i32) as i16
    }
}

const _: () =
    assert!(NUM_KEYS <= 255 && FILTER_SHIFT <= 15 && (4095 << OFF_FRAC) < i32::MAX as i64);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calib::{KeyCal, PageError};
    use crate::filter::Ema;

    fn cal_with(f: impl Fn(usize) -> KeyCalibration) -> Calibration {
        let mut keys = [KeyCalibration::Fallback { rest: 0 }; NUM_KEYS];
        for (i, k) in keys.iter_mut().enumerate() {
            *k = f(i);
        }
        Calibration {
            keys,
            radio: false,
            page_error: None,
        }
    }

    fn calibrated(rest: u16, bottom: u16) -> KeyCalibration {
        KeyCalibration::Calibrated(KeyCal {
            rest,
            bottom,
            noise: 0,
            noise_bottom: 0,
        })
    }

    #[test]
    fn depth_equals_the_division_for_every_span_and_reading() {
        // rising, falling and fallback; every span the page accepts and a few it does not
        for span in (1..=4095u16).step_by(7).chain([200, 400, 1000, 4095]) {
            let rising = calibrated(0, span);
            let falling = calibrated(4095, 4095 - span);
            let (fr, ff) = (KeyFront::new(rising), KeyFront::new(falling));
            for raw in 0..=4095u16 {
                assert_eq!(
                    fr.depth(raw),
                    rising.distance(raw),
                    "rising span {span} raw {raw}"
                );
                assert_eq!(
                    ff.depth(raw),
                    falling.distance(raw),
                    "falling span {span} raw {raw}"
                );
            }
        }
        let fb = KeyCalibration::Fallback { rest: 2000 };
        let f = KeyFront::new(fb);
        for raw in 0..=4095u16 {
            assert_eq!(f.depth(raw), fb.distance(raw));
        }
    }

    #[test]
    fn process_equals_ema_then_distance_when_tracking_is_off() {
        let cal = cal_with(|i| {
            if i % 3 == 0 {
                calibrated(2600, 1400 - i as u16)
            } else if i % 3 == 1 {
                calibrated(1200 + i as u16, 2900)
            } else {
                KeyCalibration::Disabled
            }
        });
        let mut fe = Frontend::new(&cal, None);
        fe.set_tracking(false);
        let mut ema = [Ema::new(); NUM_KEYS];
        let mut depths = [0u16; NUM_KEYS];
        let mut seed = 0x1234_5678u32;
        for scan in 0..2000 {
            let mut raw = [0u16; NUM_KEYS];
            for (i, r) in raw.iter_mut().enumerate() {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                // a slow ramp per key with noise on top
                let ramp = ((scan * (i + 1)) % 3000) as u16;
                *r = (600 + ramp + (seed >> 28) as u16).min(4095);
            }
            fe.process(&raw, &mut depths);
            for i in 0..NUM_KEYS {
                let f = ema[i].update(raw[i], FILTER_SHIFT);
                assert_eq!(fe.filtered(i), f);
                assert_eq!(depths[i], cal.keys[i].distance(f), "scan {scan} key {i}");
            }
        }
    }

    /// Runs `scans` scans with every key reading `level(key)`.
    fn run(fe: &mut Frontend, scans: usize, level: impl Fn(usize) -> u16) -> [u16; NUM_KEYS] {
        let mut raw = [0u16; NUM_KEYS];
        for (i, r) in raw.iter_mut().enumerate() {
            *r = level(i);
        }
        let mut depths = [0u16; NUM_KEYS];
        for _ in 0..scans {
            fe.process(&raw, &mut depths);
        }
        depths
    }

    const SECOND: usize = 8000;

    #[test]
    fn slow_drift_at_rest_is_followed_and_depth_returns_to_zero() {
        // span 1600, rest 2000 rising; the board warms up and rest reads 2030 (inside the 50 LSB window)
        let cal = cal_with(|_| calibrated(2000, 3600));
        let mut fe = Frontend::new(&cal, None);
        let d = run(&mut fe, 8, |_| 2030);
        assert_eq!(
            d[0],
            30 * 1000 / 1600,
            "before tracking the drift reads as travel"
        );
        let d = run(&mut fe, 30 * SECOND, |_| 2030);
        assert_eq!(d, [0; NUM_KEYS]);
        assert!((fe.drift(5) - 30).abs() <= 1, "drift {}", fe.drift(5));
        // and the bottom moved with it: full travel is still full travel, not short of it
        let d = run(&mut fe, 64, |_| 3630);
        assert!(d[0] >= 999, "bottom {}", d[0]);
    }

    #[test]
    fn a_reading_above_rest_is_followed_fast() {
        // falling key: above rest = a higher reading
        let cal = cal_with(|_| calibrated(2600, 1000));
        let mut fe = Frontend::new(&cal, None);
        // 100 LSB above rest, beyond the window (50): fast until the reading is inside the window again, then slow
        run(&mut fe, SECOND, |_| 2700);
        assert!(fe.drift(0) >= 50, "drift {} after 1 s", fe.drift(0));
        run(&mut fe, 30 * SECOND, |_| 2700);
        assert!((fe.drift(0) - 100).abs() <= 1, "drift {}", fe.drift(0));
    }

    #[test]
    fn a_held_key_does_not_move_its_rest() {
        let cal = cal_with(|_| calibrated(2000, 3600));
        let mut fe = Frontend::new(&cal, None);
        let d = run(&mut fe, 60 * SECOND, |_| 2800); // half way down for a minute
        assert_eq!(fe.drift(0), 0);
        assert_eq!(d[0], 500);
    }

    #[test]
    fn the_correction_is_limited() {
        let cal = cal_with(|_| calibrated(2000, 3600));
        let mut fe = Frontend::new(&cal, None);
        // creep away in steps that always stay inside the window, far beyond the limit (span / 8 = 200)
        for step in 1..=40u16 {
            run(&mut fe, 10 * SECOND, |_| 2000 + step * 20);
        }
        assert_eq!(fe.drift(0), 200);
        for step in 1..=40u16 {
            run(&mut fe, 10 * SECOND, |_| 2000 - step * 20);
        }
        assert_eq!(fe.drift(0), -200);
    }

    #[test]
    fn noise_around_rest_does_not_bias_the_rest_level() {
        let cal = cal_with(|_| calibrated(2000, 3600));
        let mut fe = Frontend::new(&cal, None);
        let mut seed = 7u32;
        let mut depths = [0u16; NUM_KEYS];
        for _ in 0..20 * SECOND {
            let mut raw = [0u16; NUM_KEYS];
            for r in &mut raw {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                *r = 2000 - 8 + (seed >> 28) as u16; // +-8 LSB, mean 1999.5
            }
            fe.process(&raw, &mut depths);
        }
        for k in 0..NUM_KEYS {
            assert!(fe.drift(k).abs() <= 2, "key {k} drift {}", fe.drift(k));
        }
    }

    #[test]
    fn boot_rest_seeds_the_offset_unless_a_key_was_held() {
        let cal = cal_with(|_| calibrated(2000, 3600));
        let mut boot = [2040u16; NUM_KEYS];
        boot[3] = 3000; // held during boot
        let fe = Frontend::new(&cal, Some(&boot));
        assert_eq!(fe.drift(0), 40);
        assert_eq!(fe.rest(0), 2040);
        assert_eq!(fe.drift(3), 0);
    }

    const QUIET: [u16; NUM_KEYS] = [0; NUM_KEYS];

    #[test]
    fn uncalibrated_keys_keep_their_rest_until_learned_then_track_like_calibrated_ones() {
        let cal = Calibration::fallback(&[2000; NUM_KEYS], &QUIET, PageError::BadMagic);
        let mut fe = Frontend::new(&cal, None);
        run(&mut fe, 30 * SECOND, |_| 2008);
        assert_eq!(fe.drift(0), 0, "the learner's rest stays put");
        // one press to 2800 and back: rising, span 800, window 25
        run(&mut fe, 800, |_| 2800);
        assert_eq!(
            fe.learned(0).map(|c| (c.rest, c.bottom)),
            Some((2000, 2800))
        );
        run(&mut fe, 30 * SECOND, |_| 2008);
        assert!((fe.drift(0) - 8).abs() <= 1, "drift {}", fe.drift(0));
        assert_eq!(run(&mut fe, 8, |_| 2008), [0; NUM_KEYS]);
    }

    #[test]
    fn a_new_calibration_restarts_the_offsets_and_keeps_the_filter() {
        let cal = cal_with(|_| calibrated(2000, 3600));
        let mut fe = Frontend::new(&cal, None);
        run(&mut fe, 30 * SECOND, |_| 2030);
        assert!(fe.drift(0) > 0);
        fe.set_calibration(&cal_with(|_| calibrated(2030, 3630)));
        assert_eq!(fe.drift(0), 0);
        assert_eq!(fe.filtered(0), 2030);
    }

    /// Uncalibrated board with key 3 (and 20) held at plug-in, part way: they read 1600, about 500 LSB from where the
    /// others rest (still a credible rest: a key held further than 600 from mid-scale is disabled until replug).
    fn held_at_boot() -> Frontend {
        let mut boot = [2100u16; NUM_KEYS];
        for (i, b) in boot.iter_mut().enumerate() {
            *b += (i % 7) as u16 * 20; // sensor to sensor spread
        }
        boot[3] = HELD;
        boot[20] = HELD;
        Frontend::new(
            &Calibration::fallback(&boot, &QUIET, PageError::Erased),
            Some(&boot),
        )
    }

    const HELD: u16 = 1600;

    fn rest_level(i: usize) -> u16 {
        2100 + (i % 7) as u16 * 20
    }

    #[test]
    fn a_key_held_at_plug_in_never_reads_pressed_after_it_is_let_go() {
        let mut fe = held_at_boot();
        let held = |i| {
            if i == 3 || i == 20 {
                HELD
            } else {
                rest_level(i)
            }
        };
        assert_eq!(run(&mut fe, SECOND, held), [0; NUM_KEYS], "held: silent");
        assert_eq!(run(&mut fe, 8, rest_level)[3], 0, "just let go: silent");
        assert_eq!(run(&mut fe, SECOND, rest_level), [0; NUM_KEYS]);
        assert_eq!(fe.learned(3), None, "letting go taught it nothing");
        // and from then on it is a key like any other (it learns its travel from the first press)
        let d = run(&mut fe, 800, |i| if i == 3 { 400 } else { rest_level(i) });
        assert_eq!((d[3], d[20]), (TRAVEL_FULL, 0));
        assert_eq!(run(&mut fe, 800, rest_level), [0; NUM_KEYS]);
    }

    #[test]
    fn a_held_key_that_is_only_wiggled_stays_silent() {
        let mut fe = held_at_boot();
        for level in [1500, 1600, 1700, 1600] {
            let d = run(
                &mut fe,
                SECOND,
                |i| if i == 3 { level } else { rest_level(i) },
            );
            assert_eq!(d[3], 0, "at {level}");
        }
    }

    /// A key that merely rests a little off the others (not held) must not be dead: its first press counts.
    #[test]
    fn an_odd_rest_level_works_from_the_first_press() {
        let mut boot = [2100u16; NUM_KEYS];
        boot[5] = 2400;
        for pressed in [700, 4000] {
            let cal = Calibration::fallback(&boot, &QUIET, PageError::Erased);
            let mut fe = Frontend::new(&cal, Some(&boot));
            let d = run(&mut fe, 800, |i| if i == 5 { pressed } else { 2100 });
            assert_eq!(d[5], TRAVEL_FULL, "pressed to {pressed}");
            let d = run(&mut fe, 800, |i| if i == 5 { 2400 } else { 2100 });
            assert_eq!(d[5], 0);
        }
    }

    #[test]
    fn resetting_the_calibration_with_a_key_down_does_not_latch_it() {
        let mut fe = Frontend::new(&cal_with(|_| calibrated(2100, 400)), None);
        let mut boot = [2100u16; NUM_KEYS];
        boot[3] = HELD;
        fe.set_calibration(&Calibration::fallback(&boot, &QUIET, PageError::Erased));
        assert_eq!(run(&mut fe, SECOND, |_| 2100), [0; NUM_KEYS]);
        assert_eq!(fe.learned(3), None);
    }
}
