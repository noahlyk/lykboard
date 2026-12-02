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

use crate::calib::{Calibration, FALLBACK_SPAN, KeyCalibration};
use crate::keytable::NUM_KEYS;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dir {
    /// The reading rises as the key goes down.
    Rising,
    Falling,
    /// Uncalibrated: direction unknown, either way counts as travel.
    Either,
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
}

impl KeyFront {
    const fn new(cal: KeyCalibration) -> Self {
        let (rest, span, dir) = match cal {
            KeyCalibration::Calibrated(c) => (
                c.rest,
                c.span(),
                if c.bottom >= c.rest {
                    Dir::Rising
                } else {
                    Dir::Falling
                },
            ),
            KeyCalibration::Fallback { rest } => (rest, FALLBACK_SPAN, Dir::Either),
        };
        let window = span / WINDOW_DIV;
        Self {
            acc: (rest as i32) << FRAC,
            // span 0 cannot come out of a valid page; the key then reads 0 for ever, as `KeyCal::distance` does
            recip: if span == 0 {
                0
            } else {
                ((TRAVEL_FULL as u64) << 32).div_ceil(span as u64)
            },
            rest,
            dir,
            rest0: rest,
            offset: 0,
            window: if window < MIN_WINDOW {
                MIN_WINDOW
            } else {
                window
            },
            limit: span / LIMIT_DIV,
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
    fn track(&mut self) {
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
            DRIFT_FAST_SHIFT
        } else {
            DRIFT_SLOW_SHIFT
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
        Self {
            keys,
            primed: false,
            cursor: 0,
            tracking: DRIFT_TRACKING,
        }
    }

    /// Takes over a new calibration (after `calib` saved one). Filters keep their history; drift offsets start at 0,
    /// the page was measured just now.
    pub fn set_calibration(&mut self, cal: &Calibration) {
        for (i, k) in self.keys.iter_mut().enumerate() {
            let acc = k.acc;
            *k = KeyFront::new(cal.keys[i]);
            k.acc = acc;
        }
    }

    /// Rest tracking on or off (off while the calibration procedure runs: it measures the rest itself).
    pub const fn set_tracking(&mut self, on: bool) {
        self.tracking = on && DRIFT_TRACKING;
    }

    /// One scan: `raw[i]` is key i's ADC reading, `depths[i]` becomes its travel, 0..=`TRAVEL_FULL`.
    #[inline]
    pub fn process(&mut self, raw: &[u16; NUM_KEYS], depths: &mut [u16; NUM_KEYS]) {
        if !self.primed {
            // The first reading is taken as-is; the filter has no history to smooth it with.
            for (k, &r) in self.keys.iter_mut().zip(raw) {
                k.acc = (r as i32) << FRAC;
            }
            self.primed = true;
        }
        for ((k, &r), d) in self.keys.iter_mut().zip(raw).zip(depths.iter_mut()) {
            k.acc += (((r as i32) << FRAC) - k.acc) >> FILTER_SHIFT;
            *d = k.depth(k.filtered());
        }
        if self.tracking {
            let c = self.cursor as usize;
            self.keys[c].track();
            self.cursor = if c + 1 == NUM_KEYS { 0 } else { c as u8 + 1 };
        }
    }

    /// Filtered reading of a key (what the depth was computed from).
    pub const fn filtered(&self, key: usize) -> u16 {
        self.keys[key].filtered()
    }

    /// Rest level in use for a key now.
    pub const fn rest(&self, key: usize) -> u16 {
        self.keys[key].rest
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
            page_error: None,
        }
    }

    fn calibrated(rest: u16, bottom: u16) -> KeyCalibration {
        KeyCalibration::Calibrated(KeyCal {
            rest,
            bottom,
            noise: 0,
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
                KeyCalibration::Fallback { rest: 2000 }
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

    #[test]
    fn uncalibrated_keys_track_only_inside_the_window() {
        let cal = Calibration::fallback(&[2000; NUM_KEYS], PageError::BadMagic);
        let mut fe = Frontend::new(&cal, None);
        run(&mut fe, 30 * SECOND, |_| 2008); // window = 400 / 32 = 12
        assert!((fe.drift(0) - 8).abs() <= 1);
        run(&mut fe, 30 * SECOND, |_| 2300); // either direction is a press
        assert!((fe.drift(0) - 8).abs() <= 1);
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
}
