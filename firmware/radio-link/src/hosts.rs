//! Several Bluetooth hosts, one live at a time (profile cycling).
//!
//! The slot table's state machine, what to advertise, and what happens to held keys when the host changes. No chip in
//! here; `radio-fw/keyboard/src/ble.rs` is the thin glue that does what this says. Host-tested (`tests/hosts.rs`);
//! **never run on a chip**.
//!
//! # Hosts and slots
//!
//! Wired USB is always there and is not a slot. Wireless has the 2.4 GHz dongle (`Host::Dongle`, `Mode::Dongle`) and
//! `SLOTS` Bluetooth slots (`Host::Ble`, `Mode::Ble` with `Settings::active`). One of them is live; reports go only to
//! it. Changing between the dongle and Bluetooth resets the module (one radio stack at a time, as before); changing
//! between two Bluetooth slots does not.
//!
//! # States of the live Bluetooth slot (`Hosts`)
//!
//! ```text
//!            select / power on                    host connects                     encrypted, bonded peer
//!   Idle ----------------------> Idle (advertise) ---------------> Securing ------------------------------> Connected
//!     ^   Empty slot: silent        |  Directed, Open, Pairing        | timeout / wrong peer / pairing failed      |
//!     |                             |                                 v                                            |
//!     +--- Leaving <------ select / pair / forget / power off ---------+---------------------------------------------+
//!          (release keys on the old host, disconnect, then do what was asked; 2 s at most, else reset the module)
//! ```
//!
//! - **Idle** advertises according to `advertise`: for a bonded slot *directed* to its bond for `DIRECTED_MS`, then
//!   (only for a bond that has an IRK, whose host may use private addresses) undirected but only up to `FAST_MS`
//!   quickly and then slowly until `SEARCH_MS`, after which the radio is quiet until a key is pressed (`activity`),
//!   a slot is selected or the power tier changes. An empty slot is silent. Pairing is open only while `window`
//!   is: `PAIR_WINDOW_MS` after an explicit `pair`, advertising undirected, LE Secure Connections only.
//! - **A bond is replaced only when a new one is complete.** `pair(k)` leaves the old bond of slot k in the table
//!   (and in flash) until `pairing_complete`; a window that runs out or a failed pairing brings the old host back.
//!   `forget(k)` is the only way a bond is deleted without being replaced. A host already bonded in another slot
//!   cannot be paired a second time (`HostError::DuplicateHost`).
//! - **Keys on a switch** (`Router`): the old host gets an all-up report for everything it was holding, the queue is
//!   dropped (nothing typed for the old host reaches the new one), and a key still down at the switch stays masked
//!   until it is let go (no autorepeat on the new host from a press it never saw).

use crate::ble::PAIR_WINDOW_MS;
use crate::queue::ReportQueue;
use crate::report::{Held, Report};
use crate::settings::{Bond, SLOTS, Settings};
use crate::uart::LinkState;
use steno_common::gamepad::GamepadReport;
use steno_common::hid::{ConsumerReport, NkroReport};
use steno_common::mouse::MouseReport;

/// Version of the F723 <-> radio messages about hosts.
///
/// `uart::ToHost::Hosts`, `ToRadio::SelectHost` and the other two. 1: one bond (`PairBle`, `Status.bonded`). 2: slots. A radio that does not send `Hosts` is version 1.
pub const LINK_VERSION: u8 = 2;

/// Directed advertising to the bonded host: how long it is the only thing tried.
pub const DIRECTED_MS: u32 = 8_000;
/// Fast advertising ends here (directed or undirected); slow follows.
pub const FAST_MS: u32 = 30_000;
/// Reconnect advertising stops here (5 min) until a key is pressed.
pub const SEARCH_MS: u32 = 300_000;
/// A connection of the bonded host must be encrypted this soon.
pub const SECURE_BONDED_MS: u32 = 5_000;
/// A pairing connection (the passkey is typed by hand).
pub const SECURE_PAIRING_MS: u32 = 30_000;
/// A switch must have the old host gone this soon, or the module resets.
pub const LEAVE_MS: u32 = 2_000;
/// An active-slot change is written to flash when it has stood this long (flash wear); bond changes are written at once.
pub const SAVE_AFTER_MS: u32 = 10_000;
/// Fast and slow advertising intervals (ms).
pub const FAST_INTERVAL_MS: u32 = 50;
pub const SLOW_INTERVAL_MS: u32 = 1_000;

