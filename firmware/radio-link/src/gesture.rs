//! `Fn+Space` on the physical keys, held: what a program needs before it may write the pair key or open Bluetooth
//! pairing.
//!
//! It reads the travel of two keys by their place on the board, before any keymap: a keymap changed over USB can
//! neither fake it nor move it. A short press of the same two keys selects the dongle.

use steno_common::keytable::{NUM_KEYS, key_index};

/// The keys printed as Fn and Space.
pub const FN_KEY: &str = "R6C11";
pub const SPACE_KEY: &str = "T1";
/// How long both are held ...
pub const CONFIRM_HOLD_MS: u32 = 2000;
/// ... and how long that then allows one command.
pub const CONFIRM_WINDOW_MS: u32 = 10_000;
/// Travel (thousandths) from which one of the two counts as pressed.
const PRESSED: u16 = 400;

fn down(travel: &[u16; NUM_KEYS], id: &str) -> bool {
    key_index(id).is_some_and(|i| travel[i] >= PRESSED)
}

#[derive(Clone, Copy, Debug, Default)]
enum Keys {
    #[default]
    Up,
    Since(u32),
    /// Held long enough, not let go yet.
    Done,
    /// The press was used for something else (the raw profile's gesture): it selects nothing when let go.
    Spent,
}

#[derive(Clone, Copy, Debug)]
pub struct Confirm {
    keys: Keys,
    armed_at: Option<u32>,
}

impl Default for Confirm {
    fn default() -> Self {
        Self::new()
    }
}

impl Confirm {
    pub const fn new() -> Self {
        Self {
            keys: Keys::Up,
            armed_at: None,
        }
    }

    /// Neither key was down at the last scan and no confirmation is armed: a scan with Fn up changes nothing.
    pub const fn idle(&self) -> bool {
        matches!(self.keys, Keys::Up) && self.armed_at.is_none()
    }

    /// The physical Fn key is down.
    pub fn fn_down(travel: &[u16; NUM_KEYS]) -> bool {
        down(travel, FN_KEY)
    }

    /// The Fn + Space press that is going on was used up by the raw profile's gesture (`steno_common::rawgesture`):
    /// letting go of it must not select the dongle (and it arms no pair/forget confirmation).
    pub const fn consume(&mut self) {
        self.keys = Keys::Spent;
    }

    /// Call every scan. True when both were let go before the hold was complete.
    pub fn scan(&mut self, travel: &[u16; NUM_KEYS], now: u32) -> bool {
        let both = Self::fn_down(travel) && down(travel, SPACE_KEY);
        if self
            .armed_at
            .is_some_and(|t| now.wrapping_sub(t) >= CONFIRM_WINDOW_MS)
        {
            self.armed_at = None;
        }
        match self.keys {
            Keys::Up if both => self.keys = Keys::Since(now),
            Keys::Since(_) if !both => {
                self.keys = Keys::Up;
                return true;
            }
            Keys::Since(t) if now.wrapping_sub(t) >= CONFIRM_HOLD_MS => {
                self.keys = Keys::Done;
                self.armed_at = Some(now);
            }
            Keys::Spent if !Self::fn_down(travel) && !down(travel, SPACE_KEY) => {
                self.keys = Keys::Up;
            }
            // one of the two still down: not a new hold yet
            Keys::Done if !Self::fn_down(travel) && !down(travel, SPACE_KEY) => {
                self.keys = Keys::Up;
            }
            _ => {}
        }
        false
    }

    /// Whether the gesture was just made; uses it up.
    pub fn take(&mut self, now: u32) -> bool {
        self.armed_at
            .take()
            .is_some_and(|t| now.wrapping_sub(t) < CONFIRM_WINDOW_MS)
    }
}
