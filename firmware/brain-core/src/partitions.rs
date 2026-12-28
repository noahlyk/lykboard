//! The brain's flash layout: the ESP-IDF second-stage bootloader and partition table (what `espflash` writes and the
//! ESP32-S3 ROM boots), two app slots for A/B updates with `otadata` choosing, and the two data partitions the
//! engine and the solver read in place. Two tables, each with its CSV in `brain/` (a test keeps them equal):
//! [`FLASH_128MB`] (W25Q01JV, the default) and [`FLASH_64MB`] (W25Q512JV). The brain reads whichever table is on
//! the flash and cuts it to the size the chip reports ([`fitted`]), so one firmware runs on both.
//!
//! Bootloader, table, `otadata` and both app slots lie below 16 MB, where the ROM loader (recovery) and 3-byte
//! flash commands reach, as does the start of `dict` (10.9 MB, [`writable_len`]; the app slots are 2.5 MB to leave it that much). The rest is read through the MMU
//! page window (`steno_pages`) and written with 4-byte commands (`crate::nor`).
//!
//! [`Parts`] is the table as the brain found it on its flash: where an update of each [`Part`] goes, and the check
//! that keeps every write inside its partition ([`may_write`]).

use crate::ota;
use alloc::vec::Vec;
use steno_protocol::link::Part;

/// One partition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Partition {
    pub name: &'static str,
    /// `app`, `data`, or [`DATA_TYPE`]
    pub kind: &'static str,
    pub subtype: &'static str,
    pub offset: u32,
    pub size: u32,
}

const fn p(
    name: &'static str,
    kind: &'static str,
    subtype: &'static str,
    offset: u32,
    size: u32,
) -> Partition {
    Partition {
        name,
        kind,
        subtype,
        offset,
        size,
    }
}

/// The partition type of the brain's own data partitions: a custom type (ESP-IDF leaves 0x40-0xFE to the
/// application), not `data` with a custom subtype: `espflash` (esp-idf-part 0.6) panics on a `data` partition whose
/// subtype is not in its list (found compiling the brain, 2026-12), and so does `esp-bootloader-esp-idf`'s
/// `partition_type()`.
pub const DATA_TYPE: &str = "0x40";
/// The subtypes under [`DATA_TYPE`].
pub const DICT_SUBTYPE: &str = "0x01";
pub const LEXICON_SUBTYPE: &str = "0x02";
pub const OVERLAY_SUBTYPE: &str = "0x03";

/// The dictionary overlay (`crate::overlay`): the gap between `otadata` and `ota_0` in both tables, offset and size.
/// Tables written before it lack its entry; the brain uses this range then, if no partition overlaps it
/// ([`overlay_free`]), so adding it moved nothing and needs no new table on the chip.
pub const OVERLAY: (u32, u32) = (0x1_1000, 0xF000);

/// Whether no partition of `table` (offset, size pairs) overlaps [`OVERLAY`].
pub fn overlay_free(table: impl IntoIterator<Item = (u32, u32)>) -> bool {
    let (start, len) = OVERLAY;
    table
        .into_iter()
        .all(|(off, size)| off.saturating_add(size) <= start || off >= start + len)
}

/// 64 MB flash (W25Q512JV).
pub const FLASH_64MB: &[Partition] = &[
    p("nvs", "data", "nvs", 0x9000, 0x6000),
    p("otadata", "data", "ota", 0xF000, 0x2000),
    p("overlay", DATA_TYPE, OVERLAY_SUBTYPE, OVERLAY.0, OVERLAY.1),
    p("ota_0", "app", "ota_0", 0x2_0000, 0x28_0000),
    p("ota_1", "app", "ota_1", 0x2A_0000, 0x28_0000),
    p("dict", DATA_TYPE, DICT_SUBTYPE, 0x52_0000, 0xAE_0000),
    p(
        "lexicon",
        DATA_TYPE,
        LEXICON_SUBTYPE,
        0x100_0000,
        0x300_0000,
    ),
];

/// 128 MB flash (W25Q01JV): `dict` 42.9 MB, `lexicon` 80 MB.
pub const FLASH_128MB: &[Partition] = &[
    p("nvs", "data", "nvs", 0x9000, 0x6000),
    p("otadata", "data", "ota", 0xF000, 0x2000),
    p("overlay", DATA_TYPE, OVERLAY_SUBTYPE, OVERLAY.0, OVERLAY.1),
    p("ota_0", "app", "ota_0", 0x2_0000, 0x28_0000),
    p("ota_1", "app", "ota_1", 0x2A_0000, 0x28_0000),
    p("dict", DATA_TYPE, DICT_SUBTYPE, 0x52_0000, 0x2AE_0000),
    p(
        "lexicon",
        DATA_TYPE,
        LEXICON_SUBTYPE,
        0x300_0000,
        0x500_0000,
    ),
];

