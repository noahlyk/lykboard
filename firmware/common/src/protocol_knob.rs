//! The knob settings (`knob::KnobSettings`): their flash page and the vendor commands 0xD0-0xDF.
//!
//! Page (little endian, `PAGE_LEN` bytes, a trailer of the store image like the LED page): magic `"STKN"`, version u16,
//! tuning count u8, key count u8, every tuning (`TUNE_LEN` bytes; 13 in a version 1 page), every key's spring-return speed (u8, units of travel
//! per ms, 0 = not measured), CRC-32 of everything before it. Anything wrong gives the defaults.
//!
//! A tuning: zero u16, full u16, rate u16, power u8, knee u8, onset u16, shape in halves u8, stab u8, hold ms u8,
//! socd u8 (0 depth+velocity, 1 depth, 2 off), velocity gain percent u16, velocity decay ms u16. The last three are
//! the version 2 ones: missing (a version 1 page, or zero decay from an older host) means their defaults.
//!
//! Commands (byte 0), answered with `[command, status, ...]`:
//!
//! | code | name | request | answer from byte 2 |
//! |---|---|---|---|
//! | 0xD0 | Get | `[1]` tuning index | index, tuning |
//! | 0xD1 | Set | `[1]` index, `[2..]` tuning | detail (ack); applies at once, RAM only |
//! | 0xD2 | Save | none | ack: the settings are in flash |
//! | 0xD3 | Defaults | none | ack: default tunings in RAM; the measured speeds stay |
//! | 0xD4 | Speeds | `[1]` first key | first, count, speeds (those of the running calibration once it is pressing) |

use crate::crc::Crc32;
use crate::keytable::NUM_KEYS;
use crate::knob::{KnobSettings, NUM_TUNES, Socd, Tune};
use crate::protocol::{REPORT_LEN, Status};

pub mod cmd {
    pub const GET: u8 = 0xD0;
    pub const SET: u8 = 0xD1;
    pub const SAVE: u8 = 0xD2;
    pub const DEFAULTS: u8 = 0xD3;
    pub const SPEEDS: u8 = 0xD4;
    pub const FIRST: u8 = 0xD0;
    pub const LAST: u8 = 0xDF;
}

pub const TUNE_LEN: usize = 18;
/// A tuning of a version 1 page: without the opposing-key settings.
pub const TUNE_LEN_V1: usize = 13;
const MAGIC: [u8; 4] = *b"STKN";
const VERSION: u16 = 2;
const HEADER_LEN: usize = 8;
const CRC_AT: usize = HEADER_LEN + NUM_TUNES * TUNE_LEN + NUM_KEYS;
/// Where the measured spring speeds start in a page of this version.
pub const SPEEDS_AT: usize = CRC_AT - NUM_KEYS;
pub const PAGE_LEN: usize = CRC_AT + 4;
/// Speeds in one answer.
pub const SPEEDS_PER_REPORT: usize = 60;

fn encode_tune(t: Tune, b: &mut [u8]) {
    b[0..2].copy_from_slice(&t.zero.to_le_bytes());
    b[2..4].copy_from_slice(&t.full.to_le_bytes());
    b[4..6].copy_from_slice(&t.rate.to_le_bytes());
    b[6] = t.power;
    b[7] = t.knee;
    b[8..10].copy_from_slice(&t.onset.to_le_bytes());
    b[10] = t.shape_halves;
    b[11] = u8::from(t.stab);
    b[12] = t.hold;
    b[13] = match t.socd {
        Socd::DepthVelocity => 0,
        Socd::Depth => 1,
        Socd::Off => 2,
    };
    b[14..16].copy_from_slice(&t.velocity_gain.to_le_bytes());
    b[16..18].copy_from_slice(&t.velocity_decay.to_le_bytes());
}

