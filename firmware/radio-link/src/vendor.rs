//! Wireless vendor HID commands 0xE0-0xEF, 64-byte reports: the keyboard (F723 vendor interface) and the dongle (its
//! own). Answers carry the command in byte 0 and a `result` code in byte 1.
//!
//! Writing the pair key takes a hand on the device: on the keyboard `Fn+Space` held 2 s (`gesture`), on the dongle its
//! button (a dongle without a key needs none). The same hold lets `FORGET` open Bluetooth pairing. Each hold allows
//! one command, within 10 s. `SET_MODE` needs none: it never opens pairing.

use crate::air::PairKey;
use crate::hosts::{Host, HostsView};
use crate::uart::{LinkState, Mode, ToRadio, TxPower};
use crate::update;

pub const REPORT_LEN: usize = 64;

pub mod cmd {
    pub const FIRST: u8 = 0xE0;
    pub const STATUS: u8 = 0xE0;
    pub const SET_KEY: u8 = 0xE1;
    /// Keyboard only.
    pub const SET_MODE: u8 = 0xE2;
    /// Keyboard: open Bluetooth pairing in the live slot (its old host stays until a new one has paired). Dongle: forget
    /// the pair key.
    pub const FORGET: u8 = 0xE3;
    /// Keyboard only.
    pub const BATTERY_LEDS: u8 = 0xE4;
    /// Keyboard only. Bench switches (RAM only, off at power-up): byte 1 is `bench::*` flags.
    pub const BENCH: u8 = 0xE5;
    /// Keyboard only. Byte 1 is a `TxPower` code; the radio stores it.
    pub const TX_POWER: u8 = 0xE6;
    /// Keyboard only. Byte 1 on is an `update::Request` (op and fields) for the radio module, relayed over the UART.
    ///
    /// The answer carries the radio's last `update::Reply` (`UpdateAnswer`). Needs no hand: an update is refused
    /// unless it is signed with the release key.
    pub const UPDATE: u8 = 0xE7;
    /// Dongle only. Reboot into the bootloader's USB DFU mode (what `dfu-util -e` does through the runtime DFU
    /// interface); `dfu-util -D <image>` then writes a signed image. Needs no hand, for the same reason.
    pub const ENTER_DFU: u8 = 0xE8;
    /// Keyboard only. Byte 1 is the operation (`host_op::*`), byte 2 the host code (`hosts::Host::code`: 0 the dongle,
    /// 1.. a Bluetooth slot). `PAIR` and `FORGET` need a hand like `FORGET` does (and say which slot).
    pub const HOST: u8 = 0xE9;
    /// Keyboard only. The answer is the slot table (`HostsAnswer`).
    pub const HOSTS: u8 = 0xEA;
    /// Keyboard only. The SWD service that flashes the radio module from the F723 (`swd_service::Request`).
    ///
    /// Starting a session needs the hand like `SET_KEY`; the answer is `swd_service::Answer`. A firmware from before
    /// answers `BAD_ARGUMENT` (wireless build) or the protocol's `UnknownCommand` (wired build).
    pub const SWD: u8 = 0xEB;
    /// Keyboard only. The switch rule, a board flag the F723 stores.
    ///
    /// Byte 1 is 0 to read it, 1 for "the cable wins" (the default: on USB the switch only connects the cell), 2 for
    /// "the switch wins" (out = off on USB too, still charging). Answered by the keyboard whether a radio is there or not; byte 18 of the answer (of every answer
    /// from a firmware that knows it) is the board flags, bit 0 this rule.
    pub const SWITCH_OFF_USB: u8 = 0xEC;
    /// Retired: hub mode (a second, 100 mA USB configuration, firmware 48f0c80 to 0450ee4). The one configuration asks
    /// 100 mA now; a firmware since answers it `BAD_ARGUMENT`. Never reuse the code.
    pub const RETIRED_HUB_MODE: u8 = 0xED;
    /// Keyboard only. The switches of the WASD fast path and its latency meter (RAM only, off at power-up).
    ///
    /// Byte 1 is 0 to read them, 1 to set them to byte 2 (`steno_common::wasd::flag`) with byte 3 the margin before
    /// the host's token in microseconds (0: the firmware's own); setting starts the counts of `Diag` pages 11 and 12
    /// over. Every answer of a firmware that knows it has the switches in byte 19 and the margin in byte 20.
    pub const WASD: u8 = 0xEE;
    pub const LAST: u8 = 0xEF;
}

/// Operations of the `HOST` command.
pub mod host_op {
    /// Make the host (dongle or slot) the live one.
    pub const SELECT: u8 = 0;
    /// Open pairing in a Bluetooth slot (the old bond stays until the new one is complete).
    pub const PAIR: u8 = 1;
    /// Delete the bond of a Bluetooth slot.
    pub const FORGET: u8 = 2;
}

