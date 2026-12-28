//! Current estimate and the budget.
//!
//! Figures, OPSCO SK6812MINI-E datasheet (a "5 / 12 mA current version" part; the 12 mA one is assumed: if the 5 mA
//! one is fitted the estimate is conservative): constant-current channels, **12 mA per colour at full duty**, 36 mA
//! for a white LED; the quiescent current of the chip itself with all channels off is **assumed 0.6 mA** (a
//! distributor lists 0.6 mA for the part; not confirmed against the datasheet text). The estimate is linear in the
//! 8-bit channel value (the chip dims by PWM, so average current follows the value).
//!
//! The cap ([`MAX_TOTAL_MA`], 120 mA) is what the LEDs may add to the rest of the board without going over the
//! charger's input limit. On the wireless board (rev C) everything runs from the BQ24075's OUT ("SYS"), and its input
//! is fixed at USB500 (EN2 EN1 = 0 1, R703): [`INPUT_LIMIT_MIN_MA`] at the low end of the datasheet range. The rest of the
//! board takes about [`BOARD_TYPICAL_MA`] (F723 at 216 MHz with the HS PHY, 76 Hall sensors, the brain;
//! `docs/wireless.md` 3.1, estimated, not measured). Over the limit the charger lets OUT sag and only a fitted cell can
//! make up the difference; without one the 3.3 V rail follows it down and the MCU faults or browns out. The old 250 mA
//! cap put the board at about 550 mA: over the limit (2026-12-28, the board reset when the brightness was raised).
//! A frame whose estimate is over the cap is scaled down uniformly (colours keep their ratios).

use crate::NUM_LEDS;
use crate::color::{Frame, Frame16, Rgb16};
use crate::dither;

/// Per colour channel at value 255, microamps.
pub const CHANNEL_UA: u32 = 12_000;
/// Per LED with every channel at 0, microamps (assumed).
pub const QUIESCENT_UA: u32 = 600;
/// The LED current cap, milliamps. The one place to change it; the settings may only lower it (a higher value from a
/// stored page, a host or a config file is clamped to this).
pub const MAX_TOTAL_MA: u32 = 120;
/// The charger's input current limit in USB500 mode, the low end of its range (TI SLUS810, BQ24075).
pub const INPUT_LIMIT_MIN_MA: u32 = 450;
/// The board without its LEDs, typical (`docs/wireless.md` 3.1: MCU 99, ADCs 5, sensors 53, brain 100, radio and
/// leakage; estimated, not measured), rounded up.
pub const BOARD_TYPICAL_MA: u32 = 300;
/// Margin left under the input limit with the LEDs at the cap.
pub const BUDGET_MARGIN_MA: u32 = 30;
const _: () = assert!(BOARD_TYPICAL_MA + MAX_TOTAL_MA + BUDGET_MARGIN_MA <= INPUT_LIMIT_MIN_MA);

/// Estimated current of one LED, microamps.
pub const fn led_ua(c: crate::color::Rgb) -> u32 {
    QUIESCENT_UA + (c.r as u32 + c.g as u32 + c.b as u32) * CHANNEL_UA / 255
}

/// Estimated total of a frame (final channel values), milliamps, rounded up.
pub fn frame_ma(f: &Frame) -> u32 {
    let ua: u32 = f.0.iter().map(|&c| led_ua(c)).sum();
    ua.div_ceil(1000)
}

/// Current with every LED off (the chips alone), milliamps.
pub const fn idle_ma() -> u32 {
    (NUM_LEDS as u32 * QUIESCENT_UA).div_ceil(1000)
}

/// Estimated current of LEDs `first..last`, microamps.
pub fn range_ua(f: &Frame, first: usize, last: usize) -> u32 {
    f.0[first.min(NUM_LEDS)..last.min(NUM_LEDS)]
        .iter()
        .map(|&c| led_ua(c))
        .sum()
}

/// [`factor`] for "no scaling": the factor is in 1/65536, fine enough that a frame far over the cap still lands
/// close under it.
pub const FULL: u32 = 1 << 16;

/// The scale factor ([`FULL`] = none) that brings a frame of `total_ua` under `cap_ma` (never above [`MAX_TOTAL_MA`]).
/// If even all-off is over the cap nothing can help and the factor is 0.
pub fn factor(total_ua: u32, cap_ma: u32) -> u32 {
    let cap_ua = cap_ma.min(MAX_TOTAL_MA) * 1000;
    if total_ua <= cap_ua {
        return FULL;
    }
    let quiescent = NUM_LEDS as u32 * QUIESCENT_UA;
    // a partial frame (fewer LEDs than the chain) can be under the quiescent figure: nothing to drive then
    let drive = total_ua.saturating_sub(quiescent);
    let room = cap_ua.saturating_sub(quiescent);
    if drive == 0 {
        0
    } else {
        (u64::from(room) * u64::from(FULL) / u64::from(drive)) as u32
    }
}

