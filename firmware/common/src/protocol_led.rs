//! Vendor HID, protocol 6 addition: the LED commands 0xC0-0xCF (`docs/leds.md`). A host from before them gets
//! `UnknownCommand`, which is also how a tool finds out the board has no LED driver.
//!
//! Request and answer share one layout for the settings (bytes after the command / status):
//!
//! | byte | field |
//! |---|---|
//! | 2 | enabled (0 / 1) |
//! | 3 | brightness 0-255; the board keeps `LedConfig::MIN_BRIGHTNESS` (24) to `MAX_BRIGHTNESS` (192), a value outside is clamped |
//! | 4 | mode (`steno_leds::config::Mode`) |
//! | 5 | idle minutes, 0 = never |
//! | 6 | sync (`steno_leds::config::Sync`) |
//! | 7..9 | current cap in mA; the board keeps at most `steno_leds::power::MAX_TOTAL_MA` (120), a higher value is clamped |
//! | 9 | (request: colour slot mask; answer: 0) |
//! | 10..22 | four RGB colours: gaming, typing, steno, raw |
//! | 28 | steno look: 0 on, 1 OFF (a firmware or tool from before it sends 0) |
//! | 29..33 | base curve, effect curve: knee place and level in percent each (`config::Curve`). In a `Set` a knee place of 0 leaves that curve as it is (a tool from before them sends 0); no mask bit |
//!
//! `DepthView` (0xC5) byte 1 is 1 (on) or 0 (off); it answers like `Set`.
//!
//! `Set` (0xC1) byte 1 is the mask of fields to change (`field::*`); the others are ignored. The answer to `Get` and
//! to a good `Set` is [`LedStatus`]: the settings and, from byte 22, the live state. Errors are the short form
//! `[cmd, status, detail lo, detail hi]` with `BadArgument` and the offending byte as detail.

use crate::protocol::{REPORT_LEN, Status};
use steno_leds::color::Rgb;
use steno_leds::config::{Curve, LedConfig, Mode, SLOTS, Sync};
use steno_leds::engine::TEST_PATTERNS;

pub mod cmd {
    /// Settings and state.
    pub const GET: u8 = 0xC0;
    /// Change settings (RAM; applied at once).
    pub const SET: u8 = 0xC1;
    /// Write the settings to the store (one flash write; the keys stall for an erase if a new sector is needed).
    pub const SAVE: u8 = 0xC2;
    /// Test pattern: byte 1 = pattern (0 chain walk, 1 colours), 0xFF = stop.
    pub const TEST: u8 = 0xC3;
    /// Defaults into RAM (not saved).
    pub const DEFAULTS: u8 = 0xC4;
    /// Depth view: byte 1 = 1 on, 0 off (RAM only, never saved).
    pub const DEPTH_VIEW: u8 = 0xC5;
    pub const FIRST: u8 = 0xC0;
    pub const LAST: u8 = 0xCF;
}

/// `Set` field mask bits (byte 1).
pub mod field {
    pub const ENABLED: u8 = 1 << 0;
    pub const BRIGHTNESS: u8 = 1 << 1;
    pub const MODE: u8 = 1 << 2;
    pub const IDLE: u8 = 1 << 3;
    pub const SYNC: u8 = 1 << 4;
    pub const CAP: u8 = 1 << 5;
    pub const COLORS: u8 = 1 << 6;
    pub const STENO_LOOK: u8 = 1 << 7;
    pub const ALL: u8 = 0xFF;
}

/// `LedStatus::flags`.
pub mod flag {
    /// LED_EN is high.
    pub const POWERED: u8 = 1 << 0;
    /// Frames are going out.
    pub const SENDING: u8 = 1 << 1;
    pub const TESTING: u8 = 1 << 2;
    /// The host has configured the USB device (the LED budget exists).
    pub const USB_CONFIGURED: u8 = 1 << 3;
    /// The settings in RAM differ from the stored ones.
    pub const UNSAVED: u8 = 1 << 4;
    /// The depth view is on.
    pub const DEPTH_VIEW: u8 = 1 << 5;
}

pub const TEST_STOP: u8 = 0xFF;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Get,
    Set {
        mask: u8,
        cfg: LedConfig,
        colors: u8,
    },
    Save,
    Test(u8),
    Defaults,
    /// The depth view on or off.
    DepthView(bool),
}

fn put(cfg: &LedConfig, b: &mut [u8; REPORT_LEN]) {
    b[2] = u8::from(cfg.enabled);
    b[3] = cfg.brightness;
    b[4] = cfg.mode as u8;
    b[5] = cfg.idle_minutes;
    b[6] = cfg.sync as u8;
    b[7..9].copy_from_slice(&cfg.cap_ma.to_le_bytes());
    for (i, c) in cfg.colors.iter().enumerate() {
        b[10 + 3 * i..13 + 3 * i].copy_from_slice(&c.to_bytes());
    }
    b[28] = u8::from(!cfg.steno_look);
    b[29..33].copy_from_slice(&[
        cfg.base_curve.at,
        cfg.base_curve.level,
        cfg.effect_curve.at,
        cfg.effect_curve.level,
    ]);
}

fn read(b: &[u8; REPORT_LEN]) -> LedConfig {
    let mut cfg = LedConfig::DEFAULT;
    cfg.enabled = b[2] != 0;
    cfg.brightness = b[3];
    cfg.mode = Mode::from_u8(b[4]).unwrap_or(cfg.mode);
    cfg.idle_minutes = b[5];
    cfg.sync = Sync::from_u8(b[6]).unwrap_or(cfg.sync);
    cfg.cap_ma = u16::from_le_bytes([b[7], b[8]]);
    cfg.steno_look = b[28] == 0;
    cfg.base_curve = Curve {
        at: b[29],
        level: b[30],
    };
    cfg.effect_curve = Curve {
        at: b[31],
        level: b[32],
    };
    for (i, c) in cfg.colors.iter_mut().enumerate() {
        *c = Rgb::new(b[10 + 3 * i], b[11 + 3 * i], b[12 + 3 * i]);
    }
    cfg
}

