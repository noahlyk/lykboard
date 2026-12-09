//! Current estimate and the budget.
//!
//! Figures, OPSCO SK6812MINI-E datasheet (a "5 / 12 mA current version" part; the 12 mA one is assumed: if the 5 mA
//! one is fitted the estimate is conservative): constant-current channels, **12 mA per colour at full duty**, 36 mA
//! for a white LED; the quiescent current of the chip itself with all channels off is **assumed 0.6 mA** (a
//! distributor lists 0.6 mA for the part; not confirmed against the datasheet text). The estimate is linear in the
//! 8-bit channel value (the chip dims by PWM, so average current follows the value).
//!
//! The cap ([`MAX_TOTAL_MA`], 250 mA) is the LED share of the 500 mA the board declares: the sensors take about
//! 53 mA and the brain and MCU the rest (`docs/ARCHITECTURE.md`; real draw unmeasured). A frame whose estimate is over
//! the cap is scaled down uniformly (colours keep their ratios).

use crate::NUM_LEDS;
use crate::color::{Frame, Rgb};

/// Per colour channel at value 255, microamps.
pub const CHANNEL_UA: u32 = 12_000;
/// Per LED with every channel at 0, microamps (assumed).
pub const QUIESCENT_UA: u32 = 600;
/// The LED current cap, milliamps. The one place to change it; the settings may only lower it.
pub const MAX_TOTAL_MA: u32 = 250;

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

/// Scales `f` (final values) so the estimate is at most `cap_ma` (never above [`MAX_TOTAL_MA`]). Returns the factor
/// applied, 256 = unchanged. If even all-off is over the cap nothing can help and every LED goes dark.
pub fn limit(f: &mut Frame, cap_ma: u32) -> u32 {
    let cap_ua = cap_ma.min(MAX_TOTAL_MA) * 1000;
    let quiescent = NUM_LEDS as u32 * QUIESCENT_UA;
    let total: u32 = f.0.iter().map(|&c| led_ua(c)).sum();
    if total <= cap_ua {
        return 256;
    }
    let drive = total - quiescent;
    let room = cap_ua.saturating_sub(quiescent);
    let k = if drive == 0 {
        0
    } else {
        (room as u64 * 256 / drive as u64) as u32
    };
    for c in &mut f.0 {
        // floor: the estimate only goes down
        c.r = (c.r as u32 * k / 256) as u8;
        c.g = (c.g as u32 * k / 256) as u8;
        c.b = (c.b as u32 * k / 256) as u8;
    }
    k
}
