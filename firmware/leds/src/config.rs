//! LED settings: what the host can change, their defaults and the stored page.

use crate::color::Rgb;
use crate::power::MAX_TOTAL_MA;

/// Profile slots with a colour (`gaming`, `typing`, `steno`, `raw`).
pub const SLOTS: usize = 4;

/// One of the two brightness curves (`docs/leds.md`, "Brightness curves"): the light's level against the brightness
/// setting's place in its range (0 % at [`LedConfig::MIN_BRIGHTNESS`], 100 % at [`LedConfig::MAX_BRIGHTNESS`]). Two
/// straight pieces: from the curve's floor at the bottom to `level` percent of full at `at` percent of the range, then
/// to full at the top.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Curve {
    /// The knee's place in the range, percent (1-99). 0: none (a request that leaves the curve as it is, a stored page
    /// from before the curves).
    pub at: u8,
    /// The level at the knee, percent of full (0-100; never under the floor).
    pub level: u8,
}

impl Curve {
    /// No curve given (`Set`: unchanged; the stored page: the default).
    pub const KEEP: Self = Self { at: 0, level: 0 };
    /// The resting look: full only at the top, 40 % at the middle.
    pub const BASE: Self = Self { at: 50, level: 40 };
    /// Effects: full from the middle up.
    pub const EFFECT: Self = Self { at: 50, level: 100 };

    /// Inside the limits; `default` if none is given.
    pub const fn or(self, default: Self) -> Self {
        if self.at == 0 {
            return default;
        }
        Self {
            at: if self.at > 99 { 99 } else { self.at },
            level: if self.level > 100 { 100 } else { self.level },
        }
    }

    /// The level (1/256 steps) at brightness `position` (1/256 steps, held inside the range), from `floor` to `full`.
    pub const fn apply(self, position: u32, floor: u32, full: u32) -> u32 {
        const ONE: u64 = 1 << 16;
        let lo = (LedConfig::MIN_BRIGHTNESS as u32) << 8;
        let hi = (LedConfig::MAX_BRIGHTNESS as u32) << 8;
        let p = if position < lo {
            lo
        } else if position > hi {
            hi
        } else {
            position
        };
        let t = (p - lo) as u64 * ONE / (hi - lo) as u64;
        let floor = floor as u64;
        let full = if full as u64 > floor {
            full as u64
        } else {
            floor
        };
        let c = self.or(Self::EFFECT);
        let at = c.at as u64 * ONE / 100;
        let knee = full * c.level as u64 / 100;
        let knee = if knee > floor { knee } else { floor };
        let v = if t <= at {
            floor + (knee - floor) * t / at
        } else {
            knee + (full - knee) * (t - at) / (ONE - at)
        };
        v as u32
    }
}

/// What the keys look like when nothing special is going on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum Mode {
    /// The profile colour at a steady level; keys glow brighter with depth.
    Solid = 0,
    /// A dim profile colour; keys glow with their travel depth and leave a fading tail.
    #[default]
    Reactive = 1,
    /// The profile colour breathing slowly; keys glow as in `Reactive`.
    Breathe = 2,
    /// Dark; only the keys being pressed glow.
    Dark = 3,
    /// A slow pastel hue wave travelling across the board (`fx::wave`); keys glow as in `Reactive`.
    Wave = 4,
    /// Drifting pastel clouds with a gentle brightness swell (`fx::aurora`); keys glow as in `Reactive`.
    Aurora = 5,
    /// The wave, dimmer, and every press starts a soft ring that grows from its key (`fx::Ripples`).
    Ripple = 6,
}

impl Mode {
    pub const COUNT: u8 = 7;

    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Solid),
            1 => Some(Self::Reactive),
            2 => Some(Self::Breathe),
            3 => Some(Self::Dark),
            4 => Some(Self::Wave),
            5 => Some(Self::Aurora),
            6 => Some(Self::Ripple),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Solid => "solid",
            Self::Reactive => "reactive",
            Self::Breathe => "breathe",
            Self::Dark => "dark",
            Self::Wave => "wave",
            Self::Aurora => "aurora",
            Self::Ripple => "ripple",
        }
    }

    /// The next mode, wrapping (what the "mode" key does).
    pub const fn next(self) -> Self {
        match Self::from_u8((self as u8 + 1) % Self::COUNT) {
            Some(m) => m,
            None => Self::Solid,
        }
    }
}

/// When a frame starts against the scan. In both modes the frame goes out as one DMA transfer (`encode::frame_len`):
/// the earlier `Gapped`, the frame in 25-byte pieces between scans, reset the chain at every gap on the first board
/// (only the first LEDs lit, flickering), so no mode sends in pieces any more. The values and their names stay: a
/// stored page and the host tool keep working.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum Sync {
    /// The frame starts right after a scan finishes (or after 5 ms without scans). Default.
    #[default]
    Gapped = 0,
    /// The frame starts whenever one is due.
    Free = 1,
}

