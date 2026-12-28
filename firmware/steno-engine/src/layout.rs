//! Stroke bits and Plover's steno notation, as keymux's default layout has them.
//!
//! Bits: `S- T- K- P- W- H- R-` 0-6, `A- O-` 7-8, `*` 9, `-E -U` 10-11, `-F -R -P -B -L -G -T -S -D -Z` 12-21,
//! `#` 22, then the layout's extra keys (lyk: `+` 23, `ə` 24). Ported from `keymux/src/steno/layout.rs`
//! (`Layout::plover`, `parse_stroke_bits`, `parse_strokes`, `render_stroke`, `render_raw_stroke`).

use alloc::string::String;
use alloc::vec::Vec;

/// The keys in bit order, the number key last.
const KEYS: [char; 23] = [
    'S', 'T', 'K', 'P', 'W', 'H', 'R', 'A', 'O', '*', 'E', 'U', 'F', 'R', 'P', 'B', 'L', 'G', 'T',
    'S', 'D', 'Z', '#',
];
/// Slots that double as digits with the number key, and their digit.
const NUMBER_KEYS: [(usize, char); 10] = [
    (0, '1'),
    (1, '2'),
    (3, '3'),
    (5, '4'),
    (7, '5'),
    (8, '0'),
    (12, '6'),
    (14, '7'),
    (16, '8'),
    (18, '9'),
];
const LEFT_END: usize = 7;
const STAR_SLOT: usize = 9;
const AFTER_HYPHEN: usize = 10;
const RIGHT_START: usize = 12;
const NUMBER_SLOT: usize = 22;
const EXTRA_START: usize = 23;

/// The star key.
pub const STAR: u32 = 1 << STAR_SLOT;
/// The number key.
pub const NUMBER: u32 = 1 << NUMBER_SLOT;
/// The stroke that undoes: the star alone.
pub const UNDO_STROKE: u32 = STAR;
/// `-Z`, `-D`, `-S`, `-G`: the suffix keys, in the order Plover tries them.
pub const SUFFIX_KEYS: [u32; 4] = [1 << 21, 1 << 20, 1 << 19, 1 << 17];

/// Plover's layout, with the extra keys a theory adds after the number key (lyk: `+` and `ə`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    pub extra: Vec<char>,
}

impl Layout {
    /// Plover's own layout, no extra keys.
    pub const fn plover() -> Self {
        Self { extra: Vec::new() }
    }

    /// lyk's, as its keymux config has them (`extra_keys: ['+', 'ə']`): the join key `+` (bit 23) and the vowel key
    /// `ə` (bit 24, the old spelling key `~`).
    pub fn lyk() -> Self {
        Self {
            extra: alloc::vec!['+', 'ə'],
        }
    }

    /// One stroke, or `None` when it is not one (or has no keys). Plover's notation: keys in steno order, `-` before
    /// right-hand keys when nothing in the middle says where they start, digits for number keys with `#`.
    pub fn parse_stroke(&self, text: &str) -> Option<u32> {
        let bits = self.parse_stroke_bits(text)?;
        (bits != 0).then_some(bits)
    }

    /// [`Self::parse_stroke`], a lone `-` (no keys) included as `0`.
    pub fn parse_stroke_bits(&self, text: &str) -> Option<u32> {
        let mut bits = 0u32;
        let mut cursor = 0usize;
        let mut number = false;
        let mut hash_seen = false;
        let mut extras_seen = 0u32;
        for ch in text.chars() {
            if let Some(i) = self.extra.iter().position(|&k| k == ch) {
                if extras_seen & (1 << i) != 0 {
                    return None;
                }
                extras_seen |= 1 << i;
                bits |= 1 << (EXTRA_START + i);
                continue;
            }
            if ch == '#' {
                if hash_seen {
                    return None;
                }
                hash_seen = true;
                number = true;
                continue;
            }
            if ch == '-' {
                if cursor > AFTER_HYPHEN + 1 {
                    return None;
                }
                cursor = cursor.max(AFTER_HYPHEN);
                continue;
            }
            if let Some(&(slot, _)) = NUMBER_KEYS.iter().find(|(_, digit)| *digit == ch) {
                if slot < cursor {
                    return None;
                }
                bits |= 1 << slot;
                cursor = slot + 1;
                number = true;
                continue;
            }
            let offset = KEYS[cursor..NUMBER_SLOT].iter().position(|&k| k == ch)?;
            let slot = cursor + offset;
            bits |= 1 << slot;
            cursor = slot + 1;
        }
        if number {
            bits |= NUMBER;
        }
        Some(bits)
    }

