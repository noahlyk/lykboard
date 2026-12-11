//! The settings record (`radio_link::settings`) in the last two flash pages, one copy in each: written one after the
//! other, so a power cut in between leaves a whole copy.

use radio_link::settings::{LEN, Settings};

pub const PAGE: u32 = 4096;
/// The two pages, left out of `memory.x`'s FLASH.
pub const PAGES: [u32; 2] = [0x000F_E000, 0x000F_F000];

/// The stored settings; defaults when neither copy is good.
pub fn load() -> Settings {
    for at in PAGES {
        let mut b = [0u8; LEN];
        for (i, b) in b.iter_mut().enumerate() {
            // SAFETY: inside the 1 MB flash, which is memory mapped.
            *b = unsafe { core::ptr::read_volatile((at + i as u32) as *const u8) };
        }
        let s = Settings::deserialize(&b);
        if s != Settings::default() {
            return s;
        }
    }
    Settings::default()
}
