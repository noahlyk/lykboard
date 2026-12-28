//! Flash map of the STM32F723VE (512 KB, single bank) and how the firmware uses it.
//!
//! Sectors: 4 x 16 KB, 1 x 64 KB, 3 x 128 KB from 0x0800_0000 (AXIM interface). Source: the STM32F723VE memory
//! regions in stm32-metapac 21.0.0 (`BANK_1_REGION_1..3`: 64 KB with 16 KB erase size, 64 KB with 64 KB erase size,
//! 384 KB with 128 KB erase size, write size 16), which is generated from ST's device data. It matches RM0431's
//! "Flash memory organization" table as far as I remember it; the RM PDF was not re-read for this file.
//!
//! | sectors | range                       | size   | use                                                    |
//! |---------|-----------------------------|--------|--------------------------------------------------------|
//! | 0-1     | 0x0800_0000 .. 0x0800_8000  | 32 KB  | DFU bootloader (about 20 KB; never written by DFU)      |
//! | 2-3     | 0x0800_8000 .. 0x0801_0000  | 2 x 16 KB | settings store A / B: calibration, profiles, keymaps (`store`; never written by DFU) |
//! | 4-7     | 0x0801_0000 .. 0x0808_0000  | 448 KB | application                                            |
//!
//! The store is two 16 KB sectors used in turn, so a save erases 16 KB (a few hundred ms) instead of 128 KB (up to
//! about 2 s), and the previous image survives until the new one is written and verified. Layout 2 (until
//! 2026-12-05) was bootloader 48 KB, calibration sector 3, app 320 KB and a 128 KB profile sector 7; nothing was ever
//! written on a real board.
//!
//! `app/memory.x` and `bootloader/memory.x` must agree with this; a test parses both files and checks.

pub const FLASH_BASE: u32 = 0x0800_0000;
pub const FLASH_SIZE: u32 = 512 * 1024;
/// Smallest programming unit used by embassy-stm32 on the F7 (128-bit row).
pub const WRITE_SIZE: u32 = 16;

/// (start address, size) of every sector.
pub const SECTORS: [(u32, u32); 8] = [
    (0x0800_0000, 16 * 1024),
    (0x0800_4000, 16 * 1024),
    (0x0800_8000, 16 * 1024),
    (0x0800_C000, 16 * 1024),
    (0x0801_0000, 64 * 1024),
    (0x0802_0000, 128 * 1024),
    (0x0804_0000, 128 * 1024),
    (0x0806_0000, 128 * 1024),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub start: u32,
    pub end: u32,
}

impl Region {
    pub const fn size(&self) -> u32 {
        self.end - self.start
    }
    pub const fn contains_range(&self, addr: u32, len: u32) -> bool {
        addr >= self.start && addr <= self.end && len <= self.end - addr
    }
    pub const fn overlaps(&self, other: &Self) -> bool {
        self.start < other.end && other.start < self.end
    }
}

pub const BOOTLOADER: Region = Region {
    start: 0x0800_0000,
    end: 0x0800_8000,
};
/// Settings store, copy A (sector 2) and copy B (sector 3): see `store`.
pub const STORE_A: Region = Region {
    start: 0x0800_8000,
    end: 0x0800_C000,
};
pub const STORE_B: Region = Region {
    start: 0x0800_C000,
    end: 0x0801_0000,
};
/// Both store sectors.
pub const STORE: Region = Region {
    start: STORE_A.start,
    end: STORE_B.end,
};
pub const APP: Region = Region {
    start: 0x0801_0000,
    end: FLASH_BASE + FLASH_SIZE,
};

