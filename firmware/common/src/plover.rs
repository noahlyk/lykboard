//! Plover HID: which steno keys are down, on its own USB interface (USB interface 7, `usb_ids::IF_PLOVER`).
//!
//! The protocol is dnaq/plover-machine-hid's (merged into mainline Plover): a vendor-defined input report, usage page
//! `0xFF50`, usage `0x4C56`, report ID `0x50`, and a 64-bit bitmap with one bit per key, sent on every change of
//! the bitmap (the host builds the strokes itself). [`REPORT_DESCRIPTOR`] is the README's, byte for byte.
//!
//! Two numberings, one table: in this crate a bitmap (`u64`) has bit `k` = key `k` of [`BIT_NAMES`] (`S1-` is bit 0).
//! On the wire Plover reads the 8 bytes after the ID as ONE big-endian 64-bit number with key `k` at bit `63 - k`
//! (opensteno/plover `plover/machine/plover_hid.py`: `int.from_bytes(report[1:9], "big")`, then
//! `key_state >> (63 - i) & 1` over `STENO_KEY_CHART`; QMK's `plover_hid.c` writes the same). So `S1-` is the
//! top bit of byte 1 (`50 80 00 ..`) and `X26` the low bit of byte 8. [`encode`] / [`decode`] are the only
//! conversion between the two.
//!
//! What is here (no hardware, host-tested):
//! - [`Mode`]: the per-slot setting (off, mirror, machine), kept in the steno slot's stroke parameters;
//! - [`MAP`]: the ONE table from our key ids to bits (the stroke map of `docs/USAGE.md` onto the protocol's key
//!   order), and [`BIT_NAMES`], the protocol's key order;
//! - [`bitmap`] / [`encode`]: a key state to a report;
//! - [`Reporter`]: when a report is due (only when the bitmap changes; all zero when reporting stops; a key that
//!   was already down when reporting started stays out until it has come up).
//!
//! Not verified against a real Plover or on a board.

use crate::keytable::{NUM_KEYS, key_index};

/// Usage page (vendor defined).
pub const USAGE_PAGE: u16 = 0xFF50;
/// Usage.
pub const USAGE: u16 = 0x4C56;
/// Report ID.
pub const REPORT_ID: u8 = 0x50;
/// Bytes of the bitmap.
pub const BITMAP_LEN: usize = 8;
/// Bytes on the wire: the ID and the bitmap.
pub const REPORT_LEN: usize = 1 + BITMAP_LEN;

/// The report descriptor of dnaq/plover-machine-hid's README, byte for byte.
#[rustfmt::skip]
pub const REPORT_DESCRIPTOR: &[u8] = &[
    0x06, 0x50, 0xFF, // Usage Page (0xFF50)
    0x0A, 0x56, 0x4C, // Usage (0x4C56)
    0xA1, 0x02,       // Collection (Logical)
    0x85, 0x50,       //   Report ID (0x50)
    0x25, 0x01,       //   Logical Maximum (1)
    0x75, 0x01,       //   Report Size (1)
    0x95, 0x40,       //   Report Count (64)
    0x05, 0x0A,       //   Usage Page (Ordinal)
    0x19, 0x00,       //   Usage Minimum (0)
    0x29, 0x3F,       //   Usage Maximum (63)
    0x81, 0x02,       //   Input (Data, Variable, Absolute)
    0xC0,             // End Collection
];

/// What the steno slot does with Plover HID.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Mode {
    /// Nothing is sent (today's behaviour).
    #[default]
    Off = 0,
    /// Reports are sent; the board still types steno through the brain. A Plover that also types the strokes
    /// types everything twice: use it for tools that only watch.
    Mirror = 1,
    /// Reports are sent; the board types nothing from the steno keys and the brain is bypassed: the steno profile
    /// is a plain steno machine for Plover.
    Machine = 2,
}

impl Mode {
    pub const NAMES: [&'static str; 3] = ["off", "mirror", "machine"];

    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Off),
            1 => Some(Self::Mirror),
            2 => Some(Self::Machine),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::NAMES
            .iter()
            .position(|n| n.eq_ignore_ascii_case(s))
            .and_then(|i| Self::from_u8(i as u8))
    }

    /// Whether reports are sent.
    pub const fn reports(self) -> bool {
        !matches!(self, Self::Off)
    }
}

