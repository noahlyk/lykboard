//! Automatic transmit power for the keyboard.
//!
//! Up when the link is losing packets that more power could save, back down when it is clean again. The configured power (`settings::Settings::tx_power`, default 0 dBm) is the floor; the
//! ceiling is +8 dBm.
//!
//! The only signal is the share of exchanges that got no answer while the link is up (the dongle has not been lost: that
//! is not a power problem). A window of `WINDOW` exchanges with `RAISE_AT` or more failures raises the power one step;
//! `CLEAN_WINDOWS` windows in a row with at most `LOWER_AT` failures lower it one step. Loss that is not about margin
//! (an interferer on the channel, a burst) is not helped by power, so the rule is slow to raise (a full window) and
//! the channel logic (`channels`) gets to act first: it moves the link when the channel is the problem.

use crate::uart::TxPower;

const WINDOW: u8 = 64;
const RAISE_AT: u8 = 10;
const LOWER_AT: u8 = 1;
const CLEAN_WINDOWS: u8 = 4;

/// The ladder in dBm order.
const LADDER: [TxPower; 5] = [
    TxPower::Minus8,
    TxPower::Minus4,
    TxPower::Dbm0,
    TxPower::Plus4,
    TxPower::Plus8,
];

const fn step_of(p: TxPower) -> u8 {
    match p {
        TxPower::Minus8 => 0,
        TxPower::Minus4 => 1,
        TxPower::Dbm0 => 2,
        TxPower::Plus4 => 3,
        TxPower::Plus8 => 4,
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TxAuto {
    seen: u8,
    failed: u8,
    clean: u8,
    /// Steps above the configured power.
    boost: u8,
}

impl TxAuto {
    pub const fn new() -> Self {
        Self {
            seen: 0,
            failed: 0,
            clean: 0,
            boost: 0,
        }
    }

    /// The power to use now, given the configured one.
    pub fn power(&self, configured: TxPower) -> TxPower {
        LADDER[(step_of(configured) + self.boost).min(4) as usize]
    }

    /// Steps above the configured power at the moment.
    pub const fn boost(&self) -> u8 {
        self.boost
    }

    /// One exchange: whether it was answered, and whether the link is up (a link that is down is not a power matter).
    pub fn note(&mut self, answered: bool, link_up: bool) {
        if !link_up {
            *self = Self {
                boost: self.boost,
                ..Self::new()
            };
            return;
        }
        self.seen += 1;
        if !answered {
            self.failed += 1;
        }
        if self.seen < WINDOW {
            return;
        }
        if self.failed >= RAISE_AT {
            self.boost = (self.boost + 1).min(4);
            self.clean = 0;
        } else if self.failed <= LOWER_AT {
            self.clean += 1;
            if self.clean >= CLEAN_WINDOWS && self.boost > 0 {
                self.boost -= 1;
                self.clean = 0;
            }
        } else {
            self.clean = 0;
        }
        self.seen = 0;
        self.failed = 0;
    }
}
