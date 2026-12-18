//! Depth-aware stroke detection settings of one profile slot (`steno_hands::depthstroke` runs them).
//!
//! The steno slot normally uses fixed actuation / release points and a stroke ends when every key is up. With
//! `enabled` the steno keys are judged by an *evidence* model instead (see `docs/USAGE.md`, "Depth strokes", and
//! `firmware/docs/depth-strokes.md`): how deep a key got compared with how deep *that key* can reasonably be pressed
//! (its *reach*), how fast it came down, and how long it stayed. Off by default; a slot that never saw these settings
//! (page version 2) loads with them off.
//!
//! Depths are thousandths of travel after the dead zones (0 = rest, 1000 = bottom-out), speeds thousandths of travel
//! per millisecond (100 = the whole travel in 10 ms). Every default is a starting point, UNVERIFIED on hardware.
//!
//! One dial, 0 (fast: accepts light and quick presses, ends strokes soonest) to 100 (strict), sets the whole curve;
//! presets are three dial positions. Any single parameter can be overridden afterwards (the dial then reads
//! [`DIAL_CUSTOM`]).

use crate::keytable::{KEY_IDS, NUM_KEYS};

/// Bytes of the parameters on the wire and in the page, before the per-key reach.
pub const PARAMS_LEN: usize = 16;
/// Bytes one slot's settings take in the flash page: parameters, then one reach byte per key.
pub const STROKE_LEN: usize = PARAMS_LEN + NUM_KEYS;

pub mod flag {
    pub const ENABLED: u8 = 1 << 0;
    /// Learn each key's reach and the chord spread while running (RAM only, slow, bounded, off by default).
    pub const ADAPT: u8 = 1 << 1;
    pub const ALL: u8 = ENABLED | ADAPT;
}

/// Dial positions of the presets.
pub const DIAL_FAST: u8 = 20;
pub const DIAL_BALANCED: u8 = 50;
pub const DIAL_STRICT: u8 = 80;
pub const DIAL_MAX: u8 = 100;
/// A parameter was overridden after the dial was set.
pub const DIAL_CUSTOM: u8 = 255;

pub const MIN_GRACE_MS: u8 = 2;
pub const MAX_GRACE_MS: u8 = 60;
pub const MIN_BRUSH_DEPTH: u16 = 50;
pub const MAX_BRUSH_DEPTH: u16 = 600;
pub const MIN_REACH: u8 = 30;
pub const MAX_REACH: u8 = 100;

/// What a key that lands while others of the stroke are held, not rising and past the window, means.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Ambiguous {
    /// By the grouping window: inside it the key joins the stroke, after it a new stroke starts.
    #[default]
    Window = 0,
    /// It joins the stroke in progress (unless keys of it are rising: then it starts the next one).
    JoinOld = 1,
    /// It always starts a new stroke (the held keys are committed without it).
    JoinNew = 2,
}

impl Ambiguous {
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Window),
            1 => Some(Self::JoinOld),
            2 => Some(Self::JoinNew),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Window => "window",
            Self::JoinOld => "old",
            Self::JoinNew => "new",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "window" => Some(Self::Window),
            "old" => Some(Self::JoinOld),
            "new" => Some(Self::JoinNew),
            _ => None,
        }
    }
}

/// The curve parameters one dial position stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Curve {
    pub grace_ms: u8,
    pub commit_velocity: u8,
    pub fall_margin: u8,
    pub line_base: u16,
    pub line_slope: u8,
    pub line_floor: u16,
    pub v_gain: u8,
}

