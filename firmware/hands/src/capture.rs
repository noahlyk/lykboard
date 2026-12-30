//! Which board keys are steno keys, and the chord they make.
//!
//! The map follows keymux's default QWERTY steno layout (`keymux/src/steno/layouts/qwerty.ron`, Plover's keyboard
//! machine) on this board's keys, with the vowels on the tilted thumb pairs as `layout/layout.html` marks them
//! (`A O | E U`). [`StenoMap::LYK`] is lyk's, as the owner's keymux builds it (`config.ron`'s steno layer, the
//! Glove80's too): the star on `Y` and `H`, the join key `+` (bit 23) on `T` and `G`, the vowel key `ə` (bit 24) on
//! `Q` (`S-` is `A` alone) and the number bar `#` also on `Z`.
//!
//! A stroke ends when every key is up (keymux's `ChordState`); a key that shares its bits with another held key
//! (`Q` and `A` are both `S-`) releases only the bits no other held key still presses.
//!
//! As keymux's engine does around its `ChordState`:
//! - **First-up** (`{:firstup}`): a key coming up with others still down makes a question for the brain, which has
//!   the dictionary ([`Capture::take_question`], [`Capture::send_early`]).
//! - **Sticky `+`** (lyk's `06-lyk-sticky-plus` mod): hold `+` and every stroke goes as its other keys come up.
//! - **Hold to repeat**: tap a stroke, press it again and hold: after [`REPEAT_DELAY_MS`] it is sent again every
//!   [`REPEAT_RATE_MS`] ([`Capture::tick`]), but never before the last one's output is typed: a long translation
//!   takes longer to type than the rate, and repeats that came faster would pile up in the typer until it cut the
//!   text. As keymux's own repeat, whose typing holds its loop until it is done.

use crate::chord::ChordState;
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_protocol::link::repeat;

/// Stroke bits (keymux's): `S-` 0 ... `-Z` 21, `#` 22, extra keys after.
pub mod bit {
    pub const S: u32 = 1 << 0;
    pub const T: u32 = 1 << 1;
    pub const K: u32 = 1 << 2;
    pub const P: u32 = 1 << 3;
    pub const W: u32 = 1 << 4;
    pub const H: u32 = 1 << 5;
    pub const R: u32 = 1 << 6;
    pub const A: u32 = 1 << 7;
    pub const O: u32 = 1 << 8;
    pub const STAR: u32 = 1 << 9;
    pub const E: u32 = 1 << 10;
    pub const U: u32 = 1 << 11;
    pub const RF: u32 = 1 << 12;
    pub const RR: u32 = 1 << 13;
    pub const RP: u32 = 1 << 14;
    pub const RB: u32 = 1 << 15;
    pub const RL: u32 = 1 << 16;
    pub const RG: u32 = 1 << 17;
    pub const RT: u32 = 1 << 18;
    pub const RS: u32 = 1 << 19;
    pub const RD: u32 = 1 << 20;
    pub const RZ: u32 = 1 << 21;
    pub const NUM: u32 = 1 << 22;
    /// lyk's join key.
    pub const JOIN: u32 = 1 << 23;
    /// lyk's vowel key `ə` (keymux's second extra key).
    pub const SCHWA: u32 = 1 << 24;
}

/// (key id, stroke bits) shared by both maps.
const COMMON: &[(&str, u32)] = &[
    ("R4C2", bit::S),   // A
    ("R3C3", bit::T),   // W
    ("R4C3", bit::K),   // S
    ("R3C4", bit::P),   // E
    ("R4C4", bit::W),   // D
    ("R3C5", bit::H),   // R
    ("R4C5", bit::R),   // F
    ("T1", bit::A),     // left thumb, outer (Space)
    ("T2", bit::O),     // left thumb, inner (Enter)
    ("T3", bit::E),     // right thumb, inner (Del)
    ("T4", bit::U),     // right thumb, outer (Bksp)
    ("R3C8", bit::RF),  // U
    ("R4C8", bit::RR),  // J
    ("R3C9", bit::RP),  // I
    ("R4C9", bit::RB),  // K
    ("R3C10", bit::RL), // O
    ("R4C10", bit::RG), // L
    ("R3C11", bit::RT), // P
    ("R4C11", bit::RS), // ;
    ("R3C12", bit::RD), // [
    ("R4C12", bit::RZ), // '
    ("R2C2", bit::NUM),
    ("R2C3", bit::NUM),
    ("R2C4", bit::NUM),
    ("R2C5", bit::NUM),
    ("R2C6", bit::NUM),
    ("R2C7", bit::NUM),
    ("R2C8", bit::NUM),
    ("R2C9", bit::NUM),
    ("R2C10", bit::NUM),
    ("R2C11", bit::NUM),
];

