//! Which app slot an image update writes and how it is made the next boot: the choice is made once, from the slot
//! that is running, and the same slot is both written and activated.
//!
//! `esp_bootloader_esp_idf::OtaUpdater::activate_next_partition` (0.6) chooses *its own* next slot from the OTA data,
//! and with blank OTA data (what a board flashed over USB or the ROM loader has) that choice is the slot that is
//! already running: the image was written to the other one, "activated", and the old one booted again. So the brain
//! writes [`target`] and selects exactly that slot with `set_current_app_partition`, after [`activation`] has pinned
//! blank OTA data to a defined starting point; [`model::OtaData`] is the crate's selection arithmetic, which the
//! tests run the plan against, and the brain reads the selection back before it says the update is live.

/// The app slot an update writes: the one not running (`booted` 0 or 1).
pub const fn target(booted: u8) -> u8 {
    booted ^ 1
}

/// What the OTA data selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selected {
    /// Blank (both entries erased): the bootloader runs the factory app, else the first OTA slot.
    Blank,
    /// OTA slot 0 or 1.
    Slot(u8),
}

/// The slots to select, in order, so that `target` boots next: at most two `set_current_app_partition` calls.
/// Blank OTA data is first pinned to slot 0 (what boots from blank data), so the crate's sequence arithmetic starts
/// from a real selection (from blank to slot 1 directly it would write sequence number 0).
pub const fn activation(selected: Selected, target: u8) -> ([u8; 2], usize) {
    match selected {
        Selected::Blank if target == 0 => ([0, 0], 1),
        Selected::Blank => ([0, target], 2),
        Selected::Slot(s) if s == target => ([0, 0], 0),
        Selected::Slot(_) => ([target, 0], 1),
    }
}

/// The crate's arithmetic and the bootloader's, for the host tests.
pub mod model {
    use super::Selected;

    const UNINIT: u32 = 0xFFFF_FFFF;

    /// The two OTA select entries' sequence numbers, two OTA app slots.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct OtaData {
        seq: [u32; 2],
    }

    impl OtaData {
        pub const fn blank() -> Self {
            Self { seq: [UNINIT; 2] }
        }

        /// What the bootloader boots (esp-bootloader-esp-idf `Ota::current_app_partition`, release arithmetic).
        pub const fn selected(&self) -> Selected {
            let [s0, s1] = self.seq;
            let seq = if s0 == UNINIT && s1 == UNINIT {
                return Selected::Blank;
            } else if s0 == UNINIT {
                s1
            } else if s1 == UNINIT || s0 > s1 {
                s0
            } else {
                s1
            };
            Selected::Slot((seq.wrapping_sub(1) % 2) as u8)
        }

        /// `Ota::set_current_app_partition(Ota<app>)`.
        pub fn set(&mut self, app: u8) {
            let current = self.selected();
            if current == Selected::Slot(app) {
                return;
            }
            let (app, count) = (u32::from(app), 2u32);
            let inc = match current {
                Selected::Blank => (app + 1 + count) % count,
                Selected::Slot(c) => (app + count - u32::from(c)) % count,
            };
            let [s0, s1] = self.seq;
            // The entry to write: the one after the current one
            let write = match (s0 == UNINIT, s1 == UNINIT) {
                (true, _) => 0,
                (false, true) => 1,
                (false, false) => usize::from(s0 > s1),
            };
            let new_seq = match (s0 == UNINIT, s1 == UNINIT) {
                (true, true) => inc,
                (true, false) => s1.wrapping_add(inc),
                (false, true) => s0.wrapping_add(inc),
                (false, false) => s0.max(s1).wrapping_add(inc),
            };
            self.seq[write] = new_seq;
        }

        /// `OtaUpdater::next_ota_part` (0.6): the slot `activate_next_partition` selects while `booted` runs. From a
        /// factory selection (blank data) its next is slot 0; when that is the running slot it tries the slot after
        /// `current + 1` with `(current.ota_app_number() + 2) % 2`, and a factory's number is `0 - 0x10`: 0xF0 in a
        /// release build (a panic in a debug one), which makes slot 0 again.
        pub const fn next_by_crate(&self, booted: u8) -> u8 {
            let (current, next): (u8, u8) = match self.selected() {
                Selected::Blank => (0xF0, 0),
                Selected::Slot(s) => (s, (s + 1) % 2),
            };
            if next == booted {
                current.wrapping_add(2) % 2
            } else {
                next
            }
        }
    }
}
