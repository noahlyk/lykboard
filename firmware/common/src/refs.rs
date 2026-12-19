//! The measured reference frame of one key.
//!
//! What the engines read to decide what is "moving at all", "holding", "let go" and "arrived", so that those words mean
//! the same in the stroke engine (`steno_hands::depthstroke`) and the knobs (`knob`).
//!
//! Everything here comes from `calib calibrate` (rest and bottom readings, the rest noise with all fingers off, the
//! held-down noise while a finger leans on the key) and from the spring-return speed it times in the press phase
//! (`KnobSettings::speeds`). Depths and noise are in thousandths of the key's own travel (0 = rest, 1000 = bottomed
//! out), speeds in thousandths of travel per millisecond. Nothing is learned while running and nothing is a taste
//! setting: a missing measurement falls back to a stated default and the key is flagged (`calib status`,
//! `calib stroke get`).

use crate::calib::{CLIP_MARGIN, HELD_NOISY_PM, KeyCal, KeyCalibration, NOISY_REST_P2P};
use crate::keytable::NUM_KEYS;
use crate::settings::{KNOB_SPRING_SPEED, TRAVEL_FULL};

/// Held-down noise assumed, as a multiple of the rest noise, for a key never leant on.
///
/// For a key whose held-down noise was never measured (a page from before it, or no lean seen). GUESS: a finger leaning on the key wobbles more than the empty rest does; how
/// much is exactly what the lean step measures.
pub const HELD_FROM_REST: u16 = 4;

/// The spring-return speed in use for `measured` (0: not measured): the knob's default.
pub const fn spring_or_default(measured: u8) -> u8 {
    if measured == 0 {
        KNOB_SPRING_SPEED
    } else {
        measured
    }
}

pub mod flag {
    /// The key has a calibration (rest, bottom, noise).
    pub const CALIBRATED: u8 = 1 << 0;
    /// Spring speed never measured: the default is in use. GUESS.
    pub const SPRING_DEFAULT: u8 = 1 << 1;
    /// Held-down noise never measured: a multiple of the rest noise is in use. GUESS.
    pub const HELD_GUESSED: u8 = 1 << 2;
    /// Rest noise above `NOISY_REST_P2P` LSB.
    pub const REST_NOISY: u8 = 1 << 3;
    /// Held-down noise above `HELD_NOISY_PM` of the travel.
    pub const HELD_LARGE: u8 = 1 << 4;
    /// The bottom-out reading is at the ADC rail: depth near the bottom is flattened.
    pub const CLIPPING: u8 = 1 << 5;
}

/// One key's reference values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyRefs {
    /// Rest noise, peak to peak, thousandths of travel (0: none measured).
    pub noise: u16,
    /// Held-down noise, peak to peak, thousandths of travel (0: not measured).
    pub held: u16,
    /// Spring-return speed, thousandths of travel per ms (0: not measured).
    pub spring: u8,
    pub flags: u8,
}

impl KeyRefs {
    /// A key with no calibration: no noise known, default spring.
    pub const DEFAULT: Self = Self {
        noise: 0,
        held: 0,
        spring: 0,
        flags: flag::SPRING_DEFAULT | flag::HELD_GUESSED,
    };

    /// From a calibration entry's numbers (LSB) and the measured spring speed (0: none).
    pub fn from_parts(rest: u16, bottom: u16, noise: u16, noise_bottom: u16, spring: u8) -> Self {
        let span = u32::from(rest.abs_diff(bottom));
        let pm = |lsb: u16| -> u16 {
            if span == 0 {
                0
            } else {
                (u32::from(lsb) * u32::from(TRAVEL_FULL))
                    .div_ceil(span)
                    .min(u32::from(TRAVEL_FULL)) as u16
            }
        };
        let mut flags = flag::CALIBRATED;
        if spring == 0 {
            flags |= flag::SPRING_DEFAULT;
        }
        if noise_bottom == 0 {
            flags |= flag::HELD_GUESSED;
        }
        if noise > NOISY_REST_P2P {
            flags |= flag::REST_NOISY;
        }
        if span != 0 && u32::from(noise_bottom) * 1000 > span * HELD_NOISY_PM {
            flags |= flag::HELD_LARGE;
        }
        let clip_margin = if bottom >= rest {
            crate::calib::ADC_MAX.saturating_sub(bottom)
        } else {
            bottom
        };
        if clip_margin <= CLIP_MARGIN {
            flags |= flag::CLIPPING;
        }
        Self {
            noise: pm(noise),
            held: pm(noise_bottom),
            spring,
            flags,
        }
    }

    /// From the calibration in use.
    pub fn of(cal: &KeyCalibration, spring: u8) -> Self {
        match cal {
            KeyCalibration::Calibrated(c) => Self::from_cal(c, spring),
            _ => Self {
                spring,
                flags: if spring == 0 { flag::SPRING_DEFAULT } else { 0 } | flag::HELD_GUESSED,
                ..Self::DEFAULT
            },
        }
    }

    pub fn from_cal(c: &KeyCal, spring: u8) -> Self {
        Self::from_parts(c.rest, c.bottom, c.noise, c.noise_bottom, spring)
    }

    /// Spring speed in use (thousandths of travel per ms).
    pub const fn spring_speed(&self) -> u8 {
        spring_or_default(self.spring)
    }

    /// Held-down noise in use: the measured one, else `HELD_FROM_REST` times the rest noise.
    pub const fn held_in_use(&self) -> u16 {
        if self.held != 0 {
            self.held
        } else {
            self.noise.saturating_mul(HELD_FROM_REST)
        }
    }

    /// A change smaller than this near the top of the travel is the empty key's noise: twice its peak-to-peak (the
    /// extremes of the noise are not all in the measurement) and one unit for rounding.
    pub const fn rest_guard(&self) -> u16 {
        self.noise.saturating_mul(2).saturating_add(2)
    }

    /// The same for a key a finger leans on.
    pub const fn held_guard(&self) -> u16 {
        self.held_in_use().saturating_mul(2).saturating_add(2)
    }
}

/// A whole keyboard's references.
pub type Refs = [KeyRefs; NUM_KEYS];

/// Every key uncalibrated.
pub const DEFAULT_REFS: Refs = [KeyRefs::DEFAULT; NUM_KEYS];

/// What is wrong with a key's references, for `calib status` and `calib stroke get`: empty when nothing.
pub fn problems(r: &KeyRefs) -> [Option<&'static str>; 6] {
    [
        (r.flags & flag::CALIBRATED == 0).then_some("not calibrated"),
        (r.flags & flag::SPRING_DEFAULT != 0)
            .then_some("spring speed not measured (default in use)"),
        (r.flags & flag::HELD_GUESSED != 0)
            .then_some("held-down noise not measured (a multiple of the rest noise in use)"),
        (r.flags & flag::REST_NOISY != 0).then_some("rest noise high"),
        (r.flags & flag::HELD_LARGE != 0)
            .then_some("held-down noise is over a tenth of the travel"),
        (r.flags & flag::CLIPPING != 0).then_some("bottom-out reading at the ADC rail (clipping)"),
    ]
}
