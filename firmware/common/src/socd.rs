//! SOCD (simultaneous opposing cardinal directions) handling for configured key pairs.
//!
//! Layering, per pair of keys A and B:
//!
//! - Rapid trigger (`rt`) decides WHEN each key turns on and off. Its output is the `down` input here.
//! - SOCD decides WHICH key of a pair is allowed through while both are `down`. It never turns a key on that rapid
//!   trigger has off: the output is always a subset of the input, and at most one key of a pair is ever output.
//! - A suppressed key keeps running its own rapid trigger state machine, so when it becomes the winner again it
//!   reflects where the finger really is.
//!
//! A pair with mode `Off` is not touched at all. Keys that are in no pair are never touched. A key may be in at
//! most one pair that is not `Off`.
//!
//! Modes, when both keys are down:
//!
//! | mode             | result                                                                                          |
//! |------------------|-------------------------------------------------------------------------------------------------|
//! | `Neutral`        | neither key; the one still held comes back when the other goes up                              |
//! | `LastInputWins`  | the key that went down most recently; the earlier key is cancelled even if past actuation, and |
//! |                  | comes back when the winner goes up and it is still down (last-input priority)                  |
//! | `FirstInputWins` | the key that went down first; the later key is ignored until the first goes up                 |
//! | `DepthWins`      | the key pressed deeper (scaled depth, 0..=1000); the winner changes only when the other key is |
//! |                  | deeper by more than `hysteresis`, so near-equal depths do not flicker (depth priority)              |
//!
//! "Went down" is the rapid trigger press edge: a key that rapid trigger releases and presses again counts as a
//! new input. When both keys go down in the same scan (125 us apart is not an order) the deeper one counts as the
//! more significant: it wins under `LastInputWins`, `FirstInputWins` and `DepthWins` alike, ties going to key A.
//!
//! Cost per scan: O(number of configured pairs), no division, no heap, no floats.

use crate::keytable::NUM_KEYS;
use crate::settings::TRAVEL_FULL;

/// SOCD pairs per profile.
pub const MAX_SOCD_PAIRS: usize = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum SocdMode {
    #[default]
    Off = 0,
    Neutral = 1,
    LastInputWins = 2,
    FirstInputWins = 3,
    DepthWins = 4,
}

impl SocdMode {
    pub const ALL: [Self; 5] = [
        Self::Off,
        Self::Neutral,
        Self::LastInputWins,
        Self::FirstInputWins,
        Self::DepthWins,
    ];

    pub const fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::Off,
            1 => Self::Neutral,
            2 => Self::LastInputWins,
            3 => Self::FirstInputWins,
            4 => Self::DepthWins,
            _ => return None,
        })
    }

    /// Name used by the host tool.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Neutral => "neutral",
            Self::LastInputWins => "last",
            Self::FirstInputWins => "first",
            Self::DepthWins => "depth",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.name() == s)
    }
}

/// One configured pair.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SocdPair {
    /// Key indices (not key ids).
    pub key_a: u8,
    pub key_b: u8,
    pub mode: SocdMode,
    /// `DepthWins` only: the other key must be deeper by more than this (thousandths of travel) to take over.
    pub hysteresis: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairError {
    /// A key index at or beyond `NUM_KEYS`.
    BadKey,
    /// Both keys of an active pair are the same key.
    SameKey,
    /// `hysteresis` beyond the full travel.
    BadHysteresis,
}

impl SocdPair {
    pub const fn is_active(&self) -> bool {
        !matches!(self.mode, SocdMode::Off)
    }

    pub const fn validate(&self) -> Result<(), PairError> {
        if self.key_a as usize >= NUM_KEYS || self.key_b as usize >= NUM_KEYS {
            return Err(PairError::BadKey);
        }
        if self.is_active() && self.key_a == self.key_b {
            return Err(PairError::SameKey);
        }
        if self.hysteresis > TRAVEL_FULL {
            return Err(PairError::BadHysteresis);
        }
        Ok(())
    }

    pub const fn contains(&self, key: u8) -> bool {
        self.key_a == key || self.key_b == key
    }
}

/// True if no key appears in two pairs that are both active (the pairs must also each be valid).
pub fn pairs_consistent(pairs: &[SocdPair]) -> bool {
    for (i, p) in pairs.iter().enumerate() {
        if p.validate().is_err() {
            return false;
        }
        if !p.is_active() {
            continue;
        }
        for q in &pairs[i + 1..] {
            if q.is_active() && (q.contains(p.key_a) || q.contains(p.key_b)) {
                return false;
            }
        }
    }
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    A,
    B,
}

impl Side {
    const fn other(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }
}

/// Running state of one pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairState {
    prev_a: bool,
    prev_b: bool,
    /// Side that went down most recently (`First`: the other one is the older input). Meaningful while both are down.
    newer: Side,
    /// `DepthWins`: current winner. Set to the lone key while only one is down.
    depth_winner: Side,
}

impl Default for PairState {
    fn default() -> Self {
        Self::new()
    }
}

impl PairState {
    pub const fn new() -> Self {
        Self {
            prev_a: false,
            prev_b: false,
            newer: Side::A,
            depth_winner: Side::A,
        }
    }

    /// Resolves one scan. `down_*` is the rapid trigger state, `depth_*` the scaled depth (0..=1000) of each key.
    /// Returns which keys to let through, `(out_a, out_b)`; at most one is true unless the mode is `Off`.
    pub fn resolve(
        &mut self,
        pair: &SocdPair,
        down_a: bool,
        down_b: bool,
        depth_a: u16,
        depth_b: u16,
    ) -> (bool, bool) {
        let rise_a = down_a && !self.prev_a;
        let rise_b = down_b && !self.prev_b;
        self.prev_a = down_a;
        self.prev_b = down_b;
        if pair.mode == SocdMode::Off {
            return (down_a, down_b);
        }
        // The deeper key; ties go to A.
        let deeper = if depth_b > depth_a { Side::B } else { Side::A };
        if rise_a && rise_b {
            self.newer = if pair.mode == SocdMode::FirstInputWins {
                deeper.other()
            } else {
                deeper
            };
        } else if rise_a {
            self.newer = Side::A;
        } else if rise_b {
            self.newer = Side::B;
        }
        let winner = match (down_a, down_b) {
            (false, false) => return (false, false),
            (true, false) => {
                self.depth_winner = Side::A;
                Side::A
            }
            (false, true) => {
                self.depth_winner = Side::B;
                Side::B
            }
            (true, true) => match pair.mode {
                SocdMode::Off => return (down_a, down_b),
                SocdMode::Neutral => return (false, false),
                SocdMode::LastInputWins => self.newer,
                SocdMode::FirstInputWins => self.newer.other(),
                SocdMode::DepthWins => {
                    if rise_a && rise_b {
                        self.depth_winner = deeper;
                    } else {
                        let (w, o) = match self.depth_winner {
                            Side::A => (depth_a, depth_b),
                            Side::B => (depth_b, depth_a),
                        };
                        if u32::from(o) > u32::from(w) + u32::from(pair.hysteresis) {
                            self.depth_winner = self.depth_winner.other();
                        }
                    }
                    self.depth_winner
                }
            },
        };
        (winner == Side::A, winner == Side::B)
    }
}
