//! Per-profile extras: analog WASD and multi-depth binds.
//!
//! Analog WASD turns the four keys into a gamepad stick; a bind makes a key send extra taps as it goes deeper. Both live
//! in the profile slot, are saved with it and are edited over the vendor channel.
//!
//! # Analog WASD
//!
//! `WasdMode::Digital` (the default): W A S D are ordinary keys. `WasdMode::Analog`: the four keys send no keyboard
//! usage at all; the scaled depth of each drives the left stick of the gamepad interface (`gamepad::left_stick`).
//! Only the gaming profile's mode runs (`profile::GAMING_SLOT`, `Engine::wasd_runs`): in typing, steno and raw the
//! four keys always type, whatever mode their slot has stored (it is kept, so a page or a config written before
//! still loads, but never compiled). The gaming mode flips live (Fn + G from any profile, or the host tool) without a
//! reflash. Which four keys are W A S D is part of the config (default: the
//! QWERTY positions), so a game profile can use arrows or any other four keys.
//!
//! Where each of the four keys goes in analog mode is the slot's `WasdMap`: its own direction on the left stick
//! (`stick`, the default: W up, A left, S down, D right), the right or the left trigger, or nothing. The preset
//! `racing` puts W on the right trigger and S on the left one, A and D stay on the stick's X: the controller layout of
//! driving games, where the triggers are throttle and brake and the stick's up and down only pitch the car in the air
//! (Rocket League). The depth of a key is the amount on its axis, the same curve for a trigger as for the stick.
//! A key mapped to `none` is not on the pad at all: it stays a normal key and types (its keymap action, as in digital
//! mode).
//!
//! **Stick SOCD** (`Extras::stick`, `stick::StickSocd`): while both keys of a stick axis are down (A and D, or W and S),
//! the axis points the way the slot's SOCD rule says (`last` by default: the key pressed last) and goes as far as the
//! deeper of the two keys, so a switch from one side to the other is instant, with no dip through the middle;
//! `classic` is the old difference of the two depths. The rules are in `stick`. Triggers are not paired: two keys on
//! one trigger give the deeper one.
//!
//! **Rocket League mode** is the preset `rocket` in analog mode (`WasdMap::ROCKET`, `Extras::is_rocket`): only A and
//! D are on the pad (the left stick's X, analog by depth: steering), W and S are `none`, so they keep typing their
//! letters (the game takes keyboard and controller at once: W/S drive as keys, A/D steer). Fn+G steps the gaming
//! slot through the three in order from whichever profile is active, each press at once (`WasdState`,
//! `Engine::cycle_wasd`): digital, analog (the slot's map), Rocket League, digital ...; leaving Rocket League mode
//! puts back the map the slot had before. RAM only; a save of the gaming profile keeps it.
//!
//! # Multi-depth binds
//!
//! A bind is "when key K goes deeper than D, tap usage U". It fires on the way down, once per press; the key must
//! come back above `D - REARM_BAND` to fire again. A tap is held for `tap_hold` scans (default 64 = 8 ms: a game
//! polling at 125 Hz still sees it) and followed by a gap of the same length so two taps in a row are two key
//! presses, never one long one. The taps are ORed into the keyboard report, so the key itself keeps working; set
//! `MUTE_KEY` on a bind to silence the key's own press while it exists ("five E in one stroke": five binds on E at
//! 20/40/60/80/100 % with E muted). Taps of a muted key still fire from the same depth reading, rapid trigger only
//! decides the key's own output.
//!
//! These are depth-triggered, not time-triggered (no tap-hold, no dual role): a key never changes meaning by how long
//! it is held, only by how far it is pressed.

use crate::hid::{NKRO_MAX_USAGE, key as hid_key};
use crate::keytable::{NUM_KEYS, key_index};
use crate::settings::TRAVEL_FULL;
use crate::stick::StickSocd;

