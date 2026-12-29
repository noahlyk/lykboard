//! The crack side of `stroke practice` (`practice`): how the two keys of one finger move when they are pressed on the
//! crack and alone, and the crack assist level of each pair (`steno_common::crack`) fitted to that with the same
//! margins as the thresholds. Counts and depths only.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::format_push_string
)]

use crate::practice::{
    Attempt, BRUSH_MARGIN, Frame, MIN_SAMPLES, Motion, PRESS_MARGIN, Rule, SEG, Verdict, errors_on,
    quantile, window,
};
use std::fmt::Write as _;
use steno_common::crack::{KEYS, Levels, MAX_PERCENT, NAMES, PAIRS};
use steno_common::keytable::key_index;
use steno_common::profile::KeyParams;
use steno_common::rt::Scaler;
use steno_hands::capture::StenoMap;

/// The level a short pair gets when nothing asks for a lower one, percent of the actuation.
pub const DEFAULT_PERCENT: u8 = 60;
/// The fit never goes below this (the firmware takes down to 30 % by hand).
const FIT_MIN_PERCENT: u8 = 40;
/// A key shallower than this (thousandths) while its partner is pressed did not come along: not a crack press.
const ALONG: u16 = 200;

/// What the drills showed of one pair. Depths after the dead zones, thousandths.
#[derive(Clone, Debug, Default)]
pub struct PairMotion {
    /// Presses meant as both keys: the deepest each key got.
    pub crack: Vec<[u16; 2]>,
    /// ... and how far apart they started down, when both moved.
    pub gap_ms: Vec<f64>,
    /// Of those, the presses where one key was pressed and the other stayed short of its actuation.
    pub short: Vec<u16>,
    /// Presses meant as one of the two alone: its depth, per key.
    pub alone: [Vec<u16>; 2],
    /// ... and how deep the other came along: what a level has to stay above.
    pub partner: Vec<u16>,
}

/// The two keys of a key pair, and whether the drill meant both, the first alone or the second alone.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Meant {
    Both,
    Alone(usize),
}

fn meant(a: &Attempt, bits: [u32; 2]) -> Option<Meant> {
    let touching: Vec<[bool; 2]> = a
        .meant
        .iter()
        .map(|s| [s & bits[0] != 0, s & bits[1] != 0])
        .filter(|t| t[0] || t[1])
        .collect();
    let first = *touching.first()?;
    if touching.iter().any(|&t| t != first) {
        return None;
    }
    Some(match first {
        [true, true] => Meant::Both,
        [true, false] => Meant::Alone(0),
        _ => Meant::Alone(1),
    })
}

/// Per pair, from the drills.
pub fn pair_motion(
    frames: &[Frame],
    attempts: &[Attempt],
    params: &[KeyParams],
) -> Vec<PairMotion> {
    let map = StenoMap::LYK;
    let mut out = vec![PairMotion::default(); PAIRS];
    for &(pair, a, b) in KEYS {
        let (Some(a), Some(b)) = (key_index(a), key_index(b)) else {
            continue;
        };
        let keys = [a, b];
        let sc = keys.map(|k| Scaler::new(&params[k].to_rt()));
        let act = keys.map(|k| params[k].actuation);
        for att in attempts {
            let Some(what) = meant(att, keys.map(|k| map.bits(k))) else {
                continue;
            };
            let w = window(frames, att);
            let mut i = 0;
            while i < w.len() {
                let deep = |i: usize| w[i].depth[a].max(w[i].depth[b]);
                if deep(i) < SEG {
                    i += 1;
                    continue;
                }
                let s = i;
                while i < w.len() && deep(i) >= SEG / 2 {
                    i += 1;
                }
                let press = &w[s..i];
                let peak: [u16; 2] = core::array::from_fn(|n| {
                    press
                        .iter()
                        .map(|f| sc[n].apply(f.depth[keys[n]]))
                        .max()
                        .unwrap_or(0)
                });
                let m = &mut out[pair];
                match what {
                    Meant::Both => {
                        let pressed = [peak[0] >= act[0], peak[1] >= act[1]];
                        if !(pressed[0] || pressed[1]) {
                            continue;
                        }
                        m.crack.push(peak);
                        let down = keys.map(|k| press.iter().find(|f| f.depth[k] >= SEG));
                        if let [Some(x), Some(y)] = down {
                            m.gap_ms.push(x.t.abs_diff(y.t) as f64 / 1000.0);
                        }
                        for n in 0..2 {
                            if !pressed[n] {
                                m.short.push(peak[n]);
                            }
                        }
                    }
                    Meant::Alone(n) => {
                        if peak[n] >= act[n] {
                            m.alone[n].push(peak[n]);
                            m.partner.push(peak[1 - n]);
                        }
                    }
                }
            }
        }
    }
    out
}

