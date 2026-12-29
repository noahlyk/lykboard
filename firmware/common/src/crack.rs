//! Crack assist: the pairs of steno keys one finger presses together, "on the crack" (`T`+`K`, `-T`+`-S`, ...).
//!
//! On the crack the finger's force is split, so one of the two keys often stops short of its actuation. With a
//! pair's level set, that key counts too once it is deeper than the level while its partner is pressed
//! (`steno_hands::crack`). The level is a percentage of the short key's own actuation; 0 is off. It is a setting of the
//! profile slot, kept with the stroke settings (`strokecfg`), and only the steno slot looks at it.
//!
//! The pairs are fixed: two keys of one finger in the lyk steno map (a column's two rows, a thumb's two keys, the
//! number bar over the top row). Keys that make the same stroke key (`S`, `*`, `+`) are no pair: either one is enough.

/// Pairs that have a level of their own.
pub const PAIRS: usize = 11;

/// The lowest and highest level, percent of the key's actuation.
pub const MIN_PERCENT: u8 = 30;
pub const MAX_PERCENT: u8 = 90;

/// The level of every pair, percent of the short key's actuation (0: off).
pub type Levels = [u8; PAIRS];

pub const OFF: Levels = [0; PAIRS];

/// The name of each pair, as the tool takes and shows it (the number bar is one setting for all its columns).
pub const NAMES: [&str; PAIRS] = [
    "TK", "PW", "HR", "FR", "PB", "LG", "TS", "DZ", "AO", "EU", "num",
];

/// (pair, key, key), by key id.
pub const KEYS: &[(usize, &str, &str)] = &[
    (0, "R3C3", "R4C3"),
    (1, "R3C4", "R4C4"),
    (2, "R3C5", "R4C5"),
    (3, "R3C8", "R4C8"),
    (4, "R3C9", "R4C9"),
    (5, "R3C10", "R4C10"),
    (6, "R3C11", "R4C11"),
    (7, "R3C12", "R4C12"),
    (8, "T1", "T2"),
    (9, "T3", "T4"),
    (10, "R2C2", "R3C2"),
    (10, "R2C3", "R3C3"),
    (10, "R2C4", "R3C4"),
    (10, "R2C5", "R3C5"),
    (10, "R2C7", "R3C7"),
    (10, "R2C8", "R3C8"),
    (10, "R2C9", "R3C9"),
    (10, "R2C10", "R3C10"),
    (10, "R2C11", "R3C11"),
];

/// Whether every level is off.
pub const fn is_off(levels: &Levels) -> bool {
    let mut i = 0;
    while i < PAIRS {
        if levels[i] != 0 {
            return false;
        }
        i += 1;
    }
    true
}

/// A level is 0 or `MIN_PERCENT..=MAX_PERCENT`.
pub const fn valid(percent: u8) -> bool {
    percent == 0 || (percent >= MIN_PERCENT && percent <= MAX_PERCENT)
}
