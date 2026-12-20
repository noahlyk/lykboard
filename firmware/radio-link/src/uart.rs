//! The F723 <-> keyboard radio UART (1 Mbaud 8N1): COBS frames ended by 0, `[type][body][crc16]`.
//!
//! The radio may not be listening: it starts its receiver only after WAKE, and its UART task waits behind a blocking
//! 2.4 GHz exchange or a flash write. So every message from the F723 is numbered (`Numbered`), the radio acknowledges
//! it (`ToHost::Ack`), and the F723 sends it again until it does (`Outgoing`); the radio applies it once (`Inbox`).
//! What the radio says is not acknowledged: the F723 asks for the status once a second.
//!
//! The radio releases every key if the F723 goes quiet with something held (the F723 repeats what is held every
//! `HELD_REPEAT_MS`).
//!
//! Wiring: the F723 raises WAKE before it sends and holds it a few milliseconds after, and only then is either
//! receiver sure to run. The radio speaks only while WAKE is high (it answers with its status). When it has something
//! new while WAKE is low (a host connected, an LED report, a passkey wanted) it raises IRQ; the F723 then wakes it
//! and asks (`GetStatus`), and IRQ falls with the answer.

use steno_common::crc::Crc32;

use crate::air::PairKey;
use crate::hosts::{Host, HostsView};
use crate::report::{MAX_REPORT, Report};
use crate::settings::SLOTS;
use crate::update;

pub const BAUD: u32 = 1_000_000;
/// The F723 repeats a held state this often.
pub const HELD_REPEAT_MS: u32 = 50;
/// The radio releases everything after this much silence with something held.
pub const HOST_SILENT_MS: u32 = 200;
/// How long the F723 waits for the acknowledgement of one attempt ...
pub const ACK_WAIT_MS: u32 = 5;
/// ... and how many attempts it makes.
pub const SEND_TRIES: u8 = 10;

/// The longest message body.
const MAX_BODY: usize = if MAX_REPORT + 8 > update::MAX_REQUEST + 2 {
    MAX_REPORT + 8
} else {
    update::MAX_REQUEST + 2
};
/// The longest frame on the wire: type, body, CRC, one COBS byte, the delimiter.
pub const MAX_FRAME: usize = 1 + MAX_BODY + 2 + 2;

/// Receive ring of the keyboard radio's UART (`radio-fw/keyboard/src/host.rs`).
///
/// A flash page erase stalls the module for about 85 ms while the F723 may already have sent a whole update window, so
/// the ring must hold the window plus slack (checked by `tests/budgets.rs`).
pub const KB_RX_RING: usize = 512;
/// Transmit ring of the same UART.
///
/// At least two frames, so a reply never waits on the ring.
pub const KB_TX_RING: usize = 256;

/// Which radio link to run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Mode {
    /// Cable only.
    Off = 0,
    #[default]
    Ble = 1,
    /// The own 2.4 GHz link to the dongle.
    Dongle = 2,
}

impl Mode {
    pub const fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::Off,
            1 => Self::Ble,
            2 => Self::Dongle,
            _ => return None,
        })
    }
}

/// How hard the radio should work, from the F723's power tier.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Power {
    /// Disconnected (cable in, switch off, battery empty, long idle).
    #[default]
    Off = 0,
    Active = 1,
    /// Connected, relaxed intervals.
    Idle = 2,
}

/// Radio output power of the keyboard module. The default is 0 dBm.
///
/// The noise study (`docs/wireless-noise-study.md`, mitigation 8) puts the field of 0 dBm 2.5 times under +8 dBm,
/// and the link has to show retries above 10 % before the power is raised. The numbers are the nRF52840's steps;
/// `0` is the default so that a settings record that never stored the field (all zero there) reads as 0 dBm.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum TxPower {
    #[default]
    Dbm0 = 0,
    Plus4 = 1,
    Plus8 = 2,
    Minus4 = 3,
    Minus8 = 4,
}

