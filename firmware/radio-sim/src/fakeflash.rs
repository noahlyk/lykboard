//! A fake nRF52840 flash with two settings pages, to cut the power at every step of a save.
//!
//! The save and load logic is the real `radio_link::settings::{save, load}` (the firmware calls the same functions); only
//! the flash under it is a model (erase and write are steps; a cut leaves junk in the page being erased or the word being
//! written).

use radio_link::settings::{self, LEN, Settings, Slot};

use crate::rng::Rng;

pub const PAGE: usize = 4096;
/// The NVMC writes 32-bit words.
const WORD: usize = 4;

#[derive(Debug, PartialEq, Eq)]
pub struct PowerLoss;

pub struct FakeFlash {
    pub pages: [[u8; PAGE]; 2],
    /// Steps left before the power goes; `None`: never.
    pub budget: Option<u64>,
    pub steps_done: u64,
    /// Where the running firmware believes the newest record is (RAM: lost at a power cut, rebuilt by `reboot`).
    pub slot: Slot,
    rng: Rng,
}

impl FakeFlash {
    pub fn blank(seed: u64) -> Self {
        Self {
            pages: [[0xFF; PAGE]; 2],
            budget: None,
            steps_done: 0,
            slot: Slot { page: 1, seq: 0 },
            rng: Rng::new(seed),
        }
    }

    fn step(&mut self) -> Result<(), PowerLoss> {
        self.steps_done += 1;
        match &mut self.budget {
            Some(0) => Err(PowerLoss),
            Some(n) => {
                *n -= 1;
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// An erase takes one step; cut in the middle it leaves the page in an undefined state (random bytes).
    pub fn erase(&mut self, page: usize) -> Result<(), PowerLoss> {
        if self.step().is_err() {
            let mut junk = [0u8; PAGE];
            self.rng.fill(&mut junk);
            // some bits are already erased, some are not
            for (b, j) in self.pages[page].iter_mut().zip(junk) {
                *b = if j & 1 == 0 { 0xFF } else { *b & j };
            }
            return Err(PowerLoss);
        }
        self.pages[page] = [0xFF; PAGE];
        Ok(())
    }

    /// One step per word; a write only clears bits.
    pub fn write(&mut self, page: usize, data: &[u8]) -> Result<(), PowerLoss> {
        for (i, w) in data.chunks(WORD).enumerate() {
            if self.step().is_err() {
                // the word in progress holds anything
                let mut junk = [0u8; WORD];
                self.rng.fill(&mut junk);
                for (j, b) in w.iter().enumerate() {
                    self.pages[page][i * WORD + j] &= *b & junk[j] | !junk[j] & *b;
                }
                return Err(PowerLoss);
            }
            for (j, b) in w.iter().enumerate() {
                self.pages[page][i * WORD + j] &= *b;
            }
        }
        Ok(())
    }

    /// `radio_link::settings::save`: the real code, on the fake pages.
    pub fn save(&mut self, s: &Settings) -> Result<(), PowerLoss> {
        let mut at = self.slot;
        let cell = std::cell::RefCell::new(&mut *self);
        let r = settings::save(
            |p| cell.borrow_mut().erase(p),
            |p, b| cell.borrow_mut().write(p, b),
            s,
            &mut at,
        );
        if r.is_ok() {
            self.slot = at;
        }
        r
    }

    /// `radio_link::settings::load` on the pages as they are (what the chip reads after a power-up). Does not touch the
    /// slot the running firmware remembers: `reboot` does.
    pub fn load(&self) -> Settings {
        settings::load(|p, out| out.copy_from_slice(&self.pages[p][..LEN])).0
    }

    /// A power-up: the settings, and the RAM state (where the newest record is) rebuilt from the pages.
    pub fn reboot(&mut self) -> Settings {
        let (s, slot) = settings::load(|p, out| out.copy_from_slice(&self.pages[p][..LEN]));
        self.slot = slot;
        s
    }

    /// Steps one save takes (one erase and 24 words).
    pub const fn save_steps() -> u64 {
        1 + (LEN / WORD) as u64
    }
}