/// Binds per profile slot.
pub const MAX_BINDS: usize = 12;
/// A bind re-arms once the key has come back this far above its depth (thousandths of travel).
pub const REARM_BAND: u16 = 30;
/// Default tap length in scans (8 ms at 8 kHz).
pub const DEFAULT_TAP_HOLD: u16 = 64;
/// Longest tap length in scans (0.5 s).
pub const MAX_TAP_HOLD: u16 = 4000;

pub const BIND_LEN: usize = 5;
/// Bytes one slot's extras take in the flash page.
pub const EXTRAS_LEN: usize = 8 + MAX_BINDS * BIND_LEN;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum WasdMode {
    #[default]
    Digital = 0,
    Analog = 1,
}

impl WasdMode {
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Digital),
            1 => Some(Self::Analog),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Digital => "digital",
            Self::Analog => "analog",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "digital" => Some(Self::Digital),
            "analog" => Some(Self::Analog),
            _ => None,
        }
    }

    #[must_use]
    pub const fn toggled(self) -> Self {
        match self {
            Self::Digital => Self::Analog,
            Self::Analog => Self::Digital,
        }
    }
}

/// Flag bits of a bind.
pub mod bind_flag {
    pub const ENABLED: u8 = 1 << 0;
    /// While this bind exists the key's own press sends nothing.
    pub const MUTE_KEY: u8 = 1 << 1;
    /// Fire on the way up (when the key comes back above `depth` after having been `REARM_BAND` beyond it), not on
    /// the way down.
    pub const ON_RELEASE: u8 = 1 << 2;
    /// No tap: the usage is down for as long as the key is beyond `depth` (a second key further down the stroke).
    pub const HOLD: u8 = 1 << 3;
    pub const ALL: u8 = ENABLED | MUTE_KEY | ON_RELEASE | HOLD;
}

/// "Past `depth` on `key`, tap `usage`."
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DepthBind {
    pub key: u8,
    /// Scaled depth (thousandths of travel after the dead zones), 1..=`TRAVEL_FULL`.
    pub depth: u16,
    /// Keyboard page usage (letters, digits, ... or a modifier).
    pub usage: u8,
    pub flags: u8,
}

impl DepthBind {
    pub const fn enabled(&self) -> bool {
        self.flags & bind_flag::ENABLED != 0
    }

    pub const fn mutes_key(&self) -> bool {
        self.enabled() && self.flags & bind_flag::MUTE_KEY != 0
    }

    pub const fn validate(&self) -> Result<(), &'static str> {
        if self.flags & !bind_flag::ALL != 0 {
            return Err("unknown bind flag");
        }
        if !self.enabled() {
            return Ok(()); // a disabled slot keeps whatever is in it
        }
        if self.flags & bind_flag::ON_RELEASE != 0 && self.flags & bind_flag::HOLD != 0 {
            return Err("a bind is either on-release or hold, not both");
        }
        if self.key as usize >= NUM_KEYS {
            return Err("bind key out of range");
        }
        if self.depth == 0 || self.depth > TRAVEL_FULL {
            return Err("bind depth must be 1..=1000");
        }
        if !(hid_key::is_modifier(self.usage)
            || (self.usage >= hid_key::A && self.usage <= NKRO_MAX_USAGE))
        {
            return Err("bind usage is not a keyboard usage");
        }
        Ok(())
    }

    pub const fn encode(&self) -> [u8; BIND_LEN] {
        let d = self.depth.to_le_bytes();
        [self.key, d[0], d[1], self.usage, self.flags]
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        let b = b.get(..BIND_LEN)?;
        Some(Self {
            key: b[0],
            depth: u16::from_le_bytes([b[1], b[2]]),
            usage: b[3],
            flags: b[4],
        })
    }
}

/// Where one WASD key goes in analog mode (2 bits of `WasdMap`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum WasdTarget {
    /// The key's own direction on the left stick: W up (Y-), A left (X-), S down (Y+), D right (X+).
    #[default]
    Stick = 0,
    /// The right trigger (HID Rz, Linux `ABS_RZ`): throttle in a driving game.
    RightTrigger = 1,
    /// The left trigger (HID Z, Linux `ABS_Z`): brake / reverse.
    LeftTrigger = 2,
    /// Not on the pad: the key stays a normal key and types, as in digital mode.
    Off = 3,
}

