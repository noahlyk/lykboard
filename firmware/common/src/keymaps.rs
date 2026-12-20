//! Run-time keymaps: per profile slot, `NUM_LAYERS` layers of actions, layer priorities, mod-tap settings and a
//! mode per key, plus the flash page that stores all slots (inside the settings image, `store`).
//!
//! The defaults are the compile-time tables in `keymap` (layer 0 `BASE`, 1 `FN_LAYER`, 2 `MOUSE_LAYER`) plus each
//! slot's profile keys (`keymap::slot_defaults`). A saved keymap page replaces them. Fn is above the mouse layer (priority 2 against 1), which keeps "the
//! Fn layer wins while Fn is held".
//!
//! Page layout (little endian, `PAGE_BYTES`, padded with 0xFF to the 16-byte row):
//!
//! | offset | size | field |
//! |--------|------|-------|
//! | 0 | 4 | magic `"STKM"` |
//! | 4 | 2 | version (`PAGE_VERSION`) |
//! | 6 | 2 | key count |
//! | 8 | 4 | key table hash |
//! | 12 | 1 | slot count |
//! | 13 | 1 | layer count |
//! | 14 | 2 | reserved, 0 |
//! | 16 + s * `SLOT_LEN` | | slot s: priorities (`NUM_LAYERS`, padded to 8), mod-tap settings (`MT_LEN`), key modes (`NUM_KEYS`), actions (`NUM_LAYERS` x `NUM_KEYS` x 4) |
//! | `PAGE_CRC_OFFSET` | 4 | CRC-32 of everything before it |
//!
//! An action is 4 bytes: kind, then 3 bytes of arguments (`Action::encode`).
//!
//! Version 2 has the layout of version 1; its slot 3 is `raw`, where version 1 had `practice`. A version 1 page
//! loads with slot 3 replaced by the raw keymap, and any `Profile(3, _)` key in another slot (the old practice key)
//! turned back into what the common tables have on that key.

use crate::crc::Crc32;
use crate::keymap::{Action, BASE, FN_LAYER, MOUSE_LAYER, Sub, slot_defaults};
use crate::keytable::{KEY_IDS, NUM_KEYS, TABLE_HASH, key_index};
use crate::mouse::{BUTTONS, MouseAction};
use crate::profile::NUM_SLOTS;
use keyengine::Hand;
use keyengine::engine::{self, ExtraAction, Timing};
use keyengine::layers::MAX_LAYERS;
use keyengine::mt::MtConfig;

pub const NUM_LAYERS: usize = 6;
pub const LAYER_BASE: u8 = 0;
pub const LAYER_FN: u8 = 1;
pub const LAYER_MOUSE: u8 = 2;
/// Layers 3-5 are free; the default profiles use them for these.
pub const LAYER_NAV: u8 = 3;
pub const LAYER_NOHRM: u8 = 4;
pub const LAYER_CMD: u8 = 5;
pub const LAYER_NAMES: [&str; NUM_LAYERS] = ["base", "fn", "mouse", "nav", "nohrm", "cmd"];
/// Default priorities: Fn above the mouse layer, user layers like keymux's default (1).
pub const DEFAULT_PRIORITY: [u8; NUM_LAYERS] = [0, 2, 1, 1, 1, 1];

pub const ACTION_LEN: usize = 4;
pub const MT_LEN: usize = 24;
pub const SLOT_LEN: usize = 8 + MT_LEN + NUM_KEYS + NUM_LAYERS * NUM_KEYS * ACTION_LEN;
pub const PAGE_MAGIC: u32 = u32::from_le_bytes(*b"STKM");
pub const PAGE_VERSION: u16 = 2;
/// The last version with a `practice` slot 3 (same layout).
pub const PAGE_VERSION_V1: u16 = 1;
pub const HEADER_LEN: usize = 16;
pub const PAGE_CRC_OFFSET: usize = HEADER_LEN + NUM_SLOTS * SLOT_LEN;
pub const PAGE_LEN: usize = PAGE_CRC_OFFSET + 4;
pub const PAGE_BYTES: usize = PAGE_LEN.div_ceil(16) * 16;

/// Board actions the engine latches and hands back (`keymap::Keyboard`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extra {
    Consumer(u16),
    Mouse(MouseAction),
    Bootloader,
    ToggleWasd,
    Cmd(u16),
    Profile(u8, u8),
    GameMode,
    Led(u8),
    Knob(u8),
}