impl Curve {
    /// The curve of dial position `dial` (0..=100; more is stricter), linear between the ends:
    ///
    /// | | dial 0 | dial 100 |
    /// |---|---|---|
    /// | acceptance line (of the key's reach) | 56 % | 86 % |
    /// | line lowered per extra key in the chord | 3.0 % | 1.0 % |
    /// | lowest the line gets | 38 % | 58 % |
    /// | grouping window | 14 ms | 26 ms |
    /// | fall speed that ends a key | 8 | 18 per ms |
    /// | fall below the peak first | 2.0 % | 4.0 % |
    /// | depth a fast press buys, per unit of speed | 6 | 2 |
    pub const fn from_dial(dial: u8) -> Self {
        let s = if dial > DIAL_MAX { DIAL_MAX } else { dial } as u16;
        Self {
            grace_ms: (14 + s * 12 / 100) as u8,
            commit_velocity: (8 + s * 10 / 100) as u8,
            fall_margin: (20 + s * 20 / 100) as u8,
            line_base: 560 + s * 3,
            line_slope: (30 - s * 20 / 100) as u8,
            line_floor: 380 + s * 2,
            v_gain: (6 - s * 4 / 100) as u8,
        }
    }
}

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
    /// Judge the steno keys by evidence (off: today's fixed 90 / 85 % thresholds and "all keys up").
    pub enabled: bool,
    /// Learn each key's reach (never beyond a fifth below the profile's) and the chord spread while running.
    pub adapt: bool,
    /// The dial this curve came from, or [`DIAL_CUSTOM`].
    pub dial: u8,
    /// Grouping window in ms: keys that land within it of the first firm press are one stroke (with `adapt` it only
    /// ever gets shorter than this).
    pub grace_ms: u8,
    /// Below this fraction of its reach (thousandths) a key is only touched: no evidence is collected.
    pub brush_depth: u16,
    /// A key falling at least this fast (thousandths of travel per ms) is let go.
    pub commit_velocity: u8,
    /// A key counts as falling only after it has come this far below its peak (thousandths of travel).
    pub fall_margin: u8,
    /// A key landing while others are held and not rising, after the window: see [`Ambiguous`].
    pub ambiguous: Ambiguous,
    /// Evidence (thousandths) a key needs to be in a stroke on its own: 700 = 70 % of its reach (or less, with speed).
    pub line_base: u16,
    /// The line drops this much (thousandths) for every key already in the stroke, for a key that lands inside the
    /// window of a firm key...
    pub line_slope: u8,
    /// ...down to this.
    pub line_floor: u16,
    /// Evidence a press gains per unit of its speed (relative to the key's reach).
    pub v_gain: u8,
    /// Per key: the depth (percent of travel) a normal press of this key reaches.
    pub reach: [u8; NUM_KEYS],
}

impl DepthStrokeCfg {
    pub const OFF: Self = Self::with_dial(DIAL_BALANCED);

    pub const fn new() -> Self {
        Self::OFF
    }

    /// Everything from the dial, reach from the layout, off.
    pub const fn with_dial(dial: u8) -> Self {
        let c = Curve::from_dial(dial);
        Self {
            enabled: false,
            adapt: false,
            dial,
            grace_ms: c.grace_ms,
            brush_depth: 300,
            commit_velocity: c.commit_velocity,
            fall_margin: c.fall_margin,
            ambiguous: Ambiguous::Window,
            line_base: c.line_base,
            line_slope: c.line_slope,
            line_floor: c.line_floor,
            v_gain: c.v_gain,
            reach: default_reach(),
        }
    }

    /// Sets the curve to dial position `dial`; reach, `enabled`, `adapt` and the policy stay.
    pub const fn set_dial(&mut self, dial: u8) {
        let c = Curve::from_dial(dial);
        self.dial = dial;
        self.grace_ms = c.grace_ms;
        self.commit_velocity = c.commit_velocity;
        self.fall_margin = c.fall_margin;
        self.line_base = c.line_base;
        self.line_slope = c.line_slope;
        self.line_floor = c.line_floor;
        self.v_gain = c.v_gain;
    }

