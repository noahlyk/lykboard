//! What an update writes through: the partitions found on the flash ([`Parts`]) over the chip ([`Chip`]), as the
//! [`update::Flash`] the updater and the overlay use. The brain's glue gives it a [`Nor`] (the ROM routines below 16
//! MB, its own 4-byte SPI1 commands above) and the one thing it cannot do here, making a new app slot the boot slot
//! ([`Activate`]); the tests give it a chip in RAM.
//!
//! Every write and erase is placed by [`Parts::place`]: inside its partition and clear of the others, or refused.

use crate::nor::{BLOCK, Chip, Nor, SECTOR};
use crate::partitions::{
    Home, LEXICON_HEAD, LexiconOpen, Parts, bank_generation, bank_head, bank_trailer, may_write,
};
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

    /// Read what the start opens of `part` ([`Parts::open_region`]: the lexicon bank in use, not the one an update
    /// writes).
    pub fn read_open(&self, part: Part, offset: u32, out: &mut [u8]) -> Result<(), ()> {
        let r = self.parts.open_region(part).ok_or(())?;
        if u64::from(offset) + out.len() as u64 > u64::from(r.size) {
            return Err(());
        }
        self.chip.borrow_mut().read(r.offset + offset, out)
    }

    /// Choose the lexicon to open, at the start (before anything maps it): of the complete images in the two banks
    /// ([`Home`]) the newest that `reads` accepts (the solver's check of an image's first bytes: its format), else
    /// the newest; an image over both banks when the first one's header says so. What was found is kept
    /// ([`Parts::lexicon_open`], with the flags for the status) and returned.
    pub fn select_lexicon(&mut self, reads: &dyn Fn(&[u8; LEXICON_HEAD]) -> bool) -> LexiconOpen {
        use steno_protocol::dict::solver_flags as f;
        let mut open = LexiconOpen::default();
        self.parts.lexicon_open = open;
        let Some(part) = self.parts.lexicon else {
            return open;
        };
        let (bank, cap) = (
            self.parts.lexicon_bank_size(),
            self.parts.lexicon_bank_capacity(),
        );
        let chip = self.chip.get_mut();
        // A bank's head (complete, cut), whether the solver reads it, and its generation
        let mut look = |at: u32, limit: u32, trailer: Option<u32>| {
            let mut head = [0u8; LEXICON_HEAD];
            if chip.read(at, &mut head).is_err() {
                return (None, false, false, 0);
            }
            let found = bank_head(&head, limit);
            let mut t = [0u8; 8];
            let generation = match trailer {
                Some(at) if chip.read(at, &mut t).is_ok() => bank_generation(&t),
                _ => 0,
            };
            (
                found.complete,
                found.cut,
                found.complete.is_some() && reads(&head),
                generation,
            )
        };
        // An image longer than a bank lies over both, from the partition's start
        let whole = look(part.offset, part.size, None);
        if let Some(len) = whole.0
            && len > cap
        {
            open.home = Some(Home::Whole);
            open.len = len;
            if !whole.2 {
                open.flags |= f::LEXICON_UNREADABLE;
            }
            self.parts.lexicon_open = open;
            return open;
        }
        let trailer = |b: u32| part.offset + b * bank + bank - SECTOR;
        let banks = if bank == 0 {
            [whole, (None, false, false, 0)]
        } else {
            [
                look(part.offset, cap, Some(trailer(0))),
                look(part.offset + bank, cap, Some(trailer(1))),
            ]
        };
        // The newest complete one (bank 0 on a tie), and the newest the solver reads
        let newest = |want_reads: bool| {
            let pick = |b: usize| banks[b].0.is_some() && (banks[b].2 || !want_reads);
            match (pick(0), pick(1)) {
                (true, true) => Some(usize::from(banks[1].3 > banks[0].3)),
                (true, false) => Some(0),
                (false, true) => Some(1),
                (false, false) => None,
            }
        };
        let Some(latest) = newest(false) else {
            if banks[0].1 || banks[1].1 {
                open.flags |= f::LEXICON_CUT;
            }
            self.parts.lexicon_open = open;
            return open;
        };
        let chosen = newest(true).unwrap_or(latest);
        open.home = Some(Home::Bank(chosen as u8));
        open.len = banks[chosen].0.unwrap_or(0);
        open.generation = banks[latest].3;
        if !banks[chosen].2 {
            open.flags |= f::LEXICON_UNREADABLE;
        }
        if chosen != latest {
            open.flags |= f::LEXICON_OLDER;
        }
        if banks[1 - chosen].0.is_some() {
            open.flags |= f::LEXICON_SPARE;
        }
        if chosen == 1 {
            open.flags |= f::LEXICON_BANK1;
        }
        self.parts.lexicon_open = open;
        open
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

    fn prepare(&self, part: Part, size: u32) {
        if part == Part::Lexicon {
            self.parts.aim_lexicon(size);
        }
    }

    fn in_place(&self, part: Part) -> bool {
        part != Part::Lexicon || self.parts.lexicon_in_place()
    }

    /// A lexicon bank's generation, one more than the newest bank's, into its last sector: with the magic that
    /// comes next, the start opens this bank.
    fn seal(&mut self, part: Part) -> Result<(), ()> {
        if part != Part::Lexicon || self.parts.lexicon_target.get() == Home::Whole {
            return Ok(());
        }
        let (bank, entry) = (
            self.parts.region(part).ok_or(())?,
            self.parts.lexicon.ok_or(())?,
        );
        let at = bank.offset + bank.size - SECTOR;
        if !may_write(entry, &self.parts.table, at, SECTOR) {
            return Err(());
        }
        let trailer = bank_trailer(self.parts.lexicon_open.generation.wrapping_add(1));
        let chip = self.chip.get_mut();
        chip.erase(at, SECTOR)?;
        chip.write(at, &trailer)?;
        let mut read = [0u8; 8];
        chip.read(at, &mut read)?;
        if read == trailer { Ok(()) } else { Err(()) }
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