impl ExtraAction for Extra {
    fn is_key_like(&self) -> bool {
        matches!(self, Self::Consumer(_) | Self::Mouse(_) | Self::Knob(_))
    }
}

/// What a key does with its depth.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum KeyMode {
    /// A key, nothing else (the depth stream still shows it when it is on).
    #[default]
    Normal = 0,
    /// A key, and a reason for the depth stream's activity filter to send a frame (`stream::Filter`).
    Stream = 1,
    /// The host processes this key from the depth stream; the board sends no key for it. Falls back to `Normal`
    /// when the host's heartbeat stops (`modes::Modes`).
    Raw = 2,
}

impl KeyMode {
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Normal),
            1 => Some(Self::Stream),
            2 => Some(Self::Raw),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Stream => "stream",
            Self::Raw => "raw",
        }
    }
}

/// Mod-tap, tap-dance and one-shot settings of a slot (keymux `mt_config`, `tapping_term_ms`,
/// `double_tap_window_ms`, `oneshot_timeout_ms`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MtSettings {
    pub mt: MtConfig,
    /// Tap-dance window (keymux `double_tap_window_ms`, 250).
    pub dance_window_ms: u16,
    pub oneshot_timeout_ms: u16,
    /// Learn tap statistics and adaptive timing in this slot (keymux pauses it in game mode: off in `gaming`).
    pub learn: bool,
    /// Scans a tap made up by the board stays down (`keyengine::queue`).
    pub tap_scans: u8,
}

mod flag {
    pub const PERMISSIVE: u8 = 1 << 0;
    pub const ROLL: u8 = 1 << 1;
    pub const CHORD: u8 = 1 << 2;
    pub const MULTI_MOD: u8 = 1 << 3;
    pub const ADAPTIVE: u8 = 1 << 4;
    pub const PREDICTIVE: u8 = 1 << 5;
    pub const DOUBLE_TAP_HOLD: u8 = 1 << 6;
    pub const UNWRAP: u8 = 1 << 7;
    pub const HOLD_TAPS: u8 = 1 << 0;
    pub const LEARN: u8 = 1 << 1;
}

impl MtSettings {
    pub const DEFAULT: Self = Self {
        mt: MtConfig::DEFAULT,
        dance_window_ms: Timing::DEFAULT.dance_window_ms,
        oneshot_timeout_ms: Timing::DEFAULT.oneshot_timeout_ms,
        learn: true,
        tap_scans: keyengine::queue::DEFAULT_TAP_SCANS,
    };

    /// The owner's keymux `mt_config` and `tapping_term_ms`: what the default profiles run with.
    pub const OWNER: Self = Self {
        mt: MtConfig {
            tapping_term_ms: 130,
            permissive_hold: true,
            same_hand_roll_detection: false,
            opposite_hand_chord_detection: true,
            multi_mod_detection: true,
            multi_mod_threshold: 2,
            adaptive_timing: true,
            predictive_scoring: true,
            roll_detection_window_ms: 150,
            chord_detection_window_ms: 50,
            double_tap_then_hold: true,
            double_tap_window_ms: 100,
            cross_hand_unwrap: true,
            adaptive_target_margin_ms: 15,
            hold_do_nothing_emits_tap: true,
        },
        ..Self::DEFAULT
    };

    pub const fn engine(&self) -> MtConfig {
        self.mt
    }

    pub const fn timing(&self) -> Timing {
        Timing {
            dance_window_ms: self.dance_window_ms,
            oneshot_timeout_ms: self.oneshot_timeout_ms,
        }
    }

    pub fn encode(&self) -> [u8; MT_LEN] {
        let m = &self.mt;
        let mut b = [0u8; MT_LEN];
        let put =
            |b: &mut [u8; MT_LEN], o: usize, v: u16| b[o..o + 2].copy_from_slice(&v.to_le_bytes());
        put(&mut b, 0, m.tapping_term_ms);
        put(&mut b, 2, m.roll_detection_window_ms);
        put(&mut b, 4, m.chord_detection_window_ms);
        put(&mut b, 6, m.double_tap_window_ms);
        put(&mut b, 8, m.adaptive_target_margin_ms);
        put(&mut b, 10, self.dance_window_ms);
        put(&mut b, 12, self.oneshot_timeout_ms);
        b[14] = m.multi_mod_threshold;
        let f = |on: bool, bit: u8| if on { bit } else { 0 };
        b[15] = f(m.permissive_hold, flag::PERMISSIVE)
            | f(m.same_hand_roll_detection, flag::ROLL)
            | f(m.opposite_hand_chord_detection, flag::CHORD)
            | f(m.multi_mod_detection, flag::MULTI_MOD)
            | f(m.adaptive_timing, flag::ADAPTIVE)
            | f(m.predictive_scoring, flag::PREDICTIVE)
            | f(m.double_tap_then_hold, flag::DOUBLE_TAP_HOLD)
            | f(m.cross_hand_unwrap, flag::UNWRAP);
        b[16] = f(m.hold_do_nothing_emits_tap, flag::HOLD_TAPS) | f(self.learn, flag::LEARN);
        b[17] = self.tap_scans;
        b
    }

