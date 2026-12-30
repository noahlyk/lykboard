//! The brain's flash: the partition table (ESP-IDF format, `partitions-128mb.csv` or `-64mb.csv`), the A/B app slots through
//! `esp-bootloader-esp-idf`'s OTA data, and the two data partitions the engine and the solver read in place, mapped
//! whole when they fit their share of the virtual window, else through a window of 64 KB MMU pages mapped on demand
//! (`steno_pages::Window`, LRU; host-tested, `firmware/docs/solver-bench.md` has the page-miss counts).
//!
//! Writes go through `steno_brain_core::store` (where each update may write, host-tested) over
//! `steno_brain_core::nor::Chip` (which commands reach an address): below 16 MB `esp_storage::FlashStorage` (the
//! ROM `esp_rom_spiflash_*` routines, 3-byte addresses; `esp_hal` 1.x has no flash driver of its own), at and above
//! 16 MB the chip's 4-byte commands through SPI1 (`spi_nor`), on only after a 4-byte read of the partition table
//! matched the ROM's at start. Reads above 16 MB through the MMU need the SPI0 cache in 4-byte mode
//! (`spi_nor::cache_four_byte`), switched the first time a partition image above 16 MB is opened and checked
//! against a 4-byte read of the same bytes.
//!
//! COMPILED, NOT RUN. The riskiest calls, all marked UNVERIFIED below:
//!
//! - ROM `Cache_Dbus_MMU_Set` / `Cache_Invalidate_Addr` (ESP-IDF `components/esp_rom/esp32s3/include/esp32s3/rom/
//!   cache.h`; both symbols exist in `esp-rom-sys`'s `esp32s3.rom.ld`, the C signatures are from ESP-IDF) on a
//!   virtual range esp-hal does not use for rodata or PSRAM (0x3CC0_0000-0x3DFF_FFFF, to be checked against the
//!   linker script and `esp_hal::psram`'s mapping).
//! - The SPI0 cache switched to 4-byte reads while the app runs from flash (`spi_nor`): ESP-IDF does it in the
//!   bootloader (`BOOTLOADER_CACHE_32BIT_ADDR_QUAD_FLASH`), which espflash's bootloader is not built with.
//! - The SPI1 4-byte transactions (`spi_nor`): checked at every start against the ROM's read before any write.
//! - The app slot an image update writes and the one it activates are the same by construction (`steno_brain_core::
//!   ota`): the crate's `activate_next_partition` is not used, it picks the running slot when the OTA data is blank.
//!   Nor is `OtaUpdater::new`, nor `PartitionEntry::partition_type` on a whole table: the crate `unwrap`s the
//!   sub-type, which panics on this table's custom partition type (0x40: dict, lexicon). Entries are read by
//!   their raw type and sub-type, and only the OTA data partition goes through `as_flash_region`.
//! - `booted_partition` (esp-bootloader-esp-idf) reads MMU entry 0, masked to 8 bits (16 MB): fine for the app
//!   slots, which are below 16 MB; UNVERIFIED that the pages mapped here never touch entry 0.

use crate::spi_nor;
use esp_bootloader_esp_idf::ota::Ota;
use esp_bootloader_esp_idf::partitions::{self, AppPartitionSubType, PARTITION_TABLE_MAX_LEN};
use esp_storage::FlashStorage;
use steno_brain_core::nor::{Chip, Nor};
use steno_brain_core::partitions::{
    DICT_SUBTYPE, LEXICON_SUBTYPE, OVERLAY, OVERLAY_SUBTYPE, Parts, Region, THREE_BYTE_LIMIT,
    fitted, overlay_free,
};
use steno_brain_core::store::Activate;
use steno_pages::{Mapper, PAGE, Window};
use steno_protocol::link::Part;

/// The virtual range the data partitions are mapped into (64 KB pages, 320 of them, 20 MB): the top of the data
/// bus's 32 MB, above esp-hal's rodata (from 0x3C00_0000, about 1-2 MB) and the 8 MB of PSRAM it maps after them.
/// UNVERIFIED: check against the linker script and `esp_hal::psram`'s mapping on hardware.
const WINDOW_START: u32 = 0x3CC0_0000;
const WINDOW_END: u32 = 0x3E00_0000;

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

/// Where the 4-byte self-check reads: the partition table (never blank on a chip that boots).
const CHECK_AT: u32 = 0x8000;

/// The chip under the partitions: `esp-storage` below 16 MB, `spi_nor` above.
pub struct EspNor {
    pub storage: FlashStorage<'static>,
    /// Extra dummy clocks for SPI1 reads at this bus speed (the ROM's `g_rom_spiflash_dummy_len_plus[1]`)
    dummy: u32,
    /// The ROM routines' unlock (block protection off) has run: esp-storage does it before its first write, the
    /// 4-byte path may come first
    unlocked: bool,
}