/// The levels the recording says to run, and why, per pair that had something to say.
#[derive(Clone, Debug)]
pub struct CrackFit {
    pub levels: Levels,
    pub verdicts: Vec<(usize, Verdict)>,
}

/// The actuation a pair's level is a share of: the lower of its keys'.
fn pair_actuation(pair: usize, params: &[KeyParams]) -> u16 {
    KEYS.iter()
        .filter(|k| k.0 == pair)
        .flat_map(|k| [k.1, k.2])
        .filter_map(key_index)
        .map(|k| params[k].actuation)
        .min()
        .unwrap_or(0)
}

/// The deepest brushes of the pair's keys from other keys' presses (99th percentile of those short of `act`: a
/// deeper one is a press with or without assist).
fn key_brush(pair: usize, m: &Motion, act: u16) -> u16 {
    KEYS.iter()
        .filter(|k| k.0 == pair)
        .flat_map(|k| [k.1, k.2])
        .filter_map(key_index)
        .filter_map(|k| quantile(&below(&m.keys[k].brush, act), 0.99))
        .max()
        .unwrap_or(0)
}

/// The depths a level can matter to: a key at its actuation or deeper counts anyway.
fn below(v: &[u16], act: u16) -> Vec<u16> {
    v.iter().copied().filter(|&d| d < act).collect()
}

/// The level for a short pair: `DEFAULT_PERCENT` of the actuation, lower if the short presses ask for it, never
/// below what came along when it was not meant (partner alone, neighbours), plus the brush margin.
fn pair_level(pm: &PairMotion, brush: u16, act: u16) -> Result<(u8, String), String> {
    let along: Vec<u16> = pm.short.iter().copied().filter(|&d| d >= ALONG).collect();
    let partner = quantile(&below(&pm.partner, act), 0.99).unwrap_or(0);
    let floor = (partner.max(brush) + BRUSH_MARGIN)
        .max((u32::from(act) * u32::from(FIT_MIN_PERCENT) / 100) as u16);
    let p5 = quantile(&along, 0.05).unwrap_or(0);
    let want = (u32::from(act) * u32::from(DEFAULT_PERCENT) / 100) as u16;
    let target = want.min(p5.saturating_sub(PRESS_MARGIN)).max(floor);
    // rounded down, unless that goes below the floor
    let act32 = u32::from(act).max(1);
    let percent = (u32::from(target) * 100 / act32).max((u32::from(floor) * 100).div_ceil(act32));
    if percent > u32::from(MAX_PERCENT) {
        return Err(format!(
            "it comes along to {} when not meant: no level below the actuation {act} separates that",
            partner.max(brush)
        ));
    }
    Ok((
        percent as u8,
        format!(
            "{} of {} crack presses left a key short (lowest 5th pct {p5}), not meant it comes to {} at most (99th pct)",
            pm.short.len(),
            pm.crack.len(),
            partner.max(brush)
        ),
    ))
}

