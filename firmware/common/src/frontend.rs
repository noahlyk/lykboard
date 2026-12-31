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
//! way from the calibrated rest (span / 8, for good: the limit is never re-centred), so a key that is held down for an
//! hour, or a magnet next to the board, cannot walk its rest level away. A reading that holds still just on the pressed
//! side of rest, inside that limit, for `STUCK_VISITS` (about 10 s) is followed as rest after all: a rest a field
//! dragged to the limit reads as a shallow press once the field is gone, and this lets it go. A key that the
//! engine has down there is held by a finger more likely than by a field (a gaming press point lies inside the band):
//! `HELD_STILL_VISITS` (about a minute), unless it reads its calibrated rest there (the field has gone) or came back
//! there from a full press as a key that was let go. These times are the same at every scan rate. One key
//! is visited per scan, round robin (each key every 76 scans = 9.5 ms), so tracking costs the hot path a constant
//! handful of instructions, not a pass over the keys. At power-up the offset starts from the rest reading taken
//! during boot when that is within the limit. Every constant here is a starting point to tune on the bench.
//!
//! # Keys without a calibration: range learned on the fly
//!
//! With no valid calibration page every key whose power-up rest is credible (`learn::RestLimits::FIRMWARE`: a fitted
//! sensor's level and quiet; the others are `Disabled` by `Calibration::fallback` and never type) learns its
//! direction and span from its own presses (`learn::Learner`, the same learner as the one-key image; the module
//! comment there says how it rejects glitches, hard bottom-outs and bumps). It types from the first keystroke: until
//! the first press is learned it has `learn::DEFAULT_SPAN` either way, past a dead zone of `learn::EITHER_DEAD`.
//! Whenever the learned direction or span changes, they are turned into the same rest, direction and span reciprocal
//! a calibrated key has, so its depth is exactly `KeyCal::distance` of the learned entry and actuation, rapid
//! trigger, profiles and steno use it unchanged; rest tracking works as for a calibrated key. The hot path only
//! keeps each key's lowest and highest filtered reading (two min/max, no branch); the learner runs on the key's
//! round-robin visit (every 9.5 ms) from those, the board's median span (`learn::SpanMedian`) and the number of keys
//! in a press (for the crowd rule) are kept up to date there.
//!
//! Calibrated keys (stored, locked in or by hand) carry a locked learner that only watches (`learn` module comment:
//! presses that fall short or go the other way unlock it). A key whose learner becomes sure locks in here: its depth
//! keeps the locked span, and `take_event` hands the calibration entry (rest and held-down noise measured) and the
//! spring speed to the firmware, which stores them; a key that unlocks is reported the same way. Up to
//! `WATCH_SLOTS` keys in a press have their spring return timed scan by scan (a few instructions each, at full scan
//! rate only). `set_key` replaces one key's calibration (`calib wipe`, a locked-in key from the store).
//!
//! # Keys without a switch
//!
//! A key marked as having no switch (`KeyCalibration::NoSwitch`) has a fixed rest and bottom like a calibrated key
//! but no learner and no rest tracking (`KeyFront::fixed`): its rest level never follows the reading, so a bare
//! sensor, which reads beyond that rest on the side a key cannot be pressed toward, stays at depth 0 for good, and
//! nothing locks in, unlocks or reports an event for it.
//!
//! # A key held at plug-in, without a calibration
//!
//! Uncalibrated keys take their rest level from the power-up reading and learn their travel from it, so a key held
//! at plug-in would learn its travel the wrong way round when it is let go and then read pressed at rest. The sensors are all alike: a key whose
//! power-up reading is more than `SETTLE_BAND` from the median of all of them is not trusted. It sends nothing until
//! its reading has come back near the median and stayed there (it was let go), which then is its rest level (and it
//! starts learning from there). A key that only rests a little off the others (within `bootkey::FALLBACK_DELTA`) is
//! also settled by its first full press, which goes further from the median than where it rested. With a single
//! credible key (a partly built board) the median is that key, so this guard does nothing there. A key that sits still
//! at its power-up level for about 10 s (`PATIENT_VISITS`) is trusted too: nobody holds a key that still for that long,
//! and a weak key resting off the others whose press stays inside the band would otherwise never type.

use crate::bootkey::FALLBACK_DELTA;
use crate::calib::{Calibration, KeyCal, KeyCalibration, MIN_SPAN};
use crate::keytable::NUM_KEYS;
use crate::learn::{
    CROWD_KEYS, EITHER_DEAD, LearnState, Learner, MISS_MARGIN_PM, MISS_MAX_PM, Measured, NO_BIN,
    RETURN_FROM_PM, RETURN_SCANS, RETURN_TO_PM, SpanMedian, Way,
};
use crate::settings::{
    DRIFT_FAST_SHIFT, DRIFT_SLOW_SHIFT, DRIFT_TRACKING, FILTER_SHIFT, SCAN_HZ, TRAVEL_FULL,
};

