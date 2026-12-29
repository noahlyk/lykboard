//! Depth-aware stroke detection settings of one profile slot (`steno_hands::depthstroke` runs them).
//!
//! The steno slot normally uses fixed actuation / release points and a stroke ends when every key is up. With
//! `enabled` the steno keys are judged by the order of their arrivals and departures instead (see `docs/USAGE.md`,
//! "Depth strokes", and `firmware/docs/depth-strokes.md`). Off by default; a slot that never saw these settings (page
//! versions 2 and 3) loads with them off.
//!
//! There is no strictness, preset, window or policy setting, and there never will be one: how fast, how hard and how
//! deep somebody types enters only through measurement. What a slot holds:
//!
//! - `enabled`;
//! - `plover`: what the slot does with Plover HID (`plover::Mode`: off, mirror, machine; default off). It is not a
//!   depth-stroke setting, but it lives in the same per-slot block (parameter byte 1) and is edited with
//!   `calib stroke plover`;
//! - per key, `reach`: the depth (percent of travel) of the shallowest deliberate press of that key, measured from a
//!   capture (`calib stroke reach-from`); a manual value is a correction of a wrong measurement;
//!
//! - per pair of one finger's keys, `crack`: the crack assist level (`crate::crack`; default off). Like `plover` it is
//!   no depth-stroke setting: it works with the fixed thresholds, and lives in parameter bytes 2..13.
//!
//! Nothing else is configurable. Everything else the engine needs comes from the calibration (`refs`: rest and
//! held-down noise, spring speed) and from a few universal constants in the key's own units, fixed in the firmware
//! (`steno_hands::depthstroke::Tuning`).
//!
//! Depths are thousandths of travel after the dead zones (0 = rest, 1000 = bottom-out). The defaults below are
//! starting points, UNVERIFIED on hardware, flagged GUESS in the design note.

use crate::crack;
use crate::keytable::{KEY_IDS, NUM_KEYS};
pub use crate::plover::Mode as PloverMode;

/// Bytes of the parameters on the wire and in the page, before the per-key reach.
pub const PARAMS_LEN: usize = 16;
/// Bytes one slot's settings take in the flash page: parameters, then one reach byte per key.
pub const STROKE_LEN: usize = PARAMS_LEN + NUM_KEYS;

pub mod flag {
    pub const ENABLED: u8 = 1 << 0;
    pub const ALL: u8 = ENABLED;
}

/// Where the crack assist levels sit in the parameters.
const CRACK_AT: core::ops::Range<usize> = 2..2 + crack::PAIRS;

pub const MIN_REACH: u8 = 30;
pub const MAX_REACH: u8 = 100;

/// How deep a key is usually pressed (percent of the travel), from where it sits.
///
/// The home rows and the inner columns are floored, the outer columns, the top row and the stretches less so. Tunable
/// per key, or measured with `calib stroke reach-from`.
pub const fn reach_prior(id: &str) -> u8 {
    let b = id.as_bytes();
    if b.len() < 2 {
        return 100;
    }
    if b[0] == b'T' {
        return match b[1] {
            b'1' | b'4' => 92,
            _ => 100,
        };
    }
    if b[0] != b'R' || b.len() < 4 {
        return 100;
    }
    let row = b[1] - b'0';
    let mut col = 0u8;
    let mut i = 3;
    while i < b.len() {
        col = col * 10 + (b[i] - b'0');
        i += 1;
    }
    let outer = col <= 2 || col >= 12;
    match row {
        4 => {
            if outer {
                92
            } else {
                100
            }
        }
        3 => {
            if outer {
                88
            } else {
                96
            }
        }
        2 => {
            if outer {
                76
            } else {
                82
            }
        }
        _ => {
            if outer {
                70
            } else {
                78
            }
        }
    }
}