/// A host the keyboard can talk to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Host {
    Dongle,
    /// Bluetooth slot, 0-based (keys, names and the wire count from 1).
    Ble(u8),
}

impl Host {
    /// 0 = the dongle, 1..=`SLOTS` = Bluetooth slot 1..
    pub const fn code(self) -> u8 {
        match self {
            Self::Dongle => 0,
            Self::Ble(s) => s + 1,
        }
    }

    pub const fn from_code(c: u8) -> Option<Self> {
        match c {
            0 => Some(Self::Dongle),
            1..=255 if (c as usize) <= SLOTS => Some(Self::Ble(c - 1)),
            _ => None,
        }
    }
}

/// The advertised name of a slot (`lykboard 1`..).
pub const fn slot_name(slot: u8) -> &'static str {
    match slot {
        0 => "lykboard 1",
        1 => "lykboard 2",
        2 => "lykboard 3",
        3 => "lykboard 4",
        _ => "lykboard",
    }
}

const _: () = assert!(SLOTS <= 4, "slot_name has four names");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum SlotState {
    #[default]
    Empty = 0,
    Bonded = 1,
    /// The live slot, with its host connected.
    Active = 2,
    /// Pairing is open for this slot.
    Pairing = 3,
}

impl SlotState {
    pub const fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::Empty,
            1 => Self::Bonded,
            2 => Self::Active,
            3 => Self::Pairing,
            _ => return None,
        })
    }
}

/// The last thing that went wrong (cleared by the next thing that goes right).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum HostError {
    #[default]
    None = 0,
    /// The pairing window ran out with no host.
    PairTimeout = 1,
    PairFailed = 2,
    /// A host connected but did not encrypt in time.
    SecureTimeout = 3,
    /// A host that is not the slot's connected and was dropped.
    WrongPeer = 4,
    /// Advertising reconnect ran its course (`SEARCH_MS`) without the host.
    NoHostFound = 5,
    /// The controller refused to advertise.
    AdvFailed = 6,
    /// The old host did not go away in `LEAVE_MS`: the module reset.
    SwitchTimeout = 7,
    BadSlot = 8,
    /// Selected a slot with no host in it: pair it first.
    SelectEmpty = 9,
    /// This host is already bonded in another slot.
    DuplicateHost = 10,
}

impl HostError {
    pub const fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::None,
            1 => Self::PairTimeout,
            2 => Self::PairFailed,
            3 => Self::SecureTimeout,
            4 => Self::WrongPeer,
            5 => Self::NoHostFound,
            6 => Self::AdvFailed,
            7 => Self::SwitchTimeout,
            8 => Self::BadSlot,
            9 => Self::SelectEmpty,
            10 => Self::DuplicateHost,
            _ => return None,
        })
    }

    pub const fn text(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::PairTimeout => "pairing window ran out with no host",
            Self::PairFailed => "pairing failed",
            Self::SecureTimeout => "a host connected but did not encrypt in time",
            Self::WrongPeer => "a host that is not this slot's was dropped",
            Self::NoHostFound => "the host did not answer (quiet until a key is pressed)",
            Self::AdvFailed => "the controller refused to advertise",
            Self::SwitchTimeout => "the old host did not leave: the module reset",
            Self::BadSlot => "no such slot",
            Self::SelectEmpty => "that slot has no host: pair it first",
            Self::DuplicateHost => "that host is already paired in another slot",
        }
    }
}

/// What the radio tells the F723 and `calib radio hosts` shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostsView {
    /// `LINK_VERSION` of the radio.
    pub version: u8,
    /// The live Bluetooth slot, 0-based.
    pub active: u8,
    pub slots: [SlotState; SLOTS],
    /// The last three bytes of each bonded host's address (to tell them apart; zero when empty).
    pub tails: [[u8; 3]; SLOTS],
    pub error: HostError,
}