/// Fractional bits of the filter accumulator (as `filter::Ema`).
const FRAC: u32 = 8;
/// Fractional bits of the drift offset: enough that the slow follower does not stall short of its target.
const OFF_FRAC: u32 = 16;
/// The slow window is the span divided by this (3 % of travel), at least `MIN_WINDOW` LSB.
const WINDOW_DIV: u16 = 32;
const MIN_WINDOW: u16 = 3;
/// The newest reading decides (`Frontend::set_lead`): a reading further from the filtered value than the key's
/// whole noise band (peak to peak, at rest or held down, whichever is more) is taken as it came. At least
/// `LEAD_MIN` LSB; a key without a calibration never leads (its direction may not be known).
const LEAD_MIN: u16 = 6;
/// The band is at most the key's own smallest step in force (its release or press step, its hysteresis) divided by
/// this: a reading that leads may be a band off, and that must never be most of a release.
const LEAD_STEP_DIV: u16 = 3;
/// A key is at rest up to this depth, thousandths, before the dead zones: noise and what the rest tracking has not
/// followed yet, below every profile's top dead zone.
const AT_REST: u16 = 20;
/// Keys that may lead on one scan (more fingers than that do not move at once); the others are read filtered.
pub const LEAD_SLOTS: usize = 8;
/// `KeyFront::side`: the last reading was beyond the band, above the filtered value or below it.
const ABOVE: u8 = 1;
const BELOW: u8 = 2;
/// The correction is limited to the span divided by this (12.5 % of travel).
const LIMIT_DIV: u16 = 8;
/// Uncalibrated: a power-up reading this far from the median is not taken as rest. Below `MIN_SPAN`, so a key held
/// less than this at plug-in cannot learn its direction from being let go.
const SETTLE_BAND: u16 = 150;
/// Visits (9.5 ms each) a reading must hold still to count as a release.
const SETTLE_VISITS: u16 = 5;
/// Visits (about 9.5 s) an untrusted key may sit still where it was at power-up before that is taken as its rest
/// after all: nobody holds a key perfectly still that long, and a key that simply rests further from the others than
/// `SETTLE_BAND` (a weak key whose press does not reach past the band) is not silent for ever.
const PATIENT_VISITS: u16 = 1000;
/// Visits (9.5 ms each) the drift offset may sit at its limit before a key the learner locked in learns again (about
/// 28 s). The limit itself is never re-centred: the rest stays within `span / LIMIT_DIV` of the calibrated rest.
const PIN_UNLOCK: u16 = 3000;
/// Visits (about 9.5 s) a reading must hold still just on the pressed side of rest, inside the drift limit, before it
/// is taken as rest after all (see `KeyFront::track`).
const STUCK_VISITS: u16 = 1000;
/// The same (about a minute) while the engine has the key down: that still reading is most likely a finger that holds it
/// lightly, and a finger is seldom that still for so long (`KeyFront::held_still`). If it is a rest that moved after all, a full press
/// ends it: with rapid trigger the key is up at once, without it the reading is followed after `STUCK_VISITS`. A key
/// noisier than its window is not freed by time, only by a press.
const HELD_STILL_VISITS: u16 = 6300;
/// Visits (about half a second) a key must hold still, down, for that reading to be its place: where a rest that moved
/// brings it back to after a press, however slowly the finger lifts.
const PLACE_VISITS: u16 = 50;
/// `KeyFront::place` of a key that has none.
const NO_PLACE: u16 = u16::MAX;
/// A key that comes from past half its travel to just past its rest within so many visits (about 30 ms) was let go: the
/// spring takes about 10 ms, a finger that eases off to hold it there takes longer.
const FALL_VISITS: u8 = 3;
/// `KeyFront::fall` of a key that did.
const SPRUNG: u8 = u8::MAX;
/// Keys whose spring return is timed scan by scan at once (keys in a press).
const WATCH_SLOTS: usize = 4;
const NO_KEY: u8 = u8::MAX;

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
    /// Subtracted from the distance before scaling, `Dir::Either` only (`learn::EITHER_DEAD` while a key's direction
    /// is not learned yet), otherwise 0.
    dead: u16,
    /// The key's learner: learning its range (no calibration), or locked at its calibration and only watching.
    /// `None`: disabled.
    learn: Option<Learner>,
    /// Visits the drift offset has sat at its limit.
    pinned: u16,
    /// Visits the reading has held still (within `window` of `still_at`) just on the pressed side of rest, inside the
    /// drift limit: a rest pushed there by a field that has gone away, not a press (`STUCK_VISITS`).
    stuck: u16,
    /// Visits left in which a key that was past half its travel may still arrive just past rest as one that sprang
    /// back; `SPRUNG`: it did (`KeyFront::moved_rest`).
    fall: u8,
    /// Where the key held still, down, before a press that went past half its travel, and that such a press has been
    /// (`KeyFront::moved_rest`).
    place: u16,
    pressed_from: bool,
    /// Visits (at `SCAN_HZ`) the key has been down with every reading within one window, and the lowest and highest.
    held: u16,
    held_lo: u16,
    held_hi: u16,
    still_at: u16,
    /// No switch fitted: the rest level stays where it is set (no rest tracking, no boot seed, no learner).
    fixed: bool,
    /// The engine had the key down at a scan since its last visit (`Frontend::note_down`).
    down_seen: bool,
    /// The key's actuation point in force, thousandths (`Frontend::note_down`; 1000 until told).
    act: u16,
    /// The learner is in a press (counted in `Frontend::active`).
    active: bool,
    /// The key's bin in the board's span median (`learn::NO_BIN`: not counted).
    bin: u8,
    /// A reading further than this from the filtered value may lead (`Frontend::set_lead`); `u16::MAX`: never.
    lead: u16,
    /// The key's noise band from its calibration, LSB peak to peak (`u16::MAX`: not calibrated, never leads).
    noise: u16,
    /// A reading led since the key's last visit (`Frontend::lead_visits`).
    led: bool,
    /// The last reading was beyond `lead` from the filtered value: `ABOVE` it, `BELOW`, or 0 not.
    side: u8,
}

#[derive(Clone, Copy, Debug)]
struct Unsettled {
    median: u16,
    last: u16,
    still: u16,
}

impl KeyFront {
    const fn new(cal: KeyCalibration) -> Self {
        let (rest, span, dir, learn) = match cal {
            KeyCalibration::Calibrated(c) => {
                (c.rest, c.span(), Dir::of(c), Some(Learner::locked_at(&c)))
            }
            // nothing learned yet: the default span either way, past the dead zone
            KeyCalibration::Fallback { rest } => {
                let l = Learner::new();
                (rest, l.span(), Dir::Either, Some(l))
            }
            // span 0: depth 0 whatever the reading
            KeyCalibration::Disabled => (0, 0, Dir::Either, None),
            // a fixed range and nothing that learns or tracks it
            KeyCalibration::NoSwitch(c) => (c.rest, c.span(), Dir::of(c), None),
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
            dead: if matches!(cal, KeyCalibration::Fallback { .. }) {
                EITHER_DEAD
            } else {
                0
            },
            learn,
            pinned: 0,
            stuck: 0,
            fall: 0,
            place: NO_PLACE,
            pressed_from: false,
            held: 0,
            held_lo: rest,
            held_hi: rest,
            still_at: rest,
            fixed: matches!(cal, KeyCalibration::NoSwitch(_)),
            down_seen: false,
            act: TRAVEL_FULL,
            active: false,
            bin: NO_BIN,
            led: false,
            side: 0,
            lead: u16::MAX,
            noise: match cal {
                KeyCalibration::Calibrated(c) => {
                    if c.noise > c.noise_bottom {
                        c.noise
                    } else {
                        c.noise_bottom
                    }
                }
                _ => u16::MAX,
            },
        };
        k.set_span(span);
        k
    }

