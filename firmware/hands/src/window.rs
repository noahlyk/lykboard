//! The keys held while the brain's own window (add, lookup) takes typed text, as the PC sees them.
//!
//! The brain takes its line back by counting characters, so the PC must neither repeat a key nor take more back than was
//! typed into the window: a key is let go for the PC after [`HOLD_MS`], a held Backspace is pressed again and again here,
//! each press counted, and with nothing typed Backspace does nothing (the prompt and the application's text stay). This
//! works on the keyboard report, so it holds wherever a key's usage comes from: the base layer, another layer, a tap.

use steno_common::hid::{NkroReport, key as k};

/// How long a key is held down for the PC: less than the shortest repeat delay in use (200 ms, `crate::typist`).
const HOLD_MS: u32 = 160;
/// A held Backspace: let go after [`HOLD_MS`], pressed again after so many steps, then every other step.
const STEP_MS: u32 = 24;
const AGAIN_AFTER: u32 = 6;
/// Keys followed at once; more are left as they are.
const KEYS: usize = 8;

/// The Backspace that is down.
#[derive(Clone, Copy, Debug)]
struct Erasing {
    since: u32,
    /// The step its last press was decided in
    step: u32,
    /// The PC has this press: there was something to take back when it began
    out: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct HeldKeys {
    /// The other keys down and since when (usage 0: free)
    down: [(u8, u32); KEYS],
    erasing: Option<Erasing>,
}

impl HeldKeys {
    pub const fn new() -> Self {
        Self {
            down: [(0, 0); KEYS],
            erasing: None,
        }
    }

    /// Keys are being followed: the next pass is to run though nothing moves.
    pub fn busy(&self) -> bool {
        self.erasing.is_some() || self.down.iter().any(|&(u, _)| u != 0)
    }

    /// The report for the PC at `ms`, from the keys' own. `open`: the window takes text; `typed`: characters typed into
    /// it now. Once it is closed only what was let go stays so, until it is up.
    pub fn report(&mut self, report: &mut NkroReport, open: bool, typed: u16, ms: u32) {
        let keys = *report;
        for slot in &mut self.down {
            if slot.0 != 0 && !keys.contains(slot.0) {
                slot.0 = 0;
            }
        }
        for usage in keys.usages() {
            if k::is_modifier(usage) || usage == k::BACKSPACE {
                continue;
            }
            if let Some(&(_, since)) = self.down.iter().find(|(u, _)| *u == usage) {
                if ms.wrapping_sub(since) >= HOLD_MS {
                    clear(report, usage);
                }
            } else if open && let Some(free) = self.down.iter_mut().find(|(u, _)| *u == 0) {
                *free = (usage, ms);
            }
        }
        if !keys.contains(k::BACKSPACE) {
            self.erasing = None;
            return;
        }
        if open {
            let fresh = Erasing {
                since: ms,
                step: 0,
                out: typed > 0,
            };
            let e = self.erasing.get_or_insert(fresh);
            if !e.out && typed > 0 {
                // A letter that was still on its way when Backspace went down
                *e = fresh;
            }
            let held = ms.wrapping_sub(e.since);
            if held >= HOLD_MS {
                let step = (held - HOLD_MS) / STEP_MS;
                let press = step >= AGAIN_AFTER && step.is_multiple_of(2);
                if !press {
                    clear(report, k::BACKSPACE);
                    return;
                }
                if step != e.step {
                    e.step = step;
                    e.out = typed > 0;
                }
            }
        }
        if self.erasing.is_some_and(|e| !e.out) {
            clear(report, k::BACKSPACE);
        }
    }
}

const fn clear(report: &mut NkroReport, usage: u8) {
    if usage <= steno_common::hid::NKRO_MAX_USAGE {
        report.0[1 + (usage as usize >> 3)] &= !(1 << (usage & 7));
    }
}
