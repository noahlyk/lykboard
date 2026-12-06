//! Steno on the board or plain keys.
//!
//! In the steno profile the steno keys make strokes for the brain while it is alive. Without a brain (absent, or
//! its heartbeat lost) the profile's keys are plain keys, so keymux's own steno layer (or Plover) can do steno on
//! the host: the board keeps working (ARCHITECTURE.md 6.2, "Board alone"). The switch happens only when every key
//! is up, never in the middle of a stroke or a held key.

/// What the steno keys do now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Plain keys (not the steno profile, or no brain).
    Plain,
    /// Steno strokes to the brain.
    Steno,
}

/// The mode, and the one wanted once every key is up.
#[derive(Clone, Copy, Debug)]
pub struct ModeSwitch {
    now: Mode,
}

impl Default for ModeSwitch {
    fn default() -> Self {
        Self::new()
    }
}

impl ModeSwitch {
    pub const fn new() -> Self {
        Self { now: Mode::Plain }
    }

    pub const fn mode(&self) -> Mode {
        self.now
    }

    /// Called every scan: `steno_profile` the active profile is the steno one, `brain_alive` the link is up,
    /// `all_up` no key is down. Returns the mode for this scan.
    pub const fn update(&mut self, steno_profile: bool, brain_alive: bool, all_up: bool) -> Mode {
        let want = if steno_profile && brain_alive {
            Mode::Steno
        } else {
            Mode::Plain
        };
        if all_up {
            self.now = want;
        }
        self.now
    }
}