/// [`reach_prior`] of every key.
pub const fn default_reach() -> [u8; NUM_KEYS] {
    let mut r = [100u8; NUM_KEYS];
    let mut i = 0;
    while i < NUM_KEYS {
        r[i] = reach_prior(KEY_IDS[i]);
        i += 1;
    }
    r
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DepthStrokeCfg {
    /// Judge the steno keys by their arrivals and departures (off: today's fixed 90 / 85 % thresholds and "all keys up").
    pub enabled: bool,
    /// Per key: the depth (percent of travel) of the shallowest deliberate press of this key.
    pub reach: [u8; NUM_KEYS],
    /// Plover HID (`plover`): off, mirror or machine. Only the steno slot looks at it.
    pub plover: PloverMode,
    /// Crack assist level per pair (`crate::crack`), percent of the short key's actuation; 0 is off.
    pub crack: crack::Levels,
}

impl DepthStrokeCfg {
    pub const OFF: Self = Self::new();

    pub const fn new() -> Self {
        Self {
            enabled: false,
            reach: default_reach(),
            plover: PloverMode::Off,
            crack: crack::OFF,
        }
    }

    pub const fn validate(&self) -> Result<(), &'static str> {
        let mut i = 0;
        while i < NUM_KEYS {
            if self.reach[i] < MIN_REACH || self.reach[i] > MAX_REACH {
                return Err("reach must be 30..=100 percent");
            }
            i += 1;
        }
        let mut i = 0;
        while i < crack::PAIRS {
            if !crack::valid(self.crack[i]) {
                return Err("crack assist must be off or 30..=90 percent");
            }
            i += 1;
        }
        Ok(())
    }

    /// The parameters (without the reach), [`PARAMS_LEN`] bytes.
    pub fn encode_params(&self) -> [u8; PARAMS_LEN] {
        let mut b = [0u8; PARAMS_LEN];
        b[0] = u8::from(self.enabled);
        b[1] = self.plover as u8;
        b[CRACK_AT].copy_from_slice(&self.crack);
        b
    }

    /// Structural decode of the parameters on top of `self` (the reach stays), then `validate`.
    pub fn decode_params(&self, b: &[u8]) -> Option<Self> {
        let b = b.get(..PARAMS_LEN)?;
        if b[0] & !flag::ALL != 0 || b[CRACK_AT.end..].iter().any(|&x| x != 0) {
            return None;
        }
        let mut levels = crack::OFF;
        levels.copy_from_slice(&b[CRACK_AT]);
        let c = Self {
            enabled: b[0] & flag::ENABLED != 0,
            reach: self.reach,
            plover: PloverMode::from_u8(b[1])?,
            crack: levels,
        };
        c.validate().ok()?;
        Some(c)
    }

    /// The page block: parameters, then the reach of every key.
    pub fn encode(&self) -> [u8; STROKE_LEN] {
        let mut b = [0u8; STROKE_LEN];
        b[..PARAMS_LEN].copy_from_slice(&self.encode_params());
        b[PARAMS_LEN..].copy_from_slice(&self.reach);
        b
    }

    /// Structural decode, then `validate`.
    pub fn decode(b: &[u8]) -> Option<Self> {
        let b = b.get(..STROKE_LEN)?;
        let mut base = Self::OFF;
        base.reach.copy_from_slice(&b[PARAMS_LEN..]);
        base.decode_params(&b[..PARAMS_LEN])
    }

    /// A block of a version 6 page (before crack assist): parameter bytes 2.. must be 0.
    pub fn decode_v6(b: &[u8]) -> Option<Self> {
        if b.get(2..PARAMS_LEN)?.iter().any(|&x| x != 0) {
            return None;
        }
        Self::decode(b)
    }

    /// A block of a version 4 or 5 page (before Plover HID): parameter byte 1 must be 0 and the mode is off.
    pub fn decode_v5(b: &[u8]) -> Option<Self> {
        if *b.get(1)? != 0 {
            return None;
        }
        Self::decode_v6(b)
    }

    /// A version 3 page's block (it had a dial and a window): only its reach is kept, the feature is off and the
    /// dial fields are ignored.
    pub fn decode_v3(b: &[u8]) -> Option<Self> {
        let b = b.get(..STROKE_LEN)?;
        let mut c = Self::OFF;
        c.reach.copy_from_slice(&b[PARAMS_LEN..]);
        c.validate().ok()?;
        Some(c)
    }

    /// Key `k`'s reach in thousandths of travel.
    pub const fn reach_of(&self, k: usize) -> u16 {
        self.reach[k] as u16 * 10
    }
}