/// keymux's default: `Q` is `S-` too, the star on T, G, H and Y.
const PLOVER_KEYS: &[(&str, u32)] = &[
    ("R3C2", bit::S),
    ("R3C6", bit::STAR),
    ("R4C6", bit::STAR),
    ("R4C7", bit::STAR),
    ("R3C7", bit::STAR),
];
/// lyk's (the owner's keymux `layout_overrides`): the star on Y and H, the join key on T and G, `ə` on Q, `#` on Z too.
const LYK_KEYS: &[(&str, u32)] = &[
    ("R3C7", bit::STAR),
    ("R4C7", bit::STAR),
    ("R3C6", bit::JOIN),
    ("R4C6", bit::JOIN),
    ("R3C2", bit::SCHWA),
    ("R5C2", bit::NUM),
];

/// Stroke bits by key index; 0 for a key that is not a steno key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StenoMap {
    bits: [u32; NUM_KEYS],
}

const fn build(a: &[(&str, u32)], b: &[(&str, u32)]) -> StenoMap {
    let mut bits = [0u32; NUM_KEYS];
    let mut i = 0;
    while i < a.len() + b.len() {
        let (id, value) = if i < a.len() { a[i] } else { b[i - a.len()] };
        let Some(k) = key_index(id) else {
            panic!("steno map names a key id that is not in pcb/layout.json");
        };
        assert!(bits[k] == 0, "steno map binds a key twice");
        bits[k] = value;
        i += 1;
    }
    StenoMap { bits }
}

impl StenoMap {
    /// keymux's default QWERTY steno layout on this board.
    pub const PLOVER: Self = build(COMMON, PLOVER_KEYS);
    /// lyk's.
    pub const LYK: Self = build(COMMON, LYK_KEYS);

    pub const fn bits(&self, key: usize) -> u32 {
        if key < NUM_KEYS { self.bits[key] } else { 0 }
    }

    pub const fn is_steno(&self, key: usize) -> bool {
        self.bits(key) != 0
    }
}

/// A second press of the last stroke this soon after it may be held to repeat (keymux's `double_tap_window_ms`).
pub const DOUBLE_TAP_MS: u32 = 300;
/// How long that press is held before it repeats (`repeat_delay_ms`).
pub const REPEAT_DELAY_MS: u32 = 300;
/// Between repeats (`repeat_rate_ms`).
pub const REPEAT_RATE_MS: u32 = 40;

/// Steno keys down, and the stroke they make.
#[derive(Debug)]
pub struct Capture {
    map: StenoMap,
    chord: ChordState,
    down: [bool; NUM_KEYS],
    /// The keys of the chord that have come up
    released: u32,
    /// A first-up question to ask: (stroke so far, keys up)
    question: Option<(u32, u32)>,
    /// The last stroke sent and when
    last: Option<(u32, u32)>,
    /// A double tap being held: (stroke, since)
    arming: Option<(u32, u32)>,
    /// A stroke repeating: (stroke, when the next is due)
    repeating: Option<(u32, u32)>,
}

impl Capture {
    pub const fn new(map: StenoMap) -> Self {
        Self {
            map,
            chord: ChordState::new(),
            down: [false; NUM_KEYS],
            released: 0,
            question: None,
            last: None,
            arming: None,
            repeating: None,
        }
    }

    pub const fn map(&self) -> &StenoMap {
        &self.map
    }

    /// Change the map; only between strokes ([`Self::idle`]), so a stroke is read with one map.
    pub fn set_map(&mut self, map: StenoMap) {
        if self.idle() {
            self.map = map;
        }
    }

    /// Whether no steno key is down.
    pub fn idle(&self) -> bool {
        !self.down.contains(&true)
    }

    /// A key went down. False when it is not a steno key (the caller handles it as a plain key).
    pub const fn press(&mut self, key: usize) -> bool {
        let bits = self.map.bits(key);
        if bits == 0 {
            return false;
        }
        self.down[key] = true;
        self.chord.press(bits);
        true
    }

    /// [`Self::press`] at `ms`: a second press of the last stroke soon after it may be held to repeat.
    pub fn press_at(&mut self, key: usize, ms: u32) -> bool {
        let before = self.chord.held();
        let consumed = self.press(key);
        if self.chord.held() != before {
            self.repeating = None;
            self.released &= !self.chord.held();
            self.arming = self.last.and_then(|(stroke, at)| {
                (self.chord.is_fresh()
                    && self.chord.pending() == stroke
                    && ms.wrapping_sub(at) <= DOUBLE_TAP_MS)
                    .then_some((stroke, ms))
            });
        }
        consumed
    }

