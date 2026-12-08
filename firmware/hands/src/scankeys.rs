//! One scan's keys on their way to the keymap (every scan, after the rapid-trigger engine).
//!
//! In the steno profile with the brain alive the steno keys are taken out and make strokes (`capture`, `mode`).
//! While the calibration procedure runs every key is taken out: nothing is typed, stroked or switched, and a key
//! still held when it ends stays out until it is let go. [`Scan::any_down`] is about the fingers, whatever was
//! taken: profile and mode switches wait for it.

use crate::capture::{Capture, StenoMap};
use crate::link::HandsLink;
use crate::mode::{Mode, ModeSwitch};
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_protocol::link::{keys as typed, repeat};

const fn at(id: &str) -> usize {
    match key_index(id) {
        Some(i) => i,
        None => panic!("a key id that is not in the key table"),
    }
}

/// The two keys that are Esc in the default keymaps (R4C1, and the top-left Caps cap R1C1, which with Fn is the game
/// mode key instead). In the steno profile they are keymux's escape on a steno layer (the stroke held is let go and
/// the engine goes back to normal), besides what the keymap does with them.
const ESC: usize = at("R4C1");
const TOP_LEFT: usize = at("R1C1");
const FN: usize = at("R6C11");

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
    /// Strokes the brain never got
    pub dropped: u32,
    /// An Esc key was down last scan
    esc_down: bool,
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
            dropped: 0,
            esc_down: false,
        }
    }

    /// Forgets the chord being held.
    pub const fn clear(&mut self) {
        self.capture.clear();
        self.down = [false; NUM_KEYS];
        self.esc_down = false;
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
        let was = self.mode.mode();
        let mode = self.mode.update(steno_profile, link.alive(ms), !any_down);
        if mode == Mode::Plain {
            self.clear();
            return Scan { keys, any_down };
        }
        if was == Mode::Plain {
            link.key(typed::ENTERED);
        }
        let esc = keys[ESC] || (keys[TOP_LEFT] && !keys[FN]);
        let pressed_esc = esc && !self.esc_down;
        self.esc_down = esc;
        if pressed_esc {
            link.key(typed::ESCAPE);
        }
        // Steno was left with keys still down: the stroke is abandoned (keymux `leave_mid_stroke: Discard`), and
        // keys pressed before every key is up make none
        let leaving = !steno_profile;
        if leaving || pressed_esc {
            self.capture.discard();
        }
        for (i, d) in keys.iter_mut().enumerate() {
            if !self.capture.map().is_steno(i) {
                continue;
            }
            if *d != self.down[i] {
                self.down[i] = *d;
                if *d {
                    if !leaving {
                        self.capture.press_at(i, ms);
                    }
                } else if let Some(stroke) = self.capture.release_at(i, ms)
                    && !link.stroke(stroke, repeat::NO, ms)
                {
                    self.dropped += 1;
                }
            }
            *d = false;
        }
        if let Some((stroke, released)) = self.capture.take_question() {
            link.key_up(stroke, released);
        }
        if let Some((stroke, kind)) = self.capture.tick(ms)
            && !link.stroke(stroke, kind, ms)
        {
            self.dropped += 1;
        }
        Scan { keys, any_down }
    }

    /// The brain's answer to a first-up question.
    pub fn send_early(&mut self, link: &mut HandsLink, stroke: u32, send: bool, ms: u32) {
        if send
            && let Some(stroke) = self.capture.send_early(stroke, ms)
            && !link.stroke(stroke, repeat::NO, ms)
        {
            self.dropped += 1;
        }
    }
}
