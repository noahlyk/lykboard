//! Vendor protocol version 5: keymaps, layers, mod-tap settings, key modes, tap statistics, the stream's activity
//! filter, the host heartbeat, and events the board sends without being asked.
//!
//! Same framing as `protocol` (64-byte reports, byte 0 = command, answers `[cmd, status, ...]`, little endian). The
//! app decodes a report with `protocol::Request` first and with this module's `Request` when that says
//! `UnknownCommand`.
//!
//! Command ids (`cmd`): 0x61-0x6F requests. **0x70-0x7F are events**: reports the board sends on its own (byte 1 =
//! 0); a host reading answers skips them. **0x80-0xBF are reserved for the steno / tag-team messages** (two-chip
//! link, keymux handshake); nothing here uses them.

use crate::engine::HostWasd;
use crate::extras::{WasdMap, WasdMode};
use crate::keymap::{Action, Keyboard};
use crate::keymaps::{KeyMode, Keymap, MT_LEN, MtSettings, NUM_LAYERS};
use crate::keytable::NUM_KEYS;
use crate::profile::NUM_SLOTS;
use crate::protocol::{BITMAP_BYTES, REPORT_LEN, Status, Target};
use crate::switch;

pub mod cmd {
    pub const STREAM_FILTER: u8 = 0x61;
    pub const HOST_HEARTBEAT: u8 = 0x62;
    pub const GET_KEYMAP: u8 = 0x63;
    pub const SET_KEYMAP: u8 = 0x64;
    pub const GET_LAYERS: u8 = 0x65;
    pub const SET_LAYER: u8 = 0x66;
    pub const GET_MOD_TAP: u8 = 0x67;
    pub const SET_MOD_TAP: u8 = 0x68;
    pub const GET_KEY_MODES: u8 = 0x69;
    pub const SET_KEY_MODES: u8 = 0x6A;
    pub const GET_TAP_STATS: u8 = 0x6B;
    pub const KEYMAP_DEFAULTS: u8 = 0x6C;
    /// Dry mode (`dry`): the board runs but sends nothing to the host.
    pub const DRY: u8 = 0x6D;
    /// The game mode flag without naming a profile (`Request::GameMode`).
    pub const GAME_MODE: u8 = 0x6E;
    /// The host's WASD mode and map for one slot (`Request::HostWasd`).
    pub const HOST_WASD: u8 = 0x6F;
    /// Events (board to host, unasked): 0x70-0x7F.
    pub const EVENT_PROFILE: u8 = 0x70;
    pub const EVENT_CMD: u8 = 0x71;
    pub const EVENT_RAW: u8 = 0x72;
    pub const EVENTS_FIRST: u8 = 0x70;
    pub const EVENTS_LAST: u8 = 0x7F;
    /// Reserved for the steno / tag-team protocol (another module owns them).
    pub const STENO_FIRST: u8 = 0x80;
    pub const STENO_LAST: u8 = 0xBF;
}