impl WasdTarget {
    pub const fn from_bits(v: u8) -> Self {
        match v & 3 {
            0 => Self::Stick,
            1 => Self::RightTrigger,
            2 => Self::LeftTrigger,
            _ => Self::Off,
        }
    }

    /// The name of this target for key `k` (`W`, `A`, `S` or `D`): `LY-`, `LX-`, `LY+`, `LX+` for the
    /// stick, `RT`, `LT`, `none`.
    pub const fn name(self, k: usize) -> &'static str {
        match self {
            Self::Stick => STICK_NAMES[k & 3],
            Self::RightTrigger => "RT",
            Self::LeftTrigger => "LT",
            Self::Off => "none",
        }
    }
}

/// Stick directions of W A S D, as `WasdTarget::name` spells them.
pub const STICK_NAMES: [&str; 4] = ["LY-", "LX-", "LY+", "LX+"];
/// Key letters of a map, in `WasdKeys` order.
pub const WASD_LETTERS: [&str; 4] = ["W", "A", "S", "D"];

/// Where W A S D go in analog mode.
///
/// 2 bits per key (`WasdTarget`), W in bits 0-1, A 2-3, S 4-5, D 6-7. Every byte is a valid map, and 0 (all `Stick`)
/// is the stick as it always was, so a page or a request from before the map reads as `stick`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WasdMap(pub u8);

impl WasdMap {
    /// W A S D on the left stick.
    pub const STICK: Self = Self(0);
    /// W right trigger, S left trigger, A and D the left stick's X; nothing on Y.
    pub const RACING: Self = Self::of([
        WasdTarget::RightTrigger,
        WasdTarget::Stick,
        WasdTarget::LeftTrigger,
        WasdTarget::Stick,
    ]);
    /// Rocket League mode: A and D the left stick's X (steering, analog by depth), W and S not on the pad (they type).
    pub const ROCKET: Self = Self::of([
        WasdTarget::Off,
        WasdTarget::Stick,
        WasdTarget::Off,
        WasdTarget::Stick,
    ]);
    /// The named presets, as the host tool and the page show them.
    pub const PRESETS: [(&'static str, Self); 3] = [
        ("stick", Self::STICK),
        ("racing", Self::RACING),
        ("rocket", Self::ROCKET),
    ];

    pub const fn of(t: [WasdTarget; 4]) -> Self {
        Self(t[0] as u8 | (t[1] as u8) << 2 | (t[2] as u8) << 4 | (t[3] as u8) << 6)
    }

    /// Key `k` (`W`, `A`, `S`, `D`) is on the pad (in analog mode it sends no keyboard output).
    pub const fn on_pad(self, k: usize) -> bool {
        !matches!(self.target(k), WasdTarget::Off)
    }

    /// Target of key `k` (`W`, `A`, `S`, `D`).
    pub const fn target(self, k: usize) -> WasdTarget {
        WasdTarget::from_bits(self.0 >> (2 * (k & 3)))
    }

    pub const fn targets(self) -> [WasdTarget; 4] {
        [
            self.target(W),
            self.target(A),
            self.target(S),
            self.target(D),
        ]
    }

    /// The preset's name, if this map is one.
    pub fn preset(self) -> Option<&'static str> {
        Self::PRESETS
            .iter()
            .find(|(_, m)| *m == self)
            .map(|(n, _)| *n)
    }

