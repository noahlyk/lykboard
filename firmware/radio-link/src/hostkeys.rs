//! The key chords that choose a Bluetooth host, as a state machine over what the scan sees (host-tested, no keys
//! of its own: `app/src/wireless.rs` feeds it and takes the keys it uses out of the report).
//!
//! All chords are made with the physical `Fn` key held (as the other radio keys), on the thumb keys the radio keys
//! already use, so no keymap, steno or typing layout changes:
//!
//! | Chord | Does |
//! |---|---|
//! | `Fn` + `Enter` (T2), tap | Bluetooth, on the live slot (as before) |
//! | `Fn` + `Enter` held + `1` / `2` / `3` | Bluetooth slot 1 / 2 / 3 (the mode too, from the dongle) |
//! | `Fn` + `Del` (T3) held 2 s | pair a new host into the live slot (as before) |
//! | `Fn` + `Del` + `1` / `2` / `3`, held 2 s | pair a new host into that slot |
//!
//! The digit keys are the number row keys 1 to `SLOTS`, taken only while `Enter` or `Del` is held with `Fn` (and
//! never while the host's passkey is being typed): a digit pressed by itself, or with `Fn` alone (F13 to F24),
//! does what it did.

use crate::settings::SLOTS;

/// How long `Del` is held to pair (the same two seconds as the other destructive radio key).
pub const PAIR_HOLD_MS: u32 = 2000;

/// What the scan sees of the keys that matter here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// The physical Fn key is down.
    pub fn_held: bool,
    /// T2 (Enter).
    pub ble: bool,
    /// T3 (Del).
    pub pair: bool,
    /// Number row 1.. (only the keys that are free to be taken: see the module doc).
    pub digits: [bool; SLOTS],
    /// The host is asking for a passkey: digits are typed, not chords.
    pub passkey: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Bluetooth mode, the live slot.
    Ble,
    /// Bluetooth slot (0-based).
    Select(u8),
    /// Pair a new host into the live slot.
    PairActive,
    /// Pair a new host into this slot (0-based).
    PairSlot(u8),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct HostKeys {
    ble_down: bool,
    ble_used: bool,
    pair_since: Option<u32>,
    pair_target: Option<u8>,
    pair_fired: bool,
    digits: [bool; SLOTS],
}

impl HostKeys {
    pub const fn new() -> Self {
        Self {
            ble_down: false,
            ble_used: false,
            pair_since: None,
            pair_target: None,
            pair_fired: false,
            digits: [false; SLOTS],
        }
    }

    /// No key of these chords is down and nothing waits for one to come up: a scan with nothing held changes nothing.
    pub fn idle(&self) -> bool {
        !self.ble_down
            && self.pair_since.is_none()
            && !self.pair_fired
            && self.digits == [false; SLOTS]
    }

    /// The Fn+Enter press going on was part of another chord (the Rocket League chord, `steno_common::rocket`): its
    /// release selects nothing.
    pub const fn consume_ble(&mut self) {
        if self.ble_down {
            self.ble_used = true;
        }
    }

    /// Whether this scan's digit presses count (a chord key is held, Fn is, and no passkey is being typed).
    const fn digits_live(&self, s: Snapshot) -> bool {
        s.fn_held
            && !s.passkey
            && ((self.ble_down && s.ble) || (self.pair_since.is_some() && s.pair))
    }

    /// Call every scan. At most two actions (a selection and the pairing hold completing together).
    pub fn scan(&mut self, s: &Snapshot, now: u32) -> [Option<Action>; 2] {
        let mut out = [None; 2];
        let mut n = 0;
        let mut push = |a: Action| {
            if n < 2 {
                out[n] = Some(a);
                n += 1;
            }
        };
        // Enter: taken on the press with Fn; the tap acts on the release
        if s.ble && s.fn_held && !self.ble_down {
            self.ble_down = true;
            self.ble_used = false;
        }
        // Del: the hold starts on the press with Fn
        if s.pair && s.fn_held && self.pair_since.is_none() && !self.pair_fired {
            self.pair_since = Some(now);
            self.pair_target = None;
        }
        // digits pressed now (rising edges)
        let live = self.digits_live(*s);
        for (d, (&down, was)) in s.digits.iter().zip(self.digits.iter_mut()).enumerate() {
            let fresh = down && !*was;
            *was = down;
            if !fresh || !live {
                continue;
            }
            let d = d as u8;
            if self.ble_down && s.ble {
                self.ble_used = true;
                push(Action::Select(d));
            } else if self.pair_since.is_some() && s.pair && !self.pair_fired {
                self.pair_target = Some(d);
            }
        }
        // Del held long enough
        if let Some(t) = self.pair_since
            && !self.pair_fired
            && s.pair
            && s.fn_held
            && now.wrapping_sub(t) >= PAIR_HOLD_MS
        {
            self.pair_fired = true;
            push(
                self.pair_target
                    .map_or(Action::PairActive, Action::PairSlot),
            );
        }
        // releases
        if self.ble_down && !s.ble {
            self.ble_down = false;
            if !self.ble_used {
                push(Action::Ble);
            }
        }
        if self.pair_since.is_some() && !(s.pair && s.fn_held) {
            self.pair_since = None;
        }
        if !s.pair {
            self.pair_fired = false;
        }
        out
    }
}
