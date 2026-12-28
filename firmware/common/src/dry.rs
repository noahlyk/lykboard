//! Dry mode: the board runs but sends nothing to the host.
//!
//! The whole pipeline runs (actuation, rapid trigger, mod-taps, layers, profile switches, LEDs, depth stream,
//! key status) and only the output to the host is cut: no keyboard, consumer, gamepad, mouse or Plover reports, no
//! command events, no steno strokes (so no steno text), no remote wakeup. The bootloader key is held back too (a
//! key test presses every key, and the reboot would take the board from the page). The vendor interface keeps working. For
//! testing a board from the WebHID page. Dry is not calibration: no key is taken from the keymap.
//!
//! RAM only, never saved. It lasts `TIMEOUT_MS` after the last `DryMode` command (the page repeats it about once a
//! second), so a crashed page cannot leave the board mute; a USB reset, suspend or replug clears it at once
//! (`reset`). Entering sends an all-released state (the output is the empty report from the first scan on); leaving
//! holds the output back until every finger is up and nothing waits on a release (a mod-tap's or tap dance's tap),
//! so a key that is still held types nothing until it is pressed again (no phantom keys).

use keyengine::Ms;

/// Dry ends this long after the last on command.
pub const TIMEOUT_MS: u32 = 2000;

#[derive(Clone, Copy, Debug, Default)]
pub struct Dry {
    /// When dry ends unless refreshed; `None` = off.
    until: Option<Ms>,
    /// Output stays empty after leaving dry until all keys are up.
    holdoff: bool,
    /// Command ids whose press the host was told: only those releases go out while quiet (bit = id).
    cmds: [u32; 8],
}

impl Dry {
    pub const fn new() -> Self {
        Self {
            until: None,
            holdoff: false,
            cmds: [0; 8],
        }
    }

    /// `DryMode` on (starts or refreshes the countdown) or off.
    pub const fn set(&mut self, on: bool, now: Ms) {
        self.until = if on {
            Some(now.wrapping_add(TIMEOUT_MS))
        } else {
            None
        };
    }

    /// USB reset, suspend, replug: dry off at once.
    pub const fn reset(&mut self) {
        self.until = None;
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
