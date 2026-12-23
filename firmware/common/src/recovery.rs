//! Recovery combo: both keys held at plug-in reset every profile and keymap to its default, and save that.
//!
//! A keymap that locks the user out (no way to type, a layer with no way back) can always be undone without a host
//! tool. Calibration is kept.
//!
//! The keys are the two outer corners of the number row, `` ` `` (R2C1) and `=` (R2C13): far apart, so they are
//! not pressed by accident, and neither is R1C1, which at plug-in sends the board to the DFU bootloader
//! (`bootkey`). "Held" uses the bootloader key's rule (`bootkey::key_held`): past half the calibrated travel; an
//! uncalibrated key never counts (its rest level is unknown). The app reads them during its power-up rest samples and needs
//! them held in most of those samples.

use crate::bootkey::key_held;
use crate::keytable::key_index;

pub const COMBO_IDS: [&str; 2] = ["R2C1", "R2C13"];

const fn idx(id: &str) -> usize {
    match key_index(id) {
        Some(i) => i,
        None => panic!("recovery combo names a key that is not in pcb/layout.json"),
    }
}

/// Key indices of the combo.
pub const COMBO: [usize; 2] = [idx(COMBO_IDS[0]), idx(COMBO_IDS[1])];

/// Counts samples in which the whole combo is held.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Detector {
    held: u32,
    samples: u32,
}

impl Detector {
    pub const fn new() -> Self {
        Self {
            held: 0,
            samples: 0,
        }
    }

    /// One power-up sample: the raw reading of every key and the calibration page bytes.
    pub fn sample(&mut self, raw: &[u16], cal_page: &[u8]) {
        self.samples += 1;
        if COMBO
            .iter()
            .all(|&k| raw.get(k).is_some_and(|&r| key_held(r, cal_page, k)))
        {
            self.held += 1;
        }
    }

    /// The combo was held in at least 3/4 of the samples (and there were some).
    pub const fn requested(&self) -> bool {
        self.samples > 0 && self.held * 4 >= self.samples * 3
    }
}

const _: () = assert!(
    COMBO[0] != crate::keytable::BOOT_KEY && COMBO[1] != crate::keytable::BOOT_KEY,
    "R1C1 at plug-in is the bootloader key"
);
