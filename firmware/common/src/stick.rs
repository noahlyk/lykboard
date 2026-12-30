//! SOCD for the analog stick: which way one axis of the left stick points while both of its keys are down, and how
//! far.
//!
//! In analog WASD mode A/D are the left stick's X and W/S its Y (`extras::WasdMap`). An axis used to be the
//! difference of its two depths (`Classic`): rolling from D to A goes through the middle, the stick sags towards 0
//! while both are held and only reaches full left once D is up. With stick SOCD the axis works like a pad's stick
//! under keyboard SOCD rules:
//!
//! - **direction**: the winner of the pair under the slot's rule (`StickSocd`);
//! - **magnitude**: the deeper of the two keys, `max(depth A, depth D)`. A switch while the other key is still down
//!   goes straight to the same deflection the other way: a fast switch with no centring dip.
//!
//! One key alone (the other at depth 0, after the dead zones) always drives the axis by its own depth, whatever the
//! rule; neither key: the axis is 0. The rules apply while both keys are past 0:
//!
//! | rule      | while both are down                                                                                |
//! |-----------|----------------------------------------------------------------------------------------------------|
//! | `last`    | the key that took the axis last (below)                                                            |
//! | `first`   | the key that had the axis keeps it while it is down (until rapid trigger lets it go)               |
//! | `neutral` | 0 while both are past their actuation (rapid trigger down); otherwise as `last`                    |
//! | `depth`   | the deeper key; the other takes over only when it is deeper by more than the band                 |
//! | `classic` | no SOCD: right - left, as before (the stick dips through 0 on a roll)                              |
//!
//! **Taking the axis** (`last`), checked every scan, "down" being the key's rapid trigger state (past actuation, and
//! not let go by its rapid trigger release since):
//!
//! 1. a key that is down always wins over one that is not. So a key that is only touched (past the dead zone, not
//!    past actuation) never takes the axis from a held key (brushing A while D is held does not flip the stick), and
//!    the **hand-back**: when the key that has the axis is let go by rapid trigger (lifted by its release distance,
//!    even if still deep) or goes back to 0, the other key has the axis at once if it is down;
//! 2. between two keys that are both down (or both only touched), the one without the axis takes it on
//!    - a **press**: its rapid trigger press edge. That is its first press past actuation, and also the rapid-trigger
//!      re-press of a key held down: lifted by its rapid trigger release distance (which hands the axis back), then
//!      pushed again;
//!    - a **cross**: its depth rises past the other key's by more than the band (it was not deeper by more than the
//!      band at the scan before, it is now, and it went deeper in this scan). Only the key that moves counts: the
//!      winner lifting above a still key is no cross.
//!
//! Both keys pressed in the same scan: the deeper one; both appearing at once from nothing: the deeper, ties to A (W).
//! `first` uses only rule 1: the key that has the axis keeps it while it is down. `neutral` follows `last` for which
//! way the axis points when it is not centred.
//!
//! The band is the slot's SOCD pair's hysteresis when the two keys are a pair, at least `STICK_BAND`, so two keys
//! held at nearly the same depth never flicker the stick from side to side.
//!
//! `Auto` (the default, and what a slot saved before stick SOCD has) takes the rule of the slot's SOCD pair on the
//! axis's two keys (`socd`: off or last -> `last`, first -> `first`, neutral -> `neutral`, depth -> `depth`) and
//! `last` when they are no pair.
//!
//! Cost: one `step` per axis per scan, only in analog mode (`Engine` runs it from a function of its own, out of the
//! ITCM): compares and two stores, no division.

use crate::settings::TRAVEL_FULL;
use crate::socd::{SocdMode, SocdPair};

/// The smallest band of the `depth` rule and of a cross (thousandths of travel): 3 %.
pub const STICK_BAND: u16 = 30;

/// The stick SOCD setting of a slot (`Extras::stick`, bits 4-6 of extras byte 0).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum StickSocd {
    /// The rule of the slot's SOCD pair on the axis's keys, `Last` when they are no pair.
    #[default]
    Auto = 0,
    Last = 1,
    First = 2,
    Neutral = 3,
    Depth = 4,
    /// No SOCD: the axis is the difference of the two depths.
    Classic = 5,
}

impl StickSocd {
    pub const ALL: [Self; 6] = [
        Self::Auto,
        Self::Last,
        Self::First,
        Self::Neutral,
        Self::Depth,
        Self::Classic,
    ];

