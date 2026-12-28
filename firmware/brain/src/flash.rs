//! The brain's flash: the partition table (ESP-IDF format, `partitions-128mb.csv` or `-64mb.csv`), the A/B app slots through
//! `esp-bootloader-esp-idf`'s OTA data, and the two data partitions the engine and the solver read in place, mapped
//! whole when they fit their share of the virtual window, else through a window of 64 KB MMU pages mapped on demand
//! (`steno_pages::Window`, LRU; host-tested, `firmware/docs/solver-bench.md` has the page-miss counts).
//!
//! COMPILED, NOT RUN. Flash access is `esp_storage::FlashStorage` (the ROM `esp_rom_spiflash_*` routines;
//! `esp_hal` 1.x has no flash driver of its own). The riskiest calls, all marked UNVERIFIED below:
//!
//! - ROM `Cache_Dbus_MMU_Set` / `Cache_Invalidate_Addr` (ESP-IDF `components/esp_rom/esp32s3/include/esp32s3/rom/
//!   cache.h`; both symbols exist in `esp-rom-sys`'s `esp32s3.rom.ld`, the C signatures are from ESP-IDF) on a
//!   virtual range esp-hal does not use for rodata or PSRAM (0x3CC0_0000-0x3DFF_FFFF, to be checked against the
//!   linker script and `esp_hal::psram`'s mapping).
//! - Reading flash above 16 MB through the cache needs the SPI0 cache in 32-bit address mode (ESP-IDF's
//!   `BOOTLOADER_CACHE_32BIT_ADDR_QUAD_FLASH`, experimental for quad flash): the second-stage bootloader espflash
//!   writes must be built with it, else the lexicon (and a dictionary past 10.9 MB) reads as lower flash.
//! - The app slot an image update writes and the one it activates are the same by construction (`steno_brain_core::
//!   ota`): the crate's `activate_next_partition` is not used, it picks the running slot when the OTA data is blank.
//!   Nor is `OtaUpdater::new`, nor `PartitionEntry::partition_type` on a whole table: the crate `unwrap`s the
//!   sub-type, which panics on this table's custom partition type (0x40: dict, lexicon). Entries are read by
//!   their raw type and sub-type, and only the OTA data partition goes through `as_flash_region`.
//! - Writing above 16 MB needs 4-byte flash commands; `esp-storage` calls the ROM routines (`esp_rom_spiflash_write`,
//!   `_erase_sector`, `_erase_block`), whose 4-byte support is not documented and probably absent (the ROM's
//!   command builder is 24-bit), and a 3-byte write there would land at the bottom of the flash (the bootloader). So writes at or above 16 MB are
//!   refused until [`FLASH_4BYTE_WRITES`] is set after a check on hardware; meanwhile the lexicon goes in with
//!   `espflash write-bin` (its flasher stub handles large flash).
//! - `booted_partition` (esp-bootloader-esp-idf) reads MMU entry 0, masked to 8 bits (16 MB): fine for the app
//!   slots, which are below 16 MB; UNVERIFIED that the pages mapped here never touch entry 0.

use core::cell::RefCell;
use esp_bootloader_esp_idf::ota::Ota;
use esp_bootloader_esp_idf::partitions::{self, AppPartitionSubType, PARTITION_TABLE_MAX_LEN};
use esp_storage::FlashStorage;
use steno_brain_core::ota;
use steno_brain_core::partitions::{
    DICT_SUBTYPE, LEXICON_SUBTYPE, OVERLAY, OVERLAY_SUBTYPE, THREE_BYTE_LIMIT, fitted,
    overlay_free, writable_len,
};
use steno_pages::{Mapper, PAGE, Window};
use steno_protocol::link::Part;

/// The virtual range the data partitions are mapped into (64 KB pages, 320 of them, 20 MB): the top of the data
/// bus's 32 MB, above esp-hal's rodata (from 0x3C00_0000, about 1-2 MB) and the 8 MB of PSRAM it maps after them.
/// UNVERIFIED: check against the linker script and `esp_hal::psram`'s mapping on hardware.
const WINDOW_START: u32 = 0x3CC0_0000;
const WINDOW_END: u32 = 0x3E00_0000;

/// Set once writes at or above 16 MB are checked to use 4-byte addresses (see the module doc).
pub const FLASH_4BYTE_WRITES: bool = false;