    /// Structural decode (reserved bits and bytes must be 0); values are checked by `validate`.
    pub fn decode(b: &[u8]) -> Option<Self> {
        let b = b.get(..MT_LEN)?;
        if b[16] & !(flag::HOLD_TAPS | flag::LEARN) != 0 || b[18..].iter().any(|&x| x != 0) {
            return None;
        }
        let g = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
        let on = |byte: u8, bit: u8| byte & bit != 0;
        Some(Self {
            mt: MtConfig {
                tapping_term_ms: g(0),
                roll_detection_window_ms: g(2),
                chord_detection_window_ms: g(4),
                double_tap_window_ms: g(6),
                adaptive_target_margin_ms: g(8),
                multi_mod_threshold: b[14],
                permissive_hold: on(b[15], flag::PERMISSIVE),
                same_hand_roll_detection: on(b[15], flag::ROLL),
                opposite_hand_chord_detection: on(b[15], flag::CHORD),
                multi_mod_detection: on(b[15], flag::MULTI_MOD),
                adaptive_timing: on(b[15], flag::ADAPTIVE),
                predictive_scoring: on(b[15], flag::PREDICTIVE),
                double_tap_then_hold: on(b[15], flag::DOUBLE_TAP_HOLD),
                cross_hand_unwrap: on(b[15], flag::UNWRAP),
                hold_do_nothing_emits_tap: on(b[16], flag::HOLD_TAPS),
            },
            dance_window_ms: g(10),
            oneshot_timeout_ms: g(12),
            learn: on(b[16], flag::LEARN),
            tap_scans: b[17],
        })
    }

    pub const fn validate(&self) -> Result<(), &'static str> {
        let m = &self.mt;
        if m.tapping_term_ms == 0 || m.tapping_term_ms > 5000 {
            return Err("tapping term must be 1..5000 ms");
        }
        if m.roll_detection_window_ms > 5000
            || m.chord_detection_window_ms > 5000
            || m.double_tap_window_ms > 5000
            || self.dance_window_ms > 5000
            || m.adaptive_target_margin_ms > 1000
        {
            return Err("windows must be at most 5000 ms, the adaptive margin at most 1000 ms");
        }
        if self.dance_window_ms == 0 || self.oneshot_timeout_ms == 0 {
            return Err("tap-dance window and one-shot timeout must not be 0");
        }
        if m.multi_mod_threshold < 2 {
            return Err("multi-mod threshold must be at least 2");
        }
        if self.tap_scans == 0 {
            return Err("tap length must be at least one scan");
        }
        Ok(())
    }
}

/// Mouse action codes on the wire and in the page.
pub const fn mouse_code(m: MouseAction) -> u8 {
    match m {
        MouseAction::Left => 0,
        MouseAction::Right => 1,
        MouseAction::Up => 2,
        MouseAction::Down => 3,
        MouseAction::WheelUp => 4,
        MouseAction::WheelDown => 5,
        MouseAction::PanLeft => 6,
        MouseAction::PanRight => 7,
        MouseAction::Button(n) => 0x10 + n,
    }
}

pub const fn mouse_from_code(c: u8) -> Option<MouseAction> {
    Some(match c {
        0 => MouseAction::Left,
        1 => MouseAction::Right,
        2 => MouseAction::Up,
        3 => MouseAction::Down,
        4 => MouseAction::WheelUp,
        5 => MouseAction::WheelDown,
        6 => MouseAction::PanLeft,
        7 => MouseAction::PanRight,
        0x11..=0x1F if c - 0x10 <= BUTTONS => MouseAction::Button(c - 0x10),
        _ => return None,
    })
}