/// Actions per `GetKeymap` / `SetKeymap` report.
pub const ACTIONS_PER_REPORT: usize = 14;
/// Keys per `GetTapStats` report.
pub const TAP_STATS_PER_REPORT: usize = 7;
const MODE_BYTES: usize = NUM_KEYS.div_ceil(4);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// Activity filter of the depth stream: deadband (travel units, 0 = off), heartbeat (ms, 0 = none).
    StreamFilter {
        deadband: u16,
        heartbeat_ms: u16,
    },
    /// The host is there (keymux, about once a second). Answers the switch state.
    HostHeartbeat,
    GetKeymap {
        slot: u8,
        layer: u8,
        first: u8,
    },
    SetKeymap {
        slot: u8,
        layer: u8,
        first: u8,
        count: u8,
        actions: [Action; ACTIONS_PER_REPORT],
    },
    GetLayers {
        slot: u8,
    },
    /// Priority of a layer (1..5; the base layer is always 0).
    SetLayer {
        slot: u8,
        layer: u8,
        priority: u8,
    },
    GetModTap {
        slot: u8,
    },
    SetModTap {
        slot: u8,
        settings: MtSettings,
    },
    GetKeyModes {
        slot: u8,
    },
    SetKeyModes {
        slot: u8,
        mode: KeyMode,
        target: Target,
    },
    GetTapStats {
        first: u8,
    },
    /// Resets the keymap of a slot to the defaults (RAM only, like `LoadDefaults`).
    KeymapDefaults {
        slot: u8,
    },
    /// Dry mode (`dry`): byte 1 is a `dry::mode` (0 off, 1 on, 2 only ask, 3 beat, 4 on after typing). Answers an
    /// `Ack` with `Ok` and the `dry::detail` bits (1 on, 2 left by the escape gesture). RAM only.
    Dry {
        mode: u8,
    },
    /// The game mode flag alone: byte 1 = 0 off, 1 on, 2 only ask. Answers an `Ack` with the flag as the detail. The
    /// active profile is never chosen by it: in steno and raw only the flag changes, whoever holds the override; typing
    /// and gaming are one profile with the flag off and on, so there the board moves between the two
    /// (`ProfileService::set_game`). keymux uses it so a game in front does not take the board out of steno.
    GameMode {
        mode: u8,
    },
    /// The host's WASD (keymux's, for the game in front): byte 1 = 0 clear, 1 set, 2 only ask; a set has the slot in
    /// byte 2, the `WasdMode` in 3 and the `WasdMap` in 4. While that slot is active its WASD keys run with this mode
    /// and map instead of the slot's own; only the gaming slot's WASD runs, so a set on another slot is kept and
    /// answered but changes nothing (keymux sets the gaming slot). RAM only and never saved (`GetExtras` and `SaveProfile` see the slot's own);
    /// a set counts as a heartbeat, and it ends when cleared, after `modes::HEARTBEAT_TIMEOUT_MS` without a heartbeat,
    /// with Fn + G on that slot (which steps on from it), or on a restart. Answers `Response::HostWasd`.
    HostWasd(HostWasdOp),
}

/// What a `HostWasd` request does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostWasdOp {
    Clear,
    Set(HostWasd),
    Ask,
}

/// One key's tap statistics on the wire.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TapStat {
    /// Average tap, tenths of a millisecond.
    pub avg_tap_tenths: u16,
    pub samples: u16,
    /// Adaptive threshold the tap statistics suggest, ms.
    pub threshold_ms: u16,
    /// Threshold a mod-tap on this key is decided with now, ms (the term, or the learned one).
    pub mt_threshold_ms: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwitchState {
    pub active: u8,
    pub override_on: bool,
    /// Raw-mode keys are with the host now.
    pub raw_on: bool,
    /// A switch has been asked for and the next scan applies it (switches no longer wait for the keys).
    pub pending: Option<u8>,
    /// Keymap page status (0 = loaded from flash, 2 = nothing saved, ...).
    pub keymap_page: u8,
    /// Dry mode is on: the board sends nothing to the host (`dry`).
    pub dry_on: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Response {
    Keymap {
        slot: u8,
        layer: u8,
        first: u8,
        count: u8,
        actions: [Action; ACTIONS_PER_REPORT],
    },
    Layers {
        slot: u8,
        priority: [u8; NUM_LAYERS],
        /// Bit l = layer l is on now (the active slot only; 0 otherwise).
        on: u8,
    },
    ModTap {
        slot: u8,
        settings: MtSettings,
    },
    KeyModes {
        slot: u8,
        modes: [KeyMode; NUM_KEYS],
    },
    TapStats {
        first: u8,
        count: u8,
        stats: [TapStat; TAP_STATS_PER_REPORT],
    },
    Switch(SwitchState),
    /// The host's WASD after a `HostWasd` request: byte 2 is 1 while one is set, then its slot, mode and map.
    HostWasd(Option<HostWasd>),
    Ack {
        cmd: u8,
        status: Status,
        detail: u16,
    },
}

/// Something the board reports on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The active profile changed (or a switch to the same slot was applied).
    Profile(switch::Event),
    /// A `Cmd` key went down or up: keymux runs the command mapped to `id`.
    Cmd { id: u16, down: bool },
    /// Raw-mode keys went to the host (`true`) or came back to the board (`false`, e.g. the heartbeat stopped).
    Raw { on: bool },
}