    /// Reciprocal, rest-tracking window and limit for a span. Span 0 cannot come out of a valid page; the key then
    /// reads 0 for ever, as `KeyCal::distance` does. The reciprocal is of the span past the dead zone.
    const fn set_span(&mut self, span: u16) {
        self.recip = if span <= self.dead {
            0
        } else {
            ((TRAVEL_FULL as u64) << 32).div_ceil((span - self.dead) as u64)
        };
        let window = span / WINDOW_DIV;
        self.window = if window < MIN_WINDOW {
            MIN_WINDOW
        } else {
            window
        };
        self.limit = span / LIMIT_DIV;
    }

    /// Direction, dead zone and span from the learner (silent while the rest level is not trusted).
    const fn program(&mut self) {
        let Some(l) = self.learn else {
            return;
        };
        (self.dir, self.dead) = match l.way() {
            Way::Unknown => (Dir::Either, EITHER_DEAD),
            Way::Rising => (Dir::Rising, 0),
            Way::Falling => (Dir::Falling, 0),
        };
        self.set_span(l.span());
        if self.unsettled.is_some() {
            self.recip = 0;
        }
    }

    /// One visit of a key that is learning its range: feeds the learner the extremes since the last visit and takes
    /// over a changed direction or span.
    fn learn(&mut self, crowd: bool, median: &SpanMedian, typed: Option<bool>) {
        let Some(l) = self.learn.as_mut() else {
            return;
        };
        // a press that did not type counts as missed only past the actuation point on the board's scale
        l.set_miss_at(median.median().map_or(u16::MAX, |m| {
            let pm = (u32::from(self.act) + MISS_MARGIN_PM).min(MISS_MAX_PM);
            (u32::from(m) * pm / 1000) as u16
        }));
        if l.visit(self.lo, self.hi, self.rest, crowd, typed, median.bounds()) {
            self.program();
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
        // still at its power-up level all along: that was rest
        let patient = u.still >= PATIENT_VISITS && now.abs_diff(self.rest0) <= self.window;
        // pressed from where it rested at power-up, so that was rest after all
        let pressed = boot_off <= FALLBACK_DELTA && off >= boot_off + MIN_SPAN;
        if released || pressed || patient {
            if released {
                self.rest0 = now;
                self.rest = now;
                self.offset = 0;
                if self.learn.is_some() {
                    self.learn = Some(Learner::new());
                }
            }
            // the depth comes back at once (the default span until a press is learned)
            self.unsettled = None;
            self.program();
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
            Dir::Either => reading.abs_diff(self.rest).saturating_sub(self.dead),
        };
        let d = (moved as u64 * self.recip) >> 32;
        if d > TRAVEL_FULL as u64 {
            TRAVEL_FULL
        } else {
            d as u16
        }
    }

    /// One reading through the filter: the accumulator, the extremes since the last visit, and the filtered travel.
    /// True: the reading may lead (`Self::lead` decides; `Frontend::set_lead`).
    #[allow(clippy::inline_always)] // one body in the whole scan's loop and in the stepped scan's (the ITCM)
    #[inline(always)]
    fn sample(&mut self, r: u16, shift: u8) -> (u16, bool) {
        self.acc += (((r as i32) << FRAC) - self.acc) >> shift;
        let f = self.filtered();
        self.lo = self.lo.min(f);
        self.hi = self.hi.max(f);
        // ... and the reading before it was too, on the same side: one reading that is off (a glitch) goes through
        // the filter as ever
        let side = if r.abs_diff(f) <= self.lead {
            0
        } else if r > f {
            ABOVE
        } else {
            BELOW
        };
        let lead = side != 0 && side == self.side;
        self.side = side;
        (self.depth(f), lead)
    }

    /// The travel a reading that `sample` said may lead gives: its own while the key moves down, `None` when the
    /// filtered one stands (it moves up, or its direction is not known).
    const fn lead(&mut self, r: u16) -> Option<u16> {
        let down = match self.dir {
            Dir::Rising => self.side == ABOVE,
            Dir::Falling => self.side == BELOW,
            Dir::Either => false,
        };
        if !down {
            return None;
        }
        self.led = true;
        Some(self.depth(r))
    }

    /// The band (`lead`) for the key's smallest step in force, `step` thousandths of the travel; 0: none may lead.
    fn set_band(&mut self, step: u16) {
        // (`limit` is the span over `LIMIT_DIV`: the span itself is not kept)
        let span = u32::from(self.limit) * u32::from(LIMIT_DIV);
        let most = (span * u32::from(step) / 1000) as u16 / LEAD_STEP_DIV;
        // half the reading's step is what the band is held against, so three quarters of the noise's peak to peak is
        // still far outside it; a key noisier than its steps allow does not lead
        self.lead =
            if self.noise == u16::MAX || most < LEAD_MIN || self.noise / 4 * 3 > most * 5 / 4 {
                u16::MAX
            } else {
                self.noise.clamp(LEAD_MIN, most)
            };
    }

    /// Whether a key that reads `toward_press` LSB past its rest window is one whose rest has moved.
    ///
    /// Pressed, unless the reading has held still just past rest, inside the drift limit, for `STUCK_VISITS`: a rest
    /// that a magnetic field dragged to the limit reads as a shallow press once the field is gone, and is followed
    /// slowly from there. While the engine has the key down, that reading is a finger that holds it lightly, and the
    /// rest is not taken from under it (`HELD_STILL_VISITS`), unless it is the calibrated rest that it reads, or the key
    /// was let go there after a real press (it sprang back, or it is back where it held still before the press): what
    /// still holds the key down is not the finger. `weight`: visits at the full scan rate that this one stands for.
    #[inline(never)]
    const fn moved_rest(&mut self, toward_press: i32, weight: u16) -> bool {
        let now = self.filtered();
        if !self.down_seen {
            self.forget_press();
        }
        // the deepest reading since the last visit: a quick tap is not missed between two
        let (lo, hi) = (self.lo.abs_diff(self.rest), self.hi.abs_diff(self.rest));
        let far = if lo > hi { lo } else { hi };
        let inside = toward_press <= self.limit as i32 + self.window as i32;
        let deep = far > self.limit * (LIMIT_DIV / 2);
        self.pressed_from |= deep && self.place != NO_PLACE;
        if inside {
            let back = self.pressed_from && now.abs_diff(self.place) <= self.window / 2;
            if deep || back || self.fall > 0 {
                self.fall = SPRUNG;
            }
        } else if deep {
            self.fall = FALL_VISITS;
        } else if self.fall == SPRUNG {
            self.fall = 0;
        } else {
            self.fall = self.fall.saturating_sub(1);
        }
        // back at the calibrated rest, which the rest in use was dragged away from: the field is gone
        let home = now.abs_diff(self.rest0) <= self.window;
        let held = self.down_seen && self.fall != SPRUNG && !home;
        let long = self.held_still(now, held && inside, weight);
        if !inside || now.abs_diff(self.still_at) > self.window {
            self.stuck = 0;
            self.still_at = now;
            return false;
        }
        self.stuck = self.stuck.saturating_add(weight);
        if self.stuck >= PLACE_VISITS && !self.pressed_from {
            self.place = self.still_at;
        }
        if held {
            long
        } else {
            self.stuck >= STUCK_VISITS
        }
    }

    /// Whether a key that is down has been too still for a finger, for `HELD_STILL_VISITS`: all its readings together
    /// within one window (3 % of the range), which sensor noise fills most of. Twice as strict as the test for a key
    /// that is up: a finger wanders a few hundredths of a millimetre in a minute.
    const fn held_still(&mut self, now: u16, held: bool, weight: u16) -> bool {
        if now < self.held_lo {
            self.held_lo = now;
        }
        if now > self.held_hi {
            self.held_hi = now;
        }
        if !held || self.held_hi - self.held_lo > self.window {
            self.held = 0;
            (self.held_lo, self.held_hi) = (now, now);
            return false;
        }
        self.held = self.held.saturating_add(weight);
        self.held >= HELD_STILL_VISITS
    }

    /// The key is up: nothing of its last press counts for the next.
    const fn forget_press(&mut self) {
        self.fall = 0;
        self.place = NO_PLACE;
        self.pressed_from = false;
    }

    /// One rest-tracking step from the current filtered reading (none for a key without a switch).
    fn track(&mut self, slow: u8, fast: u8, weight: u16) {
        if self.fixed {
            return;
        }
        let err = self.filtered() as i32 - self.rest as i32;
        // Positive = toward a press.
        let toward_press = match self.dir {
            Dir::Rising => err,
            Dir::Falling => -err,
            Dir::Either => err.abs(),
        };
        let window = self.window as i32;
        if toward_press <= window {
            self.stuck = 0;
            // (a lift, however short: the next hold starts its minute anew)
            self.held = 0;
            self.forget_press();
            self.still_at = self.filtered();
        }
        let shift = if toward_press > window {
            if !self.moved_rest(toward_press, weight) {
                return;
            }
            slow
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
        // A rest level held at the limit for long: a key this learner locked in learns again (its range may have
        // moved). The rest itself stays within the limit of the calibrated rest, however long (a magnet next to the
        // board must not walk it away), and a stored or manual calibration is kept. A disabled key has no learner.
        if let Some(l) = self.learn.as_mut()
            && limit != 0
            && self.offset.abs() == limit
            && (target - self.offset).abs() > 0
        {
            self.pinned = self.pinned.saturating_add(1);
            if self.pinned >= PIN_UNLOCK {
                self.pinned = 0;
                if l.locked() && !l.manual() {
                    l.unlock();
                }
            }
        } else {
            self.pinned = 0;
        }
    }

    const fn seed(&mut self, boot_rest: u16) {
        if self.fixed {
            return;
        }
        let off = boot_rest as i32 - self.rest0 as i32;
        if off.abs() <= self.limit as i32 {
            self.offset = off << OFF_FRAC;
            self.rest = boot_rest;
        }
    }
}

/// One key as [`Frontend::step`] found it.
#[derive(Clone, Copy, Debug, Default)]
struct Saved {
    key: u8,
    side: u8,
    acc: i32,
    lo: u16,
    hi: u16,
    depth: u16,
}

/// The keys [`Frontend::step`] has been through in the scan under way, as they were before it, and the deepest of
/// them now.
#[derive(Clone, Debug)]
pub struct Stepped {
    saved: [Saved; NUM_KEYS],
    n: u8,
    deepest: u16,
}

impl Default for Stepped {
    fn default() -> Self {
        Self::new()
    }
}

impl Stepped {
    pub const fn new() -> Self {
        Self {
            saved: [Saved {
                key: 0,
                side: 0,
                acc: 0,
                lo: 0,
                hi: 0,
                depth: 0,
            }; NUM_KEYS],
            n: 0,
            deepest: 0,
        }
    }

    /// A scan starts: nothing stepped yet.
    pub const fn begin(&mut self) {
        self.n = 0;
        self.deepest = 0;
    }

    /// The largest depth [`Frontend::step`] gave since [`Self::begin`] (for [`Frontend::finish`]).
    pub const fn deepest(&self) -> u16 {
        self.deepest
    }

    /// Keys stepped since [`Self::begin`].
    pub const fn count(&self) -> usize {
        self.n as usize
    }
}

/// How a key's readings become its travel (`Frontend::geometry`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    /// The rest level in use.
    pub rest: u16,
    /// The reading rises as the key goes down.
    pub rising: bool,
    /// `ceil(TRAVEL_FULL * 2^32 / span)`
    pub recip: u64,
    /// The span, LSB.
    pub span: u16,
    /// Peak to peak at rest or held down, whichever is more, LSB.
    pub noise: u16,
}

impl Geometry {
    pub const NONE: Self = Self {
        rest: 0,
        rising: true,
        recip: 0,
        span: 0,
        noise: 0,
    };
}

/// A key whose reading led on a scan (`Frontend::leads`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Led {
    pub key: u8,
    /// The travel by the newest reading, thousandths, before the dead zones (the scan's depths have the filtered one).
    pub now: u16,
}