/// Action kinds (byte 0 of an encoded action).
pub mod kind {
    pub const TRANSPARENT: u8 = 0;
    pub const NO_OP: u8 = 1;
    pub const KEY: u8 = 2;
    pub const KEY_MODS: u8 = 3;
    pub const CONSUMER: u8 = 4;
    pub const FN: u8 = 5;
    pub const MOUSE_LAYER: u8 = 6;
    pub const BOOTLOADER: u8 = 7;
    pub const TOGGLE_WASD: u8 = 8;
    pub const MOUSE: u8 = 9;
    pub const MO: u8 = 10;
    pub const TG: u8 = 11;
    pub const TO: u8 = 12;
    pub const MOD_TAP: u8 = 13;
    pub const TAP_DANCE: u8 = 14;
    pub const ONE_SHOT: u8 = 15;
    pub const CMD: u8 = 16;
    pub const PROFILE: u8 = 17;
    pub const SOCD: u8 = 18;
    pub const GAME_MODE: u8 = 19;
    pub const LED: u8 = 20;
    pub const KNOB: u8 = 21;
}

/// A tap-dance part in 12 bits: kind (4 bits: 0 key, 1 MO, 2 TG, 3 TO, 4 one-shot) and an 8-bit argument. Keys
/// with modifiers do not fit and are refused.
const fn sub_encode(s: Sub) -> Option<u16> {
    let (k, a) = match s {
        Sub::Key(u) => (0u16, u),
        Sub::Mo(l) => (1, l),
        Sub::Tg(l) => (2, l),
        Sub::To(l) => (3, l),
        Sub::OneShot(m) => (4, m),
        Sub::KeyMods(..) => return None,
    };
    Some(k << 8 | a as u16)
}

const fn sub_decode(v: u16) -> Option<Sub> {
    let a = (v & 0xFF) as u8;
    Some(match v >> 8 {
        0 => Sub::Key(a),
        1 => Sub::Mo(a),
        2 => Sub::Tg(a),
        3 => Sub::To(a),
        4 => Sub::OneShot(a),
        _ => return None,
    })
}

impl Action {
    /// 4 bytes: kind, arguments. `None` for an action that cannot be stored (a tap-dance part with modifiers).
    pub fn encode(self) -> Option<[u8; ACTION_LEN]> {
        let le = |v: u16| v.to_le_bytes();
        Some(match self {
            Self::Transparent => [kind::TRANSPARENT, 0, 0, 0],
            Self::NoOp => [kind::NO_OP, 0, 0, 0],
            Self::Key(u) => [kind::KEY, u, 0, 0],
            Self::KeyMods(u, m) => [kind::KEY_MODS, u, m, 0],
            Self::Consumer(u) => [kind::CONSUMER, le(u)[0], le(u)[1], 0],
            Self::Fn => [kind::FN, 0, 0, 0],
            Self::MouseLayer => [kind::MOUSE_LAYER, 0, 0, 0],
            Self::Bootloader => [kind::BOOTLOADER, 0, 0, 0],
            Self::ToggleWasd => [kind::TOGGLE_WASD, 0, 0, 0],
            Self::Mouse(m) => [kind::MOUSE, mouse_code(m), 0, 0],
            Self::Mo(l) => [kind::MO, l, 0, 0],
            Self::Tg(l) => [kind::TG, l, 0, 0],
            Self::To(l) => [kind::TO, l, 0, 0],
            Self::ModTap(t, h) => [kind::MOD_TAP, t, h, 0],
            Self::TapDance(a, b) => {
                let (Some(a), Some(b)) = (sub_encode(a), sub_encode(b)) else {
                    return None;
                };
                let v = (a as u32) | (b as u32) << 12;
                [kind::TAP_DANCE, v as u8, (v >> 8) as u8, (v >> 16) as u8]
            }
            Self::OneShot(m) => [kind::ONE_SHOT, m, 0, 0],
            Self::Cmd(id) => [kind::CMD, le(id)[0], le(id)[1], 0],
            Self::Profile(s, l) => [kind::PROFILE, s, l, 0],
            Self::Socd(u, o) => [kind::SOCD, u, o, 0],
            Self::GameMode => [kind::GAME_MODE, 0, 0, 0],
            Self::Led(c) => [kind::LED, c, 0, 0],
            Self::Knob(c) => [kind::KNOB, c, 0, 0],
        })
    }