    /// Strokes separated by `/`, as a dictionary key. A leading `/` is the empty stroke `0` (a word boundary).
    pub fn parse_strokes(&self, text: &str) -> Option<Vec<u32>> {
        let parts: Vec<&str> = text.split('/').collect();
        let mut strokes = Vec::with_capacity(parts.len());
        for (i, part) in parts.iter().enumerate() {
            if part.is_empty() {
                if i == 0 && parts.len() > 1 {
                    strokes.push(0);
                    continue;
                }
                return None;
            }
            strokes.push(self.parse_stroke_bits(part)?);
        }
        Some(strokes)
    }

    fn has_digits(bits: u32) -> bool {
        bits & NUMBER != 0 && NUMBER_KEYS.iter().any(|(slot, _)| bits & (1 << slot) != 0)
    }

    /// A stroke in Plover's canonical notation.
    pub fn render_stroke(&self, bits: u32) -> String {
        let down = |slot: usize| bits & (1 << slot) != 0;
        let digits = Self::has_digits(bits);
        let key = |slot: usize| -> char {
            if digits {
                if let Some(&(_, digit)) = NUMBER_KEYS.iter().find(|(s, _)| *s == slot) {
                    return digit;
                }
            }
            KEYS[slot]
        };
        let mut out = String::new();
        for (i, &k) in self.extra.iter().enumerate() {
            if down(EXTRA_START + i) {
                out.push(k);
            }
        }
        if down(NUMBER_SLOT) && !digits {
            out.push('#');
        }
        out.extend((0..LEFT_END).filter(|&slot| down(slot)).map(key));
        let middle = (LEFT_END..RIGHT_START).any(down);
        let right = (RIGHT_START..NUMBER_SLOT).any(down);
        if !middle && right {
            out.push('-');
        }
        out.extend((LEFT_END..NUMBER_SLOT).filter(|&slot| down(slot)).map(key));
        out
    }

    /// Strokes joined with `/`.
    pub fn render_strokes(&self, strokes: &[u32]) -> String {
        let mut out = String::new();
        for (i, &s) in strokes.iter().enumerate() {
            if i > 0 {
                out.push('/');
            }
            out.push_str(&self.render_stroke(s));
        }
        out
    }

    /// A stroke as typed when nothing translates it: left hand, `-`, star, right hand (`STPHA-UBGS`).
    pub fn render_raw_stroke(&self, bits: u32) -> String {
        let letters = |range: core::ops::Range<usize>| -> String {
            range
                .filter(|i| bits & (1 << i) != 0)
                .map(|i| KEYS[i])
                .collect()
        };
        let mut out: String = self
            .extra
            .iter()
            .enumerate()
            .filter(|(i, _)| bits & (1 << (EXTRA_START + i)) != 0)
            .map(|(_, &k)| k)
            .collect();
        if bits & NUMBER != 0 {
            out.push('#');
        }
        let left = letters(0..STAR_SLOT);
        let right = letters(STAR_SLOT + 1..NUMBER_SLOT);
        let star = bits & STAR != 0;
        if left.is_empty() && !star && right.is_empty() {
            return out;
        }
        out.push_str(&left);
        out.push('-');
        if star {
            out.push('*');
        }
        out.push_str(&right);
        out
    }

    /// Whether a stroke could be written with digits: it has the number key and a key that doubles as a digit.
    pub fn can_be_digits(&self, bits: u32) -> bool {
        Self::has_digits(bits)
    }

    /// Where the middle (vowels and star) starts.
    pub const fn left_end(&self) -> usize {
        LEFT_END
    }

    pub const fn right_start(&self) -> usize {
        RIGHT_START
    }

    pub const fn number_slot(&self) -> usize {
        NUMBER_SLOT
    }

    pub const fn extra_start(&self) -> usize {
        EXTRA_START
    }

    /// The extra keys' letters, in bit order from [`Self::extra_start`].
    pub fn extra_keys(&self) -> &[char] {
        &self.extra
    }

    /// The letter of the key at `slot`.
    pub fn key_at(&self, slot: usize) -> Option<char> {
        KEYS.get(slot)
            .or_else(|| self.extra.get(slot.checked_sub(EXTRA_START)?))
            .copied()
    }
}