    pub const fn validate(&self) -> Result<(), &'static str> {
        if self.dial > DIAL_MAX && self.dial != DIAL_CUSTOM {
            return Err("dial must be 0..=100");
        }
        if self.grace_ms < MIN_GRACE_MS || self.grace_ms > MAX_GRACE_MS {
            return Err("grace window must be 2..=60 ms");
        }
        if self.brush_depth < MIN_BRUSH_DEPTH || self.brush_depth > MAX_BRUSH_DEPTH {
            return Err("brush depth must be 50..=600");
        }
        if self.commit_velocity == 0 {
            return Err("commit velocity must be at least 1");
        }
        if self.fall_margin == 0 {
            return Err("fall margin must be at least 1");
        }
        if self.line_floor < 200 || self.line_floor > self.line_base || self.line_base > 1000 {
            return Err("acceptance line: 200 <= floor <= base <= 1000");
        }
        if self.v_gain > 20 {
            return Err("speed gain must be 0..=20");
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
        let (d, b, f) = (
            self.brush_depth.to_le_bytes(),
            self.line_base.to_le_bytes(),
            self.line_floor.to_le_bytes(),
        );
        [
            u8::from(self.enabled) | (u8::from(self.adapt) << 1),
            self.dial,
            self.grace_ms,
            self.ambiguous as u8,
            d[0],
            d[1],
            self.commit_velocity,
            self.fall_margin,
            b[0],
            b[1],
            self.line_slope,
            f[0],
            f[1],
            self.v_gain,
            0,
            0,
        ]
    }

    /// Structural decode of the parameters on top of `self` (the reach stays), then `validate`.
    pub fn decode_params(&self, b: &[u8]) -> Option<Self> {
        let b = b.get(..PARAMS_LEN)?;
        if b[0] & !flag::ALL != 0 || b[14] != 0 || b[15] != 0 {
            return None;
        }
        let c = Self {
            enabled: b[0] & flag::ENABLED != 0,
            adapt: b[0] & flag::ADAPT != 0,
            dial: b[1],
            grace_ms: b[2],
            ambiguous: Ambiguous::from_u8(b[3])?,
            brush_depth: u16::from_le_bytes([b[4], b[5]]),
            commit_velocity: b[6],
            fall_margin: b[7],
            line_base: u16::from_le_bytes([b[8], b[9]]),
            line_slope: b[10],
            line_floor: u16::from_le_bytes([b[11], b[12]]),
            v_gain: b[13],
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
        let c = base.decode_params(&b[..PARAMS_LEN])?;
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
    fn defaults_are_off_balanced_and_valid() {
        let c = DepthStrokeCfg::default();
        assert!(!c.enabled && !c.adapt);
        assert_eq!(c.dial, DIAL_BALANCED);
        assert_eq!(c.validate(), Ok(()));
        assert_eq!(c.line_base, 710);
        assert_eq!(c.grace_ms, 20);
    }

    #[test]
    fn every_dial_position_is_valid_and_monotone() {
        let mut last = Curve::from_dial(0);
        for d in 0..=DIAL_MAX {
            let mut c = DepthStrokeCfg::OFF;
            c.set_dial(d);
            assert_eq!(c.validate(), Ok(()), "dial {d}");
            let cur = Curve::from_dial(d);
            assert!(cur.line_base >= last.line_base);
            assert!(cur.grace_ms >= last.grace_ms);
            assert!(cur.line_slope <= last.line_slope);
            assert!(cur.v_gain <= last.v_gain);
            last = cur;
        }
        assert_eq!(Curve::from_dial(200), Curve::from_dial(100));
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
        c.adapt = true;
        c.set_dial(DIAL_STRICT);
        c.grace_ms = 33;
        c.dial = DIAL_CUSTOM;
        c.brush_depth = 411;
        c.ambiguous = Ambiguous::JoinOld;
        c.reach[5] = 71;
        assert_eq!(DepthStrokeCfg::decode(&c.encode()), Some(c));
    }

    #[test]
    fn decode_refuses_bad_bytes() {
        let good = DepthStrokeCfg::OFF.encode();
        for (at, v) in [
            (0, 4u8),
            (1, 101),
            (2, 0),
            (2, 61),
            (3, 3),
            (6, 0),
            (7, 0),
            (13, 21),
            (14, 1),
            (PARAMS_LEN, 0),
            (PARAMS_LEN, 101),
        ] {
            let mut b = good;
            b[at] = v;
            assert_eq!(DepthStrokeCfg::decode(&b), None, "byte {at} = {v}");
        }
        assert_eq!(DepthStrokeCfg::decode(&good[..STROKE_LEN - 1]), None);
        // floor above base
        let mut c = DepthStrokeCfg::OFF;
        c.line_floor = c.line_base + 1;
        assert!(c.validate().is_err());
    }
}