/// RAM: DTCM 64 KB at 0x2000_0000 followed by SRAM1+SRAM2 192 KB at 0x2001_0000 (stm32-metapac memory regions),
/// one contiguous 256 KB range.
pub const RAM_START: u32 = 0x2000_0000;
pub const RAM_SIZE: u32 = 256 * 1024;
/// Address of the boot request word: the last 16 bytes of RAM.
///
/// They are kept out of both linker scripts and carry the "enter DFU" request from the app to the bootloader across a software reset (SRAM keeps its contents over a system reset, not over power loss).
pub const BOOT_REQUEST_ADDR: u32 = RAM_START + RAM_SIZE - 16;
pub const BOOT_REQUEST_MAGIC: u32 = 0xB007_DF11;
/// The crash counter (`crash`), in the same 16 reserved bytes.
pub const CRASH_COUNT_ADDR: u32 = BOOT_REQUEST_ADDR + 4;
/// The reset cause the bootloader read and cleared from RCC_CSR, handed to the app (`diag::pack_cause`).
pub const RESET_CAUSE_ADDR: u32 = BOOT_REQUEST_ADDR + 8;
/// Why the app stopped itself (`diag::StopReason`), written by the app before its own resets, read at its next boot.
pub const STOP_REASON_ADDR: u32 = BOOT_REQUEST_ADDR + 12;

/// Index of the sector that starts at `addr`, if any.
pub const fn sector_starting_at(addr: u32) -> Option<usize> {
    let mut i = 0;
    while i < SECTORS.len() {
        if SECTORS[i].0 == addr {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Index of the sector containing `addr`.
pub const fn sector_of(addr: u32) -> Option<usize> {
    let mut i = 0;
    while i < SECTORS.len() {
        if addr >= SECTORS[i].0 && addr < SECTORS[i].0 + SECTORS[i].1 {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// True if a region starts and ends on sector boundaries (so erasing it touches nothing else).
pub const fn sector_aligned(r: &Region) -> bool {
    sector_starting_at(r.start).is_some()
        && (r.end == FLASH_BASE + FLASH_SIZE || sector_starting_at(r.end).is_some())
}

/// Whether the whole layout holds together.
///
/// The sectors follow each other from the flash base and add up to the flash size, the
/// regions are on sector boundaries, in order, and do not overlap. The app checks it at boot (`diag::self_test`); the
/// same conditions are compile-time asserts below and host tests.
pub const fn layout_consistent() -> bool {
    let mut at = FLASH_BASE;
    let mut i = 0;
    while i < SECTORS.len() {
        if SECTORS[i].0 != at || SECTORS[i].1 == 0 {
            return false;
        }
        at += SECTORS[i].1;
        i += 1;
    }
    at == FLASH_BASE + FLASH_SIZE
        && sector_aligned(&BOOTLOADER)
        && sector_aligned(&STORE_A)
        && sector_aligned(&STORE_B)
        && sector_aligned(&APP)
        && BOOTLOADER.end == STORE_A.start
        && STORE_A.end == STORE_B.start
        && STORE_B.end == APP.start
        && !BOOTLOADER.overlaps(&STORE)
        && !STORE.overlaps(&APP)
        && !BOOTLOADER.overlaps(&APP)
}

/// The only flash range the DFU bootloader may erase or program.
pub const fn dfu_write_allowed(addr: u32, len: u32) -> bool {
    len > 0 && APP.contains_range(addr, len)
}

/// A plausible application vector table: initial stack pointer inside RAM (word aligned, at most the top of RAM) and
/// a Thumb reset vector inside the application region.
pub const fn app_vectors_valid(initial_sp: u32, reset_vector: u32) -> bool {
    let sp_ok =
        initial_sp > RAM_START && initial_sp <= BOOT_REQUEST_ADDR && initial_sp.is_multiple_of(4);
    let rv_ok = reset_vector & 1 == 1 && reset_vector > APP.start && reset_vector < APP.end;
    sp_ok && rv_ok
}

const _: () = {
    assert!(
        sector_aligned(&BOOTLOADER)
            && sector_aligned(&STORE_A)
            && sector_aligned(&STORE_B)
            && sector_aligned(&APP)
    );
    assert!(
        !BOOTLOADER.overlaps(&STORE)
            && !BOOTLOADER.overlaps(&APP)
            && !STORE.overlaps(&APP)
            && !STORE_A.overlaps(&STORE_B)
    );
    assert!(
        BOOTLOADER.start == FLASH_BASE
            && BOOTLOADER.end == STORE_A.start
            && STORE_A.end == STORE_B.start
            && STORE_B.end == APP.start
            && APP.end == FLASH_BASE + FLASH_SIZE
    );
    assert!(STORE_A.size() == STORE_B.size());
    assert!(crate::store::IMAGE_BYTES as u32 <= STORE_A.size());
};
