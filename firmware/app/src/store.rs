//! Calibration page storage in its own flash sector (sector 3, see steno_common::flash_layout).
//!
//! The DFU bootloader never writes this sector, so reflashing the app keeps the calibration. Erasing a 16 KB
//! sector stalls the CPU (single-bank F7, code runs from the same flash) for a few hundred ms; it only happens on
//! `calib calibrate` / `calib reset`.

use embassy_stm32::flash::{Blocking, Flash};
use steno_common::calib::{CalPage, PAGE_BYTES};
use steno_common::flash_layout::{CALIBRATION, FLASH_BASE};

const OFFSET: u32 = CALIBRATION.start - FLASH_BASE;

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
}
