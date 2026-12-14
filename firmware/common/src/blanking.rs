//! Radio-aware scanning: a sensor scan that overlapped a radio busy window is held back.
//!
//! The noise study (`docs/wireless-noise-study.md`, mitigation 3) finds burst content in a sample the only radio
//! effect that can reach the sensors. If the radio tells the F723 when it is busy (the line RADIO_IRQ read as a
//! level), the scan that overlapped such a window is not used: the previous scan's values stand in for it, so
//! neither a wrong sample nor a missing one reaches the filter and the engine.
//!
//! Safe by construction:
//!
//! - **Off, it does nothing**: `filter` returns at once and the keys are not touched. The flag is off by default,
//!   and the caller passes `overlapped = false` whenever the radio link is down, so a wired keyboard (radio off) and
//!   a keyboard without the busy line are never affected.
//! - **A stuck line cannot freeze the keys**: after `MAX_HOLD` held scans in a row the next scan is used whatever
//!   the line says (counted in `forced`). At the 1 kHz Active rate that is at most 4 ms of held values.
//! - Only the first scan after switching on has nothing to hold; it is used.
//!
//! The line is the radio module's to drive (nRF PPI + GPIOTE: high from RADIO READY to DISABLED); the module
//! firmware does not do that yet, and RADIO_IRQ still means "a status is waiting". See `docs/wireless.md`.

use crate::keytable::NUM_KEYS;

/// Scans in a row that may be held back.
pub const MAX_HOLD: u8 = 4;

#[derive(Clone, Debug)]
pub struct Blanking {
    enabled: bool,
    last: [u16; NUM_KEYS],
    valid: bool,
    held: u8,
    /// Scans replaced by the previous one.
    pub blanked: u32,
    /// Scans used although they overlapped (`MAX_HOLD` reached, or nothing to hold).
    pub forced: u32,
}

impl Default for Blanking {
    fn default() -> Self {
        Self::new()
    }
}

impl Blanking {
    pub const fn new() -> Self {
        Self {
            enabled: false,
            last: [0; NUM_KEYS],
            valid: false,
            held: 0,
            blanked: 0,
            forced: 0,
        }
    }

    pub const fn set_enabled(&mut self, on: bool) {
        if on != self.enabled {
            self.enabled = on;
            self.valid = false;
            self.held = 0;
        }
    }

    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    /// Call with every good scan. `overlapped`: the radio was busy at some point of its window. Returns true when
    /// `keys` was replaced by the previous scan.
    pub const fn filter(&mut self, overlapped: bool, keys: &mut [u16; NUM_KEYS]) -> bool {
        if !self.enabled {
            return false;
        }
        if overlapped && self.valid && self.held < MAX_HOLD {
            *keys = self.last;
            self.held += 1;
            self.blanked += 1;
            return true;
        }
        if overlapped {
            self.forced += 1;
        }
        self.last = *keys;
        self.valid = true;
        self.held = 0;
        false
    }
}