/// ESP-IDF `SOC_MMU_ACCESS_FLASH` on the ESP32-S3 (`SOC_MMU_ACCESS_SPIRAM` is bit 15).
const MMU_ACCESS_FLASH: u32 = 0;

unsafe extern "C" {
    /// ESP32-S3 ROM: map `num` pages of `psize` KB (64) from physical flash `paddr` at virtual `vaddr` on the data
    /// bus; 0 on success.
    fn Cache_Dbus_MMU_Set(
        ext_ram: u32,
        vaddr: u32,
        paddr: u32,
        psize: u32,
        num: u32,
        fixed: u32,
    ) -> i32;
    /// ESP32-S3 ROM: drop the cached lines of `size` bytes at `addr` (after a remap they hold the old page).
    fn Cache_Invalidate_Addr(addr: u32, size: u32);
}

/// Partition types and sub-types (ESP-IDF partition table format).
const APP: u8 = 0;
const DATA: u8 = 1;
/// [`DATA_TYPE`] as a number (the table is read by raw type: `partition_type()` panics on it).
const LYK_DATA: u8 = 0x40;
const OTA_0: u8 = 0x10;
const OTA_1: u8 = 0x11;
const OTA_DATA: u8 = 0;

/// Where a partition is: offset and size in flash.
#[derive(Clone, Copy)]
struct Region {
    offset: u32,
    size: u32,
}

