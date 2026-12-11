//! Wireless vendor HID commands 0xE0-0xEF, 64-byte reports: the keyboard (F723 vendor interface) and the dongle (its
//! own). Answers carry the command in byte 0 and a `result` code in byte 1.
//!
//! Writing the pair key takes a hand on the device: on the keyboard `Fn+Space` held 2 s (`gesture`), on the dongle its
//! button (a dongle without a key needs none). The same hold lets `FORGET` open Bluetooth pairing. Each hold allows
//! one command, within 10 s. `SET_MODE` needs none: it never opens pairing.

use crate::air::PairKey;
use crate::uart::{LinkState, Mode, ToRadio};

pub const REPORT_LEN: usize = 64;

pub mod cmd {
    pub const FIRST: u8 = 0xE0;
    pub const STATUS: u8 = 0xE0;
    pub const SET_KEY: u8 = 0xE1;
    /// Keyboard only.
    pub const SET_MODE: u8 = 0xE2;
    /// Keyboard: forget the BLE host and accept a new one. Dongle: forget the pair key.
    pub const FORGET: u8 = 0xE3;
    /// Keyboard only.
    pub const BATTERY_LEDS: u8 = 0xE4;
    pub const LAST: u8 = 0xEF;
}

pub mod result {
    pub const OK: u8 = 0;
    pub const BAD_ARGUMENT: u8 = 1;
    /// Hold `Fn+Space` for 2 s (keyboard) or the button (dongle) and send it again.
    pub const NEEDS_HAND: u8 = 2;
    /// No radio answers (keyboard).
    pub const NO_RADIO: u8 = 3;
    pub const FLASH: u8 = 4;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Status,
    SetKey(PairKey),
    SetMode(Mode),
    Forget,
    BatteryLeds(bool),
}

impl Request {
    pub fn encode(&self) -> [u8; REPORT_LEN] {
        let mut b = [0; REPORT_LEN];
        match *self {
            Self::Status => b[0] = cmd::STATUS,
            Self::SetKey(k) => {
                b[0] = cmd::SET_KEY;
                b[1..33].copy_from_slice(&k);
            }
            Self::SetMode(m) => b[..2].copy_from_slice(&[cmd::SET_MODE, m as u8]),
            Self::Forget => b[0] = cmd::FORGET,
            Self::BatteryLeds(on) => b[..2].copy_from_slice(&[cmd::BATTERY_LEDS, u8::from(on)]),
        }
        b
    }

    /// What the keyboard passes to its radio, or the `result` code to refuse with. `confirm` uses up the gesture and
    /// is asked only for the commands that need it.
    pub fn for_keyboard(self, confirm: impl FnOnce() -> bool) -> Result<ToRadio, u8> {
        if matches!(self, Self::SetKey(_) | Self::Forget) && !confirm() {
            return Err(result::NEEDS_HAND);
        }
        Ok(match self {
            Self::Status => ToRadio::GetStatus,
            Self::SetMode(m) => ToRadio::SetMode(m),
            Self::BatteryLeds(on) => ToRadio::SetBatteryLeds(on),
            Self::SetKey(k) => ToRadio::SetKey(k),
            Self::Forget => ToRadio::PairBle,
        })
    }

    /// `None`: not a wireless command or a bad argument.
    pub fn decode(b: &[u8; REPORT_LEN]) -> Option<Self> {
        Some(match b[0] {
            cmd::STATUS => Self::Status,
            cmd::SET_KEY => {
                let mut k = [0; 32];
                k.copy_from_slice(&b[1..33]);
                Self::SetKey(k)
            }
            cmd::SET_MODE => Self::SetMode(Mode::from_u8(b[1])?),
            cmd::FORGET => Self::Forget,
            cmd::BATTERY_LEDS => Self::BatteryLeds(b[1] != 0),
            _ => return None,
        })
    }
}

/// The answer to `Status` (and, with the same layout and only `result` meant, to the others).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeviceStatus {
    pub mode: Mode,
    pub link: Option<LinkState>,
    /// Zero: no key.
    pub fingerprint: [u8; 4],
    pub bonded: bool,
    pub battery_leds: bool,
    /// Keyboard: `power::Source` and `power::Tier` as numbers.
    pub source: u8,
    pub tier: u8,
    pub battery_mv: u16,
    pub battery_percent: u8,
    pub charging: bool,
    pub switch_on: bool,
}

impl DeviceStatus {
    pub fn encode(&self, command: u8, result: u8) -> [u8; REPORT_LEN] {
        let mut b = [0; REPORT_LEN];
        let mv = self.battery_mv.to_le_bytes();
        b[..17].copy_from_slice(&[
            command,
            result,
            self.mode as u8,
            self.link.map_or(0xFF, |l| l as u8),
            self.fingerprint[0],
            self.fingerprint[1],
            self.fingerprint[2],
            self.fingerprint[3],
            u8::from(self.bonded),
            u8::from(self.battery_leds),
            self.source,
            self.tier,
            mv[0],
            mv[1],
            self.battery_percent,
            u8::from(self.charging),
            u8::from(self.switch_on),
        ]);
        b
    }

    /// (result, status).
    pub fn decode(b: &[u8; REPORT_LEN]) -> (u8, Self) {
        (
            b[1],
            Self {
                mode: Mode::from_u8(b[2]).unwrap_or_default(),
                link: LinkState::from_u8(b[3]),
                fingerprint: [b[4], b[5], b[6], b[7]],
                bonded: b[8] != 0,
                battery_leds: b[9] != 0,
                source: b[10],
                tier: b[11],
                battery_mv: u16::from_le_bytes([b[12], b[13]]),
                battery_percent: b[14],
                charging: b[15] != 0,
                switch_on: b[16] != 0,
            },
        )
    }
}
