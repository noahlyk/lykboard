//! Game keys tuned to their own noise: the least travel that is safe for each key.
//!
//! The gaming profile's thresholds are one set of numbers for every key (12 % actuation, 4 % rapid trigger), raised by
//! `noisefloor` where a key is noisy. A key marked for tuning (`KeyParams::tune`, off by default, the gaming slot
//! only, set with `lykboard-calib gametune on`) runs on thresholds worked out from its own calibration instead: its
//! span, its rest noise and its held-down noise. The profile's numbers are not changed, so taking the mark off is
//! the way back; a new calibration is followed at once.
//!
//! With `n` the rest noise and `w` the larger of rest and held-down noise (peak to peak, thousandths of the key's
//! range, before the dead zones are stretched out):
//!
//! | threshold | value | why |
//! |---|---|---|
//! | actuation point | `max(ACT_FLOOR, ACT_MULT n + OFFSET)` | noise on top of an offset the rest tracking has not followed yet stays under it; the floor is for a finger resting on the key, which no noise figure knows about |
//! | end of the rapid trigger zone | `max(HYST_FLOOR, HYST_MULT n)` above it, and past the top dead zone | no chatter at the actuation point; a key that is up reads up |
//! | rapid trigger steps | `max(STEP_FLOOR, STEP_MULT w)` | the step is counted from the extreme of the noise, which a long hold finds |
//!
//! **Only ever lower.** A value that comes out above the present one (the profile's, raised by `noisefloor`) is not
//! used. The dead zones stay as they are, so the analog stick and the depth binds read what they read.
//!
//! **The present values stay** for a key that is not calibrated (still learning, no switch, disabled), has no rest
//! noise measured or more than `MAX_REST_NOISE`, or does not run rapid trigger (a held modifier would let go later
//! with a lower release point); on a wireless board while the radio runs (`NoiseFloor::with_tuning`); and for the
//! rapid trigger steps alone where the held-down noise is not measured.
//!
//! What the multiples are worth: the learner stores the spread of a 76-reading window of the filtered value, about
//! 4.9 sigma; the manual calibration that of 8,000 raw readings, which is far more sigma. Taken as the smaller, 3 n is
//! 14.7 sigma, 7.3 at twice the noise. The steps are 5 w, 24 sigma, because at twice the noise a mid-travel hold
//! needs all 12. `common/tests/gametune.rs` and `common/examples/gametune_sim.rs` run it: simulated, not measured.

use crate::rt::RtConfig;
use crate::settings::TRAVEL_FULL;

/// Actuation point, thousandths of the key's range: at least this (0.21 mm if the range were linear in travel; a
/// magnet's field makes it more, see `calib`'s `gametune`).
pub const ACT_FLOOR: u32 = 60;
pub const ACT_MULT: u32 = 3;
/// Offset from rest that nothing has corrected yet: drift during a long hold, a neighbour's crosstalk.
pub const OFFSET: u32 = 20;
pub const HYST_FLOOR: u32 = 20;
pub const HYST_MULT: u32 = 2;
pub const STEP_FLOOR: u32 = 25;
pub const STEP_MULT: u32 = 5;
/// A key with more rest noise than this keeps the present values.
pub const MAX_REST_NOISE: u16 = 35;

/// What the tuning did with a key's actuation point, or why it did nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The actuation point, and with it the zone's end, is lower.
    Lowered,
    /// The present one is as low already.
    AlreadyLow,
    /// Rapid trigger does not run on the key.
    NoRapidTrigger,
    /// No calibration, or one without a rest noise.
    NoNoise,
    /// Rest noise over `MAX_REST_NOISE`.
    TooNoisy,
}

impl Verdict {
    pub const fn text(self) -> &'static str {
        match self {
            Self::Lowered => "tuned",
            Self::AlreadyLow => "already as low",
            Self::NoRapidTrigger => "no rapid trigger on this key",
            Self::NoNoise => "no calibration or rest noise yet",
            Self::TooNoisy => "rest noise too high",
        }
    }
}

