//! Vendor HID protocol between the firmware and the `calib` host tool.
//!
//! Every message is one 64-byte report. Requests: byte 0 = command, then arguments. Responses: byte 0 = the command
//! they answer, byte 1 = `Status`, then the payload. All integers little endian.

use crate::calib::{PageError, Phase};
use crate::debug::{
    Config as DebugConfig, Counters, DrainKind, REPORTS_PER_DRAIN, ReportStamp, SAMPLES_PER_DRAIN,
    STAMPS_PER_DRAIN, Sample, Select, Stamp,
};
use crate::diag::{
    DIAG_VERSION, DiagBus, DiagEdge, DiagFaults, DiagFirst, DiagLeds, DiagMeter, DiagPass,
    DiagPower, DiagRest, DiagSampler, DiagScan, DiagTasks, DiagWasd, FIFO_HIST_US, ResetCause,
    SelfTest, StopReason, TASK_SLOTS, edge_stage, pass_phase, rest_part,
};
use crate::extras::{DepthBind, MAX_BINDS, WasdKeys, WasdMap, WasdMode};
use crate::keytable::NUM_KEYS;
use crate::profile::{KEY_PARAMS_LEN, KeyParams, NUM_SLOTS, ProfileError, field};
use crate::protocol_keymap::cmd as km;
use crate::protocol_knob::cmd as knob;
use crate::socd::{MAX_SOCD_PAIRS, SocdMode, SocdPair};
use crate::stick::StickSocd;
use crate::strokecfg::{DepthStrokeCfg, PARAMS_LEN};

pub const REPORT_LEN: usize = crate::hid::VENDOR_REPORT_LEN;
/// One `wasd_meter::Timed` in the meter's page.
const TIMED_LEN: usize = 10 + 2 * (crate::wasd_meter::HIST_US.len() + 1);
/// Protocol version.
///
/// Version 2 added the profile and SOCD commands (0x40-0x47, `docs/hid-profiles.md`), version 3 the read-only debug
/// and measurement commands (0x50-0x52, `docs/benchmarking.md`); the calibration commands and the `Info` layout are
/// unchanged from version 1. Version 4 added analog WASD and depth binds (0x48-0x4C) and the depth stream (0x60).
/// Version 5 added keymaps, layers, mod-tap, key modes, tap statistics, the stream filter and the host heartbeat
/// (0x61-0x6C), events the board sends unasked (0x70-0x7F) and statuses 12-14 (`protocol_keymap`), a timestamp on
/// stream frames, and `SaveProfile` saving the slot's keymap too. Version 6 answers the steno / tag-team range
/// 0x80-0xBF (`steno_protocol::tagteam`: keymux's handshake, brain updates and status, ROM-loader recovery, Unicode,
/// solver offload, engine commands) and adds statuses 15-18. Version 7 adds the `Diag` read (0x53: fault counters, boot
/// self-test, reset cause, bus and SOF-lock state, two pages with a layout version byte) and `SuspendPolicy` (0x54);
/// nothing else changed, an older host just never asks. Version 8 adds the depth-aware stroke settings of a slot
/// (`GetStroke` 0x4D, `SetStroke` 0x4E, per-key reach `GetReach` 0x4F, `SetReach` 0x55, `strokecfg`); a version 3 profile page carries them. Version 9 redefines the stroke settings (events and distances, no window; a version 4
/// profile page) and adds the held-down noise to `KeyStatus` (14 bytes an entry, 4 keys a report). Without a version
/// change (an older board answers `UnknownCommand`, an older host never asks or ignores spare bits): `LearnStatus`
/// (0x56) and `CalWipe` (0x57) for the range learner, its state in `KeyStatus` flag bits 6-7, and the measured rest
/// and held-down noise in `KeyStatus` for keys still learning. Version 10 adds `CalNoSwitch` (0x16: keys with no
/// switch fitted get a fixed calibration, stored; or go back to learning), the second flags byte of a `KeyStatus`
/// entry (`flag2`, its byte 13, spare until now: `flag2::NO_SWITCH`) and the `LearnStatus` state
/// `LearnEntry::STATE_NO_SWITCH`; an older board answers `CalNoSwitch` with `UnknownCommand` and sends 0 there.
pub const PROTOCOL_VERSION: u8 = 10;
/// Reach values per `GetReach` / `SetReach`.
pub const REACH_CHUNK: usize = 40;
/// Key statuses per `KeyStatus` response.
pub const KEYS_PER_STATUS: usize = 4;
pub const KEY_STATUS_ENTRY: usize = 14;
/// Keys per `LearnStatus` response, and the size of one on the wire.
pub const KEYS_PER_LEARN: usize = 4;
pub const LEARN_ENTRY: usize = 13;
const LEARN_AT: usize = 6;
pub const BITMAP_BYTES: usize = NUM_KEYS.div_ceil(8);

pub mod cmd {
    pub const INFO: u8 = 0x01;
    pub const KEY_STATUS: u8 = 0x02;
    pub const CAL_REST: u8 = 0x10;
    pub const CAL_PRESS: u8 = 0x11;
    pub const CAL_PROGRESS: u8 = 0x12;
    pub const CAL_SAVE: u8 = 0x13;
    pub const CAL_ABORT: u8 = 0x14;
    /// End a calibration early and keep what it measured: every rest once the rest phase is done, the bottoms of the
    /// keys done (`CalSaveDone`, `calib::keep_measured`).
    pub const CAL_SAVE_DONE: u8 = 0x15;
    /// Keys with no switch fitted: a fixed calibration (rest and bottom in mV), stored; or back to learning
    /// (`CalNoSwitch`, protocol 10).
    pub const CAL_NO_SWITCH: u8 = 0x16;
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
    pub const GET_EXTRAS: u8 = 0x48;
    pub const SET_EXTRAS: u8 = 0x49;
    pub const GET_BIND: u8 = 0x4A;
    pub const SET_BIND: u8 = 0x4B;
    pub const TOGGLE_WASD: u8 = 0x4C;
    pub const GET_STROKE: u8 = 0x4D;
    pub const SET_STROKE: u8 = 0x4E;
    pub const GET_REACH: u8 = 0x4F;
    pub const SET_REACH: u8 = 0x55;
    pub const DEBUG_CONFIG: u8 = 0x50;
    pub const DEBUG_STATUS: u8 = 0x51;
    pub const DEBUG_DRAIN: u8 = 0x52;
    /// Fault counters, boot self-test, bus and SOF-lock state, the LED chain (`diag`), three pages (page 2 since
    /// 2026-12-28: older firmware answers it `BadArgument`).
    pub const DIAG: u8 = 0x53;
    /// Read or set the USB suspend policy (`suspend`), RAM only.
    pub const SUSPEND_POLICY: u8 = 0x54;
    /// What every key's learner knows (`learn`): state (learning, confident, clamped, locked), direction, rest,
    /// span, presses, rest and held-down noise, spring speed. Live: read it at any time.
    pub const LEARN_STATUS: u8 = 0x56;
    /// Wipe the calibration of one key or of every key: it goes back to learning (auto) and the store says so.
    pub const CAL_WIPE: u8 = 0x57;
    pub const STREAM: u8 = 0x60;
}

/// The request parameters an `Ok` answer repeats: command, then (request byte, answer byte) pairs.
///
/// The board sends every answer to every program that has the vendor interface open (two hidraw readers, the CLI
/// beside the web page), so the command byte alone does not say whose answer a report is: without this a
/// `KeyStatus` page another program asked for lands under this program's key names. Exported to the web page
/// through the golden file.
pub const ECHOES: &[(u8, &[(u8, u8)])] = &[
    (cmd::KEY_STATUS, &[(1, 2)]),
    (cmd::LEARN_STATUS, &[(1, 2)]),
    // the Ack's detail repeats the key (0xFF: every key)
    (cmd::CAL_WIPE, &[(1, 2)]),
    (cmd::GET_PROFILE, &[(1, 2), (2, 3)]),
    (cmd::GET_SOCD, &[(1, 2), (2, 3)]),
    (cmd::GET_EXTRAS, &[(1, 2)]),
    (cmd::GET_BIND, &[(1, 2), (2, 3)]),
    (cmd::GET_STROKE, &[(1, 2)]),
    (cmd::GET_REACH, &[(1, 2), (2, 3)]),
    (cmd::DIAG, &[(1, 3)]),
    (km::GET_KEYMAP, &[(1, 2), (2, 3), (3, 4)]),
    (km::GET_LAYERS, &[(1, 2)]),
    (km::GET_MOD_TAP, &[(1, 2)]),
    (km::GET_KEY_MODES, &[(1, 2)]),
    (km::GET_TAP_STATS, &[(1, 2)]),
    (knob::GET, &[(1, 2)]),
    (knob::SPEEDS, &[(1, 2)]),
];

