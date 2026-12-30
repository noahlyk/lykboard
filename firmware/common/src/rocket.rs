//! The Rocket League chord: Fn held + the steno chord ROBGT turns on Rocket League mode (`extras::WasdMap::ROCKET`:
//! A and D steer on the gamepad stick, W and S keep typing) in the active slot.
//!
//! The chord is the five physical keys of steno `R-` `O-` `-B` `-G` `-T` in `plover::MAP` (F, the inner left thumb
//! key, K, L, P on QWERTY), struck while the Fn layer is on. **Rule:** every one of the five goes down while Fn is
//! held, all five are down together before any of them is let go, and the last goes down within
//! [`CHORD_WINDOW_MS`] of the first. It starts from none of the five down: keys pressed before Fn do not count, and
//! a chord key pressed while another one is already held (Fn+F as Shift, then K for Up) goes through at once.
//!
//! While a chord may still be coming (a chord key went down with Fn held and nothing has ruled the chord out), the
//! chord keys pressed so far are **held back** from the keymap, so their Fn-layer actions (Shift, the arrows, Insert,
//! Enter) never fire when the chord is struck: the five are swallowed, each until it is let go. Anything that rules it
//! out lets the held keys go at once, in the order they went down, before whatever ruled it out is handled, so the
//! keymap sees the same presses in the same order as without this, only later:
//!
//! - any other key goes down or up (Fn's own release included), or the Fn layer is off;
//! - a chord key is let go (a held key that is already up is replayed as a tap, down for [`REPLAY_SCANS`] scans);
//! - [`CHORD_WINDOW_MS`] after the first chord key, the chord is not complete (a chord key held alone, such as
//!   Fn+K for Up, starts that much later).
//!
//! Without Fn the gate does nothing at all (no delay on typing). Host-tested in `tests/rocket.rs`; `app` runs it
//! once per full pass, before the keymap's presses and releases.

use crate::keytable::{NUM_KEYS, key_index};

/// The chord's keys, in steno order: R- (F), O- (inner left thumb), -B (K), -G (L), -T (P).
pub const CHORD_IDS: [&str; 5] = ["R4C5", "T2", "R4C9", "R4C10", "R3C11"];
/// The same, as key indices.
pub const CHORD_KEYS: [u8; 5] = {
    let mut k = [0u8; 5];
    let mut n = 0;
    while n < 5 {
        k[n] = match key_index(CHORD_IDS[n]) {
            Some(i) => i as u8,
            None => panic!("layout has no such key"),
        };
        n += 1;
    }
    k
};
/// From the first chord key's press to the last's, at most (a steno chord lands well inside it).
pub const CHORD_WINDOW_MS: u32 = 80;
/// A held key let go before the chord was ruled out is replayed as a tap this many scans long (1 ms at 8 kHz, the
/// keymap's own tap length).
pub const REPLAY_SCANS: u8 = 8;

const N: usize = CHORD_KEYS.len();

/// Which chord slot key `i` is.
fn slot(i: usize) -> Option<usize> {
    CHORD_KEYS.iter().position(|&k| k as usize == i)
}

/// Held keys let go this scan, in the order they went down: press each into the keymap before the scan's own
/// presses and releases.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flush {
    keys: [u8; N],
    n: usize,
}

impl Flush {
    pub fn keys(&self) -> &[u8] {
        &self.keys[..self.n]
    }