    /// A key came up: the finished stroke, once every steno key is up or when `+` alone is left held.
    /// `(consumed, stroke)`.
    pub fn release(&mut self, key: usize) -> (bool, Option<u32>) {
        let bits = self.map.bits(key);
        if bits == 0 || !self.down[key] {
            return (bits != 0, None);
        }
        self.down[key] = false;
        let still: u32 = self
            .down
            .iter()
            .enumerate()
            .filter(|(_, d)| **d)
            .fold(0, |acc, (k, _)| acc | self.map.bits(k));
        let up = bits & !still;
        // Letting go of a key ends a repeat in progress and cancels one about to start
        self.arming = None;
        self.repeating = None;
        self.released |= up;
        let mut stroke = self.chord.release(up);
        if stroke.is_none() && up != 0 && self.chord.held() != 0 && self.chord.is_fresh() {
            let pending = self.chord.pending();
            if self.chord.held() == bit::JOIN && pending & !bit::JOIN != 0 {
                stroke = self.chord.send_early();
            } else {
                self.question = Some((pending, self.released));
            }
        }
        if stroke.is_some() || self.chord.held() == 0 {
            self.question = None;
            self.released = 0;
        }
        (true, stroke)
    }

    /// [`Self::release`] at `ms`.
    pub fn release_at(&mut self, key: usize, ms: u32) -> Option<u32> {
        let (_, stroke) = self.release(key);
        if let Some(stroke) = stroke {
            self.last = Some((stroke, ms));
        }
        stroke
    }

    /// The first-up question the last release made, once: `(stroke so far, keys up)`.
    pub const fn take_question(&mut self) -> Option<(u32, u32)> {
        self.question.take()
    }

    /// The brain says `stroke` is sent now: the stroke to send, if its chord is still in progress.
    pub fn send_early(&mut self, stroke: u32, ms: u32) -> Option<u32> {
        let still = self.chord.held() != 0
            && self.chord.is_fresh()
            && self.chord.pending() & stroke == stroke;
        still.then(|| {
            self.question = None;
            self.released = 0;
            self.last = Some((stroke, ms));
            self.chord.send_early_as(stroke)
        })
    }

    /// The repeat due at `ms`, if any: `(stroke, link::repeat kind)`. `ready`: the output of the strokes sent so far
    /// has been typed; until it is, a repeat that is due waits (and the next one is due [`REPEAT_RATE_MS`] after it).
    pub fn tick(&mut self, ms: u32, ready: bool) -> Option<(u32, u8)> {
        if let Some((stroke, since)) = self.arming {
            if ready
                && ms.wrapping_sub(since) >= REPEAT_DELAY_MS
                && self.chord.is_fresh()
                && self.chord.pending() == stroke
            {
                self.arming = None;
                // Sent now, so letting go of the keys must not send it again
                self.chord.mark_sent();
                self.repeating = Some((stroke, ms.wrapping_add(REPEAT_RATE_MS)));
                self.last = Some((stroke, ms));
                return Some((stroke, repeat::FIRST));
            }
            return None;
        }
        let (stroke, next) = self.repeating?;
        if !ready || ms.wrapping_sub(next).cast_signed() < 0 {
            return None;
        }
        self.repeating = Some((stroke, ms.wrapping_add(REPEAT_RATE_MS)));
        self.last = Some((stroke, ms));
        Some((stroke, repeat::AGAIN))
    }

    /// `tick` has nothing to do at any time (no double tap armed, no stroke repeating) and no first-up question waits.
    pub const fn timers_idle(&self) -> bool {
        self.arming.is_none() && self.repeating.is_none() && self.question.is_none()
    }

    /// Abandon the stroke in progress: the keys still down send nothing, and a repeat or a first-up question is
    /// forgotten. The last stroke (for a double tap) stays.
    pub const fn discard(&mut self) {
        self.chord.mark_sent();
        self.question = None;
        self.arming = None;
        self.repeating = None;
    }

    /// Drop the chord in progress (profile switch, the brain lost mid-stroke).
    pub const fn clear(&mut self) {
        self.chord.clear();
        self.down = [false; NUM_KEYS];
        self.released = 0;
        self.question = None;
        self.arming = None;
        self.repeating = None;
    }
}
