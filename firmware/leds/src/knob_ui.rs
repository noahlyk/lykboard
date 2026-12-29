//! What the board shows while a knob is turned, over the normal look and before the current cap: its own brightness
//! (`knob:ledup` / `leddown`, `led:up` / `down`), and the PC's volume, microphone and display brightness when keymux
//! tells the board their levels ([`KnobUi::host_level`]).
//!
//! - **The meter:** one row of keys ([`KnobUi::row`], left to right; the service gives it R5) is a bar of the knob's
//!   level, in that knob's own colour ([`MeterKnob::colour`]: the same whatever the profile, the mode or the steno
//!   look). Keys left of the fill point are full, keys right of it dark, and the one it falls in is at the fractional
//!   part, **perceptually** (through the gamma), in 1/256 counts so the dither moves it smoothly. It stays
//!   [`METER_HOLD_MS`] after the last change or knob key, then fades back over [`METER_FADE_MS`].
//! - **LED brightness:** the bar is the brightness's place between [`LedConfig::MIN_BRIGHTNESS`] (0 %) and the top
//!   the current cap allows for the look on the board (100 %, [`KnobUi::begin`]'s `top`, at most
//!   [`LedConfig::MAX_BRIGHTNESS`]): above that top the cap would only scale the frame back, so the knob stops there.
//! - **The PC's levels:** the bar is the level keymux last sent (0-1000 permille), muted as a dim bar
//!   ([`MUTED_PART`]). Only a level heard in the last [`HOST_FRESH_MS`] shows: without keymux those knobs show no
//!   meter, never a guessed one.
//! - **The meter's current:** the bar's keys take at most what the cap leaves over the rest of the look (and always
//!   what the look itself drew on that row), so turning the knob near the top does not scale the board down.
//! - **The end of the range:** while a knob key is held against the limit it pushes into, one key
//!   ([`KnobUi::end_key`], the service gives it T3) blinks towards dark, faster and darker the deeper the key is
//!   ([`intensity`]). It stops with the key, or as soon as the brightness is off the limit.

use crate::color::{Rgb, Rgb16};
use crate::config::LedConfig;
use crate::gamma::{LINEAR_ONE, linear_of_level, scale_lit16};
use crate::power;

/// The knobs that have a meter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MeterKnob {
    /// The board's own LED brightness.
    Led = 0,
    /// The PC's output volume (the volume pair).
    Volume = 1,
    /// The PC's microphone (the volume pair with Shift held).
    Mic = 2,
    /// The PC's display brightness (the brightness pair).
    Display = 3,
}

/// The meter's colour of each knob, by [`MeterKnob`]: LED brightness warm white, volume cyan, microphone magenta,
/// display brightness amber.
pub const METER_COLOURS: [Rgb; 4] = [
    Rgb::new(255, 180, 110),
    Rgb::new(0, 200, 255),
    Rgb::new(255, 0, 170),
    Rgb::new(255, 120, 0),
];

/// The PC's levels the board can be told ([`MeterKnob::Volume`], [`MeterKnob::Mic`], [`MeterKnob::Display`]).
pub const HOST_KNOBS: usize = 3;

impl MeterKnob {
    pub const fn colour(self) -> Rgb {
        METER_COLOURS[self as usize]
    }

    /// Its place among the PC's levels (`None`: the board's own).
    pub const fn host_index(self) -> Option<usize> {
        match self {
            Self::Led => None,
            Self::Volume => Some(0),
            Self::Mic => Some(1),
            Self::Display => Some(2),
        }
    }

    /// The knob of the PC's level `i` (0 volume, 1 microphone, 2 display).
    pub const fn host(i: usize) -> Option<Self> {
        match i {
            0 => Some(Self::Volume),
            1 => Some(Self::Mic),
            2 => Some(Self::Display),
            _ => None,
        }
    }
}

/// One of the PC's levels as keymux reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct HostLevel {
    /// 0-1000 (more is shown as full).
    pub permille: u16,
    pub muted: bool,
}

/// A level from the PC shows for this long after it came (keymux sends each one again every second).
pub const HOST_FRESH_MS: u32 = 3000;
/// A muted level's bar: its keys at this perceptual part of full.
pub const MUTED_PART: u32 = KEY_FULL / 3;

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
/// ([`KEY_FULL`] each) at the top ([`LedConfig::MAX_BRIGHTNESS`]).
pub const fn meter_fill(brightness: u32) -> u32 {
    meter_fill_to(brightness, LedConfig::MAX_BRIGHTNESS)
}

