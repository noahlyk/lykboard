//! Tap-dance (keymux `actions/dt.rs`): one action on a tap, another on a second tap within the window, and the
//! first held when the key stays down past the tapping term.
//!
//! Only two outcomes are decided by the key's own events: the double tap (its second press) and the release.
//! The rest are decided by time passing (`due`) or by another key going down (`interrupted_by`); the caller
//! performs what those return. `A` is the caller's action type.

use crate::buf::Buf;
use crate::{Ms, elapsed};

/// Tap-dances in flight at once.
pub const MAX_DANCES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Down, not yet past the term.
    Undecided { pressed_at: Ms },
    /// Down past the term: the first action is held until the key comes up.
    Holding,
    /// Up after one tap, waiting out the window for a second.
    TappedOnce { released_at: Ms },
    /// Down on its second tap: the second action is held until the key comes up.
    DoubleTapped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Dance<A: Copy> {
    key: u8,
    tap: A,
    phase: Phase,
}

/// What a tap-dance has been decided to do without a press of its own to do it on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Due<A> {
    /// Still down past the term: press the action and keep it until the key comes up.
    Hold(u8, A),
    /// The window passed with no second tap: tap the action.
    Tap(u8, A),
}

#[derive(Clone, Copy, Debug)]
pub struct DtProcessor<A: Copy> {
    term: u32,
    window: u32,
    dances: Buf<Dance<A>, MAX_DANCES>,
}

impl<A: Copy> DtProcessor<A> {
    /// keymux: term = `tapping_term_ms` (130), window = `double_tap_window_ms` (250).
    pub const fn new(term_ms: u32, window_ms: u32) -> Self {
        Self {
            term: term_ms,
            window: window_ms,
            dances: Buf::new(),
        }
    }

    pub const fn set_timing(&mut self, term_ms: u32, window_ms: u32) {
        self.term = term_ms;
        self.window = window_ms;
    }

    pub const fn clear(&mut self) {
        self.dances.clear();
    }

    /// The key went down at `at`. `Some` is the second action, to press now (second tap within the window).
    /// `None` is a first press, undecided. Callers settle `due(at)` first.
    pub fn on_press(&mut self, key: u8, tap: A, double_tap: A, at: Ms) -> Option<A> {
        let window = self.window;
        let Some(dance) = self.dances.iter_mut().find(|d| d.key == key) else {
            // Full: the oldest dance is dropped (a handful are in flight at most).
            if self.dances.is_full() {
                self.dances.remove(0);
            }
            self.dances.push(Dance {
                key,
                tap,
                phase: Phase::Undecided { pressed_at: at },
            });
            return None;
        };
        match dance.phase {
            Phase::TappedOnce { released_at } if elapsed(at, released_at) < window => {
                dance.phase = Phase::DoubleTapped;
                Some(double_tap)
            }
            Phase::TappedOnce { .. } => {
                dance.tap = tap;
                dance.phase = Phase::Undecided { pressed_at: at };
                None
            }
            Phase::Undecided { .. } | Phase::Holding | Phase::DoubleTapped => None,
        }
    }

    /// The key came up at `at`: a first press released inside the term is a tap, kept for the window; anything
    /// held is over.
    pub fn on_release(&mut self, key: u8, at: Ms) {
        let Some(i) = self.dances.position(|d| d.key == key) else {
            return;
        };
        let d = self.dances.get_mut(i).expect("found");
        match d.phase {
            Phase::Undecided { .. } => d.phase = Phase::TappedOnce { released_at: at },
            Phase::Holding | Phase::DoubleTapped => {
                self.dances.remove(i);
            }
            Phase::TappedOnce { .. } => {}
        }
    }

    /// What time has decided as of `at`.
    pub fn due(&mut self, at: Ms, out: &mut impl FnMut(Due<A>)) {
        let (term, window) = (self.term, self.window);
        self.dances.retain(|d| match d.phase {
            Phase::Undecided { pressed_at } if elapsed(at, pressed_at) >= term => {
                d.phase = Phase::Holding;
                out(Due::Hold(d.key, d.tap));
                true
            }
            Phase::TappedOnce { released_at } if elapsed(at, released_at) >= window => {
                out(Due::Tap(d.key, d.tap));
                false
            }
            _ => true,
        });
    }

    /// Another key, `other`, went down: every dance still waiting on time is decided now.
    pub fn interrupted_by(&mut self, other: u8, out: &mut impl FnMut(Due<A>)) {
        self.dances.retain(|d| {
            if d.key == other {
                return true;
            }
            match d.phase {
                Phase::Undecided { .. } => {
                    d.phase = Phase::Holding;
                    out(Due::Hold(d.key, d.tap));
                    true
                }
                Phase::TappedOnce { .. } => {
                    out(Due::Tap(d.key, d.tap));
                    false
                }
                Phase::Holding | Phase::DoubleTapped => true,
            }
        });
    }

    /// When a dance next needs time checked, if one is waiting on it.
    pub fn next_deadline(&self) -> Option<Ms> {
        self.dances
            .iter()
            .filter_map(|d| match d.phase {
                Phase::Undecided { pressed_at } => Some(pressed_at.wrapping_add(self.term)),
                Phase::TappedOnce { released_at } => Some(released_at.wrapping_add(self.window)),
                Phase::Holding | Phase::DoubleTapped => None,
            })
            .min()
    }

    /// Anything in flight (the caller only needs `due` then).
    pub const fn is_idle(&self) -> bool {
        self.dances.is_empty()
    }
}