/// A tuning that passes `Tune::validate`.
fn decode_tune(b: &[u8]) -> Option<Tune> {
    let u = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
    let (socd, velocity_gain, velocity_decay) = if b.len() >= TUNE_LEN && u(16) != 0 {
        let socd = match b[13] {
            0 => Socd::DepthVelocity,
            1 => Socd::Depth,
            2 => Socd::Off,
            _ => return None,
        };
        (socd, u(14), u(16))
    } else {
        let d = Tune::DEFAULT;
        (d.socd, d.velocity_gain, d.velocity_decay)
    };
    let t = Tune {
        socd,
        velocity_gain,
        velocity_decay,
        zero: u(0),
        full: u(2),
        rate: u(4),
        power: b[6],
        knee: b[7],
        onset: u(8),
        shape_halves: b[10],
        hold: b[12],
        stab: match b[11] {
            0 => false,
            1 => true,
            _ => return None,
        },
    };
    t.validate().ok().map(|()| t)
}

fn crc(b: &[u8]) -> u32 {
    let mut c = Crc32::new();
    c.update(b);
    c.finish()
}

/// The tuning length of a stored page's version.
fn tune_len(page: &[u8]) -> Option<usize> {
    match page.get(4..6)? {
        [1, 0] => Some(TUNE_LEN_V1),
        [2, 0] => Some(TUNE_LEN),
        _ => None,
    }
}

/// A stored page without what is not a setting: the measured speeds and the CRC. Anything else unchanged.
pub fn settings_part(page: &[u8]) -> &[u8] {
    tune_len(page)
        .map(|n| HEADER_LEN + NUM_TUNES * n)
        .filter(|&at| page.len() >= at + NUM_KEYS + 4)
        .map_or(page, |at| &page[..at])
}

pub fn to_page(s: &KnobSettings) -> [u8; PAGE_LEN] {
    let mut b = [0u8; PAGE_LEN];
    b[0..4].copy_from_slice(&MAGIC);
    b[4..6].copy_from_slice(&VERSION.to_le_bytes());
    b[6] = NUM_TUNES as u8;
    b[7] = NUM_KEYS as u8;
    for (t, o) in s.tunes.iter().zip((HEADER_LEN..).step_by(TUNE_LEN)) {
        encode_tune(*t, &mut b[o..o + TUNE_LEN]);
    }
    b[CRC_AT - NUM_KEYS..CRC_AT].copy_from_slice(&s.speeds);
    let c = crc(&b[..CRC_AT]);
    b[CRC_AT..].copy_from_slice(&c.to_le_bytes());
    b
}