/// A data partition as the engine or the solver reads it.
#[derive(Clone, Copy)]
pub enum Source {
    /// Mapped whole: read as a slice (the fast path).
    Whole(&'static [u8]),
    /// Read through a page window.
    Paged(&'static Window<MmuMapper>),
}

/// [`Mapper`] over the MMU: `slots` pages of virtual space from `vaddr`, showing pages of the partition at flash
/// offset `paddr`.
pub struct MmuMapper {
    vaddr: u32,
    slots: usize,
    paddr: u32,
    len: u32,
}

impl Mapper for MmuMapper {
    fn slots(&self) -> usize {
        self.slots
    }

    fn len(&self) -> u32 {
        self.len
    }

    fn map(&mut self, slot: usize, page: u32) {
        let v = self.vaddr + slot as u32 * PAGE;
        // SAFETY (UNVERIFIED on hardware): `v` is one of this window's own pages, which nothing else maps or reads
        // while the window's lock is held (the caller holds it); the physical page is inside the partition. The
        // stale lines of the old page are dropped before the slot is read.
        unsafe {
            let _ = Cache_Dbus_MMU_Set(MMU_ACCESS_FLASH, v, self.paddr + page * PAGE, 64, 1, 0);
            Cache_Invalidate_Addr(v, PAGE);
        }
    }

    fn slot(&self, slot: usize) -> &[u8] {
        // SAFETY: the slot's 64 KB are mapped (by `map`, before the window reads a slot) to flash, read-only, for
        // as long as the window lives (the program).
        unsafe {
            core::slice::from_raw_parts(
                (self.vaddr + slot as u32 * PAGE) as *const u8,
                PAGE as usize,
            )
        }
    }
}

/// A word-aligned scratch buffer: `esp-storage` copies through a 4 KB stack buffer for an unaligned slice.
#[repr(align(4))]
struct Aligned<const N: usize>([u8; N]);

pub struct Store {
    /// In a `RefCell`: the update trait reads through `&self`, the flash driver needs `&mut`.
    flash: RefCell<FlashStorage<'static>>,
    dict: Option<Region>,
    lexicon: Option<Region>,
    /// The dictionary overlay's region: the table's `overlay` entry, else the gap before `ota_0` when the table
    /// leaves it free (tables written before the overlay)
    overlay: Option<Region>,
    /// The two app slots (`ota_0`, `ota_1`) from the partition table
    apps: [Option<Region>; 2],
    next_vaddr: u32,
    slot: u8,
}

impl Store {
    pub fn new(flash: esp_hal::peripherals::FLASH<'static>) -> Self {
        let mut flash = FlashStorage::new(flash);
        // From the chip's JEDEC id (64 or 128 MB): a table for a bigger chip is cut to what is there
        let capacity = flash.capacity() as u32;
        log::info!("flash {} MB", capacity >> 20);
        let mut buf = [0u8; PARTITION_TABLE_MAX_LEN];
        let (mut dict, mut lexicon, mut apps) = (None, None, [None; 2]);
        let mut overlay = None;
        let mut slot = 0;
        if let Ok(table) = partitions::read_partition_table(&mut flash, &mut buf) {
            let mut spans = alloc::vec::Vec::new();
            for p in table.iter() {
                spans.push((p.offset(), p.len()));
                // Raw type and sub-type: `partition_type()` panics on the custom type of dict and lexicon
                let region = Some(Region {
                    offset: p.offset(),
                    size: fitted(p.offset(), p.len(), capacity),
                });
                let sub = alloc::format!("{:#04x}", p.raw_subtype());
                match (p.raw_type(), p.raw_subtype()) {
                    (APP, OTA_0) => apps[0] = region,
                    (APP, OTA_1) => apps[1] = region,
                    (LYK_DATA, _) if sub == DICT_SUBTYPE => dict = region,
                    (LYK_DATA, _) if sub == LEXICON_SUBTYPE => lexicon = region,
                    (LYK_DATA, _) if sub == OVERLAY_SUBTYPE => overlay = region,
                    _ => {}
                }
            }
            if overlay.is_none() && overlay_free(spans.iter().copied()) {
                overlay = Some(Region {
                    offset: OVERLAY.0,
                    size: OVERLAY.1,
                });
            }
            log::info!(
                "overlay: {}",
                overlay.map_or_else(
                    || alloc::string::String::from("none (the table overlaps its range)"),
                    |r| alloc::format!("{:#x}, {} KB", r.offset, r.size >> 10)
                )
            );
            if let (Ok(Some(booted)), Some(first)) = (table.booted_partition(), apps[0]) {
                slot = u8::from(booted.offset() != first.offset);
            }
        }
        Self {
            flash: RefCell::new(flash),
            dict,
            lexicon,
            overlay,
            apps,
            next_vaddr: WINDOW_START,
            slot,
        }
    }

    /// The app slot running (0 or 1).
    pub const fn running_slot(&self) -> u8 {
        self.slot
    }

    const fn region(&self, part: Part) -> Option<Region> {
        match part {
            Part::Dict => self.dict,
            Part::Lexicon => self.lexicon,
            Part::Image => None,
        }
    }

    /// The length of the image in a data partition, from its header (`SDCT` total at byte 64, `LYKF` at byte 56),
    /// `None` when the partition is empty or holds something else.
    fn image_len(&self, part: Part) -> Option<u32> {
        let r = self.region(part)?;
        let mut head = Aligned([0u8; 72]);
        self.flash
            .borrow_mut()
            .read_nor(r.offset, &mut head.0)
            .ok()?;
        let word = |i: usize| {
            u32::from_le_bytes([
                head.0[i * 4],
                head.0[i * 4 + 1],
                head.0[i * 4 + 2],
                head.0[i * 4 + 3],
            ])
        };
        let len = match (part, &head.0[..4]) {
            (Part::Dict, b"SDCT") => word(16),
            (Part::Lexicon, b"LYKF") => word(14),
            _ => return None,
        };
        (len > 0 && len <= r.size).then_some(len)
    }

    /// Open a data partition for reading: mapped whole if its image fits `slots` pages of the virtual window, else
    /// through a window of `slots` pages. `None` when it is absent, empty, or the window is used up.
    pub fn open(&mut self, part: Part, slots: usize) -> Option<Source> {
        let r = self.region(part)?;
        let len = self.image_len(part)?;
        let vaddr = self.next_vaddr;
        if vaddr + slots as u32 * PAGE > WINDOW_END {
            return None;
        }
        self.next_vaddr += slots as u32 * PAGE;
        let pages = len.div_ceil(PAGE);
        if pages as usize <= slots {
            // SAFETY (UNVERIFIED on hardware): the virtual range is this partition's share of the window, the
            // physical range is inside the partition, and nothing writes it while mapped (an update reboots after
            // it commits).
            let ok = unsafe {
                let ok = Cache_Dbus_MMU_Set(MMU_ACCESS_FLASH, vaddr, r.offset, 64, pages, 0) == 0;
                Cache_Invalidate_Addr(vaddr, pages * PAGE);
                ok
            };
            if !ok {
                return None;
            }
            // SAFETY: just mapped, `len` bytes, read-only flash, for the rest of the program.
            return Some(Source::Whole(unsafe {
                core::slice::from_raw_parts(vaddr as *const u8, len as usize)
            }));
        }
        let window = alloc::boxed::Box::leak(alloc::boxed::Box::new(Window::new(MmuMapper {
            vaddr,
            slots,
            paddr: r.offset,
            len,
        })));
        Some(Source::Paged(window))
    }

    /// Map `len` bytes at offset `off` of a data partition whole (the hot sections of the lexicon,
    /// `steno_solver::pin_plan`), into the next free pages of the virtual range; `None` when they do not fit.
    pub fn map_range(&mut self, part: Part, off: u32, len: u32) -> Option<&'static [u8]> {
        let r = self.region(part)?;
        if off.checked_add(len)? > r.size {
            return None;
        }
        let first = off / PAGE;
        let pages = (off + len).div_ceil(PAGE) - first;
        let vaddr = self.next_vaddr;
        if vaddr + pages * PAGE > WINDOW_END {
            return None;
        }
        // SAFETY (UNVERIFIED on hardware): as in `open`: our own share of the virtual range, inside the partition,
        // never written while mapped.
        let ok = unsafe {
            let ok = Cache_Dbus_MMU_Set(
                MMU_ACCESS_FLASH,
                vaddr,
                r.offset + first * PAGE,
                64,
                pages,
                0,
            ) == 0;
            Cache_Invalidate_Addr(vaddr, pages * PAGE);
            ok
        };
        if !ok {
            return None;
        }
        self.next_vaddr += pages * PAGE;
        // SAFETY: just mapped, read-only flash, for the rest of the program; `off % PAGE + len` is within the pages.
        Some(unsafe {
            core::slice::from_raw_parts((vaddr + off % PAGE) as *const u8, len as usize)
        })
    }
}

impl steno_brain_core::update::Flash for Store {
    const SECTOR: u32 = 4096;
    /// `esp-storage`'s erase uses the 64 KB block erase for an aligned 64 KB range (about 150 ms, 2 s worst case on
    /// the W25Q512JV, where 16 sector erases take about 720 ms).
    const BLOCK: u32 = 0x1_0000;