/// Bytes of an encoded `HostsView`.
pub const VIEW_LEN: usize = 2 + SLOTS * 4 + 1;

impl HostsView {
    pub fn encode(&self, out: &mut [u8]) -> usize {
        out[0] = self.version;
        out[1] = self.active;
        for i in 0..SLOTS {
            out[2 + i * 4] = self.slots[i] as u8;
            out[3 + i * 4..6 + i * 4].copy_from_slice(&self.tails[i]);
        }
        out[2 + SLOTS * 4] = self.error as u8;
        VIEW_LEN
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() != VIEW_LEN || usize::from(b[1]) >= SLOTS {
            return None;
        }
        let mut v = Self {
            version: b[0],
            active: b[1],
            error: HostError::from_u8(b[2 + SLOTS * 4])?,
            ..Self::default()
        };
        for i in 0..SLOTS {
            v.slots[i] = SlotState::from_u8(b[2 + i * 4])?;
            v.tails[i].copy_from_slice(&b[3 + i * 4..6 + i * 4]);
        }
        Some(v)
    }

    /// The live slot's host is connected.
    pub fn connected(&self) -> bool {
        self.slots[usize::from(self.active).min(SLOTS - 1)] == SlotState::Active
    }
}

/// What the glue should advertise right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Advertise {
    /// Nothing (power off, empty slot, or waiting for a key).
    Quiet,
    /// Connectable, directed to the slot's bonded host; `fast` is the short interval.
    Directed { slot: u8, fast: bool },
    /// Undirected, for a bonded host that may use a private address; whoever connects is checked against the bond.
    Open { slot: u8, fast: bool },
    /// Undirected, name `lykboard N`, bondable, LE Secure Connections only.
    Pairing { slot: u8 },
}

/// The glue's answer to "who connected".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerCheck {
    /// The address is (or resolves with the IRK to) the slot's bonded host.
    Match,
    /// Known not to be.
    Mismatch,
    /// Not known yet (a private address the glue cannot resolve): decided by encryption.
    Unknown,
}

/// What to do with a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Accept,
    Drop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Intent {
    Select(u8),
    Pair(u8),
    Forget(u8),
    /// Power went off.
    Off,
    /// Nothing asked: the connection ended (a timeout, a failed pairing).
    Resume,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// No connection: advertising (`advertise`) or quiet.
    Idle,
    /// Connected, not yet proven to be the right host. `paired`: the pairing of this connection is complete.
    Securing {
        since: u32,
        paired: bool,
    },
    Connected,
    /// Disconnecting to do `then`.
    Leaving {
        since: u32,
        then: Intent,
    },
}

/// The slot table and its state. Time is milliseconds that may wrap (`wrapping_sub` throughout).
#[derive(Clone, Copy, Debug)]
pub struct Hosts {
    bonds: [Option<Bond>; SLOTS],
    active: u8,
    powered: bool,
    /// When pairing was asked for; open while within `PAIR_WINDOW_MS`.
    window: Option<u32>,
    phase: Phase,
    /// When the reconnect search began (the start of the directed phase).
    search_since: u32,
    error: HostError,
    save_now: bool,
    dirty_since: Option<u32>,
    reset: bool,
}

impl Hosts {
    pub fn new(settings: &Settings) -> Self {
        Self {
            bonds: settings.bonds,
            active: settings.active.min(SLOTS as u8 - 1),
            powered: false,
            window: None,
            phase: Phase::Idle,
            search_since: 0,
            error: HostError::None,
            save_now: false,
            dirty_since: None,
            reset: false,
        }
    }

    /// The module was reset into Bluetooth mode for pairing (`PAIR_AFTER_RESET`): the window is open from `now`.
    pub const fn open_pairing_at_boot(&mut self, now: u32) {
        self.window = Some(now);
    }

    /// The F723 has the link powered (Active or Idle).
    pub const fn powered(&self) -> bool {
        self.powered
    }

    pub const fn active(&self) -> u8 {
        self.active
    }