impl EspNor {
    fn unlock(&mut self) -> Result<(), ()> {
        if !self.unlocked {
            // SAFETY: the ROM's unlock (write status register, block protection off), in RAM with interrupts off
            // (`esp_storage::ll`); the same call esp-storage makes before its first write
            unsafe { esp_storage::ll::spiflash_unlock() }.map_err(|e| {
                log::error!("flash unlock failed: {e}");
            })?;
            self.unlocked = true;
        }
        Ok(())
    }
}

impl Nor for EspNor {
    fn read3(&mut self, at: u32, out: &mut [u8]) -> Result<(), ()> {
        self.storage.read_nor(at, out).map_err(|_| ())
    }

    fn program3(&mut self, at: u32, data: &[u8]) -> Result<(), ()> {
        self.storage.write_nor(at, data).map_err(|_| ())
    }

    /// `esp-storage`'s erase uses the 64 KB block erase for an aligned 64 KB range.
    fn erase3(&mut self, at: u32, unit: u32) -> Result<(), ()> {
        self.storage.erase(at, at + unit).map_err(|_| ())
    }

    fn read4(&mut self, at: u32, out: &mut [u8]) -> Result<(), ()> {
        spi_nor::read(at, out, self.dummy).map_err(|e| log::error!("4-byte read at {at:#x}: {e:?}"))
    }

    fn program4(&mut self, at: u32, data: &[u8]) -> Result<(), ()> {
        self.unlock()?;
        spi_nor::program(at, data, self.dummy)
            .map_err(|e| log::error!("4-byte program at {at:#x}: {e:?}"))
    }

    fn erase4(&mut self, at: u32, unit: u32) -> Result<(), ()> {
        self.unlock()?;
        spi_nor::erase(at, unit, self.dummy)
            .map_err(|e| log::error!("4-byte erase at {at:#x}: {e:?}"))
    }
}

