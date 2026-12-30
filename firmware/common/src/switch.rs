//! When a profile switch happens and who may ask for one.
//!
//! - A switch happens **at once**, as keymux's does: the next scan runs on the new profile. A key that is down
//!   keeps what it latched at its key-down (its action, and whether it was a raw key) until it comes up, and keys
//!   pressed after the switch use the new profile. Nothing waits for the keys to come up, so no press or release
//!   crosses profiles and no key can stay stuck. The rapid-trigger engine re-seeds every key from its depth on a
//!   switch without reporting an edge (`engine`), so a held key's release comes from the new profile's thresholds,
//!   exactly once. Only the steno mode (strokes to the brain, `steno_hands::mode`) still starts and ends at
//!   all-keys-up, because a stroke is a chord and half of one is no stroke.
//! - The host (`ActivateProfile`, keymux following the focused window) asks with `host_request`.
//! - An on-board `Profile` key asks with `board_toggle`: it switches and sets the **override**; while it is
//!   on, ordinary host requests are refused (`Status::Overridden`). The next on-board toggle ends it: pressing the
//!   key of the slot that is already overriding hands control back to the host (no switch); pressing another slot's
//!   key switches and keeps the override. Entering the raw profile (`board_switch`) takes the override; leaving it
//!   (`board_leave`) switches back and hands control back.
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
    event: Option<Event>,
}

impl Switcher {
    pub const fn new() -> Self {
        Self {
            pending: None,
            override_on: false,
            event: None,
        }
    }

    pub const fn override_on(&self) -> bool {
        self.override_on
    }

    /// The slot a switch has been asked for and the scan has not applied yet.
    pub const fn pending(&self) -> Option<u8> {
        match self.pending {
            Some((s, _)) => Some(s),
            None => None,
        }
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

    /// The host's game mode flag moved the board between typing and gaming, which are one profile to the owner: the
    /// override stays as it is.
    pub const fn follow_game(&mut self, slot: u8) {
        self.pending = Some((slot, Source::Host));
    }

    /// A switch by an on-board key that never hands control back (the game mode key).
    pub const fn board_switch(&mut self, slot: u8) {
        self.override_on = true;
        self.pending = Some((slot, Source::Board));
    }

    /// A switch back from the raw profile: to `slot`, and the override ends (the host may switch again).
    pub const fn board_leave(&mut self, slot: u8) {
        self.override_on = false;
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

    /// The switch to apply now, if one was asked for. A switch to the slot that runs is still reported (the host
    /// learns the state) but changes nothing.
    pub const fn poll(&mut self) -> Option<u8> {
        let Some((slot, source)) = self.pending.take() else {
            return None;
        };
        self.event = Some(Event {
            slot,
            source,
            override_on: self.override_on,
        });
        Some(slot)
    }

    /// No switch waits to be applied and none waits to be reported.
    pub const fn idle(&self) -> bool {
        self.pending.is_none() && self.event.is_none()
    }

    /// The last switch, once.
    pub const fn take_event(&mut self) -> Option<Event> {
        self.event.take()
    }
}