    pub const fn bonds(&self) -> &[Option<Bond>; SLOTS] {
        &self.bonds
    }

    /// Writes the table and the active slot into the settings.
    pub const fn export(&self, s: &mut Settings) {
        s.bonds = self.bonds;
        s.active = self.active;
    }

    pub const fn error(&self) -> HostError {
        self.error
    }

    fn bond(&self) -> Option<Bond> {
        self.bonds[usize::from(self.active)]
    }

    const fn pairing_open(&self) -> bool {
        self.window.is_some()
    }

    // ------------------------------------------------------------------------------------------------------------
    // What the glue does

    /// What to advertise, only meaningful while no connection exists.
    pub fn advertise(&self, now: u32) -> Advertise {
        if !self.powered || self.phase != Phase::Idle {
            return Advertise::Quiet;
        }
        let slot = self.active;
        if self.pairing_open() {
            return Advertise::Pairing { slot };
        }
        let Some(bond) = self.bond() else {
            return Advertise::Quiet;
        };
        let elapsed = now.wrapping_sub(self.search_since);
        if elapsed >= SEARCH_MS {
            return Advertise::Quiet;
        }
        if bond.irk.is_none() {
            // a host with no IRK only ever uses its identity address: directed is all it needs
            return Advertise::Directed {
                slot,
                fast: elapsed < FAST_MS,
            };
        }
        if elapsed < DIRECTED_MS {
            Advertise::Directed { slot, fast: true }
        } else {
            Advertise::Open {
                slot,
                fast: elapsed < FAST_MS,
            }
        }
    }

    /// Milliseconds until `advertise` changes by itself (the glue restarts advertising then); `None`: never.
    pub fn deadline(&self, now: u32) -> Option<u32> {
        if !self.powered || self.phase != Phase::Idle {
            return None;
        }
        if let Some(w) = self.window {
            return Some(PAIR_WINDOW_MS.saturating_sub(now.wrapping_sub(w)));
        }
        let bond = self.bond()?;
        let elapsed = now.wrapping_sub(self.search_since);
        let edges: &[u32] = if bond.irk.is_some() {
            &[DIRECTED_MS, FAST_MS, SEARCH_MS]
        } else {
            &[FAST_MS, SEARCH_MS]
        };
        edges.iter().find(|&&e| elapsed < e).map(|e| e - elapsed)
    }

    /// The bond the Bluetooth stack should hold: the live slot's, except while pairing is open (the old host of the
    /// slot must not reconnect then, and the same host may pair again).
    pub fn stack_bond(&self) -> Option<Bond> {
        if self.pairing_open() {
            None
        } else {
            self.bond()
        }
    }

    /// Whether the connection to be made may be bonded (pairing open).
    pub const fn bondable(&self) -> bool {
        self.pairing_open()
    }

    /// Reports may go to the host now.
    pub fn accepts_hid(&self) -> bool {
        self.powered && self.phase == Phase::Connected
    }

    /// The glue must disconnect (after releasing the keys).
    pub const fn leaving(&self) -> bool {
        matches!(self.phase, Phase::Leaving { .. })
    }

    /// The glue has a connection to look after.
    pub const fn linked(&self) -> bool {
        !matches!(self.phase, Phase::Idle)
    }

    /// The module must reset (a switch could not complete). Asked once.
    pub fn take_reset(&mut self) -> bool {
        core::mem::take(&mut self.reset)
    }

    /// The settings should be written now. True once per request: bond changes at once, an active-slot change when it
    /// has stood `SAVE_AFTER_MS`.
    pub fn take_save(&mut self, now: u32) -> bool {
        let due = self
            .dirty_since
            .is_some_and(|t| now.wrapping_sub(t) >= SAVE_AFTER_MS);
        if self.save_now || due {
            self.save_now = false;
            self.dirty_since = None;
            return true;
        }
        false
    }

    /// Milliseconds until a pending debounced save is due.
    pub fn save_deadline(&self, now: u32) -> Option<u32> {
        self.dirty_since
            .map(|t| SAVE_AFTER_MS.saturating_sub(now.wrapping_sub(t)))
    }