/// The default table (`make brain-image`).
pub const TABLE: &[Partition] = FLASH_128MB;

/// What 3-byte flash addresses reach.
pub const THREE_BYTE_LIMIT: u32 = 16 << 20;

/// The bytes of the partition at `offset` that exist on a flash of `flash` bytes.
pub fn fitted(offset: u32, size: u32, flash: u32) -> u32 {
    size.min(flash.saturating_sub(offset))
}

/// The bytes from `offset` an update may write: all of the partition with 4-byte flash commands, else only what
/// lies below 16 MB. An image larger than this is refused before the first erase.
pub fn writable_len(offset: u32, size: u32, four_byte: bool) -> u32 {
    if four_byte {
        size
    } else {
        fitted(offset, size, THREE_BYTE_LIMIT)
    }
}

/// The partition called `name`.
pub fn find(table: &[Partition], name: &str) -> Option<Partition> {
    table.iter().copied().find(|p| p.name == name)
}

/// A span of flash: offset and size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub offset: u32,
    pub size: u32,
}

impl Region {
    pub const fn new(offset: u32, size: u32) -> Self {
        Self { offset, size }
    }

    /// One past the last byte (as u64: a region may end at 4 GB).
    pub const fn end(&self) -> u64 {
        self.offset as u64 + self.size as u64
    }

    /// Whether `len` bytes at `at` share a byte with this region.
    pub const fn overlaps(&self, at: u32, len: u32) -> bool {
        len > 0
            && self.size > 0
            && (at as u64) < self.end()
            && (self.offset as u64) < at as u64 + len as u64
    }
}

/// The bootloader (0x0) and the partition table (0x8000): never written by an update.
pub const BOOT_END: u32 = 0x9000;

/// Whether an update of `target` may write `len` bytes at flash address `at`: all of them inside `target`, past the
/// bootloader and the table, and clear of every other partition in `table` (an app slot, the dictionary, the
/// overlay, `otadata`). A table that lies about a partition (overlapping entries, a lexicon over the app slots) is
/// thus refused before anything is erased.
pub fn may_write(target: Region, table: &[Region], at: u32, len: u32) -> bool {
    let end = u64::from(at) + u64::from(len);
    at >= BOOT_END
        && at >= target.offset
        && end <= target.end()
        && table.iter().all(|r| *r == target || !r.overlaps(at, len))
}

/// The partitions of the table on the flash, cut to the chip ([`fitted`]).
#[derive(Clone, Debug, Default)]
pub struct Parts {
    pub dict: Option<Region>,
    pub lexicon: Option<Region>,
    /// The dictionary overlay: the table's `overlay` entry, else [`OVERLAY`] when nothing overlaps it
    pub overlay: Option<Region>,
    /// `ota_0`, `ota_1`
    pub apps: [Option<Region>; 2],
    /// Every entry of the table (and the overlay when it is used unlisted), for [`may_write`]
    pub table: Vec<Region>,
    /// The app slot running (0 or 1): an image update writes the other ([`ota::target`])
    pub slot: u8,
}

impl Parts {
    /// Where an update of `part` goes: the app slot not running, or the data partition.
    pub fn region(&self, part: Part) -> Option<Region> {
        match part {
            Part::Image => self.apps[usize::from(ota::target(self.slot))],
            Part::Dict => self.dict,
            Part::Lexicon => self.lexicon,
        }
    }

    /// How many bytes an update of `part` may hold: the app slot; a data partition whole with 4-byte flash
    /// commands, else what lies below 16 MB ([`writable_len`]).
    pub fn capacity(&self, part: Part, four_byte: bool) -> u32 {
        match (part, self.region(part)) {
            (_, None) => 0,
            (Part::Image, Some(r)) => r.size,
            (_, Some(r)) => writable_len(r.offset, r.size, four_byte),
        }
    }

    /// The flash address of `len` bytes at `offset` of `part`, when an update may write them there ([`may_write`]).
    pub fn place(&self, part: Part, offset: u32, len: u32) -> Option<u32> {
        let r = self.region(part)?;
        let at = r.offset.checked_add(offset)?;
        may_write(r, &self.table, at, len).then_some(at)
    }

    /// The flash address of `len` bytes at `offset` of the overlay, when they lie inside it.
    pub fn overlay_place(&self, offset: u32, len: u32) -> Option<u32> {
        let r = self.overlay?;
        let at = r.offset.checked_add(offset)?;
        may_write(r, &self.table, at, len).then_some(at)
    }
}
