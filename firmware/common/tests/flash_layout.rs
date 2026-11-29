//! Flash map, linker scripts and the bootloader's write guard.

// Same pedantic opt-outs as common/src/lib.rs.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::float_cmp,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::map_unwrap_or,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::redundant_closure_for_method_calls,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self
)]
mod util;

use steno_common::calib::PAGE_BYTES;
use steno_common::flash_layout::*;

/// (origin, length) of a MEMORY region in a memory.x.
fn region(memory_x: &str, name: &str) -> (u32, u32) {
    let line = memory_x
        .lines()
        .find(|l| l.trim_start().starts_with(name) && l.contains("ORIGIN"))
        .unwrap_or_else(|| panic!("no {name} region"));
    let num = |key: &str| {
        let v = line
            .split(key)
            .nth(1)
            .unwrap()
            .trim_start_matches([' ', '='])
            .split([',', ' '])
            .next()
            .unwrap();
        v.strip_prefix("0x").map_or_else(
            || v.parse().unwrap(),
            |h| u32::from_str_radix(h, 16).unwrap(),
        )
    };
    (num("ORIGIN"), num("LENGTH"))
}

#[test]
fn sectors_cover_512k_without_gaps() {
    let mut addr = FLASH_BASE;
    for (start, size) in SECTORS {
        assert_eq!(start, addr);
        addr += size;
    }
    assert_eq!(addr, FLASH_BASE + FLASH_SIZE);
}

#[test]
fn regions() {
    assert_eq!(BOOTLOADER.size(), 48 * 1024);
    assert_eq!(CALIBRATION.size(), 16 * 1024);
    assert_eq!(APP.size(), 320 * 1024);
    assert_eq!(PROFILES.size(), 128 * 1024);
    assert_eq!(sector_of(PROFILES.start), Some(7));
    assert_eq!(
        sector_of(PROFILES.end - 1),
        Some(7),
        "profiles are exactly one sector"
    );
    assert!(steno_common::profile::PAGE_BYTES as u32 <= PROFILES.size());
    assert_eq!(sector_of(APP.end - 1), Some(6));
    assert_eq!(sector_of(CALIBRATION.start), Some(3));
    assert_eq!(
        sector_of(CALIBRATION.end - 1),
        Some(3),
        "calibration is exactly one sector"
    );
    assert!(PAGE_BYTES as u32 <= CALIBRATION.size());
    assert_eq!(sector_of(APP.start), Some(4));
    assert_eq!(sector_of(0x0808_0000), None);
}

#[test]
fn app_linker_script_matches() {
    let x = util::read(util::firmware_file("app/memory.x"));
    assert_eq!(region(&x, "FLASH"), (APP.start, APP.size()));
    assert_eq!(
        region(&x, "RAM"),
        (RAM_START, BOOT_REQUEST_ADDR - RAM_START)
    );
}

#[test]
fn bootloader_linker_script_matches() {
    let x = util::read(util::firmware_file("bootloader/memory.x"));
    assert_eq!(region(&x, "FLASH"), (BOOTLOADER.start, BOOTLOADER.size()));
    assert_eq!(
        region(&x, "RAM"),
        (RAM_START, BOOT_REQUEST_ADDR - RAM_START)
    );
}

#[test]
fn dfu_can_never_touch_bootloader_or_calibration() {
    assert!(dfu_write_allowed(APP.start, 16));
    assert!(dfu_write_allowed(APP.start, APP.size()));
    assert!(dfu_write_allowed(APP.end - 16, 16));
    assert!(
        !dfu_write_allowed(APP.end - 16, 17),
        "past the end of flash"
    );
    assert!(!dfu_write_allowed(APP.start - 16, 16), "calibration sector");
    assert!(
        !dfu_write_allowed(APP.start - 1, 2),
        "straddles calibration and app"
    );
    assert!(
        !dfu_write_allowed(APP.end - 8, 16),
        "straddles app and profile page"
    );
    assert!(!dfu_write_allowed(PROFILES.start, 16), "profile sector");
    assert!(!dfu_write_allowed(PROFILES.end - 16, 16));
    assert!(!dfu_write_allowed(BOOTLOADER.start, 16));
    assert!(!dfu_write_allowed(CALIBRATION.start, 16));
    assert!(!dfu_write_allowed(APP.start, 0));
    assert!(!dfu_write_allowed(u32::MAX - 4, 16), "no overflow");
    for addr in (FLASH_BASE..APP.start).step_by(1024) {
        assert!(!dfu_write_allowed(addr, 1024));
    }
}

#[test]
fn vector_table_check() {
    assert!(app_vectors_valid(BOOT_REQUEST_ADDR, APP.start + 0x199));
    assert!(app_vectors_valid(RAM_START + 0x1000, APP.start + 0x401));
    assert!(!app_vectors_valid(0xFFFF_FFFF, 0xFFFF_FFFF), "erased flash");
    assert!(
        !app_vectors_valid(BOOT_REQUEST_ADDR + 4, APP.start + 0x199),
        "stack over the boot request word"
    );
    assert!(
        !app_vectors_valid(BOOT_REQUEST_ADDR, APP.start + 0x198),
        "not Thumb"
    );
    assert!(
        !app_vectors_valid(BOOT_REQUEST_ADDR, BOOTLOADER.start + 0x101),
        "reset vector in the bootloader"
    );
    assert!(
        !app_vectors_valid(RAM_START + 2, APP.start + 0x101),
        "misaligned stack"
    );
}

/// tools/flash.sh refuses images before they reach the bootloader; its limits must be the app region, so an image
/// can never be accepted that would run into the profile page (sector 7) or the calibration page.
#[test]
fn flash_script_limits_are_the_app_region() {
    let s = util::read(util::firmware_file("tools/flash.sh"));
    assert!(
        s.contains(&format!("rv < 0x{:08x}", APP.start)),
        "reset vector lower bound"
    );
    assert!(
        s.contains(&format!("rv >= 0x{:08x}", APP.end)),
        "reset vector upper bound"
    );
    assert!(
        s.contains(&format!("size <= {}", APP.size())),
        "image size limit"
    );
    assert!(!s.contains("448 KB") && !s.contains("0x08080000"));
    // and the app can never overlap the data pages
    assert!(!APP.overlaps(&PROFILES) && !APP.overlaps(&CALIBRATION));
}

/// The ADC DMA buffer must not sit in DTCM (0x2000_0000..0x2001_0000, CPU-only on the F7 as far as DMA1 goes and
/// unproven for DMA2): memory.x puts section `.dma` into SRAM1, and scan.rs puts the buffer in that section.
#[test]
fn dma_buffer_is_placed_in_sram1_not_dtcm() {
    const SRAM1_START: u32 = 0x2001_0000;
    let x = util::read(util::firmware_file("app/memory.x"));
    let (origin, len) = region(&x, "SRAM1");
    assert_eq!(origin, SRAM1_START);
    assert!(origin >= RAM_START + 64 * 1024, "SRAM1 starts above DTCM");
    assert!(
        origin + len <= BOOT_REQUEST_ADDR,
        "SRAM1 stays below the boot request word"
    );
    assert!(x.contains("*(.dma .dma.*)") && x.contains("} > SRAM1"));
    let s = util::read(util::firmware_file("app/src/scan.rs"));
    let at = s.find("static mut DMA_BUF").expect("DMA_BUF");
    assert!(
        s[..at]
            .trim_end()
            .ends_with("#[unsafe(link_section = \".dma\")]")
    );
}