const fn slot_ok(s: u8) -> Result<u8, Status> {
    if (s as usize) < NUM_SLOTS {
        Ok(s)
    } else {
        Err(Status::BadSlot)
    }
}

const fn layer_ok(l: u8) -> Result<u8, Status> {
    if (l as usize) < NUM_LAYERS {
        Ok(l)
    } else {
        Err(Status::BadLayer)
    }
}

const fn key_range(first: u8, count: usize) -> Result<(), Status> {
    if first as usize >= NUM_KEYS {
        return Err(Status::BadKey);
    }
    if count == 0 || count > ACTIONS_PER_REPORT || first as usize + count > NUM_KEYS {
        return Err(Status::BadArgument);
    }
    Ok(())
}

impl Request {
    /// The request only reads (`protocol::Request::reads_only`): the scan's passes rest through it.
    pub const fn reads_only(&self) -> bool {
        matches!(
            self,
            Self::GetKeymap { .. }
                | Self::GetLayers { .. }
                | Self::GetModTap { .. }
                | Self::GetKeyModes { .. }
                | Self::GetTapStats { .. }
        )
    }

    pub fn encode(&self) -> [u8; REPORT_LEN] {
        let mut b = [0u8; REPORT_LEN];
        b[0] = match *self {
            Self::StreamFilter {
                deadband,
                heartbeat_ms,
            } => {
                b[1..3].copy_from_slice(&deadband.to_le_bytes());
                b[3..5].copy_from_slice(&heartbeat_ms.to_le_bytes());
                cmd::STREAM_FILTER
            }
            Self::HostHeartbeat => cmd::HOST_HEARTBEAT,
            Self::GetKeymap { slot, layer, first } => {
                b[1..4].copy_from_slice(&[slot, layer, first]);
                cmd::GET_KEYMAP
            }
            Self::SetKeymap {
                slot,
                layer,
                first,
                count,
                actions,
            } => {
                b[1..5].copy_from_slice(&[slot, layer, first, count]);
                for (i, a) in actions.iter().take(count as usize).enumerate() {
                    let e = a.encode().unwrap_or([0xFF; 4]);
                    b[5 + 4 * i..9 + 4 * i].copy_from_slice(&e);
                }
                cmd::SET_KEYMAP
            }
            Self::GetLayers { slot } => {
                b[1] = slot;
                cmd::GET_LAYERS
            }
            Self::SetLayer {
                slot,
                layer,
                priority,
            } => {
                b[1..4].copy_from_slice(&[slot, layer, priority]);
                cmd::SET_LAYER
            }
            Self::GetModTap { slot } => {
                b[1] = slot;
                cmd::GET_MOD_TAP
            }
            Self::SetModTap { slot, settings } => {
                b[1] = slot;
                b[2..2 + MT_LEN].copy_from_slice(&settings.encode());
                cmd::SET_MOD_TAP
            }
            Self::GetKeyModes { slot } => {
                b[1] = slot;
                cmd::GET_KEY_MODES
            }
            Self::SetKeyModes { slot, mode, target } => {
                b[1] = slot;
                b[2] = mode as u8;
                b[3..3 + BITMAP_BYTES].copy_from_slice(&target.0);
                cmd::SET_KEY_MODES
            }
            Self::GetTapStats { first } => {
                b[1] = first;
                cmd::GET_TAP_STATS
            }
            Self::KeymapDefaults { slot } => {
                b[1] = slot;
                cmd::KEYMAP_DEFAULTS
            }
            Self::Dry { mode } => {
                b[1] = mode;
                cmd::DRY
            }
            Self::GameMode { mode } => {
                b[1] = mode;
                cmd::GAME_MODE
            }
            Self::HostWasd(op) => {
                match op {
                    HostWasdOp::Clear => {}
                    HostWasdOp::Set(w) => {
                        b[1] = 1;
                        b[2..5].copy_from_slice(&[w.slot, w.mode as u8, w.map.0]);
                    }
                    HostWasdOp::Ask => b[1] = 2,
                }
                cmd::HOST_WASD
            }
        };
        b
    }

