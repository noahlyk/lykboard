//! The brain's flash: the partition table (ESP-IDF format, `partitions.csv`), the A/B app slots through
//! `esp-bootloader-esp-idf`'s OTA data, and the two data partitions mapped into the data address space so the
//! engine and the solver read them in place.
//!
//! NOT COMPILED, and the mapping is the riskiest part: it uses the ROM's `Cache_Dbus_MMU_Set` (ESP-IDF
//! `rom/cache.h`, ESP32-S3) on a virtual range esp-hal does not use for rodata or PSRAM. The ESP32-S3's MMU has
//! 512 pages of 64 KB for code, rodata and PSRAM together (32 MB); with 8 MB of PSRAM mapped there is not room
//! for the 8 MB dictionary and a 30+ MB lexicon at once (firmware/docs/solver-bench.md, "Flash and address
//! space"). `map` maps what fits and returns `None` for the rest.

use esp_bootloader_esp_idf::ota_updater::OtaUpdater;
use esp_bootloader_esp_idf::partitions::{self, PARTITION_TABLE_MAX_LEN};
use esp_hal::flash::{Config, Flash};
use steno_brain_core::partitions::{DICT_SUBTYPE, LEXICON_SUBTYPE};
use steno_protocol::link::Part;

/// First virtual address the data partitions are mapped at, and the end of the window (64 KB pages). Above
/// esp-hal's rodata and PSRAM mappings: to be checked against the linker script and `esp_hal::psram` on hardware.
const VADDR_START: u32 = 0x3D00_0000;
const VADDR_END: u32 = 0x3E00_0000;
const PAGE: u32 = 0x1_0000;

unsafe extern "C" {
    /// ESP32-S3 ROM: map `num` pages of `psize` bytes from physical flash `paddr` at virtual `vaddr` on the data bus.
    fn Cache_Dbus_MMU_Set(ext_ram: u32, vaddr: u32, paddr: u32, psize: u32, num: u32, fixed: u32) -> i32;
}

/// Where a partition is: offset and size in flash.
#[derive(Clone, Copy)]
struct Region {
    offset: u32,
    size: u32,
}

pub struct Store {
    flash: Flash<'static>,
    dict: Option<Region>,
    lexicon: Option<Region>,
    next_vaddr: u32,
    slot: u8,
}

impl Store {
    pub fn new(flash: esp_hal::peripherals::FLASH<'static>) -> Self {
        let mut flash = Flash::new(flash, Config::default()).expect("the flash");
        let mut buf = [0u8; PARTITION_TABLE_MAX_LEN];
        let (mut dict, mut lexicon) = (None, None);
        let mut slot = 0;
        if let Ok(table) = partitions::read_partition_table(&mut flash, &mut buf) {
            for p in table.iter() {
                let sub = alloc::format!("{:#04x}", p.raw_subtype());
                let region = Some(Region { offset: p.offset(), size: p.len() });
                if sub == DICT_SUBTYPE {
                    dict = region;
                } else if sub == LEXICON_SUBTYPE {
                    lexicon = region;
                }
            }
            if let Ok(Some(booted)) = table.booted_partition() {
                slot = u8::from(booted.offset() != 0x2_0000);
            }
        }
        Self { flash, dict, lexicon, next_vaddr: VADDR_START, slot }
    }

    /// The app slot running (0 or 1).
    pub const fn running_slot(&self) -> u8 {
        self.slot
    }

    fn region(&self, part: Part) -> Option<Region> {
        match part {
            Part::Dict => self.dict,
            Part::Lexicon => self.lexicon,
            Part::Image => None,
        }
    }

    /// Map a data partition read-only and return it as bytes; `None` when it is absent or does not fit the window.
    pub fn map(&mut self, part: Part) -> Option<&'static [u8]> {
        let r = self.region(part)?;
        let pages = r.size.div_ceil(PAGE);
        let vaddr = self.next_vaddr;
        if vaddr + pages * PAGE > VADDR_END {
            return None;
        }
        // SAFETY: the virtual range is reserved for these mappings (see VADDR_START), the physical range is a whole
        // partition, and nothing writes it while mapped (an update reboots after it commits).
        let ok = unsafe { Cache_Dbus_MMU_Set(0, vaddr, r.offset, 64, pages, 0) } == 0;
        if !ok {
            return None;
        }
        self.next_vaddr += pages * PAGE;
        // SAFETY: just mapped, `r.size` bytes, read-only flash, for the rest of the program.
        Some(unsafe { core::slice::from_raw_parts(vaddr as *const u8, r.size as usize) })
    }
}

impl steno_brain_core::update::Flash for Store {
    const SECTOR: u32 = 4096;

    fn capacity(&self, part: Part) -> u32 {
        match part {
            Part::Image => 0x30_0000,
            _ => self.region(part).map_or(0, |r| r.size),
        }
    }

    fn erase(&mut self, part: Part, offset: u32) -> Result<(), ()> {
        let base = self.base(part)?;
        self.flash.erase(base + offset, base + offset + Self::SECTOR).map_err(|_| ())
    }

    fn write(&mut self, part: Part, offset: u32, data: &[u8]) -> Result<(), ()> {
        // The driver writes words from DRAM at 4-byte aligned offsets: pad the last word with erased bytes
        let base = self.base(part)?;
        let mut words = [0xFFFF_FFFFu32; 64];
        for (i, chunk) in data.chunks(256).enumerate() {
            let n = chunk.len().div_ceil(4);
            words[..n].fill(0xFFFF_FFFF);
            for (w, b) in words.iter_mut().zip(chunk.chunks(4)) {
                let mut bytes = [0xFF; 4];
                bytes[..b.len()].copy_from_slice(b);
                *w = u32::from_le_bytes(bytes);
            }
            self.flash.write(base + offset + (i * 256) as u32, &words[..n]).map_err(|_| ())?;
        }
        Ok(())
    }

    fn read(&self, part: Part, offset: u32, out: &mut [u8]) -> Result<(), ()> {
        let base = self.base(part)?;
        let mut words = [0u32; 64];
        for (i, chunk) in out.chunks_mut(256).enumerate() {
            let n = chunk.len().div_ceil(4);
            self.flash.read(base + offset + (i * 256) as u32, &mut words[..n]).map_err(|_| ())?;
            for (b, w) in chunk.chunks_mut(4).zip(&words[..n]) {
                b.copy_from_slice(&w.to_le_bytes()[..b.len()]);
            }
        }
        Ok(())
    }

    fn activate(&mut self, part: Part, _version: u32) -> Result<(), ()> {
        match part {
            Part::Image => {
                let mut buf = [0u8; PARTITION_TABLE_MAX_LEN];
                let mut ota = OtaUpdater::new(&mut self.flash, &mut buf).map_err(|_| ())?;
                ota.activate_next_partition().map_err(|_| ())
            }
            // Data partitions are opened (and checked) at the next boot
            _ => Ok(()),
        }
    }
}

impl Store {
    /// The flash offset an update of `part` writes at: the app slot not running, or the data partition.
    fn base(&self, part: Part) -> Result<u32, ()> {
        match part {
            Part::Image => Ok(if self.slot == 0 { 0x32_0000 } else { 0x2_0000 }),
            _ => self.region(part).map(|r| r.offset).ok_or(()),
        }
    }
}