    /// Structural decode (known kind, unused bytes 0); values are checked by `validate`.
    pub fn decode(b: [u8; ACTION_LEN]) -> Option<Self> {
        let u16_ = u16::from_le_bytes([b[1], b[2]]);
        let unused = |from: usize| {
            let mut i = from;
            while i < ACTION_LEN {
                if b[i] != 0 {
                    return false;
                }
                i += 1;
            }
            true
        };
        let (a, used) = match b[0] {
            kind::TRANSPARENT => (Self::Transparent, 1),
            kind::NO_OP => (Self::NoOp, 1),
            kind::KEY => (Self::Key(b[1]), 2),
            kind::KEY_MODS => (Self::KeyMods(b[1], b[2]), 3),
            kind::CONSUMER => (Self::Consumer(u16_), 3),
            kind::FN => (Self::Fn, 1),
            kind::MOUSE_LAYER => (Self::MouseLayer, 1),
            kind::BOOTLOADER => (Self::Bootloader, 1),
            kind::TOGGLE_WASD => (Self::ToggleWasd, 1),
            kind::MOUSE => (Self::Mouse(mouse_from_code(b[1])?), 2),
            kind::MO => (Self::Mo(b[1]), 2),
            kind::TG => (Self::Tg(b[1]), 2),
            kind::TO => (Self::To(b[1]), 2),
            kind::MOD_TAP => (Self::ModTap(b[1], b[2]), 3),
            kind::TAP_DANCE => {
                let v = b[1] as u32 | (b[2] as u32) << 8 | (b[3] as u32) << 16;
                match (sub_decode((v & 0xFFF) as u16), sub_decode((v >> 12) as u16)) {
                    (Some(x), Some(y)) => (Self::TapDance(x, y), 4),
                    _ => return None,
                }
            }
            kind::ONE_SHOT => (Self::OneShot(b[1]), 2),
            kind::CMD => (Self::Cmd(u16_), 3),
            kind::PROFILE => (Self::Profile(b[1], b[2]), 3),
            kind::SOCD => (Self::Socd(b[1], b[2]), 3),
            kind::GAME_MODE => (Self::GameMode, 1),
            kind::LED => (Self::Led(b[1]), 2),
            kind::KNOB => (Self::Knob(b[1]), 2),
            _ => return None,
        };
        if unused(used) { Some(a) } else { None }
    }

    /// Values that make sense on this board: layers below `NUM_LAYERS`, modifiers where a modifier is meant,
    /// existing slots, storable tap-dance parts.
    pub fn validate(self) -> Result<(), &'static str> {
        let layer_ok = |l: u8| (l as usize) < NUM_LAYERS;
        let sub_ok = |s: Sub| match s {
            Sub::Key(_) => true,
            Sub::Mo(l) | Sub::Tg(l) | Sub::To(l) => layer_ok(l),
            Sub::OneShot(m) => keyengine::is_modifier(m),
            Sub::KeyMods(..) => false,
        };
        match self {
            Self::Mo(l) | Self::Tg(l) | Self::To(l) if !layer_ok(l) => Err("layer out of range"),
            Self::ModTap(t, h) if t == 0 || h == 0 => Err("mod-tap needs a tap and a hold usage"),
            Self::ModTap(_, h) if keyengine::held_layer(h).is_some_and(|l| !layer_ok(l)) => {
                Err("layer out of range")
            }
            Self::OneShot(m) if !keyengine::is_modifier(m) => {
                Err("one-shot needs a modifier usage (0xE0-0xE7)")
            }
            Self::TapDance(a, b) if !sub_ok(a) || !sub_ok(b) => {
                Err("tap-dance parts: key, MO/TG/TO of an existing layer, or a one-shot modifier")
            }
            Self::Profile(s, _) if s as usize >= NUM_SLOTS => Err("profile slot out of range"),
            Self::Profile(_, l) if !layer_ok(l) => Err("layer out of range"),
            Self::Led(c) if c >= crate::keymap::led::COUNT => Err("LED code out of range"),
            Self::Knob(c) if crate::knob::find(c).is_none() => Err("knob code out of range"),
            Self::Socd(u, o) if u == 0 || o == 0 || u == o => {
                Err("SOCD needs two different usages")
            }
            Self::Mouse(MouseAction::Button(n)) if n == 0 || n > BUTTONS => {
                Err("mouse button out of range")
            }
            _ => Ok(()),
        }
    }

    /// The engine's view of this action.
    pub const fn to_engine(self) -> engine::Action<Extra> {
        use engine::Action as E;
        match self {
            Self::Transparent => E::Transparent,
            Self::NoOp => E::NoOp,
            Self::Key(u) => E::Key(u),
            Self::KeyMods(u, m) => E::KeyMods(u, m),
            Self::Consumer(u) => E::Extra(Extra::Consumer(u)),
            Self::Fn => E::Mo(LAYER_FN),
            Self::MouseLayer => E::Mo(LAYER_MOUSE),
            Self::Bootloader => E::Extra(Extra::Bootloader),
            Self::ToggleWasd => E::Extra(Extra::ToggleWasd),
            Self::Mouse(m) => E::Extra(Extra::Mouse(m)),
            Self::Mo(l) => E::Mo(l),
            Self::Tg(l) => E::Tg(l),
            Self::To(l) => E::To(l),
            Self::ModTap(t, h) => E::ModTap(t, h),
            Self::TapDance(a, b) => E::TapDance(a, b),
            Self::OneShot(m) => E::OneShot(m),
            Self::Cmd(id) => E::Extra(Extra::Cmd(id)),
            Self::Profile(s, l) => E::Extra(Extra::Profile(s, l)),
            Self::Socd(u, o) => E::Socd(u, o),
            Self::GameMode => E::Extra(Extra::GameMode),
            Self::Led(c) => E::Extra(Extra::Led(c)),
            Self::Knob(c) => E::Extra(Extra::Knob(c)),
        }
    }
}