/// The settings in a stored page; the defaults if there is none or it is not for this firmware.
pub fn from_page(b: &[u8]) -> KnobSettings {
    let mut s = KnobSettings::DEFAULT;
    let Some(len) = tune_len(b) else {
        return s;
    };
    let speeds_at = HEADER_LEN + NUM_TUNES * len;
    let crc_at = speeds_at + NUM_KEYS;
    let Some(b) = b.get(..crc_at + 4) else {
        return s;
    };
    if b[0..4] != MAGIC
        || usize::from(b[6]) != NUM_TUNES
        || usize::from(b[7]) != NUM_KEYS
        || b[crc_at..] != crc(&b[..crc_at]).to_le_bytes()
    {
        return s;
    }
    for (t, o) in s.tunes.iter_mut().zip((HEADER_LEN..).step_by(len)) {
        if let Some(x) = decode_tune(&b[o..o + len]) {
            *t = x;
        }
    }
    s.speeds.copy_from_slice(&b[speeds_at..crc_at]);
    s
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Get(u8),
    Set(u8, Tune),
    Save,
    Defaults,
    Speeds(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Response {
    Tune(u8, Tune),
    Speeds {
        first: u8,
        count: u8,
        speeds: [u8; SPEEDS_PER_REPORT],
    },
    Ack {
        cmd: u8,
        status: Status,
        detail: u16,
    },
}

const fn ack(cmd: u8, status: Status, detail: u16) -> Response {
    Response::Ack {
        cmd,
        status,
        detail,
    }
}

impl Request {
    pub fn encode(&self) -> [u8; REPORT_LEN] {
        let mut b = [0u8; REPORT_LEN];
        match *self {
            Self::Get(i) => (b[0], b[1]) = (cmd::GET, i),
            Self::Set(i, t) => {
                (b[0], b[1]) = (cmd::SET, i);
                encode_tune(t, &mut b[2..2 + TUNE_LEN]);
            }
            Self::Save => b[0] = cmd::SAVE,
            Self::Defaults => b[0] = cmd::DEFAULTS,
            Self::Speeds(first) => (b[0], b[1]) = (cmd::SPEEDS, first),
        }
        b
    }

    /// The error is the answer to send.
    pub fn decode(b: &[u8; REPORT_LEN]) -> Result<Self, Response> {
        let index = || {
            if usize::from(b[1]) < NUM_TUNES {
                Ok(b[1])
            } else {
                Err(ack(b[0], Status::BadArgument, 1))
            }
        };
        Ok(match b[0] {
            cmd::GET => Self::Get(index()?),
            cmd::SET => Self::Set(
                index()?,
                decode_tune(&b[2..2 + TUNE_LEN])
                    .ok_or_else(|| ack(b[0], Status::BadArgument, 2))?,
            ),
            cmd::SAVE => Self::Save,
            cmd::DEFAULTS => Self::Defaults,
            cmd::SPEEDS if usize::from(b[1]) < NUM_KEYS => Self::Speeds(b[1]),
            cmd::SPEEDS => return Err(ack(b[0], Status::BadArgument, 1)),
            _ => return Err(ack(b[0], Status::UnknownCommand, 0)),
        })
    }
}

impl Response {
    pub fn encode(&self) -> [u8; REPORT_LEN] {
        let mut b = [0u8; REPORT_LEN];
        match *self {
            Self::Tune(i, t) => {
                (b[0], b[2]) = (cmd::GET, i);
                encode_tune(t, &mut b[3..3 + TUNE_LEN]);
            }
            Self::Speeds {
                first,
                count,
                speeds,
            } => {
                (b[0], b[2], b[3]) = (cmd::SPEEDS, first, count);
                b[4..4 + SPEEDS_PER_REPORT].copy_from_slice(&speeds);
            }
            Self::Ack {
                cmd,
                status,
                detail,
            } => {
                (b[0], b[1]) = (cmd, status as u8);
                b[2..4].copy_from_slice(&detail.to_le_bytes());
            }
        }
        b
    }

    /// The answer to `request`.
    pub fn decode(request: &Request, b: &[u8; REPORT_LEN]) -> Option<Self> {
        if b[0] != request.encode()[0] {
            return None;
        }
        if b[1] != 0
            || matches!(
                request,
                Request::Set(..) | Request::Save | Request::Defaults
            )
        {
            return Some(ack(
                b[0],
                Status::from_u8(b[1])?,
                u16::from_le_bytes([b[2], b[3]]),
            ));
        }
        if matches!(request, Request::Get(_)) {
            return Some(Self::Tune(b[2], decode_tune(&b[3..3 + TUNE_LEN])?));
        }
        let mut speeds = [0; SPEEDS_PER_REPORT];
        speeds.copy_from_slice(&b[4..4 + SPEEDS_PER_REPORT]);
        Some(Self::Speeds {
            first: b[2],
            count: b[3],
            speeds,
        })
    }
}

/// The board's side. `speed` is what `Speeds` reports for a key. True: write the settings to flash and answer the
/// ack only if that worked (`Save`).
pub fn handle(req: Request, s: &mut KnobSettings, speed: impl Fn(usize) -> u8) -> (Response, bool) {
    match req {
        Request::Get(i) => (Response::Tune(i, s.tunes[usize::from(i)]), false),
        Request::Set(i, t) => {
            s.tunes[usize::from(i)] = t;
            (ack(cmd::SET, Status::Ok, 0), false)
        }
        Request::Save => (ack(cmd::SAVE, Status::Ok, 0), true),
        Request::Defaults => {
            s.tunes = KnobSettings::DEFAULT.tunes;
            (ack(cmd::DEFAULTS, Status::Ok, 0), false)
        }
        Request::Speeds(first) => {
            let count = (NUM_KEYS - usize::from(first)).min(SPEEDS_PER_REPORT);
            let mut speeds = [0; SPEEDS_PER_REPORT];
            for (n, v) in speeds.iter_mut().take(count).enumerate() {
                *v = speed(usize::from(first) + n);
            }
            (
                Response::Speeds {
                    first,
                    count: count as u8,
                    speeds,
                },
                false,
            )
        }
    }
}