impl TxPower {
    pub const fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::Dbm0,
            1 => Self::Plus4,
            2 => Self::Plus8,
            3 => Self::Minus4,
            4 => Self::Minus8,
            _ => return None,
        })
    }

    pub const fn dbm(self) -> i8 {
        match self {
            Self::Dbm0 => 0,
            Self::Plus4 => 4,
            Self::Plus8 => 8,
            Self::Minus4 => -4,
            Self::Minus8 => -8,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum LinkState {
    Off = 0,
    /// Advertising (BLE) or looking for the dongle.
    Searching = 1,
    Connected = 2,
    /// BLE is open for a new host.
    Pairing = 3,
    /// No pair key yet (2.4 GHz).
    NoKey = 4,
}

impl LinkState {
    pub const fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::Off,
            1 => Self::Searching,
            2 => Self::Connected,
            3 => Self::Pairing,
            4 => Self::NoKey,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub mode: Mode,
    pub state: Option<LinkState>,
    /// The host's keyboard LED output report.
    pub leds: u8,
    /// Fingerprint of the 2.4 GHz pair key (zero: none).
    pub fingerprint: [u8; 4],
    pub bonded: bool,
    /// The user's "LEDs on battery" setting, kept by the radio.
    pub battery_leds: bool,
    /// The radio wants the six digits the host is showing.
    pub passkey: bool,
}

/// Messages from the F723.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToRadio {
    Report(Report),
    Power(Power),
    SetMode(Mode),
    SetKey(PairKey),
    /// Open pairing in the live Bluetooth slot (the old bond stays until a new one is complete). Version 1 of the link
    /// had one slot and called this "forget the BLE host and accept a new one".
    PairBle,
    SetBatteryLeds(bool),
    /// The passkey typed on the keyboard.
    Passkey(u32),
    /// Percent, charging.
    Battery(u8, bool),
    GetStatus,
    /// Output power; the radio keeps it and applies it at the next link start (BLE) or at once (2.4 GHz).
    SetTxPower(TxPower),
    /// Updating the radio module (`update`): `Enter` in normal mode, the rest in update mode.
    Update(update::Request),
    /// Make this host the live one: the dongle, or a Bluetooth slot (from another mode the module resets into
    /// Bluetooth). Link version 2 (`hosts::LINK_VERSION`).
    SelectHost(Host),
    /// Open pairing in this Bluetooth slot (0-based).
    PairSlot(u8),
    /// Delete the bond of this Bluetooth slot (0-based).
    ForgetSlot(u8),
}

/// Messages from the radio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToHost {
    Status(Status),
    /// The message with this number has arrived.
    Ack(u8),
    /// The answer to an `Update` request.
    Update(update::Reply),
    /// The slot table, said after every `Status` (link version 2). A radio that never says it has version 1.
    Hosts(HostsView),
}

/// A message from the F723 with its sequence number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Numbered(pub u8, pub ToRadio);

/// A message on its way: the same frame, `SEND_TRIES` times at most.
pub struct Outgoing {
    frame: [u8; MAX_FRAME],
    len: usize,
    tries: u8,
}

impl Outgoing {
    pub fn new(seq: u8, msg: ToRadio) -> Self {
        let mut frame = [0; MAX_FRAME];
        let len = encode(&Numbered(seq, msg), &mut frame);
        Self {
            frame,
            len,
            tries: SEND_TRIES,
        }
    }

    /// The bytes to write now, `None` when it is time to give up. Wait `ACK_WAIT_MS` for the ack after each.
    pub fn attempt(&mut self) -> Option<&[u8]> {
        self.tries = self.tries.checked_sub(1)?;
        Some(&self.frame[..self.len])
    }
}

/// The radio's memory of the last message.
///
/// One sent again (its ack was lost) is applied once. Forget it when WAKE goes low: nothing is sent again after that,
/// and a restarted F723 counts from the start.
#[derive(Clone, Copy, Debug, Default)]
pub struct Inbox {
    last: Option<u8>,
}

impl Inbox {
    /// Whether to apply the message with this number.
    pub fn accept(&mut self, seq: u8) -> bool {
        self.last.replace(seq) != Some(seq)
    }
}

