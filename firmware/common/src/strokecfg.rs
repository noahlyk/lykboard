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
//! - per key, `reach`: the depth (percent of travel) of the shallowest deliberate press of that key, measured from a
//!   capture (`calib stroke reach-from`); a manual value is a correction of a wrong measurement;
//! - two numbers measured from the same capture: `stop` (how long a deliberate press takes to stop, the distance it
//!   still travels after its fastest moment divided by that speed: tenths of a millisecond) and `settle` (how far a key
//!   relaxes from its deepest point onto its plateau, thousandths of its reach).
//!
//! Everything else the engine needs comes from the calibration (`refs`): rest and held-down noise, spring speed.
//!
//! Depths are thousandths of travel after the dead zones (0 = rest, 1000 = bottom-out). The defaults below are
//! starting points, UNVERIFIED on hardware, flagged GUESS in the design note.

use crate::keytable::{KEY_IDS, NUM_KEYS};

/// Bytes of the parameters on the wire and in the page, before the per-key reach.
pub const PARAMS_LEN: usize = 16;
/// Bytes one slot's settings take in the flash page: parameters, then one reach byte per key.
pub const STROKE_LEN: usize = PARAMS_LEN + NUM_KEYS;

pub mod flag {
    pub const ENABLED: u8 = 1 << 0;
    pub const ALL: u8 = ENABLED;
}

pub const MIN_REACH: u8 = 30;
pub const MAX_REACH: u8 = 100;
/// How long a deliberate press takes to stop, tenths of a millisecond, when none was measured. GUESS: a finger
/// decelerates over a few milliseconds.
pub const DEFAULT_STOP: u8 = 20;
pub const MIN_STOP: u8 = 1;
pub const MAX_STOP: u8 = 100;
/// How far a key relaxes after its deepest point, thousandths of its reach, when none was measured. GUESS.
pub const DEFAULT_SETTLE: u16 = 60;
pub const MAX_SETTLE: u16 = 400;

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
    /// How long a deliberate press takes to stop: tenths of a millisecond.
    pub stop: u8,
    /// How far a key relaxes from its deepest point onto the plateau it is held at, thousandths of its reach.
    pub settle: u16,
    /// Per key: the depth (percent of travel) of the shallowest deliberate press of this key.
    pub reach: [u8; NUM_KEYS],
}

impl DepthStrokeCfg {
    pub const OFF: Self = Self::new();

    pub const fn new() -> Self {
        Self {
            enabled: false,
            stop: DEFAULT_STOP,
            settle: DEFAULT_SETTLE,
            reach: default_reach(),
        }
    }

    pub const fn validate(&self) -> Result<(), &'static str> {
        if self.stop < MIN_STOP || self.stop > MAX_STOP {
            return Err("stop time must be 1..=100 tenths of a millisecond");
        }
        if self.settle > MAX_SETTLE {
            return Err("settle must be 0..=400 thousandths of the reach");
        }
        let mut i = 0;
        while i < NUM_KEYS {
            if self.reach[i] < MIN_REACH || self.reach[i] > MAX_REACH {
                return Err("reach must be 30..=100 percent");
            }
            i += 1;
        }
        Ok(())
    }

    /// The parameters (without the reach), [`PARAMS_LEN`] bytes.
    pub fn encode_params(&self) -> [u8; PARAMS_LEN] {
        let s = self.settle.to_le_bytes();
        let mut b = [0u8; PARAMS_LEN];
        b[0] = u8::from(self.enabled);
        b[1] = self.stop;
        b[2] = s[0];
        b[3] = s[1];
        b
    }

    /// Structural decode of the parameters on top of `self` (the reach stays), then `validate`.
    pub fn decode_params(&self, b: &[u8]) -> Option<Self> {
        let b = b.get(..PARAMS_LEN)?;
        if b[0] & !flag::ALL != 0 || b[4..].iter().any(|&x| x != 0) {
            return None;
        }
        let c = Self {
            enabled: b[0] & flag::ENABLED != 0,
            stop: b[1],
            settle: u16::from_le_bytes([b[2], b[3]]),
            reach: self.reach,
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
        assert_eq!(c.stop, DEFAULT_STOP);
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
        c.stop = 22;
        c.settle = 91;
        c.reach[5] = 71;
        assert_eq!(DepthStrokeCfg::decode(&c.encode()), Some(c));
    }

    #[test]
    fn decode_refuses_bad_bytes() {
        let good = DepthStrokeCfg::OFF.encode();
        for (at, v) in [
            (0, 2u8),
            (1, 0),
            (1, 101),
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
        assert_eq!((c.stop, c.settle), (DEFAULT_STOP, DEFAULT_SETTLE));
    }
}
