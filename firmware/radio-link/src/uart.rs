//! The F723 <-> keyboard radio UART (1 Mbaud 8N1): COBS frames ended by 0, `[type][body][crc16]`.
//!
//! The wires are short and on one board: a damaged frame is dropped, nothing is resent. States are repeated by their
//! senders (the F723 repeats what is held every `HELD_REPEAT_MS`, the radio its status once a second while spoken to),
//! so a lost frame heals itself; the radio releases every key if the F723 goes quiet with something held.
//!
//! Wiring: the F723 raises WAKE before it sends and holds it a few milliseconds after, and only then is either
//! receiver sure to run. The radio speaks only while WAKE is high (it answers with its status). When it has something
//! new while WAKE is low (a host connected, an LED report, a passkey wanted) it raises IRQ; the F723 then wakes it
//! and asks (`GetStatus`), and IRQ falls with the answer.

use steno_common::crc::Crc32;

use crate::air::PairKey;
use crate::report::{MAX_REPORT, Report};

pub const BAUD: u32 = 1_000_000;
/// The F723 repeats a held state this often.
pub const HELD_REPEAT_MS: u32 = 50;
/// The radio releases everything after this much silence with something held.
pub const HOST_SILENT_MS: u32 = 200;

/// The longest message body.
const MAX_BODY: usize = MAX_REPORT + 8;
/// The longest frame on the wire: type, body, CRC, one COBS byte, the delimiter.
pub const MAX_FRAME: usize = 1 + MAX_BODY + 2 + 2;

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
    /// Forget the BLE host and accept a new one.
    PairBle,
    SetBatteryLeds(bool),
    /// The passkey typed on the keyboard.
    Passkey(u32),
    /// Percent, charging.
    Battery(u8, bool),
    GetStatus,
}

/// Messages from the radio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToHost {
    Status(Status),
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
    pub const STATUS: u8 = 0x81;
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
            _ => return None,
        })
    }
}

impl Message for ToHost {
    fn body(&self, out: &mut [u8]) -> (u8, usize) {
        let Self::Status(s) = self;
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