/// Which hand a key is under, from its id: columns 1-6 and thumbs T1-T2 left, the rest right.
pub const fn hand_of(id: &str) -> Hand {
    let b = id.as_bytes();
    if b.len() >= 2 && b[0] == b'T' {
        return if b[1] <= b'2' {
            Hand::Left
        } else {
            Hand::Right
        };
    }
    let mut i = 0;
    while i < b.len() && b[i] != b'C' {
        i += 1;
    }
    let mut col = 0u32;
    i += 1;
    while i < b.len() {
        col = col * 10 + (b[i] - b'0') as u32;
        i += 1;
    }
    if col == 0 {
        Hand::Unknown
    } else if col <= 6 {
        Hand::Left
    } else {
        Hand::Right
    }
}

const fn build_hands() -> [Hand; NUM_KEYS] {
    let mut h = [Hand::Unknown; NUM_KEYS];
    let mut i = 0;
    while i < NUM_KEYS {
        h[i] = hand_of(KEY_IDS[i]);
        i += 1;
    }
    h
}

/// Hand of every key, by key index.
pub const HANDS: [Hand; NUM_KEYS] = build_hands();

/// One slot's keymap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keymap {
    pub layers: [[Action; NUM_KEYS]; NUM_LAYERS],
    pub priority: [u8; NUM_LAYERS],
    pub mt: MtSettings,
    pub modes: [KeyMode; NUM_KEYS],
}

impl Keymap {
    /// The compile-time tables alone: no home-row mods, no profile keys.
    pub const fn plain() -> Self {
        let mut layers = [[Action::Transparent; NUM_KEYS]; NUM_LAYERS];
        let mut i = 0;
        while i < NUM_KEYS {
            layers[0][i] = BASE[i];
            if let Some(a) = FN_LAYER[i] {
                layers[1][i] = a;
            }
            if let Some(a) = MOUSE_LAYER[i] {
                layers[2][i] = a;
            }
            i += 1;
        }
        Self {
            layers,
            priority: DEFAULT_PRIORITY,
            mt: MtSettings::DEFAULT,
            modes: [KeyMode::Normal; NUM_KEYS],
        }
    }

    /// The boot protocol's keymap: the common tables, with Tab on the key left of Q (a BIOS needs it), F12 on the
    /// top-right key (the boot menu key of many BIOSes) and nothing on the profile key top left.
    pub const fn boot() -> Self {
        let mut map = Self::plain();
        let (Some(tab), Some(f12), Some(base)) =
            (key_index("R3C1"), key_index("R1C13"), key_index("R1C1"))
        else {
            panic!("pcb/layout.json has no R3C1, R1C13 or R1C1");
        };
        map.layers[0][tab] = Action::Key(crate::hid::key::TAB);
        map.layers[0][f12] = Action::Key(crate::hid::key::F12);
        map.layers[0][base] = Action::NoOp;
        map
    }