impl Sync {
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Gapped),
            1 => Some(Self::Free),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Gapped => "gapped",
            Self::Free => "free",
        }
    }
}

/// Default colours per slot: gaming red, typing blue, steno green, raw white.
pub const DEFAULT_COLORS: [Rgb; SLOTS] = [
    Rgb::new(255, 24, 0),
    Rgb::new(0, 110, 255),
    Rgb::new(0, 255, 70),
    Rgb::new(255, 255, 255),
];

/// Slot 3 was `practice`, purple by default. A stored page that still has exactly that colour there gets the raw
/// profile's default instead (the page layout is the same, so its version is not bumped).
const OLD_PRACTICE_COLOR: Rgb = Rgb::new(170, 0, 255);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LedConfig {
    /// Master switch (the load switch stays off when false).
    pub enabled: bool,
    /// The brightness knob's position, [`LedConfig::MIN_BRIGHTNESS`] to [`LedConfig::MAX_BRIGHTNESS`]; a value outside
    /// is clamped. [`Self::base_curve`] and [`Self::effect_curve`] turn it into light. Off is [`Self::enabled`], never a
    /// brightness.
    pub brightness: u8,
    pub mode: Mode,
    pub colors: [Rgb; SLOTS],
    /// Auto-off after this many idle minutes; 0 = never.
    pub idle_minutes: u8,
    /// Current cap in mA, at most [`MAX_TOTAL_MA`]. Lower it on a bus-powered hub (the device cannot tell).
    pub cap_ma: u16,
    pub sync: Sync,
    /// The steno slot shows [`crate::steno_look`] instead of the mode (on by default).
    pub steno_look: bool,
    /// The resting look's curve (percent of the brightest the current cap allows for it).
    pub base_curve: Curve,
    /// The effects' curve (pressed keys, the stroke, layer hints, meters, blinks; percent of full).
    pub effect_curve: Curve,
}

impl LedConfig {
    pub const DEFAULT: Self = Self {
        enabled: true,
        brightness: 160,
        mode: Mode::Reactive,
        colors: DEFAULT_COLORS,
        idle_minutes: 10,
        cap_ma: MAX_TOTAL_MA as u16,
        sync: Sync::Gapped,
        steno_look: true,
        base_curve: Curve::BASE,
        effect_curve: Curve::EFFECT,
    };
    /// The resting look's level at the bottom of the range (1/256 steps: `<< 8`).
    pub const BASE_FLOOR: u8 = Self::MIN_BRIGHTNESS;
    /// The effects' level at the bottom of the range: a pressed key still stands out.
    pub const EFFECT_FLOOR: u8 = 40;

    /// Brightness steps of the brightness keys.
    pub const BRIGHTNESS_STEP: u8 = 24;
    /// The top of the brightness range: eight steps up from off. Both curves are at full there.
    pub const MAX_BRIGHTNESS: u8 = 192;
    /// The bottom of the range: the knob and the brightness keys never go under it (off is the toggle). The lowest
    /// step at which a full channel is more than one whole count (255 * (24/255)^2.2 = 1.4, dithered as 1.5), so the
    /// board is dim but plainly lit; one [`Self::BRIGHTNESS_STEP`].
    pub const MIN_BRIGHTNESS: u8 = 24;

    /// One step up or down, clamped to [`Self::MIN_BRIGHTNESS`] ..= [`Self::MAX_BRIGHTNESS`] (never wraps; a value
    /// outside comes into it).
    pub const fn step_brightness(&mut self, up: bool) {
        self.move_brightness(if up {
            Self::BRIGHTNESS_STEP as i32
        } else {
            -(Self::BRIGHTNESS_STEP as i32)
        });
    }

    /// `delta` up or down, clamped to the range.
    const fn move_brightness(&mut self, delta: i32) {
        let b = (self.brightness as i32).saturating_add(delta);
        self.brightness = if b < Self::MIN_BRIGHTNESS as i32 {
            Self::MIN_BRIGHTNESS
        } else if b > Self::MAX_BRIGHTNESS as i32 {
            Self::MAX_BRIGHTNESS
        } else {
            b as u8
        };
    }

    /// One knob step of the brightness (`knob:ledup` / `leddown`): fine, so a held knob sweeps the range in
    /// 42 steps. The brightness is a perceptual scale (the gamma follows it), so equal steps look about equal; the shown
    /// brightness also glides between them (`engine::GLIDE_MS`).
    pub const KNOB_STEP: u8 = 4;

    /// `steps` knob steps up (positive) or down, clamped to the range (never wraps).
    pub const fn nudge_brightness(&mut self, steps: i32) {
        self.move_brightness(steps.saturating_mul(Self::KNOB_STEP as i32));
    }

