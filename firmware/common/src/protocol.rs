//! Vendor HID protocol between the firmware and the `calib` host tool.
//!
//! Every message is one 64-byte report. Requests: byte 0 = command, then arguments. Responses: byte 0 = the command
//! they answer, byte 1 = `Status`, then the payload. All integers little endian.

use crate::calib::{PageError, Phase};
use crate::keytable::NUM_KEYS;
use crate::profile::{KEY_PARAMS_LEN, KeyParams, NUM_SLOTS, ProfileError};
use crate::socd::{MAX_SOCD_PAIRS, SocdMode, SocdPair};

pub const REPORT_LEN: usize = crate::hid::VENDOR_REPORT_LEN;
/// Version 2 added the profile and SOCD commands (0x40-0x47, `docs/hid-profiles.md`); the calibration commands and the
/// `Info` layout are unchanged from version 1.
pub const PROTOCOL_VERSION: u8 = 2;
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
    pub const PROFILE_INFO: u8 = 0x40;
    pub const ACTIVATE_PROFILE: u8 = 0x41;
    pub const GET_PROFILE: u8 = 0x42;
    pub const GET_SOCD: u8 = 0x43;
    pub const SET_KEY_PARAMS: u8 = 0x44;
    pub const SET_SOCD: u8 = 0x45;
    pub const SAVE_PROFILE: u8 = 0x46;
    pub const LOAD_DEFAULTS: u8 = 0x47;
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
    /// Slot index beyond the slot count.
    BadSlot = 6,
    /// Key index beyond the key count, or an empty key selection (detail = the key).
    BadKey = 7,
    /// A key's parameters do not validate (detail = the key).
    BadParams = 8,
    /// SOCD pair index beyond the pair count.
    BadPair = 9,
    /// SOCD pair invalid, or a key would be in two active pairs.
    BadSocd = 10,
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
            6 => Self::BadSlot,
            7 => Self::BadKey,
            8 => Self::BadParams,
            9 => Self::BadPair,
            10 => Self::BadSocd,
            _ => return None,
        })
    }
}

/// Which keys a `SetKeyParams` covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    One(u8),
    /// Every key.
    All,
    /// Bit k of the bitmap = key index k.
    Keys([u8; BITMAP_BYTES]),
}

impl Target {
    /// A selection of the listed key indices (those at or beyond `NUM_KEYS` are left out).
    pub fn keys(list: &[usize]) -> Self {
        let mut m = [0u8; BITMAP_BYTES];
        for &k in list.iter().filter(|&&k| k < NUM_KEYS) {
            m[k / 8] |= 1 << (k % 8);
        }
        Self::Keys(m)
    }

    /// The key indices selected, ascending; returns how many were written to `out`. Indices at or beyond
    /// `NUM_KEYS` are ignored.
    pub fn indices(&self, out: &mut [usize; NUM_KEYS]) -> usize {
        let mut n = 0;
        for k in 0..NUM_KEYS {
            let on = match self {
                Self::One(i) => *i as usize == k,
                Self::All => true,
                Self::Keys(m) => m[k / 8] & (1 << (k % 8)) != 0,
            };
            if on {
                out[n] = k;
                n += 1;
            }
        }
        n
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
    /// Protocol version, slot count, active slot.
    ProfileInfo,
    /// Make a slot the active profile at the start of the next scan. RAM only.
    ActivateProfile {
        slot: u8,
    },
    /// Parameters of keys `first .. first + KEYS_PER_PROFILE_READ` of a slot.
    GetProfile {
        slot: u8,
        first: u8,
    },
    GetSocd {
        slot: u8,
        pair: u8,
    },
    /// Set the fields in `mask` (`profile::field`) of the selected keys of a slot to the values in `params`.
    /// RAM only.
    SetKeyParams {
        slot: u8,
        mask: u8,
        target: Target,
        params: KeyParams,
    },
    /// Configure SOCD pair `pair` of a slot. RAM only.
    SetSocd {
        slot: u8,
        pair: u8,
        cfg: SocdPair,
    },
    /// Write a slot (and the currently active slot as the boot slot) to flash. The only command that writes the
    /// profile page.
    SaveProfile {
        slot: u8,
    },
    /// Reset a slot to its named default. RAM only.
    LoadDefaults {
        slot: u8,
    },
}

/// Offset of the key parameters in a `SetKeyParams` request, and of the key index or bitmap after them.
const SET_PARAMS_AT: usize = 4;
const SET_TARGET_AT: usize = SET_PARAMS_AT + KEY_PARAMS_LEN;

const TARGET_ONE: u8 = 0;
const TARGET_ALL: u8 = 1;
const TARGET_KEYS: u8 = 2;

impl Request {
    pub fn encode(&self) -> [u8; REPORT_LEN] {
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
            Self::ProfileInfo => cmd::PROFILE_INFO,
            Self::ActivateProfile { slot } => {
                b[1] = slot;
                cmd::ACTIVATE_PROFILE
            }
            Self::GetProfile { slot, first } => {
                b[1] = slot;
                b[2] = first;
                cmd::GET_PROFILE
            }
            Self::GetSocd { slot, pair } => {
                b[1] = slot;
                b[2] = pair;
                cmd::GET_SOCD
            }
            Self::SetKeyParams {
                slot,
                mask,
                target,
                params,
            } => {
                b[1] = slot;
                b[2] = mask;
                b[SET_PARAMS_AT..SET_TARGET_AT].copy_from_slice(&params.encode());
                match target {
                    Target::One(k) => {
                        b[3] = TARGET_ONE;
                        b[SET_TARGET_AT] = k;
                    }
                    Target::All => b[3] = TARGET_ALL,
                    Target::Keys(m) => {
                        b[3] = TARGET_KEYS;
                        b[SET_TARGET_AT..SET_TARGET_AT + BITMAP_BYTES].copy_from_slice(&m);
                    }
                }
                cmd::SET_KEY_PARAMS
            }
            Self::SetSocd { slot, pair, cfg } => {
                b[1] = slot;
                b[2] = pair;
                b[3] = cfg.key_a;
                b[4] = cfg.key_b;
                b[5] = cfg.mode as u8;
                put16(&mut b, 6, cfg.hysteresis);
                cmd::SET_SOCD
            }
            Self::SaveProfile { slot } => {
                b[1] = slot;
                cmd::SAVE_PROFILE
            }
            Self::LoadDefaults { slot } => {
                b[1] = slot;
                cmd::LOAD_DEFAULTS
            }
        };
        b
    }

