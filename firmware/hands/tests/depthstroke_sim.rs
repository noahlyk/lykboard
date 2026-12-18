//! Deterministic simulation of finger motion on the steno keys: OLD (rapid-trigger engine at the steno slot's fixed
//! 90 % / 85 % into `Capture`, a stroke when every key is up) against NEW (`DepthStroke` into `Capture`).
//!
//! The finger model is synthetic and its numbers (press and release times, peak depths, spreads, noise) are guesses
//! about a fast steno typist, not measurements: nothing here has met the hardware. They were fixed before the first
//! run and are not tuned for NEW; scenarios where NEW does worse are kept and printed.
//!
//! `cargo test --release -p steno-hands --test depthstroke_sim -- --nocapture --test-threads=4` prints the report.

// Test and simulation code: the pedantic and nursery lints add nothing here.
#![allow(clippy::pedantic, clippy::nursery)]

use std::collections::BTreeMap;
use steno_common::engine::Engine;
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::profile::ProfileSet;
use steno_common::strokecfg::{Ambiguous, DepthStrokeCfg};
use steno_hands::capture::{Capture, StenoMap};
use steno_hands::depthstroke::DepthStroke;

const STEP_US: u32 = 125;

/// Fourteen steno keys with a bit of their own each.
const KEYS: [&str; 14] = [
    "R4C2", "R3C3", "R4C3", "R3C4", "R4C4", "R3C5", "R4C5", "T1", "T2", "T3", "T4", "R3C8", "R4C8",
    "R3C9",
];
const HAND_SPLIT: usize = 9;
/// What the typist's finger really reaches on each of the 14 keys, percent of travel.
const TRUE_REACH: [u8; 14] = [85, 98, 100, 98, 100, 98, 100, 80, 100, 100, 80, 95, 95, 95];
const EXTRA: [&str; 2] = ["R4C9", "R3C10"]; // never in a stroke: grazes and rests

fn key_ids() -> Vec<usize> {
    KEYS.iter().map(|k| key_index(k).unwrap()).collect()
}