impl Default for DepthStrokeCfg {
    fn default() -> Self {
        Self::OFF
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_off_and_valid() {
        let c = DepthStrokeCfg::default();
        assert!(!c.enabled);
        assert_eq!(c.validate(), Ok(()));
    }

    #[test]
    fn reach_priors_follow_the_layout() {
        use crate::keytable::key_index;
        let r = default_reach();
        let at = |id: &str| r[key_index(id).unwrap()];
        assert_eq!(at("R4C5"), 100); // home row
        assert_eq!(at("R4C2"), 92); // outer column
        assert_eq!(at("R3C5"), 96);
        assert_eq!(at("R2C5"), 82); // number row
        assert_eq!(at("T2"), 100);
        assert_eq!(at("T1"), 92);
        assert!(r.iter().all(|&x| (MIN_REACH..=MAX_REACH).contains(&x)));
    }

    #[test]
    fn encode_decode_roundtrip() {
        let mut c = DepthStrokeCfg::OFF;
        c.enabled = true;
        c.reach[5] = 71;
        assert_eq!(DepthStrokeCfg::decode(&c.encode()), Some(c));
    }

    #[test]
    fn plover_mode_is_parameter_byte_one() {
        assert_eq!(DepthStrokeCfg::OFF.plover, PloverMode::Off);
        for m in [PloverMode::Off, PloverMode::Mirror, PloverMode::Machine] {
            let mut c = DepthStrokeCfg::OFF;
            c.plover = m;
            let b = c.encode();
            assert_eq!(b[1], m as u8);
            assert_eq!(b[0], 0, "the mode is not a depth-stroke flag");
            assert_eq!(DepthStrokeCfg::decode(&b), Some(c));
        }
        // a block written before Plover HID has byte 1 = 0 and loads with the mode off; a nonzero one is no such block
        let mut old = DepthStrokeCfg::OFF.encode();
        assert_eq!(DepthStrokeCfg::decode_v5(&old), Some(DepthStrokeCfg::OFF));
        old[1] = 1;
        assert_eq!(DepthStrokeCfg::decode_v5(&old), None);
    }

    #[test]
    fn crack_levels_are_parameter_bytes_two_to_twelve() {
        let mut c = DepthStrokeCfg::OFF;
        c.crack[0] = 60;
        c.crack[10] = 90;
        let b = c.encode();
        assert_eq!((b[2], b[12], b[13]), (60, 90, 0));
        assert_eq!(DepthStrokeCfg::decode(&b), Some(c));
        assert_eq!(
            DepthStrokeCfg::decode_v6(&b),
            None,
            "a version 6 page had none"
        );
        assert_eq!(
            DepthStrokeCfg::decode_v6(&DepthStrokeCfg::OFF.encode()),
            Some(DepthStrokeCfg::OFF)
        );
    }

    #[test]
    fn decode_refuses_bad_bytes() {
        let good = DepthStrokeCfg::OFF.encode();
        for (at, v) in [
            (0, 2u8),
            (1, 3),
            (2, 1),
            (2, 91),
            (13, 1),
            (3, 255),
            (4, 1),
            (15, 1),
            (PARAMS_LEN, 0),
            (PARAMS_LEN, 101),
        ] {
            let mut b = good;
            b[at] = v;
            assert_eq!(DepthStrokeCfg::decode(&b), None, "byte {at} = {v}");
        }
        assert_eq!(DepthStrokeCfg::decode(&good[..STROKE_LEN - 1]), None);
    }

    #[test]
    fn an_old_block_with_a_dial_loads_with_the_feature_off() {
        let mut old = [0u8; STROKE_LEN];
        old[0] = 1; // enabled, dial 50, window 20 ms ...
        old[1] = 50;
        old[2] = 20;
        old[8] = 0xC6;
        old[9] = 0x02;
        for (i, r) in default_reach().iter().enumerate() {
            old[PARAMS_LEN + i] = *r;
        }
        old[PARAMS_LEN + 5] = 71;
        let c = DepthStrokeCfg::decode_v3(&old).unwrap();
        assert!(!c.enabled);
        assert_eq!(c.reach[5], 71);
        assert_eq!(
            c,
            DepthStrokeCfg {
                reach: c.reach,
                ..DepthStrokeCfg::OFF
            }
        );
    }
}