    /// Decodes a request, or says why not: `UnknownCommand` for an unknown command byte (or an empty report),
    /// otherwise the status that names what is wrong with the arguments (`BadArgument` for a truncated report or an
    /// undefined enum/flag value, `BadSlot`, `BadKey`, `BadPair`). Never panics, whatever the bytes.
    pub fn decode_checked(b: &[u8]) -> Result<Self, Status> {
        let at = |i: usize| b.get(i).copied().ok_or(Status::BadArgument);
        let slot = || {
            let s = at(1)?;
            if (s as usize) < NUM_SLOTS {
                Ok(s)
            } else {
                Err(Status::BadSlot)
            }
        };
        let key = |i: usize| {
            let k = at(i)?;
            if (k as usize) < NUM_KEYS {
                Ok(k)
            } else {
                Err(Status::BadKey)
            }
        };
        let pair_index = || {
            let p = at(2)?;
            if (p as usize) < MAX_SOCD_PAIRS {
                Ok(p)
            } else {
                Err(Status::BadPair)
            }
        };
        let Some(&c) = b.first() else {
            return Err(Status::UnknownCommand);
        };
        Ok(match c {
            cmd::INFO => Self::Info,
            cmd::KEY_STATUS => Self::KeyStatus { first: at(1)? },
            cmd::CAL_REST => Self::CalRest,
            cmd::CAL_PRESS => Self::CalPress,
            cmd::CAL_PROGRESS => Self::CalProgress,
            cmd::CAL_SAVE => Self::CalSave,
            cmd::CAL_ABORT => Self::CalAbort,
            cmd::CAL_RESET => Self::CalReset,
            cmd::BOOTLOADER => Self::Bootloader,
            cmd::PROFILE_INFO => Self::ProfileInfo,
            cmd::ACTIVATE_PROFILE => Self::ActivateProfile { slot: slot()? },
            cmd::GET_PROFILE => Self::GetProfile {
                slot: slot()?,
                first: key(2)?,
            },
            cmd::GET_SOCD => Self::GetSocd {
                slot: slot()?,
                pair: pair_index()?,
            },
            cmd::SET_KEY_PARAMS => {
                let s = slot()?;
                let mask = at(2)?;
                if mask == 0 {
                    return Err(Status::BadArgument);
                }
                let params = b
                    .get(SET_PARAMS_AT..SET_TARGET_AT)
                    .and_then(KeyParams::decode)
                    .ok_or(Status::BadArgument)?;
                let target = match at(3)? {
                    TARGET_ONE => Target::One(key(SET_TARGET_AT)?),
                    TARGET_ALL => Target::All,
                    TARGET_KEYS => {
                        let m = b
                            .get(SET_TARGET_AT..SET_TARGET_AT + BITMAP_BYTES)
                            .ok_or(Status::BadArgument)?;
                        let mut bitmap = [0u8; BITMAP_BYTES];
                        bitmap.copy_from_slice(m);
                        let t = Target::Keys(bitmap);
                        let mut probe = [0usize; NUM_KEYS];
                        let n = t.indices(&mut probe);
                        let bits: u32 = bitmap.iter().map(|x| x.count_ones()).sum();
                        // Empty selection, or bits set beyond the last key.
                        if n == 0 || n as u32 != bits {
                            return Err(Status::BadKey);
                        }
                        t
                    }
                    _ => return Err(Status::BadArgument),
                };
                Self::SetKeyParams {
                    slot: s,
                    mask,
                    target,
                    params,
                }
            }
            cmd::SET_SOCD => Self::SetSocd {
                slot: slot()?,
                pair: pair_index()?,
                cfg: SocdPair {
                    key_a: key(3)?,
                    key_b: key(4)?,
                    mode: SocdMode::from_u8(at(5)?).ok_or(Status::BadArgument)?,
                    hysteresis: u16::from_le_bytes([at(6)?, at(7)?]),
                },
            },
            cmd::SAVE_PROFILE => Self::SaveProfile { slot: slot()? },
            cmd::LOAD_DEFAULTS => Self::LoadDefaults { slot: slot()? },
            _ => return Err(Status::UnknownCommand),
        })
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        Self::decode_checked(b).ok()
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
    ProfileInfo(ProfileInfo),
    /// Parameters of keys `first .. first + count` of a slot.
    ProfileKeys {
        slot: u8,
        first: u8,
        count: u8,
        keys: [KeyParams; KEYS_PER_PROFILE_READ],
    },
    Socd {
        slot: u8,
        pair: u8,
        cfg: SocdPair,
    },
    /// Answer to a command without payload; `detail` carries e.g. the first missing key for `KeysMissing`, or the
    /// number of keys a `SetKeyParams` changed.
    Ack {
        cmd: u8,
        status: Status,
        detail: u16,
    },
}

/// Answer to `ProfileInfo`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfileInfo {
    pub protocol: u8,
    pub slots: u8,
    /// Slot active now (or from the next scan on, if an activation is pending).
    pub active: u8,
    /// Slot the board boots into (from the page in flash, or the typing default).
    pub boot: u8,
    pub num_keys: u8,
    pub max_pairs: u8,
    /// `profile::page_error_code`: 0 = loaded from flash.
    pub page_error: u8,
    pub key_params_len: u8,
}