impl Request {
    pub fn encode(&self) -> [u8; REPORT_LEN] {
        let mut b = [0u8; REPORT_LEN];
        match *self {
            Self::Get => b[0] = cmd::GET,
            Self::Set { mask, cfg, colors } => {
                b[0] = cmd::SET;
                b[1] = mask;
                put(&cfg, &mut b);
                b[9] = colors;
            }
            Self::Save => b[0] = cmd::SAVE,
            Self::Test(p) => {
                b[0] = cmd::TEST;
                b[1] = p;
            }
            Self::Defaults => b[0] = cmd::DEFAULTS,
            Self::DepthView(on) => {
                b[0] = cmd::DEPTH_VIEW;
                b[1] = u8::from(on);
            }
        }
        b
    }

    /// Checks every field the mask selects; the error is the answer's status and detail (the byte).
    pub fn decode(b: &[u8; REPORT_LEN]) -> Result<Self, (Status, u16)> {
        let bad = |byte: u16| Err((Status::BadArgument, byte));
        match b[0] {
            cmd::GET => Ok(Self::Get),
            cmd::SAVE => Ok(Self::Save),
            cmd::DEFAULTS => Ok(Self::Defaults),
            cmd::DEPTH_VIEW => match b[1] {
                0 => Ok(Self::DepthView(false)),
                1 => Ok(Self::DepthView(true)),
                _ => bad(1),
            },
            cmd::TEST => {
                if b[1] != TEST_STOP && b[1] >= TEST_PATTERNS {
                    return bad(1);
                }
                Ok(Self::Test(b[1]))
            }
            cmd::SET => {
                let mask = b[1];
                if mask & field::STENO_LOOK != 0 && b[28] > 1 {
                    return bad(28);
                }
                if mask & field::ENABLED != 0 && b[2] > 1 {
                    return bad(2);
                }
                if mask & field::MODE != 0 && Mode::from_u8(b[4]).is_none() {
                    return bad(4);
                }
                if mask & field::SYNC != 0 && Sync::from_u8(b[6]).is_none() {
                    return bad(6);
                }
                if mask & field::COLORS != 0 && (b[9] & 0xF0 != 0 || b[9] == 0) {
                    return bad(9);
                }
                Ok(Self::Set {
                    mask,
                    cfg: read(b),
                    colors: b[9],
                })
            }
            _ => Err((Status::UnknownCommand, 0)),
        }
    }
}

/// Applies the fields a `Set` selects.
///
/// A brightness or cap above the limits is clamped, not refused: a host that keeps older settings (keymux's settings
/// sync, a config file) still gets everything else through.
pub fn apply(cfg: &mut LedConfig, mask: u8, new: &LedConfig, colors: u8) {
    if mask & field::ENABLED != 0 {
        cfg.enabled = new.enabled;
    }
    if mask & field::BRIGHTNESS != 0 {
        cfg.brightness = new.brightness;
    }
    if mask & field::MODE != 0 {
        cfg.mode = new.mode;
    }
    if mask & field::IDLE != 0 {
        cfg.idle_minutes = new.idle_minutes;
    }
    if mask & field::SYNC != 0 {
        cfg.sync = new.sync;
    }
    if mask & field::CAP != 0 {
        cfg.cap_ma = new.cap_ma;
    }
    if mask & field::STENO_LOOK != 0 {
        cfg.steno_look = new.steno_look;
    }
    if mask & field::COLORS != 0 {
        for s in 0..SLOTS {
            if colors & (1 << s) != 0 {
                cfg.colors[s] = new.colors[s];
            }
        }
    }
    if new.base_curve.at != 0 {
        cfg.base_curve = new.base_curve;
    }
    if new.effect_curve.at != 0 {
        cfg.effect_curve = new.effect_curve;
    }
    *cfg = cfg.clamped();
}

/// The answer to `Get` and `Set`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LedStatus {
    pub cfg: LedConfig,
    pub flags: u8,
    /// Estimated LED current of the last frame, mA.
    pub ma: u16,
    /// The factor the cap applied, 256 = none.
    pub limit: u16,
    /// The profile slot whose colour shows.
    pub slot: u8,
}

impl LedStatus {
    /// Answer to command `c` (`GET` or `SET`).
    pub fn encode(&self, c: u8) -> [u8; REPORT_LEN] {
        let mut b = [0u8; REPORT_LEN];
        b[0] = c;
        put(&self.cfg, &mut b);
        b[22] = self.flags;
        b[23..25].copy_from_slice(&self.ma.to_le_bytes());
        b[25..27].copy_from_slice(&self.limit.to_le_bytes());
        b[27] = self.slot;
        b
    }

    /// Host side. `None` for a non-ok answer or a value that does not parse.
    pub fn decode(b: &[u8; REPORT_LEN]) -> Option<Self> {
        if b[1] != 0 || Mode::from_u8(b[4]).is_none() || Sync::from_u8(b[6]).is_none() {
            return None;
        }
        Some(Self {
            cfg: read(b),
            flags: b[22],
            ma: u16::from_le_bytes([b[23], b[24]]),
            limit: u16::from_le_bytes([b[25], b[26]]),
            slot: b[27],
        })
    }
}