/// [`meter_fill`] for a range that ends at `top` (the brightest the cap allows now): full there and above.
pub const fn meter_fill_to(brightness: u32, top: u8) -> u32 {
    let lo = (LedConfig::MIN_BRIGHTNESS as u32) << 8;
    let hi = (top as u32) << 8;
    let full = METER_KEYS as u32 * KEY_FULL;
    if hi <= lo || brightness >= hi {
        return full;
    }
    if brightness <= lo {
        return 0;
    }
    ((brightness - lo) as u64 * full as u64 / (hi - lo) as u64) as u32
}

/// The fill of a meter at a level of the PC (permille; more than 1000 is full).
pub const fn host_fill(permille: u16) -> u32 {
    let p = if permille > 1000 {
        1000
    } else {
        permille as u32
    };
    p * METER_KEYS as u32 * KEY_FULL / 1000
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
    /// Each key of the bar, final (fill, colour, level and the current it may take applied).
    keys: [Rgb16; METER_KEYS],
    /// 0 ..= 256: how much of the normal look it covers.
    alpha: u32,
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
    /// When a knob was last being turned ...
    last: Option<u32>,
    /// ... and which.
    active: MeterKnob,
    /// The PC's knobs held since the last frame (bit per [`MeterKnob::host_index`]).
    host_held: u8,
    /// The PC's levels and when each came.
    levels: [Option<(HostLevel, u32)>; HOST_KNOBS],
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
            active: MeterKnob::Led,
            host_held: 0,
            levels: [None; HOST_KNOBS],
            now: 0,
            phase: 0,
            blinking: false,
            meter: None,
            end: None,
        }
    }

    /// The LED brightness knob keys held now: the deepest at the up and at the down end (0: none).
    pub const fn hold(&mut self, held: [u16; 2]) {
        self.held = held;
    }

    /// The brightness was stepped (the meter shows from the next frame).
    pub const fn touch(&mut self) {
        self.touched = true;
    }

    /// A key of the PC's knob `knob` is held (its meter shows from the next frame, if keymux told its level).
    pub const fn host_hold(&mut self, knob: MeterKnob) {
        if let Some(i) = knob.host_index() {
            self.host_held |= 1 << i;
        }
    }

    /// keymux's reading of the PC's level for `knob`, at `now`.
    pub const fn host_level(&mut self, knob: MeterKnob, level: HostLevel, now: u32) {
        if let Some(i) = knob.host_index() {
            self.levels[i] = Some((level, now));
        }
    }

    /// The PC's level for `knob` if keymux told it in the last [`HOST_FRESH_MS`] before `now`.
    pub fn fresh_level(&self, knob: MeterKnob, now: u32) -> Option<HostLevel> {
        let (level, at) = self.levels[knob.host_index()?]?;
        (now.wrapping_sub(at) < HOST_FRESH_MS).then_some(level)
    }

    /// The knob whose meter shows (or showed last).
    pub const fn active(&self) -> MeterKnob {
        self.active
    }

    /// The LED brightness is being edited at `now`: a knob key is held, or its meter is still up. (The PC's knobs
    /// only draw their meter: they light nothing that is off.)
    pub fn editing(&self, now: u32) -> bool {
        self.touched
            || self.held[0] | self.held[1] != 0
            || (self.active == MeterKnob::Led
                && self
                    .last
                    .is_some_and(|t| now.wrapping_sub(t) < METER_HOLD_MS + METER_FADE_MS))
    }

    /// One frame: `shown` is the brightness the frames show (1/256 steps), `fade` the engine's fade level (0-1000),
    /// `top` the brightest setting the current cap allows for the look now (the LED meter is full there and a held
    /// up key blinks the end), `room_ua` the drive current the bar's keys may take (`None`: no limit known).
    pub fn begin(
        &mut self,
        cfg: &LedConfig,
        now: u32,
        shown: u32,
        fade: u32,
        top: u8,
        room_ua: Option<u32>,
    ) {
        let dt = now.wrapping_sub(self.now).min(100);
        self.now = now;
        let [up, down] = self.held;
        if self.touched || up | down != 0 {
            self.touched = false;
            self.last = Some(now);
            self.active = MeterKnob::Led;
        } else if self.host_held != 0 {
            // the last of them held (one knob at a time in practice)
            let i = 7 - self.host_held.leading_zeros() as usize;
            if let Some(k) = MeterKnob::host(i) {
                self.active = k;
                self.last = Some(now);
            }
        }
        self.host_held = 0;
        let level = (shown.max((UI_MIN_BRIGHTNESS as u32) << 8) * fade / 1000) as u16;
        self.meter = None;
        if let Some(last) = self.last {
            let age = now.wrapping_sub(last);
            if age < METER_HOLD_MS + METER_FADE_MS {
                let left = METER_HOLD_MS + METER_FADE_MS - age;
                // the PC's knobs: only a level keymux told, never a guessed one
                let fill = match self.active {
                    MeterKnob::Led => Some((meter_fill_to(shown, top), false)),
                    k => self
                        .fresh_level(k, now)
                        .map(|l| (host_fill(l.permille), l.muted)),
                };
                if let Some((fill, muted)) = fill {
                    self.meter = Some(Meter {
                        keys: bar(self.active.colour(), level, fill, muted, room_ua),
                        alpha: (left * 256 / METER_FADE_MS).min(256),
                    });
                }
            } else {
                self.last = None;
            }
        }
        // the end a push of the LED knob goes to: the deeper one (equal depths cancel, as the knob's rocker does)
        let top = if top < LedConfig::MIN_BRIGHTNESS {
            LedConfig::MIN_BRIGHTNESS
        } else {
            top
        };
        let at_end = (up > down && cfg.brightness >= top)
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
        let lit = scale_lit16(MeterKnob::Led.colour(), level);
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
        let c = m.keys[n];
        let mix = |b: u16, c: u16| {
            ((u32::from(b) * (256 - m.alpha) + u32::from(c) * m.alpha) / 256) as u16
        };
        Rgb16::new(mix(base.r, c.r), mix(base.g, c.g), mix(base.b, c.b))
    }

    /// The meter's row as a mask of LEDs (bit per chain index).
    pub fn row_mask(&self) -> u128 {
        self.row
            .iter()
            .filter(|&&l| l != NO_KEY && u32::from(l) < 128)
            .fold(0, |m, &l| m | 1u128 << l)
    }
}