mod ty {
    pub const REPORT: u8 = 1;
    pub const POWER: u8 = 2;
    pub const SET_MODE: u8 = 3;
    pub const SET_KEY: u8 = 4;
    pub const PAIR_BLE: u8 = 5;
    pub const BATTERY_LEDS: u8 = 6;
    pub const PASSKEY: u8 = 7;
    pub const BATTERY: u8 = 8;
    pub const GET_STATUS: u8 = 9;
    pub const TX_POWER: u8 = 10;
    pub const UPDATE: u8 = 11;
    pub const SELECT_HOST: u8 = 12;
    pub const PAIR_SLOT: u8 = 13;
    pub const FORGET_SLOT: u8 = 14;
    pub const STATUS: u8 = 0x81;
    pub const ACK: u8 = 0x82;
    pub const UPDATE_REPLY: u8 = 0x83;
    pub const HOSTS: u8 = 0x84;
}

/// A message that crosses the UART.
pub trait Message: Sized {
    /// Writes the body, returns (type, body length).
    fn body(&self, out: &mut [u8]) -> (u8, usize);
    fn parse(ty: u8, body: &[u8]) -> Option<Self>;
}

impl Message for ToRadio {
    fn body(&self, out: &mut [u8]) -> (u8, usize) {
        let mut one = |t: u8, v: u8| {
            out[0] = v;
            (t, 1)
        };
        match *self {
            Self::Report(r) => (ty::REPORT, r.encode(out)),
            Self::Power(p) => one(ty::POWER, p as u8),
            Self::SetMode(m) => one(ty::SET_MODE, m as u8),
            Self::SetKey(k) => {
                out[..k.len()].copy_from_slice(&k);
                (ty::SET_KEY, k.len())
            }
            Self::PairBle => (ty::PAIR_BLE, 0),
            Self::SetBatteryLeds(on) => one(ty::BATTERY_LEDS, u8::from(on)),
            Self::Passkey(n) => {
                out[..4].copy_from_slice(&n.to_le_bytes());
                (ty::PASSKEY, 4)
            }
            Self::Battery(percent, charging) => {
                out[..2].copy_from_slice(&[percent, u8::from(charging)]);
                (ty::BATTERY, 2)
            }
            Self::GetStatus => (ty::GET_STATUS, 0),
            Self::SetTxPower(t) => one(ty::TX_POWER, t as u8),
            Self::Update(r) => (ty::UPDATE, r.encode(out)),
            Self::SelectHost(h) => one(ty::SELECT_HOST, h.code()),
            Self::PairSlot(k) => one(ty::PAIR_SLOT, k),
            Self::ForgetSlot(k) => one(ty::FORGET_SLOT, k),
        }
    }

    fn parse(t: u8, b: &[u8]) -> Option<Self> {
        Some(match (t, b) {
            (ty::REPORT, _) => Self::Report(Report::decode(b)?),
            (ty::POWER, &[0]) => Self::Power(Power::Off),
            (ty::POWER, &[1]) => Self::Power(Power::Active),
            (ty::POWER, &[2]) => Self::Power(Power::Idle),
            (ty::SET_MODE, &[m]) => Self::SetMode(Mode::from_u8(m)?),
            (ty::SET_KEY, _) => Self::SetKey(b.try_into().ok()?),
            (ty::PAIR_BLE, []) => Self::PairBle,
            (ty::BATTERY_LEDS, &[v]) => Self::SetBatteryLeds(v != 0),
            (ty::PASSKEY, _) => Self::Passkey(u32::from_le_bytes(b.try_into().ok()?)),
            (ty::BATTERY, &[p, c]) => Self::Battery(p, c != 0),
            (ty::GET_STATUS, []) => Self::GetStatus,
            (ty::TX_POWER, &[v]) => Self::SetTxPower(TxPower::from_u8(v)?),
            (ty::UPDATE, _) => Self::Update(update::Request::decode(b)?),
            (ty::SELECT_HOST, &[c]) => Self::SelectHost(Host::from_code(c)?),
            (ty::PAIR_SLOT, &[k]) if usize::from(k) < SLOTS => Self::PairSlot(k),
            (ty::FORGET_SLOT, &[k]) if usize::from(k) < SLOTS => Self::ForgetSlot(k),
            _ => return None,
        })
    }
}

impl Message for Numbered {
    fn body(&self, out: &mut [u8]) -> (u8, usize) {
        out[0] = self.0;
        let (t, n) = self.1.body(&mut out[1..]);
        (t, 1 + n)
    }

    fn parse(t: u8, b: &[u8]) -> Option<Self> {
        let (&seq, b) = b.split_first()?;
        Some(Self(seq, ToRadio::parse(t, b)?))
    }
}

