//! Per-key modes in force (`keymaps::KeyMode`) and the host heartbeat they depend on.
//!
//! A `Raw` key is processed by the host from the depth stream, so the board sends nothing for it, but only while
//! the host is there: its heartbeat (`HostHeartbeat`, about once a second) must have come within
//! `HEARTBEAT_TIMEOUT_MS`. Without it raw keys act as `Normal` keys again. As with a key's action, **a key's mode is
//! latched when it goes down**: a profile switch, an edit or a heartbeat that comes or goes changes the mode of the
//! keys that are up, and a key that is held keeps its mode until it is let go. So a held key never loses its
//! release or gains a stray press, and nothing waits for all keys to be up.

use crate::keymaps::KeyMode;
use crate::keytable::NUM_KEYS;
use keyengine::{Ms, elapsed};

/// The host counts as gone after this long without a heartbeat.
pub const HEARTBEAT_TIMEOUT_MS: u32 = 3000;

#[derive(Clone, Debug)]
pub struct Modes {
    last_beat: Option<Ms>,
    /// Keys whose board output is off now (raw and the host is there).
    raw: [bool; NUM_KEYS],
    any_raw: bool,
}

impl Default for Modes {
    fn default() -> Self {
        Self::new()
    }
}

/// What `update` changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    None,
    /// Raw keys went to the host.
    RawOn,
    /// Raw keys came back to the board (heartbeat lost, or no raw key left).
    RawOff,
}

impl Modes {
    pub const fn new() -> Self {
        Self {
            last_beat: None,
            raw: [false; NUM_KEYS],
            any_raw: false,
        }
    }

    pub const fn heartbeat(&mut self, now: Ms) {
        self.last_beat = Some(now);
    }

    pub fn host_alive(&self, now: Ms) -> bool {
        self.last_beat
            .is_some_and(|t| elapsed(now, t) < HEARTBEAT_TIMEOUT_MS)
    }

    /// Keys whose output the board drops (the host has them).
    pub const fn raw(&self) -> &[bool; NUM_KEYS] {
        &self.raw
    }

    pub const fn any_raw(&self) -> bool {
        self.any_raw
    }

    /// Once per scan: brings the keys in force to `modes` and the heartbeat, for the keys that are up. `down` are the
    /// keys the fingers hold (what the rapid-trigger engine says, raw keys included): they keep their mode.
    pub fn update(
        &mut self,
        modes: &[KeyMode; NUM_KEYS],
        now: Ms,
        down: &[bool; NUM_KEYS],
    ) -> Change {
        let alive = self.host_alive(now);
        let mut changed = false;
        let mut any = false;
        for ((r, m), &held) in self.raw.iter_mut().zip(modes).zip(down) {
            let want = if held {
                *r
            } else {
                alive && *m == KeyMode::Raw
            };
            changed |= *r != want;
            *r = want;
            any |= want;
        }
        let was = self.any_raw;
        self.any_raw = any;
        match (changed, was, any) {
            (false, _, _) => Change::None,
            (true, false, true) => Change::RawOn,
            (true, true, false) => Change::RawOff,
            _ => Change::None,
        }
    }
}