/// `present` (the configuration in force without tuning) with the thresholds the key's noise allows. `rest` and
/// `held`: peak to peak, thousandths of the key's range, 0 = not measured.
#[cold]
#[inline(never)]
pub const fn tune(rest: u16, held: u16, present: &RtConfig) -> (RtConfig, Verdict) {
    let mut c = *present;
    if !c.rapid_trigger {
        return (c, Verdict::NoRapidTrigger);
    }
    if rest == 0 {
        return (c, Verdict::NoNoise);
    }
    if rest > MAX_REST_NOISE {
        return (c, Verdict::TooNoisy);
    }
    let full = TRAVEL_FULL as u32;
    let top = c.top_deadzone as u32;
    let usable = full - top - c.bottom_deadzone as u32;
    let n = rest as u32;
    let mut verdict = Verdict::AlreadyLow;

    let hyst = larger(HYST_FLOOR, HYST_MULT * n);
    // the zone ends above the top dead zone, where the depth is not clipped to 0
    let act = larger(larger(ACT_FLOOR, ACT_MULT * n + OFFSET), top + 2 + hyst);
    let actuation = ((act - top) * full).div_ceil(usable);
    let reset = (act - hyst - top) * full / usable;
    if actuation < c.actuation as u32 {
        c.actuation = actuation as u16;
        c.release_hysteresis = (actuation - reset) as u16;
        verdict = Verdict::Lowered;
    }
    if held != 0 {
        let w = larger(n, held as u32);
        let step = (larger(STEP_FLOOR, STEP_MULT * w) * full).div_ceil(usable);
        if step < c.rt_press_sensitivity as u32 {
            c.rt_press_sensitivity = step as u16;
        }
        if step < c.rt_release_sensitivity as u32 {
            c.rt_release_sensitivity = step as u16;
        }
    }
    (c, verdict)
}

const fn larger(a: u32, b: u32) -> u32 {
    if a > b { a } else { b }
}

/// A scaled threshold (after the dead zones) as thousandths of the key's whole range.
pub const fn unscaled(c: &RtConfig, scaled: u16) -> u16 {
    let usable = (TRAVEL_FULL - c.top_deadzone - c.bottom_deadzone) as u32;
    c.top_deadzone + (scaled as u32 * usable).div_ceil(TRAVEL_FULL as u32) as u16
}

/// A scaled step (a sensitivity) as thousandths of the key's whole range.
pub const fn unscaled_step(c: &RtConfig, scaled: u16) -> u16 {
    unscaled(c, scaled) - c.top_deadzone
}

/// **Estimate**: hundredths of a millimetre from rest for a depth in thousandths of the reading's range.
///
/// For the host tools to show beside the linear scale (`settings::travel_mm100`). The reading follows the field, and a magnet's field grows ever faster as it comes near: the same thousandths are
/// far more travel at the top than at the bottom. The table is a dipole through Gateron's two figures (75 G at rest,
/// 680 G at 3.5 mm: field = 680 (g / (g + 3.5 - x))^3, g = 3.23 mm). The curve itself is not published and not
/// measured on this board; only that it bends this way is certain.
pub const fn magnet_mm100(pm: u16) -> u16 {
    let pm = if pm > TRAVEL_FULL { TRAVEL_FULL } else { pm };
    let i = (pm / 10) as usize;
    if i + 1 >= MAGNET.len() {
        return MAGNET[MAGNET.len() - 1];
    }
    let (a, b) = (MAGNET[i], MAGNET[i + 1]);
    a + ((b - a) * (pm % 10) + 5) / 10
}

#[rustfmt::skip]
static MAGNET: [u16; 101] = [
    0, 17, 33, 47, 60, 72, 83, 93, 103, 112, 120, 128, 136, 143, 150, 156,
    162, 168, 174, 179, 184, 189, 194, 198, 203, 207, 211, 215, 219, 223, 226, 230,
    233, 236, 239, 242, 245, 248, 251, 254, 257, 259, 262, 264, 267, 269, 271, 274,
    276, 278, 280, 282, 284, 286, 288, 290, 292, 294, 296, 297, 299, 301, 302, 304,
    306, 307, 309, 310, 312, 313, 315, 316, 318, 319, 320, 322, 323, 324, 326, 327,
    328, 329, 331, 332, 333, 334, 335, 337, 338, 339, 340, 341, 342, 343, 344, 345,
    346, 347, 348, 349, 350,
];
