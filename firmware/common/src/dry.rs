//! Dry mode: the board runs but sends nothing to the host.
//!
//! The whole pipeline runs (actuation, rapid trigger, mod-taps, layers, profile switches, LEDs, depth stream,
//! key status) but nothing goes to the host: no keyboard, consumer, gamepad, mouse or Plover reports, no steno
//! strokes, no remote wakeup. The vendor interface keeps working. For testing a board from the WebHID page.
//!
//! RAM only, never saved. It lasts `TIMEOUT_MS` after the last `DryMode` command (the page repeats it about once a
//! second), so a crashed page cannot leave the board mute; a USB reset, suspend or replug clears it at once
//! (`reset`). Entering sends an all-released state (the output is the empty report from the first scan on); leaving
//! holds the output back until every finger is up, so a key that is still held types nothing until it is pressed
//! again (no phantom keys).

use keyengine::Ms;

/// Dry ends this long after the last on command.
pub const TIMEOUT_MS: u32 = 2000;

#[derive(Clone, Copy, Debug, Default)]
pub struct Dry {
    /// When dry ends unless refreshed; `None` = off.
    until: Option<Ms>,
    /// Output stays empty after leaving dry until all keys are up.
    holdoff: bool,
}

impl Dry {
    pub const fn new() -> Self {
        Self {
            until: None,
            holdoff: false,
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

    /// Once per scan: true while the host output must stay empty. `any_down` = a finger is on a key.
    pub fn suppress(&mut self, now: Ms, any_down: bool) -> bool {
        if self.is_on(now) {
            self.holdoff = true;
            return true;
        }
        self.until = None;
        if self.holdoff {
            if any_down {
                return true;
            }
            self.holdoff = false;
        }
        false
    }
}

/// `now` is before the deadline `t` (wrapping milliseconds).
const fn remaining(t: Ms, now: Ms) -> bool {
    t.wrapping_sub(now) != 0 && t.wrapping_sub(now) < 0x8000_0000
}