    /// The common tables, the slot's defaults (`keymap::slot_defaults`) and the owner's mod-tap settings; learning
    /// is off in the gaming slot (0), as keymux pauses it in game mode.
    pub const fn default_for_slot(slot: usize) -> Self {
        let mut map = Self::plain();
        let groups = slot_defaults(slot);
        let mut g = 0;
        while g < groups.len() {
            let mut i = 0;
            while i < groups[g].len() {
                let (layer, id, action) = groups[g][i];
                let Some(key) = key_index(id) else {
                    panic!("slot defaults name a key id that is not in pcb/layout.json");
                };
                map.layers[layer as usize][key] = action;
                i += 1;
            }
            g += 1;
        }
        if slot == crate::profile::RAW_SLOT {
            // raw has one layer: the Fn, mouse and user layers stay empty, and no timing feature is in use
            let mut l = 1;
            while l < NUM_LAYERS {
                map.layers[l] = [Action::Transparent; NUM_KEYS];
                l += 1;
            }
            map.mt = MtSettings::DEFAULT;
            map.mt.learn = false;
            return map;
        }
        map.mt = MtSettings::OWNER;
        map.mt.learn = slot != 0;
        map
    }

    pub fn engine_priorities(&self) -> [u8; MAX_LAYERS] {
        let mut p = [keyengine::layers::DEFAULT_PRIORITY; MAX_LAYERS];
        p[..NUM_LAYERS].copy_from_slice(&self.priority);
        p
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        self.mt.validate()?;
        for layer in &self.layers {
            for a in layer {
                a.validate()?;
                if a.encode().is_none() {
                    return Err("an action cannot be stored");
                }
            }
        }
        Ok(())
    }

    /// Any key in `Raw` mode.
    pub fn any_raw(&self) -> bool {
        self.modes.contains(&KeyMode::Raw)
    }

    fn encode_into(&self, b: &mut [u8]) {
        b[..8].fill(0);
        b[..NUM_LAYERS].copy_from_slice(&self.priority);
        b[8..8 + MT_LEN].copy_from_slice(&self.mt.encode());
        let mut o = 8 + MT_LEN;
        for (i, m) in self.modes.iter().enumerate() {
            b[o + i] = *m as u8;
        }
        o += NUM_KEYS;
        for layer in &self.layers {
            for a in layer {
                b[o..o + ACTION_LEN].copy_from_slice(&a.encode().unwrap_or([kind::NO_OP, 0, 0, 0]));
                o += ACTION_LEN;
            }
        }
    }

    fn decode(b: &[u8]) -> Option<Self> {
        let b = b.get(..SLOT_LEN)?;
        if b[NUM_LAYERS..8].iter().any(|&x| x != 0) {
            return None;
        }
        let mut k = Self::default_for_slot(1);
        k.priority.copy_from_slice(&b[..NUM_LAYERS]);
        k.mt = MtSettings::decode(&b[8..])?;
        let mut o = 8 + MT_LEN;
        for (i, m) in k.modes.iter_mut().enumerate() {
            *m = KeyMode::from_u8(b[o + i])?;
        }
        o += NUM_KEYS;
        for layer in &mut k.layers {
            for a in layer.iter_mut() {
                *a = Action::decode([b[o], b[o + 1], b[o + 2], b[o + 3]])?;
                o += ACTION_LEN;
            }
        }
        Some(k)
    }
}

impl engine::Keymap<Extra> for Keymap {
    fn layer_count(&self) -> usize {
        NUM_LAYERS
    }

    fn action(&self, layer: u8, key: u8) -> engine::Action<Extra> {
        self.layers
            .get(layer as usize)
            .and_then(|l| l.get(key as usize))
            .map_or(engine::Action::Transparent, |a| a.to_engine())
    }

    fn hand(&self, key: u8) -> Hand {
        HANDS.get(key as usize).copied().unwrap_or_default()
    }
}

/// Every slot's keymap: the contents of the keymap page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeymapSet {
    pub slots: [Keymap; NUM_SLOTS],
}