/// Scales LEDs `first..last` by `k / FULL` (floor: the estimate only goes down); returns their new estimate.
pub fn scale_range(f: &mut Frame, first: usize, last: usize, k: u32) -> u32 {
    let mut ua = 0;
    for c in &mut f.0[first.min(NUM_LEDS)..last.min(NUM_LEDS)] {
        if k < FULL {
            c.r = (u32::from(c.r) * k / FULL) as u8;
            c.g = (u32::from(c.g) * k / FULL) as u8;
            c.b = (u32::from(c.b) * k / FULL) as u8;
        }
        ua += led_ua(*c);
    }
    ua
}

/// Scales `f` (final values) so the estimate is at most `cap_ma`. Returns the factor applied, [`FULL`] = unchanged.
pub fn limit(f: &mut Frame, cap_ma: u32) -> u32 {
    let k = factor(range_ua(f, 0, NUM_LEDS), cap_ma);
    scale_range(f, 0, NUM_LEDS, k);
    k
}

/// What a frame in 1/256 counts ([`Frame16`], or a slice of it) asks of the supply once dithered. Slices add up
/// ([`Load::add`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Load {
    pub leds: u32,
    /// Sum of every channel, 1/256 counts: the average current over the dither's frames.
    pub units: u32,
    /// Sum of every channel's largest dithered count ([`dither::peak`]): the current of the brightest frame the
    /// dither can send.
    pub peak: u32,
    /// Channels that are lit.
    pub lit: u32,
    /// Channels the dither moves between two counts.
    pub fractional: u32,
}

impl Load {
    pub const fn add(self, o: Self) -> Self {
        Self {
            leds: self.leds + o.leds,
            units: self.units + o.units,
            peak: self.peak + o.peak,
            lit: self.lit + o.lit,
            fractional: self.fractional + o.fractional,
        }
    }

    /// The brightest dithered frame, microamps (rounded up).
    pub const fn peak_ua(&self) -> u32 {
        self.leds * QUIESCENT_UA + (self.peak * CHANNEL_UA).div_ceil(255)
    }

    /// The average over the dither's frames, microamps (rounded up).
    pub const fn average_ua(&self) -> u32 {
        self.leds * QUIESCENT_UA + drive_ua(self.units)
    }
}

/// The drive current of `units` (1/256 counts), microamps, rounded up.
const fn drive_ua(units: u32) -> u32 {
    (units as u64 * CHANNEL_UA as u64).div_ceil(255 * 256) as u32
}

/// The load of LEDs `first..last`.
pub fn range_load(f: &Frame16, first: usize, last: usize) -> Load {
    let mut l = Load::default();
    for c in &f.0[first.min(NUM_LEDS)..last.min(NUM_LEDS)] {
        l.leds += 1;
        for v in c.channels() {
            l.units += u32::from(v);
            l.peak += u32::from(dither::peak(v));
            l.lit += u32::from(v != 0);
            l.fractional += u32::from(dither::fractional(v));
        }
    }
    l
}

/// The scale factor ([`FULL`] = none) that keeps **every** dithered frame of a frame with `load` under `cap_ma`
/// (never above [`MAX_TOTAL_MA`]), not only their average.
///
/// A dithered channel shows its value rounded up at most ([`dither::peak`]), so a frame can ask up to one count
/// more per lit channel than its average. Under the cap already (counting that): no scaling. Over it: the factor
/// brings the average under the cap less one count per lit channel, so after the scaling (which rounds down, and
/// lights no channel that was dark) even the brightest dithered frame is under the cap. If even all-off is over the
/// cap the factor is 0.
pub fn factor16(load: Load, cap_ma: u32) -> u32 {
    let cap_ua = cap_ma.min(MAX_TOTAL_MA) * 1000;
    if load.peak_ua() <= cap_ua {
        return FULL;
    }
    let margin = (load.lit * CHANNEL_UA).div_ceil(255);
    let room = cap_ua.saturating_sub(load.leds * QUIESCENT_UA + margin);
    let drive = drive_ua(load.units);
    if drive == 0 {
        0
    } else {
        (u64::from(room) * u64::from(FULL) / u64::from(drive)).min(u64::from(FULL)) as u32
    }
}

/// Scales LEDs `first..last` by `k / FULL` (rounded down); returns their load after.
pub fn scale16_range(f: &mut Frame16, first: usize, last: usize, k: u32) -> Load {
    let (first, last) = (first.min(NUM_LEDS), last.min(NUM_LEDS));
    if k < FULL {
        let s = |v: u16| (u64::from(v) * u64::from(k) / u64::from(FULL)) as u16;
        for c in &mut f.0[first..last] {
            *c = Rgb16::new(s(c.r), s(c.g), s(c.b));
        }
    }
    range_load(f, first, last)
}

/// Scales `f` so that every dithered frame of it is at most `cap_ma`. Returns the factor applied, [`FULL`] =
/// unchanged.
pub fn limit16(f: &mut Frame16, cap_ma: u32) -> u32 {
    let k = factor16(range_load(f, 0, NUM_LEDS), cap_ma);
    scale16_range(f, 0, NUM_LEDS, k);
    k
}
