//! The steno profile's look: only the steno keys are lit, and the stroke being built stands out.
//!
//! - Keys the steno map does not use are **off**. Layer hints, Caps Lock, calibration, alerts, tests and the depth
//!   view draw over that as over any base (`engine`).
//! - At rest the steno keys glow dim, grouped by [`StenoKeys`]: consonants in the slot's colour, vowels bluer, star
//!   and join whiter, the number keys in the slot's colour but dimmer still (they are the largest group).
//! - A **stroke** is every steno key that was down from the first key down until all of them are up. Its keys are
//!   [`CHORD`] white at the full brightness while it is built, a key that has come up again included. When the last
//!   key is up they stay for [`HOLD_MS`], then fade back to rest over [`FADE_MS`]; a new stroke cancels that.
//!
//! Which keys are steno keys is not known here: `steno_hands::lights` builds [`StenoKeys`] from the firmware's steno
//! map. With none set ([`StenoKeys::EMPTY`]) the steno slot looks like every other slot.

use crate::color::{Rgb, mul};
use crate::config::LedConfig;
use crate::engine::{CalState, Layer, Mask};

/// The profile slot this look belongs to (`profile::STENO_SLOT`).
pub const STENO_SLOT: u8 = 2;
/// Level (of 255, before the brightness) of a resting consonant, vowel or star key: about 22 %.
pub const IDLE_LEVEL: u8 = 56;
/// ... and of a resting number key.
pub const NUMBER_LEVEL: u8 = 44;
/// A key in the stroke.
pub const CHORD: Rgb = Rgb::WHITE;
/// A sent stroke stays fully lit this long ...
pub const HOLD_MS: u32 = 80;
/// ... then fades back to rest over this long.
pub const FADE_MS: u32 = 220;
/// Vowels: the slot colour mixed this far towards blue.
const VOWEL_TINT: (Rgb, u8) = (Rgb::new(0, 60, 255), 200);
/// Star and join: the slot colour mixed this far towards white.
const STAR_TINT: (Rgb, u8) = (Rgb::WHITE, 180);

/// The steno keys as LEDs, by group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct StenoKeys {
    /// `S- T- K- P- W- H- R-` and `-F -R -P -B -L -G -T -S -D -Z`.
    pub consonant: Mask,
    /// `A O E U` and the vowel key `ə`.
    pub vowel: Mask,
    /// `*` and the join key `+`.
    pub star: Mask,
    /// `#`.
    pub number: Mask,
}

impl StenoKeys {
    pub const EMPTY: Self = Self {
        consonant: 0,
        vowel: 0,
        star: 0,
        number: 0,
    };

    pub const fn all(&self) -> Mask {
        self.consonant | self.vowel | self.star | self.number
    }
}

/// The stroke being built or just sent.
#[derive(Clone, Copy, Debug, Default)]
pub struct StenoLook {
    pub keys: StenoKeys,
    chord: Mask,
    /// Some steno key is down.
    down: bool,
    /// When the stroke was seen to be over (set by the first frame after the last key came up).
    sent_at: Option<u32>,
}

/// What one frame draws.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    pub keys: StenoKeys,
    /// Keys of the stroke.
    pub chord: Mask,
    /// How much of [`CHORD`] they show (255 while the stroke is built, then fading).
    pub weight: u8,
}

impl StenoLook {
    pub const fn new() -> Self {
        Self {
            keys: StenoKeys::EMPTY,
            chord: 0,
            down: false,
            sent_at: None,
        }
    }

    /// Whether the look applies.
    pub const fn active(&self, cfg: &LedConfig, slot: u8) -> bool {
        cfg.steno_look && slot == STENO_SLOT && self.keys.all() != 0
    }

    /// The keys down now; call as often as they are read, so that a short tap counts. A held layer or a running
    /// calibration shows its own colours and drops the stroke.
    pub fn sample(
        &mut self,
        cfg: &LedConfig,
        slot: u8,
        layer: Layer,
        cal: CalState,
        pressed: Mask,
    ) {
        if !self.active(cfg, slot) || layer != Layer::Base || matches!(cal, CalState::Running(_)) {
            self.chord = 0;
            self.down = false;
            self.sent_at = None;
            return;
        }
        let held = pressed & self.keys.all();
        if held == 0 {
            self.down = false;
            return;
        }
        if !self.down {
            // a new stroke: whatever was fading is gone
            self.chord = 0;
            self.sent_at = None;
            self.down = true;
        }
        self.chord |= held;
    }

    /// The frame at `now` (after [`Self::sample`]): starts and ends the fade.
    pub fn frame(&mut self, cfg: &LedConfig, slot: u8, now: u32) -> Option<Look> {
        if !self.active(cfg, slot) {
            return None;
        }
        let mut weight = 255;
        if !self.down && self.chord != 0 {
            let age = now.wrapping_sub(*self.sent_at.get_or_insert(now));
            if age >= HOLD_MS + FADE_MS {
                self.chord = 0;
                self.sent_at = None;
            } else if age > HOLD_MS {
                weight = (255 - (age - HOLD_MS) * 255 / FADE_MS) as u8;
            }
        }
        Some(Look {
            keys: self.keys,
            chord: self.chord,
            weight,
        })
    }
}

impl Look {
    /// The resting colour of the key on LED mask `b` (black for a key that is not a steno key). `col`: the steno
    /// slot's colour. `breath`: the breathing level while the brain is not answering.
    pub const fn rest(&self, b: Mask, col: Rgb, breath: Option<u8>) -> Rgb {
        let (c, level) = if self.keys.consonant & b != 0 {
            (col, IDLE_LEVEL)
        } else if self.keys.vowel & b != 0 {
            (col.mix(VOWEL_TINT.0, VOWEL_TINT.1), IDLE_LEVEL)
        } else if self.keys.star & b != 0 {
            (col.mix(STAR_TINT.0, STAR_TINT.1), IDLE_LEVEL)
        } else if self.keys.number & b != 0 {
            (col, NUMBER_LEVEL)
        } else {
            return Rgb::BLACK;
        };
        let level = match breath {
            // half to one and a half times the level
            Some(x) => mul(level, 128) + mul(level, x),
            None => level,
        };
        c.scale(level)
    }
}

/// `c` at brightness `k`, but a lit key never rounds to dark while `k` is not 0 (the lowest brightness steps).
pub const fn scale_lit(c: Rgb, k: u8) -> Rgb {
    let s = c.scale(k);
    if k == 0 || c.is_black() || !s.is_black() {
        return s;
    }
    let max = if c.r > c.g { c.r } else { c.g };
    let max = if c.b > max { c.b } else { max };
    Rgb::new((c.r == max) as u8, (c.g == max) as u8, (c.b == max) as u8)
}
