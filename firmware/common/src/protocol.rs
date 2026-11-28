//! Vendor HID protocol between the firmware and the `calib` host tool.
//!
//! Every message is one 64-byte report. Requests: byte 0 = command, then arguments. Responses: byte 0 = the command
//! they answer, byte 1 = `Status`, then the payload. All integers little endian.

use crate::calib::{PageError, Phase};
use crate::keytable::NUM_KEYS;

pub const REPORT_LEN: usize = crate::hid::VENDOR_REPORT_LEN;
pub const PROTOCOL_VERSION: u8 = 1;
/// Key statuses per `KeyStatus` response.
pub const KEYS_PER_STATUS: usize = 5;
pub const KEY_STATUS_ENTRY: usize = 12;
pub const BITMAP_BYTES: usize = NUM_KEYS.div_ceil(8);

pub mod cmd {
    pub const INFO: u8 = 0x01;
    pub const KEY_STATUS: u8 = 0x02;
    pub const CAL_REST: u8 = 0x10;
    pub const CAL_PRESS: u8 = 0x11;
    pub const CAL_PROGRESS: u8 = 0x12;
    pub const CAL_SAVE: u8 = 0x13;
    pub const CAL_ABORT: u8 = 0x14;
    pub const CAL_RESET: u8 = 0x20;
    pub const BOOTLOADER: u8 = 0x30;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Status {
    Ok = 0,
    UnknownCommand = 1,
    WrongPhase = 2,
    KeysMissing = 3,
    FlashError = 4,
    BadArgument = 5,
}

impl Status {
    pub const fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::Ok,
            1 => Self::UnknownCommand,
            2 => Self::WrongPhase,
            3 => Self::KeysMissing,
            4 => Self::FlashError,
            5 => Self::BadArgument,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Info,
    /// Status of keys `first .. first + KEYS_PER_STATUS`.
    KeyStatus {
        first: u8,
    },
    /// Start the rest phase (hands off the board).
    CalRest,
    /// Start the press phase (press every key to the bottom once).
    CalPress,
    CalProgress,
    /// Finish and write the page to flash.
    CalSave,
    CalAbort,
    /// Erase the stored calibration (the board falls back to power-up rest levels).
    CalReset,
    /// Reboot into the DFU bootloader.
    Bootloader,
}

impl Request {
    pub const fn encode(&self) -> [u8; REPORT_LEN] {
        let mut b = [0u8; REPORT_LEN];
        b[0] = match *self {
            Self::Info => cmd::INFO,
            Self::KeyStatus { first } => {
                b[1] = first;
                cmd::KEY_STATUS
            }
            Self::CalRest => cmd::CAL_REST,
            Self::CalPress => cmd::CAL_PRESS,
            Self::CalProgress => cmd::CAL_PROGRESS,
            Self::CalSave => cmd::CAL_SAVE,
            Self::CalAbort => cmd::CAL_ABORT,
            Self::CalReset => cmd::CAL_RESET,
            Self::Bootloader => cmd::BOOTLOADER,
        };
        b
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        Some(match *b.first()? {
            cmd::INFO => Self::Info,
            cmd::KEY_STATUS => Self::KeyStatus { first: *b.get(1)? },
            cmd::CAL_REST => Self::CalRest,
            cmd::CAL_PRESS => Self::CalPress,
            cmd::CAL_PROGRESS => Self::CalProgress,
            cmd::CAL_SAVE => Self::CalSave,
            cmd::CAL_ABORT => Self::CalAbort,
            cmd::CAL_RESET => Self::CalReset,
            cmd::BOOTLOADER => Self::Bootloader,
            _ => return None,
        })
    }
}

/// Board information.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    pub protocol: u8,
    pub num_keys: u8,
    pub num_mux: u8,
    pub table_hash: u32,
    /// 0 = calibrated, otherwise `page_error_code` of why the stored page is not used.
    pub page_error: u8,
    /// Computed full-scan time (ns), from `timing::full_scan_ns`.
    pub scan_ns_calc: u32,
    /// Measured duration of the last scan (ns), from the cycle counter.
    pub scan_ns_measured: u32,
    pub actuation: u16,
    pub rt_press: u16,
    pub rt_release: u16,
    pub rapid_trigger: bool,
    /// NUL-padded firmware version string.
    pub version: [u8; 24],
}

/// Status of one key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct KeyStatus {
    pub raw: u16,
    pub distance: u16,
    pub rest: u16,
    pub bottom: u16,
    pub noise: u16,
    pub flags: u8,
}

pub mod flag {
    pub const PRESSED: u8 = 1 << 0;
    pub const CALIBRATED: u8 = 1 << 1;
    pub const CLIPPING: u8 = 1 << 2;
    pub const NOISY: u8 = 1 << 3;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub phase: Phase,
    pub rest_samples: u32,
    pub rest_target: u32,
    pub keys_done: u8,
    /// Bit k = key index k pressed far enough.
    pub done: [u8; BITMAP_BYTES],
}