    pub const fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::Auto,
            1 => Self::Last,
            2 => Self::First,
            3 => Self::Neutral,
            4 => Self::Depth,
            5 => Self::Classic,
            _ => return None,
        })
    }

    /// The host tool's name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Last => "last",
            Self::First => "first",
            Self::Neutral => "neutral",
            Self::Depth => "depth",
            Self::Classic => "classic",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|m| m.name().eq_ignore_ascii_case(s.trim()))
    }
}

/// One axis's rule as it runs: the mode (never `Auto`) and the band.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AxisRule {
    pub mode: StickSocd,
    pub band: u16,
}

impl AxisRule {
    /// The default: `last`, `STICK_BAND`.
    pub const LAST: Self = Self {
        mode: StickSocd::Last,
        band: STICK_BAND,
    };

    /// `setting` for the axis of keys `neg` and `pos` (key indices) in a slot with SOCD `pairs`.
    pub fn resolve(setting: StickSocd, neg: u8, pos: u8, pairs: &[SocdPair]) -> Self {
        let pair = pairs
            .iter()
            .find(|p| p.is_active() && p.contains(neg) && p.contains(pos));
        let band = pair.map_or(STICK_BAND, |p| p.hysteresis.max(STICK_BAND));
        let mode = match setting {
            StickSocd::Auto => match pair.map(|p| p.mode) {
                Some(SocdMode::FirstInputWins) => StickSocd::First,
                Some(SocdMode::Neutral) => StickSocd::Neutral,
                Some(SocdMode::DepthWins) => StickSocd::Depth,
                _ => StickSocd::Last,
            },
            m => m,
        };
        Self { mode, band }
    }
}

/// Running state of one axis. Index 0 is the negative key (A on X, W on Y), 1 the positive one (D, S).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AxisState {
    prev: [u16; 2],
    prev_down: [bool; 2],
    /// The key that has the axis (0 or 1), `NONE` while neither key is past 0.
    winner: u8,
}

const NONE: u8 = 2;

impl Default for AxisState {
    fn default() -> Self {
        Self::new()
    }
}

impl AxisState {
    pub const fn new() -> Self {
        Self {
            prev: [0; 2],
            prev_down: [false; 2],
            winner: NONE,
        }
    }

