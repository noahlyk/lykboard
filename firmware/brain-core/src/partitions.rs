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

use crate::nor::{BLOCK, SECTOR};
use crate::ota;
use alloc::vec::Vec;
use core::cell::Cell;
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

/// Where a lexicon image lies in the lexicon partition.
///
/// The partition is two banks of half its size each (cut down to a 64 KB block, which a mapped page needs): a push
/// writes the bank **not** in use, so the lexicon the solver reads is never erased under it, and one cut off half
/// way (its tool killed, another update, the power) leaves the old lexicon as it was. Each bank's last sector holds
/// its generation (written at the commit, before the magic): the start opens the complete bank with the higher
/// one. An image too long for a bank (27.6 MB of 24 on the 64 MB table) is written from the partition's start, in
/// place, as every image was before the banks (2026-12-30: a push cut at 10 % left the brain without a lexicon).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Home {
    /// From the partition's start, as long as need be.
    #[default]
    Whole,
    /// Bank 0 (at the partition's start: where an image from before the banks lies too) or 1.
    Bank(u8),
}

/// The lexicon the start chose (`Store::select_lexicon`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct LexiconOpen {
    /// Where the image to open is; `None`: no complete image
    pub home: Option<Home>,
    /// Its length, from its header
    pub len: u32,
    /// The highest generation of a complete bank (the next push gets one more)
    pub generation: u32,
    /// What there is to say about it: `steno_protocol::dict::solver_flags` (`LEXICON_CUT` ...)
    pub flags: u8,
}

/// The lexicon image's magic and where its header has the image's length.
pub const LEXICON_MAGIC: &[u8; 4] = b"LYKF";
pub const LEXICON_HEAD: usize = 64;
const LEXICON_LEN_AT: usize = 56;

/// What a bank's first bytes say: `Some(len)` a complete image (its magic, which a push programs last, and a length
/// of at most `limit`); `cut`: no magic and written bytes after it, a push that did not finish.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct BankHead {
    pub complete: Option<u32>,
    pub cut: bool,
}

pub fn bank_head(head: &[u8; LEXICON_HEAD], limit: u32) -> BankHead {
    let len = u32::from_le_bytes([
        head[LEXICON_LEN_AT],
        head[LEXICON_LEN_AT + 1],
        head[LEXICON_LEN_AT + 2],
        head[LEXICON_LEN_AT + 3],
    ]);
    let magic = &head[..4] == LEXICON_MAGIC;
    BankHead {
        complete: (magic && len as usize >= LEXICON_HEAD && len <= limit).then_some(len),
        cut: head[..4] == [0xFF; 4] && head[4..].iter().any(|&b| b != 0xFF),
    }
}

/// A bank's generation from its trailer (the word and its complement); 0 when none was written (an image from
/// before the banks).
pub const fn bank_generation(trailer: &[u8; 8]) -> u32 {
    let word = u32::from_le_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
    let check = u32::from_le_bytes([trailer[4], trailer[5], trailer[6], trailer[7]]);
    if check == !word { word } else { 0 }
}

/// The trailer of generation `generation`.
pub fn bank_trailer(generation: u32) -> [u8; 8] {
    let mut t = [0u8; 8];
    t[..4].copy_from_slice(&generation.to_le_bytes());
    t[4..].copy_from_slice(&(!generation).to_le_bytes());
    t
}

/// The partitions of the table on the flash, cut to the chip ([`fitted`]).
#[derive(Clone, Debug, Default)]
pub struct Parts {
    pub dict: Option<Region>,
    /// The lexicon's partition, both banks ([`Home`])
    pub lexicon: Option<Region>,
    /// The lexicon the start chose to open (nothing until `Store::select_lexicon` has looked)
    pub lexicon_open: LexiconOpen,
    /// Where the lexicon update in progress writes ([`Self::aim_lexicon`], at its begin)
    pub lexicon_target: Cell<Home>,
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
    /// Where an update of `part` goes: the app slot not running, the dictionary's partition, the lexicon's bank
    /// that is not in use ([`Self::aim_lexicon`]).
    pub fn region(&self, part: Part) -> Option<Region> {
        match part {
            Part::Image => self.apps[usize::from(ota::target(self.slot))],
            Part::Dict => self.dict,
            Part::Lexicon => self.lexicon_home(self.lexicon_target.get()),
        }
    }

