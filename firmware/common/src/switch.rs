//! When a profile switch happens and who may ask for one.
//!
//! - A switch waits until **all keys are up** (no key latched, `set_keys_down(false)`), so no key changes meaning
//!   under a finger and no stale press or release crosses profiles.
//! - The host (`ActivateProfile`, keymux following the focused window) asks with `host_request`.
//! - An on-board `Profile` key asks with `board_toggle`: it switches and sets the **override**; while it is
//!   on, ordinary host requests are refused (`Status::Overridden`). The next on-board toggle ends it: pressing the
//!   key of the slot that is already overriding hands control back to the host (no switch); pressing another slot's
//!   key switches and keeps the override.
//! - A host request marked as caused by a window or focus change (`focus_request`) ends the override.
//! - Every switch that happens is reported once (`take_event`), for the event the board pushes to the host.

/// Who asked for a switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Source {
    Host = 0,
    Board = 1,
    /// Recovery combo at plug-in (`recovery`).
    Recovery = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub slot: u8,
    pub source: Source,
    /// The on-board override is on after this switch.
    pub override_on: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The on-board override is on.
    Overridden,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Switcher {
    pending: Option<(u8, Source)>,
    override_on: bool,
    keys_down: bool,
    event: Option<Event>,
}

impl Switcher {
    pub const fn new() -> Self {
        Self {
            pending: None,
            override_on: false,
            keys_down: false,
            event: None,
        }
    }

    pub const fn override_on(&self) -> bool {
        self.override_on
    }

    /// The slot a switch is waiting to go to (keys still down).
    pub const fn pending(&self) -> Option<u8> {
        match self.pending {
            Some((s, _)) => Some(s),
            None => None,
        }
    }

    pub const fn set_keys_down(&mut self, down: bool) {
        self.keys_down = down;
    }

    pub const fn keys_down(&self) -> bool {
        self.keys_down
    }

    pub const fn host_request(&mut self, slot: u8) -> Result<(), Refused> {
        if self.override_on {
            return Err(Refused::Overridden);
        }
        self.pending = Some((slot, Source::Host));
        Ok(())
    }

    /// The host's focused window changed: the override ends and the switch happens.
    pub const fn focus_request(&mut self, slot: u8) {
        self.override_on = false;
        self.pending = Some((slot, Source::Host));
    }

    /// A switch by an on-board key that never hands control back (the game mode key).
    pub const fn board_switch(&mut self, slot: u8) {
        self.override_on = true;
        self.pending = Some((slot, Source::Board));
    }

    /// An on-board profile key for `slot` went down; `active` is the slot running now.
    pub const fn board_toggle(&mut self, slot: u8, active: u8) {
        let target = match self.pending {
            Some((s, _)) => s,
            None => active,
        };
        if self.override_on && slot == target {
            self.override_on = false;
            return;
        }
        self.override_on = true;
        self.pending = Some((slot, Source::Board));
    }

    /// A switch decided by the board itself (recovery), applied like any other.
    pub const fn force(&mut self, slot: u8, source: Source) {
        self.pending = Some((slot, source));
    }

    /// The switch to apply now, if one is waiting and every key is up. `active` is the slot running now; a switch
    /// to it is still reported (the host learns the state) but changes nothing.
    pub const fn poll(&mut self, active: u8) -> Option<u8> {
        if self.keys_down {
            return None;
        }
        let Some((slot, source)) = self.pending.take() else {
            return None;
        };
        let _ = active;
        self.event = Some(Event {
            slot,
            source,
            override_on: self.override_on,
        });
        Some(slot)
    }

    /// The last switch, once.
    pub const fn take_event(&mut self) -> Option<Event> {
        self.event.take()
    }
}
