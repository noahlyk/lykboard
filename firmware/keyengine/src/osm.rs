//! One-shot modifiers (keymux `actions/osm.rs`, after QMK).
//!
//! The modifier goes down with the key. Tapped (up within the tapping term with nothing pressed under it) it stays
//! down, armed for the next key: that key is pressed and released under it, and then it comes up. Held past the
//! term, or with a key pressed under it, it is an ordinary modifier until the key comes up. Armed and left alone
//! past the timeout, it comes up by itself. Tapped again while armed, it is re-armed with the timeout started over;
//! nothing is pressed twice.

use crate::buf::Buf;
use crate::{Ms, elapsed};

const MAX: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Held {
    key: u8,
    modifier: u8,
    pressed_at: Ms,
    /// A key was pressed under it: a hold, however short.
    used: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Armed {
    modifier: u8,
    since: Ms,
    /// The key pressed under it, once one has been: the modifier comes up when that key does.
    consumer: Option<u8>,
}

#[derive(Clone, Copy, Debug)]
pub struct OsmProcessor {
    timeout: u32,
    term: u32,
    held: Buf<Held, MAX>,
    armed: Buf<Armed, MAX>,
}

impl OsmProcessor {
    /// keymux: timeout = `oneshot_timeout_ms` (5000), term = `tapping_term_ms` (130).
    pub const fn new(term_ms: u32, timeout_ms: u32) -> Self {
        Self {
            timeout: timeout_ms,
            term: term_ms,
            held: Buf::new(),
            armed: Buf::new(),
        }
    }

    pub const fn set_timing(&mut self, term_ms: u32, timeout_ms: u32) {
        self.term = term_ms;
        self.timeout = timeout_ms;
    }

    fn is_held(&self, modifier: u8) -> bool {
        self.held.iter().any(|h| h.modifier == modifier)
    }

    fn is_down(&self, modifier: u8) -> bool {
        self.is_held(modifier) || self.armed.iter().any(|a| a.modifier == modifier)
    }

    /// Modifiers armed and waiting (for a report or a test).
    pub fn armed(&self) -> impl Iterator<Item = u8> + '_ {
        self.armed.iter().map(|a| a.modifier)
    }

    /// The OSM key `key` for `modifier` went down at `at`. True when the modifier is to be pressed now; false when
    /// it is down already (armed or held by another key).
    #[must_use]
    pub fn on_press(&mut self, key: u8, modifier: u8, at: Ms) -> bool {
        let was_down = self.is_down(modifier);
        self.armed.retain(|a| a.modifier != modifier);
        self.held.retain(|h| h.key != key);
        if self.held.is_full() {
            self.held.remove(0);
        }
        self.held.push(Held {
            key,
            modifier,
            pressed_at: at,
            used: false,
        });
        !was_down
    }

    /// The OSM key came up at `at`. A tap arms the modifier, which stays down; a hold, or a key used under it,
    /// lets it go: `Some(modifier)` is to be released now.
    #[must_use]
    pub fn on_release(&mut self, key: u8, at: Ms) -> Option<u8> {
        let i = self.held.position(|h| h.key == key)?;
        let held = self.held.remove(i)?;
        let tapped = !held.used && elapsed(at, held.pressed_at) < self.term;
        self.armed.retain(|a| a.modifier != held.modifier);
        if tapped {
            if self.armed.is_full() {
                self.armed.remove(0);
            }
            self.armed.push(Armed {
                modifier: held.modifier,
                since: at,
                consumer: None,
            });
            return None;
        }
        (!self.is_held(held.modifier)).then_some(held.modifier)
    }

    /// Another key went down: every armed modifier applies to it, and every OSM key still down is a hold from now
    /// on.
    pub fn on_other_key_press(&mut self, key: u8) {
        for h in self.held.iter_mut() {
            h.used = true;
        }
        for a in self.armed.iter_mut() {
            if a.consumer.is_none() {
                a.consumer = Some(key);
            }
        }
    }

    /// `key` came up: the modifiers it was pressed under come up with it.
    pub fn on_other_key_release(&mut self, key: u8, out: &mut impl FnMut(u8)) {
        self.take(|a| a.consumer == Some(key), out);
    }

    /// Armed modifiers no key has used within the timeout, as of `at`: they come up.
    pub fn expire(&mut self, at: Ms, out: &mut impl FnMut(u8)) {
        let timeout = self.timeout;
        self.take(
            |a| a.consumer.is_none() && elapsed(at, a.since) >= timeout,
            out,
        );
    }

    /// Every armed modifier comes up, used or not: the layer under it changed.
    pub fn release_all(&mut self, out: &mut impl FnMut(u8)) {
        self.take(|_| true, out);
    }

    /// When the next armed modifier times out, if one is waiting.
    pub fn next_deadline(&self) -> Option<Ms> {
        self.armed
            .iter()
            .filter(|a| a.consumer.is_none())
            .map(|a| a.since.wrapping_add(self.timeout))
            .min()
    }

    /// Forget everything (all keys released at once); the caller releases what was down.
    pub const fn clear(&mut self) {
        self.held.clear();
        self.armed.clear();
    }

    fn take(&mut self, done: impl Fn(&Armed) -> bool, out: &mut impl FnMut(u8)) {
        let mut taken: Buf<u8, MAX> = Buf::new();
        self.armed.retain(|a| {
            if done(a) {
                taken.push(a.modifier);
                false
            } else {
                true
            }
        });
        for &m in taken.iter() {
            if !self.is_held(m) {
                out(m);
            }
        }
    }
}