/// Whether `reply` can be the answer to `request`.
///
/// The same command and, for an `Ok` answer, the same parameters where the answer repeats them ([`ECHOES`]). A
/// refusal repeats none, so it passes on the command alone.
pub fn answers(request: &[u8], reply: &[u8]) -> bool {
    let Some(&c) = request.first() else {
        return false;
    };
    if reply.first() != Some(&c) {
        return false;
    }
    if reply.get(1) != Some(&(Status::Ok as u8)) {
        return true;
    }
    ECHOES
        .iter()
        .filter(|(cmd, _)| *cmd == c)
        .flat_map(|(_, pairs)| pairs.iter())
        .all(|&(q, a)| request.get(usize::from(q)) == reply.get(usize::from(a)))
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
    /// WASD keys or a depth bind do not validate.
    BadExtras = 11,
    /// A host profile switch while the on-board override is on (detail = the active slot).
    Overridden = 12,
    /// A keymap action that does not decode or validate (detail = its index in the request).
    BadAction = 13,
    /// Layer index beyond the layer count (or the base layer where it cannot be changed).
    BadLayer = 14,
    /// Protocol 6, the brain: none fitted (firmware without `brain`), or it is not answering.
    NoBrain = 15,
    /// Not now (a buffer full, a step in flight): send the same report again.
    Busy = 16,
    /// The brain refused the step (its `link::ack` code follows the status).
    BrainRefused = 17,
    /// The brain did not answer in time.
    Timeout = 18,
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
            11 => Self::BadExtras,
            12 => Self::Overridden,
            13 => Self::BadAction,
            14 => Self::BadLayer,
            15 => Self::NoBrain,
            16 => Self::Busy,
            17 => Self::BrainRefused,
            18 => Self::Timeout,
            _ => return None,
        })
    }
}

/// Which keys a `SetKeyParams` covers: bit k of the bitmap = key index k (one key, a list and all keys are all just
/// bitmaps).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target(pub [u8; BITMAP_BYTES]);

impl Target {
    /// A selection of the listed key indices (those at or beyond `NUM_KEYS` are left out).
    pub fn keys(list: &[usize]) -> Self {
        let mut m = [0u8; BITMAP_BYTES];
        for &k in list.iter().filter(|&&k| k < NUM_KEYS) {
            m[k / 8] |= 1 << (k % 8);
        }
        Self(m)
    }

    /// Every key.
    pub fn all() -> Self {
        let all: [usize; NUM_KEYS] = core::array::from_fn(|i| i);
        Self::keys(&all)
    }

    /// `BadKey` for an empty selection or bits set beyond the last key.
    pub fn check(&self) -> Result<(), Status> {
        let mut probe = [0usize; NUM_KEYS];
        let n = self.indices(&mut probe);
        let bits: u32 = self.0.iter().map(|x| x.count_ones()).sum();
        if n == 0 || n as u32 != bits {
            return Err(Status::BadKey);
        }
        Ok(())
    }