    /// For `Status.state`.
    pub fn link_state(&self, now: u32) -> LinkState {
        if !self.powered {
            return LinkState::Off;
        }
        match self.phase {
            Phase::Connected => LinkState::Connected,
            Phase::Securing { .. } | Phase::Leaving { .. } => {
                if self.pairing_open() {
                    LinkState::Pairing
                } else {
                    LinkState::Searching
                }
            }
            Phase::Idle => match self.advertise(now) {
                Advertise::Quiet => LinkState::Off,
                Advertise::Pairing { .. } => LinkState::Pairing,
                _ => LinkState::Searching,
            },
        }
    }

    pub fn view(&self) -> HostsView {
        let mut v = HostsView {
            version: LINK_VERSION,
            active: self.active,
            error: self.error,
            ..HostsView::default()
        };
        for i in 0..SLOTS {
            if let Some(b) = self.bonds[i] {
                v.slots[i] = SlotState::Bonded;
                v.tails[i].copy_from_slice(&b.address[3..]);
            }
        }
        let a = usize::from(self.active);
        if self.pairing_open() {
            v.slots[a] = SlotState::Pairing;
        } else if self.phase == Phase::Connected {
            v.slots[a] = SlotState::Active;
        }
        v
    }

    // ------------------------------------------------------------------------------------------------------------
    // What happens

    /// The F723's power level: on (Active or Idle) or off.
    pub const fn set_power(&mut self, on: bool, now: u32) {
        if on == self.powered {
            return;
        }
        self.powered = on;
        if on {
            self.search_since = now;
            return;
        }
        self.window = None;
        match self.phase {
            Phase::Securing { .. } | Phase::Connected => self.leave(now, Intent::Off),
            Phase::Leaving { .. } => self.leave(now, Intent::Off),
            Phase::Idle => {}
        }
    }

    /// A key was pressed: someone is at the keyboard, so a quiet or slow reconnect search starts again.
    pub fn activity(&mut self, now: u32) {
        if self.powered
            && self.phase == Phase::Idle
            && !self.pairing_open()
            && self.bond().is_some()
            && now.wrapping_sub(self.search_since) >= FAST_MS
        {
            self.search_since = now;
        }
    }

    /// Select Bluetooth slot `slot`.
    pub fn select(&mut self, slot: u8, now: u32) -> Result<(), HostError> {
        if usize::from(slot) >= SLOTS {
            self.error = HostError::BadSlot;
            return Err(HostError::BadSlot);
        }
        match self.phase {
            Phase::Securing { .. } | Phase::Connected
                if slot == self.active && !self.pairing_open() =>
            {
                // already there
                return Ok(());
            }
            Phase::Securing { .. } | Phase::Connected | Phase::Leaving { .. } => {
                self.leave(now, Intent::Select(slot));
                return Ok(());
            }
            Phase::Idle => {}
        }
        self.apply(Intent::Select(slot), now);
        if self.bonds[usize::from(slot)].is_none() {
            self.error = HostError::SelectEmpty;
            return Err(HostError::SelectEmpty);
        }
        Ok(())
    }

    /// Open pairing for `slot` (explicit: the only way pairing starts). The slot's old bond stays until a new one
    /// is complete.
    pub fn pair(&mut self, slot: u8, now: u32) -> Result<(), HostError> {
        if usize::from(slot) >= SLOTS {
            self.error = HostError::BadSlot;
            return Err(HostError::BadSlot);
        }
        match self.phase {
            Phase::Securing { .. } | Phase::Connected | Phase::Leaving { .. } => {
                self.leave(now, Intent::Pair(slot));
            }
            Phase::Idle => self.apply(Intent::Pair(slot), now),
        }
        Ok(())
    }

    /// Delete the bond of `slot`.
    pub fn forget(&mut self, slot: u8, now: u32) -> Result<(), HostError> {
        if usize::from(slot) >= SLOTS {
            self.error = HostError::BadSlot;
            return Err(HostError::BadSlot);
        }
        if slot != self.active {
            // not the live host: nothing connected is touched
            self.bonds[usize::from(slot)] = None;
            self.save_now = true;
        } else if matches!(self.phase, Phase::Idle) {
            self.apply(Intent::Forget(slot), now);
        } else {
            self.leave(now, Intent::Forget(slot));
        }
        Ok(())
    }

