//! One scan's keys on their way to the keymap (every scan, after the rapid-trigger engine).
//!
//! In the steno profile with the brain alive the steno keys are taken out and make strokes (`capture`, `mode`).
//! While the calibration procedure runs every key is taken out: nothing is typed, stroked or switched, and a key
//! still held when it ends stays out until it is let go. [`Scan::any_down`] is about the fingers, whatever was
//! taken: the steno mode (strokes) starts and ends only when it is false, i.e. with all keys up; a profile switch
//! does not wait.

use crate::capture::{Capture, StenoMap};
use crate::depthstroke::DepthStroke;
use crate::link::HandsLink;
use crate::mode::{Mode, ModeSwitch};
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::refs::Refs;
use steno_common::strokecfg::DepthStrokeCfg;
use steno_protocol::link::{keys as typed, repeat};

const fn at(id: &str) -> usize {
    match key_index(id) {
        Some(i) => i,
        None => panic!("a key id that is not in the key table"),
    }
}

/// The top-left key (with Fn it is the game mode key instead). It leaves steno for the base profile (keymap), and in
/// the steno profile it is also keymux's escape on a steno layer (the stroke held is let go and the engine goes
/// back to normal). Esc (R4C1) is not: it does nothing in steno.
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

/// The depth side of a scan: the calibrated depths (thousandths of travel after the dead zones), the profile's
/// stroke settings, the reference frame of every key and a microsecond clock.
#[derive(Clone, Copy, Debug)]
pub struct Depths<'a> {
    pub depth: &'a [u16; NUM_KEYS],
    pub cfg: &'a DepthStrokeCfg,
    /// The measured reference frame of every key (`steno_common::refs`).
    pub refs: &'a Refs,
    pub now_us: u32,
}

pub struct ScanKeys {
    mode: ModeSwitch,
    capture: Capture,
    /// Depth-aware stroke detection (`depthstroke`), used when the profile enables it
    depth: DepthStroke,
    /// The steno keys' state last scan
    down: [bool; NUM_KEYS],
    /// Keys down since calibration ran
    muted: [bool; NUM_KEYS],
    /// Strokes the brain never got
    pub dropped: u32,
    /// The top-left key was down last scan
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
            depth: DepthStroke::new(),
            down: [false; NUM_KEYS],
            muted: [false; NUM_KEYS],
            dropped: 0,
            esc_down: false,
        }
    }

    /// Forgets the chord being held.
    pub fn clear(&mut self) {
        self.capture.clear();
        self.depth.reset_state();
        self.down = [false; NUM_KEYS];
        self.esc_down = false;
    }

    /// Forgets the depth-aware detection's stroke in progress (the host asked, or a profile was reloaded).
    pub fn reset_engine(&mut self) {
        self.depth.reset_state();
    }

    /// The depth-aware stroke detection, for reading what it learned.
    pub const fn depth_stroke(&self) -> &DepthStroke {
        &self.depth
    }

    /// [`Self::scan_depth`] without depths: the steno keys are the ones the rapid-trigger engine says are down.
    pub fn scan(
        &mut self,
        link: &mut HandsLink,
        steno_profile: bool,
        calibrating: bool,
        keys: [bool; NUM_KEYS],
        ms: u32,
    ) -> Scan {
        self.scan_depth(link, steno_profile, calibrating, keys, None, ms)
    }

    /// One scan. `keys` are the keys the rapid-trigger engine says are down; with `depths` whose settings are enabled the
    /// steno keys are instead judged by depth and speed (`depthstroke`), and everything after that (chords, the
    /// brain's first-up question, repeat) is as it was.
    pub fn scan_depth(
        &mut self,
        link: &mut HandsLink,
        steno_profile: bool,
        calibrating: bool,
        mut keys: [bool; NUM_KEYS],
        depths: Option<Depths<'_>>,
        ms: u32,
    ) -> Scan {
        // A key still held after its stroke was committed (depth mode) is a finger on the board too
        let any_down = keys.contains(&true) || self.depth.busy();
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
        let esc = keys[TOP_LEFT] && !keys[FN];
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
        let depths = depths.filter(|d| d.cfg.enabled);
        let Some(depths) = depths else {
            self.depth.reset_state();
            for (i, d) in keys.iter_mut().enumerate() {
                if !self.capture.map().is_steno(i) {
                    continue;
                }
                if *d != self.down[i] {
                    self.down[i] = *d;
                    self.edge(link, i, *d, leaving, ms);
                }
                *d = false;
            }
            return self.finish(link, keys, any_down, ms);
        };
        // Depth mode: the detector's key states stand in for the steno keys. Whatever calibration muted reads as up.
        if leaving || pressed_esc {
            self.depth.reset_state();
        }
        let mut depth = *depths.depth;
        for (x, m) in depth.iter_mut().zip(&self.muted) {
            if *m {
                *x = 0;
            }
        }
        let virt = *self.depth.step(
            depths.cfg,
            depths.refs,
            self.capture.map(),
            &depth,
            depths.now_us,
        );
        // A stroke commits as one scan's key-ups, and a key that lands in the same scan starts the next one: the key-ups
        // go first
        for pass in [false, true] {
            for (i, d) in keys.iter_mut().enumerate() {
                if !self.capture.map().is_steno(i) {
                    continue;
                }
                if virt[i] != self.down[i] && virt[i] == pass {
                    self.down[i] = virt[i];
                    self.edge(link, i, virt[i], leaving, ms);
                }
                *d = false;
            }
        }
        self.finish(link, keys, any_down, ms)
    }

    /// One steno key changed to `down`.
    fn edge(&mut self, link: &mut HandsLink, i: usize, down: bool, leaving: bool, ms: u32) {
        if down {
            if !leaving {
                self.capture.press_at(i, ms);
            }
        } else if let Some(stroke) = self.capture.release_at(i, ms)
            && !link.stroke(stroke, repeat::NO, ms)
        {
            self.dropped += 1;
        }
    }

    fn finish(
        &mut self,
        link: &mut HandsLink,
        keys: [bool; NUM_KEYS],
        any_down: bool,
        ms: u32,
    ) -> Scan {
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