impl Message for ToHost {
    fn body(&self, out: &mut [u8]) -> (u8, usize) {
        let s = match self {
            Self::Status(s) => s,
            Self::Ack(seq) => {
                out[0] = *seq;
                return (ty::ACK, 1);
            }
            Self::Update(r) => {
                out[..update::REPLY_LEN].copy_from_slice(&r.encode());
                return (ty::UPDATE_REPLY, update::REPLY_LEN);
            }
            Self::Hosts(v) => return (ty::HOSTS, v.encode(out)),
        };
        out[..10].copy_from_slice(&[
            s.mode as u8,
            s.state.map_or(0xFF, |v| v as u8),
            s.leds,
            s.fingerprint[0],
            s.fingerprint[1],
            s.fingerprint[2],
            s.fingerprint[3],
            u8::from(s.bonded),
            u8::from(s.battery_leds),
            u8::from(s.passkey),
        ]);
        (ty::STATUS, 10)
    }

    fn parse(t: u8, b: &[u8]) -> Option<Self> {
        match (t, b) {
            (ty::STATUS, &[mode, state, leds, a, c, d, e, bonded, bl, pk]) => {
                Some(Self::Status(Status {
                    mode: Mode::from_u8(mode)?,
                    state: LinkState::from_u8(state),
                    leds,
                    fingerprint: [a, c, d, e],
                    bonded: bonded != 0,
                    battery_leds: bl != 0,
                    passkey: pk != 0,
                }))
            }
            (ty::ACK, &[seq]) => Some(Self::Ack(seq)),
            (ty::UPDATE_REPLY, _) => Some(Self::Update(update::Reply::decode(b)?)),
            (ty::HOSTS, _) => Some(Self::Hosts(HostsView::decode(b)?)),
            _ => None,
        }
    }
}

fn crc16(b: &[u8]) -> [u8; 2] {
    let mut c = Crc32::new();
    c.update(b);
    let v = c.finish().to_le_bytes();
    [v[0], v[1]]
}

/// Encodes `msg` as a frame ready for the wire; returns its length.
pub fn encode<M: Message>(msg: &M, out: &mut [u8; MAX_FRAME]) -> usize {
    let mut raw = [0u8; MAX_BODY + 3];
    let (t, n) = msg.body(&mut raw[1..1 + MAX_BODY]);
    raw[0] = t;
    let crc = crc16(&raw[..1 + n]);
    raw[1 + n..3 + n].copy_from_slice(&crc);
    // COBS (the frame is shorter than 254, so one code chain suffices)
    let (mut code_at, mut w, mut code) = (0, 1, 1u8);
    for &b in &raw[..3 + n] {
        if b == 0 {
            out[code_at] = code;
            code_at = w;
            code = 1;
        } else {
            out[w] = b;
            code += 1;
        }
        w += 1;
    }
    out[code_at] = code;
    out[w] = 0;
    w + 1
}

/// Collects bytes into frames.
#[derive(Clone, Copy, Debug)]
pub struct Decoder {
    buf: [u8; MAX_FRAME],
    len: usize,
    overrun: bool,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    pub const fn new() -> Self {
        Self {
            buf: [0; MAX_FRAME],
            len: 0,
            overrun: false,
        }
    }

    /// One byte; a message when it completes a good frame.
    pub fn push<M: Message>(&mut self, byte: u8) -> Option<M> {
        if byte != 0 {
            if self.len == MAX_FRAME {
                self.overrun = true;
            } else {
                self.buf[self.len] = byte;
                self.len += 1;
            }
            return None;
        }
        let len = core::mem::take(&mut self.len);
        if core::mem::take(&mut self.overrun) {
            return None;
        }
        let mut raw = [0u8; MAX_FRAME];
        let (mut r, mut w) = (0, 0);
        while r < len {
            let code = self.buf[r] as usize;
            r += 1;
            for _ in 1..code {
                raw[w] = *self.buf.get(r).filter(|_| r < len)?;
                r += 1;
                w += 1;
            }
            if r < len {
                raw[w] = 0;
                w += 1;
            }
        }
        let (body, crc) = raw[..w].split_at_checked(w.checked_sub(2)?)?;
        if crc16(body) != crc {
            return None;
        }
        let (&t, body) = body.split_first()?;
        M::parse(t, body)
    }
}