    const fn leave(&mut self, now: u32, then: Intent) {
        let since = match self.phase {
            Phase::Leaving { since, .. } => since,
            _ => now,
        };
        self.phase = Phase::Leaving { since, then };
    }

    /// Does `what` with no connection in the way.
    fn apply(&mut self, what: Intent, now: u32) {
        match what {
            Intent::Select(k) => {
                if k != self.active {
                    self.active = k;
                    self.dirty_since = Some(now);
                }
                // a selection ends any pairing and starts a fresh search
                self.window = None;
                self.search_since = now;
                self.error = HostError::None;
            }
            Intent::Pair(k) => {
                if k != self.active {
                    self.active = k;
                    self.dirty_since = Some(now);
                }
                self.window = Some(now);
                self.error = HostError::None;
            }
            Intent::Forget(k) => {
                self.bonds[usize::from(k)] = None;
                self.save_now = true;
                self.search_since = now;
                self.error = HostError::None;
            }
            Intent::Off | Intent::Resume => {
                self.search_since = now;
            }
        }
    }

    /// A host connected (while advertising).
    pub fn connected(&mut self, peer: PeerCheck, now: u32) -> Verdict {
        if !self.powered || self.phase != Phase::Idle {
            return Verdict::Drop;
        }
        if !self.pairing_open() {
            if self.bond().is_none() {
                return Verdict::Drop;
            }
            if peer == PeerCheck::Mismatch {
                self.error = HostError::WrongPeer;
                return Verdict::Drop;
            }
        }
        self.phase = Phase::Securing {
            since: now,
            paired: false,
        };
        Verdict::Accept
    }

    /// The new bond of a finished pairing. `Drop` when it must not be kept (this host is bonded in another slot).
    pub fn pairing_complete(&mut self, bond: Bond) -> Verdict {
        let Phase::Securing {
            since,
            paired: false,
        } = self.phase
        else {
            return Verdict::Drop;
        };
        if !self.pairing_open() {
            // not asked for: never taken
            return Verdict::Drop;
        }
        let a = usize::from(self.active);
        let twice = self
            .bonds
            .iter()
            .enumerate()
            .any(|(i, b)| i != a && b.is_some_and(|b| b.same_host(&bond)));
        if twice {
            self.error = HostError::DuplicateHost;
            return Verdict::Drop;
        }
        self.bonds[a] = Some(bond);
        self.window = None;
        self.save_now = true;
        self.error = HostError::None;
        self.phase = Phase::Securing {
            since,
            paired: true,
        };
        Verdict::Accept
    }

    /// Pairing failed or was refused: drop the connection (the window, if still open, goes on).
    pub const fn pairing_failed(&mut self, now: u32) {
        if matches!(self.phase, Phase::Securing { .. }) {
            self.error = HostError::PairFailed;
            self.leave(now, Intent::Resume);
        }
    }

    /// The link is encrypted with a bonded peer (`conn.is_bonded_peer()`).
    pub const fn secured(&mut self) {
        if let Phase::Securing { paired, .. } = self.phase
            && (paired || !self.pairing_open())
        {
            self.phase = Phase::Connected;
            self.error = HostError::None;
        }
    }

    /// The connection is gone (whoever ended it).
    pub fn disconnected(&mut self, now: u32) {
        match self.phase {
            Phase::Leaving { then, .. } => {
                self.phase = Phase::Idle;
                self.apply(then, now);
            }
            Phase::Securing { .. } | Phase::Connected => {
                self.phase = Phase::Idle;
                self.search_since = now;
            }
            Phase::Idle => {}
        }
    }

    /// The controller refused to advertise or accept.
    pub const fn adv_failed(&mut self) {
        self.error = HostError::AdvFailed;
    }