/// Flags of the `BENCH` command. Every one is off at power-up and never stored.
pub mod bench {
    /// Keep the radio link up while a USB host is present (the noise bench talks to the keyboard over USB). Keystrokes
    /// still go over USB only.
    pub const RADIO_WHILE_WIRED: u8 = 1;
    /// Skip a scan that overlapped a radio busy window (needs the radio to drive RADIO_IRQ as a busy level, which
    /// the module firmware does not do yet). A no-op while the radio is off.
    pub const BLANKING: u8 = 2;
    /// The scan runs every pass in full: no rest passes (`steno_common::rest`). To compare the two on one board
    /// (`lykboard-calib diag`, the passes line); the keys behave the same either way.
    pub const FULL_PASSES: u8 = 4;
    /// The scan task's loop takes the samples instead of the timer (`steno_common::sampler`).
    ///
    /// The scan as it was before the timer, to compare the two on one board or to fall back (`lykboard-calib diag
    /// sampler loop`).
    pub const LOOP_SCAN: u8 = 8;
    /// No key edge's report goes first: the pass's walk hands it over at its end, as before
    /// (`steno_common::early`; `lykboard-calib diag first off`).
    pub const WALK_FIRST: u8 = 16;
    /// A key moving faster than its noise is read where it is, outside steno (`lykboard-calib diag lead on`).
    ///
    /// `steno_common::frontend::Frontend::set_lead`: presses only. Off unless set: never run on a board.
    pub const LEAD: u8 = 32;
    /// The timer's scan follows the host's start of frame, so a key's report is in the endpoint just before the
    /// host asks (`lykboard-calib diag sof on`). Off unless set: never run on a board when written.
    pub const SOF_FOLLOW: u8 = 64;
    pub const ALL: u8 =
        RADIO_WHILE_WIRED | BLANKING | FULL_PASSES | LOOP_SCAN | WALK_FIRST | LEAD | SOF_FOLLOW;
}