/// The protocol's key order, key 0 first (our bitmap's bit 0; on the wire the top bit of byte 1).
#[rustfmt::skip]
pub const BIT_NAMES: [&str; 64] = [
    "S1-", "T-", "K-", "P-", "W-", "H-", "R-", "A-", "O-", "*1", "-E", "-U", "-F", "-R", "-P", "-B", "-L", "-G",
    "-T", "-S", "-D", "-Z", "#1",
    "S2-", "*2", "*3", "*4", "#2", "#3", "#4", "#5", "#6", "#7", "#8", "#9", "#A", "#B", "#C",
    "X1", "X2", "X3", "X4", "X5", "X6", "X7", "X8", "X9", "X10", "X11", "X12", "X13", "X14", "X15", "X16", "X17",
    "X18", "X19", "X20", "X21", "X22", "X23", "X24", "X25", "X26",
];

/// The bit of a protocol key name.
pub const fn bit_named(name: &str) -> u8 {
    let mut i = 0;
    while i < BIT_NAMES.len() {
        if crate::keytable::str_eq(BIT_NAMES[i], name) {
            return i as u8;
        }
        i += 1;
    }
    panic!("not a Plover HID key name");
}

/// Our key (by id) to the protocol's key (by name). The only place this mapping lives; `docs/USAGE.md` ("Stroke map")
/// has the same keys, and a test compares the two.
///
/// Two keys of one steno key (`*`, `#`) take the protocol keys of it: the `*` on `Y` is `*1`, on `H` it is `*2`. The
/// ten number-row keys `1` .. `0` are `#1` and then `#2` .. `#A`, the `#` on `Z` is `#B` (Plover treats every `#` as
/// the number key). `S-` is `A` alone (`S1-`). lyk's keys have no protocol key of their own: the two `+` join keys
/// take `X1` (`T`) and `X2` (`G`), the vowel key `ə` (`Q`) takes `X3`; Plover leaves them unmapped by default, and
/// keymux reads them once its `plover_hid` keys name them (`"X1": "+", "X2": "+", "X3": "ə"`).
pub const MAP: &[(&str, &str)] = &[
    ("R4C2", "S1-"), // A
    ("R3C3", "T-"),  // W
    ("R4C3", "K-"),  // S
    ("R3C4", "P-"),  // E
    ("R4C4", "W-"),  // D
    ("R3C5", "H-"),  // R
    ("R4C5", "R-"),  // F
    ("T1", "A-"),    // left thumb, outer
    ("T2", "O-"),    // left thumb, inner
    ("T3", "-E"),    // right thumb, inner
    ("T4", "-U"),    // right thumb, outer
    ("R3C7", "*1"),  // Y
    ("R4C7", "*2"),  // H
    ("R3C8", "-F"),  // U
    ("R4C8", "-R"),  // J
    ("R3C9", "-P"),  // I
    ("R4C9", "-B"),  // K
    ("R3C10", "-L"), // O
    ("R4C10", "-G"), // L
    ("R3C11", "-T"), // P
    ("R4C11", "-S"), // ;
    ("R3C12", "-D"), // [
    ("R4C12", "-Z"), // '
    ("R2C2", "#1"),  // 1
    ("R2C3", "#2"),  // 2
    ("R2C4", "#3"),  // 3
    ("R2C5", "#4"),  // 4
    ("R2C6", "#5"),  // 5
    ("R2C7", "#6"),  // 6
    ("R2C8", "#7"),  // 7
    ("R2C9", "#8"),  // 8
    ("R2C10", "#9"), // 9
    ("R2C11", "#A"), // 0
    ("R5C2", "#B"),  // Z
    ("R3C6", "X1"),  // T, the join key
    ("R4C6", "X2"),  // G, the join key
    ("R3C2", "X3"),  // Q, the vowel key ə
];

const NONE: u8 = 0xFF;

/// The bit of every key, [`NONE`] for a key that is not a steno key.
const BITS: [u8; NUM_KEYS] = {
    let mut bits = [NONE; NUM_KEYS];
    let mut i = 0;
    while i < MAP.len() {
        let (id, name) = MAP[i];
        let Some(k) = key_index(id) else {
            panic!("the Plover HID map names a key id that is not in pcb/layout.json");
        };
        assert!(bits[k] == NONE, "the Plover HID map binds a key twice");
        bits[k] = bit_named(name);
        i += 1;
    }
    bits
};

