//! The rescue light gesture: **Fn tapped twice, then pressed again and held**.
//!
//! It lights the Fn layer at a dim floor brightness (`steno_leds::engine::RESCUE_BRIGHTNESS`) for as long as it is
//! held, so the LED keys can be found after the LEDs were turned down or off. A later press in the same quick run does
//! the same.
//!
//! A tap is Fn pressed and released alone (no other key down or pressed meanwhile) within [`TAP_MAX_MS`], the next
//! press within [`TAP_GAP_MS`] of the release. It only watches: no key is delayed or taken, so a plain Fn hold and
//! Fn combos behave as before, and Fn + Space (`rawgesture`) has another key in it, so it never counts.
//!
//! "Fn" is any key whose action turns the Fn layer on while held, on the active keymap, not a place on the board. It
//! reads the physical keys (before the radio and `rawgesture` take chords out).

use crate::keymap::Action;
use crate::keymaps::{Keymap, LAYER_FN};
use crate::keytable::NUM_KEYS;
use crate::ledsvc::resolve;

/// A tap: Fn held for less than this.
pub const TAP_MAX_MS: u32 = 250;
/// The next press of the run comes less than this after the release.
pub const TAP_GAP_MS: u32 = 400;
/// Taps before the press that lights.
pub const TAPS_BEFORE_HOLD: u8 = 2;

const _: () = assert!(NUM_KEYS <= u128::BITS as usize);

/// Key `key`, pressed now with `layers` on, is an Fn key.
pub fn is_fn(map: &Keymap, layers: &[u8], key: usize) -> bool {
    matches!(resolve(map, layers, key), Action::Fn | Action::Mo(LAYER_FN))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FnLight {
    was: [bool; NUM_KEYS],
    /// The keys down that were Fn keys when they went down.
    fns: u128,
    /// Taps in the run so far (stops at [`TAPS_BEFORE_HOLD`]).
    taps: u8,
    /// No other key was down during this Fn press.
    alone: bool,
    pressed_ms: u32,
    released_ms: u32,
    lit: bool,
}

impl Default for FnLight {
    fn default() -> Self {
        Self::new()
    }
}

impl FnLight {
    pub const fn new() -> Self {
        Self {
            was: [false; NUM_KEYS],
            fns: 0,
            taps: 0,
            alone: false,
            pressed_ms: 0,
            released_ms: 0,
            lit: false,
        }
    }

    /// Forget the run and go dark (calibration, a scan failure).
    pub const fn reset(&mut self) {
        *self = Self::new();
    }

    /// Once per scan with the keys that are down; `is_fn` is asked about keys that just went down. True while the
    /// rescue light is wanted.
    pub fn scan(
        &mut self,
        down: &[bool; NUM_KEYS],
        is_fn: impl Fn(usize) -> bool,
        now_ms: u32,
    ) -> bool {
        if *down == self.was {
            return self.lit;
        }
        let fn_before = self.fns != 0;
        let mut new_other = false;
        let mut other_down = false;
        for (i, (&d, &w)) in down.iter().zip(&self.was).enumerate() {
            let b = 1u128 << i;
            if !d {
                self.fns &= !b;
                continue;
            }
            if !w {
                if is_fn(i) {
                    self.fns |= b;
                } else {
                    new_other = true;
                }
            }
            other_down |= self.fns & b == 0;
        }
        self.was = *down;
        let fn_now = self.fns != 0;
        if new_other {
            self.taps = 0;
            self.alone = false;
        }
        if fn_now && !fn_before {
            self.alone = !other_down;
            if !self.alone || now_ms.wrapping_sub(self.released_ms) >= TAP_GAP_MS {
                self.taps = 0;
            }
            self.pressed_ms = now_ms;
            self.lit = self.taps >= TAPS_BEFORE_HOLD;
        } else if !fn_now && fn_before {
            if self.alone && now_ms.wrapping_sub(self.pressed_ms) < TAP_MAX_MS {
                self.taps = (self.taps + 1).min(TAPS_BEFORE_HOLD);
                self.released_ms = now_ms;
            } else {
                self.taps = 0;
            }
            self.lit = false;
        }
        self.lit
    }
}