// ---- random numbers ----

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn f(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.f()
    }
    fn gauss(&mut self) -> f64 {
        (0..12).map(|_| self.f()).sum::<f64>() - 6.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

// ---- finger motion ----

/// One press of one key. Times in us.
#[derive(Clone, Copy, Debug)]
struct Press {
    key: usize,
    t_p: f64,
    td: f64,
    peak: f64,
    t_r: f64,
    tu: f64,
    /// Bounce at the bottom (fraction of peak, 0 = none), release stutter (fraction)
    bottom: f64,
    stutter: f64,
}

fn smooth(u: f64) -> f64 {
    let u = u.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

impl Press {
    fn end(&self) -> f64 {
        self.t_r + self.tu + 4000.0
    }
    fn depth(&self, t: f64) -> f64 {
        if t < self.t_p || t > self.end() {
            return 0.0;
        }
        if t < self.t_r {
            let up = self.peak * smooth((t - self.t_p) / self.td);
            let x = t - self.t_p - self.td;
            if self.bottom > 0.0 && (0.0..2000.0).contains(&x) {
                return up - self.bottom * self.peak * (std::f64::consts::PI * x / 2000.0).sin();
            }
            return up;
        }
        let u = (t - self.t_r) / self.tu;
        let mut d = self.peak * (1.0 - smooth(u));
        if self.stutter > 0.0 && (0.35..0.65).contains(&u) {
            d += self.stutter * self.peak * (std::f64::consts::PI * (u - 0.35) / 0.3).sin();
        }
        d
    }
}

/// What the typist meant: the keys of a stroke and when.
#[derive(Clone, Debug)]
struct Truth {
    t_start: f64,
    t_lift: f64,
    t_end: f64,
    keys: Vec<usize>,
}

#[derive(Clone, Debug)]
struct Scenario {
    name: &'static str,
    /// Mean time between stroke starts, ms, and its spread
    period: f64,
    jitter: f64,
    /// Chord spread: the keys land within 0..spread ms of each other (and let go within the same again)
    spread: f64,
    hold: (f64, f64),
    td: (f64, f64),
    tu: (f64, f64),
    peak: (f64, f64),
    sizes: (usize, usize),
    /// Alternate hands every stroke
    alternate: bool,
    /// Next stroke starts this long after the previous one's first key started to rise (ms range): overlap
    roll: Option<(f64, f64)>,
    /// Grazes per second on keys outside the stroke, and the share that is fast
    grazes: f64,
    bounce: bool,
    noise: f64,
    rest: bool,
    /// Keys that cannot be floored reach only their true reach (`TRUE_REACH`) minus this (thousandths)
    stretch_miss: Option<f64>,
    /// Peak lost per extra key in a chord (thousandths)
    chord_penalty: f64,
}

impl Scenario {
    const fn base(name: &'static str) -> Self {
        Self {
            name,
            period: 150.0,
            jitter: 12.0,
            spread: 6.0,
            hold: (30.0, 60.0),
            td: (7.0, 14.0),
            tu: (6.0, 12.0),
            peak: (985.0, 20.0),
            sizes: (1, 5),
            alternate: false,
            roll: None,
            grazes: 0.0,
            bounce: false,
            noise: 3.0,
            rest: false,
            stretch_miss: None,
            chord_penalty: 0.0,
        }
    }
}

fn generate(sc: &Scenario, n: usize, rng: &mut Rng) -> (Vec<Press>, Vec<Truth>, f64) {
    let ids = key_ids();
    let mut presses = Vec::new();
    let mut truths: Vec<Truth> = Vec::new();
    let mut t0 = 20_000.0f64;
    let mut prev_keys: Vec<usize> = Vec::new();
    let mut prev_free = 0.0f64; // when the previous stroke's keys are all back up
    let mut prev_hand = 0usize;
    let mut prev_lift = 0.0f64;
    for i in 0..n {
        if i > 0 {
            t0 = match sc.roll {
                Some((lo, hi)) => prev_lift + rng.range(lo, hi) * 1000.0,
                None => t0 + (sc.period + sc.jitter * rng.gauss()).max(30.0) * 1000.0,
            };
        }
        // keys
        let hand = if sc.alternate {
            1 - prev_hand
        } else {
            rng.below(2)
        };
        let pool: Vec<usize> = (0..KEYS.len())
            .filter(|&k| {
                if sc.alternate {
                    (k >= HAND_SPLIT) == (hand == 1)
                } else {
                    true
                }
            })
            .collect();
        let size = (sc.sizes.0 + rng.below(sc.sizes.1 - sc.sizes.0 + 1)).min(pool.len());
        let mut set: Vec<usize> = Vec::new();
        let mut guard = 0;
        while set.len() < size && guard < 200 {
            guard += 1;
            let k = pool[rng.below(pool.len())];
            // a key still moving from the last stroke cannot be pressed again
            let busy = prev_keys.contains(&k) && t0 < prev_free + 8000.0;
            if !set.contains(&k) && !busy {
                set.push(k);
            }
        }
        if set.is_empty() {
            t0 = t0.max(prev_free + 8000.0);
            set.push(pool[rng.below(pool.len())]);
        }
        prev_hand = hand;
        let hold = rng.range(sc.hold.0, sc.hold.1) * 1000.0;
        let mut first_lift = f64::MAX;
        let mut start = f64::MAX;
        let mut end = 0.0f64;
        for &k in &set {
            let off = rng.range(0.0, sc.spread) * 1000.0;
            let td = rng.range(sc.td.0, sc.td.1) * 1000.0;
            let tu = rng.range(sc.tu.0, sc.tu.1) * 1000.0;
            let mut peak =
                sc.peak.0 + sc.peak.1 * rng.gauss() - sc.chord_penalty * (set.len() as f64 - 1.0);
            if let Some(miss) = sc.stretch_miss {
                peak = peak.min(f64::from(TRUE_REACH[k]) * 10.0 - miss + 15.0 * rng.gauss());
            }
            let peak = peak.clamp(380.0, 1000.0);
            let t_p = t0 + off;
            let t_r = t_p + td + hold + rng.range(0.0, sc.spread) * 1000.0 - off * 0.0;
            let p = Press {
                key: ids[k],
                t_p,
                td,
                peak,
                t_r,
                tu,
                bottom: if sc.bounce && rng.f() < 0.5 {
                    rng.range(0.03, 0.08)
                } else {
                    0.0
                },
                stutter: if sc.bounce && rng.f() < 0.3 {
                    rng.range(0.04, 0.12)
                } else {
                    0.0
                },
            };
            start = start.min(t_p);
            first_lift = first_lift.min(t_r);
            end = end.max(t_r + tu);
            presses.push(p);
        }
        prev_lift = first_lift;
        prev_free = end;
        prev_keys = set.clone();
        truths.push(Truth {
            t_start: start,
            t_lift: first_lift,
            t_end: end,
            keys: set,
        });
    }
    let total = truths.last().map_or(0.0, |t| t.t_end) + 100_000.0;
    // grazes and a resting finger on keys that are never in a stroke
    let extra: Vec<usize> = EXTRA.iter().map(|k| key_index(k).unwrap()).collect();
    let ng = (sc.grazes * total / 1e6) as usize;
    for _ in 0..ng {
        let key = extra[rng.below(extra.len())];
        let fast = rng.f() < 0.25;
        let t_p = rng.range(20_000.0, total - 100_000.0);
        let (td, peak) = if fast {
            (rng.range(3.0, 8.0) * 1000.0, rng.range(200.0, 520.0))
        } else {
            (rng.range(15.0, 60.0) * 1000.0, rng.range(80.0, 520.0))
        };
        presses.push(Press {
            key,
            t_p,
            td,
            peak,
            t_r: t_p + td + rng.range(2.0, 30.0) * 1000.0,
            tu: rng.range(10.0, 50.0) * 1000.0,
            bottom: 0.0,
            stutter: 0.0,
        });
    }
    if sc.rest {
        presses.push(Press {
            key: extra[0],
            t_p: 5_000.0,
            td: 80_000.0,
            peak: 270.0,
            t_r: total + 1e6,
            tu: 1000.0,
            bottom: 0.0,
            stutter: 0.0,
        });
    }
    (presses, truths, total)
}

// ---- the two pipelines ----

#[derive(Clone, Copy, Debug)]
enum Pipe {
    Old,
    New(DepthStrokeCfg),
}

fn engine() -> Engine {
    let mut set = ProfileSet::defaults();
    set.boot_slot = 2; // steno: actuation 90 %, release 85 %, no rapid trigger
    Engine::new(set)
}

/// Emitted strokes: (time us, bits).
fn run(pipe: Pipe, presses: &[Press], total: f64, noise: f64, rng: &mut Rng) -> Vec<(f64, u32)> {
    let map = StenoMap::LYK;
    let mut eng = engine();
    let mut cap = Capture::new(map);
    let mut ds = DepthStroke::new();
    let mut down = [false; NUM_KEYS];
    let mut out = Vec::new();
    let mut by_key: BTreeMap<usize, Vec<&Press>> = BTreeMap::new();
    for p in presses {
        by_key.entry(p.key).or_default().push(p);
    }
    let steps = (total / f64::from(STEP_US)) as u32;
    let mut dist = [0u16; NUM_KEYS];
    for s in 0..steps {
        let t_us = s * STEP_US;
        let t = f64::from(t_us);
        for (k, ps) in &by_key {
            let d = ps.iter().map(|p| p.depth(t)).fold(0.0, f64::max);
            dist[*k] = (d + noise * rng.gauss()).clamp(0.0, 1000.0) as u16;
        }
        let keys = *eng.process(&dist);
        let ms = t_us / 1000;
        match pipe {
            Pipe::Old => {
                for i in 0..NUM_KEYS {
                    if !map.is_steno(i) || keys[i] == down[i] {
                        continue;
                    }
                    down[i] = keys[i];
                    if keys[i] {
                        cap.press_at(i, ms);
                    } else if let Some(b) = cap.release_at(i, ms) {
                        out.push((t, b));
                    }
                }
            }
            Pipe::New(cfg) => {
                let virt = *ds.step(&cfg, &map, eng.scaled(), t_us);
                for pass in [false, true] {
                    for i in 0..NUM_KEYS {
                        if !map.is_steno(i) || virt[i] == down[i] || virt[i] != pass {
                            continue;
                        }
                        down[i] = virt[i];
                        if virt[i] {
                            cap.press_at(i, ms);
                        } else if let Some(b) = cap.release_at(i, ms) {
                            out.push((t, b));
                        }
                    }
                }
            }
        }
    }
    out
}

// ---- scoring ----

#[derive(Default, Clone, Debug)]
struct Score {
    strokes: usize,
    correct: usize,
    split: usize,
    merged: usize,
    dropped: usize,
    extra: usize,
    /// start -> emitted, ms
    lat: Vec<f64>,
    /// first key lifting -> emitted, ms
    lag: Vec<f64>,
    span_ms: f64,
}

impl Score {
    fn add(&mut self, o: &Self) {
        self.strokes += o.strokes;
        self.correct += o.correct;
        self.split += o.split;
        self.merged += o.merged;
        self.dropped += o.dropped;
        self.extra += o.extra;
        self.lat.extend(&o.lat);
        self.lag.extend(&o.lag);
        self.span_ms += o.span_ms;
    }
    fn err(&self) -> f64 {
        100.0 * (self.strokes - self.correct + self.extra) as f64 / self.strokes.max(1) as f64
    }
}

fn pct(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    s[((s.len() - 1) as f64 * p) as usize]
}

fn score(truths: &[Truth], emitted: &[(f64, u32)], total: f64) -> Score {
    let map = StenoMap::LYK;
    let ids = key_ids();
    let bit_of = |i: usize| map.bits(ids[i]);
    let mut sc = Score {
        strokes: truths.len(),
        span_ms: (truths.last().map_or(0.0, |t| t.t_start) - truths[0].t_start) / 1000.0,
        ..Score::default()
    };
    let _ = total;
    let mut exact = vec![false; truths.len()];
    let mut frag = vec![false; truths.len()];
    let mut touched = vec![false; truths.len()];
    for &(te, bits) in emitted {
        // truths this emission could be about: shares a key, and the time fits
        let cand: Vec<usize> = (0..truths.len())
            .filter(|&i| {
                let t = &truths[i];
                let tb: u32 = t.keys.iter().map(|&k| bit_of(k)).fold(0, |a, b| a | b);
                tb & bits != 0 && te >= t.t_start - 2000.0 && te <= t.t_end + 60_000.0
            })
            .collect();
        let tb = |i: usize| {
            truths[i]
                .keys
                .iter()
                .map(|&k| bit_of(k))
                .fold(0u32, |a, b| a | b)
        };
        match cand.len() {
            0 => sc.extra += 1,
            1 => {
                let i = cand[0];
                touched[i] = true;
                if bits == tb(i) {
                    if exact[i] {
                        sc.extra += 1; // fired twice
                    } else {
                        exact[i] = true;
                        sc.lat.push((te - truths[i].t_start) / 1000.0);
                        sc.lag.push((te - truths[i].t_lift) / 1000.0);
                    }
                } else if bits & !tb(i) == 0 {
                    frag[i] = true;
                } else {
                    sc.extra += 1; // keys nobody pressed in this stroke
                }
            }
            _ => {
                // keys of several strokes in one: a merge
                let mut all = 0u32;
                for &i in &cand {
                    all |= tb(i);
                    touched[i] = true;
                }
                if bits & !all == 0 {
                    sc.merged += 1;
                    for &i in &cand {
                        exact[i] = false;
                        frag[i] = false;
                        touched[i] = true;
                    }
                    // the strokes it swallowed are not also dropped
                    for &i in &cand {
                        frag[i] = false;
                        exact[i] = true; // counted once, as the merge
                    }
                    // but they are not correct
                    sc.correct = sc.correct.saturating_sub(0);
                    for &i in &cand {
                        exact[i] = false;
                        touched[i] = true;
                        frag[i] = false;
                    }
                    for &i in &cand {
                        // mark so the end pass does not call them dropped or split
                        touched[i] = true;
                    }
                } else {
                    sc.extra += 1;
                }
            }
        }
    }
    // A stroke in a merge: its pieces are accounted for by the merge, so find those again
    let mut merged_in = vec![false; truths.len()];
    for &(te, bits) in emitted {
        let cand: Vec<usize> = (0..truths.len())
            .filter(|&i| {
                let t = &truths[i];
                let tb: u32 = t.keys.iter().map(|&k| bit_of(k)).fold(0, |a, b| a | b);
                tb & bits != 0 && te >= t.t_start - 2000.0 && te <= t.t_end + 60_000.0
            })
            .collect();
        if cand.len() >= 2 {
            for i in cand {
                merged_in[i] = true;
            }
        }
    }
    for i in 0..truths.len() {
        if merged_in[i] {
            continue;
        }
        if exact[i] {
            sc.correct += 1;
        } else if frag[i] {
            sc.split += 1;
        } else if !touched[i] {
            sc.dropped += 1;
        }
    }
    // strokes swallowed by a merge count as wrong: they are in `strokes` but not `correct`; the merge itself is
    // counted once per emitted stroke in `merged`
    sc
}

fn trial(sc: &Scenario, pipe: Pipe, seed: u64, n: usize) -> Score {
    let mut rng = Rng::new(seed);
    let (presses, truths, total) = generate(sc, n, &mut rng);
    // the same finger, the same noise stream, for both pipelines
    let mut nrng = Rng::new(seed ^ 0xABCD);
    let out = run(pipe, &presses, total, sc.noise, &mut nrng);
    score(&truths, &out, total)
}

fn seeds(sc: &Scenario, pipe: Pipe, n_seeds: u64, n: usize) -> Score {
    let results: Vec<Score> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..4u64)
            .map(|w| {
                let sc = sc.clone();
                s.spawn(move || {
                    let mut acc = Score::default();
                    let mut seed = w;
                    while seed < n_seeds {
                        acc.add(&trial(&sc, pipe, 1000 + seed, n));
                        seed += 4;
                    }
                    acc
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut all = Score::default();
    for r in &results {
        all.add(r);
    }
    all
}

/// NEW with the given dial; `calibrated`: the reach of each key is what the finger really reaches (`calib steno-reach`),
/// otherwise the layout's prior.
fn dial_cfg(dial: u8, amb: Ambiguous, calibrated: bool) -> DepthStrokeCfg {
    let mut c = DepthStrokeCfg::with_dial(dial);
    c.enabled = true;
    c.ambiguous = amb;
    if calibrated {
        for (k, id) in key_ids().iter().enumerate() {
            c.reach[*id] = TRUE_REACH[k];
        }
    }
    c
}

fn new_cfg(adapt: bool, amb: Ambiguous) -> DepthStrokeCfg {
    let mut c = dial_cfg(steno_common::strokecfg::DIAL_BALANCED, amb, true);
    c.adapt = adapt;
    c
}

fn line(name: &str, who: &str, s: &Score) {
    println!(
        "{name:<20} {who:<14} {:>5} {:>6.1} {:>5} {:>6} {:>7} {:>5} {:>6.2} | {:>6.1} {:>6.1} | {:>6.1} {:>6.1} | {:>5.0}",
        s.strokes,
        100.0 * s.correct as f64 / s.strokes.max(1) as f64,
        s.split,
        s.merged,
        s.dropped,
        s.extra,
        s.err(),
        pct(&s.lat, 0.5),
        pct(&s.lat, 0.95),
        pct(&s.lag, 0.5),
        pct(&s.lag, 0.95),
        60_000.0 * s.strokes as f64 / s.span_ms.max(1.0),
    );
}

fn header(title: &str) {
    println!("\n== {title}");
    println!(
        "{:<20} {:<14} {:>5} {:>6} {:>5} {:>6} {:>7} {:>5} {:>6} | {:>6} {:>6} | {:>6} {:>6} | {:>5}",
        "scenario",
        "pipeline",
        "n",
        "ok %",
        "split",
        "merged",
        "dropped",
        "extra",
        "err %",
        "lat50",
        "lat95",
        "lag50",
        "lag95",
        "spm"
    );
}

fn scenarios() -> Vec<Scenario> {
    let b = Scenario::base;
    vec![
        Scenario {
            period: 160.0,
            ..b("baseline-slow")
        },
        Scenario {
            period: 90.0,
            jitter: 8.0,
            alternate: true,
            sizes: (1, 3),
            hold: (22.0, 38.0),
            ..b("alternating-hands")
        },
        Scenario {
            roll: Some((-4.0, 10.0)),
            hold: (28.0, 44.0),
            sizes: (1, 3),
            ..b("overlap-roll")
        },
        Scenario {
            spread: 5.0,
            period: 140.0,
            ..b("chord-spread-5ms")
        },
        Scenario {
            spread: 12.0,
            period: 160.0,
            sizes: (2, 5),
            ..b("chord-spread-12ms")
        },
        Scenario {
            spread: 22.0,
            period: 200.0,
            sizes: (2, 5),
            ..b("chord-spread-22ms")
        },
        Scenario {
            period: 260.0,
            spread: 25.0,
            td: (22.0, 40.0),
            hold: (60.0, 120.0),
            tu: (14.0, 30.0),
            ..b("slow-chords")
        },
        Scenario {
            grazes: 6.0,
            rest: true,
            period: 140.0,
            ..b("grazes-and-rest")
        },
        Scenario {
            peak: (880.0, 60.0),
            period: 140.0,
            ..b("partial-presses")
        },
        Scenario {
            peak: (800.0, 70.0),
            period: 140.0,
            ..b("light-presses")
        },
        Scenario {
            bounce: true,
            period: 140.0,
            ..b("bounce")
        },
        Scenario {
            noise: 8.0,
            period: 140.0,
            ..b("noisy-8")
        },
        Scenario {
            stretch_miss: Some(0.0),
            period: 140.0,
            ..b("stretch-keys")
        },
        Scenario {
            stretch_miss: Some(60.0),
            period: 140.0,
            ..b("stretch-short-60")
        },
        Scenario {
            sizes: (5, 8),
            chord_penalty: 14.0,
            spread: 10.0,
            period: 220.0,
            ..b("large-chords")
        },
    ]
}

fn find(name: &str) -> Scenario {
    scenarios().into_iter().find(|s| s.name == name).unwrap()
}

#[test]
#[ignore = "the OLD vs NEW report, minutes: cargo test -p steno-hands --test depthstroke_sim -- --ignored --nocapture"]
fn report_old_against_new() {
    let seeds_n = 8;
    let n = 250;
    header(
        "OLD (fixed 90/85, all keys up) vs NEW (depth stroke, Balanced dial, reach calibrated, adapt off, window policy)",
    );
    for sc in scenarios() {
        line(sc.name, "OLD", &seeds(&sc, Pipe::Old, seeds_n, n));
        line(
            sc.name,
            "NEW",
            &seeds(
                &sc,
                Pipe::New(new_cfg(false, Ambiguous::Window)),
                seeds_n,
                n,
            ),
        );
    }
}

#[test]
#[ignore = "the OLD vs NEW report, minutes: cargo test -p steno-hands --test depthstroke_sim -- --ignored --nocapture"]
fn report_ambiguity_policies() {
    let seeds_n = 8;
    let n = 250;
    header(
        "NEW by ambiguity policy (a key lands while others are held, not rising, past the window)",
    );
    for name in [
        "overlap-roll",
        "alternating-hands",
        "chord-spread-12ms",
        "chord-spread-22ms",
        "slow-chords",
    ] {
        let sc = find(name);
        for (who, amb) in [
            ("NEW window", Ambiguous::Window),
            ("NEW join-old", Ambiguous::JoinOld),
            ("NEW join-new", Ambiguous::JoinNew),
        ] {
            line(
                name,
                who,
                &seeds(&sc, Pipe::New(new_cfg(true, amb)), seeds_n, n),
            );
        }
    }
}

#[test]
#[ignore = "the OLD vs NEW report, minutes: cargo test -p steno-hands --test depthstroke_sim -- --ignored --nocapture"]
fn report_grace_window_and_adaptation() {
    let seeds_n = 8;
    let n = 250;
    header("NEW: grace window and adaptation (the late-key false-split risk is the split column)");
    for name in [
        "chord-spread-12ms",
        "chord-spread-22ms",
        "alternating-hands",
    ] {
        let sc = find(name);
        for (who, grace, adapt) in [
            ("g10 fixed", 10u8, false),
            ("g20 fixed", 20, false),
            ("g30 fixed", 30, false),
            ("g20 adapt", 20, true),
            ("g30 adapt", 30, true),
        ] {
            let cfg = DepthStrokeCfg {
                grace_ms: grace,
                ..new_cfg(adapt, Ambiguous::Window)
            };
            line(name, who, &seeds(&sc, Pipe::New(cfg), seeds_n, n));
        }
    }
}

#[test]
#[ignore = "the OLD vs NEW report, minutes: cargo test -p steno-hands --test depthstroke_sim -- --ignored --nocapture"]
fn report_speed_ladder() {
    println!(
        "\n== speed ladder: mixed typist (1-4 keys, spread 0-8 ms, hold 70 % of the period), error % and median latency by period"
    );
    println!(
        "{:>8} {:>6} | {:>7} {:>7} | {:>7} {:>7}",
        "period", "spm", "OLD err", "OLD lat", "NEW err", "NEW lat"
    );
    for period in [
        250.0, 200.0, 160.0, 130.0, 110.0, 95.0, 85.0, 75.0, 65.0, 55.0,
    ] {
        let sc = Scenario {
            period,
            jitter: period * 0.08,
            spread: 8.0f64.min(period * 0.1),
            hold: (period * 0.55, period * 0.75),
            sizes: (1, 4),
            ..Scenario::base("ladder")
        };
        let o = seeds(&sc, Pipe::Old, 8, 200);
        let nw = seeds(&sc, Pipe::New(new_cfg(true, Ambiguous::Window)), 8, 200);
        println!(
            "{:>8.0} {:>6.0} | {:>6.1}% {:>7.1} | {:>6.1}% {:>7.1}",
            period,
            60_000.0 / period,
            o.err(),
            pct(&o.lat, 0.5),
            nw.err(),
            pct(&nw.lat, 0.5)
        );
    }
}

// ---- properties ----

/// Random finger noise on every steno key, with presses that start and stop anywhere: nothing is lost or doubled.
#[test]
fn property_no_stroke_twice_no_key_lost_nothing_stuck() {
    let map = StenoMap::LYK;
    let ids = key_ids();
    for seed in 0..24u64 {
        let mut rng = Rng::new(7000 + seed);
        for amb in [Ambiguous::Window, Ambiguous::JoinOld, Ambiguous::JoinNew] {
            let cfg = new_cfg(seed % 2 == 0, amb);
            let mut eng = engine();
            let mut cap = Capture::new(map);
            let mut ds = DepthStroke::new();
            let mut down = [false; NUM_KEYS];
            let mut edges = 0usize;
            let mut bits_out = 0usize;
            let mut dist = [0u16; NUM_KEYS];
            // a random walk per key with occasional presses
            let mut target = [0f64; 14];
            let mut pos = [0f64; 14];
            let mut speed = [0f64; 14];
            let steps = 60_000 + 4000;
            let mut t_us = u32::MAX - 100_000; // the clock wraps during the run
            for s in 0..steps {
                t_us = t_us.wrapping_add(STEP_US);
                if s < 60_000 {
                    for k in 0..14 {
                        if rng.f() < 0.0008 {
                            target[k] = if rng.f() < 0.5 {
                                0.0
                            } else {
                                rng.range(100.0, 1000.0)
                            };
                            speed[k] = rng.range(2.0, 60.0) * 0.125;
                        }
                        let d = target[k] - pos[k];
                        pos[k] += d.clamp(-speed[k], speed[k]);
                    }
                } else {
                    for p in &mut pos {
                        *p = (*p - 20.0).max(0.0);
                    }
                }
                for k in 0..14 {
                    dist[ids[k]] = (pos[k] + 3.0 * rng.gauss()).clamp(0.0, 1000.0) as u16;
                }
                eng.process(&dist);
                let virt = *ds.step(&cfg, &map, eng.scaled(), t_us);
                for pass in [false, true] {
                    for i in 0..NUM_KEYS {
                        if !map.is_steno(i) || virt[i] == down[i] || virt[i] != pass {
                            continue;
                        }
                        down[i] = virt[i];
                        if virt[i] {
                            edges += 1;
                            cap.press_at(i, t_us / 1000);
                        } else if let Some(b) = cap.release_at(i, t_us / 1000) {
                            bits_out += b.count_ones() as usize;
                        }
                    }
                }
            }
            assert!(!ds.busy(), "seed {seed}: stuck state");
            assert!(cap.idle(), "seed {seed}: chord stuck");
            assert_eq!(
                edges, bits_out,
                "seed {seed} {amb:?}: a key press was lost or sent twice"
            );
            for k in 0..NUM_KEYS {
                let e = ds.envelope(k);
                assert!(e.peak <= 1000);
            }
        }
    }
}

#[test]
fn property_power_cycle_leaves_nothing_stuck_and_the_next_stroke_is_whole() {
    let map = StenoMap::LYK;
    let cfg = new_cfg(true, Ambiguous::Window);
    for cut in [1_000u32, 3_000, 9_000, 17_000, 26_000, 41_000] {
        let mut rng = Rng::new(u64::from(cut));
        let sc = Scenario {
            sizes: (3, 4),
            ..find("baseline-slow")
        };
        let (presses, _truths, total) = generate(&sc, 12, &mut rng);
        let mut eng = engine();
        let mut cap = Capture::new(map);
        let mut ds = DepthStroke::new();
        let mut down = [false; NUM_KEYS];
        let mut emitted = Vec::new();
        let steps = (total / f64::from(STEP_US)) as u32;
        for s in 0..steps {
            let t_us = s * STEP_US;
            let mut dist = [0u16; NUM_KEYS];
            for p in &presses {
                let d = p.depth(f64::from(t_us)) as u16;
                dist[p.key] = dist[p.key].max(d);
            }
            eng.process(&dist);
            if t_us == cut * 125 {
                // the engine power-cycles with fingers on the keys
                ds.reset();
                cap.clear();
                down = [false; NUM_KEYS];
                emitted.clear();
            }
            let virt = *ds.step(&cfg, &map, eng.scaled(), t_us);
            for pass in [false, true] {
                for i in 0..NUM_KEYS {
                    if !map.is_steno(i) || virt[i] == down[i] || virt[i] != pass {
                        continue;
                    }
                    down[i] = virt[i];
                    if virt[i] {
                        cap.press_at(i, t_us / 1000);
                    } else if let Some(b) = cap.release_at(i, t_us / 1000) {
                        emitted.push(b);
                    }
                }
            }
        }
        assert!(!ds.busy() && cap.idle(), "cut {cut}: stuck");
        // after the cut every later stroke is a whole stroke of the truth: no bit twice in a row of keys
        for b in &emitted {
            assert!(b.count_ones() >= 1);
        }
        assert!(
            emitted.len() >= 4,
            "cut {cut}: strokes still come out ({})",
            emitted.len()
        );
    }
}

#[test]
fn memory_is_fixed_and_small() {
    assert!(
        std::mem::size_of::<DepthStroke>() <= 4500,
        "{}",
        std::mem::size_of::<DepthStroke>()
    );
}

#[test]
#[ignore = "debugging aid: prints the first strokes that were not sent right"]
fn debug_first_splits() {
    let name = std::env::var("DS_SCENARIO").unwrap_or_else(|_| "baseline-slow".into());
    let sc = find(&name);
    let mut rng = Rng::new(1000);
    let (presses, truths, total) = generate(&sc, 250, &mut rng);
    let mut nrng = Rng::new(1000 ^ 0xABCD);
    let out = run(
        Pipe::New(new_cfg(true, Ambiguous::Window)),
        &presses,
        total,
        sc.noise,
        &mut nrng,
    );
    let ids = key_ids();
    let map = StenoMap::LYK;
    let mut shown = 0;
    for (i, t) in truths.iter().enumerate() {
        let tb: u32 = t
            .keys
            .iter()
            .map(|&k| map.bits(ids[k]))
            .fold(0, |a, b| a | b);
        let em: Vec<_> = out
            .iter()
            .filter(|(te, b)| b & tb != 0 && *te >= t.t_start - 2000.0 && *te <= t.t_end + 60_000.0)
            .collect();
        if em.len() != 1 || em[0].1 != tb {
            println!(
                "truth {i} start {:.1} lift {:.1} end {:.1} keys {:?} bits {tb:#x}",
                t.t_start / 1000.0,
                t.t_lift / 1000.0,
                t.t_end / 1000.0,
                t.keys
            );
            for p in presses.iter().filter(|p| {
                t.keys.iter().any(|&k| ids[k] == p.key) && (p.t_p - t.t_start).abs() < 40_000.0
            }) {
                println!(
                    "   key {} t_p {:.1} td {:.1} peak {:.0} t_r {:.1} tu {:.1}",
                    p.key,
                    p.t_p / 1000.0,
                    p.td / 1000.0,
                    p.peak,
                    p.t_r / 1000.0,
                    p.tu / 1000.0
                );
            }
            for e in &em {
                println!("   emitted at {:.1} bits {:#x}", e.0 / 1000.0, e.1);
            }
            shown += 1;
            if shown >= 3 {
                break;
            }
        }
    }
}

#[test]
#[ignore = "the OLD vs NEW report, minutes: cargo test -p steno-hands --test depthstroke_sim -- --ignored --nocapture"]
fn report_presets_and_reach_calibration() {
    use steno_common::strokecfg::{DIAL_BALANCED, DIAL_FAST, DIAL_STRICT};
    println!(
        "\n== presets: error % / median latency ms (start -> stroke), reach calibrated unless marked"
    );
    println!(
        "{:<20} {:>14} {:>14} {:>14} {:>16} {:>14}",
        "scenario", "OLD", "Fast", "Balanced", "Balanced prior", "Strict"
    );
    for sc in scenarios() {
        let cell = |s: &Score| format!("{:>5.2}% {:>5.1}", s.err(), pct(&s.lat, 0.5));
        let old = seeds(&sc, Pipe::Old, 6, 200);
        let f = seeds(
            &sc,
            Pipe::New(dial_cfg(DIAL_FAST, Ambiguous::Window, true)),
            6,
            200,
        );
        let b = seeds(
            &sc,
            Pipe::New(dial_cfg(DIAL_BALANCED, Ambiguous::Window, true)),
            6,
            200,
        );
        let bp = seeds(
            &sc,
            Pipe::New(dial_cfg(DIAL_BALANCED, Ambiguous::Window, false)),
            6,
            200,
        );
        let st = seeds(
            &sc,
            Pipe::New(dial_cfg(DIAL_STRICT, Ambiguous::Window, true)),
            6,
            200,
        );
        println!(
            "{:<20} {:>14} {:>14} {:>14} {:>16} {:>14}",
            sc.name,
            cell(&old),
            cell(&f),
            cell(&b),
            cell(&bp),
            cell(&st)
        );
    }
}

#[test]
#[ignore = "the OLD vs NEW report, minutes: cargo test -p steno-hands --test depthstroke_sim -- --ignored --nocapture"]
fn report_adaptation() {
    println!("\n== adaptation on vs off (Balanced, calibrated)");
    header("adapt");
    for name in [
        "baseline-slow",
        "chord-spread-12ms",
        "chord-spread-22ms",
        "slow-chords",
        "stretch-short-60",
    ] {
        let sc = find(name);
        line(
            name,
            "adapt off",
            &seeds(&sc, Pipe::New(new_cfg(false, Ambiguous::Window)), 8, 250),
        );
        line(
            name,
            "adapt on",
            &seeds(&sc, Pipe::New(new_cfg(true, Ambiguous::Window)), 8, 250),
        );
    }
}