    /// Like `protocol::Request::decode_checked`: `UnknownCommand` for anything not in this module, otherwise the
    /// status naming what is wrong (`BadAction` with the index in `detail` comes from the service, after the
    /// structural checks here). Never panics.
    pub fn decode_checked(b: &[u8]) -> Result<Self, (Status, u16)> {
        let at = |i: usize| b.get(i).copied().ok_or((Status::BadArgument, 0));
        let u16_at = |i: usize| Ok::<u16, (Status, u16)>(u16::from_le_bytes([at(i)?, at(i + 1)?]));
        let slot = || slot_ok(at(1)?).map_err(|s| (s, 0));
        Ok(match at(0).map_err(|_| (Status::UnknownCommand, 0))? {
            cmd::STREAM_FILTER => Self::StreamFilter {
                deadband: u16_at(1)?,
                heartbeat_ms: u16_at(3)?,
            },
            cmd::HOST_HEARTBEAT => Self::HostHeartbeat,
            cmd::GET_KEYMAP => {
                let (s, l, f) = (slot()?, layer_ok(at(2)?).map_err(|s| (s, 0))?, at(3)?);
                if f as usize >= NUM_KEYS {
                    return Err((Status::BadKey, f as u16));
                }
                Self::GetKeymap {
                    slot: s,
                    layer: l,
                    first: f,
                }
            }
            cmd::SET_KEYMAP => {
                let (s, l, f, n) = (
                    slot()?,
                    layer_ok(at(2)?).map_err(|s| (s, 0))?,
                    at(3)?,
                    at(4)?,
                );
                key_range(f, n as usize).map_err(|s| (s, f as u16))?;
                let mut actions = [Action::Transparent; ACTIONS_PER_REPORT];
                for (i, a) in actions.iter_mut().take(n as usize).enumerate() {
                    let o = 5 + 4 * i;
                    *a = Action::decode([at(o)?, at(o + 1)?, at(o + 2)?, at(o + 3)?])
                        .ok_or((Status::BadAction, i as u16))?;
                }
                Self::SetKeymap {
                    slot: s,
                    layer: l,
                    first: f,
                    count: n,
                    actions,
                }
            }
            cmd::GET_LAYERS => Self::GetLayers { slot: slot()? },
            cmd::SET_LAYER => {
                let (s, l, p) = (slot()?, layer_ok(at(2)?).map_err(|s| (s, 0))?, at(3)?);
                if l == 0 {
                    return Err((Status::BadLayer, 0));
                }
                Self::SetLayer {
                    slot: s,
                    layer: l,
                    priority: p,
                }
            }
            cmd::GET_MOD_TAP => Self::GetModTap { slot: slot()? },
            cmd::SET_MOD_TAP => {
                let s = slot()?;
                let settings = b
                    .get(2..2 + MT_LEN)
                    .and_then(MtSettings::decode)
                    .ok_or((Status::BadArgument, 0))?;
                settings.validate().map_err(|_| (Status::BadParams, 0))?;
                Self::SetModTap { slot: s, settings }
            }
            cmd::GET_KEY_MODES => Self::GetKeyModes { slot: slot()? },
            cmd::SET_KEY_MODES => {
                let s = slot()?;
                let mode = KeyMode::from_u8(at(2)?).ok_or((Status::BadArgument, 0))?;
                let mut m = [0u8; BITMAP_BYTES];
                for (i, x) in m.iter_mut().enumerate() {
                    *x = at(3 + i)?;
                }
                let target = Target(m);
                let mut idx = [0usize; NUM_KEYS];
                let any = target.indices(&mut idx) > 0;
                let beyond = (NUM_KEYS..BITMAP_BYTES * 8).any(|k| m[k / 8] & (1 << (k % 8)) != 0);
                if !any || beyond {
                    return Err((Status::BadKey, 0));
                }
                Self::SetKeyModes {
                    slot: s,
                    mode,
                    target,
                }
            }
            cmd::GET_TAP_STATS => {
                let f = at(1)?;
                if f as usize >= NUM_KEYS {
                    return Err((Status::BadKey, f as u16));
                }
                Self::GetTapStats { first: f }
            }
            cmd::KEYMAP_DEFAULTS => Self::KeymapDefaults { slot: slot()? },
            cmd::DRY => match at(1)? {
                m @ 0..=4 => Self::Dry { mode: m },
                _ => return Err((Status::BadArgument, 0)),
            },
            cmd::GAME_MODE => match at(1)? {
                m @ 0..=2 => Self::GameMode { mode: m },
                _ => return Err((Status::BadArgument, 0)),
            },
            cmd::HOST_WASD => Self::HostWasd(match at(1)? {
                0 => HostWasdOp::Clear,
                1 => HostWasdOp::Set(HostWasd {
                    slot: slot_ok(at(2)?).map_err(|s| (s, 0))?,
                    mode: WasdMode::from_u8(at(3)?).ok_or((Status::BadArgument, 3))?,
                    map: WasdMap(at(4)?),
                }),
                2 => HostWasdOp::Ask,
                _ => return Err((Status::BadArgument, 1)),
            }),
            _ => return Err((Status::UnknownCommand, 0)),
        })
    }
}