/// Keys per `ProfileKeys` response.
pub const KEYS_PER_PROFILE_READ: usize = 4;
const PROFILE_KEYS_AT: usize = 5;

/// The status and detail to answer with for a refused profile edit.
pub const fn profile_error_status(e: ProfileError) -> (Status, u16) {
    match e {
        ProfileError::BadSlot => (Status::BadSlot, 0),
        ProfileError::BadKey(k) => (Status::BadKey, k as u16),
        ProfileError::BadParams(k, _) => (Status::BadParams, k as u16),
        ProfileError::BadPair => (Status::BadPair, 0),
        ProfileError::BadSocd => (Status::BadSocd, 0),
    }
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
            Self::ProfileInfo(i) => {
                b[0] = cmd::PROFILE_INFO;
                b[1] = Status::Ok as u8;
                b[2] = i.protocol;
                b[3] = i.slots;
                b[4] = i.active;
                b[5] = i.boot;
                b[6] = i.num_keys;
                b[7] = i.max_pairs;
                b[8] = i.page_error;
                b[9] = i.key_params_len;
            }
            Self::ProfileKeys {
                slot,
                first,
                count,
                keys,
            } => {
                b[0] = cmd::GET_PROFILE;
                b[1] = Status::Ok as u8;
                b[2] = *slot;
                b[3] = *first;
                b[4] = *count;
                for (n, k) in keys.iter().enumerate() {
                    let o = PROFILE_KEYS_AT + n * KEY_PARAMS_LEN;
                    b[o..o + KEY_PARAMS_LEN].copy_from_slice(&k.encode());
                }
            }
            Self::Socd { slot, pair, cfg } => {
                b[0] = cmd::GET_SOCD;
                b[1] = Status::Ok as u8;
                b[2] = *slot;
                b[3] = *pair;
                b[4] = cfg.key_a;
                b[5] = cfg.key_b;
                b[6] = cfg.mode as u8;
                put16(&mut b, 8, cfg.hysteresis);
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
            cmd::PROFILE_INFO => Self::ProfileInfo(ProfileInfo {
                protocol: b[2],
                slots: b[3],
                active: b[4],
                boot: b[5],
                num_keys: b[6],
                max_pairs: b[7],
                page_error: b[8],
                key_params_len: b[9],
            }),
            cmd::GET_PROFILE => {
                let count = b[4];
                if count as usize > KEYS_PER_PROFILE_READ {
                    return None;
                }
                let mut keys = [KeyParams::typing(); KEYS_PER_PROFILE_READ];
                for (n, k) in keys.iter_mut().enumerate() {
                    let o = PROFILE_KEYS_AT + n * KEY_PARAMS_LEN;
                    *k = KeyParams::decode(&b[o..])?;
                }
                Self::ProfileKeys {
                    slot: b[2],
                    first: b[3],
                    count,
                    keys,
                }
            }
            cmd::GET_SOCD => Self::Socd {
                slot: b[2],
                pair: b[3],
                cfg: SocdPair {
                    key_a: b[4],
                    key_b: b[5],
                    mode: SocdMode::from_u8(b[6])?,
                    hysteresis: get16(b, 8),
                },
            },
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
    assert!(PROFILE_KEYS_AT + KEYS_PER_PROFILE_READ * KEY_PARAMS_LEN <= REPORT_LEN);
    assert!(SET_TARGET_AT + BITMAP_BYTES <= REPORT_LEN);
    assert!(NUM_SLOTS <= 255 && MAX_SOCD_PAIRS <= 255);
};
