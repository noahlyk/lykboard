//! Device side of the profile commands: turns a decoded `Request` into the engine call and the `Response`.
//!
//! Lives here (not in the app) so that the whole command behaviour, answers and error codes included, is tested on
//! the host. The app only adds the flash: `handle` never touches it. `SaveProfile` is split into steps so the app can
//! keep interrupts enabled while the sector erases:
//!
//! 1. `handle` answers everything but a save with `Handled::Reply`, and a save with `Handled::Save { slot }`.
//! 2. The app reads the stored page and calls `plan_save` with what it parsed (or `None` for no valid page), which
//!    yields the page to write.
//! 3. The app writes it and calls `commit_save` (or answers `flash_error` if the write failed).

use crate::engine::{Engine, KeyTarget};
use crate::keytable::NUM_KEYS;
use crate::profile::{self, KEY_PARAMS_LEN, KeyParams, NUM_SLOTS, ProfileSet, page_error_code};
use crate::protocol::{
    KEYS_PER_PROFILE_READ, PROTOCOL_VERSION, ProfileInfo, Request, Response, Status, cmd,
    profile_error_status,
};
use crate::socd::MAX_SOCD_PAIRS;

/// What `handle` decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handled {
    Reply(Response),
    /// Write slot `slot` to flash (see the module comment).
    Save {
        slot: usize,
    },
    /// Not a profile command.
    NotProfile,
}

#[derive(Clone, Debug)]
pub struct ProfileService {
    pub engine: Engine,
    boot_slot: u8,
    page_error: u8,
}

const fn ack(c: u8, status: Status, detail: u16) -> Response {
    Response::Ack {
        cmd: c,
        status,
        detail,
    }
}

const fn refused(c: u8, e: profile::ProfileError) -> Response {
    let (status, detail) = profile_error_status(e);
    ack(c, status, detail)
}

impl ProfileService {
    /// From the bytes of the stored page: a valid page is used, anything else gives the typing defaults.
    pub fn from_page(page: &[u8]) -> Self {
        match ProfileSet::deserialize(page) {
            Ok(set) => Self::from_set(set, page_error_code(None)),
            Err(e) => Self::from_set(ProfileSet::defaults(), page_error_code(Some(e))),
        }
    }

    pub fn from_set(set: ProfileSet, page_error: u8) -> Self {
        Self {
            boot_slot: set.boot_slot,
            engine: Engine::new(set),
            page_error,
        }
    }

    pub const fn boot_slot(&self) -> u8 {
        self.boot_slot
    }

    pub const fn page_error(&self) -> u8 {
        self.page_error
    }

