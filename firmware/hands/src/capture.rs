//! Which board keys are steno keys, and the chord they make.
//!
//! The map follows keymux's default QWERTY steno layout (`keymux/src/steno/layouts/qwerty.ron`, Plover's keyboard
//! machine) on this board's keys, with the vowels on the tilted thumb pairs as `layout/layout.html` marks them
//! (`A O | E U`). [`StenoMap::LYK`] is lyk's, as the owner's keymux builds it: the star on `Y` and `H`, the
//! join key `+` (bit 23) on `T` and `G`.
//!
//! A stroke ends when every key is up (keymux's `ChordState`); a key that shares its bits with another held key
//! (`Q` and `A` are both `S-`) releases only the bits no other held key still presses.

use crate::chord::ChordState;
use steno_common::keytable::{NUM_KEYS, key_index};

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
}

/// (key id, stroke bits) shared by both maps.
const COMMON: &[(&str, u32)] = &[
    ("R4C2", bit::S),   // A
    ("R3C2", bit::S),   // Q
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

/// keymux's default: the star on T, G, H and Y.
const PLOVER_STAR: &[(&str, u32)] = &[
    ("R3C6", bit::STAR),
    ("R4C6", bit::STAR),
    ("R4C7", bit::STAR),
    ("R3C7", bit::STAR),
];
/// lyk's: the star on Y and H, the join key on T and G.
const LYK_KEYS: &[(&str, u32)] = &[
    ("R3C7", bit::STAR),
    ("R4C7", bit::STAR),
    ("R3C6", bit::JOIN),
    ("R4C6", bit::JOIN),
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
    pub const PLOVER: Self = build(COMMON, PLOVER_STAR);
    /// lyk's.
    pub const LYK: Self = build(COMMON, LYK_KEYS);

    pub const fn bits(&self, key: usize) -> u32 {
        if key < NUM_KEYS { self.bits[key] } else { 0 }
    }

    pub const fn is_steno(&self, key: usize) -> bool {
        self.bits(key) != 0
    }
}

/// Steno keys down, and the stroke they make.
#[derive(Debug)]
pub struct Capture {
    map: StenoMap,
    chord: ChordState,
    down: [bool; NUM_KEYS],
}

impl Capture {
    pub const fn new(map: StenoMap) -> Self {
        Self {
            map,
            chord: ChordState::new(),
            down: [false; NUM_KEYS],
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

    /// A key came up: the finished stroke once every steno key is up. `(consumed, stroke)`.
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
        (true, self.chord.release(bits & !still))
    }

    /// The stroke held now, if a key went down since the last one was sent.
    pub const fn pending(&self) -> Option<u32> {
        if self.chord.is_fresh() {
            Some(self.chord.pending())
        } else {
            None
        }
    }

    /// The held stroke was sent as a repeat: letting go must not send it again.
    pub const fn mark_sent(&mut self) {
        self.chord.mark_sent();
    }

    /// Drop the chord in progress (profile switch, the brain lost mid-stroke).
    pub const fn clear(&mut self) {
        self.chord.clear();
        self.down = [false; NUM_KEYS];
    }
}
