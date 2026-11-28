//! Board settings, fixed at build time (the layout page: "Actuation depth, rapid trigger, polling rate ... are fixed
//! in the firmware at build time. No keys for them."). Change them here and reflash.
//!
//! Travel is in thousandths of the calibrated travel (0 = rest, 1000 = bottom-out), not millimetres: the true
//! travel of the Gateron Low Profile Magnetic Jade and the sensor's linearity over it are not measured yet, so a
//! millimetre scale would be invented precision. Every number below is a starting point to tune on the bench.

use crate::rt::RtConfig;

/// Full calibrated travel in `distance` units.
pub const TRAVEL_FULL: u16 = 1000;

/// Rapid trigger and actuation settings.
pub const RT: RtConfig = RtConfig {
    actuation: 400,
    release_hysteresis: 50,
    rapid_trigger: true,
    rt_press_sensitivity: 60,
    rt_release_sensitivity: 60,
    continuous: false,
    top_deadzone: 40,
    bottom_deadzone: 40,
};

/// Exponential moving average shift (alpha = 1 / 2^shift) applied to every raw sample.
///
/// The RC filter on the board
/// (2.2 k x 22 nF, tau about 48 us) already does most of the smoothing; 1 keeps the added lag at about one scan.
pub const FILTER_SHIFT: u8 = 1;

/// Crosstalk correction factor between neighbouring mux channels in Q16 (0 = off). BUILD-REPORT section 2 estimates
/// 0.20-0.27 %; measure it on the grounded spare channels before turning it on.
pub const CROSSTALK_K_Q16: u32 = 0;

/// Samples averaged per key during the "rest" phase of calibration (8000 = 1 s at 8 kHz).
pub const CAL_REST_SAMPLES: u32 = 8000;

/// Scans averaged at power-up to find the rest level of uncalibrated keys (keys must not be pressed during boot).
pub const BOOT_REST_SAMPLES: u32 = 256;
