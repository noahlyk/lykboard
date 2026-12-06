//! The brain's flash layout: the ESP-IDF second-stage bootloader and partition table (what `espflash` writes and the
//! ESP32-S3 ROM boots), two app slots for A/B updates with `otadata` choosing, and the two data partitions the
//! engine and the solver read in place. `brain/partitions-64mb.csv` is this table (64 MB, W25Q512JV, rev B); a test
//! keeps them equal.
//!
//! Everything but the lexicon lies below 16 MB, where the ROM loader (recovery) and 3-byte flash commands reach;
//! the lexicon (37.7 MB flat image) is above, read through the MMU page window (`steno_pages`). The 32 MB table is
//! gone: its lexicon partition could not hold the lexicon.

/// One partition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Partition {
    pub name: &'static str,
    /// `app` or `data`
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

/// The data subtypes of the brain's own partitions (ESP-IDF leaves 0x40-0xFE to the application).
pub const DICT_SUBTYPE: &str = "0x40";
pub const LEXICON_SUBTYPE: &str = "0x41";

/// 64 MB flash (W25Q512JV).
pub const FLASH_64MB: &[Partition] = &[
    p("nvs", "data", "nvs", 0x9000, 0x6000),
    p("otadata", "data", "ota", 0xF000, 0x2000),
    p("ota_0", "app", "ota_0", 0x2_0000, 0x30_0000),
    p("ota_1", "app", "ota_1", 0x32_0000, 0x30_0000),
    p("dict", "data", DICT_SUBTYPE, 0x62_0000, 0x9E_0000),
    p("lexicon", "data", LEXICON_SUBTYPE, 0x100_0000, 0x300_0000),
];

/// The table the brain is built for.
pub const TABLE: &[Partition] = FLASH_64MB;

/// The partition called `name`.
pub fn find(table: &[Partition], name: &str) -> Option<Partition> {
    table.iter().copied().find(|p| p.name == name)
}