/// The bar's keys: `colour` at `level` (1/256 steps), each key dimmed to its part of `fill` (a muted level: every
/// lit key at [`MUTED_PART`] more), all scaled down together if they would take more than `room_ua` of drive
/// current (at least a count on the strongest channel of a lit key stays, so the bar can always be read).
fn bar(
    colour: Rgb,
    level: u16,
    fill: u32,
    muted: bool,
    room_ua: Option<u32>,
) -> [Rgb16; METER_KEYS] {
    let full = scale_lit16(colour, level);
    let mut keys = [Rgb16::BLACK; METER_KEYS];
    let (mut units, mut lit) = (0u32, 0u32);
    for (n, k) in keys.iter_mut().enumerate() {
        let part = meter_part(n, fill);
        let part = if muted {
            (part as u64 * MUTED_PART as u64 / KEY_FULL as u64) as u32
        } else {
            part
        };
        *k = dimmed(full, part);
        for v in k.channels() {
            units += u32::from(v);
            lit += u32::from(v != 0);
        }
    }
    let Some(room) = room_ua else {
        return keys;
    };
    let need = power::drive_upper_ua(units, lit);
    if need <= room {
        return keys;
    }
    let k = (u64::from(room) * u64::from(power::FULL) / u64::from(need.max(1))) as u32;
    for c in &mut keys {
        if c.is_black() {
            continue;
        }
        let s = |v: u16| (u64::from(v) * u64::from(k) / u64::from(power::FULL)) as u16;
        let scaled = Rgb16::new(s(c.r), s(c.g), s(c.b));
        // the strongest channel keeps one count: a dark bar would read as "nothing"
        *c = if scaled.max() >= 256 {
            scaled
        } else {
            let m = u32::from(c.max());
            let f = |v: u16| (u32::from(v) * 256 / m) as u16;
            Rgb16::new(f(c.r), f(c.g), f(c.b))
        };
    }
    keys
}
