//! One scan's keys on their way to the keymap (every scan, after the rapid-trigger engine).
//!
//! In the steno profile with the brain alive the steno keys are taken out and make strokes (`capture`, `mode`).
//! While the calibration procedure runs every key is taken out: nothing is typed, stroked or switched, and a key
//! still held when it ends stays out until it is let go. [`Scan::any_down`] is about the fingers, whatever was
//! taken: profile and mode switches wait for it.

use crate::capture::{Capture, StenoMap};
use crate::link::HandsLink;
use crate::mode::{Mode, ModeSwitch};
use steno_common::keytable::NUM_KEYS;

/// keymux's hold to repeat (its steno layer defaults): the last stroke pressed again within [`DOUBLE_TAP_MS`] and
/// held for [`REPEAT_DELAY_MS`] is sent again every [`REPEAT_RATE_MS`].
const DOUBLE_TAP_MS: u32 = 300;
const REPEAT_DELAY_MS: u32 = 300;
const REPEAT_RATE_MS: u32 = 40;

#[derive(Clone, Copy)]
enum Repeat {
    Off,
    /// The last stroke again, held since `.1`.
    Armed(u32, u32),
    /// Repeating; the next one is due at `.1`.
    Running(u32, u32),
}

/// A scan after the filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scan {
    /// The keys for the keymap.
    pub keys: [bool; NUM_KEYS],
    /// Some key is down, taken or not.
    pub any_down: bool,
}

pub struct ScanKeys {
    mode: ModeSwitch,
    capture: Capture,
    /// The steno keys' state last scan
    down: [bool; NUM_KEYS],
    /// Keys down since calibration ran
    muted: [bool; NUM_KEYS],
    /// The last stroke sent and when
    last: Option<(u32, u32)>,
    repeat: Repeat,
    /// Strokes the brain never got
    pub dropped: u32,
}

impl Default for ScanKeys {
    fn default() -> Self {
        Self::new()
    }
}

impl ScanKeys {
    pub const fn new() -> Self {
        Self {
            mode: ModeSwitch::new(),
            capture: Capture::new(StenoMap::LYK),
            down: [false; NUM_KEYS],
            muted: [false; NUM_KEYS],
            last: None,
            repeat: Repeat::Off,
            dropped: 0,
        }
    }

    /// Forgets the chord being held.
    pub const fn clear(&mut self) {
        self.capture.clear();
        self.down = [false; NUM_KEYS];
        self.repeat = Repeat::Off;
    }

    const fn send(&mut self, link: &mut HandsLink, stroke: u32, repeat: bool, ms: u32) {
        self.last = Some((stroke, ms));
        if !link.stroke(stroke, repeat, ms) {
            self.dropped += 1;
        }
    }

    const fn repeat_tick(&mut self, link: &mut HandsLink, ms: u32) {
        let (stroke, due) = match self.repeat {
            Repeat::Armed(s, since) if ms.wrapping_sub(since) >= REPEAT_DELAY_MS => {
                self.capture.mark_sent();
                (s, true)
            }
            Repeat::Running(s, next) => (s, ms.wrapping_sub(next) < u32::MAX / 2),
            _ => return,
        };
        if due {
            self.repeat = Repeat::Running(stroke, ms.wrapping_add(REPEAT_RATE_MS));
            self.send(link, stroke, true, ms);
        }
    }

    pub fn scan(
        &mut self,
        link: &mut HandsLink,
        steno_profile: bool,
        calibrating: bool,
        mut keys: [bool; NUM_KEYS],
        ms: u32,
    ) -> Scan {
        let any_down = keys.contains(&true);
        if calibrating {
            self.muted = keys;
            self.clear();
            return Scan {
                keys: [false; NUM_KEYS],
                any_down,
            };
        }
        for (k, m) in keys.iter_mut().zip(self.muted.iter_mut()) {
            *m &= *k;
            *k &= !*m;
        }
        let mode = self.mode.update(steno_profile, link.alive(ms), !any_down);
        // Steno was left with keys still down: the stroke is abandoned (keymux `leave_mid_stroke: Discard`)
        if mode == Mode::Steno && !steno_profile {
            self.capture.mark_sent();
            self.repeat = Repeat::Off;
        }
        if mode == Mode::Plain {
            self.clear();
            return Scan { keys, any_down };
        }
        for (i, d) in keys.iter_mut().enumerate() {
            if !self.capture.map().is_steno(i) {
                continue;
            }
            if *d != self.down[i] {
                self.down[i] = *d;
                if *d {
                    self.capture.press(i);
                    // Another key ends a repeat; it arms one only if this is the last stroke again, soon after
                    self.repeat = match (self.capture.pending(), self.last) {
                        (Some(s), Some((last, at)))
                            if s == last && ms.wrapping_sub(at) <= DOUBLE_TAP_MS =>
                        {
                            Repeat::Armed(s, ms)
                        }
                        _ => Repeat::Off,
                    };
                } else {
                    self.repeat = Repeat::Off;
                    if let (_, Some(stroke)) = self.capture.release(i) {
                        self.send(link, stroke, false, ms);
                    }
                }
            }
            *d = false;
        }
        self.repeat_tick(link, ms);
        Scan { keys, any_down }
    }
}