fn encode_modes(modes: &[KeyMode; NUM_KEYS]) -> [u8; MODE_BYTES] {
    let mut b = [0u8; MODE_BYTES];
    for (i, m) in modes.iter().enumerate() {
        b[i / 4] |= (*m as u8) << (2 * (i % 4));
    }
    b
}

fn decode_modes(b: &[u8]) -> Option<[KeyMode; NUM_KEYS]> {
    let mut m = [KeyMode::Normal; NUM_KEYS];
    for (i, x) in m.iter_mut().enumerate() {
        *x = KeyMode::from_u8(b.get(i / 4)? >> (2 * (i % 4)) & 3)?;
    }
    Some(m)
}

impl Response {
    pub fn encode(&self) -> [u8; REPORT_LEN] {
        let mut b = [0u8; REPORT_LEN];
        match *self {
            Self::Keymap {
                slot,
                layer,
                first,
                count,
                actions,
            } => {
                b[0] = cmd::GET_KEYMAP;
                b[2..6].copy_from_slice(&[slot, layer, first, count]);
                for (i, a) in actions.iter().take(count as usize).enumerate() {
                    b[6 + 4 * i..10 + 4 * i].copy_from_slice(&a.encode().unwrap_or([1, 0, 0, 0]));
                }
            }
            Self::Layers { slot, priority, on } => {
                b[0] = cmd::GET_LAYERS;
                b[2] = slot;
                b[3] = NUM_LAYERS as u8;
                b[4..4 + NUM_LAYERS].copy_from_slice(&priority);
                b[4 + NUM_LAYERS] = on;
            }
            Self::ModTap { slot, settings } => {
                b[0] = cmd::GET_MOD_TAP;
                b[2] = slot;
                b[3..3 + MT_LEN].copy_from_slice(&settings.encode());
            }
            Self::KeyModes { slot, modes } => {
                b[0] = cmd::GET_KEY_MODES;
                b[2] = slot;
                b[3..3 + MODE_BYTES].copy_from_slice(&encode_modes(&modes));
            }
            Self::TapStats {
                first,
                count,
                stats,
            } => {
                b[0] = cmd::GET_TAP_STATS;
                b[2] = first;
                b[3] = count;
                for (i, s) in stats.iter().take(count as usize).enumerate() {
                    let o = 4 + 8 * i;
                    for (j, v) in [
                        s.avg_tap_tenths,
                        s.samples,
                        s.threshold_ms,
                        s.mt_threshold_ms,
                    ]
                    .iter()
                    .enumerate()
                    {
                        b[o + 2 * j..o + 2 * j + 2].copy_from_slice(&v.to_le_bytes());
                    }
                }
            }
            Self::Switch(s) => {
                b[0] = cmd::HOST_HEARTBEAT;
                b[2] = s.active;
                b[3] = u8::from(s.override_on)
                    | u8::from(s.raw_on) << 1
                    | u8::from(s.pending.is_some()) << 2
                    | u8::from(s.dry_on) << 3;
                b[4] = s.pending.unwrap_or(0xFF);
                b[5] = s.keymap_page;
            }
            Self::HostWasd(w) => {
                b[0] = cmd::HOST_WASD;
                if let Some(w) = w {
                    b[2..6].copy_from_slice(&[1, w.slot, w.mode as u8, w.map.0]);
                }
            }
            Self::Ack {
                cmd: c,
                status,
                detail,
            } => {
                b[0] = c;
                b[1] = status as u8;
                b[2..4].copy_from_slice(&detail.to_le_bytes());
            }
        }
        b
    }