impl Default for KeymapSet {
    fn default() -> Self {
        Self::defaults()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageError {
    TooShort,
    Erased,
    BadMagic,
    BadVersion(u16),
    /// Key count, slot count or layer count differ.
    Shape,
    TableMismatch,
    BadCrc,
    /// A slot that does not decode or validate.
    BadContent(usize),
}

impl KeymapSet {
    pub const fn defaults() -> Self {
        Self {
            slots: [
                Keymap::default_for_slot(0),
                Keymap::default_for_slot(1),
                Keymap::default_for_slot(2),
                Keymap::default_for_slot(3),
            ],
        }
    }

    pub fn serialize(&self) -> [u8; PAGE_BYTES] {
        let mut b = [0xFFu8; PAGE_BYTES];
        b[0..4].copy_from_slice(&PAGE_MAGIC.to_le_bytes());
        b[4..6].copy_from_slice(&PAGE_VERSION.to_le_bytes());
        b[6..8].copy_from_slice(&(NUM_KEYS as u16).to_le_bytes());
        b[8..12].copy_from_slice(&TABLE_HASH.to_le_bytes());
        b[12] = NUM_SLOTS as u8;
        b[13] = NUM_LAYERS as u8;
        b[14..16].fill(0);
        for (s, k) in self.slots.iter().enumerate() {
            let o = HEADER_LEN + s * SLOT_LEN;
            k.encode_into(&mut b[o..o + SLOT_LEN]);
        }
        let mut crc = Crc32::new();
        crc.update(&b[..PAGE_CRC_OFFSET]);
        b[PAGE_CRC_OFFSET..PAGE_LEN].copy_from_slice(&crc.finish().to_le_bytes());
        b
    }

    pub fn deserialize(b: &[u8]) -> Result<Self, PageError> {
        if b.len() < PAGE_LEN {
            return Err(if b.iter().all(|&x| x == 0xFF) {
                PageError::Erased
            } else {
                PageError::TooShort
            });
        }
        if b[..PAGE_LEN].iter().all(|&x| x == 0xFF) {
            return Err(PageError::Erased);
        }
        let u16_at = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
        let u32_at = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        if u32_at(0) != PAGE_MAGIC {
            return Err(PageError::BadMagic);
        }
        let version = u16_at(4);
        if version != PAGE_VERSION && version != PAGE_VERSION_V1 {
            return Err(PageError::BadVersion(version));
        }
        if u16_at(6) as usize != NUM_KEYS
            || b[12] as usize != NUM_SLOTS
            || b[13] as usize != NUM_LAYERS
        {
            return Err(PageError::Shape);
        }
        let mut crc = Crc32::new();
        crc.update(&b[..PAGE_CRC_OFFSET]);
        if crc.finish() != u32_at(PAGE_CRC_OFFSET) {
            return Err(PageError::BadCrc);
        }
        if u32_at(8) != TABLE_HASH {
            return Err(PageError::TableMismatch);
        }
        let mut set = Self::defaults();
        for (s, k) in set.slots.iter_mut().enumerate() {
            let o = HEADER_LEN + s * SLOT_LEN;
            *k = Keymap::decode(&b[o..]).ok_or(PageError::BadContent(s))?;
            k.validate().map_err(|_| PageError::BadContent(s))?;
        }
        if version == PAGE_VERSION_V1 {
            set.migrate_from_practice();
        }
        Ok(set)
    }

    /// A version 1 page: slot 3 was `practice`, and slots 0 to 2 may have a key that went there.
    fn migrate_from_practice(&mut self) {
        let raw = crate::profile::RAW_SLOT;
        self.slots[raw] = Keymap::default_for_slot(raw);
        for (n, map) in self.slots.iter_mut().enumerate() {
            if n == raw {
                continue;
            }
            for (l, layer) in map.layers.iter_mut().enumerate() {
                for (key, a) in layer.iter_mut().enumerate() {
                    if matches!(*a, Action::Profile(s, _) if s as usize == raw) {
                        *a = match l {
                            0 => BASE[key],
                            1 => FN_LAYER[key].unwrap_or(Action::Transparent),
                            _ => Action::Transparent,
                        };
                    }
                }
            }
        }
    }

    /// `base` (stored, or defaults) with slot `slot` replaced by `keymap`.
    pub fn saved(mut base: Self, slot: usize, keymap: &Keymap) -> Result<Self, &'static str> {
        keymap.validate()?;
        *base.slots.get_mut(slot).ok_or("slot out of range")? = *keymap;
        Ok(base)
    }
}

/// Wire code for why the keymap page is not in use (0 = loaded from flash), like `profile::page_error_code`.
pub const fn page_error_code(e: Option<PageError>) -> u8 {
    match e {
        None => 0,
        Some(PageError::TooShort) => 1,
        Some(PageError::Erased) => 2,
        Some(PageError::BadMagic) => 3,
        Some(PageError::BadVersion(_)) => 4,
        Some(PageError::Shape) => 5,
        Some(PageError::TableMismatch) => 7,
        Some(PageError::BadCrc) => 8,
        Some(PageError::BadContent(_)) => 9,
    }
}

const _: () = {
    assert!(NUM_LAYERS <= MAX_LAYERS);
    assert!(NUM_LAYERS <= 8, "priorities are padded to 8 bytes");
    assert!(MT_LEN >= 18);
};
