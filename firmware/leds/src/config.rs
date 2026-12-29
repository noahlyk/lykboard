//! LED settings: what the host can change, their defaults and the stored page.

use crate::color::Rgb;
use crate::power::MAX_TOTAL_MA;

/// Profile slots with a colour (`gaming`, `typing`, `steno`, `raw`).
pub const SLOTS: usize = 4;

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
    /// Global brightness, [`LedConfig::MIN_BRIGHTNESS`] to [`LedConfig::MAX_BRIGHTNESS`] (linear, before gamma); a
    /// value outside is clamped. Off is [`Self::enabled`], never a brightness.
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
    };

    /// Brightness steps of the brightness keys.
    pub const BRIGHTNESS_STEP: u8 = 24;
    /// The top of the brightness range: eight steps up from off. After the gamma it is about half the light of the
    /// old top (255), which was far too bright; the current cap rules below it as always.
    pub const MAX_BRIGHTNESS: u8 = 192;
    /// The bottom of the range: the knob and the brightness keys never go under it (off is the toggle). The lowest
    /// step at which a full channel is more than one whole count (255 * (24/255)^2.2 = 1.4, dithered as 1.5), so the
    /// board is dim but plainly lit; one [`Self::BRIGHTNESS_STEP`].
    pub const MIN_BRIGHTNESS: u8 = 24;

    /// One step up or down, clamped to [`Self::MIN_BRIGHTNESS`] ..= [`Self::MAX_BRIGHTNESS`] (never wraps; a value
    /// outside comes into it).
    pub const fn step_brightness(&mut self, up: bool) {
        self.step_brightness_to(up, Self::MAX_BRIGHTNESS);
    }

    /// [`Self::step_brightness`] in a range that ends at `top` (the brightest the current cap allows for the look, see
    /// [`Self::nudge_brightness_to`]).
    pub const fn step_brightness_to(&mut self, up: bool, top: u8) {
        self.move_brightness(
            if up {
                Self::BRIGHTNESS_STEP as i32
            } else {
                -(Self::BRIGHTNESS_STEP as i32)
            },
            top,
        );
    }

    /// `delta` brightness steps up or down in the range [`Self::MIN_BRIGHTNESS`] ..= `top` (`top` is held inside
    /// the full range). Up never goes past `top`, and from above it (the look changed to a brighter one, whose cap
    /// rules lower) up changes nothing; down starts from `top`, so its first step is seen at once.
    const fn move_brightness(&mut self, delta: i32, top: u8) {
        let top = if top > Self::MAX_BRIGHTNESS {
            Self::MAX_BRIGHTNESS as i32
        } else if top < Self::MIN_BRIGHTNESS {
            Self::MIN_BRIGHTNESS as i32
        } else {
            top as i32
        };
        let b = self.brightness as i32;
        let b = if delta > 0 {
            if b >= top {
                b
            } else {
                let n = b.saturating_add(delta);
                if n > top { top } else { n }
            }
        } else if delta < 0 {
            (if b > top { top } else { b }).saturating_add(delta)
        } else {
            b
        };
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
        self.nudge_brightness_to(steps, Self::MAX_BRIGHTNESS);
    }

    /// `steps` knob steps in a range that ends at `top`, the brightest setting the current cap allows for the look on
    /// the board (`engine::Engine::top`): above it the cap would scale every frame back to the same light, so the
    /// knob's travel ends there instead of going on with nothing to see.
    pub const fn nudge_brightness_to(&mut self, steps: i32, top: u8) {
        self.move_brightness(steps.saturating_mul(Self::KNOB_STEP as i32), top);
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
        self
    }

    /// Inside the limits already (what [`Self::clamped`] would leave unchanged).
    pub const fn valid(&self) -> bool {
        self.brightness >= Self::MIN_BRIGHTNESS
            && self.brightness <= Self::MAX_BRIGHTNESS
            && self.cap_ma as u32 <= MAX_TOTAL_MA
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
    /// colours (RGB), 4 zero bytes, CRC-32 of bytes 0..28.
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
        };
        Some(cfg.clamped())
    }
}