    pub fn handle(&mut self, req: &Request) -> Handled {
        Handled::Reply(match *req {
            Request::ProfileInfo => Response::ProfileInfo(ProfileInfo {
                protocol: PROTOCOL_VERSION,
                slots: NUM_SLOTS as u8,
                active: self.engine.active_slot() as u8,
                boot: self.boot_slot,
                num_keys: NUM_KEYS as u8,
                max_pairs: MAX_SOCD_PAIRS as u8,
                page_error: self.page_error,
                key_params_len: KEY_PARAMS_LEN as u8,
            }),
            Request::ActivateProfile { slot } => match self.engine.activate(slot as usize) {
                Ok(()) => ack(cmd::ACTIVATE_PROFILE, Status::Ok, 0),
                Err(e) => refused(cmd::ACTIVATE_PROFILE, e),
            },
            Request::GetProfile { slot, first } => {
                let Some(p) = self.engine.slot(slot as usize) else {
                    return Handled::Reply(ack(cmd::GET_PROFILE, Status::BadSlot, 0));
                };
                let first = first as usize;
                if first >= NUM_KEYS {
                    return Handled::Reply(ack(cmd::GET_PROFILE, Status::BadKey, first as u16));
                }
                let count = (NUM_KEYS - first).min(KEYS_PER_PROFILE_READ);
                let mut keys = [KeyParams::typing(); KEYS_PER_PROFILE_READ];
                keys[..count].copy_from_slice(&p.keys[first..first + count]);
                Response::ProfileKeys {
                    slot,
                    first: first as u8,
                    count: count as u8,
                    keys,
                }
            }
            Request::GetSocd { slot, pair } => {
                match self
                    .engine
                    .slot(slot as usize)
                    .and_then(|p| p.socd.get(pair as usize))
                {
                    Some(&cfg) => Response::Socd { slot, pair, cfg },
                    None if (slot as usize) < NUM_SLOTS => ack(cmd::GET_SOCD, Status::BadPair, 0),
                    None => ack(cmd::GET_SOCD, Status::BadSlot, 0),
                }
            }
            Request::SetKeyParams {
                slot,
                mask,
                target,
                params,
            } => {
                let mut idx = [0usize; NUM_KEYS];
                let n = target.indices(&mut idx);
                match self.engine.set_key_params(
                    slot as usize,
                    mask,
                    KeyTarget::List(&idx[..n]),
                    &params,
                ) {
                    Ok(changed) => ack(cmd::SET_KEY_PARAMS, Status::Ok, changed as u16),
                    Err(e) => refused(cmd::SET_KEY_PARAMS, e),
                }
            }
            Request::SetSocd { slot, pair, cfg } => {
                match self.engine.set_socd(slot as usize, pair as usize, cfg) {
                    Ok(()) => ack(cmd::SET_SOCD, Status::Ok, 0),
                    Err(e) => refused(cmd::SET_SOCD, e),
                }
            }
            Request::GetExtras { slot } => self.engine.slot(slot as usize).map_or_else(
                || ack(cmd::GET_EXTRAS, Status::BadSlot, 0),
                |p| Response::Extras {
                    slot,
                    mode: p.extras.mode,
                    wasd: p.extras.wasd,
                    tap_hold: p.extras.tap_hold,
                },
            ),
            Request::SetExtras {
                slot,
                mode,
                wasd,
                tap_hold,
            } => match self.engine.set_extras(slot as usize, mode, wasd, tap_hold) {
                Ok(()) => ack(cmd::SET_EXTRAS, Status::Ok, 0),
                Err(e) => refused(cmd::SET_EXTRAS, e),
            },
            Request::GetBind { slot, index } => {
                match self
                    .engine
                    .slot(slot as usize)
                    .and_then(|p| p.extras.binds.get(index as usize))
                {
                    Some(&bind) => Response::Bind { slot, index, bind },
                    None => ack(cmd::GET_BIND, Status::BadSlot, 0),
                }
            }
            Request::SetBind { slot, index, bind } => {
                match self.engine.set_bind(slot as usize, index as usize, bind) {
                    Ok(()) => ack(cmd::SET_BIND, Status::Ok, 0),
                    Err(e) => refused(cmd::SET_BIND, e),
                }
            }
            Request::ToggleWasd => {
                let mode = self.engine.toggle_wasd();
                ack(cmd::TOGGLE_WASD, Status::Ok, u16::from(mode as u8))
            }
            Request::LoadDefaults { slot } => match self.engine.load_defaults(slot as usize) {
                Ok(()) => ack(cmd::LOAD_DEFAULTS, Status::Ok, 0),
                Err(e) => refused(cmd::LOAD_DEFAULTS, e),
            },
            Request::SaveProfile { slot } => {
                return if (slot as usize) < NUM_SLOTS {
                    Handled::Save {
                        slot: slot as usize,
                    }
                } else {
                    Handled::Reply(ack(cmd::SAVE_PROFILE, Status::BadSlot, 0))
                };
            }
            _ => return Handled::NotProfile,
        })
    }

    /// The page to write for saving `slot`: `base` (the page stored now, `None` if there is no valid one, which
    /// stands for the defaults) with `slot` replaced by its RAM contents, booting into the slot active now.
    pub fn plan_save(&self, slot: usize, base: Option<ProfileSet>) -> Result<ProfileSet, Response> {
        let live = self
            .engine
            .slot(slot)
            .ok_or_else(|| ack(cmd::SAVE_PROFILE, Status::BadSlot, 0))?;
        ProfileSet::saved(
            base.unwrap_or_default(),
            slot,
            live,
            self.engine.active_slot(),
        )
        .map_err(|e| refused(cmd::SAVE_PROFILE, e))
    }

    /// Records a page that was written and read back correctly.
    pub const fn commit_save(&mut self, written: &ProfileSet) -> Response {
        self.boot_slot = written.boot_slot;
        self.page_error = page_error_code(None);
        ack(cmd::SAVE_PROFILE, Status::Ok, 0)
    }

    pub const fn flash_error() -> Response {
        ack(cmd::SAVE_PROFILE, Status::FlashError, 0)
    }
}