pub mod result {
    pub const OK: u8 = 0;
    pub const BAD_ARGUMENT: u8 = 1;
    /// Hold `Fn+Space` for 2 s (keyboard) or the button (dongle) and send it again.
    pub const NEEDS_HAND: u8 = 2;
    /// No radio answers (keyboard).
    pub const NO_RADIO: u8 = 3;
    pub const FLASH: u8 = 4;
    /// The relay's queue to the radio is full (`UPDATE`): ask again.
    pub const BUSY: u8 = 5;
    /// `SWD`: see the answer's `code` (`swd_service::code`).
    pub const SWD: u8 = 6;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Status,
    SetKey(PairKey),
    SetMode(Mode),
    Forget,
    BatteryLeds(bool),
    Bench(u8),
    TxPower(TxPower),
    Update(update::Request),
    EnterDfu,
    /// Make a host live (no hand needed: like `SetMode`, it never opens pairing).
    SelectHost(Host),
    /// Open pairing in a Bluetooth slot, 0-based (needs the hand).
    PairSlot(u8),
    /// Delete a slot's bond, 0-based (needs the hand).
    ForgetSlot(u8),
    /// Read the slot table.
    Hosts,
    /// The F723's SWD service for the radio module (`Enter` needs the hand).
    Swd(crate::swd_service::Request),
    /// The switch rule: `None` reads it, `Some(true)`: the switch out turns the keyboard off on USB too.
    SwitchOffUsb(Option<bool>),
    /// The WASD fast path's switches and margin (microseconds): `None` reads them.
    Wasd(Option<(u8, u8)>),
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
            Self::Bench(f) => b[..2].copy_from_slice(&[cmd::BENCH, f]),
            Self::TxPower(t) => b[..2].copy_from_slice(&[cmd::TX_POWER, t as u8]),
            Self::Update(r) => {
                b[0] = cmd::UPDATE;
                r.encode(&mut b[1..]);
            }
            Self::EnterDfu => b[0] = cmd::ENTER_DFU,
            Self::SelectHost(h) => {
                b[..3].copy_from_slice(&[cmd::HOST, host_op::SELECT, h.code()]);
            }
            Self::PairSlot(k) => b[..3].copy_from_slice(&[cmd::HOST, host_op::PAIR, k + 1]),
            Self::ForgetSlot(k) => b[..3].copy_from_slice(&[cmd::HOST, host_op::FORGET, k + 1]),
            Self::Hosts => b[0] = cmd::HOSTS,
            Self::Swd(r) => return r.encode(),
            Self::SwitchOffUsb(set) => {
                b[..2]
                    .copy_from_slice(&[cmd::SWITCH_OFF_USB, set.map_or(0, |on| 1 + u8::from(on))]);
            }
            Self::Wasd(None) => b[0] = cmd::WASD,
            Self::Wasd(Some((flags, margin))) => {
                b[..4].copy_from_slice(&[cmd::WASD, 1, flags, margin]);
            }
        }
        b
    }

    /// What the keyboard passes to its radio, or the `result` code to refuse with. `confirm` uses up the gesture and
    /// is asked only for the commands that need it.
    pub fn for_keyboard(self, confirm: impl FnOnce() -> bool) -> Result<ToRadio, u8> {
        if matches!(
            self,
            Self::SetKey(_) | Self::Forget | Self::PairSlot(_) | Self::ForgetSlot(_)
        ) && !confirm()
        {
            return Err(result::NEEDS_HAND);
        }
        Ok(match self {
            Self::Status => ToRadio::GetStatus,
            Self::SetMode(m) => ToRadio::SetMode(m),
            Self::BatteryLeds(on) => ToRadio::SetBatteryLeds(on),
            Self::SetKey(k) => ToRadio::SetKey(k),
            Self::Forget => ToRadio::PairBle,
            Self::TxPower(t) => ToRadio::SetTxPower(t),
            Self::Update(r) => ToRadio::Update(r),
            Self::SelectHost(h) => ToRadio::SelectHost(h),
            Self::PairSlot(k) => ToRadio::PairSlot(k),
            Self::ForgetSlot(k) => ToRadio::ForgetSlot(k),
            // answered by the keyboard itself, never sent on
            Self::Bench(_)
            | Self::EnterDfu
            | Self::Swd(_)
            | Self::SwitchOffUsb(_)
            | Self::Wasd(_) => {
                return Err(result::BAD_ARGUMENT);
            }
            Self::Hosts => ToRadio::GetStatus,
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
            cmd::BENCH if b[1] & !bench::ALL == 0 => Self::Bench(b[1]),
            cmd::TX_POWER => Self::TxPower(TxPower::from_u8(b[1])?),
            cmd::UPDATE => Self::Update(update::Request::decode(
                b.get(1..)?.get(..update::Request::wire_len(&b[1..])?)?,
            )?),
            cmd::ENTER_DFU => Self::EnterDfu,
            cmd::HOST => {
                let host = Host::from_code(b[2])?;
                match (b[1], host) {
                    (host_op::SELECT, h) => Self::SelectHost(h),
                    (host_op::PAIR, Host::Ble(k)) => Self::PairSlot(k),
                    (host_op::FORGET, Host::Ble(k)) => Self::ForgetSlot(k),
                    _ => return None,
                }
            }
            cmd::HOSTS => Self::Hosts,
            cmd::SWD => Self::Swd(crate::swd_service::Request::decode(b)?),
            cmd::SWITCH_OFF_USB => Self::SwitchOffUsb(match b[1] {
                0 => None,
                1 => Some(false),
                2 => Some(true),
                _ => return None,
            }),
            cmd::WASD => Self::Wasd(match b[1] {
                0 => None,
                1 => Some((b[2], b[3])),
                _ => return None,
            }),
            _ => return None,
        })
    }
}

/// The answer to `UPDATE`: the relay's result (`result::*`) and, when the radio module has answered since the request
/// before, its reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpdateAnswer {
    pub result: u8,
    pub reply: Option<update::Reply>,
}

impl UpdateAnswer {
    pub fn encode(&self) -> [u8; REPORT_LEN] {
        let mut b = [0; REPORT_LEN];
        b[0] = cmd::UPDATE;
        b[1] = self.result;
        if let Some(r) = self.reply {
            b[2] = 1;
            b[3..3 + update::REPLY_LEN].copy_from_slice(&r.encode());
        }
        b
    }

    pub fn decode(b: &[u8; REPORT_LEN]) -> Self {
        Self {
            result: b[1],
            reply: if b[2] == 1 {
                update::Reply::decode(&b[3..])
            } else {
                None
            },
        }
    }
}

/// The answer to `HOSTS`: the relay's result and the slot table if the radio has said it (a radio from before the
/// slots never does).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostsAnswer {
    pub result: u8,
    pub view: Option<HostsView>,
}

impl HostsAnswer {
    pub fn encode(&self) -> [u8; REPORT_LEN] {
        let mut b = [0; REPORT_LEN];
        b[0] = cmd::HOSTS;
        b[1] = self.result;
        if let Some(v) = self.view {
            b[2] = 1;
            v.encode(&mut b[3..]);
        }
        b
    }

    pub fn decode(b: &[u8; REPORT_LEN]) -> Self {
        Self {
            result: b[1],
            view: if b[2] == 1 {
                HostsView::decode(&b[3..3 + crate::hosts::VIEW_LEN])
            } else {
                None
            },
        }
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