    /// Timers. Call at least when `deadline` or `tick_deadline` says, and on any event.
    pub fn tick(&mut self, now: u32) {
        match self.phase {
            Phase::Idle => {
                if let Some(w) = self.window
                    && now.wrapping_sub(w) >= PAIR_WINDOW_MS
                {
                    self.window = None;
                    self.error = HostError::PairTimeout;
                    self.search_since = now;
                } else if self.window.is_none()
                    && self.powered
                    && self.bond().is_some()
                    && now.wrapping_sub(self.search_since) >= SEARCH_MS
                    && self.error != HostError::NoHostFound
                {
                    self.error = HostError::NoHostFound;
                }
            }
            Phase::Securing { since, paired } => {
                let limit = if self.pairing_open() || paired {
                    SECURE_PAIRING_MS
                } else {
                    SECURE_BONDED_MS
                };
                if now.wrapping_sub(since) >= limit {
                    self.error = HostError::SecureTimeout;
                    self.leave(now, Intent::Resume);
                }
            }
            Phase::Connected => {}
            Phase::Leaving { since, .. } => {
                if now.wrapping_sub(since) >= LEAVE_MS {
                    self.error = HostError::SwitchTimeout;
                    self.reset = true;
                    // the reset restarts everything; until then nothing more is asked
                    self.phase = Phase::Idle;
                    self.powered = false;
                }
            }
        }
    }

    /// Milliseconds until `tick` has something to do while connected or leaving.
    pub const fn tick_deadline(&self, now: u32) -> Option<u32> {
        match self.phase {
            Phase::Securing { since, paired } => {
                let limit = if self.pairing_open() || paired {
                    SECURE_PAIRING_MS
                } else {
                    SECURE_BONDED_MS
                };
                Some(limit.saturating_sub(now.wrapping_sub(since)))
            }
            Phase::Leaving { since, .. } => Some(LEAVE_MS.saturating_sub(now.wrapping_sub(since))),
            _ => None,
        }
    }
}

// ----------------------------------------------------------------------------------------------------------------
// Held keys across a switch

/// What a host is told, for the one live host: the queue of reports and what it holds down.
///
/// `push` every report from the F723, `pop` what the link can carry (and send it), and call `leave` when the host
/// is changing: it returns the reports that let go of everything the old host was holding. Nothing queued for the
/// old host is ever sent to the next one, and a key that was down at the switch stays masked until it is let go.
#[derive(Clone, Copy, Debug)]
pub struct Router {
    queue: ReportQueue,
    held: Held,
    /// The newest state of each kind that came in (before masking).
    seen: Seen,
    mask: Seen,
}

/// Held state of every kind, as a mask or a newest value.
#[derive(Clone, Copy, Debug, Default)]
struct Seen {
    keyboard: NkroReport,
    consumer: u16,
    buttons: u8,
    pad_buttons: u16,
    /// A stick is off centre.
    stick: bool,
}

impl Seen {
    const fn note(&mut self, r: &Report) {
        match r {
            Report::Keyboard(k) => self.keyboard = *k,
            Report::Consumer(c) => self.consumer = c.usage(),
            Report::Mouse(m) => self.buttons = m.buttons,
            Report::Gamepad(g) => {
                self.pad_buttons = g.buttons;
                self.stick = g.x != 0 || g.y != 0 || g.rx != 0 || g.ry != 0;
            }
        }
    }
}

impl Default for Router {
    fn default() -> Self {
        Self::new()
    }
}

impl Router {
    pub fn new() -> Self {
        Self {
            queue: ReportQueue::new(),
            held: Held::default(),
            seen: Seen::default(),
            mask: Seen::default(),
        }
    }

    /// A report from the F723, for whoever the live host is.
    pub fn push(&mut self, r: Report, now: u32) {
        self.seen.note(&r);
        let r = self.masked(r);
        self.queue.push(r, now);
    }

