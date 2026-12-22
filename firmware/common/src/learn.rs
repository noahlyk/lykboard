//! A key's travel learned on the fly, for a key with no calibration.
//!
//! One implementation, used by the full firmware (`frontend`, every key when there is no valid calibration page) and
//! the one-key proof-of-concept image (`steno-poc`, `docs/poc-one-key.md`):
//!
//! - [`Baseline`]: rest = the mean of a hands-off run of readings, rest noise = their peak-to-peak spread.
//! - [`RestLimits`]: whether that rest is one a working sensor gives. A key whose rest is not credible never learns.
//! - [`Travel`]: bottom = the reading farthest from rest. Either direction until that distance (the learned travel)
//!   reaches `min_span` (the calibration's `MIN_SPAN`, 200 LSB), then the direction is fixed and the bottom only
//!   moves further that way: the travel only grows. Until then the key has no travel at all, so it cannot press.
//!
//! Nothing learned is ever written to flash; a replug learns again. A stored calibration always wins over it.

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

impl RestLimits {
    /// The full firmware, for keys with no calibration (applied to the raw readings averaged at power-up):
    ///
    /// - level within `bootkey::FALLBACK_DELTA` (600 LSB) of mid-scale, 1448..=2648. The bootloader's uncalibrated
    ///   rule takes a reading further than that from 2048 as a key held down, so an untouched working sensor rests
    ///   inside it; a dead, unfitted or floating input at a rail or far off is outside it. UNVERIFIED like that rule
    ///   (the SC4702's rest under a Jade magnet is not measured, `docs/bringup.md` A5).
    /// - noise at most `calib::NOISY_REST_P2P` (48 LSB p2p, raw): the calibration flags a key above it as noisy.
    pub const FIRMWARE: Self = Self {
        min: MID_SCALE - FALLBACK_DELTA,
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

    /// A rest a working sensor gives: the key may learn its travel from it.
    pub const fn credible(&self, level: u16, noise: u16) -> bool {
        self.level_ok(level) && self.noise_ok(noise)
    }
}

/// The learned travel of one key: its rest and the farthest reading from it seen so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Travel {
    rest: u16,
    /// Signed distance of the learned bottom from rest. Its magnitude only grows; its sign (the direction the key
    /// moves the reading) is free until the magnitude reaches `min_span`, then fixed.
    far: i32,
    min_span: u16,
}

impl Travel {
    /// Nothing learned yet, from a rest level; live once the travel reaches `min_span`.
    pub const fn new(rest: u16, min_span: u16) -> Self {
        Self {
            rest,
            far: 0,
            min_span,
        }
    }

    /// With the calibration's `MIN_SPAN`.
    pub const fn firmware(rest: u16) -> Self {
        Self::new(rest, MIN_SPAN)
    }

    pub const fn rest(&self) -> u16 {
        self.rest
    }

    /// The learned bottom reading: the farthest reading from rest seen (equal to rest before any travel).
    pub const fn bottom(&self) -> u16 {
        (self.rest as i32 + self.far) as u16
    }

    /// The learned travel, counts: |bottom - rest|. Only grows.
    pub const fn travel(&self) -> u16 {
        self.far.unsigned_abs() as u16
    }

    /// The travel has reached `min_span`: the direction is fixed and the key has a depth.
    pub const fn learned(&self) -> bool {
        self.travel() >= self.min_span
    }

    /// Learns from one reading: the bottom moves to it if it is farther from rest (either way until the travel is
    /// learned, then only further the same way).
    pub fn feed(&mut self, reading: u16) {
        let dev = i32::from(reading.min(ADC_MAX)) - i32::from(self.rest);
        let same_way = !self.learned() || (dev > 0) == (self.far > 0);
        if same_way && dev.unsigned_abs() > self.far.unsigned_abs() {
            self.far = dev;
        }
    }

    /// Distance of a reading from rest along the learned direction, counts; the other way counts as rest. 0 until
    /// the travel is learned.
    pub fn along(&self, reading: u16) -> u32 {
        if !self.learned() {
            return 0;
        }
        let dev = i32::from(reading.min(ADC_MAX)) - i32::from(self.rest);
        if self.far > 0 { dev } else { -dev }.max(0) as u32
    }

    /// Depth of a reading, 0..=`TRAVEL_FULL` thousandths of the learned travel; 0 until it is learned. Equal to
    /// `KeyCal::distance` of [`Self::cal`].
    pub fn depth(&self, reading: u16) -> u16 {
        if !self.learned() {
            return 0;
        }
        (self.along(reading) * u32::from(TRAVEL_FULL) / u32::from(self.travel()))
            .min(u32::from(TRAVEL_FULL)) as u16
    }

    /// The learned travel as a calibration entry (noise not measured), once it is learned.
    pub const fn cal(&self) -> Option<KeyCal> {
        if self.learned() {
            Some(KeyCal {
                rest: self.rest,
                bottom: self.bottom(),
                noise: 0,
                noise_bottom: 0,
            })
        } else {
            None
        }
    }
}