/// The bit of key `key`, if it is one of the steno keys.
pub const fn bit_of(key: usize) -> Option<u8> {
    if key < NUM_KEYS && BITS[key] != NONE {
        Some(BITS[key])
    } else {
        None
    }
}

/// Whether `key` is a Plover HID key.
pub const fn is_key(key: usize) -> bool {
    bit_of(key).is_some()
}

/// The bitmap of a key state; keys that are not steno keys are ignored.
pub fn bitmap(down: &[bool; NUM_KEYS]) -> u64 {
    down.iter()
        .enumerate()
        .filter(|(_, d)| **d)
        .filter_map(|(k, _)| bit_of(k))
        .fold(0, |acc, b| acc | (1u64 << b))
}

/// A report on the wire: the ID, then the bitmap as Plover reads it: one big-endian 64-bit number with key `k` (our
/// bit `k`) at bit `63 - k`, so key 0 (`S1-`) is the most significant bit of byte 1.
pub fn encode(bitmap: u64) -> [u8; REPORT_LEN] {
    let mut r = [0u8; REPORT_LEN];
    r[0] = REPORT_ID;
    r[1..].copy_from_slice(&bitmap.reverse_bits().to_be_bytes());
    r
}

/// The bitmap (bit `k` = key `k`) of a report on the wire, if it is one; the inverse of [`encode`].
pub fn decode(report: &[u8]) -> Option<u64> {
    let r: &[u8; REPORT_LEN] = report.try_into().ok()?;
    (r[0] == REPORT_ID)
        .then(|| u64::from_be_bytes(r[1..].try_into().unwrap_or([0; BITMAP_LEN])).reverse_bits())
}

/// When a report is due.
///
/// - Only when the bitmap changes: a scan with the same keys sends nothing.
/// - Reporting stops (the mode is off, or the slot is not steno): one all-zero report if anything was down, so the
///   host never sees a key stuck.
/// - A key that was down when reporting (re)started, or while it was stopped, stays out of the bitmap until it has
///   come up: no half of a stroke reaches the host.
#[derive(Clone, Debug)]
pub struct Reporter {
    last: u64,
    blocked: [bool; NUM_KEYS],
}

impl Default for Reporter {
    fn default() -> Self {
        Self::new()
    }
}

impl Reporter {
    pub const fn new() -> Self {
        Self {
            last: 0,
            blocked: [false; NUM_KEYS],
        }
    }

    /// The bitmap the host has now.
    pub const fn current(&self) -> u64 {
        self.last
    }

