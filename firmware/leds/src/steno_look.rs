//! The steno profile's look: only the steno keys are lit, in the colours of keymux's steno overlay (the diagram on
//! the screen), and the stroke being built stands out.
//!
//! - Keys the steno map does not use are **off**. Layer hints, Caps Lock, calibration, alerts, tests and the depth
//!   view draw over that as over any base (`engine`).
//! - Every steno key has its overlay group's colour ([`PALETTE`], from keymux's [`OVERLAY_SRGB`]): the left hand
//!   (and `ə`) amber, the vowels blue, the right hand purple, star, join and number green. At rest they glow dim
//!   ([`IDLE_LEVEL`]; the number keys, the largest group, dimmer still: [`NUMBER_LEVEL`]).
//! - A **stroke** is every steno key that was down from the first key down until all of them are up. Its keys show
//!   their colour at the full level while it is built (as the overlay lights a key in the stroke), a key that has
//!   come up again included. When the last key is up they stay for [`HOLD_MS`], then fade back to rest over
//!   [`FADE_MS`]; a new stroke cancels that.
//! - The steno slot's colour setting is not used here (it stays the profile key's hint colour, and the colour of the
//!   steno slot with the look off).
//!
//! Which keys are steno keys is not known here: `steno_hands::lights` builds [`StenoKeys`] from the firmware's steno
//! map. With none set ([`StenoKeys::EMPTY`]) the steno slot looks like every other slot.

use crate::color::{Rgb, mul};
use crate::config::LedConfig;
use crate::engine::{CalState, Layer, Mask};

/// The profile slot this look belongs to (`profile::STENO_SLOT`).
pub const STENO_SLOT: u8 = 2;
/// Level (of 255, before the brightness) of a resting key: about 22 %.
pub const IDLE_LEVEL: u8 = 56;
/// ... and of a resting number key.
pub const NUMBER_LEVEL: u8 = 44;
/// A sent stroke stays fully lit this long ...
pub const HOLD_MS: u32 = 80;
/// ... then fades back to rest over this long.
pub const FADE_MS: u32 = 220;

/// A part of the keyboard, as keymux's overlay colours it (`overlay::geometry::KeyGroup`, `config::KeyColor`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Group {
    /// `S- T- K- P- W- H- R-`, and `ə` (the owner's keymux config: `extra_colors: {"ə": Left}`).
    Left = 0,
    /// `A O E U`.
    Vowel = 1,
    /// `-F -R -P -B -L -G -T -S -D -Z`.
    Right = 2,
    /// `*`, `#` and the join key `+` (an extra key without an `extra_colors` entry is `Misc`).
    Misc = 3,
}

/// keymux's overlay: the colour of a lit key by its part of the keyboard ([`Group`] order), sRGB as the overlay
/// draws it. **Source: keymux `src/overlay/render.rs` lines 149-152** (`Theme::default`: `left`, `vowel`, `right`,
/// `misc`; keymux main 4dfeb50), "left hand amber, thumb vowels blue, right hand purple, and `*`, `#` and the join
/// key green (Lapwing Lab's palette)". A theme file (`overlay-theme.ron`) can replace them on the screen; the board
/// keeps these.
pub const OVERLAY_SRGB: [[u8; 3]; 4] = [
    [232, 162, 74],
    [91, 155, 213],
    [160, 122, 216],
    [111, 174, 126],
];

/// How far (of 255) each overlay colour is mixed towards its own grey before it is shown: about 20 %. The values
/// already mean the same light on both (the LED path applies gamma 2.2, `gamma::scale_lit16`, as a screen applies
/// sRGB's), but the LED's primaries (red about 625 nm, green 520, blue 465) are purer than a screen's, so the same
/// values look more saturated through the caps. An estimate, not measured against the screen.
pub const DESATURATE: u8 = 51;

/// An overlay colour as the LEDs show it: mixed [`DESATURATE`] towards its luma (Rec. 709 weights, 54 / 183 / 19 of
/// 256).
pub const fn led_colour(srgb: [u8; 3]) -> Rgb {
    let [r, g, b] = srgb;
    let y = ((54 * r as u32 + 183 * g as u32 + 19 * b as u32 + 128) >> 8) as u8;
    Rgb::new(r, g, b).mix(Rgb::new(y, y, y), DESATURATE)
}

/// The steno look's colour of each [`Group`], full level: [`OVERLAY_SRGB`] through [`led_colour`].
pub const PALETTE: [Rgb; 4] = [
    led_colour(OVERLAY_SRGB[0]),
    led_colour(OVERLAY_SRGB[1]),
    led_colour(OVERLAY_SRGB[2]),
    led_colour(OVERLAY_SRGB[3]),
];

/// The steno keys as LEDs, by group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct StenoKeys {
    /// `S- T- K- P- W- H- R-` and the vowel key `ə`.
    pub left: Mask,
    /// `A O E U`.
    pub vowel: Mask,
    /// `-F -R -P -B -L -G -T -S -D -Z`.
    pub right: Mask,
    /// `*` and the join key `+`.
    pub star: Mask,
    /// `#`.
    pub number: Mask,
}

impl StenoKeys {
    pub const EMPTY: Self = Self {
        left: 0,
        vowel: 0,
        right: 0,
        star: 0,
        number: 0,
    };

    pub const fn all(&self) -> Mask {
        self.left | self.vowel | self.right | self.star | self.number
    }

    /// The group and resting level of the key on LED mask `b`, or `None` for a key that is not a steno key.
    pub const fn group(&self, b: Mask) -> Option<(Group, u8)> {
        if self.left & b != 0 {
            Some((Group::Left, IDLE_LEVEL))
        } else if self.vowel & b != 0 {
            Some((Group::Vowel, IDLE_LEVEL))
        } else if self.right & b != 0 {
            Some((Group::Right, IDLE_LEVEL))
        } else if self.star & b != 0 {
            Some((Group::Misc, IDLE_LEVEL))
        } else if self.number & b != 0 {
            Some((Group::Misc, NUMBER_LEVEL))
        } else {
            None
        }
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
    /// How much of their full colour ([`Look::lit`]) they show (255 while the stroke is built, then fading).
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
    /// The resting colour of the key on LED mask `b` (black for a key that is not a steno key). `breath`: the
    /// breathing level while the brain is not answering.
    pub const fn rest(&self, b: Mask, breath: Option<u8>) -> Rgb {
        let Some((group, level)) = self.keys.group(b) else {
            return Rgb::BLACK;
        };
        let level = match breath {
            // half to one and a half times the level
            Some(x) => mul(level, 128) + mul(level, x),
            None => level,
        };
        PALETTE[group as usize].scale(level)
    }

    /// The colour of the key on LED mask `b` in the stroke: its group's colour at the full level (black for a key that
    /// is not a steno key).
    pub const fn lit(&self, b: Mask) -> Rgb {
        match self.keys.group(b) {
            Some((group, _)) => PALETTE[group as usize],
            None => Rgb::BLACK,
        }
    }
}

// A lit key never rounds to dark while the brightness is not 0: `gamma::scale_lit16` keeps the whole colour at its
// dimmest visible step (every look goes through it).