    /// Decodes the answer to a request with command byte `request_cmd` (host side).
    pub fn decode(request_cmd: u8, b: &[u8]) -> Option<Self> {
        let b = b.get(..REPORT_LEN)?;
        if b[0] != request_cmd {
            return None;
        }
        let status = Status::from_u8(b[1])?;
        let detail = u16::from_le_bytes([b[2], b[3]]);
        let has_payload = matches!(
            request_cmd,
            cmd::GET_KEYMAP
                | cmd::GET_LAYERS
                | cmd::GET_MOD_TAP
                | cmd::GET_KEY_MODES
                | cmd::GET_TAP_STATS
                | cmd::HOST_HEARTBEAT
                | cmd::HOST_WASD
        );
        if status != Status::Ok || !has_payload {
            return Some(Self::Ack {
                cmd: request_cmd,
                status,
                detail,
            });
        }
        Some(match request_cmd {
            cmd::GET_KEYMAP => {
                let count = b[5];
                if count as usize > ACTIONS_PER_REPORT {
                    return None;
                }
                let mut actions = [Action::Transparent; ACTIONS_PER_REPORT];
                for (i, a) in actions.iter_mut().take(count as usize).enumerate() {
                    let o = 6 + 4 * i;
                    *a = Action::decode([b[o], b[o + 1], b[o + 2], b[o + 3]])?;
                }
                Self::Keymap {
                    slot: b[2],
                    layer: b[3],
                    first: b[4],
                    count,
                    actions,
                }
            }
            cmd::GET_LAYERS => {
                let mut priority = [0u8; NUM_LAYERS];
                priority.copy_from_slice(&b[4..4 + NUM_LAYERS]);
                Self::Layers {
                    slot: b[2],
                    priority,
                    on: b[4 + NUM_LAYERS],
                }
            }
            cmd::GET_MOD_TAP => Self::ModTap {
                slot: b[2],
                settings: MtSettings::decode(&b[3..])?,
            },
            cmd::GET_KEY_MODES => Self::KeyModes {
                slot: b[2],
                modes: decode_modes(&b[3..])?,
            },
            cmd::GET_TAP_STATS => {
                let count = b[3];
                if count as usize > TAP_STATS_PER_REPORT {
                    return None;
                }
                let mut stats = [TapStat::default(); TAP_STATS_PER_REPORT];
                for (i, s) in stats.iter_mut().take(count as usize).enumerate() {
                    let o = 4 + 8 * i;
                    let g = |j: usize| u16::from_le_bytes([b[o + 2 * j], b[o + 2 * j + 1]]);
                    *s = TapStat {
                        avg_tap_tenths: g(0),
                        samples: g(1),
                        threshold_ms: g(2),
                        mt_threshold_ms: g(3),
                    };
                }
                Self::TapStats {
                    first: b[2],
                    count,
                    stats,
                }
            }
            cmd::HOST_HEARTBEAT => Self::Switch(SwitchState {
                active: b[2],
                override_on: b[3] & 1 != 0,
                raw_on: b[3] & 2 != 0,
                pending: (b[3] & 4 != 0).then_some(b[4]),
                keymap_page: b[5],
                dry_on: b[3] & 8 != 0,
            }),
            cmd::HOST_WASD => Self::HostWasd(match b[2] {
                0 => None,
                _ => Some(HostWasd {
                    slot: b[3],
                    mode: WasdMode::from_u8(b[4])?,
                    map: WasdMap(b[5]),
                }),
            }),
            _ => return None,
        })
    }
}