    /// What the start opens of a data partition: the dictionary's, the lexicon's bank it chose (`None`: no
    /// complete lexicon).
    pub fn open_region(&self, part: Part) -> Option<Region> {
        match part {
            Part::Image => None,
            Part::Dict => self.dict,
            Part::Lexicon => self.lexicon_home(self.lexicon_open.home?),
        }
    }

    /// A lexicon bank's size: half the partition, cut down to a 64 KB block. 0: no room for banks.
    pub fn lexicon_bank_size(&self) -> u32 {
        let half = self.lexicon.map_or(0, |r| (r.size / 2) & !(BLOCK - 1));
        if half >= 2 * BLOCK { half } else { 0 }
    }

    /// The longest image a bank holds: the bank less its last sector (the generation).
    pub fn lexicon_bank_capacity(&self) -> u32 {
        self.lexicon_bank_size().saturating_sub(SECTOR)
    }

    /// The flash a lexicon image at `home` may take.
    pub fn lexicon_home(&self, home: Home) -> Option<Region> {
        let r = self.lexicon?;
        match home {
            Home::Whole => Some(r),
            Home::Bank(bank) => {
                let size = self.lexicon_bank_size();
                (size > 0 && bank < 2).then(|| Region::new(r.offset + u32::from(bank) * size, size))
            }
        }
    }

    /// A lexicon update of `size` bytes begins: it goes to the bank not in use when it fits one, else from the
    /// partition's start (in place).
    pub fn aim_lexicon(&self, size: u32) {
        let home = if size == 0 || size > self.lexicon_bank_capacity() {
            Home::Whole
        } else {
            match self.lexicon_open.home {
                Some(Home::Bank(open)) => Home::Bank(1 - open.min(1)),
                // Nothing to keep, or an image over both banks: its start goes first, so it never opens half
                _ => Home::Bank(0),
            }
        };
        self.lexicon_target.set(home);
    }

    /// Whether the lexicon update in progress writes over the lexicon in use (or there is none to keep): false
    /// only when it goes to the other bank.
    pub const fn lexicon_in_place(&self) -> bool {
        !matches!(
            (self.lexicon_open.home, self.lexicon_target.get()),
            (Some(Home::Bank(open)), Home::Bank(target)) if open != target
        )
    }

    /// How many bytes an update of `part` may hold: the app slot; a data partition whole with 4-byte flash
    /// commands, else what lies below 16 MB ([`writable_len`]); a lexicon bank less its generation's sector.
    pub fn capacity(&self, part: Part, four_byte: bool) -> u32 {
        match (part, self.region(part)) {
            (_, None) => 0,
            (Part::Image, Some(r)) => r.size,
            (Part::Lexicon, Some(r)) if self.lexicon_target.get() != Home::Whole => {
                writable_len(r.offset, r.size - SECTOR, four_byte)
            }
            (_, Some(r)) => writable_len(r.offset, r.size, four_byte),
        }
    }

    /// The flash address of `len` bytes at `offset` of `part`, when an update may write them there: inside where
    /// it goes ([`Self::region`]) and clear of every other partition ([`may_write`]).
    pub fn place(&self, part: Part, offset: u32, len: u32) -> Option<u32> {
        let r = self.region(part)?;
        let at = r.offset.checked_add(offset)?;
        // A lexicon bank is part of the table's lexicon entry
        let entry = if part == Part::Lexicon {
            self.lexicon?
        } else {
            r
        };
        (u64::from(at) + u64::from(len) <= r.end() && may_write(entry, &self.table, at, len))
            .then_some(at)
    }

    /// The flash address of `len` bytes at `offset` of the overlay, when they lie inside it.
    pub fn overlay_place(&self, offset: u32, len: u32) -> Option<u32> {
        let r = self.overlay?;
        let at = r.offset.checked_add(offset)?;
        may_write(r, &self.table, at, len).then_some(at)
    }
}
