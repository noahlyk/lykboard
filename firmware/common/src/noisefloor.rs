//! Per-key noise floor for wireless mode.
//!
//! The calibration page stores each key's rest noise (peak to peak, ADC counts, `KeyCal::noise`). With the radio
//! running that noise is larger (`docs/wireless-noise-study.md`, mitigation 6), so in wireless mode every key's
//! thresholds are raised to what its own noise needs. Nothing is lowered, and a key whose profile thresholds are
//! already above the floor is not touched, so a quiet board changes nothing.
//!
//! With `n` the key's rest noise p2p converted to travel units (`n = ceil(noise x TRAVEL_FULL / span)`):
//!
//! | threshold | at least | why |
//! |---|---|---|
//! | top dead zone (raw travel) | `DEADZONE_MULT` x n (2 x) | rest noise must stay inside it |
//! | rapid trigger press / release sensitivity | `SENSITIVITY_MULT` x n (3 x) | a held key's noise must not edge |
//! | release hysteresis | 2 x n | no chatter at the actuation point |
//! | actuation | 6 x n | a noise burst alone must not reach it |
//!
//! Sensitivity, hysteresis and actuation apply after the dead zones are stretched out (`RtConfig::scale`), so their
//! floors are `n` times the stretch factor. Every floor is capped (`MAX_*`) so that a faulty, very noisy key cannot
//! swallow its whole travel; the key is then as good as the cap allows and `NoiseFloor::capped` says so. If the
//! raised configuration would not validate, the profile's own is used.
//!
//! The floor costs nothing per scan: it is applied when the engine compiles a profile (`Engine::set_noise_floor`).
//! Wired, it is not set and the engine is exactly what it was.

use crate::calib::{Calibration, KeyCal, KeyCalibration};
use crate::keytable::NUM_KEYS;
use crate::rt::RtConfig;
use crate::settings::TRAVEL_FULL;

/// Top dead zone is at least this many times the rest noise (p2p).
pub const DEADZONE_MULT: u32 = 2;
/// Rapid trigger sensitivity is at least this many times the rest noise.
pub const SENSITIVITY_MULT: u32 = 3;
pub const HYSTERESIS_MULT: u32 = 2;
pub const ACTUATION_MULT: u32 = 6;
/// Caps in travel units (thousandths): 15 % dead zone, 25 % sensitivity and hysteresis, 60 % actuation.
pub const MAX_DEADZONE: u32 = 150;
pub const MAX_SENSITIVITY: u32 = 250;
pub const MAX_ACTUATION: u32 = 600;

/// A calibration's rest and held-down noise in travel units, rounded up (0: not measured).
pub fn noise_pm(c: &KeyCal) -> (u16, u16) {
    let span = u32::from(c.span()).max(1);
    let pm = |lsb: u16| {
        let n = (u32::from(lsb) * u32::from(TRAVEL_FULL)).div_ceil(span);
        n.min(u32::from(TRAVEL_FULL)) as u16
    };
    (pm(c.noise), pm(c.noise_bottom))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoiseFloor {
    /// Rest noise p2p of each key in travel units (0: unknown or none).
    travel: [u16; NUM_KEYS],
    /// Held-down noise p2p of each key in travel units (0: not measured).
    held: [u16; NUM_KEYS],
    /// These are the noises the keys meet now, so a marked game key may be tuned to them (`gametune`).
    tuning: bool,
}

impl NoiseFloor {
    /// From the calibration in use. Keys without a calibration (fallback, disabled) have no floor.
    pub fn from_calibration(cal: &Calibration) -> Self {
        let mut travel = [0u16; NUM_KEYS];
        let mut held = [0u16; NUM_KEYS];
        for (i, k) in cal.keys.iter().enumerate() {
            if let KeyCalibration::Calibrated(c) = k {
                (travel[i], held[i]) = noise_pm(c);
            }
        }
        Self {
            travel,
            held,
            tuning: true,
        }
    }

    /// The thresholds are raised by the same rest noises.
    pub fn same_floor(&self, other: &Self) -> bool {
        self.travel == other.travel
    }

    /// `on` false: no key is tuned from these figures (the radio runs and they were measured without it).
    #[must_use]
    pub const fn with_tuning(mut self, on: bool) -> Self {
        self.tuning = on;
        self
    }

    /// `cfg` (this key's configuration in force) tuned to its noise, when these figures allow it.
    pub fn tuned(&self, key: usize, cfg: RtConfig) -> RtConfig {
        if !self.tuning {
            return cfg;
        }
        let held = self.held.get(key).copied().unwrap_or(0);
        crate::gametune::tune(self.travel_noise(key), held, &cfg).0
    }

    /// The rest noise of a key in travel units.
    pub fn travel_noise(&self, key: usize) -> u16 {
        self.travel.get(key).copied().unwrap_or(0)
    }

    /// Whether the noise of this key asks for more than the caps allow.
    pub fn capped(&self, key: usize) -> bool {
        let n = u32::from(self.travel_noise(key));
        DEADZONE_MULT * n > MAX_DEADZONE || ACTUATION_MULT * n > MAX_ACTUATION
    }

    /// `cfg` with this key's thresholds raised to its floor. A key with no noise gets `cfg` back unchanged.
    pub fn apply(&self, key: usize, cfg: RtConfig) -> RtConfig {
        Self::raise(self.travel_noise(key), cfg)
    }

    /// `apply` for a key with rest noise `noise` (travel units).
    pub fn raise(noise: u16, cfg: RtConfig) -> RtConfig {
        let n = u32::from(noise);
        if n == 0 {
            return cfg;
        }
        let full = u32::from(TRAVEL_FULL);
        let top = u32::from(cfg.top_deadzone).max((DEADZONE_MULT * n).min(MAX_DEADZONE));
        let bottom = u32::from(cfg.bottom_deadzone);
        if top + bottom >= full {
            return cfg;
        }
        // thresholds after the dead zones are stretched: `n` times full / usable, rounded up
        let usable = full - top - bottom;
        let stretched = |mult: u32, cap: u32| (mult * n * full).div_ceil(usable).min(cap);
        let sens = stretched(SENSITIVITY_MULT, MAX_SENSITIVITY);
        let hyst = stretched(HYSTERESIS_MULT, MAX_SENSITIVITY);
        let mut actuation = u32::from(cfg.actuation).max(stretched(ACTUATION_MULT, MAX_ACTUATION));
        let hyst = u32::from(cfg.release_hysteresis).max(hyst);
        // the release point must stay above the top dead zone
        actuation = actuation.max(top + hyst + 1);
        let raised = RtConfig {
            actuation: actuation as u16,
            release_hysteresis: hyst as u16,
            rt_press_sensitivity: cfg.rt_press_sensitivity.max(sens as u16),
            rt_release_sensitivity: cfg.rt_release_sensitivity.max(sens as u16),
            top_deadzone: top as u16,
            ..cfg
        };
        if raised.validate().is_ok() {
            raised
        } else {
            cfg
        }
    }
}