    fn capacity(&self, part: Part) -> u32 {
        match part {
            Part::Image => self.apps[usize::from(ota::target(self.slot))].map_or(0, |r| r.size),
            // A dictionary may be longer than what can be written: refused before anything is erased
            _ => self
                .region(part)
                .map_or(0, |r| writable_len(r.offset, r.size, FLASH_4BYTE_WRITES)),
        }
    }

    /// The lexicon lies above 16 MB: not writable until the flash driver is checked to use 4-byte commands there.
    fn writable(&self, part: Part) -> bool {
        part != Part::Lexicon || FLASH_4BYTE_WRITES
    }

    fn erase(&mut self, part: Part, offset: u32) -> Result<(), ()> {
        let at = self.base(part)? + offset;
        if at + Self::SECTOR > THREE_BYTE_LIMIT && !FLASH_4BYTE_WRITES {
            log::error!(
                "erase at {at:#x}: above 16 MB needs 4-byte flash commands (FLASH_4BYTE_WRITES)"
            );
            return Err(());
        }
        self.flash
            .get_mut()
            .erase(at, at + Self::SECTOR)
            .map_err(|_| ())
    }

    fn erase_block(&mut self, part: Part, offset: u32) -> Result<(), ()> {
        let at = self.base(part)? + offset;
        if at + Self::BLOCK > THREE_BYTE_LIMIT && !FLASH_4BYTE_WRITES {
            log::error!(
                "erase at {at:#x}: above 16 MB needs 4-byte flash commands (FLASH_4BYTE_WRITES)"
            );
            return Err(());
        }
        self.flash
            .get_mut()
            .erase(at, at + Self::BLOCK)
            .map_err(|_| ())
    }

    fn overlay_len(&self) -> u32 {
        self.overlay.map_or(0, |r| r.size)
    }

    fn overlay_read(&self, offset: u32, out: &mut [u8]) -> Result<(), ()> {
        let r = self.overlay.ok_or(())?;
        if offset as usize + out.len() > r.size as usize {
            return Err(());
        }
        self.read_at(r.offset + offset, out)
    }

    fn overlay_write(&mut self, offset: u32, data: &[u8]) -> Result<(), ()> {
        let r = self.overlay.ok_or(())?;
        if offset as usize + data.len() > r.size as usize || !offset.is_multiple_of(4) {
            return Err(());
        }
        self.write_at(r.offset + offset, data)
    }