/// Filter, calibration and rest tracking for every key.
#[derive(Clone, Debug)]
pub struct Frontend {
    keys: [KeyFront; NUM_KEYS],
    /// Keys whose spring return is being timed.
    watch: [Watch; WATCH_SLOTS],
    /// Keys that locked in, and keys that went back to learning, since the caller last asked (`take_event`).
    locked_evt: u128,
    unlocked_evt: u128,
    /// The learners run (off while the calibration procedure runs).
    learning_on: bool,
    /// The engine reports which keys are down (`note_down`): presses are judged by whether they typed.
    typed_known: bool,
    /// Median span of the confident learning keys (bounds the others).
    median: SpanMedian,
    /// Learning keys in a press now (the crowd rule).
    active: u8,
    primed: bool,
    cursor: u8,
    tracking: bool,
    /// The deepest key of the last `process`.
    deepest: u16,
    /// `FILTER_SHIFT` and the drift shifts at the present scan rate (`set_rate`).
    filter_shift: u8,
    slow_shift: u8,
    /// Visits at `SCAN_HZ` that one visit stands for at the present rate.
    weight: u16,
    fast_shift: u8,
    /// The newest reading decides (`set_lead`), and the stamp of the steps the keys' bands were made from.
    lead_on: bool,
    lead_stamp: u8,
    /// The keys that led on the scan under way or the one just finished (`leads`), and whether it is finished.
    leads: [Led; LEAD_SLOTS],
    n_leads: u8,
    leads_closed: bool,
    /// The keys that may lead, bit k = key k: at rest for the whole of a visit's interval (9.5 ms) and not down since
    /// (`note_down`), nor pressed by a reading (`led`).
    rested: u128,
    /// Visits (one key a scan) that found a key whose reading had led since its last visit.
    lead_visits: u32,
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
            watch: [Watch::NONE; WATCH_SLOTS],
            locked_evt: 0,
            unlocked_evt: 0,
            learning_on: true,
            typed_known: false,
            median: SpanMedian::new(),
            active: 0,
            primed: false,
            cursor: 0,
            tracking: DRIFT_TRACKING,
            deepest: 0,
            filter_shift: FILTER_SHIFT,
            slow_shift: DRIFT_SLOW_SHIFT,
            weight: 1,
            fast_shift: DRIFT_FAST_SHIFT,
            lead_on: false,
            lead_stamp: 0,
            leads: [Led { key: 0, now: 0 }; LEAD_SLOTS],
            n_leads: 0,
            leads_closed: true,
            rested: 0,
            lead_visits: 0,
        };
        s.distrust_outliers(cal);
        s
    }

    /// The newest reading decides, on or off (off until told: `lykboard-calib diag lead on`).
    ///
    /// The filter (`FILTER_SHIFT` 1) puts the travel of a moving key exactly one scan behind its reading: 125 us at
    /// 8,000 scans a second. With this on, a reading further from the filtered value than the key's band gives the
    /// travel itself, so a key that moves faster than its noise is seen where it is now. The band is the key's own
    /// noise (`KeyCal::noise` or `noise_bottom`, peak to peak, whichever is more), at most a third of its smallest
    /// step in force. A key that is still never gets there: the filtered value has half the reading in it, so the two
    /// are apart by half the reading's step. Its travel is the filtered one's, reading for reading.
    ///
    /// **It only ever makes a press sooner**: the press at the actuation point, by a key on its way down. A key that
    /// stops or turns round after that is let go, and pressed again, by the filtered travel alone:
    /// - a reading leads only towards a press, and only when the one before it was beyond the band too, on the same
    ///   side (a single reading that is off goes through the filter as it always did);
    /// - it presses only a key that has just been at rest, for a whole visit's interval of 9.5 ms (`led`): a key that
    ///   turns round near the point on its way up, or springs back at the top, is read filtered;
    /// - that key is on trial until the filtered travel is at the point as well: a rebound right after the press cannot let
    ///   it go (`Engine::lead_begin`);
    /// - every depth but the one that presses is the filtered one: rapid trigger's deepest point, depth binds, SOCD by
    ///   depth, the stick.
    ///
    /// Leading releases as well was tried and left out (`common/tests/lead.rs` has the rebounds): a key that
    /// rebounds at the bottom by a little more than its release step turns round inside the filter's lag, so there
    /// the filter keeps it down and the newest reading does not, whatever run of readings is asked for first. It
    /// costs a release at most the filter's scan (125 us), at 10 to 40 LSB a scan; a faster one is let go by the
    /// filter on the same scan.
    ///
    /// `stamp` changes whenever a key's steps may have (`Engine::steps_stamp`), and `step(i)` is key `i`'s smallest
    /// step (`Engine::least_step`), asked for only then. Rest tracking, the learner and the spring timing read the
    /// filtered value as before.
    pub fn set_lead(&mut self, on: bool, stamp: u8, step: impl Fn(usize) -> u16) {
        if on == self.lead_on && (!on || stamp == self.lead_stamp) {
            return;
        }
        self.lead_on = on;
        self.lead_stamp = stamp;
        for (i, k) in self.keys.iter_mut().enumerate() {
            if on {
                k.set_band(step(i));
            } else {
                k.lead = u16::MAX;
            }
        }
    }

    /// The keys whose reading led on the last finished scan. The rapid-trigger engine's pass on that scan's depths goes
    /// between `Engine::lead_begin`, with these, and `lead_end`.
    pub fn leads(&self) -> &[Led] {
        &self.leads[..usize::from(self.n_leads)]
    }

    /// The keys that `Engine::lead_begin` pressed: they do not lead again until they have been at rest.
    pub const fn led(&mut self, keys: u128) {
        self.rested &= !keys;
    }

    /// A reading of key `i` may lead: noted in `leads` when it does.
    #[cold]
    #[inline(never)]
    fn lead_key(&mut self, i: usize, r: u16) {
        if self.leads_closed {
            self.leads_closed = false;
            self.n_leads = 0;
        }
        let n = usize::from(self.n_leads);
        if n < LEAD_SLOTS
            && self.rested >> i & 1 != 0
            && !self.keys[i].down_seen
            && let Some(now) = self.keys[i].lead(r)
        {
            self.leads[n] = Led { key: i as u8, now };
            self.n_leads += 1;
        }
    }

    pub const fn lead(&self) -> bool {
        self.lead_on
    }

    /// How often a key's visit (every 76 scans, 9.5 ms) found that one of its readings since the last had led: 0
    /// for as long as every key is still, a handful a key press. For `diag`: the proof on the board that noise
    /// alone does not lead.
    pub const fn lead_visits(&self) -> u32 {
        self.lead_visits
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
        // (no key leads until `set_lead` has their steps again: on the next pass in full)
        self.lead_stamp = self.lead_stamp.wrapping_sub(1);
        self.median = SpanMedian::new();
        self.active = 0;
        self.watch = [Watch::NONE; WATCH_SLOTS];
        self.locked_evt = 0;
        self.unlocked_evt = 0;
        self.recount();
        self.distrust_outliers(cal);
    }

    /// The median and crowd count from scratch (after keys were replaced).
    fn recount(&mut self) {
        self.median = SpanMedian::new();
        self.active = 0;
        for k in &mut self.keys {
            k.active = false;
            k.bin = k.learn.map_or(NO_BIN, |l| SpanMedian::bin_of(&l));
            self.median.change(NO_BIN, k.bin);
        }
    }

    /// Replaces one key's calibration (a key locked in or wiped by the host, `calib wipe`): the filter keeps its
    /// history, the rest level starts from the given one.
    pub fn set_key(&mut self, key: usize, cal: KeyCalibration) {
        let k = &mut self.keys[key];
        let acc = k.acc;
        *k = KeyFront::new(cal);
        k.acc = acc;
        k.lo = k.filtered();
        k.hi = k.lo;
        self.lead_stamp = self.lead_stamp.wrapping_sub(1);
        k.program();
        for w in &mut self.watch {
            if w.key as usize == key {
                *w = Watch::NONE;
            }
        }
        self.locked_evt &= !(1u128 << key);
        self.unlocked_evt &= !(1u128 << key);
        self.recount();
    }

    /// After the engine has run on this scan's depths: the keys it has down (rapid trigger, SOCD, the noise floor and
    /// the slot in use all applied). A press during which its key never went down did not type; only such presses
    /// shrink or unlock a key. Without this call presses are judged by depth alone (`learn::SHORT_PM`).
    ///
    /// `down`: the keys the engine actuated (rapid trigger per key, before SOCD, Fn gestures, the radio's keys or
    /// anything else takes keys out: a consumed key did type). `actuation`: each key's actuation point in force,
    /// thousandths; a press that did not type counts as missed only past it on the board's scale (`learn::MISS_MARGIN_PM`).
    pub fn note_down(&mut self, down: &[bool; NUM_KEYS], actuation: &[u16; NUM_KEYS]) {
        self.typed_known = true;
        for ((k, &d), &a) in self.keys.iter_mut().zip(down).zip(actuation) {
            k.down_seen |= d;
            k.act = a;
        }
    }

    /// `note_down` for a scan whose `down` and `actuation` are the same as the scan before's (the engine's
    /// `Engine::moved` is false): only the key this scan's `process` visited can differ from what `note_down` would
    /// leave, because its `down_seen` was cleared by the visit; every other key already has both. `key_state(i)` is
    /// key `i`'s `(down, actuation)`, asked for that one key.
    pub fn note_visited(&mut self, key_state: impl FnOnce(usize) -> (bool, u16)) {
        self.typed_known = true;
        let c = if self.cursor == 0 {
            NUM_KEYS - 1
        } else {
            self.cursor as usize - 1
        };
        let (down, act) = key_state(c);
        let k = &mut self.keys[c];
        k.down_seen |= down;
        k.act = act;
    }

    /// Learners on or off (off while the calibration procedure runs: it measures the keys itself).
    pub const fn set_learning(&mut self, on: bool) {
        self.learning_on = on;
    }

    /// Whether [`Self::take_event`] may have a key to give: asked on every scan, where the taking itself does not belong.
    #[inline]
    pub const fn has_event(&self) -> bool {
        self.locked_evt != 0 || self.unlocked_evt != 0
    }

    /// The next key that locked in (its calibration entry, noise measured, and its spring speed in thousandths of
    /// travel per ms, 0 if not timed) or went back to learning, since the last call.
    pub fn take_event(&mut self) -> Option<(usize, KeyEvent)> {
        if self.locked_evt != 0 {
            let k = self.locked_evt.trailing_zeros() as usize;
            self.locked_evt &= !(1u128 << k);
            let f = &self.keys[k];
            if let Some(l) = f.learn
                && l.locked()
                && let Some(cal) = l.cal(f.rest)
            {
                return Some((
                    k,
                    KeyEvent::Locked {
                        cal,
                        spring: l.measured().spring_speed(SCAN_HZ),
                    },
                ));
            }
            return self.take_event();
        }
        if self.unlocked_evt != 0 {
            let k = self.unlocked_evt.trailing_zeros() as usize;
            self.unlocked_evt &= !(1u128 << k);
            return Some((
                k,
                KeyEvent::Unlocked {
                    rest: self.keys[k].rest,
                },
            ));
        }
        None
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
        self.weight = 1 << if slower > 9 { 9 } else { slower };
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
        let mut deepest = 0;
        for (i, (&r, d)) in raw.iter().zip(depths.iter_mut()).enumerate() {
            let (f, lead) = self.keys[i].sample(r, shift);
            *d = f;
            if lead {
                self.lead_key(i, r);
            }
            if *d > deepest {
                deepest = *d;
            }
        }
        self.finish(deepest);
    }

    /// The first scan has been taken (its readings prime the filter): [`Self::step`] may be used from now on.
    pub const fn primed(&self) -> bool {
        self.primed
    }

    /// [`Self::process`] in pieces: the filter and depth of the keys in `keys`, whose readings `raw(i)` gives.
    ///
    /// For a scan whose readings arrive a group of keys at a time (one mux state after the other,
    /// `app/src/scan.rs`). `readings[i]` gets the reading and `depths[i]` the travel. Every key once, in any order, then
    /// [`Self::finish`] with `done.deepest()`: together they are exactly one `process` on the same readings
    /// (`common/tests/frontend_step.rs`). Only once [`Self::primed`]. What it overwrites is kept in `done`
    /// ([`Stepped::begin`] first), so that a scan that fails half way can be taken back ([`Self::undo`]).
    #[allow(clippy::inline_always)] // compiled into the scanner's loop, which is linked into the ITCM
    #[inline(always)]
    pub fn step(
        &mut self,
        keys: &[u8],
        raw: impl Fn(usize) -> u16,
        readings: &mut [u16; NUM_KEYS],
        depths: &mut [u16; NUM_KEYS],
        done: &mut Stepped,
    ) {
        let shift = self.filter_shift;
        for &i in keys {
            let i = i as usize;
            let n = done.n as usize;
            let (Some(k), Some(d), Some(out), Some(save)) = (
                self.keys.get_mut(i),
                depths.get_mut(i),
                readings.get_mut(i),
                done.saved.get_mut(n),
            ) else {
                continue;
            };
            *save = Saved {
                key: i as u8,
                side: k.side,
                acc: k.acc,
                lo: k.lo,
                hi: k.hi,
                depth: *d,
            };
            done.n += 1;
            let r = raw(i);
            *out = r;
            let (f, lead) = k.sample(r, shift);
            *d = f;
            if lead {
                self.lead_key(i, r);
            }
            if *d > done.deepest {
                done.deepest = *d;
            }
        }
    }

    /// Takes back every [`Self::step`] since `done.begin()`: the scan they belonged to failed, and a failed scan
    /// leaves the filter and the depths as they were.
    pub fn undo(&mut self, done: &mut Stepped, depths: &mut [u16; NUM_KEYS]) {
        for s in &done.saved[..done.n as usize] {
            let k = &mut self.keys[s.key as usize];
            k.acc = s.acc;
            k.side = s.side;
            k.lo = s.lo;
            k.hi = s.hi;
            depths[s.key as usize] = s.depth;
        }
        self.n_leads = 0;
        self.leads_closed = true;
        done.begin();
    }

    /// The rest of a scan once every key has had its reading (by [`Self::process`], or by [`Self::step`]):
    /// `deepest` is the largest depth of this scan. The spring returns being timed, then the one key visited.
    pub fn finish(&mut self, deepest: u16) {
        let shift = self.filter_shift;
        self.deepest = deepest;
        if self.leads_closed {
            self.n_leads = 0;
        }
        self.leads_closed = true;
        // Spring returns of the keys in a press, timed scan by scan (at full rate only)
        if shift == FILTER_SHIFT {
            for w in &mut self.watch {
                if w.key != NO_KEY {
                    let k = &mut self.keys[w.key as usize];
                    if let Some(scans) = w.feed(k.filtered())
                        && let Some(l) = k.learn.as_mut()
                    {
                        l.spring_return(scans);
                    }
                }
            }
        }
        // One key a scan, round robin
        let c = self.cursor as usize;
        let k = &mut self.keys[c];
        if k.led {
            k.led = false;
            self.lead_visits = self.lead_visits.wrapping_add(1);
        }
        if self.lead_on {
            // (the filtered extremes since its last visit: `depth` of both, whichever way the key reads)
            // (a key on its way down when it is visited has still been at rest: only one that was down has not)
            if k.depth(k.lo).max(k.depth(k.hi)) <= AT_REST {
                self.rested |= 1 << c;
            } else if k.down_seen {
                self.rested &= !(1 << c);
            }
        }
        if k.unsettled.is_some() {
            k.settle();
        } else {
            if self.learning_on {
                let typed = self.typed_known.then_some(k.down_seen);
                k.learn(self.active > CROWD_KEYS, &self.median, typed);
            }
            if self.tracking {
                k.track(self.slow_shift, self.fast_shift, self.weight);
            }
        }
        k.down_seen = false;
        if let Some(l) = k.learn.as_mut() {
            if l.take_unlocked() {
                self.unlocked_evt |= 1u128 << c;
            }
            let median = self.median.median();
            let regrown = l.take_regrown();
            if regrown || (self.learning_on && l.lock(k.rest, median).is_some()) {
                // locked in, or a locked key grew: store it (again)
                self.locked_evt |= 1u128 << c;
                self.unlocked_evt &= !(1u128 << c);
                k.program();
            }
        }
        // a key in a press with a known direction gets a watch slot for its spring return; one that let go gives it back
        if let Some(l) = k.learn {
            let watched = self.watch.iter().position(|w| w.key as usize == c);
            match (l.in_press(), watched) {
                (true, None) if !matches!(l.way(), Way::Unknown) => {
                    if let Some(w) = self.watch.iter_mut().find(|w| w.key == NO_KEY) {
                        *w = Watch::new(c as u8, k.rest, l.way(), l.span());
                    }
                }
                (false, Some(i)) => self.watch[i] = Watch::NONE,
                _ => {}
            }
        }
        if let Some(l) = k.learn {
            let active = l.in_press();
            if active != k.active {
                k.active = active;
                if active {
                    self.active += 1;
                } else {
                    self.active -= 1;
                }
            }
            let bin = SpanMedian::bin_of(&l);
            if bin != k.bin {
                self.median.change(k.bin, bin);
                k.bin = bin;
                // the bounds of every key may have moved: this key's at once, the others at their visit
                if let Some(l) = k.learn.as_mut()
                    && l.rebound(k.rest, self.median.bounds())
                {
                    k.program();
                }
            }
        }
        k.lo = k.filtered();
        k.hi = k.lo;
        self.cursor = if c + 1 == NUM_KEYS { 0 } else { c as u8 + 1 };
    }

    /// The largest of the depths the last `process` gave: whether any key is at least so deep, or every key less,
    /// without a pass over them.
    pub const fn deepest(&self) -> u16 {
        self.deepest
    }

    /// Filtered reading of a key (what the depth was computed from).
    pub const fn filtered(&self, key: usize) -> u16 {
        self.keys[key].filtered()
    }

    /// A calibrated key's rest level, direction and span as they are now; `None` for any other key (not calibrated,
    /// no switch, a rest level that is not trusted).
    pub fn geometry(&self, key: usize) -> Option<Geometry> {
        let k = &self.keys[key];
        let rising = match k.dir {
            Dir::Rising => true,
            Dir::Falling => false,
            Dir::Either => return None,
        };
        (k.noise != u16::MAX && k.recip != 0 && k.unsettled.is_none()).then_some(Geometry {
            rest: k.rest,
            rising,
            recip: k.recip,
            // (the reciprocal's own: the span itself is not kept)
            span: ((u64::from(TRAVEL_FULL) << 32) / k.recip) as u16,
            noise: k.noise,
        })
    }

    /// Rest level in use for a key now.
    pub const fn rest(&self, key: usize) -> u16 {
        self.keys[key].rest
    }

    /// The range a key without a calibration uses now, as a calibration entry (the rest level in use, the bottom
    /// that far from it; noise not measured), once its direction is learned (its first accepted press). `None` for
    /// calibrated and disabled keys, while the rest level is not trusted, and before that press.
    pub fn learned(&self, key: usize) -> Option<KeyCal> {
        let k = &self.keys[key];
        if k.unsettled.is_some() {
            return None;
        }
        k.learn.filter(|l| !l.locked()).and_then(|l| l.cal(k.rest))
    }

    /// The key learns its range on the fly (not locked in, not disabled), learned yet or not.
    pub fn learning(&self, key: usize) -> bool {
        self.keys[key].learn.is_some_and(|l| !l.locked())
    }

    /// What the learner knows about a key without a calibration (`None` for calibrated and disabled keys).
    pub fn learn_info(&self, key: usize) -> Option<LearnInfo> {
        let k = &self.keys[key];
        k.learn.map(|l| LearnInfo {
            state: l.state(),
            way: l.way(),
            span: l.span(),
            estimate: l.estimate(),
            presses: l.presses(),
            settled: k.unsettled.is_none(),
            measured: *l.measured(),
            misfit: l.misfit(),
        })
    }

    /// The key has a depth: calibrated, or learning with a trusted rest level (disabled keys never do).
    pub const fn live(&self, key: usize) -> bool {
        let k = &self.keys[key];
        k.recip != 0
    }

    /// Why a learning key is not locked in yet (`None`: locked, disabled, or it may lock now).
    pub fn lock_wait(&self, key: usize) -> Option<&'static str> {
        self.keys[key]
            .learn
            .filter(|l| !l.locked())
            .and_then(|l| l.lock_wait(self.median.median()))
    }

    /// Keys whose learner is in a press now (any key moving: the board is not idle).
    pub const fn keys_in_press(&self) -> u8 {
        self.active
    }

    /// The board's median span of the confident learning keys, once there are enough of them.
    pub const fn median_span(&self) -> Option<u16> {
        self.median.median()
    }

    /// How far the rest level has moved from the calibrated one, LSB.
    pub const fn drift(&self, key: usize) -> i16 {
        (self.keys[key].rest as i32 - self.keys[key].rest0 as i32) as i16
    }
}

