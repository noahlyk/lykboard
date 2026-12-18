//! A fake nRF52840 flash with two settings pages, to cut the power at every step of a save.
//!
//! This repeats the order of `radio-fw/nrf/src/store.rs` and the receiver's `save` (erase page 0, write it, erase page 1,
//! write it) and its `load` (the first page that reads as something other than defaults); the real code runs only on
//! the chip, so this is a model of it, not a test of it. The record format is the real `radio_link::settings`.

use radio_link::settings::{LEN, Settings};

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
    rng: Rng,
}

impl FakeFlash {
    pub fn blank(seed: u64) -> Self {
        Self {
            pages: [[0xFF; PAGE]; 2],
            budget: None,
            steps_done: 0,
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

    pub fn save(&mut self, s: &Settings) -> Result<(), PowerLoss> {
        let b = s.serialize();
        for page in 0..2 {
            self.erase(page)?;
            self.write(page, &b)?;
        }
        Ok(())
    }

    pub fn load(&self) -> Settings {
        for p in &self.pages {
            let mut b = [0u8; LEN];
            b.copy_from_slice(&p[..LEN]);
            let s = Settings::deserialize(&b);
            if s != Settings::default() {
                return s;
            }
        }
        Settings::default()
    }

    /// Steps one save takes (erase, 24 words, erase, 24 words).
    pub const fn save_steps() -> u64 {
        2 * (1 + (LEN / WORD) as u64)
    }
}
