//! When to reset a brain that stopped answering.
//!
//! The board resets the brain once at power-up; a brain that hangs later would stay hung until the next plug. So a
//! brain silent for [`SILENT_MS`] is reset, up to [`RETRIES`] times with the wait doubling, then left alone (none
//! fitted, or broken: the steno keys are plain keys meanwhile). Never while an update or a ROM-loader recovery runs
//! (the brain is silent then on purpose). A brain that stayed up for [`STABLE_MS`] gets its retries back.

/// Silence before the first reset; the brain's own start takes a few seconds at most.
pub const SILENT_MS: u32 = 10_000;
pub const RETRIES: u8 = 3;
pub const STABLE_MS: u32 = 30_000;

#[derive(Clone, Copy, Debug, Default)]
pub struct BrainWatch {
    silent_since: Option<u32>,
    alive_since: Option<u32>,
    resets: u8,
}

impl BrainWatch {
    pub const fn new() -> Self {
        Self {
            silent_since: None,
            alive_since: None,
            resets: 0,
        }
    }

    /// Called often: `alive` the link is up, `busy` an update or the ROM loader runs. True: reset the brain now.
    pub const fn poll(&mut self, now_ms: u32, alive: bool, busy: bool) -> bool {
        if busy {
            self.silent_since = None;
            self.alive_since = None;
            return false;
        }
        if alive {
            self.silent_since = None;
            match self.alive_since {
                None => self.alive_since = Some(now_ms),
                Some(t) if now_ms.wrapping_sub(t) >= STABLE_MS => self.resets = 0,
                Some(_) => {}
            }
            return false;
        }
        self.alive_since = None;
        if self.resets >= RETRIES {
            return false;
        }
        let Some(since) = self.silent_since else {
            self.silent_since = Some(now_ms);
            return false;
        };
        if now_ms.wrapping_sub(since) < SILENT_MS << self.resets {
            return false;
        }
        self.resets += 1;
        self.silent_since = Some(now_ms);
        true
    }
}