    /// The settings with the brightness and the cap inside their limits ([`Self::MIN_BRIGHTNESS`],
    /// [`Self::MAX_BRIGHTNESS`], [`MAX_TOTAL_MA`]). Everything that comes from outside (the stored page, a host's `Set`) goes through this.
    pub const fn clamped(mut self) -> Self {
        if self.brightness > Self::MAX_BRIGHTNESS {
            self.brightness = Self::MAX_BRIGHTNESS;
        }
        if self.brightness < Self::MIN_BRIGHTNESS {
            self.brightness = Self::MIN_BRIGHTNESS;
        }
        if self.cap_ma as u32 > MAX_TOTAL_MA {
            self.cap_ma = MAX_TOTAL_MA as u16;
        }
        self.base_curve = self.base_curve.or(Curve::BASE);
        self.effect_curve = self.effect_curve.or(Curve::EFFECT);
        self
    }

    /// Inside the limits already (what [`Self::clamped`] would leave unchanged).
    pub const fn valid(&self) -> bool {
        self.brightness >= Self::MIN_BRIGHTNESS
            && self.brightness <= Self::MAX_BRIGHTNESS
            && self.cap_ma as u32 <= MAX_TOTAL_MA
            && self.base_curve.at >= 1
            && self.base_curve.at <= 99
            && self.base_curve.level <= 100
            && self.effect_curve.at >= 1
            && self.effect_curve.at <= 99
            && self.effect_curve.level <= 100
    }
}

impl Default for LedConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}

pub const PAGE_MAGIC: [u8; 4] = *b"STLD";
pub const PAGE_VERSION: u8 = 1;
/// The stored page: 32 bytes.
pub const PAGE_LEN: usize = 32;

/// CRC-32 (IEEE, as `steno_common::crc`).
fn crc32(b: &[u8]) -> u32 {
    let mut c = !0u32;
    for &x in b {
        c ^= x as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xEDB8_8320
            } else {
                c >> 1
            };
        }
    }
    !c
}

impl LedConfig {
    /// Page bytes: `"STLD"`, version, flags (bit 0 enabled, bit 1 steno look OFF, so that a page
    /// from before it has it on), brightness, mode, idle minutes, 0, cap (u16 LE), four
    /// colours (RGB), the base curve and the effect curve (at, level; zero in a page from before them: the default),
    /// CRC-32 of bytes 0..28.
    pub fn to_page(&self) -> [u8; PAGE_LEN] {
        let mut p = [0u8; PAGE_LEN];
        p[0..4].copy_from_slice(&PAGE_MAGIC);
        p[4] = PAGE_VERSION;
        p[5] = u8::from(self.enabled) | (u8::from(!self.steno_look) << 1);
        p[6] = self.brightness;
        p[7] = self.mode as u8;
        p[8] = self.idle_minutes;
        p[9] = self.sync as u8;
        p[10..12].copy_from_slice(&self.cap_ma.to_le_bytes());
        for (i, c) in self.colors.iter().enumerate() {
            p[12 + i * 3..15 + i * 3].copy_from_slice(&c.to_bytes());
        }
        p[24..28].copy_from_slice(&[
            self.base_curve.at,
            self.base_curve.level,
            self.effect_curve.at,
            self.effect_curve.level,
        ]);
        let crc = crc32(&p[..28]);
        p[28..].copy_from_slice(&crc.to_le_bytes());
        p
    }

    /// `None` for nothing stored (all 0xFF), another version, a bad CRC or an unknown mode or sync: the caller uses
    /// [`LedConfig::DEFAULT`]. A brightness or cap above the limits (a page saved by older firmware) is clamped, so the
    /// rest of the page is kept. A brightness of 0 (older firmware's "dark") loads as switched off, so the toggle turns
    /// the LEDs on at the bottom of the range.
    pub fn from_page(p: &[u8]) -> Option<Self> {
        let p = p.get(..PAGE_LEN)?;
        if p[0..4] != PAGE_MAGIC || p[4] != PAGE_VERSION {
            return None;
        }
        if crc32(&p[..28]) != u32::from_le_bytes([p[28], p[29], p[30], p[31]]) {
            return None;
        }
        let mut colors = [Rgb::BLACK; SLOTS];
        for (i, c) in colors.iter_mut().enumerate() {
            *c = Rgb::new(p[12 + i * 3], p[13 + i * 3], p[14 + i * 3]);
        }
        if colors[SLOTS - 1] == OLD_PRACTICE_COLOR {
            colors[SLOTS - 1] = DEFAULT_COLORS[SLOTS - 1];
        }
        let cfg = Self {
            enabled: p[5] & 1 != 0 && p[6] != 0,
            brightness: p[6],
            mode: Mode::from_u8(p[7])?,
            idle_minutes: p[8],
            sync: Sync::from_u8(p[9])?,
            cap_ma: u16::from_le_bytes([p[10], p[11]]),
            colors,
            steno_look: p[5] & 2 == 0,
            base_curve: Curve {
                at: p[24],
                level: p[25],
            },
            effect_curve: Curve {
                at: p[26],
                level: p[27],
            },
        };
        Some(cfg.clamped())
    }
}
