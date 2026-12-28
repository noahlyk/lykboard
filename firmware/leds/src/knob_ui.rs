//! What the board shows while its own brightness is being adjusted (`knob:ledup` / `leddown`, `led:up` / `down`), over
//! the normal look and before the current cap:
//!
//! - **The meter:** one row of keys ([`KnobUi::row`], left to right; the service gives it R5) is a bar of the
//!   brightness's place in the knob's range ([`LedConfig::MIN_BRIGHTNESS`] = 0 %, [`LedConfig::MAX_BRIGHTNESS`] =
//!   100 %; the brightness is a perceptual scale already). Keys left of the fill point are full, keys right of it dark,
//!   and the one it falls in is at the fractional part, **perceptually** (through the gamma), in 1/256 counts so the
//!   dither moves it smoothly. It stays [`METER_HOLD_MS`] after the last change or knob key, then fades back over
//!   [`METER_FADE_MS`].
//! - **The end of the range:** while a knob key is held against the limit it pushes into, one key
//!   ([`KnobUi::end_key`], the service gives it T3) blinks towards dark, faster and darker the deeper the key is
//!   ([`intensity`]). It stops with the key, or as soon as the brightness is off the limit.

use crate::color::{Rgb, Rgb16};
use crate::config::LedConfig;
use crate::gamma::{LINEAR_ONE, linear_of_level, scale_lit16};
use crate::steno_look::{Group, PALETTE, STENO_SLOT};

/// Keys of the meter's row.
pub const METER_KEYS: usize = 13;
/// No key.
pub const NO_KEY: u8 = 0xFF;
/// One key of the meter's fill ([`meter_fill`]).
pub const KEY_FULL: u32 = 1 << 16;
/// The meter stays this long after the last change ...
pub const METER_HOLD_MS: u32 = 1000;
/// ... then fades back to the normal look over this long.
pub const METER_FADE_MS: u32 = 400;
/// The meter and the end key are drawn at this brightness at least, so they can be read at the bottom of the range.
pub const UI_MIN_BRIGHTNESS: u8 = 96;
/// Depth (thousandths) at and below which a held key blinks mildly ...
pub const PUSH_LIGHT: u16 = 350;
/// ... and at and above which it blinks hardest.
pub const PUSH_DEEP: u16 = 900;
/// Blink period of a light push ...
pub const BLINK_SLOW_MS: u32 = 700;
/// ... and of a deep one.
pub const BLINK_FAST_MS: u32 = 140;
/// Perceptual level (of 256) of the dark half of a light push's blink; a deep one goes to 0.
pub const BLINK_MILD_LEVEL: u32 = 128;

/// The fill of a meter at `brightness` (1/256 steps): 0 at the bottom of the knob's range, [`METER_KEYS`] keys
/// ([`KEY_FULL`] each) at the top.
pub const fn meter_fill(brightness: u32) -> u32 {
    let lo = (LedConfig::MIN_BRIGHTNESS as u32) << 8;
    let hi = (LedConfig::MAX_BRIGHTNESS as u32) << 8;
    let b = if brightness < lo {
        lo
    } else if brightness > hi {
        hi
    } else {
        brightness
    };
    ((b - lo) as u64 * (METER_KEYS as u64 * KEY_FULL as u64) / (hi - lo) as u64) as u32
}

/// How much of the `n`th key (0 = leftmost) a fill covers: 0 ..= [`KEY_FULL`].
pub const fn meter_part(n: usize, fill: u32) -> u32 {
    let v = fill.saturating_sub(n as u32 * KEY_FULL);
    if v > KEY_FULL { KEY_FULL } else { v }
}

/// `full` dimmed to the perceptual level `part` (0 ..= [`KEY_FULL`]): the light is `part` to the power of the gamma.
pub const fn dimmed(full: Rgb16, part: u32) -> Rgb16 {
    let part = if part > KEY_FULL { KEY_FULL } else { part };
    let k = linear_of_level((part as u64 * (255 * 256) / KEY_FULL as u64) as u16) as u64;
    Rgb16::new(light(full.r, k), light(full.g, k), light(full.b, k))
}

/// One channel times a linear light `k` (of [`LINEAR_ONE`]), rounded.
const fn light(v: u16, k: u64) -> u16 {
    ((v as u64 * k + LINEAR_ONE as u64 / 2) / LINEAR_ONE as u64) as u16
}

/// How hard a key at `depth` pushes, 0 (light) to 255 (deep).
pub const fn intensity(depth: u16) -> u32 {
    let d = if depth < PUSH_LIGHT {
        PUSH_LIGHT
    } else if depth > PUSH_DEEP {
        PUSH_DEEP
    } else {
        depth
    };
    (d - PUSH_LIGHT) as u32 * 255 / (PUSH_DEEP - PUSH_LIGHT) as u32
}

#[derive(Clone, Copy, Debug)]
struct Meter {
    fill: u32,
    /// 0 ..= 256: how much of the normal look it covers.
    alpha: u32,
    steno: bool,
    colour: Rgb,
    level: u16,
}