    fn overlay_erase(&mut self, offset: u32) -> Result<(), ()> {
        let r = self.overlay.ok_or(())?;
        if !offset.is_multiple_of(Self::SECTOR) || offset + Self::SECTOR > r.size {
            return Err(());
        }
        let at = r.offset + offset;
        self.flash
            .get_mut()
            .erase(at, at + Self::SECTOR)
            .map_err(|_| ())
    }

    fn write(&mut self, part: Part, offset: u32, data: &[u8]) -> Result<(), ()> {
        // The driver writes words from DRAM at 4-byte aligned offsets: pad the last word with erased bytes
        let base = self.base(part)?;
        if base + offset + data.len() as u32 > THREE_BYTE_LIMIT && !FLASH_4BYTE_WRITES {
            log::error!(
                "write at {:#x}: above 16 MB needs 4-byte flash commands",
                base + offset
            );
            return Err(());
        }
        self.write_at(base + offset, data)
    }

    fn read(&self, part: Part, offset: u32, out: &mut [u8]) -> Result<(), ()> {
        let base = self.base(part)?;
        self.read_at(base + offset, out)
    }

    fn activate(&mut self, part: Part, _version: u32) -> Result<(), ()> {
        match part {
            Part::Image => {
                // The slot that was written (`base`), selected explicitly: see `steno_brain_core::ota`
                let want = ota::target(self.slot);
                let app = |n: u8| {
                    if n == 0 {
                        AppPartitionSubType::Ota0
                    } else {
                        AppPartitionSubType::Ota1
                    }
                };
                let mut buf = [0u8; PARTITION_TABLE_MAX_LEN];
                let mut flash = self.flash.borrow_mut();
                let table =
                    partitions::read_partition_table(&mut flash, &mut buf).map_err(|_| ())?;
                let entry = table
                    .iter()
                    .find(|p| p.raw_type() == DATA && p.raw_subtype() == OTA_DATA)
                    .ok_or(())?;
                let mut data = Ota::new(entry.as_flash_region(&mut flash), 2).map_err(|_| ())?;
                let selected = match data.current_app_partition().map_err(|_| ())? {
                    AppPartitionSubType::Ota0 => ota::Selected::Slot(0),
                    AppPartitionSubType::Ota1 => ota::Selected::Slot(1),
                    _ => ota::Selected::Blank,
                };
                let (steps, n) = ota::activation(selected, want);
                for &slot in &steps[..n] {
                    data.set_current_app_partition(app(slot)).map_err(|_| ())?;
                }
                // Read back: the update is live only if the OTA data now selects the slot that was written
                if data.current_app_partition().map_err(|_| ())? == app(want) {
                    Ok(())
                } else {
                    log::error!("the OTA data does not select slot {want} after the update");
                    Err(())
                }
            }
            // Data partitions are opened (and checked) at the next boot
            _ => Ok(()),
        }
    }
}

impl Store {
    /// Program `data` at flash address `at` (4-aligned), through a word-aligned buffer, the last word padded with
    /// erased bytes.
    fn write_at(&mut self, at: u32, data: &[u8]) -> Result<(), ()> {
        let mut buf = Aligned([0xFFu8; 256]);
        for (i, chunk) in data.chunks(256).enumerate() {
            let n = chunk.len().div_ceil(4) * 4;
            buf.0[..n].fill(0xFF);
            buf.0[..chunk.len()].copy_from_slice(chunk);
            self.flash
                .get_mut()
                .write_nor(at + (i * 256) as u32, &buf.0[..n])
                .map_err(|_| ())?;
        }
        Ok(())
    }

    /// Read flash at address `at` into `out`.
    fn read_at(&self, at: u32, out: &mut [u8]) -> Result<(), ()> {
        let mut buf = Aligned([0u8; 256]);
        let mut flash = self.flash.borrow_mut();
        for (i, chunk) in out.chunks_mut(256).enumerate() {
            let n = chunk.len().div_ceil(4) * 4;
            flash
                .read_nor(at + (i * 256) as u32, &mut buf.0[..n])
                .map_err(|_| ())?;
            chunk.copy_from_slice(&buf.0[..chunk.len()]);
        }
        Ok(())
    }

    /// The flash offset an update of `part` writes at: the app slot not running (`ota::target`, the one `activate`
    /// selects), or the data partition.
    fn base(&self, part: Part) -> Result<u32, ()> {
        match part {
            Part::Image => self.apps[usize::from(ota::target(self.slot))]
                .map(|r| r.offset)
                .ok_or(()),
            _ => self.region(part).map(|r| r.offset).ok_or(()),
        }
    }
}
