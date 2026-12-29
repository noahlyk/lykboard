//! Crack assist: a key that one finger only got part way down, on the crack between it and its partner, counts too.
//!
//! The pairs and their levels are `steno_common::crack`. It adds to the keys the rapid-trigger engine says are down,
//! before the chord capture; it never takes one away and never touches a key that is in no pair with a level. A short
//! key counts when all of this holds:
//!
//! - its partner is down by the normal thresholds (never a key that was itself only assisted);
//! - it is deeper than the level (the pair's percentage of its own actuation);
//! - it got there within [`WINDOW_MS`] of its partner going down, before or after: one finger landing on both. A
//!   finger that was already resting that deep is not that;
//! - it has been up (above three quarters of the level) since it was last down: a key on its way back up after its own
//!   stroke is not pressed again.
//!
//! It then stays down until it is back above three quarters of the level (or is really pressed, and then its own
//! release point rules). The depth-stroke engine does not use this (it has its own judgement of light keys).

use steno_common::crack::{KEYS, Levels, is_off};
use steno_common::keytable::{NUM_KEYS, key_index};

/// How far apart the two keys of one finger may land.
pub const WINDOW_MS: u32 = 50;

const fn at(id: &str) -> usize {
    match key_index(id) {
        Some(i) => i,
        None => panic!("a crack pair names a key id that is not in the key table"),
    }
}

/// (pair, key, key) as key indices.
const PAIRS: [(usize, usize, usize); KEYS.len()] = {
    let mut out = [(0, 0, 0); KEYS.len()];
    let mut i = 0;
    while i < KEYS.len() {
        out[i] = (KEYS[i].0, at(KEYS[i].1), at(KEYS[i].2));
        i += 1;
    }
    out
};

/// One key as the normal thresholds see it.
#[derive(Clone, Copy, Debug)]
struct Real {
    /// Down by the normal thresholds, and since when.
    down: bool,
    down_at: u32,
}

/// One key as the short one of one pair (a top-row key is in its column's pair and under the number bar, each with
/// its own level).
#[derive(Clone, Copy, Debug)]
struct Short {
    /// Back up since it was last down.
    armed: bool,
    /// Counting by assist.
    held: bool,
    /// Since when it has been past its level.
    deep_at: Option<u32>,
}

const REAL: Real = Real {
    down: false,
    down_at: 0,
};
const SHORT: Short = Short {
    armed: false,
    held: false,
    deep_at: None,
};

#[derive(Clone, Debug)]
pub struct Crack {
    keys: [Real; NUM_KEYS],
    short: [[Short; 2]; PAIRS.len()],
    /// Something may differ from `Crack::new()` (a step ran since the last reset): `reset` is one branch otherwise,
    /// which matters because the scan resets it every scan while crack assist is off.
    dirty: bool,
}

impl Default for Crack {
    fn default() -> Self {
        Self::new()
    }
}

impl Crack {
    pub const fn new() -> Self {
        Self {
            keys: [REAL; NUM_KEYS],
            short: [[SHORT; 2]; PAIRS.len()],
            dirty: false,
        }
    }

    /// Forgets everything: a key counts again only after it has been seen up.
    pub const fn reset(&mut self) {
        if self.dirty {
            *self = Self::new();
        }
    }

    /// Some key is counting by assist.
    pub fn busy(&self) -> bool {
        self.dirty && self.short.iter().flatten().any(|s| s.held)
    }

    /// One scan: `down` are the keys down by the normal thresholds, `depth` every key's depth after its dead zones,
    /// `actuation` its actuation. Returns `down` with the assisted keys added.
    pub fn step(
        &mut self,
        levels: &Levels,
        down: &[bool; NUM_KEYS],
        depth: &[u16; NUM_KEYS],
        actuation: &[u16; NUM_KEYS],
        ms: u32,
    ) -> [bool; NUM_KEYS] {
        let mut out = *down;
        if is_off(levels) {
            self.reset();
            return out;
        }
        self.dirty = true;
        for (i, k) in self.keys.iter_mut().enumerate() {
            if down[i] && !k.down {
                k.down_at = ms;
            }
            k.down = down[i];
        }
        for (&(pair, a, b), sides) in PAIRS.iter().zip(&mut self.short) {
            if levels[pair] == 0 {
                *sides = [SHORT; 2];
                continue;
            }
            for ((i, partner), s) in [(a, b), (b, a)].into_iter().zip(sides) {
                // its level, whether it is up, since when it is deep
                let level = u32::from(actuation[i]) * u32::from(levels[pair]) / 100;
                let d = u32::from(depth[i]);
                if d * 4 < level * 3 {
                    s.armed = true;
                    s.held = false;
                    s.deep_at = None;
                } else if d >= level {
                    s.deep_at.get_or_insert(ms);
                } else {
                    s.deep_at = None;
                }
                if down[i] {
                    s.armed = false;
                    s.held = false;
                    continue;
                }
                let p = self.keys[partner];
                if p.down
                    && s.armed
                    && s.deep_at
                        .is_some_and(|t| t.abs_diff(p.down_at) <= WINDOW_MS)
                {
                    s.held = true;
                    s.armed = false;
                }
                out[i] |= s.held;
            }
        }
        out
    }
}