#[derive(Clone, Debug)]
pub struct KnobUi {
    /// The meter's LEDs, left to right ([`NO_KEY`]: none).
    pub row: [u8; METER_KEYS],
    /// The LED that says "the end" ([`NO_KEY`]: none).
    pub end_key: u8,
    /// Deepest held knob key at the up and at the down end (thousandths; 0: none).
    held: [u16; 2],
    touched: bool,
    /// When the brightness was last being adjusted.
    last: Option<u32>,
    now: u32,
    /// Place in the blink, 1/65536 of a period; the first half is the dark one.
    phase: u32,
    blinking: bool,
    meter: Option<Meter>,
    /// The end key's colour this frame.
    end: Option<Rgb16>,
}

impl Default for KnobUi {
    fn default() -> Self {
        Self::new()
    }
}

impl KnobUi {
    pub const fn new() -> Self {
        Self {
            row: [NO_KEY; METER_KEYS],
            end_key: NO_KEY,
            held: [0; 2],
            touched: false,
            last: None,
            now: 0,
            phase: 0,
            blinking: false,
            meter: None,
            end: None,
        }
    }

    /// The knob keys held now: the deepest at the up and at the down end (0: none).
    pub const fn hold(&mut self, held: [u16; 2]) {
        self.held = held;
    }

    /// The brightness was stepped (the meter shows from the next frame).
    pub const fn touch(&mut self) {
        self.touched = true;
    }

    /// The brightness is being edited at `now`: a knob key is held, or the meter is still up.
    pub fn editing(&self, now: u32) -> bool {
        self.touched
            || self.held[0] | self.held[1] != 0
            || self
                .last
                .is_some_and(|t| now.wrapping_sub(t) < METER_HOLD_MS + METER_FADE_MS)
    }

    /// One frame: `shown` is the brightness the frames show (1/256 steps), `fade` the engine's fade level (0-1000).
    pub fn begin(&mut self, cfg: &LedConfig, slot: u8, now: u32, shown: u32, fade: u32) {
        let dt = now.wrapping_sub(self.now).min(100);
        self.now = now;
        let [up, down] = self.held;
        if self.touched || up | down != 0 {
            self.touched = false;
            self.last = Some(now);
        }
        let steno = cfg.steno_look && slot == STENO_SLOT;
        let colour = cfg.colors[(slot as usize).min(cfg.colors.len() - 1)];
        let level = (shown.max((UI_MIN_BRIGHTNESS as u32) << 8) * fade / 1000) as u16;
        self.meter = None;
        if let Some(last) = self.last {
            let age = now.wrapping_sub(last);
            if age < METER_HOLD_MS + METER_FADE_MS {
                let left = METER_HOLD_MS + METER_FADE_MS - age;
                self.meter = Some(Meter {
                    fill: meter_fill(shown),
                    alpha: (left * 256 / METER_FADE_MS).min(256),
                    steno,
                    colour,
                    level,
                });
            } else {
                self.last = None;
            }
        }
        // the end a push goes to: the deeper one (equal depths cancel, as the knob's rocker does)
        let at_end = (up > down && cfg.brightness >= LedConfig::MAX_BRIGHTNESS)
            || (down > up && cfg.brightness <= LedConfig::MIN_BRIGHTNESS);
        if !at_end {
            self.blinking = false;
            self.end = None;
            return;
        }
        let hard = intensity(up.max(down));
        if self.blinking {
            let period = BLINK_SLOW_MS - (BLINK_SLOW_MS - BLINK_FAST_MS) * hard / 255;
            self.phase = (self.phase + dt * 65_536 / period) % 65_536;
        } else {
            self.blinking = true;
            self.phase = 0;
        }
        let colour = if steno {
            PALETTE[Group::Misc as usize]
        } else {
            colour
        };
        let lit = scale_lit16(colour, level);
        self.end = Some(if self.phase < 32_768 {
            let low = BLINK_MILD_LEVEL * (255 - hard) / 255;
            dimmed(lit, low * (KEY_FULL / 256))
        } else {
            lit
        });
    }

    /// LED `i` of the frame, given what the normal look shows there.
    pub fn apply(&self, i: usize, base: Rgb16) -> Rgb16 {
        if let Some(c) = self.end
            && i == self.end_key as usize
        {
            return c;
        }
        let Some(m) = self.meter else {
            return base;
        };
        let Some(n) = self.row.iter().position(|&l| l as usize == i) else {
            return base;
        };
        let colour = if m.steno {
            // the steno look's hands, left to right: left amber, vowels blue, right purple
            PALETTE[n * 3 / METER_KEYS]
        } else {
            m.colour
        };
        let c = dimmed(scale_lit16(colour, m.level), meter_part(n, m.fill));
        let mix = |b: u16, c: u16| {
            ((u32::from(b) * (256 - m.alpha) + u32::from(c) * m.alpha) / 256) as u16
        };
        Rgb16::new(mix(base.r, c.r), mix(base.g, c.g), mix(base.b, c.b))
    }
}