    /// A preset name (`stick`, `racing`, `rocket`) or a list `W=RT,S=LT,A=LX-,D=LX+` (letters in any case and order; a key
    /// not listed stays on the stick). A key takes its own stick direction (or `stick`), `RT`, `LT` or `none`.
    pub fn parse(s: &str) -> Result<Self, &'static str> {
        let s = s.trim();
        if let Some(&(_, m)) = Self::PRESETS
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(s))
        {
            return Ok(m);
        }
        let mut t = [WasdTarget::Stick; 4];
        let mut seen = [false; 4];
        for part in s.split(',') {
            let (key, to) = part
                .split_once('=')
                .ok_or("a map is stick, racing, rocket or W=RT,S=LT,A=LX-,D=LX+")?;
            let k = WASD_LETTERS
                .iter()
                .position(|l| l.eq_ignore_ascii_case(key.trim()))
                .ok_or("map keys are W, A, S and D")?;
            if seen[k] {
                return Err("a key is mapped twice");
            }
            seen[k] = true;
            let to = to.trim();
            t[k] = if to.eq_ignore_ascii_case(STICK_NAMES[k]) || to.eq_ignore_ascii_case("stick") {
                WasdTarget::Stick
            } else if to.eq_ignore_ascii_case("RT") {
                WasdTarget::RightTrigger
            } else if to.eq_ignore_ascii_case("LT") {
                WasdTarget::LeftTrigger
            } else if to.eq_ignore_ascii_case("none") || to.eq_ignore_ascii_case("off") {
                WasdTarget::Off
            } else {
                return Err(
                    "a key goes to its own stick direction (W=LY-, A=LX-, S=LY+, D=LX+), RT, LT or none",
                );
            };
        }
        Ok(Self::of(t))
    }
}

/// What the WASD keys do, in the order Fn+G steps through them.
///
/// `Engine::cycle_wasd`, `ToggleWasd`: `Digital` (W A S D are keys), `Analog` (on the gamepad with the slot's map,
/// `stick` by default), `Rocket` (Rocket League mode: analog with `WasdMap::ROCKET`), then `Digital` again. The
/// value is the `ToggleWasd` ack's detail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum WasdState {
    Digital = 0,
    Analog = 1,
    Rocket = 2,
}

impl WasdState {
    /// What the keys of `e` do.
    pub fn of(e: &Extras) -> Self {
        match e.mode {
            WasdMode::Digital => Self::Digital,
            WasdMode::Analog if e.map == WasdMap::ROCKET => Self::Rocket,
            WasdMode::Analog => Self::Analog,
        }
    }

    /// The next one Fn+G goes to.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Digital => Self::Analog,
            Self::Analog => Self::Rocket,
            Self::Rocket => Self::Digital,
        }
    }

    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Digital),
            1 => Some(Self::Analog),
            2 => Some(Self::Rocket),
            _ => None,
        }
    }

    /// `digital`, `analog` or `rocket`, as `show_name`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Digital => "digital",
            Self::Analog => "analog",
            Self::Rocket => "rocket",
        }
    }
}

/// `digital`, `analog` or `rocket` (analog with `WasdMap::ROCKET`): the WASD mode as the host tool shows it.
pub fn show_name(mode: WasdMode, map: WasdMap) -> &'static str {
    match mode {
        WasdMode::Analog if map == WasdMap::ROCKET => "rocket",
        m => m.name(),
    }
}

/// W A S D key indices, in this order.
pub type WasdKeys = [u8; 4];
pub const W: usize = 0;
pub const A: usize = 1;
pub const S: usize = 2;
pub const D: usize = 3;

const fn qwerty(id: &str) -> u8 {
    match key_index(id) {
        Some(i) => i as u8,
        None => panic!("layout has no such key"),
    }
}

