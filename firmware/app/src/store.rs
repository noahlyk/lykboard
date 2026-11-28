//! Flash storage: the calibration page (sector 3) and the profile page (sector 7), see
//! `steno_common::flash_layout`.
//!
//! The DFU bootloader never writes either sector, so reflashing the app keeps both. Erasing stalls the CPU
//! (single-bank F7, code runs from the same flash): a few hundred ms for the 16 KB calibration sector, up to about
//! 2 s for the 128 KB profile sector. The calibration only happens on `calibrate` / `reset`, the profile page only
//! on `SaveProfile`; nothing else writes flash.

use embassy_stm32::flash::{Blocking, Flash};
use steno_common::calib::{CalPage, PAGE_BYTES};
use steno_common::flash_layout::{CALIBRATION, FLASH_BASE, PROFILES};
use steno_common::profile::{PAGE_BYTES as PROFILE_PAGE_BYTES, ProfileSet};

const OFFSET: u32 = CALIBRATION.start - FLASH_BASE;
const PROFILE_OFFSET: u32 = PROFILES.start - FLASH_BASE;

#[derive(Debug, Clone, Copy)]
pub enum StoreError {
    Flash,
    /// Written, but reading it back did not give the same page.
    Verify,
}

pub struct Store {
    flash: Flash<'static, Blocking>,
}

impl Store {
    pub const fn new(flash: Flash<'static, Blocking>) -> Self {
        Self { flash }
    }

    pub fn read(&mut self, buf: &mut [u8; PAGE_BYTES]) {
        if self.flash.blocking_read(OFFSET, buf).is_err() {
            buf.fill(0xFF);
        }
    }

    pub fn erase(&mut self) -> Result<(), StoreError> {
        self.flash
            .blocking_erase(OFFSET, OFFSET + CALIBRATION.size())
            .map_err(|_| StoreError::Flash)
    }

    pub fn write(&mut self, page: &CalPage) -> Result<(), StoreError> {
        let bytes = page.serialize();
        self.erase()?;
        self.flash
            .blocking_write(OFFSET, &bytes)
            .map_err(|_| StoreError::Flash)?;
        let mut back = [0u8; PAGE_BYTES];
        self.read(&mut back);
        if back != bytes || CalPage::deserialize(&back).as_ref() != Ok(page) {
            return Err(StoreError::Verify);
        }
        Ok(())
    }

    pub fn read_profiles(&mut self, buf: &mut [u8; PROFILE_PAGE_BYTES]) {
        if self.flash.blocking_read(PROFILE_OFFSET, buf).is_err() {
            buf.fill(0xFF);
        }
    }

    /// Erases the profile sector and writes `set`, then reads it back and checks it parses to the same set.
    pub fn write_profiles(&mut self, set: &ProfileSet) -> Result<(), StoreError> {
        let bytes = set.serialize();
        self.flash
            .blocking_erase(PROFILE_OFFSET, PROFILE_OFFSET + PROFILES.size())
            .map_err(|_| StoreError::Flash)?;
        self.flash
            .blocking_write(PROFILE_OFFSET, &bytes)
            .map_err(|_| StoreError::Flash)?;
        let mut back = [0u8; PROFILE_PAGE_BYTES];
        self.read_profiles(&mut back);
        if back != bytes || ProfileSet::deserialize(&back).as_ref() != Ok(set) {
            return Err(StoreError::Verify);
        }
        Ok(())
    }
}