/// A learning key's state, for the key status and `calib learn`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LearnInfo {
    pub state: LearnState,
    pub way: Way,
    /// Span in use, LSB.
    pub span: u16,
    /// The key's own estimate before the bounds, LSB.
    pub estimate: u16,
    /// Accepted presses since plug-in or the last reset.
    pub presses: u16,
    /// The rest level is trusted (a key held at plug-in is not, until it is let go).
    pub settled: bool,
    /// Rest noise, held-down noise and spring returns measured so far.
    pub measured: Measured,
    /// A stored or manual calibration that presses past the actuation point no longer type on (`Learner::misfit`).
    pub misfit: bool,
}

/// A change of a key's calibration the frontend made on its own (`Frontend::take_event`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyEvent {
    /// Learned with confidence and locked in: store it as the key's calibration.
    Locked { cal: KeyCal, spring: u8 },
    /// A locked key's presses fell short, its rest wandered off, or it was pressed the other way: it learns again.
    Unlocked { rest: u16 },
}

/// One key's spring return timed scan by scan: from `from` (80 % of the span) to `to` (20 %).
#[derive(Clone, Copy, Debug)]
struct Watch {
    key: u8,
    rest: u16,
    rising: bool,
    from: u16,
    to: u16,
    /// Scans since it left `from`; `u8::MAX`: not timing.
    scans: u8,
}