    /// Applies the mask of keys that were down at the switch, and lets it shrink as they are let go.
    fn masked(&mut self, r: Report) -> Report {
        match r {
            Report::Keyboard(mut k) => {
                for (b, m) in k.0.iter_mut().zip(self.mask.keyboard.0.iter_mut()) {
                    *m &= *b;
                    *b &= !*m;
                }
                Report::Keyboard(k)
            }
            Report::Consumer(c) => {
                if self.mask.consumer != 0 && c.usage() == self.mask.consumer {
                    Report::Consumer(ConsumerReport::new(0))
                } else {
                    self.mask.consumer = 0;
                    r
                }
            }
            Report::Mouse(mut m) => {
                self.mask.buttons &= m.buttons;
                m.buttons &= !self.mask.buttons;
                Report::Mouse(m)
            }
            Report::Gamepad(mut g) => {
                self.mask.pad_buttons &= g.buttons;
                g.buttons &= !self.mask.pad_buttons;
                if self.mask.stick {
                    if g.x == 0 && g.y == 0 && g.rx == 0 && g.ry == 0 {
                        self.mask.stick = false;
                    } else {
                        g.x = 0;
                        g.y = 0;
                        g.rx = 0;
                        g.ry = 0;
                    }
                }
                Report::Gamepad(g)
            }
        }
    }

    /// The next report to send; counts as sent (what the host holds).
    pub fn pop(&mut self, now: u32) -> Option<Report> {
        let r = self.queue.pop(now)?;
        self.held.note(&r);
        Some(r)
    }

    /// A report `pop` gave never arrived.
    pub fn requeue(&mut self, r: Report, now: u32) {
        self.queue.requeue(r, now);
    }

    pub const fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// A host connected and is ready: what is held is said to it.
    pub fn connect(&mut self, now: u32) {
        self.queue.reconnect(now);
    }

    /// The connection ended by itself: whoever held keys is gone, so there is nothing left to release.
    pub fn link_lost(&mut self) {
        self.held = Held::default();
    }

    /// What the live host still holds (to release it before it is left or the link is dropped).
    pub const fn holding(&self) -> bool {
        self.held.any()
    }

    /// The host is being left: the reports that let go of what it holds, then a clean start for the next host.
    pub fn leave(&mut self) -> impl Iterator<Item = Report> + use<> {
        let releases = self.held.release();
        self.queue = ReportQueue::new();
        self.mask = self.seen;
        releases
    }
}

/// Reports that never need a host: used by tests and the glue to build "all up".
pub const ALL_UP: [Report; 4] = [
    Report::Keyboard(NkroReport([0; steno_common::hid::NKRO_REPORT_LEN])),
    Report::Consumer(ConsumerReport([0; 2])),
    Report::Mouse(MouseReport::ZERO),
    Report::Gamepad(GamepadReport::ZERO),
];

// ----------------------------------------------------------------------------------------------------------------
// What the F723 shows

/// How a host change is shown (the LED alert, `steno_leds::engine::Alert::Host`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Indication {
    /// Slot (1-based) selected, looking for its host.
    Searching(u8),
    Connected(u8),
    Pairing(u8),
    Error,
}

impl Indication {
    /// How long it is shown (ms).
    pub const fn ms(self) -> u32 {
        match self {
            Self::Searching(_) => 2_500,
            Self::Connected(_) => 1_500,
            Self::Pairing(_) => 5_000,
            Self::Error => 3_000,
        }
    }
}

/// What to show when the radio's view changes from `prev` to `now`.
///
/// A new error, a new live slot, a slot that
/// became connected or opened pairing. Nothing for the first view after a start and nothing for a view that did not
/// change, so a keyboard that is just sitting there is not blinking.
pub fn indication(prev: Option<&HostsView>, now: &HostsView) -> Option<Indication> {
    let prev = prev?;
    if now.error != HostError::None && now.error != prev.error {
        return Some(Indication::Error);
    }
    let a = usize::from(now.active).min(SLOTS - 1);
    let slot = now.active + 1;
    let changed = now.active != prev.active
        || now.slots[a] != prev.slots[usize::from(prev.active).min(SLOTS - 1)];
    if !changed {
        return None;
    }
    match now.slots[a] {
        SlotState::Pairing => Some(Indication::Pairing(slot)),
        SlotState::Active => Some(Indication::Connected(slot)),
        SlotState::Bonded => Some(Indication::Searching(slot)),
        SlotState::Empty => None,
    }
}
