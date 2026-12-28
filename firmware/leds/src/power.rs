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
use crate::color::{Frame, Rgb};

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
pub const fn led_ua(c: Rgb) -> u32 {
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