impl Watch {
    const NONE: Self = Self {
        key: NO_KEY,
        rest: 0,
        rising: true,
        from: 0,
        to: 0,
        scans: u8::MAX,
    };

    const fn new(key: u8, rest: u16, way: Way, span: u16) -> Self {
        Self {
            key,
            rest,
            rising: matches!(way, Way::Rising),
            from: (span as u32 * RETURN_FROM_PM as u32 / 1000) as u16,
            to: (span as u32 * RETURN_TO_PM as u32 / 1000) as u16,
            scans: u8::MAX,
        }
    }

    /// One scan's filtered reading; the scans a return took when one finished.
    const fn feed(&mut self, f: u16) -> Option<u8> {
        let moved = if self.rising {
            f.saturating_sub(self.rest)
        } else {
            self.rest.saturating_sub(f)
        };
        if moved >= self.from {
            self.scans = 0;
        } else if self.scans != u8::MAX {
            self.scans += 1;
            if moved <= self.to {
                let s = self.scans;
                self.scans = u8::MAX;
                return Some(s);
            } else if self.scans > *RETURN_SCANS.end() {
                self.scans = u8::MAX;
            }
        }
        None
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
        // a key learning its range, before its first press: the learner's own depth (default span, dead zone)
        let f = KeyFront::new(KeyCalibration::Fallback { rest: 2000 });
        let l = Learner::new();
        for raw in 0..=4095u16 {
            assert_eq!(f.depth(raw), l.depth(raw, 2000), "raw {raw}");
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
    fn the_correction_is_limited_until_the_rest_has_moved_for_good() {
        let cal = cal_with(|_| calibrated(2000, 3600));
        let mut fe = Frontend::new(&cal, None);
        // creep away in steps that always stay inside the window, beyond the limit (span / 8 = 200): held there
        for step in 1..=12u16 {
            run(&mut fe, 10 * SECOND, |_| 2000 + step * 20);
        }
        assert_eq!(fe.drift(0), 200);
        assert_eq!(fe.take_event(), None);
        // past the limit for a long time (a magnet next to the board): the rest stays at the limit, never further, and a
        // stored or manual calibration is kept (only a key the learner locked in itself learns again)
        run(&mut fe, 60 * SECOND, |_| 2240);
        assert_eq!(fe.rest(0), 2200);
        assert!(!fe.learning(0));
        assert_eq!(fe.take_event(), None);
        // a key held half way for a minute still does not move it
        let r = fe.rest(1);
        run(&mut fe, 60 * SECOND, |_| 3040);
        assert_eq!(fe.rest(1), r);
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
        // the default span's window (600 / 32 = 18) holds the drift: followed before any press
        run(&mut fe, 30 * SECOND, |_| 2008);
        assert!((fe.drift(0) - 8).abs() <= 1, "drift {}", fe.drift(0));
        // one press to 2800 and back: rising, span 792 from the tracked rest (one key: all of them at once would be
        // a bump, not a press)
        run(&mut fe, 800, |i| if i == 0 { 2800 } else { 2008 });
        run(&mut fe, 800, |_| 2008);
        assert_eq!(
            fe.learned(0).map(|c| (c.rest, c.bottom)),
            Some((2008, 2800))
        );
        run(&mut fe, 30 * SECOND, |_| 2012);
        assert!((fe.drift(0) - 12).abs() <= 1, "drift {}", fe.drift(0));
        assert_eq!(run(&mut fe, 8, |_| 2012), [0; NUM_KEYS]);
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
        // and from then on it is a key like any other (it learns its range from its first press)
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
