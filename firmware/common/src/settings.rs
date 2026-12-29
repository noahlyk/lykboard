//! Board settings, fixed at build time (the layout page: "Actuation depth, rapid trigger, polling rate ... are fixed
//! in the firmware at build time. No keys for them."). Change them here and reflash.
//!
//! Travel is in thousandths of the calibrated travel (0 = rest, 1000 = bottom-out), not millimetres: the true
//! travel of the Gateron Low Profile Magnetic Jade and the sensor's linearity over it are not measured yet, so a
//! millimetre scale would be invented precision. Every number below is a starting point to tune on the bench.

use crate::rt::RtConfig;

/// Full calibrated travel in `distance` units.
pub const TRAVEL_FULL: u16 = 1000;

/// The switch's total travel in hundredths of a millimetre.
///
/// Gateron Low Profile Magnetic Jade, 3.5 +/-0.2 mm (the manufacturer's drawing, `docs/research-hardware-gates.md`). Depth 1000 (each key's calibrated or learned bottom)
/// is taken as this. The field-versus-travel curve is not published, so the mapping is linear: 1 thousandth =
/// 0.0035 mm. Host tools show and take millimetres through `travel_mm100` / `travel_from_mm100`; the board, its
/// pages and the wire keep thousandths.
pub const TRAVEL_MM100: u16 = 350;

/// Thousandths of travel to hundredths of a millimetre (rounded).
pub const fn travel_mm100(pm: u16) -> u16 {
    ((pm as u32 * TRAVEL_MM100 as u32 + TRAVEL_FULL as u32 / 2) / TRAVEL_FULL as u32) as u16
}

/// Hundredths of a millimetre to thousandths of travel (rounded, at most `TRAVEL_FULL` for anything up to the full
/// travel; more saturates at what fits).
pub const fn travel_from_mm100(mm100: u16) -> u16 {
    let v = (mm100 as u32 * TRAVEL_FULL as u32 + TRAVEL_MM100 as u32 / 2) / TRAVEL_MM100 as u32;
    if v > u16::MAX as u32 {
        u16::MAX
    } else {
        v as u16
    }
}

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

/// Crosstalk correction factor between neighbouring mux channels in Q16 (0 = off). pcb/README.md 5.2 estimates
/// 0.20-0.27 %; measure it on the grounded spare channels before turning it on.
pub const CROSSTALK_K_Q16: u32 = 0;

/// Samples averaged per key during the "rest" phase of calibration (8000 = 1 s at 8 kHz).
pub const CAL_REST_SAMPLES: u32 = 8000;

/// Scans averaged at power-up to find the rest level of uncalibrated keys (keys must not be pressed during boot).
pub const BOOT_REST_SAMPLES: u32 = 256;

/// Rest tracking (`frontend`): follow the slow drift of a key's rest level with temperature. Off = the calibration
/// page's rest level is used unchanged.
pub const DRIFT_TRACKING: bool = true;
/// Rest tracking time constant in visits (2^shift; a key is visited every 9.5 ms) while the reading is near rest.
/// 9 = about 5 s. UNVERIFIED: tune against the measured warm-up drift.
pub const DRIFT_SLOW_SHIFT: u8 = 9;
/// The same when the reading is above rest, where no key can be (the rest level is wrong): 4 = about 0.15 s.
pub const DRIFT_FAST_SHIFT: u8 = 4;

/// Scans per second (one per USB microframe).
pub const SCAN_HZ: u32 = 8000;

/// Mouse keys (`mouse`): pointer speed in counts per second at the shallowest and at the deepest press.
///
/// `MOUSE_SPEED_START` is the scaled depth where the speed starts to grow. Between them the speed follows the square of the depth, so a light
/// press is fine control and bottoming out crosses the screen.
pub const MOUSE_MIN_SPEED: u32 = 40;
pub const MOUSE_MAX_SPEED: u32 = 2400;
pub const MOUSE_SPEED_START: u16 = 300;
/// Wheel speed in notches per second, shallow and deep.
pub const MOUSE_WHEEL_MIN: u32 = 3;
pub const MOUSE_WHEEL_MAX: u32 = 40;

/// Analog knobs (`knob`, which states the rules): the default curve and every other number.
///
/// All are starting points, UNVERIFIED on hardware. Depths are scaled travel (1000 = bottom-out), times milliseconds.
///
/// Repeat rate: zero down to `KNOB_ZERO_DEPTH`, then the square of the way to `KNOB_FULL_DEPTH`, where it is
/// `KNOB_MAX_RATE` steps per second.
pub const KNOB_ZERO_DEPTH: u16 = 500;
pub const KNOB_FULL_DEPTH: u16 = 900;
pub const KNOB_MAX_RATE: u16 = 15;
/// A due repeat step is sent this much later (per pair, `Tune::hold`), so that a release can still cancel it.
pub const KNOB_HOLD_MS: u8 = 3;
/// A key this far above where it was within `KNOB_SPEED_MS` when a held step would go out is looked at a little
/// longer. Above the sensor noise.
pub const KNOB_HOLD_FALL: u16 = 10;
/// Opposing keys of a pair, velocity weighting (`knob`, "Velocity"): the extra weight of a key moving down at its
/// spring speed, in percent, while the other key of the pair is in its repeat zone too.
pub const KNOB_SOCD_GAIN: u16 = 100;
/// ... and how long that extra weight takes to fade to nothing.
pub const KNOB_SOCD_DECAY_MS: u16 = 150;
/// A repeat spins up from 0 to its rate over this long after the key enters the repeat zone (linear by default): a
/// tap is one step.
pub const KNOB_ONSET_MS: u16 = 400;
/// Each step holds its usage down this long, then up at least this long, so the host sees both: 125 steps a second at
/// most. Both reports are polled every millisecond or faster.
pub const KNOB_PULSE_MS: u32 = 4;
/// A rising key's speed is read over this long (short: the delay before letting go is seen).
pub const KNOB_SPEED_MS: usize = 2;
/// Spring-return speed assumed for a key not measured by `calib`, in units of travel per ms (100: the whole travel in
/// 10 ms). A guess, on the slow side so that a release is seen.
pub const KNOB_SPRING_SPEED: u8 = 100;
/// A rising key counts as let go from this percentage of its spring-return speed.
pub const KNOB_KNEE_PERCENT: u8 = 70;
/// One extra step for a hard stab; 0 turns it off.
///
/// The travel from the shallowest depth in the `KNOB_STAB_BASE_MS` before the press to the deepest within
/// `KNOB_STAB_MS` after it, at least this (850: bottomed out in about 10 ms, far faster than a typing tap is expected
/// to be).
pub const KNOB_STAB_RISE: u16 = 850;
pub const KNOB_STAB_BASE_MS: usize = 4;
pub const KNOB_STAB_MS: u32 = 5;