    const fn push(&mut self, k: u8) {
        if self.n < N {
            self.keys[self.n] = k;
            self.n += 1;
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RocketChord {
    /// The five keys' physical state at the last scan.
    prev: [bool; N],
    /// A chord may be coming: the time of its first key.
    since: Option<u32>,
    /// Went down since `since`.
    struck: [bool; N],
    /// Held back from the keymap, in press order (chord slots), `n_held` of them.
    held: [u8; N],
    n_held: usize,
    /// Part of a struck chord: hidden from the keymap until let go.
    swallowed: [bool; N],
    /// Scans left of a replayed tap.
    replay: [u8; N],
    /// The chord was struck since the last `take_chord`.
    fired: bool,
}

impl RocketChord {
    pub const fn new() -> Self {
        Self {
            prev: [false; N],
            since: None,
            struck: [false; N],
            held: [0; N],
            n_held: 0,
            swallowed: [false; N],
            replay: [0; N],
            fired: false,
        }
    }

    /// Forget everything (calibration, a release of every key). Held keys are dropped, not replayed.
    pub const fn reset(&mut self) {
        *self = Self::new();
    }

    /// Nothing held, swallowed or replayed and no chord waiting to be taken: a scan with the same keys changes
    /// nothing (the pass may rest).
    pub fn calm(&self) -> bool {
        self.since.is_none()
            && !self.fired
            && !self.swallowed.contains(&true)
            && self.replay == [0; N]
    }

    /// True once after the chord was struck.
    pub const fn take_chord(&mut self) -> bool {
        let f = self.fired;
        self.fired = false;
        f
    }

    /// One scan. `physical`: the keys the fingers hold (before the radio takes Fn+Enter); `down`: what the keymap is
    /// about to see (held and swallowed keys are taken out of it, replayed ones put in); `latched(i)`: key `i` is
    /// down in the keymap now; `fn_on`: the Fn layer is on. Returns the held keys to press now, in order.
    pub fn scan(
        &mut self,
        physical: &[bool; NUM_KEYS],
        down: &mut [bool; NUM_KEYS],
        latched: impl Fn(usize) -> bool,
        fn_on: bool,
        now: u32,
    ) -> Flush {
        let mut flush = Flush::default();
        let phys: [bool; N] = core::array::from_fn(|j| physical[CHORD_KEYS[j] as usize]);
        let fresh: [bool; N] = core::array::from_fn(|j| down[CHORD_KEYS[j] as usize]);
        let pressed: [bool; N] = core::array::from_fn(|j| phys[j] && !self.prev[j]);
        self.prev = phys;
        for j in 0..N {
            let k = CHORD_KEYS[j] as usize;
            if self.swallowed[j] {
                if phys[j] {
                    down[k] = false;
                } else {
                    self.swallowed[j] = false;
                }
            }
            if self.replay[j] > 0 {
                self.replay[j] -= 1;
                down[k] = true;
            }
        }
        // another key goes down or up this scan: it rules a coming chord out, and starts none
        let other_edge = (fn_on || self.since.is_some())
            && (0..NUM_KEYS).any(|i| slot(i).is_none() && down[i] != latched(i));
        if let Some(since) = self.since {
            let let_go = (0..N).any(|j| self.struck[j] && !phys[j]);
            let late = now.wrapping_sub(since) >= CHORD_WINDOW_MS;
            if !fn_on || other_edge || let_go || late {
                for &j in &self.held[..self.n_held] {
                    let j = usize::from(j);
                    let k = CHORD_KEYS[j];
                    flush.push(k);
                    down[k as usize] = true;
                    if !fresh[j] {
                        // let go before it was ruled out: a tap
                        self.replay[j] = REPLAY_SCANS;
                    }
                }
                self.since = None;
                self.n_held = 0;
                self.struck = [false; N];
            }
        }
        // a chord starts from none of the five down: with one already held (Shift on F, say) it cannot come, and
        // the new key goes through at once
        let fresh_start = (0..N).all(|j| pressed[j] || !phys[j]);
        if fn_on && !other_edge && (self.since.is_some() || fresh_start) {
            for j in 0..N {
                if !pressed[j] || self.swallowed[j] {
                    continue;
                }
                if self.since.is_none() {
                    self.since = Some(now);
                    self.struck = [false; N];
                    self.n_held = 0;
                }
                self.struck[j] = true;
                if fresh[j] {
                    self.held[self.n_held] = j as u8;
                    self.n_held += 1;
                }
            }
        }
        if self.since.is_some() {
            if (0..N).all(|j| self.struck[j] && phys[j]) {
                // the chord: none of the five reaches the keymap, each until it is let go
                self.swallowed = [true; N];
                self.since = None;
                self.n_held = 0;
                self.struck = [false; N];
                self.fired = true;
                for &k in &CHORD_KEYS {
                    down[k as usize] = false;
                }
            } else {
                for &j in &self.held[..self.n_held] {
                    down[CHORD_KEYS[usize::from(j)] as usize] = false;
                }
            }
        }
        flush
    }
}