    /// The key indices selected, ascending; returns how many were written to `out`. Indices at or beyond
    /// `NUM_KEYS` are ignored.
    pub fn indices(&self, out: &mut [usize; NUM_KEYS]) -> usize {
        let mut n = 0;
        for k in 0..NUM_KEYS {
            if self.0[k / 8] & (1 << (k % 8)) != 0 {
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
    /// Finish and write the page to flash. `partial`: keys that never registered are stored as disabled instead of
    /// refusing the page (`detail` of the answer = how many).
    CalSave {
        partial: bool,
    },
    CalAbort,
    /// The partial save: end a calibration early and keep what finished (`calib::keep_measured`): every key's rest
    /// once the rest phase is done, the bottom of each key pressed and leant on (`Calibrator::key_leant`); every other
    /// key keeps its calibration (or keeps learning). `Ack` `Ok` with detail = keys with a new rest << 8 | keys with a
    /// new bottom (0 when nothing changed, nothing written); `WrongPhase` before the rest phase has finished (the run
    /// goes on); `FlashError`. `CalAbort` still discards the run.
    CalSaveDone,
    /// Erase the stored calibration (the board falls back to power-up rest levels).
    CalReset,
    /// Reboot into the DFU bootloader.
    Bootloader,
    /// Protocol version, slot count, active slot.
    ProfileInfo,
    /// Make a slot the active profile at the start of the next scan. RAM only.
    ActivateProfile {
        slot: u8,
        /// The switch follows a window or focus change on the host: it ends the on-board override (byte 2 bit 0).
        focus: bool,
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
    /// Write a slot (and the currently active slot as the boot slot, gaming counting as typing) to flash. With
    /// `SaveGamingBoot`, the only command that writes the profile page.
    SaveProfile {
        slot: u8,
    },
    /// `SaveProfile` of the gaming slot that also makes it the boot slot (byte 2 = 1): the owner asked for it by
    /// name. Nothing else ever boots into gaming.
    SaveGamingBoot,
    /// Reset a slot to its named default. RAM only.
    LoadDefaults {
        slot: u8,
    },
    /// WASD mode, the four WASD keys, their map and the tap length of a slot.
    GetExtras {
        slot: u8,
    },
    /// Set them. RAM only. The mode takes effect at the start of the next scan, with every WASD output released
    /// first; only the gaming slot's mode ever runs (`engine::Engine::wasd_runs`), another slot's is stored and ignored. `map` is byte 9 (a request from before the map has none and sets `stick`). `stick` is byte 10: 0
    /// keeps the slot's stick SOCD (a request from before it), 1 + `StickSocd` sets it.
    SetExtras {
        slot: u8,
        mode: WasdMode,
        wasd: WasdKeys,
        tap_hold: u16,
        map: WasdMap,
        stick: Option<StickSocd>,
    },
    /// Depth bind `index` of a slot.
    GetBind {
        slot: u8,
        index: u8,
    },
    /// Set depth bind `index` (a bind without the enabled flag is an empty slot). RAM only.
    SetBind {
        slot: u8,
        index: u8,
        bind: DepthBind,
    },
    /// The gaming slot to the next WASD mode, whichever slot is active (what Fn + G does: digital, analog, Rocket
    /// League, digital ...). Answers with the new `extras::WasdState` in `detail` (0 digital, 1 analog, 2 rocket).
    ToggleWasd,
    /// Depth-aware stroke settings of a slot.
    GetStroke {
        slot: u8,
    },
    /// Set the parameters (not the reach; RAM only). `reset`: the steno path forgets what it learned.
    SetStroke {
        slot: u8,
        cfg: DepthStrokeCfg,
        reset: bool,
    },
    /// Reach (percent of travel) of keys `first ..` of a slot, `REACH_CHUNK` at a time.
    GetReach {
        slot: u8,
        first: u8,
    },
    /// Set reach of keys `first .. first + count` (RAM only).
    SetReach {
        slot: u8,
        first: u8,
        count: u8,
        values: [u8; REACH_CHUNK],
    },
    /// Depth stream on its own interface: every `every`-th scan becomes a frame, 0 = off (`stream`).
    Stream {
        every: u16,
    },
    /// Read-only measurement mode (`debug`): configure it; enabling clears its rings and counters.
    DebugConfig(DebugConfig),
    /// The measurement counters.
    DebugStatus,
    /// Take up to a report's worth of records out of one ring.
    DebugDrain {
        kind: DrainKind,
    },
    /// Fault page `page` (0: faults and counters, 1: bus, SOF lock, suspend, saves, 2: the LED chain, 3: the
    /// USB power budget, 4: the scan loop's timing, 5: the executor tasks' polls). A firmware without a page answers
    /// `BadArgument`.
    Diag {
        page: u8,
    },
    /// The suspend policy: `Some` sets it (RAM only), `None` reads it; the answer is an `Ack` with the policy in
    /// `detail`.
    SuspendPolicy {
        policy: Option<crate::suspend::Policy>,
    },
    /// What keys `first .. first + KEYS_PER_LEARN` learned (no calibration page).
    LearnStatus {
        first: u8,
    },
    /// Wipe the calibration (locked in or manual) of one key, or of every key (`None`, the same as `CalReset`): back
    /// to learning, stored. Answered by an `Ack` (`FlashError` if the store could not be written; RAM changed anyway).
    CalWipe {
        key: Option<u8>,
    },
    /// Keys with no switch fitted (protocol 10). Set (`clear` false): the selected keys get the fixed calibration
    /// `calib::no_switch_cal(rest_mv, bottom_mv, 3V3A)` and are stored at once; refused (`BadKey`, detail = the key,
    /// nothing changed) when a key reads within `calib::NO_SWITCH_MARGIN` of that rest or past it toward the bottom,
    /// unless `force`; `BadArgument` when the two voltages make no plausible entry; `WrongPhase` while a calibration
    /// runs. Clear: the selected keys that have no switch go back to learning from their reading now (a switch was
    /// fitted), stored. Answered by an `Ack` whose detail is the number of keys changed.
    ///
    /// Wire: byte 1 bit 0 = clear, bit 1 = force (other bits refused), bytes 2-3 rest mV, 4-5 bottom mV (ignored by a
    /// clear), bytes 6.. the key bitmap (as `SetKeyParams`).
    CalNoSwitch {
        clear: bool,
        force: bool,
        rest_mv: u16,
        bottom_mv: u16,
        target: Target,
    },
}

/// Offset of the key bitmap in a `CalNoSwitch` request.
const NO_SWITCH_TARGET_AT: usize = 6;
/// Offset of the key parameters in a `SetKeyParams` request, and of the key index or bitmap after them.
const SET_PARAMS_AT: usize = 3;
const SET_TARGET_AT: usize = SET_PARAMS_AT + KEY_PARAMS_LEN;

impl Request {
    /// The request only reads the board's state: answering it changes nothing a scan stage reads, so the scan's
    /// passes go on resting through it (`rest::Probe::epoch`). A host that polls the key status a thousand times a
    /// second (as the WebHID page does while it is connected; `lykboard-calib` asks too, keymux never) otherwise made
    /// every eighth pass run in full. Every arm of the handlers for these takes the state by `&` or only copies out
    /// of it (`common/tests/service.rs`).
    pub const fn reads_only(&self) -> bool {
        matches!(
            self,
            Self::Info
                | Self::KeyStatus { .. }
                | Self::ProfileInfo
                | Self::GetProfile { .. }
                | Self::GetSocd { .. }
                | Self::GetExtras { .. }
                | Self::GetBind { .. }
                | Self::GetStroke { .. }
                | Self::LearnStatus { .. }
        )
    }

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
            Self::CalSave { partial } => {
                b[1] = u8::from(partial);
                cmd::CAL_SAVE
            }
            Self::CalAbort => cmd::CAL_ABORT,
            Self::CalSaveDone => cmd::CAL_SAVE_DONE,
            Self::CalReset => cmd::CAL_RESET,
            Self::Bootloader => cmd::BOOTLOADER,
            Self::ProfileInfo => cmd::PROFILE_INFO,
            Self::ActivateProfile { slot, focus } => {
                b[1] = slot;
                b[2] = u8::from(focus);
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
                b[SET_TARGET_AT..SET_TARGET_AT + BITMAP_BYTES].copy_from_slice(&target.0);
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
            Self::SaveGamingBoot => {
                b[1] = crate::service::GAMING as u8;
                b[2] = 1;
                cmd::SAVE_PROFILE
            }
            Self::LoadDefaults { slot } => {
                b[1] = slot;
                cmd::LOAD_DEFAULTS
            }
            Self::GetExtras { slot } => {
                b[1] = slot;
                cmd::GET_EXTRAS
            }
            Self::SetExtras {
                slot,
                mode,
                wasd,
                tap_hold,
                map,
                stick,
            } => {
                b[1] = slot;
                b[2] = mode as u8;
                b[3..7].copy_from_slice(&wasd);
                put16(&mut b, 7, tap_hold);
                b[9] = map.0;
                b[10] = stick.map_or(0, |s| s as u8 + 1);
                cmd::SET_EXTRAS
            }
            Self::GetBind { slot, index } => {
                b[1] = slot;
                b[2] = index;
                cmd::GET_BIND
            }
            Self::SetBind { slot, index, bind } => {
                b[1] = slot;
                b[2] = index;
                b[3..3 + crate::extras::BIND_LEN].copy_from_slice(&bind.encode());
                cmd::SET_BIND
            }
            Self::ToggleWasd => cmd::TOGGLE_WASD,
            Self::GetStroke { slot } => {
                b[1] = slot;
                cmd::GET_STROKE
            }
            Self::SetStroke { slot, cfg, reset } => {
                b[1] = slot;
                b[2..2 + PARAMS_LEN].copy_from_slice(&cfg.encode_params());
                b[2 + PARAMS_LEN] = u8::from(reset);
                cmd::SET_STROKE
            }
            Self::GetReach { slot, first } => {
                b[1] = slot;
                b[2] = first;
                cmd::GET_REACH
            }
            Self::SetReach {
                slot,
                first,
                count,
                values,
            } => {
                b[1] = slot;
                b[2] = first;
                b[3] = count;
                b[4..4 + REACH_CHUNK].copy_from_slice(&values);
                cmd::SET_REACH
            }
            Self::Stream { every } => {
                put16(&mut b, 1, every);
                cmd::STREAM
            }
            Self::DebugConfig(c) => {
                b[1] = u8::from(c.enable) | (u8::from(c.stamps) << 1);
                (b[2], b[3]) = match c.select {
                    Select::None => (0, 0),
                    Select::One(k) => (1, k),
                    Select::All => (2, 0),
                };
                b[4] = c.decimate;
                cmd::DEBUG_CONFIG
            }
            Self::DebugStatus => cmd::DEBUG_STATUS,
            Self::Diag { page } => {
                b[1] = page;
                cmd::DIAG
            }
            Self::SuspendPolicy { policy } => {
                b[1] = policy.map_or(0xFF, |p| p as u8);
                cmd::SUSPEND_POLICY
            }
            Self::DebugDrain { kind } => {
                b[1] = kind as u8;
                cmd::DEBUG_DRAIN
            }
            Self::LearnStatus { first } => {
                b[1] = first;
                cmd::LEARN_STATUS
            }
            Self::CalWipe { key } => {
                b[1] = key.unwrap_or(0xFF);
                cmd::CAL_WIPE
            }
            Self::CalNoSwitch {
                clear,
                force,
                rest_mv,
                bottom_mv,
                target,
            } => {
                b[1] = u8::from(clear) | (u8::from(force) << 1);
                put16(&mut b, 2, rest_mv);
                put16(&mut b, 4, bottom_mv);
                b[NO_SWITCH_TARGET_AT..NO_SWITCH_TARGET_AT + BITMAP_BYTES]
                    .copy_from_slice(&target.0);
                cmd::CAL_NO_SWITCH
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
        let bind_index = || {
            let i = at(2)?;
            if (i as usize) < MAX_BINDS {
                Ok(i)
            } else {
                Err(Status::BadArgument)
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
            cmd::CAL_SAVE => Self::CalSave {
                partial: match b.get(1) {
                    None | Some(0) => false,
                    Some(1) => true,
                    Some(_) => return Err(Status::BadArgument),
                },
            },
            cmd::CAL_ABORT => Self::CalAbort,
            cmd::CAL_SAVE_DONE => Self::CalSaveDone,
            cmd::CAL_RESET => Self::CalReset,
            cmd::BOOTLOADER => Self::Bootloader,
            cmd::PROFILE_INFO => Self::ProfileInfo,
            cmd::ACTIVATE_PROFILE => Self::ActivateProfile {
                slot: slot()?,
                focus: match b.get(2) {
                    None | Some(0) => false,
                    Some(1) => true,
                    Some(_) => return Err(Status::BadArgument),
                },
            },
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
                if mask & (field::ALL | field::TUNE) == 0 {
                    return Err(Status::BadArgument);
                }
                let params = b
                    .get(SET_PARAMS_AT..SET_TARGET_AT)
                    .and_then(KeyParams::decode)
                    .ok_or(Status::BadArgument)?;
                let mut bitmap = [0u8; BITMAP_BYTES];
                bitmap.copy_from_slice(
                    b.get(SET_TARGET_AT..SET_TARGET_AT + BITMAP_BYTES)
                        .ok_or(Status::BadArgument)?,
                );
                let target = Target(bitmap);
                target.check()?;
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
            cmd::GET_EXTRAS => Self::GetExtras { slot: slot()? },
            cmd::SET_EXTRAS => {
                let s = slot()?;
                let mode = WasdMode::from_u8(at(2)?).ok_or(Status::BadArgument)?;
                let wasd: WasdKeys = [at(3)?, at(4)?, at(5)?, at(6)?];
                let tap_hold = u16::from_le_bytes([at(7)?, at(8)?]);
                crate::extras::Extras::validate_wasd(&wasd, tap_hold)
                    .map_err(|_| Status::BadExtras)?;
                Self::SetExtras {
                    slot: s,
                    mode,
                    wasd,
                    tap_hold,
                    map: WasdMap(b.get(9).copied().unwrap_or(0)),
                    stick: match b.get(10).copied().unwrap_or(0) {
                        0 => None,
                        v => Some(StickSocd::from_u8(v - 1).ok_or(Status::BadArgument)?),
                    },
                }
            }
            cmd::GET_BIND => Self::GetBind {
                slot: slot()?,
                index: bind_index()?,
            },
            cmd::SET_BIND => {
                let s = slot()?;
                let index = bind_index()?;
                let bind = b
                    .get(3..)
                    .and_then(DepthBind::decode)
                    .ok_or(Status::BadArgument)?;
                bind.validate().map_err(|_| Status::BadExtras)?;
                Self::SetBind {
                    slot: s,
                    index,
                    bind,
                }
            }
            cmd::TOGGLE_WASD => Self::ToggleWasd,
            cmd::GET_STROKE => Self::GetStroke { slot: slot()? },
            cmd::SET_STROKE => {
                let s = slot()?;
                let cfg = b
                    .get(2..)
                    .and_then(|p| DepthStrokeCfg::OFF.decode_params(p))
                    .ok_or(Status::BadExtras)?;
                let reset = match at(2 + PARAMS_LEN)? {
                    0 => false,
                    1 => true,
                    _ => return Err(Status::BadArgument),
                };
                Self::SetStroke {
                    slot: s,
                    cfg,
                    reset,
                }
            }
            cmd::GET_REACH => Self::GetReach {
                slot: slot()?,
                first: key(2)?,
            },
            cmd::SET_REACH => {
                let s = slot()?;
                let first = key(2)?;
                let count = at(3)?;
                if count as usize > REACH_CHUNK || first as usize + count as usize > NUM_KEYS {
                    return Err(Status::BadArgument);
                }
                let mut values = [0u8; REACH_CHUNK];
                values.copy_from_slice(b.get(4..4 + REACH_CHUNK).ok_or(Status::BadArgument)?);
                if values[..count as usize].iter().any(|&v| {
                    !(crate::strokecfg::MIN_REACH..=crate::strokecfg::MAX_REACH).contains(&v)
                }) {
                    return Err(Status::BadExtras);
                }
                Self::SetReach {
                    slot: s,
                    first,
                    count,
                    values,
                }
            }
            cmd::STREAM => Self::Stream {
                every: u16::from_le_bytes([at(1)?, at(2)?]),
            },
            cmd::SAVE_PROFILE => match (slot()?, at(2)?) {
                (s, 1) if usize::from(s) == crate::service::GAMING => Self::SaveGamingBoot,
                (slot, _) => Self::SaveProfile { slot },
            },
            cmd::LOAD_DEFAULTS => Self::LoadDefaults { slot: slot()? },
            cmd::DEBUG_CONFIG => {
                let flags = at(1)?;
                if flags & !0b11 != 0 {
                    return Err(Status::BadArgument);
                }
                let select = match at(2)? {
                    0 => Select::None,
                    1 => Select::One(key(3)?),
                    2 => Select::All,
                    _ => return Err(Status::BadArgument),
                };
                let cfg = DebugConfig {
                    enable: flags & 1 != 0,
                    stamps: flags & 2 != 0,
                    select,
                    decimate: at(4)?,
                };
                cfg.validate()?;
                Self::DebugConfig(cfg)
            }
            cmd::DEBUG_STATUS => Self::DebugStatus,
            cmd::DIAG => match at(1)? {
                page @ 0..=12 => Self::Diag { page },
                _ => return Err(Status::BadArgument),
            },
            cmd::SUSPEND_POLICY => Self::SuspendPolicy {
                policy: match at(1)? {
                    0xFF => None,
                    v => Some(crate::suspend::Policy::from_u8(v).ok_or(Status::BadArgument)?),
                },
            },
            cmd::DEBUG_DRAIN => Self::DebugDrain {
                kind: DrainKind::from_u8(at(1)?).ok_or(Status::BadArgument)?,
            },
            cmd::LEARN_STATUS => match at(1)? {
                first if (first as usize) < NUM_KEYS => Self::LearnStatus { first },
                _ => return Err(Status::BadArgument),
            },
            cmd::CAL_WIPE => Self::CalWipe {
                key: match at(1)? {
                    0xFF => None,
                    k if (k as usize) < NUM_KEYS => Some(k),
                    _ => return Err(Status::BadArgument),
                },
            },
            cmd::CAL_NO_SWITCH => {
                let flags = at(1)?;
                if flags & !0b11 != 0 {
                    return Err(Status::BadArgument);
                }
                let mut bitmap = [0u8; BITMAP_BYTES];
                bitmap.copy_from_slice(
                    b.get(NO_SWITCH_TARGET_AT..NO_SWITCH_TARGET_AT + BITMAP_BYTES)
                        .ok_or(Status::BadArgument)?,
                );
                let target = Target(bitmap);
                target.check()?;
                Self::CalNoSwitch {
                    clear: flags & 1 != 0,
                    force: flags & 2 != 0,
                    rest_mv: u16::from_le_bytes([at(2)?, at(3)?]),
                    bottom_mv: u16::from_le_bytes([at(4)?, at(5)?]),
                    target,
                }
            }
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
    /// Scans that timed out since power-up (0 on a healthy board).
    pub scan_errors: u32,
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
    /// Held-down noise, peak to peak LSB; 0: not measured.
    pub noise_bottom: u16,
    pub flags: u8,
    /// Protocol 10: more flags (`flag2`), byte 13 of the entry (0 from an older board).
    pub flags2: u8,
}

/// `KeyStatus::flags2`.
pub mod flag2 {
    /// No switch fitted (`calib::KeyCalibration::NoSwitch`).
    ///
    /// `rest` and `bottom` are the fixed ones, the key reads depth 0 without a magnet and never learns. `flag::CALIBRATED` is set as well (it has a stored calibration), so
    /// an older host shows the fixed numbers.
    pub const NO_SWITCH: u8 = 1 << 0;
}

pub mod flag {
    pub const PRESSED: u8 = 1 << 0;
    pub const CALIBRATED: u8 = 1 << 1;
    pub const CLIPPING: u8 = 1 << 2;
    pub const NOISY: u8 = 1 << 3;
    /// Never types: calibrated as having no working sensor, or (no valid calibration page) its power-up rest is not
    /// one a working sensor gives (`learn::RestLimits::FIRMWARE`).
    pub const DISABLED: u8 = 1 << 4;
    /// The key is learning its range on the fly (no calibration for it) and its direction is known (`learn::Learner`).
    ///
    /// `rest` and `bottom` are the learned ones, `noise` and `noise_bottom` 0 (not measured). A spare bit of the
    /// flags byte, so the protocol version is unchanged: a host that does not know it shows the key as uncalibrated.
    ///
    /// Set from the key's first accepted press (its direction is known) on; before that the key already types with
    /// the learner's default span, `rest` is the rest level in use and `bottom` 0.
    pub const LEARNED: u8 = 1 << 5;
    /// Bits 6-7: the learner's state for a key without a calibration.
    ///
    /// `learn::LearnState`: 1 learning, 2 confident, 3 clamped; 0 for a calibrated (locked in, or calibrated by hand) or disabled key. `learn_state` reads it.
    pub const LEARN_STATE_SHIFT: u8 = 6;
    pub const LEARN_STATE_MASK: u8 = 0b11 << LEARN_STATE_SHIFT;

    /// The flag bits of a learner state.
    pub const fn learn_state_bits(state: crate::learn::LearnState) -> u8 {
        match state {
            crate::learn::LearnState::Locked => 0,
            s => (s as u8) << LEARN_STATE_SHIFT,
        }
    }

    /// The learner state in a key's flags (`None`: calibrated, disabled, or an older board).
    pub const fn learn_state(flags: u8) -> Option<crate::learn::LearnState> {
        crate::learn::LearnState::from_u8((flags & LEARN_STATE_MASK) >> LEARN_STATE_SHIFT)
    }
}

/// What one key's learner knows (`LearnStatus`).
///
/// Wire layout, `LEARN_ENTRY` bytes: state u8 (0 = disabled; `STATE_NO_SWITCH` = no switch fitted; else
/// `learn::LearnState`: 1 learning, 2 confident, 3 clamped, 4 locked), direction u8 (bits 0-1: 0 unknown, 1 rising,
/// 2 falling; bit 6: a stored or manual calibration no longer fits, presses past the actuation point did not type
/// (`misfit`); bit 7: the rest level is trusted), rest u16, span in use u16, the key's own estimate u16, accepted
/// presses since plug-in u16, rest noise u8, held-down noise u8 (both LSB peak to peak over a 9.5 ms window,
/// saturating at 255; 0 = not measured yet), spring speed u8 (thousandths of travel per ms, 80 % to 20 %; 0 = not
/// timed yet).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct LearnEntry {
    pub state: u8,
    pub way: u8,
    pub settled: bool,
    /// `learn::Learner::misfit`
    pub misfit: bool,
    pub rest: u16,
    pub span: u16,
    pub estimate: u16,
    pub presses: u16,
    pub rest_noise: u8,
    pub bottom_noise: u8,
    pub spring: u8,
}

impl LearnEntry {
    /// `state` of a key with no switch fitted (protocol 10; nothing learns it). An older host shows it as disabled.
    pub const STATE_NO_SWITCH: u8 = 5;
    pub const WAY_UNKNOWN: u8 = 0;
    pub const WAY_RISING: u8 = 1;
    pub const WAY_FALLING: u8 = 2;

    pub const fn way_code(w: crate::learn::Way) -> u8 {
        match w {
            crate::learn::Way::Unknown => Self::WAY_UNKNOWN,
            crate::learn::Way::Rising => Self::WAY_RISING,
            crate::learn::Way::Falling => Self::WAY_FALLING,
        }
    }

    /// The learned bottom reading, once the direction is known.
    pub const fn bottom(&self) -> Option<u16> {
        match self.way {
            Self::WAY_RISING => Some(self.rest.saturating_add(self.span)),
            Self::WAY_FALLING => Some(self.rest.saturating_sub(self.span)),
            _ => None,
        }
    }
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
    /// Answer to `LearnStatus`: `median` is the board's median span of the confident keys, 0 while there are too few.
    LearnStatus {
        first: u8,
        count: u8,
        median: u16,
        keys: [LearnEntry; KEYS_PER_LEARN],
    },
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
    /// `map` is byte 11 (after the bind count); a board from before the map answers 0 there: `stick`. `stick` is
    /// byte 12, 1 + `StickSocd`; a board from before stick SOCD answers 0 there (`None`: its stick is `classic`).
    Extras {
        slot: u8,
        mode: WasdMode,
        wasd: WasdKeys,
        tap_hold: u16,
        map: WasdMap,
        stick: Option<StickSocd>,
    },
    Bind {
        slot: u8,
        index: u8,
        bind: DepthBind,
    },
    Stroke {
        slot: u8,
        cfg: DepthStrokeCfg,
    },
    Reach {
        slot: u8,
        first: u8,
        count: u8,
        values: [u8; REACH_CHUNK],
    },
    DebugCounters(Counters),
    DiagFaults(DiagFaults),
    DiagBus(DiagBus),
    DiagLeds(DiagLeds),
    DiagPower(DiagPower),
    DiagScan(DiagScan),
    DiagTasks(DiagTasks),
    DiagPass(DiagPass),
    DiagRest(DiagRest),
    DiagSampler(DiagSampler),
    DiagEdge(DiagEdge),
    DiagFirst(DiagFirst),
    DiagWasd(DiagWasd),
    DiagMeter(DiagMeter),
    DebugSamples {
        count: u8,
        items: [Sample; SAMPLES_PER_DRAIN],
    },
    DebugStamps {
        count: u8,
        items: [Stamp; STAMPS_PER_DRAIN],
    },
    DebugReports {
        count: u8,
        items: [ReportStamp; REPORTS_PER_DRAIN],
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
/// Offset of the records in a `DebugDrain` answer, and the size of one sample / stamp on the wire.
const DRAIN_AT: usize = 4;
const SAMPLE_LEN: usize = 7;
const STAMP_LEN: usize = 12;

/// The status and detail to answer with for a refused profile edit.
pub const fn profile_error_status(e: ProfileError) -> (Status, u16) {
    match e {
        ProfileError::BadSlot => (Status::BadSlot, 0),
        ProfileError::BadKey(k) => (Status::BadKey, k as u16),
        ProfileError::BadParams(k, _) => (Status::BadParams, k as u16),
        ProfileError::BadPair => (Status::BadPair, 0),
        ProfileError::BadSocd => (Status::BadSocd, 0),
        ProfileError::BadExtras(_) => (Status::BadExtras, 0),
    }
}

fn put16(b: &mut [u8], o: usize, v: u16) {
    b[o..o + 2].copy_from_slice(&v.to_le_bytes());
}
fn put64(b: &mut [u8], o: usize, v: u64) {
    b[o..o + 8].copy_from_slice(&v.to_le_bytes());
}
fn put32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}
const fn get16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
const fn get64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes([
        b[o],
        b[o + 1],
        b[o + 2],
        b[o + 3],
        b[o + 4],
        b[o + 5],
        b[o + 6],
        b[o + 7],
    ])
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
                put32(&mut b, 25, i.scan_errors);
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
                    put16(&mut b, o + 10, k.noise_bottom);
                    b[o + 12] = k.flags;
                    b[o + 13] = k.flags2;
                }
            }
            Self::LearnStatus {
                first,
                count,
                median,
                keys,
            } => {
                b[0] = cmd::LEARN_STATUS;
                b[1] = Status::Ok as u8;
                b[2] = *first;
                b[3] = *count;
                put16(&mut b, 4, *median);
                for (n, k) in keys.iter().enumerate() {
                    let o = LEARN_AT + n * LEARN_ENTRY;
                    b[o] = k.state;
                    b[o + 1] = (k.way & 0b11)
                        | if k.settled { 0x80 } else { 0 }
                        | if k.misfit { 0x40 } else { 0 };
                    put16(&mut b, o + 2, k.rest);
                    put16(&mut b, o + 4, k.span);
                    put16(&mut b, o + 6, k.estimate);
                    put16(&mut b, o + 8, k.presses);
                    b[o + 10] = k.rest_noise;
                    b[o + 11] = k.bottom_noise;
                    b[o + 12] = k.spring;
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
            Self::Extras {
                slot,
                mode,
                wasd,
                tap_hold,
                map,
                stick,
            } => {
                b[0] = cmd::GET_EXTRAS;
                b[1] = Status::Ok as u8;
                b[2] = *slot;
                b[3] = *mode as u8;
                b[4..8].copy_from_slice(wasd);
                put16(&mut b, 8, *tap_hold);
                b[10] = MAX_BINDS as u8;
                b[11] = map.0;
                b[12] = stick.map_or(0, |s| s as u8 + 1);
            }
            Self::Bind { slot, index, bind } => {
                b[0] = cmd::GET_BIND;
                b[1] = Status::Ok as u8;
                b[2] = *slot;
                b[3] = *index;
                b[4..4 + crate::extras::BIND_LEN].copy_from_slice(&bind.encode());
            }
            Self::Stroke { slot, cfg } => {
                b[0] = cmd::GET_STROKE;
                b[1] = Status::Ok as u8;
                b[2] = *slot;
                b[3..3 + PARAMS_LEN].copy_from_slice(&cfg.encode_params());
            }
            Self::Reach {
                slot,
                first,
                count,
                values,
            } => {
                b[0] = cmd::GET_REACH;
                b[1] = Status::Ok as u8;
                b[2] = *slot;
                b[3] = *first;
                b[4] = *count;
                b[5..5 + REACH_CHUNK].copy_from_slice(values);
            }
            Self::DebugCounters(c) => {
                b[0] = cmd::DEBUG_STATUS;
                b[1] = Status::Ok as u8;
                put32(&mut b, 2, c.scans);
                put32(&mut b, 6, c.reports_sent);
                put32(&mut b, 10, c.missed_scans);
                put32(&mut b, 14, c.reports_overwritten);
                put32(&mut b, 18, c.dropped_samples);
                put32(&mut b, 22, c.dropped_stamps);
                put32(&mut b, 26, c.scan_min);
                put32(&mut b, 30, c.scan_max);
                put64(&mut b, 34, c.scan_sum);
                put32(&mut b, 42, c.period_min);
                put32(&mut b, 46, c.period_max);
                put64(&mut b, 50, c.period_sum);
                put32(&mut b, 58, c.cpu_hz);
            }
            Self::DiagFaults(d) => {
                b[0] = cmd::DIAG;
                b[1] = Status::Ok as u8;
                b[2] = DIAG_VERSION;
                b[3] = 0;
                put32(&mut b, 4, d.self_test.0);
                b[8] = d.reset.0;
                put16(&mut b, 9, d.vdda_mv);
                for (n, v) in d.adc_timeouts.iter().enumerate() {
                    put32(&mut b, 11 + 4 * n, *v);
                }
                put32(&mut b, 23, d.dma_restarts);
                put32(&mut b, 27, d.late_scans);
                put32(&mut b, 31, d.max_scan_cycles);
                put32(&mut b, 35, d.report_drops);
                put32(&mut b, 39, d.stack_used);
                put32(&mut b, 43, d.stack_total);
                b[47] = d.stop.0;
                b[48] = d.stop_detail;
            }
            Self::DiagLeds(d) => {
                b[0] = cmd::DIAG;
                b[1] = Status::Ok as u8;
                b[2] = DIAG_VERSION;
                b[3] = 2;
                put32(&mut b, 4, d.frames);
                put32(&mut b, 8, d.send_errors);
                put32(&mut b, 12, d.slow_sends);
                put32(&mut b, 16, d.max_send_us);
                put16(&mut b, 20, d.power_ons);
                put16(&mut b, 22, d.max_ma);
                put32(&mut b, 24, d.max_burst_nc);
                put32(&mut b, 28, d.capped);
                put32(&mut b, 32, d.burst_capped);
                put32(&mut b, 36, d.slow_wakes);
                put32(&mut b, 40, d.max_wake_us);
            }
            Self::DiagPower(d) => {
                b[0] = cmd::DIAG;
                b[1] = Status::Ok as u8;
                b[2] = DIAG_VERSION;
                b[3] = 3;
                b[4] = d.phase;
                b[5] = d.grant;
                b[6] = d.host;
                b[7] = d.flags;
                put16(&mut b, 8, d.budget_ma);
                put16(&mut b, 10, d.estimate_ma);
                b[12] = d.session;
                b[13] = d.brown_outs;
                put16(&mut b, 14, d.vdd_mv);
            }
            Self::DiagScan(d) => {
                b[0] = cmd::DIAG;
                b[1] = Status::Ok as u8;
                b[2] = DIAG_VERSION;
                b[3] = 4;
                put32(&mut b, 4, d.scans);
                put32(&mut b, 8, d.uptime_ms);
                put32(&mut b, 12, d.missed_slots);
                put32(&mut b, 16, d.late_starts);
                put16(&mut b, 20, d.period_us);
                put16(&mut b, 22, d.max_late_us);
                for (n, (m, a)) in d.max_us.iter().zip(&d.mean_q4).enumerate() {
                    put16(&mut b, 24 + 4 * n, *m);
                    put16(&mut b, 26 + 4 * n, *a);
                }
            }
            Self::DiagTasks(d) => {
                b[0] = cmd::DIAG;
                b[1] = Status::Ok as u8;
                b[2] = DIAG_VERSION;
                b[3] = 5;
                for n in 0..TASK_SLOTS {
                    b[4 + n] = d.code[n];
                    put16(&mut b, 4 + TASK_SLOTS + 4 * n, d.max_us[n]);
                    put16(&mut b, 6 + TASK_SLOTS + 4 * n, d.long[n]);
                }
            }
            Self::DiagRest(d) => {
                b[0] = cmd::DIAG;
                b[1] = Status::Ok as u8;
                b[2] = DIAG_VERSION;
                b[3] = 7;
                for (n, (m, a)) in d.max_us.iter().zip(&d.mean_q4).enumerate() {
                    put16(&mut b, 4 + 4 * n, *m);
                    put16(&mut b, 6 + 4 * n, *a);
                }
                let at = 4 + 4 * rest_part::COUNT;
                put16(&mut b, at, d.itcm_bytes);
                put32(&mut b, at + 2, d.stepped);
            }
            Self::DiagSampler(d) => {
                b[0] = cmd::DIAG;
                b[1] = Status::Ok as u8;
                b[2] = DIAG_VERSION;
                b[3] = 8;
                b[4] = d.flags;
                b[5] = d.fault_adc;
                put32(&mut b, 6, d.samples);
                put32(&mut b, 10, d.since_ms);
                put32(&mut b, 14, d.missed);
                put32(&mut b, 18, d.lost);
                put32(&mut b, 22, d.merged);
                for (n, v) in [
                    d.backlog_max,
                    d.jitter_max_q4,
                    d.chain_max_us,
                    d.chain_mean_q4,
                    d.handler_max_q4,
                    d.starts,
                    d.faults,
                    d.silences,
                ]
                .into_iter()
                .enumerate()
                {
                    put16(&mut b, 26 + 2 * n, v);
                }
                put32(&mut b, 42, d.lat_reports);
                for (n, (m, a)) in d.lat_max_us.iter().zip(&d.lat_mean_q4).enumerate() {
                    put16(&mut b, 46 + 4 * n, *m);
                    put16(&mut b, 48 + 4 * n, *a);
                }
            }
            Self::DiagEdge(d) => {
                b[0] = cmd::DIAG;
                b[1] = Status::Ok as u8;
                b[2] = DIAG_VERSION;
                b[3] = 9;
                for (n, v) in d.fifo_hist.iter().enumerate() {
                    put16(&mut b, 4 + 2 * n, *v);
                }
                let at = 4 + 2 * (FIFO_HIST_US.len() + 1);
                for (n, (m, a)) in d.stage_max_us.iter().zip(&d.stage_mean_q4).enumerate() {
                    put16(&mut b, at + 4 * n, *m);
                    put16(&mut b, at + 2 + 4 * n, *a);
                }
                let at = at + 4 * edge_stage::COUNT;
                put16(&mut b, at, d.age_max_us);
                put16(&mut b, at + 2, d.age_mean_q4);
                put16(&mut b, at + 4, d.wake_max_us);
                put16(&mut b, at + 6, d.wake_mean_q4);
                for (n, (m, a)) in d.split_max_us.iter().zip(&d.split_mean_q4).enumerate() {
                    put16(&mut b, at + 8 + 4 * n, *m);
                    put16(&mut b, at + 10 + 4 * n, *a);
                }
            }
            Self::DiagFirst(d) => {
                b[0] = cmd::DIAG;
                b[1] = Status::Ok as u8;
                b[2] = DIAG_VERSION;
                b[3] = 10;
                b[4] = d.flags;
                b[5] = d.scan_at_us;
                b[6] = d.fifo_at_us;
                b[7] = d.taken_at_us;
                put32(&mut b, 8, d.first);
                put16(&mut b, 12, d.wrong);
                put16(&mut b, 14, d.given_max_us);
                put16(&mut b, 16, d.given_mean_q4);
                put16(&mut b, 18, d.own_max_us);
                put16(&mut b, 20, d.own_mean_q4);
                for (n, v) in d.fifo_hist.iter().enumerate() {
                    put16(&mut b, 22 + 2 * n, *v);
                }
                put32(&mut b, 38, d.lead_visits);
                put16(&mut b, 42, d.sof_hz);
            }
            Self::DiagWasd(d) => {
                b[0] = cmd::DIAG;
                b[1] = Status::Ok as u8;
                b[2] = DIAG_VERSION;
                b[3] = 11;
                b[4..8].copy_from_slice(&[d.flags, d.state, d.fault, d.margin_us]);
                put16(&mut b, 8, d.arms);
                put16(&mut b, 10, d.refuted);
                for (n, v) in [d.visits, d.steps, d.edges, d.reports, d.taken, d.late]
                    .into_iter()
                    .enumerate()
                {
                    put32(&mut b, 12 + 4 * n, v);
                }
                put16(&mut b, 36, d.visit_max_q4);
                put16(&mut b, 38, d.visit_mean_q4);
                put16(&mut b, 40, d.work_us);
                put16(&mut b, 42, d.skipped);
                put16(&mut b, 44, d.off_q4 as u16);
                put16(&mut b, 46, d.healed);
                put16(&mut b, 48, d.behind);
            }
            Self::DiagMeter(d) => {
                b[0] = cmd::DIAG;
                b[1] = Status::Ok as u8;
                b[2] = DIAG_VERSION;
                b[3] = 12;
                put16(&mut b, 4, d.alone);
                put16(&mut b, 6 + 2 * TIMED_LEN, d.socd);
                for (at, t) in [(6, &d.press), (6 + TIMED_LEN, &d.release)] {
                    put16(&mut b, at, t.n);
                    put32(&mut b, at + 2, t.sum as u32);
                    put16(&mut b, at + 6, t.min as u16);
                    put16(&mut b, at + 8, t.max as u16);
                    for (n, v) in t.hist.iter().enumerate() {
                        put16(&mut b, at + 10 + 2 * n, *v);
                    }
                }
            }
            Self::DiagPass(d) => {
                b[0] = cmd::DIAG;
                b[1] = Status::Ok as u8;
                b[2] = DIAG_VERSION;
                b[3] = 6;
                put32(&mut b, 4, d.rested);
                put32(&mut b, 8, d.full);
                for (n, (m, a)) in d.max_us.iter().zip(&d.mean_q4).enumerate() {
                    put16(&mut b, 12 + 4 * n, *m);
                    put16(&mut b, 14 + 4 * n, *a);
                }
                let at = 12 + 4 * pass_phase::COUNT;
                b[at] = d.cpu;
                b[at + 1] = d.flash_latency;
                b[at + 2] = d.icache_kb;
                b[at + 3] = d.dcache_kb;
                put16(&mut b, at + 4, d.hclk_mhz);
                put32(&mut b, at + 6, d.cycles_per_ms);
                for (n, v) in d.led_max_us.iter().enumerate() {
                    put16(&mut b, at + 10 + 2 * n, *v);
                }
            }
            Self::DiagBus(d) => {
                b[0] = cmd::DIAG;
                b[1] = Status::Ok as u8;
                b[2] = DIAG_VERSION;
                b[3] = 1;
                put32(&mut b, 4, d.otg_id);
                b[8] = d.phy;
                b[9] = d.speed;
                b[10] = d.suspend_policy;
                b[11] = d.suspend_flags;
                put16(&mut b, 12, d.suspends);
                put16(&mut b, 14, d.resumes);
                put16(&mut b, 16, d.bus_resets);
                put16(&mut b, 18, d.remote_wakeups);
                b[20] = d.sof_state;
                put32(&mut b, 21, d.sof_sofs);
                put16(&mut b, 25, d.sof_locks);
                put16(&mut b, 27, d.sof_losses);
                put16(&mut b, 29, d.sof_peak_err);
                put16(&mut b, 31, d.sof_mean_err_q8);
                put16(&mut b, 33, d.sof_ppm as u16);
                put32(&mut b, 35, d.save_last_us);
                put32(&mut b, 39, d.save_max_us);
                put16(&mut b, 43, d.saves);
            }
            Self::DebugSamples { count, items } => {
                b[0] = cmd::DEBUG_DRAIN;
                b[1] = Status::Ok as u8;
                b[2] = DrainKind::Samples as u8;
                b[3] = *count;
                for (n, s) in items.iter().enumerate() {
                    let o = DRAIN_AT + n * SAMPLE_LEN;
                    put32(&mut b, o, s.seq);
                    b[o + 4] = s.key;
                    put16(&mut b, o + 5, s.raw);
                }
            }
            Self::DebugStamps { count, items } => {
                b[0] = cmd::DEBUG_DRAIN;
                b[1] = Status::Ok as u8;
                b[2] = DrainKind::Stamps as u8;
                b[3] = *count;
                for (n, s) in items.iter().enumerate() {
                    let o = DRAIN_AT + n * STAMP_LEN;
                    put32(&mut b, o, s.seq);
                    put32(&mut b, o + 4, s.start);
                    put32(&mut b, o + 8, s.end);
                }
            }
            Self::DebugReports { count, items } => {
                b[0] = cmd::DEBUG_DRAIN;
                b[1] = Status::Ok as u8;
                b[2] = DrainKind::Reports as u8;
                b[3] = *count;
                for (n, s) in items.iter().enumerate() {
                    let o = DRAIN_AT + n * STAMP_LEN;
                    put32(&mut b, o, s.scan_seq);
                    put32(&mut b, o + 4, s.scan_end);
                    put32(&mut b, o + 8, s.sent);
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
                    scan_errors: get32(b, 25),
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
                        noise_bottom: get16(b, o + 10),
                        flags: b[o + 12],
                        flags2: b[o + 13],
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
            cmd::GET_EXTRAS => Self::Extras {
                slot: b[2],
                mode: WasdMode::from_u8(b[3])?,
                wasd: [b[4], b[5], b[6], b[7]],
                tap_hold: get16(b, 8),
                map: WasdMap(b.get(11).copied().unwrap_or(0)),
                // 0: a board from before stick SOCD (or a value this host does not know)
                stick: b
                    .get(12)
                    .copied()
                    .and_then(|v| StickSocd::from_u8(v.checked_sub(1)?)),
            },
            cmd::GET_BIND => Self::Bind {
                slot: b[2],
                index: b[3],
                bind: DepthBind::decode(&b[4..])?,
            },
            cmd::GET_STROKE => Self::Stroke {
                slot: b[2],
                cfg: DepthStrokeCfg::OFF.decode_params(&b[3..])?,
            },
            cmd::GET_REACH => {
                let mut values = [0u8; REACH_CHUNK];
                values.copy_from_slice(b.get(5..5 + REACH_CHUNK)?);
                Self::Reach {
                    slot: b[2],
                    first: b[3],
                    count: b[4],
                    values,
                }
            }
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
            cmd::DEBUG_STATUS => Self::DebugCounters(Counters {
                scans: get32(b, 2),
                reports_sent: get32(b, 6),
                missed_scans: get32(b, 10),
                reports_overwritten: get32(b, 14),
                dropped_samples: get32(b, 18),
                dropped_stamps: get32(b, 22),
                scan_min: get32(b, 26),
                scan_max: get32(b, 30),
                scan_sum: get64(b, 34),
                period_min: get32(b, 42),
                period_max: get32(b, 46),
                period_sum: get64(b, 50),
                cpu_hz: get32(b, 58),
            }),
            cmd::DIAG => {
                if b[2] != DIAG_VERSION {
                    return None;
                }
                match b[3] {
                    0 => Self::DiagFaults(DiagFaults {
                        self_test: SelfTest(get32(b, 4)),
                        reset: ResetCause(b[8]),
                        vdda_mv: get16(b, 9),
                        adc_timeouts: [get32(b, 11), get32(b, 15), get32(b, 19)],
                        dma_restarts: get32(b, 23),
                        late_scans: get32(b, 27),
                        max_scan_cycles: get32(b, 31),
                        report_drops: get32(b, 35),
                        stack_used: get32(b, 39),
                        stack_total: get32(b, 43),
                        stop: StopReason(b[47]),
                        stop_detail: b[48],
                    }),
                    1 => Self::DiagBus(DiagBus {
                        otg_id: get32(b, 4),
                        phy: b[8],
                        speed: b[9],
                        suspend_policy: b[10],
                        suspend_flags: b[11],
                        suspends: get16(b, 12),
                        resumes: get16(b, 14),
                        bus_resets: get16(b, 16),
                        remote_wakeups: get16(b, 18),
                        sof_state: b[20],
                        sof_sofs: get32(b, 21),
                        sof_locks: get16(b, 25),
                        sof_losses: get16(b, 27),
                        sof_peak_err: get16(b, 29),
                        sof_mean_err_q8: get16(b, 31),
                        sof_ppm: get16(b, 33) as i16,
                        save_last_us: get32(b, 35),
                        save_max_us: get32(b, 39),
                        saves: get16(b, 43),
                    }),
                    2 => Self::DiagLeds(DiagLeds {
                        frames: get32(b, 4),
                        send_errors: get32(b, 8),
                        slow_sends: get32(b, 12),
                        max_send_us: get32(b, 16),
                        power_ons: get16(b, 20),
                        max_ma: get16(b, 22),
                        max_burst_nc: get32(b, 24),
                        capped: get32(b, 28),
                        burst_capped: get32(b, 32),
                        slow_wakes: get32(b, 36),
                        max_wake_us: get32(b, 40),
                    }),
                    3 => Self::DiagPower(DiagPower {
                        phase: b[4],
                        grant: b[5],
                        host: b[6],
                        flags: b[7],
                        budget_ma: get16(b, 8),
                        estimate_ma: get16(b, 10),
                        session: b[12],
                        brown_outs: b[13],
                        vdd_mv: get16(b, 14),
                    }),
                    4 => Self::DiagScan(DiagScan {
                        scans: get32(b, 4),
                        uptime_ms: get32(b, 8),
                        missed_slots: get32(b, 12),
                        late_starts: get32(b, 16),
                        period_us: get16(b, 20),
                        max_late_us: get16(b, 22),
                        max_us: core::array::from_fn(|n| get16(b, 24 + 4 * n)),
                        mean_q4: core::array::from_fn(|n| get16(b, 26 + 4 * n)),
                    }),
                    5 => Self::DiagTasks(DiagTasks {
                        code: core::array::from_fn(|n| b[4 + n]),
                        max_us: core::array::from_fn(|n| get16(b, 4 + TASK_SLOTS + 4 * n)),
                        long: core::array::from_fn(|n| get16(b, 6 + TASK_SLOTS + 4 * n)),
                    }),
                    9 => {
                        let stages = 4 + 2 * (FIFO_HIST_US.len() + 1);
                        let at = stages + 4 * edge_stage::COUNT;
                        Self::DiagEdge(DiagEdge {
                            fifo_hist: core::array::from_fn(|n| get16(b, 4 + 2 * n)),
                            stage_max_us: core::array::from_fn(|n| get16(b, stages + 4 * n)),
                            stage_mean_q4: core::array::from_fn(|n| get16(b, stages + 2 + 4 * n)),
                            age_max_us: get16(b, at),
                            age_mean_q4: get16(b, at + 2),
                            wake_max_us: get16(b, at + 4),
                            wake_mean_q4: get16(b, at + 6),
                            split_max_us: core::array::from_fn(|n| get16(b, at + 8 + 4 * n)),
                            split_mean_q4: core::array::from_fn(|n| get16(b, at + 10 + 4 * n)),
                        })
                    }
                    10 => Self::DiagFirst(DiagFirst {
                        flags: b[4],
                        scan_at_us: b[5],
                        fifo_at_us: b[6],
                        taken_at_us: b[7],
                        first: get32(b, 8),
                        wrong: get16(b, 12),
                        given_max_us: get16(b, 14),
                        given_mean_q4: get16(b, 16),
                        own_max_us: get16(b, 18),
                        own_mean_q4: get16(b, 20),
                        fifo_hist: core::array::from_fn(|n| get16(b, 22 + 2 * n)),
                        lead_visits: get32(b, 38),
                        sof_hz: get16(b, 42),
                    }),
                    11 => Self::DiagWasd(DiagWasd {
                        flags: b[4],
                        state: b[5],
                        fault: b[6],
                        margin_us: b[7],
                        arms: get16(b, 8),
                        refuted: get16(b, 10),
                        visits: get32(b, 12),
                        steps: get32(b, 16),
                        edges: get32(b, 20),
                        reports: get32(b, 24),
                        taken: get32(b, 28),
                        late: get32(b, 32),
                        visit_max_q4: get16(b, 36),
                        visit_mean_q4: get16(b, 38),
                        work_us: get16(b, 40),
                        skipped: get16(b, 42),
                        off_q4: get16(b, 44) as i16,
                        healed: get16(b, 46),
                        behind: get16(b, 48),
                    }),
                    12 => {
                        let timed = |at: usize| crate::wasd_meter::Timed {
                            n: get16(b, at),
                            sum: get32(b, at + 2) as i32,
                            min: get16(b, at + 6) as i16,
                            max: get16(b, at + 8) as i16,
                            hist: core::array::from_fn(|n| get16(b, at + 10 + 2 * n)),
                        };
                        Self::DiagMeter(DiagMeter {
                            alone: get16(b, 4),
                            socd: get16(b, 6 + 2 * TIMED_LEN),
                            press: timed(6),
                            release: timed(6 + TIMED_LEN),
                        })
                    }
                    8 => Self::DiagSampler(DiagSampler {
                        flags: b[4],
                        fault_adc: b[5],
                        samples: get32(b, 6),
                        since_ms: get32(b, 10),
                        missed: get32(b, 14),
                        lost: get32(b, 18),
                        merged: get32(b, 22),
                        backlog_max: get16(b, 26),
                        jitter_max_q4: get16(b, 28),
                        chain_max_us: get16(b, 30),
                        chain_mean_q4: get16(b, 32),
                        handler_max_q4: get16(b, 34),
                        starts: get16(b, 36),
                        faults: get16(b, 38),
                        silences: get16(b, 40),
                        lat_reports: get32(b, 42),
                        lat_max_us: core::array::from_fn(|n| get16(b, 46 + 4 * n)),
                        lat_mean_q4: core::array::from_fn(|n| get16(b, 48 + 4 * n)),
                    }),
                    7 => {
                        let at = 4 + 4 * rest_part::COUNT;
                        Self::DiagRest(DiagRest {
                            max_us: core::array::from_fn(|n| get16(b, 4 + 4 * n)),
                            mean_q4: core::array::from_fn(|n| get16(b, 6 + 4 * n)),
                            itcm_bytes: get16(b, at),
                            stepped: get32(b, at + 2),
                        })
                    }
                    6 => {
                        let at = 12 + 4 * pass_phase::COUNT;
                        Self::DiagPass(DiagPass {
                            rested: get32(b, 4),
                            full: get32(b, 8),
                            max_us: core::array::from_fn(|n| get16(b, 12 + 4 * n)),
                            mean_q4: core::array::from_fn(|n| get16(b, 14 + 4 * n)),
                            cpu: b[at],
                            flash_latency: b[at + 1],
                            icache_kb: b[at + 2],
                            dcache_kb: b[at + 3],
                            hclk_mhz: get16(b, at + 4),
                            cycles_per_ms: get32(b, at + 6),
                            led_max_us: core::array::from_fn(|n| get16(b, at + 10 + 2 * n)),
                        })
                    }
                    _ => return None,
                }
            }
            cmd::LEARN_STATUS => {
                let count = b[3];
                if count as usize > KEYS_PER_LEARN {
                    return None;
                }
                let mut keys = [LearnEntry::default(); KEYS_PER_LEARN];
                for (n, k) in keys.iter_mut().enumerate() {
                    let o = LEARN_AT + n * LEARN_ENTRY;
                    *k = LearnEntry {
                        state: b[o],
                        way: b[o + 1] & 0b11,
                        settled: b[o + 1] & 0x80 != 0,
                        misfit: b[o + 1] & 0x40 != 0,
                        rest: get16(b, o + 2),
                        span: get16(b, o + 4),
                        estimate: get16(b, o + 6),
                        presses: get16(b, o + 8),
                        rest_noise: b[o + 10],
                        bottom_noise: b[o + 11],
                        spring: b[o + 12],
                    };
                }
                Self::LearnStatus {
                    first: b[2],
                    count,
                    median: get16(b, 4),
                    keys,
                }
            }
            cmd::DEBUG_DRAIN => {
                let count = b[3];
                match DrainKind::from_u8(b[2])? {
                    DrainKind::Samples => {
                        if count as usize > SAMPLES_PER_DRAIN {
                            return None;
                        }
                        let mut items = [Sample::default(); SAMPLES_PER_DRAIN];
                        for (n, s) in items.iter_mut().enumerate() {
                            let o = DRAIN_AT + n * SAMPLE_LEN;
                            *s = Sample {
                                seq: get32(b, o),
                                key: b[o + 4],
                                raw: get16(b, o + 5),
                            };
                        }
                        Self::DebugSamples { count, items }
                    }
                    DrainKind::Stamps => {
                        if count as usize > STAMPS_PER_DRAIN {
                            return None;
                        }
                        let mut items = [Stamp::default(); STAMPS_PER_DRAIN];
                        for (n, s) in items.iter_mut().enumerate() {
                            let o = DRAIN_AT + n * STAMP_LEN;
                            *s = Stamp {
                                seq: get32(b, o),
                                start: get32(b, o + 4),
                                end: get32(b, o + 8),
                            };
                        }
                        Self::DebugStamps { count, items }
                    }
                    DrainKind::Reports => {
                        if count as usize > REPORTS_PER_DRAIN {
                            return None;
                        }
                        let mut items = [ReportStamp::default(); REPORTS_PER_DRAIN];
                        for (n, s) in items.iter_mut().enumerate() {
                            let o = DRAIN_AT + n * STAMP_LEN;
                            *s = ReportStamp {
                                scan_seq: get32(b, o),
                                scan_end: get32(b, o + 4),
                                sent: get32(b, o + 8),
                            };
                        }
                        Self::DebugReports { count, items }
                    }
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
    assert!(LEARN_AT + KEYS_PER_LEARN * LEARN_ENTRY <= REPORT_LEN);
    assert!(12 + BITMAP_BYTES <= REPORT_LEN);
    assert!(NUM_KEYS <= 255);
    assert!(PROFILE_KEYS_AT + KEYS_PER_PROFILE_READ * KEY_PARAMS_LEN <= REPORT_LEN);
    assert!(SET_TARGET_AT + BITMAP_BYTES <= REPORT_LEN);
    assert!(NUM_SLOTS <= 255 && MAX_SOCD_PAIRS <= 255);
    assert!(DRAIN_AT + SAMPLES_PER_DRAIN * SAMPLE_LEN <= REPORT_LEN);
    assert!(DRAIN_AT + STAMPS_PER_DRAIN * STAMP_LEN <= REPORT_LEN);
    assert!(DRAIN_AT + REPORTS_PER_DRAIN * STAMP_LEN <= REPORT_LEN);
    assert!(58 + 4 <= REPORT_LEN);
};