    /// One scan. `depth`: the scaled depths (0..=`TRAVEL_FULL`, dead zones removed) of the negative and the positive
    /// key; `down`: their rapid trigger state. Returns the axis in thousandths of travel, -1000 (all the way to the
    /// negative key) ..= 1000.
    pub fn step(&mut self, rule: AxisRule, depth: [u16; 2], down: [bool; 2]) -> i16 {
        let d = [depth[0].min(TRAVEL_FULL), depth[1].min(TRAVEL_FULL)];
        let rise = [down[0] && !self.prev_down[0], down[1] && !self.prev_down[1]];
        let prev = self.prev;
        self.prev = d;
        self.prev_down = down;
        if rule.mode == StickSocd::Classic {
            self.winner = NONE;
            return d[1] as i16 - d[0] as i16;
        }
        let band = rule.band;
        let w = match (d[0] > 0, d[1] > 0) {
            (false, false) => {
                self.winner = NONE;
                return 0;
            }
            (true, false) => 0,
            (false, true) => 1,
            (true, true) => {
                let deeper = usize::from(d[1] > d[0]);
                let w = self.winner as usize;
                if w == NONE as usize {
                    // both came in this scan
                    deeper
                } else {
                    let o = 1 - w;
                    // `o` rose past `w`: deeper by more than the band now, not at the scan before, and deeper than it was
                    let cross = u32::from(d[o]) > u32::from(d[w]) + u32::from(band)
                        && u32::from(prev[o]) <= u32::from(prev[w]) + u32::from(band)
                        && d[o] > prev[o];
                    if rule.mode == StickSocd::Depth {
                        if u32::from(d[o]) > u32::from(d[w]) + u32::from(band) {
                            o
                        } else {
                            w
                        }
                    } else if down[o] && !down[w] {
                        // a key past actuation always wins over one that is only touched (or was let go)
                        o
                    } else if down[w] && !down[o] || rule.mode == StickSocd::First {
                        w
                    } else if rise[o] && rise[w] {
                        // Last, Neutral: both pressed in this scan
                        if d[o] > d[w] { o } else { w }
                    } else if rise[o] || cross {
                        o
                    } else {
                        w
                    }
                }
            }
        };
        self.winner = w as u8;
        if rule.mode == StickSocd::Neutral && down[0] && down[1] {
            return 0;
        }
        let m = d[0].max(d[1]) as i16;
        if w == 0 { -m } else { m }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAST: AxisRule = AxisRule::LAST;

    #[test]
    fn names_round_trip() {
        for m in StickSocd::ALL {
            assert_eq!(StickSocd::from_name(m.name()), Some(m));
            assert_eq!(StickSocd::from_u8(m as u8), Some(m));
        }
        assert_eq!(StickSocd::from_u8(6), None);
        assert_eq!(StickSocd::from_name("sum"), None);
        assert_eq!(StickSocd::default(), StickSocd::Auto);
    }

    #[test]
    fn auto_follows_the_pair_on_the_axis_keys() {
        let pair = |a: u8, b: u8, mode: SocdMode, h: u16| SocdPair {
            key_a: a,
            key_b: b,
            mode,
            hysteresis: h,
        };
        assert_eq!(AxisRule::resolve(StickSocd::Auto, 1, 2, &[]), LAST);
        for (m, want) in [
            (SocdMode::Neutral, StickSocd::Neutral),
            (SocdMode::LastInputWins, StickSocd::Last),
            (SocdMode::FirstInputWins, StickSocd::First),
            (SocdMode::DepthWins, StickSocd::Depth),
        ] {
            // either order of the keys
            let r = AxisRule::resolve(StickSocd::Auto, 2, 1, &[pair(1, 2, m, 80)]);
            assert_eq!(
                r,
                AxisRule {
                    mode: want,
                    band: 80
                }
            );
        }
        // an off pair, or a pair on other keys, is no pair; a small hysteresis still gets the band
        assert_eq!(
            AxisRule::resolve(StickSocd::Auto, 1, 2, &[pair(1, 2, SocdMode::Off, 80)]),
            LAST
        );
        assert_eq!(
            AxisRule::resolve(StickSocd::Auto, 1, 2, &[pair(1, 3, SocdMode::Neutral, 0)]),
            LAST
        );
        assert_eq!(
            AxisRule::resolve(StickSocd::Auto, 1, 2, &[pair(1, 2, SocdMode::DepthWins, 5)]).band,
            STICK_BAND
        );
        // a set rule wins over the pair's
        assert_eq!(
            AxisRule::resolve(
                StickSocd::Classic,
                1,
                2,
                &[pair(1, 2, SocdMode::Neutral, 0)]
            )
            .mode,
            StickSocd::Classic
        );
    }

    /// Steps of (neg depth, pos depth, neg down, pos down).
    fn run(rule: AxisRule, steps: &[(u16, u16, bool, bool)]) -> Vec<i16> {
        let mut s = AxisState::new();
        steps
            .iter()
            .map(|&(a, b, da, db)| s.step(rule, [a, b], [da, db]))
            .collect()
    }

    #[test]
    fn one_key_alone_is_its_own_depth_in_every_rule() {
        for m in StickSocd::ALL {
            let r = AxisRule { mode: m, band: 30 };
            assert_eq!(
                run(
                    r,
                    &[
                        (0, 0, false, false),
                        (0, 400, false, true),
                        (0, 0, false, false),
                        (700, 0, true, false)
                    ]
                ),
                [0, 400, 0, -700],
                "{m:?}"
            );
        }
    }

    #[test]
    fn a_press_of_the_other_key_takes_the_axis_at_the_deeper_depth() {
        // D at the bottom, A comes down: from A's actuation the stick is all the way left
        let out = run(
            LAST,
            &[
                (0, 1000, false, true),
                (40, 1000, false, true),
                (150, 1000, true, true),
            ],
        );
        assert_eq!(
            out,
            [1000, 1000, -1000],
            "touched A does not steal, pressed A does"
        );
    }

    #[test]
    fn release_hands_back_instantly() {
        let out = run(
            LAST,
            &[
                (0, 600, false, true),
                (300, 600, true, true),
                (0, 600, false, true),
            ],
        );
        assert_eq!(out, [600, -600, 600]);
    }
}