/// W A S D where the QWERTY layer has them.
pub const DEFAULT_WASD_KEYS: WasdKeys = [
    qwerty("R3C3"),
    qwerty("R4C2"),
    qwerty("R4C3"),
    qwerty("R4C4"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extras {
    pub mode: WasdMode,
    pub wasd: WasdKeys,
    /// Where the four keys go in analog mode (byte 7 of the encoding, reserved and 0 before the map: `stick`).
    pub map: WasdMap,
    /// SOCD of the stick's two axes (bits 4-6 of byte 0, 0 before stick SOCD: `auto`).
    pub stick: StickSocd,
    pub tap_hold: u16,
    pub binds: [DepthBind; MAX_BINDS],
}

impl Default for Extras {
    fn default() -> Self {
        Self::new()
    }
}

impl Extras {
    pub const fn new() -> Self {
        Self {
            mode: WasdMode::Digital,
            wasd: DEFAULT_WASD_KEYS,
            map: WasdMap::STICK,
            stick: StickSocd::Auto,
            tap_hold: DEFAULT_TAP_HOLD,
            binds: [DepthBind {
                key: 0,
                depth: 0,
                usage: 0,
                flags: 0,
            }; MAX_BINDS],
        }
    }

    /// Rocket League mode: analog with the `rocket` map (A/D steer on the pad, W/S type).
    pub fn is_rocket(&self) -> bool {
        self.mode == WasdMode::Analog && self.map == WasdMap::ROCKET
    }

    /// Key `k` (`W`, `A`, `S`, `D`) is on the gamepad now: analog mode and not mapped to `none`.
    pub fn on_pad(&self, k: usize) -> bool {
        self.mode == WasdMode::Analog && self.map.on_pad(k)
    }

    /// What a host shows for the mode: `digital`, `analog` or `rocket` (`is_rocket`).
    pub fn mode_name(&self) -> &'static str {
        show_name(self.mode, self.map)
    }

    /// The four keys must be real and different.
    pub fn validate_wasd(wasd: &WasdKeys, tap_hold: u16) -> Result<(), &'static str> {
        if wasd.iter().any(|&k| k as usize >= NUM_KEYS) {
            return Err("WASD key out of range");
        }
        for i in 0..4 {
            for j in i + 1..4 {
                if wasd[i] == wasd[j] {
                    return Err("WASD keys must be four different keys");
                }
            }
        }
        if tap_hold == 0 || tap_hold > MAX_TAP_HOLD {
            return Err("tap length must be 1..=4000 scans");
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        Self::validate_wasd(&self.wasd, self.tap_hold)?;
        for b in &self.binds {
            b.validate()?;
        }
        Ok(())
    }

    pub fn encode(&self) -> [u8; EXTRAS_LEN] {
        let mut b = [0u8; EXTRAS_LEN];
        b[0] = self.mode as u8 | (self.stick as u8) << 4;
        b[1..5].copy_from_slice(&self.wasd);
        b[5..7].copy_from_slice(&self.tap_hold.to_le_bytes());
        b[7] = self.map.0;
        for (n, bind) in self.binds.iter().enumerate() {
            let o = 8 + n * BIND_LEN;
            b[o..o + BIND_LEN].copy_from_slice(&bind.encode());
        }
        b
    }

    /// Structural decode, then `validate`.
    pub fn decode(b: &[u8]) -> Option<Self> {
        let b = b.get(..EXTRAS_LEN)?;
        let mut e = Self::new();
        e.map = WasdMap(b[7]);
        // byte 0: the mode in bits 0-3, the stick SOCD in 4-7 (a page from before it has 0 there: `auto`)
        e.mode = WasdMode::from_u8(b[0] & 0x0F)?;
        e.stick = StickSocd::from_u8(b[0] >> 4)?;
        e.wasd.copy_from_slice(&b[1..5]);
        e.tap_hold = u16::from_le_bytes([b[5], b[6]]);
        for (n, bind) in e.binds.iter_mut().enumerate() {
            *bind = DepthBind::decode(&b[8 + n * BIND_LEN..])?;
        }
        e.validate().ok()?;
        Some(e)
    }
}

/// Run state of one bind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BindState {
    /// Below the re-arm point since the last fire (hold binds: not held now).
    armed: bool,
    /// On-release binds: the key has been beyond the depth, so coming back fires.
    primed: bool,
    pending: bool,
    down_left: u16,
    gap_left: u16,
}

impl BindState {
    pub const fn new() -> Self {
        Self {
            armed: true,
            primed: false,
            pending: false,
            down_left: 0,
            gap_left: 0,
        }
    }