impl Activate for EspNor {
    /// Select app slot `want` in the OTA data, read back: see `steno_brain_core::ota`.
    fn activate_slot(&mut self, want: u8) -> Result<(), ()> {
        let app = |n: u8| {
            if n == 0 {
                AppPartitionSubType::Ota0
            } else {
                AppPartitionSubType::Ota1
            }
        };
        let mut buf = [0u8; PARTITION_TABLE_MAX_LEN];
        let flash = &mut self.storage;
        let table = partitions::read_partition_table(flash, &mut buf).map_err(|_| ())?;
        let entry = table
            .iter()
            .find(|p| p.raw_type() == DATA && p.raw_subtype() == OTA_DATA)
            .ok_or(())?;
        let mut data = Ota::new(entry.as_flash_region(flash), 2).map_err(|_| ())?;
        let selected = match data.current_app_partition().map_err(|_| ())? {
            AppPartitionSubType::Ota0 => steno_brain_core::ota::Selected::Slot(0),
            AppPartitionSubType::Ota1 => steno_brain_core::ota::Selected::Slot(1),
            _ => steno_brain_core::ota::Selected::Blank,
        };
        let (steps, n) = steno_brain_core::ota::activation(selected, want);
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
}

/// The partitions over the chip, as the updater and the overlay write them.
pub type Data = steno_brain_core::store::Store<EspNor>;

pub struct Store {
    /// What updates and the overlay go through (`session.service`, `overlay::Via`)
    pub data: Data,
    next_vaddr: u32,
    /// The SPI0 cache reads with 4-byte addresses: `None` not tried yet, `Some(false)` refused or failed
    cache_four_byte: Option<bool>,
}

impl Store {
    pub fn new(flash: esp_hal::peripherals::FLASH<'static>) -> Self {
        let mut storage = FlashStorage::new(flash);
        // From the chip's JEDEC id (64 or 128 MB): a table for a bigger chip is cut to what is there
        let capacity = storage.capacity() as u32;
        let (dummy, rom_size) = spi_nor::rom_flash_state();
        log::info!(
            "flash {} MB (the ROM was told {} MB), SPI1 read extra dummy {dummy}",
            capacity >> 20,
            rom_size >> 20
        );
        let mut buf = [0u8; PARTITION_TABLE_MAX_LEN];
        let mut parts = Parts::default();
        if let Ok(table) = partitions::read_partition_table(&mut storage, &mut buf) {
            for p in table.iter() {
                // Raw type and sub-type: `partition_type()` panics on the custom type of dict and lexicon
                let region = Region::new(p.offset(), fitted(p.offset(), p.len(), capacity));
                parts.table.push(region);
                let sub = alloc::format!("{:#04x}", p.raw_subtype());
                match (p.raw_type(), p.raw_subtype()) {
                    (APP, OTA_0) => parts.apps[0] = Some(region),
                    (APP, OTA_1) => parts.apps[1] = Some(region),
                    (LYK_DATA, _) if sub == DICT_SUBTYPE => parts.dict = Some(region),
                    (LYK_DATA, _) if sub == LEXICON_SUBTYPE => parts.lexicon = Some(region),
                    (LYK_DATA, _) if sub == OVERLAY_SUBTYPE => parts.overlay = Some(region),
                    _ => {}
                }
            }
            if parts.overlay.is_none()
                && overlay_free(parts.table.iter().map(|r| (r.offset, r.size)))
            {
                parts.overlay = Some(Region::new(OVERLAY.0, OVERLAY.1));
            }
            log::info!(
                "overlay: {}",
                parts.overlay.map_or_else(
                    || alloc::string::String::from("none (the table overlaps its range)"),
                    |r| alloc::format!("{:#x}, {} KB", r.offset, r.size >> 10)
                )
            );
            if let (Ok(Some(booted)), Some(first)) = (table.booted_partition(), parts.apps[0]) {
                parts.slot = u8::from(booted.offset() != first.offset);
            }
        }
        let mut chip = Chip::new(EspNor {
            storage,
            dummy,
            unlocked: false,
        });
        // 4-byte commands only once they read the table as the ROM does
        let four = capacity > THREE_BYTE_LIMIT && chip.check_four_byte(CHECK_AT);
        log::info!(
            "flash above 16 MB: {}",
            if four {
                "4-byte commands checked (read matches the ROM's), writes on"
            } else if capacity > THREE_BYTE_LIMIT {
                "4-byte read does NOT match the ROM's: no reads or writes above 16 MB"
            } else {
                "none on this chip"
            }
        );
        let mut data = Data::new(parts, chip);
        // The lexicon's two banks: the newest complete one this firmware's solver reads (`partitions::Home`)
        let lexicon = data.select_lexicon(&|head| steno_solver::header_reads(head).is_ok());
        log::info!(
            "lexicon: {:?}, {} KB, generation {}, flags {:#04x} (4: a push cut off, 8: unreadable format, 16: the \
             older one in use, 32: a spare in the other bank)",
            lexicon.home,
            lexicon.len >> 10,
            lexicon.generation,
            lexicon.flags
        );
        Self {
            data,
            next_vaddr: WINDOW_START,
            cache_four_byte: None,
        }
    }

    /// The app slot running (0 or 1).
    pub const fn running_slot(&self) -> u8 {
        self.data.parts.slot
    }

    /// What the start found in the lexicon's banks, for the status (`steno_protocol::dict::solver_flags`).
    pub const fn lexicon_flags(&self) -> u8 {
        self.data.parts.lexicon_open.flags
    }

    /// Reads and writes at and above 16 MB work (the lexicon can be pushed).
    pub fn four_byte(&self) -> bool {
        self.data.four_byte()
    }

    /// The length of the image in a data partition, from its header (`SDCT` total at byte 64, `LYKF` at byte 56),
    /// `None` when the partition is empty or holds something else.
    fn image_len(&self, part: Part) -> Option<u32> {
        let r = self.data.parts.open_region(part)?;
        let mut head = [0u8; 72];
        self.data.read_open(part, 0, &mut head).ok()?;
        let word = |i: usize| {
            u32::from_le_bytes([
                head[i * 4],
                head[i * 4 + 1],
                head[i * 4 + 2],
                head[i * 4 + 3],
            ])
        };
        let len = match (part, &head[..4]) {
            (Part::Dict, b"SDCT") => word(16),
            (Part::Lexicon, b"LYKF") => word(14),
            _ => return None,
        };
        (len > 0 && len <= r.size).then_some(len)
    }

