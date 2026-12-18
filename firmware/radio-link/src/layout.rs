//! The nRF52840 flash map of both radio firmwares (keyboard module, dongle).
//!
//! Shared by the bootloader, the two apps and
//! their linker scripts (`radio-fw/*/memory.x`, checked against these numbers by the tests below).
//!
//! ```text
//! 0x00000 +-----------------+
//!         | bootloader      | 24 KB   embassy-boot (3.8 KB; 12.5 KB with USB DFU in the dongle's build); vectors at 0
//! 0x06000 +-----------------+
//!         | state           |  4 KB   embassy-boot swap progress and magic
//! 0x07000 +-----------------+
//!         | active          | 492 KB  the running app (vectors at 0x07000, VTOR set by the bootloader)
//! 0x82000 +-----------------+
//!         | dfu             | 496 KB  staging: the new image, then the swap area (active + one page)
//! 0xFE000 +-----------------+
//!         | settings        |  8 KB   two pages (`lykboard_nrf::store`), unchanged by the bootloader
//! 0x100000
//! ```

/// 1 MB.
pub const FLASH_LEN: u32 = 0x0010_0000;
/// The erase unit of the nRF52840's flash.
pub const PAGE: u32 = 0x1000;

pub const BOOT_START: u32 = 0x0000_0000;
pub const BOOT_LEN: u32 = 0x0000_6000;
pub const STATE_START: u32 = BOOT_START + BOOT_LEN;
pub const STATE_LEN: u32 = PAGE;
pub const ACTIVE_START: u32 = STATE_START + STATE_LEN;
pub const ACTIVE_LEN: u32 = 0x0007_B000;
pub const DFU_START: u32 = ACTIVE_START + ACTIVE_LEN;
/// The swap algorithm needs one page more than `ACTIVE_LEN`.
pub const DFU_LEN: u32 = ACTIVE_LEN + PAGE;
pub const SETTINGS_START: u32 = 0x000F_E000;
pub const SETTINGS_LEN: u32 = 2 * PAGE;

/// USB product id of the dongle's bootloader in DFU mode (the app is `usb_ids::PID_RECEIVER`, 0x0003).
pub const PID_RECEIVER_DFU: u16 = 0x0004;

/// The two settings pages (`lykboard_nrf::store::PAGES`).
pub const SETTINGS_PAGES: [u32; 2] = [SETTINGS_START, SETTINGS_START + PAGE];

/// Largest image (the firmware bytes, without the 64-byte signature) that fits the staging area.
pub const MAX_IMAGE: u32 = ACTIVE_LEN;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_are_contiguous_page_aligned_and_end_at_the_settings() {
        let regions = [
            (BOOT_START, BOOT_LEN),
            (STATE_START, STATE_LEN),
            (ACTIVE_START, ACTIVE_LEN),
            (DFU_START, DFU_LEN),
        ];
        let mut at = 0;
        for (start, len) in regions {
            assert_eq!(start, at);
            assert_eq!(start % PAGE, 0);
            assert_eq!(len % PAGE, 0);
            at = start + len;
        }
        assert_eq!(at, SETTINGS_START, "dfu ends where the settings begin");
        assert_eq!(SETTINGS_START + SETTINGS_LEN, FLASH_LEN);
    }

    #[test]
    fn embassy_boot_constraints() {
        // assert_partitions in embassy-boot: dfu at least one page bigger than active, state big enough for the swap
        // progress (4-byte words: 2 + 4 per active page)
        const { assert!(DFU_LEN - ACTIVE_LEN >= PAGE) };
        const { assert!(2 + 4 * (ACTIVE_LEN / PAGE) <= STATE_LEN / 4) };
    }

    #[test]
    fn the_images_fit() {
        // sizes from BUILD-STATUS.md (release builds, 2026-12-18): keyboard 197 KB, dongle 36 KB
        const { assert!(197 * 1024 < MAX_IMAGE) };
        const { assert!(MAX_IMAGE.is_multiple_of(4)) };
    }

    /// `ORIGIN`/`LENGTH` (hex) of one region of a memory.x.
    fn region(file: &str, name: &str) -> (u32, u32) {
        let line = file
            .lines()
            .find(|l| l.trim_start().starts_with(name) && l.contains("ORIGIN"))
            .unwrap_or_else(|| panic!("no {name} in memory.x"));
        let num = |key: &str| {
            let rest = line
                .split(key)
                .nth(1)
                .unwrap()
                .trim_start_matches([' ', '=']);
            let tok: String = rest
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .collect();
            u32::from_str_radix(tok.trim_start_matches("0x"), 16).unwrap()
        };
        (num("ORIGIN"), num("LENGTH"))
    }

    /// `symbol = 0x...;` of a memory.x.
    fn symbol(file: &str, name: &str) -> u32 {
        let line = file
            .lines()
            .find(|l| l.trim_start().starts_with(name) && l.contains('='))
            .unwrap_or_else(|| panic!("no {name} in memory.x"));
        let v = line
            .split('=')
            .nth(1)
            .unwrap()
            .trim()
            .trim_end_matches(';')
            .trim();
        u32::from_str_radix(v.trim_start_matches("0x"), 16).unwrap()
    }

    const BOOTLOADER: &str = include_str!("../../radio-fw/bootloader/memory.x");
    const KEYBOARD: &str = include_str!("../../radio-fw/keyboard/memory.x");
    const RECEIVER: &str = include_str!("../../radio-fw/receiver/memory.x");

    #[test]
    fn every_memory_x_matches_the_layout() {
        assert_eq!(region(BOOTLOADER, "FLASH"), (BOOT_START, BOOT_LEN));
        for app in [KEYBOARD, RECEIVER] {
            assert_eq!(region(app, "FLASH"), (ACTIVE_START, ACTIVE_LEN));
        }
        for file in [BOOTLOADER, KEYBOARD, RECEIVER] {
            assert_eq!(region(file, "RAM"), (0x2000_0000, 256 * 1024));
            // the symbols embassy-boot's from_linkerfile reads
            assert_eq!(symbol(file, "__bootloader_state_start"), STATE_START);
            assert_eq!(
                symbol(file, "__bootloader_state_end"),
                STATE_START + STATE_LEN
            );
            assert_eq!(symbol(file, "__bootloader_active_start"), ACTIVE_START);
            assert_eq!(
                symbol(file, "__bootloader_active_end"),
                ACTIVE_START + ACTIVE_LEN
            );
            assert_eq!(symbol(file, "__bootloader_dfu_start"), DFU_START);
            assert_eq!(symbol(file, "__bootloader_dfu_end"), DFU_START + DFU_LEN);
        }
    }

    #[test]
    fn settings_pages_stay_where_the_store_expects_them() {
        // lykboard_nrf::store::PAGES (radio-fw/nrf/src/store.rs) is outside this crate: read the file
        let store = include_str!("../../radio-fw/nrf/src/store.rs");
        assert!(
            store.contains("lykboard_radio_link::layout::SETTINGS_PAGES")
                || store.contains("radio_link::layout::SETTINGS_PAGES")
        );
        assert_eq!(SETTINGS_PAGES, [0x000F_E000, 0x000F_F000]);
    }
}
