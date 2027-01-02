//! Steno on the board or plain keys.
//!
//! In the steno profile the steno keys make strokes for the brain while it is alive, or for keymux while the
//! brain cannot translate and keymux takes strokes (`tagteam`, stroke handoff). With neither (no brain or its
//! heartbeat lost, and no keymux) the profile's keys are plain keys, so keymux's own steno layer (or Plover) can do steno on
//! the host: the board keeps working (ARCHITECTURE.md 6.2, "Board alone"). While a lookup or add window takes typed
//! text (keymux's, or the brain's own without keymux) the steno keys are plain keys too ([`Mode::Text`]), and steno
//! again when it closes. The switch happens only when every key is up, never in the middle of a stroke or a held
//! key.

/// What the steno keys do now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Plain keys (not the steno profile, or no brain).
    Plain,
    /// Steno strokes to the brain.
    Steno,
    /// Plain keys for a window that takes typed text, in the steno profile with the brain alive: steno again once it
    /// is closed, as it was (the profile was never left).
    Text,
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

    /// Esc ended the typed text: steno again now, not only with every key up. The caller keeps the keys still down
    /// out of it until they are up.
    pub const fn end_text(&mut self) {
        if matches!(self.now, Mode::Text) {
            self.now = Mode::Steno;
        }
    }

    /// Called every scan: `steno_profile` the active profile is the steno one, `brain_alive` strokes have somewhere to
    /// go (the link is up, or keymux takes them),
    /// `all_up` no key is down. Returns the mode for this scan.
    pub const fn update(&mut self, steno_profile: bool, brain_alive: bool, all_up: bool) -> Mode {
        self.update_text(steno_profile, brain_alive, false, all_up)
    }

    /// [`Self::update`], with `text`: a window takes typed text ([`Mode::Text`] instead of [`Mode::Steno`]).
    #[allow(clippy::fn_params_excessive_bools)] // `update`'s three and the window's
    pub const fn update_text(
        &mut self,
        steno_profile: bool,
        brain_alive: bool,
        text: bool,
        all_up: bool,
    ) -> Mode {
        let want = match (steno_profile && brain_alive, text) {
            (true, false) => Mode::Steno,
            (true, true) => Mode::Text,
            (false, _) => Mode::Plain,
        };
        if all_up {
            self.now = want;
        }
        self.now
    }
}