    /// One scan: `depth` is the key's scaled depth, `flags` the bind's. Returns whether the usage is down this scan.
    pub const fn step(&mut self, flags: u8, threshold: u16, depth: u16, hold: u16) -> bool {
        if flags & bind_flag::HOLD != 0 {
            // A level, with the re-arm band as hysteresis.
            if depth >= threshold {
                self.armed = false;
            } else if depth.saturating_add(REARM_BAND) <= threshold {
                self.armed = true;
            }
            return !self.armed;
        }
        if flags & bind_flag::ON_RELEASE != 0 {
            let beyond = if threshold + REARM_BAND > TRAVEL_FULL {
                TRAVEL_FULL
            } else {
                threshold + REARM_BAND
            };
            if depth >= beyond {
                self.primed = true;
            } else if depth < threshold && self.primed {
                self.primed = false;
                self.pending = true;
            }
        } else if depth >= threshold {
            if self.armed {
                self.armed = false;
                self.pending = true;
            }
        } else if depth.saturating_add(REARM_BAND) <= threshold {
            self.armed = true;
        }
        if self.down_left > 0 {
            self.down_left -= 1;
            if self.down_left == 0 {
                self.gap_left = hold;
            }
        } else if self.gap_left > 0 {
            self.gap_left -= 1;
        } else if self.pending {
            self.pending = false;
            self.down_left = hold;
        }
        self.down_left > 0
    }

    pub const fn is_idle(&self) -> bool {
        self.down_left == 0 && self.gap_left == 0 && !self.pending
    }
}

const _: () = {
    assert!(NUM_KEYS <= 255);
    assert!(EXTRAS_LEN == 68);
};

#[cfg(test)]
mod tests {
    use super::*;

    fn bind(key: u8, depth: u16, usage: u8, flags: u8) -> DepthBind {
        DepthBind {
            key,
            depth,
            usage,
            flags,
        }
    }

    #[test]
    fn default_wasd_are_four_distinct_keys() {
        assert!(Extras::new().validate().is_ok());
        let w = DEFAULT_WASD_KEYS;
        assert_eq!(
            crate::keymap::BASE[w[W] as usize],
            crate::keymap::Action::Key(hid_key::W)
        );
        assert_eq!(
            crate::keymap::BASE[w[A] as usize],
            crate::keymap::Action::Key(hid_key::A)
        );
        assert_eq!(
            crate::keymap::BASE[w[S] as usize],
            crate::keymap::Action::Key(hid_key::S)
        );
        assert_eq!(
            crate::keymap::BASE[w[D] as usize],
            crate::keymap::Action::Key(hid_key::D)
        );
    }

    #[test]
    fn encode_decode_round_trip() {
        let mut e = Extras::new();
        e.mode = WasdMode::Analog;
        e.tap_hold = 100;
        e.map = WasdMap::RACING;
        e.stick = StickSocd::Depth;
        e.binds[0] = bind(7, 250, hid_key::E, bind_flag::ENABLED);
        e.binds[3] = bind(7, 900, hid_key::E, bind_flag::ENABLED | bind_flag::MUTE_KEY);
        assert_eq!(Extras::decode(&e.encode()), Some(e));
    }

    #[test]
    fn decode_refuses_garbage() {
        let mut b = Extras::new().encode();
        b[0] = 2; // mode
        assert_eq!(Extras::decode(&b), None);
        b[0] = 6 << 4; // stick SOCD
        assert_eq!(Extras::decode(&b), None);
        let mut b = Extras::new().encode();
        b[1] = b[2]; // two WASD keys the same
        assert_eq!(Extras::decode(&b), None);
        let mut e = Extras::new();
        e.binds[0] = bind(200, 500, hid_key::E, bind_flag::ENABLED); // key out of range
        assert_eq!(Extras::decode(&e.encode()), None);
        assert_eq!(Extras::decode(&[0; 10]), None);
    }