    /// One scan. `active`: reports are wanted (a steno slot, mode not off); `state`: the steno keys that are down.
    /// The report to send, if the bitmap changed.
    pub fn step(&mut self, active: bool, state: &[bool; NUM_KEYS]) -> Option<[u8; REPORT_LEN]> {
        let next = if active {
            let mut s = [false; NUM_KEYS];
            for (k, b) in self.blocked.iter_mut().enumerate() {
                *b &= state[k];
                s[k] = state[k] && !*b;
            }
            bitmap(&s)
        } else {
            self.blocked = *state;
            0
        };
        (next != self.last).then(|| {
            self.last = next;
            encode(next)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(ids: &[&str]) -> [bool; NUM_KEYS] {
        let mut s = [false; NUM_KEYS];
        for id in ids {
            s[key_index(id).unwrap()] = true;
        }
        s
    }

    #[test]
    fn descriptor_is_the_readmes() {
        assert_eq!(
            REPORT_DESCRIPTOR,
            [
                0x06, 0x50, 0xff, 0x0a, 0x56, 0x4c, 0xa1, 0x02, 0x85, 0x50, 0x25, 0x01, 0x75, 0x01,
                0x95, 0x40, 0x05, 0x0a, 0x19, 0x00, 0x29, 0x3f, 0x81, 0x02, 0xc0
            ]
        );
        assert_eq!(REPORT_DESCRIPTOR[1..3], USAGE_PAGE.to_le_bytes());
        assert_eq!(REPORT_DESCRIPTOR[4..6], USAGE.to_le_bytes());
        assert_eq!(REPORT_DESCRIPTOR[9], REPORT_ID);
        // 64 one-bit fields: Report Count 64, Size 1
        assert_eq!(REPORT_DESCRIPTOR[13] * REPORT_DESCRIPTOR[15], 64);
        assert_eq!(REPORT_LEN, 9);
    }

    #[test]
    fn key_order_is_the_readmes() {
        let order = "S1- T- K- P- W- H- R- A- O- *1 -E -U -F -R -P -B -L -G -T -S -D -Z #1 \
                     S2- *2 *3 *4 #2 #3 #4 #5 #6 #7 #8 #9 #A #B #C";
        let first: Vec<&str> = order.split_whitespace().collect();
        assert_eq!(first.len(), 38);
        assert_eq!(&BIT_NAMES[..38], &first[..]);
        for (i, n) in BIT_NAMES[38..].iter().enumerate() {
            assert_eq!(*n, format!("X{}", i + 1));
        }
        assert_eq!(BIT_NAMES[63], "X26");
        // no name twice
        for (i, a) in BIT_NAMES.iter().enumerate() {
            assert_eq!(BIT_NAMES.iter().position(|b| b == a), Some(i), "{a}");
        }
    }

    #[test]
    fn map_has_thirty_seven_distinct_keys_and_bits() {
        assert_eq!(MAP.len(), 37);
        let mut seen = 0u64;
        for (id, name) in MAP {
            assert!(key_index(id).is_some(), "{id}");
            let b = bit_named(name);
            assert_eq!(seen & (1 << b), 0, "{name} twice");
            seen |= 1 << b;
        }
        assert_eq!((0..NUM_KEYS).filter(|k| is_key(*k)).count(), 37);
    }

    /// Plover's own reading of a report (opensteno/plover `plover/machine/plover_hid.py`, `_parse` and `_send`):
    /// `key_state = int.from_bytes(report[1:9], "big")`, then key `i` of `STENO_KEY_CHART` is down when
    /// `key_state >> (63 - i) & 1`. Written out here so the tests check the wire bytes against Plover, not against
    /// [`decode`].
    fn plover_reads(report: &[u8; REPORT_LEN]) -> Vec<&'static str> {
        assert_eq!(report[0], 0x50);
        let key_state = u64::from_be_bytes(report[1..].try_into().unwrap());
        (0..64)
            .filter(|i| key_state >> (63 - i) & 1 == 1)
            .map(|i| BIT_NAMES[i])
            .collect()
    }

    /// QMK's writer (`quantum/plover_hid.c`, `plover_hid_update`): button `b` sets
    /// `data[b / 8] |= 1 << (7 - (b % 8))`, data being the 8 bytes after the report ID.
    fn qmk_writes(buttons: &[usize]) -> [u8; REPORT_LEN] {
        let mut r = [0u8; REPORT_LEN];
        r[0] = 0x50;
        for &b in buttons {
            r[1 + b / 8] |= 1 << (7 - (b % 8));
        }
        r
    }

    fn named(names: &[&str]) -> u64 {
        names.iter().fold(0, |acc, n| acc | (1u64 << bit_named(n)))
    }

    #[test]
    fn golden_reports() {
        // S- T- K-: A (S-), W (T-), S (K-): keys 0, 1, 2 are the top three bits of byte 1
        let stroke = bitmap(&keys(&["R4C2", "R3C3", "R4C3"]));
        assert_eq!(stroke, named(&["S1-", "T-", "K-"]));
        assert_eq!(encode(stroke), [0x50, 0xE0, 0, 0, 0, 0, 0, 0, 0]);
        // nothing is S2- (key 23)
        assert!(MAP.iter().all(|(_, name)| *name != "S2-"));
        // the vowel key ə on Q is X3 (key 40): the top bit of byte 6
        assert_eq!(
            encode(bitmap(&keys(&["R3C2"]))),
            [0x50, 0, 0, 0, 0, 0, 0x80, 0, 0]
        );
        // the # on Z is #B (key 36): byte 5 0x08
        assert_eq!(
            encode(bitmap(&keys(&["R5C2"]))),
            [0x50, 0, 0, 0, 0, 0x08, 0, 0, 0]
        );
        // a star: Y is *1 (key 9, byte 2 0x40), H is *2 (key 24, the top bit of byte 4)
        assert_eq!(
            encode(bitmap(&keys(&["R3C7"]))),
            [0x50, 0, 0x40, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            encode(bitmap(&keys(&["R4C7"]))),
            [0x50, 0, 0, 0, 0x80, 0, 0, 0, 0]
        );
        // -Z, the last of the right hand (key 21)
        assert_eq!(bitmap(&keys(&["R4C12"])), 1 << 21);
        assert_eq!(
            encode(bitmap(&keys(&["R4C12"]))),
            [0x50, 0, 0, 0x04, 0, 0, 0, 0, 0]
        );
        // the number bar: 1 is #1 (key 22), 2 is #2 (key 27), 0 is #A (key 35)
        assert_eq!(
            encode(bitmap(&keys(&["R2C2"]))),
            [0x50, 0, 0, 0x02, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            encode(bitmap(&keys(&["R2C3"]))),
            [0x50, 0, 0, 0, 0x10, 0, 0, 0, 0]
        );
        assert_eq!(
            encode(bitmap(&keys(&["R2C11"]))),
            [0x50, 0, 0, 0, 0, 0x10, 0, 0, 0]
        );
        // the join keys: X1 (key 38) and X2 (key 39), the two low bits of byte 5
        assert_eq!(
            encode(bitmap(&keys(&["R3C6"]))),
            [0x50, 0, 0, 0, 0, 0x02, 0, 0, 0]
        );
        assert_eq!(
            encode(bitmap(&keys(&["R4C6"]))),
            [0x50, 0, 0, 0, 0, 0x01, 0, 0, 0]
        );
        // thumbs A O | E U: keys 7, 8, 10, 11
        assert_eq!(
            bitmap(&keys(&["T1", "T2", "T3", "T4"])),
            (1 << 7) | (1 << 8) | (1 << 10) | (1 << 11)
        );
        assert_eq!(
            encode(bitmap(&keys(&["T1", "T2", "T3", "T4"]))),
            [0x50, 0x01, 0xB0, 0, 0, 0, 0, 0, 0]
        );
        // the last key, X26 (63), is the low bit of byte 8
        assert_eq!(encode(1 << 63), [0x50, 0, 0, 0, 0, 0, 0, 0, 0x01]);
        // nothing down, and keys that are not steno keys (Fn, Esc)
        assert_eq!(encode(bitmap(&keys(&[]))), [0x50, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(bitmap(&keys(&["R6C11", "R1C1"])), 0);
        assert_eq!(decode(&[0x51, 0, 0, 0, 0, 0, 0, 0, 0]), None);
        assert_eq!(decode(&[0x50, 0]), None);
    }

    #[test]
    fn decode_is_the_inverse_of_encode() {
        assert_eq!(
            decode(&[0x50, 0xE0, 0, 0, 0, 0, 0, 0, 0]),
            Some(named(&["S1-", "T-", "K-"]))
        );
        assert_eq!(
            decode(&[0x50, 0, 0x40, 0, 0, 0, 0, 0, 0]),
            Some(named(&["*1"]))
        );
        assert_eq!(
            decode(&[0x50, 0, 0, 0, 0, 0, 0, 0, 0x01]),
            Some(named(&["X26"]))
        );
        // every single key, all keys, none
        for k in 0..64 {
            assert_eq!(decode(&encode(1 << k)), Some(1 << k), "key {k}");
        }
        assert_eq!(
            encode(u64::MAX),
            [0x50, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]
        );
        assert_eq!(decode(&encode(u64::MAX)), Some(u64::MAX));
        assert_eq!(decode(&encode(0)), Some(0));
        // random bitmaps (xorshift64, fixed seed), each also against Plover's own reading
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        for _ in 0..10_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let r = encode(x);
            assert_eq!(decode(&r), Some(x));
            let want: Vec<&str> = (0..64)
                .filter(|k| x >> k & 1 == 1)
                .map(|k| BIT_NAMES[k])
                .collect();
            assert_eq!(plover_reads(&r), want);
        }
    }

    #[test]
    fn reports_read_as_plover_reads_them_and_match_qmks_bytes() {
        // Plover (plover_hid.py) reads S- T- K- from QMK's report for buttons 0, 1, 2: 50 E0 00 ..
        assert_eq!(qmk_writes(&[0, 1, 2]), [0x50, 0xE0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(plover_reads(&qmk_writes(&[0, 1, 2])), ["S1-", "T-", "K-"]);
        // every key of our map: our report is QMK's for the same button, and Plover reads the key's name
        for (id, name) in MAP {
            let k = key_index(id).unwrap();
            let b = usize::from(bit_of(k).unwrap());
            let mut s = [false; NUM_KEYS];
            s[k] = true;
            let r = encode(bitmap(&s));
            assert_eq!(r, qmk_writes(&[b]), "{id}");
            assert_eq!(plover_reads(&r), [*name], "{id}");
        }
        // a whole stroke with both hands, the star and the number bar: STKPWHR-AO*EU-FRPBLGTSDZ #
        let all: Vec<&str> = MAP.iter().map(|(id, _)| *id).collect();
        let r = encode(bitmap(&keys(&all)));
        let mut buttons: Vec<usize> = MAP.iter().map(|(_, n)| usize::from(bit_named(n))).collect();
        buttons.sort_unstable();
        assert_eq!(r, qmk_writes(&buttons));
        let mut names: Vec<&str> = MAP.iter().map(|(_, n)| *n).collect();
        names.sort_by_key(|n| bit_named(n));
        assert_eq!(plover_reads(&r), names);
    }

    #[test]
    fn mode_names_roundtrip() {
        for m in [Mode::Off, Mode::Mirror, Mode::Machine] {
            assert_eq!(Mode::parse(m.name()), Some(m));
            assert_eq!(Mode::from_u8(m as u8), Some(m));
        }
        assert_eq!(Mode::from_u8(3), None);
        assert_eq!(Mode::parse("on"), None);
        assert_eq!(Mode::default(), Mode::Off);
        assert!(!Mode::Off.reports() && Mode::Mirror.reports() && Mode::Machine.reports());
    }

    #[test]
    fn reports_only_on_change() {
        let mut r = Reporter::new();
        let none = keys(&[]);
        assert_eq!(r.step(true, &none), None, "nothing down, nothing sent");
        let a = keys(&["R4C2"]);
        assert_eq!(r.step(true, &a), Some(encode(1)));
        for _ in 0..100 {
            assert_eq!(r.step(true, &a), None, "same keys, no report");
        }
        let ab = keys(&["R4C2", "R3C3"]);
        assert_eq!(r.step(true, &ab), Some(encode(0b11)));
        assert_eq!(r.step(true, &a), Some(encode(1)));
        assert_eq!(r.step(true, &none), Some(encode(0)));
        assert_eq!(r.step(true, &none), None);
    }

    #[test]
    fn a_key_that_is_not_a_steno_key_changes_nothing() {
        let mut r = Reporter::new();
        assert_eq!(r.step(true, &keys(&["R6C11"])), None);
    }

    #[test]
    fn stopping_sends_one_zero_report() {
        let mut r = Reporter::new();
        let a = keys(&["R3C2", "T1"]);
        assert!(r.step(true, &a).is_some());
        // the mode went off (or the profile left steno) with the keys still down
        assert_eq!(r.step(false, &a), Some(encode(0)));
        assert_eq!(r.step(false, &a), None);
        assert_eq!(r.step(false, &keys(&[])), None);
        // never anything sent while stopped, when nothing was down
        assert_eq!(Reporter::new().step(false, &a), None);
    }

    #[test]
    fn a_key_held_when_reporting_starts_stays_out_until_up() {
        let mut r = Reporter::new();
        let held = keys(&["R4C2"]);
        assert_eq!(r.step(false, &held), None);
        // reporting starts with the key still down: nothing
        assert_eq!(r.step(true, &held), None);
        // another key goes down: only that one is reported
        let two = keys(&["R4C2", "R3C3"]);
        assert_eq!(r.step(true, &two), Some(encode(0b10)));
        // the first key comes up and goes down again: it counts now
        assert_eq!(r.step(true, &keys(&["R3C3"])), None);
        assert_eq!(r.step(true, &two), Some(encode(0b11)));
    }
}
