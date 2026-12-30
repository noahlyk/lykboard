//! Dry mode: the board runs but sends nothing to the host.
//!
//! The whole pipeline runs (actuation, rapid trigger, mod-taps, layers, profile switches, LEDs, depth stream,
//! key status) and only the output to the host is cut: no keyboard, consumer, gamepad, mouse or Plover reports, no
//! command events, no steno strokes (so no steno text), no remote wakeup. The bootloader key is held back too (a
//! key test presses every key, and the reboot would take the board from the page). The vendor interface keeps working. For
//! testing a board from the WebHID page. Dry is not calibration: no key is taken from the keymap.
//!
//! Escape on the board, so a hung page cannot trap anyone: while dry, the Esc key three times or Fn five times within
//! `GESTURE_MS` (no other key in between) ends dry at once, and a plain "on" is refused for `LOCKOUT_MS` (a page that
//! saw the user type again says so with [`mode::ON_TYPED`]). Fn needs more presses than Esc because the raw profile's
//! gesture (Fn + Space three times, `rawgesture`) presses Fn three times when Fn is let go between taps. The beat ([`mode::BEAT`]) only keeps dry on, it never
//! turns it on.
//!
//! RAM only, never saved. It lasts `TIMEOUT_MS` after the last `DryMode` command (the page repeats it about once a
//! second), so a crashed page cannot leave the board mute; a USB reset, suspend or replug clears it at once
//! (`reset`). Entering sends an all-released state (the output is the empty report from the first scan on); leaving
//! holds the output back until every finger is up and nothing waits on a release (a mod-tap's or tap dance's tap),
//! so a key that is still held types nothing until it is pressed again (no phantom keys).

use keyengine::Ms;

use crate::hid::{NkroReport, key};
use crate::keytable::key_index;

/// Dry ends this long after the last on command.
pub const TIMEOUT_MS: u32 = 2000;
/// The presses of the escape gesture by Esc and by Fn, and the time from the first to the last of them.
pub const ESC_PRESSES: usize = 3;
pub const FN_PRESSES: usize = 5;
pub const GESTURE_MS: u32 = 2000;
/// After the gesture a plain "on" is refused this long.
pub const LOCKOUT_MS: u32 = 5000;

/// The Esc key (top of the home row's left end). Counted even where the slot binds nothing to it (steno).
pub const ESC_KEY: usize = match key_index("R4C1") {
    Some(i) => i,
    None => panic!("no R4C1"),
};

/// Byte 1 of the `DryMode` command.
pub mod mode {
    pub const OFF: u8 = 0;
    /// On, and the countdown again; refused during the lock-out after the escape gesture.
    pub const ON: u8 = 1;
    pub const ASK: u8 = 2;
    /// The countdown again if dry is on; never turns it on.
    pub const BEAT: u8 = 3;
    /// On because the user just typed into the page: ends the lock-out.
    pub const ON_TYPED: u8 = 4;
}

/// Bits of the answer's detail.
pub mod detail {
    pub const ON: u16 = 1;
    /// Dry was left by the escape gesture (until the next on, or a USB reset).
    pub const ESCAPED: u16 = 2;
}

/// The times of the last presses of one gesture key: `EARLIER` = the presses it needs, less the one that completes it.
#[derive(Clone, Copy, Debug)]
struct Run<const EARLIER: usize> {
    at: [Ms; EARLIER],
    n: usize,
}

impl<const EARLIER: usize> Default for Run<EARLIER> {
    fn default() -> Self {
        Self::NONE
    }
}

impl<const EARLIER: usize> Run<EARLIER> {
    const NONE: Self = Self {
        at: [0; EARLIER],
        n: 0,
    };