    #[test]
    fn map_presets_and_bits() {
        assert_eq!(WasdMap::STICK.targets(), [WasdTarget::Stick; 4]);
        assert_eq!(
            WasdMap::RACING.targets(),
            [
                WasdTarget::RightTrigger,
                WasdTarget::Stick,
                WasdTarget::LeftTrigger,
                WasdTarget::Stick
            ]
        );
        assert_eq!(WasdMap::RACING.0, 0b00_10_00_01);
        assert_eq!(WasdMap::RACING.preset(), Some("racing"));
        assert_eq!(WasdMap::STICK.preset(), Some("stick"));
        assert_eq!(WasdMap(0xFF).preset(), None);
        assert_eq!(WasdMap(0xFF).targets(), [WasdTarget::Off; 4]);
        // byte 7 was reserved and 0: an old page reads as the stick
        let old = Extras::new().encode();
        assert_eq!(old[7], 0);
        assert_eq!(Extras::decode(&old).unwrap().map, WasdMap::STICK);
        // so was the top of byte 0: an old page has the stick SOCD `auto`, in both modes
        for mode in [0u8, 1] {
            let mut old = Extras::new().encode();
            old[0] = mode;
            let e = Extras::decode(&old).unwrap();
            assert_eq!((e.mode as u8, e.stick), (mode, StickSocd::Auto));
        }
        for s in StickSocd::ALL {
            let mut e = Extras::new();
            e.mode = WasdMode::Analog;
            e.stick = s;
            assert_eq!(Extras::decode(&e.encode()), Some(e));
        }
        for m in 0..=255u8 {
            let mut e = Extras::new();
            e.map = WasdMap(m);
            assert_eq!(Extras::decode(&e.encode()).unwrap().map, WasdMap(m));
        }
    }

    #[test]
    fn map_parses_presets_and_lists() {
        assert_eq!(WasdMap::parse("racing"), Ok(WasdMap::RACING));
        assert_eq!(WasdMap::parse("Stick"), Ok(WasdMap::STICK));
        assert_eq!(WasdMap::parse("W=RT,S=LT,A=LX-,D=LX+"), Ok(WasdMap::RACING));
        assert_eq!(
            WasdMap::parse("s=lt, w=rt"),
            Ok(WasdMap::RACING),
            "unlisted keys stay on the stick"
        );
        assert_eq!(
            WasdMap::parse("W=LT,S=RT,A=none,D=stick")
                .unwrap()
                .targets(),
            [
                WasdTarget::LeftTrigger,
                WasdTarget::Off,
                WasdTarget::RightTrigger,
                WasdTarget::Stick
            ]
        );
        assert!(WasdMap::parse("W=LX+").is_err(), "W has no X direction");
        assert!(WasdMap::parse("W=RT,W=LT").is_err());
        assert!(WasdMap::parse("Q=RT").is_err());
        assert!(WasdMap::parse("sideways").is_err());
        for (k, l) in WASD_LETTERS.iter().enumerate() {
            for t in [
                WasdTarget::Stick,
                WasdTarget::RightTrigger,
                WasdTarget::LeftTrigger,
                WasdTarget::Off,
            ] {
                let s = format!("{l}={}", t.name(k));
                assert_eq!(WasdMap::parse(&s).unwrap().target(k), t, "{s}");
            }
        }
    }

    #[test]
    fn bind_validation() {
        assert!(bind(0, 500, hid_key::E, 1).validate().is_ok());
        assert!(bind(0, 0, hid_key::E, 1).validate().is_err());
        assert!(bind(0, 1001, hid_key::E, 1).validate().is_err());
        assert!(bind(0, 500, 0x02, 1).validate().is_err());
        assert!(bind(0, 500, hid_key::LSHIFT, 1).validate().is_ok());
        assert!(bind(0, 500, hid_key::E, 0x80).validate().is_err());
        assert!(
            bind(0, 0, 0, 0).validate().is_ok(),
            "a disabled slot is not checked"
        );
    }

    fn run(thresh: u16, hold: u16, depths: &[u16]) -> Vec<bool> {
        let mut s = BindState::new();
        depths
            .iter()
            .map(|&d| s.step(bind_flag::ENABLED, thresh, d, hold))
            .collect()
    }

    #[test]
    fn one_tap_per_crossing() {
        let mut d = vec![0u16; 3];
        d.extend([600; 20]); // pressed through the bind and held there
        let out = run(500, 4, &d);
        assert_eq!(
            out.iter().filter(|&&x| x).count(),
            4,
            "one tap of 4 scans, however long the key stays"
        );
        assert!(out[3] && out[6] && !out[7]);
    }