/// Fits every pair's level on top of `current`, each checked by replaying the recording with and without it.
pub fn fit_crack(
    frames: &[Frame],
    attempts: &[Attempt],
    params: &[KeyParams],
    current: &Levels,
    motion: &Motion,
) -> CrackFit {
    let pairs = pair_motion(frames, attempts, params);
    let mut levels = *current;
    let mut verdicts = Vec::new();
    for (pair, pm) in pairs.iter().enumerate() {
        let have = current[pair];
        if pm.crack.len() < MIN_SAMPLES {
            if !pm.crack.is_empty() {
                verdicts.push((
                    pair,
                    Verdict::Kept(format!(
                        "{} crack presses, {MIN_SAMPLES} needed",
                        pm.crack.len()
                    )),
                ));
            }
            continue;
        }
        if pm.short.iter().all(|&d| d < ALONG) && have == 0 {
            verdicts.push((
                pair,
                Verdict::Kept(format!(
                    "no key stopped short beside its partner on {} crack presses: nothing to assist",
                    pm.crack.len()
                )),
            ));
            continue;
        }
        let with = |p: u8, levels: &Levels| {
            let mut l = *levels;
            l[pair] = p;
            errors_on(Rule::Assist(params, &l), frames, attempts)
        };
        let off = with(0, &levels);
        let act = pair_actuation(pair, params);
        match pair_level(pm, key_brush(pair, motion, act), act) {
            Err(why) => {
                levels[pair] = 0;
                verdicts.push((pair, Verdict::Unsafe(why)));
            }
            Ok((percent, why)) => {
                let on = with(percent, &levels);
                let text =
                    format!("{have} -> {percent} %: {why}; errors {off} without -> {on} with");
                // on only when it helps; one already on stays unless it does harm
                if on < off || (have != 0 && on <= off) {
                    levels[pair] = percent;
                    verdicts.push((
                        pair,
                        if percent == have {
                            Verdict::Kept(format!("already right ({why})"))
                        } else {
                            Verdict::Changed(text)
                        },
                    ));
                } else {
                    levels[pair] = 0;
                    verdicts.push((pair, Verdict::Reverted(text)));
                }
            }
        }
    }
    CrackFit { levels, verdicts }
}

/// The pairs as the drills showed them, a line each.
pub fn crack_text(pairs: &[PairMotion]) -> String {
    let q = |v: &[u16], p| quantile(v, p).map_or_else(|| "-".into(), |x: u16| x.to_string());
    let mut s = String::from(
        "  pair  crack  each key 5th/50th pct     one short  apart ms 50th/95th  alone 50th     not meant 99th\n",
    );
    let mut any = false;
    for (i, p) in pairs.iter().enumerate() {
        if p.crack.is_empty() && p.partner.is_empty() {
            continue;
        }
        any = true;
        let side = |n: usize| -> Vec<u16> { p.crack.iter().map(|c| c[n]).collect() };
        let (a, b) = (side(0), side(1));
        let gap = |x| quantile(&p.gap_ms, x).map_or_else(|| "-".into(), |v| format!("{v:.0}"));
        let _ = writeln!(
            s,
            "  {:<4} {:>6}  {:>4}/{:<4} + {:>4}/{:<4}  {:>9}  {:>7}/{:<7}     {:>4} / {:<4}    {:>5}",
            NAMES[i],
            p.crack.len(),
            q(&a, 0.05),
            q(&a, 0.5),
            q(&b, 0.05),
            q(&b, 0.5),
            p.short.len(),
            gap(0.5),
            gap(0.95),
            q(&p.alone[0], 0.5),
            q(&p.alone[1], 0.5),
            q(&p.partner, 0.99),
        );
    }
    if !any {
        s.push_str("  (no pair of one finger in these prompts)\n");
    }
    s
}

/// `TK: 60, PW: 0, ...`, every pair.
pub fn levels_list(levels: &Levels) -> String {
    NAMES
        .iter()
        .zip(levels)
        .map(|(n, l)| format!("{n}: {l}"))
        .collect::<Vec<_>>()
        .join(", ")
}