    /// A press at `now`: true when it completes the gesture.
    fn press(&mut self, now: Ms) -> bool {
        if self.n == self.at.len() {
            if now.wrapping_sub(self.at[0]) <= GESTURE_MS {
                return true;
            }
            self.at.rotate_left(1);
            self.n -= 1;
        }
        self.at[self.n] = now;
        self.n += 1;
        false
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Dry {
    /// When dry ends unless refreshed; `None` = off.
    until: Option<Ms>,
    /// Output stays empty after leaving dry until all keys are up.
    holdoff: bool,
    /// Command ids whose press the host was told: only those releases go out while quiet (bit = id).
    cmds: [u32; 8],
    /// Plain "on" is refused until then (after the escape gesture).
    locked: Option<Ms>,
    escaped: bool,
    esc: Run<{ ESC_PRESSES - 1 }>,
    func: Run<{ FN_PRESSES - 1 }>,
    /// Last scan's Esc and Fn, and the keyboard report then (edges; kept while dry is off too).
    esc_down: bool,
    fn_down: bool,
    last: [u8; crate::hid::NKRO_REPORT_LEN],
}

impl Dry {
    pub const fn new() -> Self {
        Self {
            until: None,
            holdoff: false,
            cmds: [0; 8],
            locked: None,
            escaped: false,
            esc: Run::NONE,
            func: Run::NONE,
            esc_down: false,
            fn_down: false,
            last: [0; crate::hid::NKRO_REPORT_LEN],
        }
    }

    /// `DryMode` with byte 1 = `m` ([`mode`]): the answer's detail ([`detail`]).
    pub fn request(&mut self, m: u8, now: Ms) -> u16 {
        match m {
            mode::OFF => self.until = None,
            mode::ON if !self.locked.is_some_and(|t| remaining(t, now)) => self.start(now),
            mode::BEAT if self.is_on(now) => self.until = Some(now.wrapping_add(TIMEOUT_MS)),
            mode::ON_TYPED => {
                self.locked = None;
                self.start(now);
            }
            _ => {}
        }
        u16::from(self.is_on(now)) * detail::ON + u16::from(self.escaped) * detail::ESCAPED
    }

    fn start(&mut self, now: Ms) {
        if !self.is_on(now) {
            self.esc = Run::NONE;
            self.func = Run::NONE;
        }
        self.escaped = false;
        self.until = Some(now.wrapping_add(TIMEOUT_MS));
    }

    /// Once per scan, before `suppress`: the escape gesture. `esc_key` = a finger on [`ESC_KEY`], `fn_held` = the Fn
    /// layer is on, `keyboard` = what the host would see. An Esc press is that key or an Esc usage going down (a
    /// tap-Esc on another key counts); any other new usage starts the count again.
    pub fn watch(&mut self, esc_key: bool, fn_held: bool, keyboard: &NkroReport, now: Ms) {
        let esc = esc_key || keyboard.contains(key::ESC);
        let esc_pressed = esc && !self.esc_down;
        let fn_pressed = fn_held && !self.fn_down;
        let mut escapes = NkroReport::default();
        escapes.set(key::ESC);
        let other = keyboard
            .0
            .iter()
            .zip(self.last.iter().zip(&escapes.0))
            .any(|(&new, (&old, &esc))| new & !old & !esc != 0);
        self.esc_down = esc;
        self.fn_down = fn_held;
        self.last = keyboard.0;
        if !self.is_on(now) {
            return;
        }
        if other {
            self.esc = Run::NONE;
            self.func = Run::NONE;
        }
        let by_esc = esc_pressed && {
            self.func = Run::NONE;
            self.esc.press(now)
        };
        let by_fn = fn_pressed && {
            self.esc = Run::NONE;
            self.func.press(now)
        };
        if by_esc || by_fn {
            self.until = None;
            self.escaped = true;
            self.locked = Some(now.wrapping_add(LOCKOUT_MS));
            // the gesture's own last press never reaches the host
            self.holdoff = true;
        }
    }

    /// `DryMode` on or off.
    pub fn set(&mut self, on: bool, now: Ms) {
        self.request(u8::from(on), now);
    }

    /// USB reset, suspend, replug: dry off at once.
    pub const fn reset(&mut self) {
        self.until = None;
        self.locked = None;
        self.escaped = false;
    }

    /// Dry is on at `now` (the heartbeat has not run out).
    pub fn is_on(&self, now: Ms) -> bool {
        self.until.is_some_and(|t| remaining(t, now))
    }

    /// The host output is cut at `now`: dry is on, or the keys held when it ended are not all up yet.
    pub fn quiet(&self, now: Ms) -> bool {
        self.holdoff || self.is_on(now)
    }

    /// A command key went down or up: whether the host is told. Nothing while quiet, except the release of a press
    /// it already has (entering dry leaves no command held on the host).
    pub fn command(&mut self, id: u16, down: bool, now: Ms) -> bool {
        let (word, bit) = (usize::from(id >> 5) & 7, 1 << (id & 31));
        if down {
            let send = !self.quiet(now);
            if send {
                self.cmds[word] |= bit;
            }
            send
        } else {
            let held = self.cmds[word] & bit != 0;
            self.cmds[word] &= !bit;
            held || !self.quiet(now)
        }
    }

    /// Once per scan: true while the host output must stay empty. `any_down` = a finger is on a key, or the
    /// keyboard still has something to say for one (`Keyboard::pending`).
    pub fn suppress(&mut self, now: Ms, any_down: bool) -> bool {
        if self.is_on(now) {
            self.holdoff = true;
            return true;
        }
        self.until = None;
        // an old deadline must not come back when the clock wraps
        if self.locked.is_some_and(|t| !remaining(t, now)) {
            self.locked = None;
        }
        if self.holdoff {
            // this scan is still quiet: what a release decides (a tap) comes out on it
            self.holdoff = any_down;
            return true;
        }
        false
    }
}

/// `now` is before the deadline `t` (wrapping milliseconds).
const fn remaining(t: Ms, now: Ms) -> bool {
    t.wrapping_sub(now) != 0 && t.wrapping_sub(now) < 0x8000_0000
}