    /// Flash mapped above 16 MB: the SPI0 cache in 4-byte mode (once), then the 64 bytes mapped at `vaddr` (flash
    /// `paddr`, at or above 16 MB) compared with a 4-byte read of the same bytes. `false`: do not use the mapping.
    fn mapping_reads_right(&mut self, vaddr: u32, paddr: u32) -> bool {
        if !self.four_byte() {
            return false;
        }
        if self.cache_four_byte.is_none() {
            // The log line goes out before the switch: if the brain stops here, `brain bootlog` shows it
            log::info!("SPI0 cache: switching to 4-byte reads for the flash above 16 MB");
            let ok = match spi_nor::cache_four_byte() {
                Ok(s) => {
                    log::info!(
                        "SPI0 cache: read command {:#04x} (ctrl {:#010x}), user1 {:#010x} -> {:#010x}, cache_fctrl \
                         {:#010x}{}",
                        s.command,
                        s.ctrl,
                        s.user1_before,
                        s.user1_after,
                        s.fctrl_after,
                        if s.already { ", already set" } else { "" }
                    );
                    true
                }
                Err(e) => {
                    log::error!("SPI0 cache: not switched ({e}): nothing above 16 MB is mapped");
                    false
                }
            };
            self.cache_four_byte = Some(ok);
        }
        if self.cache_four_byte != Some(true) {
            return false;
        }
        let mut want = [0u8; 64];
        if self.data.chip.borrow_mut().read(paddr, &mut want).is_err() {
            return false;
        }
        // SAFETY: the caller has just mapped at least one page at `vaddr` to flash `paddr`, read-only
        let got = unsafe { core::slice::from_raw_parts(vaddr as *const u8, want.len()) };
        if got == want {
            true
        } else {
            log::error!(
                "SPI0 cache: the mapping at {paddr:#x} reads {:02x?}, the flash holds {:02x?}: not used",
                &got[..8],
                &want[..8]
            );
            false
        }
    }

    /// Open a data partition for reading: mapped whole if its image fits `slots` pages of the virtual window, else
    /// through a window of `slots` pages. `None` when it is absent, empty, the window is used up, or it lies above
    /// 16 MB and the cache cannot read there.
    pub fn open(&mut self, part: Part, slots: usize) -> Option<Source> {
        let r = self.data.parts.open_region(part)?;
        let len = self.image_len(part)?;
        let vaddr = self.next_vaddr;
        if vaddr + slots as u32 * PAGE > WINDOW_END {
            return None;
        }
        let pages = len.div_ceil(PAGE);
        let whole = pages as usize <= slots;
        // An image that reaches above 16 MB is checked there (the cache's 4-byte reads)
        let check = (u64::from(r.offset) + u64::from(len) > u64::from(THREE_BYTE_LIMIT))
            .then(|| r.offset.max(THREE_BYTE_LIMIT));
        // Whole: all its pages. Paged: one page in the first slot, the one checked (the window maps its own later)
        let (first, n) = if whole {
            (0, pages)
        } else {
            (check.map_or(0, |c| (c - r.offset) / PAGE), 1)
        };
        // SAFETY (UNVERIFIED on hardware): the virtual range is this partition's share of the window, the
        // physical range is inside the partition, and nothing writes it while mapped (an update reboots after
        // it commits).
        let ok = unsafe {
            let ok =
                Cache_Dbus_MMU_Set(MMU_ACCESS_FLASH, vaddr, r.offset + first * PAGE, 64, n, 0) == 0;
            Cache_Invalidate_Addr(vaddr, n * PAGE);
            ok
        };
        if !ok {
            return None;
        }
        if let Some(c) = check
            && !self.mapping_reads_right(vaddr + (c - r.offset - first * PAGE), c)
        {
            return None;
        }
        self.next_vaddr += slots as u32 * PAGE;
        if whole {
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
        let r = self.data.parts.open_region(part)?;
        if off.checked_add(len)? > r.size {
            return None;
        }
        let first = off / PAGE;
        let pages = (off + len).div_ceil(PAGE) - first;
        let vaddr = self.next_vaddr;
        if vaddr + pages * PAGE > WINDOW_END {
            return None;
        }
        let paddr = r.offset + first * PAGE;
        // SAFETY (UNVERIFIED on hardware): as in `open`: our own share of the virtual range, inside the partition,
        // never written while mapped.
        let ok = unsafe {
            let ok = Cache_Dbus_MMU_Set(MMU_ACCESS_FLASH, vaddr, paddr, 64, pages, 0) == 0;
            Cache_Invalidate_Addr(vaddr, pages * PAGE);
            ok
        };
        if !ok {
            return None;
        }
        // Checked where it reaches above 16 MB
        let top = u64::from(paddr) + u64::from(pages * PAGE);
        if top > u64::from(THREE_BYTE_LIMIT) {
            let c = paddr.max(THREE_BYTE_LIMIT);
            if !self.mapping_reads_right(vaddr + (c - paddr), c) {
                return None;
            }
        }
        self.next_vaddr += pages * PAGE;
        // SAFETY: just mapped, read-only flash, for the rest of the program; `off % PAGE + len` is within the pages.
        Some(unsafe {
            core::slice::from_raw_parts((vaddr + off % PAGE) as *const u8, len as usize)
        })
    }
}
