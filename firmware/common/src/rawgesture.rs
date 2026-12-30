//! The gesture that enters and leaves the raw profile: **Fn + Space, tapped three times in a row** to enter, one
//! Fn + Space to leave.
//!
//! "In a row" is a plain counter, no clock: every Fn + Space tap counts one, any other key going down sets it back
//! to 0 (the Fn key itself does not count as another key, so Fn can be let go and pressed again between taps).
//! Entering and leaving both set the counter to 0, so three more taps are needed to enter again.
//!
//! It reads the physical keys by their place on the board (like `steno_radio_link::gesture`, whose Fn + Space chord
//! it shares), before any keymap, so no keymap can lose it. Fn + Space is also the wireless "the dongle is the live
//! host" chord: outside raw that chord keeps working (it does nothing the third time, `Tap::Enter` is the one that
//! is taken), and in raw it leaves raw instead (`Tap::Leave`); a keyboard live on Bluetooth switches to the dongle
//! at the first tap of the three.

use crate::keytable::{NUM_KEYS, key_index};

/// The keys printed as Fn and Space (the same two as the radio chord).
pub const FN_ID: &str = "R6C11";
pub const SPACE_ID: &str = "T1";
/// Taps in a row that enter raw.
pub const TAPS_TO_ENTER: u8 = 3;

const FN: usize = match key_index(FN_ID) {
    Some(k) => k,
    None => panic!("no Fn key in pcb/layout.json"),
};
/// The Fn key's index.
pub const FN_KEY: usize = FN;
const SPACE: usize = match key_index(SPACE_ID) {
    Some(k) => k,
    None => panic!("no Space key in pcb/layout.json"),
};

/// Fn + Space is the gesture's, not a space: takes Space out of `down` while Fn is down.
///
/// The wireless build's radio does this for every Fn + thumb chord (`app` `RadioKeys`); this is the same for a
/// wired-only build and the tests.
pub const fn without_fn_space(down: &mut [bool; NUM_KEYS]) {
    if down[FN] {
        down[SPACE] = false;
    }
}

/// What a scan's keys made of the gesture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tap {
    /// Nothing for the board to do.
    None,
    /// The third tap in a row, outside raw: enter raw. The tap is used up (the wireless dongle chord must not
    /// also act on it).
    Enter,
    /// A tap while in raw: leave raw. Used up as well.
    Leave,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawGesture {
    count: u8,
    was: [bool; NUM_KEYS],
}

impl Default for RawGesture {
    fn default() -> Self {
        Self::new()
    }
}

impl RawGesture {
    pub const fn new() -> Self {
        Self {
            count: 0,
            was: [false; NUM_KEYS],
        }
    }

    /// Taps counted so far (0 to `TAPS_TO_ENTER - 1`).
    pub const fn count(&self) -> u8 {
        self.count
    }

    /// Forget the count (a reset, recovery).
    pub const fn reset(&mut self) {
        self.count = 0;
    }

    /// Once per scan with the keys that are down (physical keys, after the rapid-trigger engine). `in_raw`: the
    /// raw profile is the one running.
    pub fn scan(&mut self, down: &[bool; NUM_KEYS], in_raw: bool) -> Tap {
        let mut other = false;
        for (i, (&d, &w)) in down.iter().zip(&self.was).enumerate() {
            if d && !w && i != FN && i != SPACE {
                other = true;
            }
        }
        // Fn and Space both down, and they were not both down at the scan before: a tap (either key may land last)
        let both = down[FN] && down[SPACE];
        let tap = both && !(self.was[FN] && self.was[SPACE]);
        // a Space pressed without Fn is another key
        let plain_space = down[SPACE] && !self.was[SPACE] && !both;
        self.was = *down;
        if other || plain_space {
            self.count = 0;
        }
        if !tap {
            return Tap::None;
        }
        if in_raw {
            self.count = 0;
            return Tap::Leave;
        }
        self.count += 1;
        if self.count >= TAPS_TO_ENTER {
            self.count = 0;
            Tap::Enter
        } else {
            Tap::None
        }
    }
}