impl Event {
    pub fn encode(&self) -> [u8; REPORT_LEN] {
        let mut b = [0u8; REPORT_LEN];
        match *self {
            Self::Profile(e) => {
                b[0] = cmd::EVENT_PROFILE;
                b[2] = e.slot;
                b[3] = e.source as u8;
                b[4] = u8::from(e.override_on);
            }
            Self::Cmd { id, down } => {
                b[0] = cmd::EVENT_CMD;
                b[2..4].copy_from_slice(&id.to_le_bytes());
                b[4] = u8::from(down);
            }
            Self::Raw { on } => {
                b[0] = cmd::EVENT_RAW;
                b[2] = u8::from(on);
            }
        }
        b
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        let b = b.get(..REPORT_LEN)?;
        if b[1] != 0 {
            return None;
        }
        Some(match b[0] {
            cmd::EVENT_PROFILE => Self::Profile(switch::Event {
                slot: b[2],
                source: match b[3] {
                    0 => switch::Source::Host,
                    1 => switch::Source::Board,
                    2 => switch::Source::Recovery,
                    _ => return None,
                },
                override_on: b[4] != 0,
            }),
            cmd::EVENT_CMD => Self::Cmd {
                id: u16::from_le_bytes([b[2], b[3]]),
                down: b[4] != 0,
            },
            cmd::EVENT_RAW => Self::Raw { on: b[2] != 0 },
            _ => return None,
        })
    }

    /// A report the board sent on its own (a host waiting for an answer skips these).
    pub const fn is_event(b: &[u8]) -> bool {
        !b.is_empty() && b[0] >= cmd::EVENTS_FIRST && b[0] <= cmd::EVENTS_LAST
    }
}

/// The tap statistics of keys `first..` from the keyboard, for `GetTapStats`.
pub fn tap_stats(kb: &Keyboard, first: u8) -> Response {
    let first_k = first as usize;
    let count = (NUM_KEYS - first_k.min(NUM_KEYS)).min(TAP_STATS_PER_REPORT);
    let mut stats = [TapStat::default(); TAP_STATS_PER_REPORT];
    let e = kb.engine();
    for (i, s) in stats.iter_mut().take(count).enumerate() {
        let k = first_k + i;
        let t = e.tap_stats().get(k).copied().unwrap_or_default();
        *s = TapStat {
            avg_tap_tenths: (t.avg_tap_ms * 10.0).clamp(0.0, 65535.0) as u16,
            samples: t.samples.min(u16::MAX as u32) as u16,
            threshold_ms: t.threshold_ms.clamp(0.0, 65535.0) as u16,
            mt_threshold_ms: e.mt().threshold(k).min(u16::MAX as u32) as u16,
        };
    }
    Response::TapStats {
        first,
        count: count as u8,
        stats,
    }
}

/// Keys of `keymap` in `Stream` or `Raw` mode, for the stream filter (`None` if there are none: every key counts).
pub fn watched(keymap: &Keymap) -> Option<[bool; NUM_KEYS]> {
    let w: [bool; NUM_KEYS] = core::array::from_fn(|i| keymap.modes[i] != KeyMode::Normal);
    w.contains(&true).then_some(w)
}
