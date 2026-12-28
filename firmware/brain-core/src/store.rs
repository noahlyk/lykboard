//! What an update writes through: the partitions found on the flash ([`Parts`]) over the chip ([`Chip`]), as the
//! [`update::Flash`] the updater and the overlay use. The brain's glue gives it a [`Nor`] (the ROM routines below 16
//! MB, its own 4-byte SPI1 commands above) and the one thing it cannot do here, making a new app slot the boot slot
//! ([`Activate`]); the tests give it a chip in RAM.
//!
//! Every write and erase is placed by [`Parts::place`]: inside its partition and clear of the others, or refused.

use crate::nor::{BLOCK, Chip, Nor, SECTOR};
use crate::partitions::Parts;
use crate::update;
use core::cell::RefCell;
use steno_protocol::link::Part;

/// Making a written app slot the next boot (the OTA data, `esp-bootloader-esp-idf` on the brain).
pub trait Activate {
    /// Select app slot `slot` (0 or 1) for the next boot; `Ok` only when the OTA data reads back so.
    fn activate_slot(&mut self, slot: u8) -> Result<(), ()>;
}

/// Partitions over the chip.
pub struct Store<N> {
    pub parts: Parts,
    /// In a `RefCell`: the update trait reads through `&self`, the chip needs `&mut`
    pub chip: RefCell<Chip<N>>,
}

impl<N: Nor + Activate> Store<N> {
    pub const fn new(parts: Parts, chip: Chip<N>) -> Self {
        Self {
            parts,
            chip: RefCell::new(chip),
        }
    }

    /// Whether the chip takes 4-byte commands (checked at start: [`Chip::check_four_byte`]).
    pub fn four_byte(&self) -> bool {
        self.chip.borrow().four_byte()
    }

    fn erase_unit(&mut self, part: Part, offset: u32, unit: u32) -> Result<(), ()> {
        let at = self.parts.place(part, offset, unit).ok_or(())?;
        self.chip.get_mut().erase(at, unit)
    }
}

impl<N: Nor + Activate> update::Flash for Store<N> {
    const SECTOR: u32 = SECTOR;
    /// The 64 KB block erase where the image covers a whole aligned block (about 150 ms, 2 s worst case, where 16
    /// sector erases take about 800 ms typical: W25Q01JV tSE 50 ms, tBE2 150 ms).
    const BLOCK: u32 = BLOCK;

    fn capacity(&self, part: Part) -> u32 {
        self.parts.capacity(part, self.four_byte())
    }

    /// The lexicon lies above 16 MB: writable only with 4-byte commands.
    fn writable(&self, part: Part) -> bool {
        part != Part::Lexicon || self.four_byte()
    }

    fn erase(&mut self, part: Part, offset: u32) -> Result<(), ()> {
        self.erase_unit(part, offset, SECTOR)
    }

    fn erase_block(&mut self, part: Part, offset: u32) -> Result<(), ()> {
        self.erase_unit(part, offset, BLOCK)
    }

    fn write(&mut self, part: Part, offset: u32, data: &[u8]) -> Result<(), ()> {
        let at = self
            .parts
            .place(part, offset, data.len() as u32)
            .ok_or(())?;
        self.chip.get_mut().write(at, data)
    }

    fn read(&self, part: Part, offset: u32, out: &mut [u8]) -> Result<(), ()> {
        let r = self.parts.region(part).ok_or(())?;
        if u64::from(offset) + out.len() as u64 > u64::from(r.size) {
            return Err(());
        }
        self.chip.borrow_mut().read(r.offset + offset, out)
    }

    fn activate(&mut self, part: Part, _version: u32) -> Result<(), ()> {
        match part {
            // The slot that was written ([`Parts::region`]), selected explicitly: see `crate::ota`
            Part::Image => {
                let slot = crate::ota::target(self.parts.slot);
                self.chip.get_mut().nor.activate_slot(slot)
            }
            // Data partitions are opened (and checked) at the next boot
            _ => Ok(()),
        }
    }

    fn overlay_len(&self) -> u32 {
        self.parts.overlay.map_or(0, |r| r.size)
    }

    fn overlay_read(&self, offset: u32, out: &mut [u8]) -> Result<(), ()> {
        let at = self
            .parts
            .overlay_place(offset, out.len() as u32)
            .ok_or(())?;
        self.chip.borrow_mut().read(at, out)
    }

    fn overlay_write(&mut self, offset: u32, data: &[u8]) -> Result<(), ()> {
        if !offset.is_multiple_of(4) {
            return Err(());
        }
        let at = self
            .parts
            .overlay_place(offset, data.len() as u32)
            .ok_or(())?;
        self.chip.get_mut().write(at, data)
    }

    fn overlay_erase(&mut self, offset: u32) -> Result<(), ()> {
        let at = self.parts.overlay_place(offset, SECTOR).ok_or(())?;
        self.chip.get_mut().erase(at, SECTOR)
    }
}