impl Progress {
    pub const fn is_done(&self, key: usize) -> bool {
        self.done[key / 8] & (1 << (key % 8)) != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Response {
    Info(Info),
    KeyStatus {
        first: u8,
        count: u8,
        keys: [KeyStatus; KEYS_PER_STATUS],
    },
    Progress(Progress),
    /// Answer to a command without payload; `detail` carries e.g. the first missing key for `KeysMissing`.
    Ack {
        cmd: u8,
        status: Status,
        detail: u16,
    },
}

fn put16(b: &mut [u8], o: usize, v: u16) {
    b[o..o + 2].copy_from_slice(&v.to_le_bytes());
}
fn put32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}
const fn get16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
const fn get32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

impl Response {
    pub fn encode(&self) -> [u8; REPORT_LEN] {
        let mut b = [0u8; REPORT_LEN];
        match self {
            Self::Info(i) => {
                b[0] = cmd::INFO;
                b[1] = Status::Ok as u8;
                b[2] = i.protocol;
                b[3] = i.num_keys;
                b[4] = i.num_mux;
                b[5] = i.page_error;
                put32(&mut b, 6, i.table_hash);
                put32(&mut b, 10, i.scan_ns_calc);
                put32(&mut b, 14, i.scan_ns_measured);
                put16(&mut b, 18, i.actuation);
                put16(&mut b, 20, i.rt_press);
                put16(&mut b, 22, i.rt_release);
                b[24] = i.rapid_trigger as u8;
                b[32..56].copy_from_slice(&i.version);
            }
            Self::KeyStatus { first, count, keys } => {
                b[0] = cmd::KEY_STATUS;
                b[1] = Status::Ok as u8;
                b[2] = *first;
                b[3] = *count;
                for (n, k) in keys.iter().enumerate() {
                    let o = 4 + n * KEY_STATUS_ENTRY;
                    put16(&mut b, o, k.raw);
                    put16(&mut b, o + 2, k.distance);
                    put16(&mut b, o + 4, k.rest);
                    put16(&mut b, o + 6, k.bottom);
                    put16(&mut b, o + 8, k.noise);
                    b[o + 10] = k.flags;
                }
            }
            Self::Progress(p) => {
                b[0] = cmd::CAL_PROGRESS;
                b[1] = Status::Ok as u8;
                b[2] = p.phase as u8;
                b[3] = p.keys_done;
                put32(&mut b, 4, p.rest_samples);
                put32(&mut b, 8, p.rest_target);
                b[12..12 + BITMAP_BYTES].copy_from_slice(&p.done);
            }
            Self::Ack {
                cmd,
                status,
                detail,
            } => {
                b[0] = *cmd;
                b[1] = *status as u8;
                put16(&mut b, 2, *detail);
            }
        }
        b
    }

    /// Decodes a response to `request_cmd`. A non-Ok status always decodes as `Ack`.
    pub fn decode(request_cmd: u8, b: &[u8]) -> Option<Self> {
        if b.len() < REPORT_LEN || b[0] != request_cmd {
            return None;
        }
        let status = Status::from_u8(b[1])?;
        if status != Status::Ok {
            return Some(Self::Ack {
                cmd: b[0],
                status,
                detail: get16(b, 2),
            });
        }
        Some(match b[0] {
            cmd::INFO => {
                let mut version = [0u8; 24];
                version.copy_from_slice(&b[32..56]);
                Self::Info(Info {
                    protocol: b[2],
                    num_keys: b[3],
                    num_mux: b[4],
                    page_error: b[5],
                    table_hash: get32(b, 6),
                    scan_ns_calc: get32(b, 10),
                    scan_ns_measured: get32(b, 14),
                    actuation: get16(b, 18),
                    rt_press: get16(b, 20),
                    rt_release: get16(b, 22),
                    rapid_trigger: b[24] != 0,
                    version,
                })
            }
            cmd::KEY_STATUS => {
                let count = b[3];
                if count as usize > KEYS_PER_STATUS {
                    return None;
                }
                let mut keys = [KeyStatus::default(); KEYS_PER_STATUS];
                for (n, k) in keys.iter_mut().enumerate() {
                    let o = 4 + n * KEY_STATUS_ENTRY;
                    *k = KeyStatus {
                        raw: get16(b, o),
                        distance: get16(b, o + 2),
                        rest: get16(b, o + 4),
                        bottom: get16(b, o + 6),
                        noise: get16(b, o + 8),
                        flags: b[o + 10],
                    };
                }
                Self::KeyStatus {
                    first: b[2],
                    count,
                    keys,
                }
            }
            cmd::CAL_PROGRESS => {
                let mut done = [0u8; BITMAP_BYTES];
                done.copy_from_slice(&b[12..12 + BITMAP_BYTES]);
                Self::Progress(Progress {
                    phase: Phase::from_u8(b[2])?,
                    keys_done: b[3],
                    rest_samples: get32(b, 4),
                    rest_target: get32(b, 8),
                    done,
                })
            }
            c => Self::Ack {
                cmd: c,
                status,
                detail: get16(b, 2),
            },
        })
    }
}

/// Wire code for why a stored page was rejected (0 = page in use).
pub const fn page_error_code(e: Option<PageError>) -> u8 {
    match e {
        None => 0,
        Some(PageError::TooShort) => 1,
        Some(PageError::Erased) => 2,
        Some(PageError::BadMagic) => 3,
        Some(PageError::BadVersion(_)) => 4,
        Some(PageError::KeyCount(_)) => 5,
        Some(PageError::TableMismatch) => 6,
        Some(PageError::BadCrc) => 7,
        Some(PageError::BadEntry(_)) => 8,
    }
}

pub const fn page_error_text(code: u8) -> &'static str {
    match code {
        0 => "calibrated",
        1 => "page too short",
        2 => "not calibrated (page erased)",
        3 => "page has a bad magic number",
        4 => "page from another firmware version",
        5 => "page for another key count",
        6 => "page for another mux mapping (board revision)",
        7 => "page CRC mismatch (corrupt)",
        8 => "page has an implausible key entry",
        _ => "unknown",
    }
}

const _: () = {
    assert!(4 + KEYS_PER_STATUS * KEY_STATUS_ENTRY <= REPORT_LEN);
    assert!(12 + BITMAP_BYTES <= REPORT_LEN);
    assert!(NUM_KEYS <= 255);
};