    #[test]
    fn needs_rearm_band_to_fire_again() {
        // wobble just under the threshold (inside the band) does not re-arm
        let mut d = vec![600];
        for _ in 0..10 {
            d.extend([490, 600]);
        }
        let out = run(500, 2, &d);
        assert_eq!(
            out.iter().filter(|&&x| x).count(),
            2,
            "only the first crossing taps"
        );
        // a real release does
        let mut d = vec![600; 6];
        d.extend([0; 6]);
        d.extend([600; 6]);
        let out = run(500, 2, &d);
        assert_eq!(out.iter().filter(|&&x| x).count(), 4);
    }

    #[test]
    fn taps_are_separated_by_a_gap() {
        // press, release, press again quickly: the second tap waits for the end of the first one's gap
        let mut d = vec![600; 2];
        d.extend([0; 2]);
        d.extend([600; 20]);
        let out = run(500, 4, &d);
        let edges = out.windows(2).filter(|w| !w[0] && w[1]).count() + usize::from(out[0]);
        assert_eq!(edges, 2, "two separate taps: {out:?}");
        // never down for longer than `hold` in a row
        let mut run_len = 0;
        for &x in &out {
            run_len = if x { run_len + 1 } else { 0 };
            assert!(run_len <= 4);
        }
    }

    #[test]
    fn idle_when_untouched() {
        let mut s = BindState::new();
        assert!(s.is_idle());
        assert!(!s.step(bind_flag::ENABLED, 500, 100, 4));
        assert!(s.is_idle());
    }

    fn steps(flags: u8, thresh: u16, hold: u16, depths: &[u16]) -> Vec<bool> {
        let mut s = BindState::new();
        depths
            .iter()
            .map(|&d| s.step(flags, thresh, d, hold))
            .collect()
    }

    #[test]
    fn hold_bind_is_down_while_the_key_is_beyond_the_depth() {
        let f = bind_flag::ENABLED | bind_flag::HOLD;
        // down at 800, stays down through the re-arm band (770 < d < 800), up at 770
        let out = steps(f, 800, 4, &[0, 799, 800, 1000, 790, 771, 770, 0, 900]);
        assert_eq!(
            out,
            [false, false, true, true, true, true, false, false, true]
        );
    }

    #[test]
    fn release_bind_fires_once_on_the_way_up() {
        let f = bind_flag::ENABLED | bind_flag::ON_RELEASE;
        // at rest nothing fires; going down past 500 + band primes it; coming back above 500 taps for 2 scans
        let out = steps(
            f,
            500,
            2,
            &[0, 0, 400, 529, 400, 530, 900, 500, 499, 300, 0, 0, 0],
        );
        assert_eq!(
            out,
            [
                false, false, false, false, false, false, false, false, true, true, false, false,
                false
            ]
        );
        // a wobble around the depth that never reaches depth + band does not fire again
        let out = steps(f, 500, 2, &[600, 400, 0, 0, 0, 0, 520, 480, 520, 480]);
        assert_eq!(out.iter().filter(|&&d| d).count(), 2);
        // a release bind at the very bottom primes at the bottom
        let out = steps(f, 990, 1, &[1000, 989, 0, 0]);
        assert_eq!(out, [false, true, false, false]);
    }

    #[test]
    fn release_and_hold_together_are_refused() {
        let b = bind(
            0,
            500,
            hid_key::E,
            bind_flag::ENABLED | bind_flag::ON_RELEASE | bind_flag::HOLD,
        );
        assert!(b.validate().is_err());
        assert!(
            bind(0, 500, hid_key::E, bind_flag::ENABLED | bind_flag::HOLD)
                .validate()
                .is_ok()
        );
        assert!(
            bind(
                0,
                500,
                hid_key::E,
                bind_flag::ENABLED | bind_flag::ON_RELEASE
            )
            .validate()
            .is_ok()
        );
        assert!(
            bind(0, 500, hid_key::E, 1 << 4 | bind_flag::ENABLED)
                .validate()
                .is_err()
        );
    }
}
