//! What the depth-stroke engine promises, proved with families of traces instead of measured on a guessed finger model.
//!
//! - Continuous sweeps: one parameter at a time (how fast a key lifts, how much of a chord lifts, how heavy the
//!   remaining keys are, how deep or how fast a press arrives, how long it stays, how big the noise is, the spring speed)
//!   and a single clean decision boundary at the place the rules predict, with no chatter around it.
//! - Continuity: noise inside the measured bands moves the release score by no more than the stated bound.
//! - Unanimity: a chord whose keys behave alike is that chord at any speed; one early or late finger does not split it.
//! - Invariances: the timeline, the whole hand and spring, the reference frame, key order, determinism, the clock wrap,
//!   a power cycle, noise inside the measured bands.
//! - Every ordering of two, three and four keys' arrivals and releases (6, 90 and 2520), each as a clean trace, as a
//!   sanity check of the rule (`expected`), not as its definition.
//! - Scenarios whose answers are reasoned in their comments.
//!
//! Nothing here claims how often anything happens: the traces are constructed to put the events where a test wants them.

// Test code: the pedantic and nursery lints add nothing here.
#![allow(clippy::pedantic, clippy::nursery)]

use std::cell::Cell;
use std::collections::VecDeque;
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::refs::{DEFAULT_REFS, KeyRefs, Refs};
use steno_common::strokecfg::DepthStrokeCfg;
use steno_hands::capture::StenoMap;
use steno_hands::depthstroke::{DepthStroke, Levels, Tuning, how};

thread_local! {
    /// The universal constants this test thread runs the engine with (the frozen ones unless a test changes them).
    static TUNING: Cell<Tuning> = const { Cell::new(Tuning::FROZEN) };
}

fn tuning() -> Tuning {
    TUNING.with(Cell::get)
}

fn set_tuning(t: Tuning) {
    TUNING.with(|c| c.set(t));
}

fn lv(cfg: &DepthStrokeCfg, refs: &steno_common::refs::KeyRefs, k: usize) -> Levels {
    Levels::tuned(&tuning(), cfg, refs, k)
}

const fn at(id: &str) -> usize {
    match key_index(id) {
        Some(i) => i,
        None => panic!("no such key"),
    }
}

/// Six steno keys that are not the join key.
const KEYS: [usize; 6] = [
    at("R4C2"),
    at("R3C3"),
    at("R4C3"),
    at("R3C4"),
    at("R4C4"),
    at("R3C5"),
];
const JOIN_KEY: usize = at("R3C6");
const STEP_US: u32 = 125;

fn cfg_on() -> DepthStrokeCfg {
    let mut c = DepthStrokeCfg::OFF;
    c.enabled = true;
    c.reach = [100; NUM_KEYS];
    c
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + (self.next() % ((hi - lo + 1) as u64)) as i64
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// What a run produced.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Outcome {
    /// Strokes in the order they were sealed: the key positions in `KEYS` (or the key index if not in it), sorted, and
    /// the scan they were sealed at.
    strokes: Vec<(Vec<usize>, usize)>,
    /// Scans at which each key's virtual state went down, per key index.
    downs: Vec<(usize, Vec<usize>)>,
    /// Per scan, the keys whose virtual state went up.
    ups: Vec<(usize, Vec<usize>)>,
    busy_at_end: bool,
    any_out_at_end: bool,
    rejects: Vec<(usize, u8)>,
    /// Largest release score the open stroke ended any scan with (a stroke at 500 is sealed in that scan).
    max_score: u16,
    /// The traces (the explanation of each stroke).
    traces: Vec<steno_hands::depthstroke::Trace>,
    /// The release score after every scan.
    scores: Vec<u16>,
}

impl Outcome {
    fn sets(&self) -> Vec<Vec<usize>> {
        self.strokes.iter().map(|s| s.0.clone()).collect()
    }
}

type Trace<'a> = (usize, &'a dyn Fn(f64) -> f64);

/// Feeds `traces` (key index, depth at t ms) to a fresh engine at 125 us steps for `t_end` ms, the clock starting at
/// `clock0`; `reset_at`: scans at which the engine is power cycled; `noise`: per key (rest, held) peak-to-peak
/// amplitudes and a seed.
fn run(
    cfg: &DepthStrokeCfg,
    refs: &Refs,
    traces: &[Trace],
    t_end: f64,
    clock0: u32,
    noise: Option<(&[(u16, u16)], u64)>,
    reset_at: &[usize],
) -> Outcome {
    let map = StenoMap::LYK;
    let mut ds = DepthStroke::new();
    let mut rng = Rng(noise.map_or(1, |n| n.1 | 1));
    let mut depth = [0u16; NUM_KEYS];
    let mut prev = [false; NUM_KEYS];
    let steps = (t_end * 1000.0 / f64::from(STEP_US)) as usize;
    let mut out = Outcome {
        strokes: vec![],
        downs: vec![],
        ups: vec![],
        busy_at_end: false,
        any_out_at_end: false,
        rejects: vec![],
        max_score: 0,
        traces: vec![],
        scores: vec![],
    };
    for n in 0..steps {
        let t = n as f64 * f64::from(STEP_US) / 1000.0;
        for (k, f) in traces {
            let v = f(t).round().clamp(0.0, 1000.0);
            let mut d = v as i32;
            if let Some((amps, _)) = noise {
                let (rest, held) = amps[*k % amps.len()];
                let lv = lv(cfg, &refs[*k], *k);
                let amp = i32::from(if v >= f64::from(lv.mid) { held } else { rest }) / 2;
                if amp > 0 {
                    d += rng.range(-i64::from(amp), i64::from(amp)) as i32;
                }
            }
            depth[*k] = d.clamp(0, 1000) as u16;
        }
        if reset_at.contains(&n) {
            ds.reset_state();
        }
        let now = clock0.wrapping_add(n as u32 * STEP_US);
        let o = *ds.step_tuned(&tuning(), cfg, refs, &map, &depth, now);
        let mut ups = vec![];
        for k in 0..NUM_KEYS {
            if o[k] && !prev[k] {
                match out.downs.iter_mut().find(|d| d.0 == k) {
                    Some(d) => d.1.push(n),
                    None => out.downs.push((k, vec![n])),
                }
            }
            if !o[k] && prev[k] {
                ups.push(k);
            }
        }
        if !ups.is_empty() {
            out.ups.push((n, ups));
        }
        prev = o;
        out.max_score = out.max_score.max(ds.score());
        out.scores.push(ds.score());
        while let Some(tr) = ds.take_trace() {
            out.traces.push(tr);
            let mut keys: Vec<usize> = tr.keys[..tr.n as usize]
                .iter()
                .map(|e| e.key as usize)
                .collect();
            keys.sort_unstable();
            out.strokes.push((keys, n));
            for e in &tr.keys[tr.n as usize..(tr.n + tr.left) as usize] {
                out.rejects.push((e.key as usize, e.how));
            }
        }
    }
    out.busy_at_end = ds.busy();
    out.any_out_at_end = ds.keys().iter().any(|&b| b);
    out
}

/// The structural invariants of any run: every arrival is in exactly one stroke, strokes come out in the order of their
/// first arrival, no key is in a stroke sealed before it arrived, a stroke is never emitted twice, nothing is emitted for
/// a key that never arrived, and a stroke's keys go up together in the scan that sealed it.
fn check_invariants(o: &Outcome, ctx: &str) {
    let mut queues: Vec<(usize, VecDeque<usize>)> = o
        .downs
        .iter()
        .filter(|(k, _)| *k != JOIN_KEY)
        .map(|(k, v)| (*k, v.iter().copied().collect()))
        .collect();
    let mut last_first = None::<usize>;
    let mut last_seal = None::<usize>;
    for (keys, seal) in &o.strokes {
        assert!(!keys.is_empty(), "{ctx}: empty stroke");
        if let Some(l) = last_seal {
            assert!(*seal >= l, "{ctx}: strokes out of order");
        }
        last_seal = Some(*seal);
        let mut first = usize::MAX;
        for &k in keys {
            let q = &mut queues
                .iter_mut()
                .find(|q| q.0 == k)
                .unwrap_or_else(|| panic!("{ctx}: key {k} emitted but never arrived"))
                .1;
            let a = q
                .pop_front()
                .unwrap_or_else(|| panic!("{ctx}: key {k} emitted twice"));
            assert!(
                a < *seal,
                "{ctx}: key {k} in a stroke sealed before it arrived"
            );
            first = first.min(a);
        }
        if let Some(l) = last_first {
            assert!(
                first > l,
                "{ctx}: strokes not in the order of their first arrival"
            );
        }
        last_first = Some(first);
        // the keys went up together in the sealing scan
        let ups = o
            .ups
            .iter()
            .find(|u| u.0 == *seal)
            .unwrap_or_else(|| panic!("{ctx}: no key-ups at the seal"));
        let mut u: Vec<usize> = ups.1.iter().copied().filter(|&k| k != JOIN_KEY).collect();
        u.sort_unstable();
        assert_eq!(&u, keys, "{ctx}: key-ups differ from the stroke");
    }
    for (k, q) in &queues {
        assert!(q.is_empty(), "{ctx}: key {k} arrived and was lost");
    }
    // one up-scan per stroke, and no other up-scans
    let stroke_ups = o
        .ups
        .iter()
        .filter(|u| u.1.iter().any(|&k| k != JOIN_KEY))
        .count();
    assert_eq!(
        stroke_ups,
        o.strokes.len(),
        "{ctx}: key-ups without a stroke"
    );
}

// ---------------------------------------------------------------------------------------------------------------
// Synthetic traces from an order of events

/// One key's two events and its motions. Times in ms; speeds in thousandths of travel per ms. `arrive` is when the key
/// resolves into a stroke (its depth reaches the regular depth less the stopping distance it is about to cover), `release`
/// when it has fallen as far as its margin (half let go on its own).
#[derive(Clone, Copy, Debug)]
struct Spec {
    key: usize,
    arrive: f64,
    release: f64,
    descent: f64,
    lift: f64,
    peak: f64,
}

/// The depth at which a ramp at `v` per ms arrives: the regular depth less the stopping distance, not above the depth where
/// speed starts to count.
fn arrival_depth(spring: u8, lv: &Levels, v: f64) -> f64 {
    let stop_ms = f64::from(tuning().stop_us(spring)) / 1000.0;
    (f64::from(lv.regular) - v * stop_ms).max(f64::from(lv.mid) + f64::from(lv.gr))
}

fn depth_of(spring: u8, sp: &Spec, lv: &Levels, t: f64) -> f64 {
    let t0 = sp.arrive - arrival_depth(spring, lv, sp.descent) / sp.descent;
    let up = (sp.descent * (t - t0)).clamp(0.0, sp.peak);
    let tl = sp.release - f64::from(lv.margin) / sp.lift;
    if t < tl {
        up
    } else {
        (sp.peak - sp.lift * (t - tl)).max(0.0).min(up)
    }
}

/// A per-key reference frame: the travel share the key's presses reach, with the noise and spring that go with it.
struct Frame {
    cfg: DepthStrokeCfg,
    refs: Refs,
    scale: Vec<f64>,
}

fn frame_of(rho: &[f64], spring: u8, rest_p2p: u16, held_p2p: u16) -> Frame {
    let mut cfg = cfg_on();
    let mut refs = DEFAULT_REFS;
    let mut scale = vec![1.0; KEYS.len()];
    for (i, &k) in KEYS.iter().enumerate() {
        let r = rho[i % rho.len()];
        scale[i] = r;
        cfg.reach[k] = (100.0 * r).round() as u8;
        refs[k] = KeyRefs {
            noise: (f64::from(rest_p2p) * r).round() as u16,
            held: (f64::from(held_p2p) * r).round() as u16,
            spring: (f64::from(spring) * r).round() as u8,
            flags: 1,
        };
    }
    Frame { cfg, refs, scale }
}

fn unit_frame() -> Frame {
    frame_of(&[1.0], 100, 0, 0)
}

/// What a given kind of hand does to the synthetic traces.
#[derive(Clone, Copy)]
struct Style {
    /// Time between consecutive events, ms.
    gap: f64,
    descent: f64,
    /// Lift speed of the keys at even and odd positions: a spring-fast one and a slow, eased one.
    lift_even: f64,
    lift_odd: f64,
}

impl Style {
    const REF: Self = Self {
        gap: 25.0,
        descent: 40.0,
        lift_even: 100.0,
        lift_odd: 8.0,
    };
    /// Only spring-fast lifts, so that the events can be close together.
    const FAST: Self = Self {
        gap: 10.0,
        descent: 40.0,
        lift_even: 100.0,
        lift_odd: 100.0,
    };
}

fn specs_for(f: &Frame, order: &[usize], st: Style) -> Vec<Spec> {
    let n = order.iter().max().unwrap() + 1;
    let mut t_a = vec![0.0; n];
    let mut t_e = vec![0.0; n];
    let mut seen = vec![false; n];
    for (j, &k) in order.iter().enumerate() {
        let t = 60.0 + st.gap * j as f64;
        if seen[k] {
            t_e[k] = t;
        } else {
            seen[k] = true;
            t_a[k] = t;
        }
    }
    (0..n)
        .map(|k| {
            let fr = f.scale[k];
            Spec {
                key: KEYS[k],
                arrive: t_a[k],
                release: t_e[k],
                descent: st.descent * fr,
                lift: (if k % 2 == 0 {
                    st.lift_even
                } else {
                    st.lift_odd
                }) * fr,
                peak: 1000.0 * fr,
            }
        })
        .collect()
}

fn fns_of(f: &Frame, specs: &[Spec]) -> Vec<Box<dyn Fn(f64) -> f64>> {
    specs
        .iter()
        .map(|sp| {
            let lv = lv(&f.cfg, &f.refs[sp.key], sp.key);
            let spring = f.refs[sp.key].spring_speed();
            let sp = *sp;
            Box::new(move |t| depth_of(spring, &sp, &lv, t)) as Box<dyn Fn(f64) -> f64>
        })
        .collect()
}

fn run_specs(
    f: &Frame,
    specs: &[Spec],
    t_end: f64,
    clock0: u32,
    noise: Option<(&[(u16, u16)], u64)>,
) -> Outcome {
    let fns = fns_of(f, specs);
    let traces: Vec<Trace> = specs
        .iter()
        .zip(&fns)
        .map(|(s, f)| (s.key, f.as_ref()))
        .collect();
    run(&f.cfg, &f.refs, &traces, t_end, clock0, noise, &[])
}

fn to_positions(o: &Outcome) -> Vec<Vec<usize>> {
    o.strokes
        .iter()
        .map(|(ks, _)| {
            let mut v: Vec<usize> = ks
                .iter()
                .map(|k| KEYS.iter().position(|x| x == k).expect("a test key"))
                .collect();
            v.sort_unstable();
            v
        })
        .collect()
}

fn t_end_for(n: usize, st: Style) -> f64 {
    60.0 + st.gap * (2 * n) as f64 + 300.0
}

/// The strokes the rule gives on the analytic traces: scan by scan, the keys that have arrived since the last seal are
/// the open stroke, each with its weight 1000 (a full press), and it is sealed when the mean `fall / (fall + margin)`
/// reaches one half. This is the weighted-release rule itself, evaluated on the exact trace without any of the engine's
/// state: it is what the engine has to agree with.
fn oracle(f: &Frame, specs: &[Spec], t_end: f64) -> Vec<Vec<usize>> {
    let fns = fns_of(f, specs);
    let mut peaks = vec![0.0f64; specs.len()];
    let mut arrived = vec![false; specs.len()];
    let mut done = vec![false; specs.len()];
    let mut out = Vec::new();
    let steps = (t_end * 1000.0 / f64::from(STEP_US)) as usize;
    for n in 0..steps {
        let t = n as f64 * f64::from(STEP_US) / 1000.0;
        // seal first (key-ups before key-downs), on the keys that were open before this scan
        let open: Vec<usize> = (0..specs.len())
            .filter(|&i| arrived[i] && !done[i])
            .collect();
        if !open.is_empty() {
            let mut num = 0u64;
            for &i in &open {
                let d = fns[i](t).round().clamp(0.0, 1000.0);
                peaks[i] = peaks[i].max(d);
                let lv = lv(&f.cfg, &f.refs[specs[i].key], specs[i].key);
                let fall = ((peaks[i] - d) as u64).saturating_sub(u64::from(lv.gh));
                num += if d as u64 + u64::from(lv.gr) <= u64::from(lv.lo) {
                    1000
                } else {
                    fall * 1000 / (fall + u64::from(lv.margin)).max(1)
                };
            }
            if num * 2 >= 1000 * open.len() as u64 {
                let mut s: Vec<usize> = open.clone();
                s.sort_unstable();
                out.push(s);
                for &i in &open {
                    done[i] = true;
                }
            }
        }
        for i in 0..specs.len() {
            if !arrived[i] && !done[i] && t >= specs[i].arrive {
                arrived[i] = true;
                peaks[i] = fns[i](t).round();
            }
        }
        for i in 0..specs.len() {
            if arrived[i] {
                peaks[i] = peaks[i].max(fns[i](t).round().clamp(0.0, 1000.0));
            }
        }
    }
    out
}

/// Every order of `n` keys' events with each key's arrive before its release: (2n)!/2^n of them.
fn orders(n: usize) -> Vec<Vec<usize>> {
    fn rec(left: &mut Vec<u8>, cur: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
        if left.iter().all(|&c| c == 0) {
            out.push(cur.clone());
            return;
        }
        for k in 0..left.len() {
            if left[k] > 0 {
                left[k] -= 1;
                cur.push(k);
                rec(left, cur, out);
                cur.pop();
                left[k] += 1;
            }
        }
    }
    let mut out = Vec::new();
    rec(&mut vec![2u8; n], &mut Vec::new(), &mut out);
    out
}

// ---------------------------------------------------------------------------------------------------------------
// The exhaustive sanity check

#[test]
fn every_order_of_two_three_and_four_keys_gives_the_strokes_the_rule_gives() {
    let f = unit_frame();
    for (n, count) in [(2usize, 6usize), (3, 90), (4, 2520)] {
        let all = orders(n);
        assert_eq!(all.len(), count);
        for order in &all {
            let specs = specs_for(&f, order, Style::REF);
            let t_end = t_end_for(n, Style::REF);
            let o = run_specs(&f, &specs, t_end, 1_000_000, None);
            let ctx = format!("order {order:?}");
            check_invariants(&o, &ctx);
            assert_eq!(to_positions(&o), oracle(&f, &specs, t_end), "{ctx}");
            assert!(!o.any_out_at_end && !o.busy_at_end, "{ctx}: stuck");
            assert!(o.max_score < 500, "{ctx}: a stroke left unsealed at half");
        }
    }
}

/// The reasoned table for two keys, A and B, each arriving (`a`) and being let go (`r`, a fall of its margin):
/// 1. `a_A r_A a_B r_B`: A is gone before B comes: two strokes, A then B.
/// 2. `a_A a_B r_A r_B`: both down when A lets go: A's share is half, which with a full fall is just under one half of
///    the weight, so the stroke waits for B to start letting go: one stroke {A, B}.
/// 3. `a_A a_B r_B r_A`: the same, B first: {A, B}.
/// 4. `a_B a_A r_A r_B` and 5. `a_B a_A r_B r_A`: the same with the roles swapped: {A, B}.
/// 6. `a_B r_B a_A r_A`: two strokes, B then A.
#[test]
fn the_pair_table_is_what_the_reasoning_says() {
    let f = unit_frame();
    let table: [([usize; 4], &[&[usize]]); 6] = [
        ([0, 0, 1, 1], &[&[0], &[1]]),
        ([0, 1, 0, 1], &[&[0, 1]]),
        ([0, 1, 1, 0], &[&[0, 1]]),
        ([1, 0, 0, 1], &[&[0, 1]]),
        ([1, 0, 1, 0], &[&[0, 1]]),
        ([1, 1, 0, 0], &[&[1], &[0]]),
    ];
    for (order, want) in table {
        let specs = specs_for(&f, &order, Style::FAST);
        let o = run_specs(&f, &specs, t_end_for(2, Style::FAST), 1, None);
        let got = to_positions(&o);
        let want: Vec<Vec<usize>> = want.iter().map(|s| s.to_vec()).collect();
        assert_eq!(got, want, "order {order:?}");
    }
}

/// The same orders with the gaps between events scaled 0.25x to 4x while every key keeps its own motion speeds.
#[test]
fn the_timeline_can_be_stretched_without_changing_the_strokes() {
    let f = unit_frame();
    for n in [2usize, 3, 4] {
        for order in &orders(n) {
            for s in [0.5, 2.0, 4.0] {
                let st = Style {
                    gap: 10.0 * s,
                    ..Style::FAST
                };
                let specs = specs_for(&f, order, st);
                let t_end = t_end_for(n, st);
                let o = run_specs(&f, &specs, t_end, 5, None);
                assert_eq!(
                    to_positions(&o),
                    oracle(&f, &specs, t_end),
                    "order {order:?} x{s}"
                );
            }
        }
    }
}

/// The same press shapes and the same orders from 0.1x to 10x speed (spring left as it is): the same strokes, nothing
/// slower than anything else is turned away.
#[test]
fn any_speed_from_a_tenth_to_ten_times_gives_the_same_strokes() {
    let f = unit_frame();
    for n in [2usize, 3] {
        for order in &orders(n) {
            for s in [0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0] {
                let st = Style {
                    gap: 40.0 * s,
                    descent: 40.0 / s,
                    lift_even: 100.0 / s,
                    lift_odd: 8.0 / s,
                };
                let specs = specs_for(&f, order, st);
                let t_end = t_end_for(n, st);
                let o = run_specs(&f, &specs, t_end, 77, None);
                check_invariants(&o, &format!("{order:?} x{s}"));
                assert_eq!(
                    to_positions(&o),
                    oracle(&f, &specs, t_end),
                    "order {order:?} speed x{s}"
                );
            }
        }
    }
}

/// The whole hand and the spring scaled together: the same strokes.
#[test]
fn the_whole_hand_and_spring_can_be_scaled_in_time() {
    for n in [2usize, 3] {
        for order in &orders(n) {
            for s in [0.25, 0.5, 1.0, 2.0, 4.0] {
                let spring = (60.0 / s) as u8;
                let f = frame_of(&[1.0], spring, 0, 0);
                let st = Style {
                    gap: 25.0 * s,
                    descent: 40.0 / s,
                    lift_even: 100.0 / s,
                    lift_odd: 8.0 / s,
                };
                let specs = specs_for(&f, order, st);
                let t_end = t_end_for(n, st);
                let o = run_specs(&f, &specs, t_end, 77, None);
                assert_eq!(
                    to_positions(&o),
                    oracle(&f, &specs, t_end),
                    "order {order:?} x{s}"
                );
            }
        }
    }
}

/// Every key has its own measured frame (travel share, noise, spring); the trace is scaled into each key's frame. The
/// frame removes the hardware: the same strokes.
#[test]
fn the_reference_frame_removes_the_hardware() {
    let mut rng = Rng(0xFEED);
    for n in [2usize, 3] {
        for order in &orders(n) {
            let base_f = unit_frame();
            let base = to_positions(&run_specs(
                &base_f,
                &specs_for(&base_f, order, Style::FAST),
                t_end_for(n, Style::FAST),
                9,
                None,
            ));
            for _ in 0..4 {
                let rho: Vec<f64> = (0..6)
                    .map(|_| [0.6, 0.7, 0.8, 0.9, 1.0][rng.range(0, 4) as usize])
                    .collect();
                let f = frame_of(
                    &rho,
                    rng.range(40, 120) as u8,
                    rng.range(0, 6) as u16,
                    rng.range(0, 12) as u16,
                );
                let specs = specs_for(&f, order, Style::FAST);
                let o = run_specs(&f, &specs, t_end_for(n, Style::FAST), 9, None);
                assert_eq!(to_positions(&o), base, "order {order:?} frame {rho:?}");
            }
        }
    }
}

/// Keys with identical traces give the same strokes whatever order they are listed in.
#[test]
fn identical_traces_give_the_same_strokes_in_any_order_of_keys() {
    let f = unit_frame();
    let shape = |t: f64| {
        pw(&[
            (0.0, 0.0),
            (20.0, 0.0),
            (45.0, 1000.0),
            (90.0, 1000.0),
            (100.0, 0.0),
        ])(t)
    };
    let make = |keys: &[usize]| -> Outcome {
        let traces: Vec<Trace> = keys
            .iter()
            .map(|&k| (k, &shape as &dyn Fn(f64) -> f64))
            .collect();
        run(&f.cfg, &f.refs, &traces, 160.0, 3, None, &[])
    };
    let a = make(&[KEYS[0], KEYS[1], KEYS[2], KEYS[3]]);
    let b = make(&[KEYS[3], KEYS[1], KEYS[0], KEYS[2]]);
    assert_eq!(a.sets(), b.sets());
    assert_eq!(a.strokes.len(), 1);
    assert_eq!(a.strokes[0].0.len(), 4);
    assert_eq!(a.strokes[0].1, b.strokes[0].1, "the same scan");
}

#[test]
fn it_is_deterministic_and_a_power_cycle_at_rest_changes_nothing() {
    let f = unit_frame();
    let order = vec![0, 1, 0, 2, 1, 2];
    let specs = specs_for(&f, &order, Style::REF);
    let t_end = t_end_for(3, Style::REF);
    let a = run_specs(&f, &specs, t_end, 11, None);
    let b = run_specs(&f, &specs, t_end, 11, None);
    assert_eq!(a, b);
    let fns = fns_of(&f, &specs);
    let traces: Vec<Trace> = specs
        .iter()
        .zip(&fns)
        .map(|(s, f)| (s.key, f.as_ref()))
        .collect();
    let c = run(&f.cfg, &f.refs, &traces, t_end, 11, None, &[100]);
    assert_eq!(a.sets(), c.sets());
}

#[test]
fn a_wrapping_clock_changes_nothing() {
    let f = unit_frame();
    for order in orders(3).iter().step_by(7) {
        let specs = specs_for(&f, order, Style::REF);
        let t_end = t_end_for(3, Style::REF);
        let base = run_specs(&f, &specs, t_end, 1_000, None).sets();
        for back in [1u32, 5_000, 123_456, 400_000] {
            let o = run_specs(&f, &specs, t_end, 0u32.wrapping_sub(back), None);
            assert_eq!(
                o.sets(),
                base,
                "{order:?} wrapping {back} us before the start"
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Noise inside the measured bands

/// Noise up to the measured rest band while a key is at rest and up to the held-down band while it is held changes
/// nothing: it neither starts a stroke, nor seals one early, nor splits one.
#[test]
fn noise_inside_the_measured_bands_changes_nothing() {
    let mut rng = Rng(0xBEEF_1234);
    let bands = [(6u16, 12u16), (10, 24), (20, 40), (4, 56)];
    for n in [2usize, 3] {
        for order in &orders(n) {
            for &(rest, held) in &bands {
                let f = frame_of(&[1.0], 100, rest, held);
                let specs = specs_for(&f, order, Style::FAST);
                let amps = vec![(rest, held); NUM_KEYS];
                let clean = run_specs(&f, &specs, t_end_for(n, Style::FAST), 7, None);
                let noisy = run_specs(
                    &f,
                    &specs,
                    t_end_for(n, Style::FAST),
                    7,
                    Some((&amps, rng.next())),
                );
                assert_eq!(noisy.sets(), clean.sets(), "{order:?} noise {rest}/{held}");
                check_invariants(&noisy, "noisy");
            }
        }
    }
}

#[test]
fn noise_alone_is_never_a_stroke_and_a_noisy_plateau_never_departs() {
    let (rest, held) = (16u16, 40u16);
    let f = frame_of(&[1.0], 100, rest, held);
    let amps = vec![(rest, held); NUM_KEYS];
    let nothing = |_t: f64| 0.0;
    let traces: Vec<Trace> = KEYS
        .iter()
        .map(|&k| (k, &nothing as &dyn Fn(f64) -> f64))
        .collect();
    for seed in 1..20u64 {
        let o = run(&f.cfg, &f.refs, &traces, 400.0, 0, Some((&amps, seed)), &[]);
        assert!(o.strokes.is_empty() && o.downs.is_empty());
    }
    let plateau = |t: f64| pw(&[(0.0, 0.0), (20.0, 0.0), (45.0, 1000.0), (2000.0, 1000.0)])(t);
    let traces: Vec<Trace> = vec![(KEYS[0], &plateau as &dyn Fn(f64) -> f64)];
    for seed in 1..10u64 {
        let o = run(
            &f.cfg,
            &f.refs,
            &traces,
            1500.0,
            0,
            Some((&amps, seed)),
            &[],
        );
        assert!(o.strokes.is_empty(), "noise sealed a held key");
        assert_eq!(o.downs.len(), 1);
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Random traces and the structure

#[test]
fn random_traces_follow_the_rule_and_keep_the_invariants() {
    let mut rng = Rng(0xC0FFEE);
    for case in 0..1500 {
        let n = rng.range(1, 6) as usize;
        let ev = {
            let mut ev: Vec<usize> = (0..n).flat_map(|k| [k, k]).collect();
            for i in (1..ev.len()).rev() {
                ev.swap(i, rng.range(0, i as i64) as usize);
            }
            ev
        };
        let rho: Vec<f64> = (0..6)
            .map(|_| [0.6, 0.7, 0.8, 0.9, 1.0][rng.range(0, 4) as usize])
            .collect();
        let f = frame_of(
            &rho,
            rng.range(40, 120) as u8,
            rng.range(0, 8) as u16,
            rng.range(0, 16) as u16,
        );
        let st = Style {
            gap: 12.0 + rng.unit() * 40.0,
            descent: 15.0 + rng.unit() * 90.0,
            lift_even: 80.0 + rng.unit() * 40.0,
            lift_odd: 60.0 + rng.unit() * 60.0,
        };
        let specs = specs_for(&f, &ev, st);
        let t_end = t_end_for(n, st);
        let o = run_specs(&f, &specs, t_end, rng.next() as u32, None);
        let ctx = format!("case {case} {ev:?}");
        check_invariants(&o, &ctx);
        assert_eq!(to_positions(&o), oracle(&f, &specs, t_end), "{ctx}");
        assert!(!o.busy_at_end && !o.any_out_at_end, "{ctx}: stuck");
        assert!(o.max_score < 500, "{ctx}");
    }
}

#[test]
fn a_power_cycle_anywhere_leaves_nothing_stuck() {
    let f = unit_frame();
    let order = vec![0, 1, 0, 2, 1, 2];
    let specs = specs_for(&f, &order, Style::REF);
    let fns = fns_of(&f, &specs);
    let mut traces: Vec<Trace> = specs
        .iter()
        .zip(&fns)
        .map(|(s, f)| (s.key, f.as_ref()))
        .collect();
    let after = |t: f64| {
        pw(&[
            (0.0, 0.0),
            (500.0, 0.0),
            (525.0, 1000.0),
            (570.0, 1000.0),
            (580.0, 0.0),
        ])(t)
    };
    traces.push((KEYS[5], &after));
    for at in (0..2400).step_by(37) {
        let o = run(&f.cfg, &f.refs, &traces, 700.0, 3, None, &[at]);
        assert!(
            !o.busy_at_end && !o.any_out_at_end,
            "stuck after a cycle at scan {at}"
        );
        assert_eq!(
            o.strokes.last().map(|s| s.0.clone()),
            Some(vec![KEYS[5]]),
            "cycle at {at}"
        );
    }
}

#[test]
fn switching_off_forgets_everything() {
    let f = unit_frame();
    let map = StenoMap::LYK;
    let mut ds = DepthStroke::new();
    let mut d = [0u16; NUM_KEYS];
    let mut cfg = f.cfg;
    for n in 0..400u32 {
        d[KEYS[0]] = (n * 8).min(1000) as u16;
        ds.step_tuned(&tuning(), &cfg, &f.refs, &map, &d, n * STEP_US);
    }
    assert!(ds.keys()[KEYS[0]]);
    cfg.enabled = false;
    ds.step_tuned(&tuning(), &cfg, &f.refs, &map, &d, 500 * STEP_US);
    cfg.enabled = true;
    ds.step_tuned(&tuning(), &cfg, &f.refs, &map, &d, 501 * STEP_US);
    assert!(
        !ds.keys()[KEYS[0]],
        "a key held through the switch is a ghost: it needs a new press"
    );
    d[KEYS[0]] = 0;
    for n in 502..600u32 {
        ds.step_tuned(&tuning(), &cfg, &f.refs, &map, &d, n * STEP_US);
    }
    assert!(!ds.busy());
}

#[test]
fn memory_is_fixed() {
    assert!(std::mem::size_of::<DepthStroke>() <= 4000);
}

// ---------------------------------------------------------------------------------------------------------------
// Scenarios with reasoned answers

fn pw(points: &[(f64, f64)]) -> impl Fn(f64) -> f64 + '_ {
    move |t| {
        if t <= points[0].0 {
            return points[0].1;
        }
        for w in points.windows(2) {
            if t <= w[1].0 {
                let (a, b) = (w[0], w[1]);
                return a.1 + (b.1 - a.1) * (t - a.0) / (b.0 - a.0);
            }
        }
        points[points.len() - 1].1
    }
}

/// A press: down at `vd` per ms from `t0` to `peak`, held `hold` ms, up at `vl` per ms.
fn press(t0: f64, vd: f64, peak: f64, hold: f64, vl: f64) -> Vec<(f64, f64)> {
    let a = t0 + peak / vd;
    vec![
        (0.0, 0.0),
        (t0, 0.0),
        (a, peak),
        (a + hold, peak),
        (a + hold + peak / vl, 0.0),
    ]
}

fn go(cfg: &DepthStrokeCfg, refs: &Refs, keys: &[(usize, Vec<(f64, f64)>)], t_end: f64) -> Outcome {
    let fns: Vec<Box<dyn Fn(f64) -> f64 + '_>> = keys
        .iter()
        .map(|(_, p)| Box::new(pw(p)) as Box<dyn Fn(f64) -> f64 + '_>)
        .collect();
    let traces: Vec<Trace> = keys
        .iter()
        .zip(&fns)
        .map(|((k, _), f)| (*k, f.as_ref()))
        .collect();
    let o = run(cfg, refs, &traces, t_end, 1000, None, &[]);
    check_invariants(&o, "scenario");
    o
}

const S: usize = KEYS[0];
const T: usize = KEYS[1];
const K: usize = KEYS[2];
const P: usize = KEYS[3];
const W: usize = KEYS[4];
const H: usize = KEYS[5];

fn want(v: &[&[usize]]) -> Vec<Vec<usize>> {
    v.iter()
        .map(|s| {
            let mut s = s.to_vec();
            s.sort_unstable();
            s
        })
        .collect()
}

fn sets(o: &Outcome) -> Vec<Vec<usize>> {
    let mut v = o.sets();
    for s in &mut v {
        s.sort_unstable();
    }
    v
}

/// A firm chord: three keys land within 6 ms of each other, held 60 ms, lifted together: one stroke.
#[test]
fn a_firm_chord_is_one_stroke() {
    let o = go(
        &cfg_on(),
        &DEFAULT_REFS,
        &[
            (S, press(10.0, 40.0, 1000.0, 60.0, 100.0)),
            (T, press(13.0, 40.0, 1000.0, 60.0, 100.0)),
            (K, press(16.0, 40.0, 1000.0, 60.0, 100.0)),
        ],
        200.0,
    );
    assert_eq!(sets(&o), want(&[&[S, T, K]]));
}

/// A graze beside a chord: H is brushed (to 35 % of its reach, slowly) while S and T make a stroke. H never got the
/// depth the chord asks of it, so it is not in it, and the trace says what it was asked.
#[test]
fn a_graze_next_to_a_chord_is_not_in_it() {
    let o = go(
        &cfg_on(),
        &DEFAULT_REFS,
        &[
            (S, press(10.0, 40.0, 1000.0, 200.0, 100.0)),
            (T, press(12.0, 40.0, 1000.0, 200.0, 100.0)),
            (
                H,
                vec![
                    (0.0, 0.0),
                    (20.0, 0.0),
                    (50.0, 350.0),
                    (60.0, 350.0),
                    (80.0, 0.0),
                ],
            ),
        ],
        400.0,
    );
    assert_eq!(sets(&o), want(&[&[S, T]]));
    assert!(o.rejects.iter().any(|&(k, h)| k == H && h == how::SHALLOW));
}

/// A light touch that goes deeper than the graze, and is held, beside a firm chord is still not in it: the pulse asks
/// as much of H as of the lightest key it holds, which is a regular press. A light touch alone is nothing.
#[test]
fn a_lone_light_touch_beside_a_firm_chord_is_not_coherent_but_a_gentle_chord_is() {
    let touch = vec![
        (0.0, 0.0),
        (20.0, 0.0),
        (45.0, 650.0),
        (300.0, 650.0),
        (320.0, 0.0),
    ];
    let o = go(
        &cfg_on(),
        &DEFAULT_REFS,
        &[
            (S, press(10.0, 40.0, 1000.0, 200.0, 100.0)),
            (T, press(12.0, 40.0, 1000.0, 200.0, 100.0)),
            (H, touch.clone()),
        ],
        500.0,
    );
    assert_eq!(sets(&o), want(&[&[S, T]]), "65 % beside a firm chord");
    // the same depth with nothing else going on: a touch
    let o = go(&cfg_on(), &DEFAULT_REFS, &[(H, touch.clone())], 500.0);
    assert!(o.strokes.is_empty());
    // three keys all at 65 % held together add up to more than a regular press: a gentle chord, one stroke
    let gentle = |t0: f64| {
        vec![
            (0.0, 0.0),
            (t0, 0.0),
            (t0 + 25.0, 650.0),
            (t0 + 200.0, 650.0),
            (t0 + 220.0, 0.0),
        ]
    };
    let o = go(
        &cfg_on(),
        &DEFAULT_REFS,
        &[(S, gentle(10.0)), (T, gentle(12.0)), (K, gentle(15.0))],
        500.0,
    );
    assert_eq!(sets(&o), want(&[&[S, T, K]]));
    // a gentle chord and a lone touch lighter than the chord: the touch is out
    let o = go(
        &cfg_on(),
        &DEFAULT_REFS,
        &[
            (S, gentle(10.0)),
            (T, gentle(12.0)),
            (K, gentle(15.0)),
            (
                H,
                vec![
                    (0.0, 0.0),
                    (20.0, 0.0),
                    (45.0, 450.0),
                    (300.0, 450.0),
                    (320.0, 0.0),
                ],
            ),
        ],
        500.0,
    );
    assert_eq!(sets(&o), want(&[&[S, T, K]]));
}

/// A slow press: the owner's presses are not penalised for being slow. A press at a tenth of the usual speed that
/// reaches the regular depth is a stroke, at any speed, and the same shallow press that stops short is not, at any speed.
#[test]
fn a_very_slow_press_that_reaches_regular_depth_is_a_stroke() {
    for v in [0.5, 2.0, 5.0, 40.0, 100.0] {
        let o = go(
            &cfg_on(),
            &DEFAULT_REFS,
            &[(S, press(10.0, v, 1000.0, 200.0, 100.0))],
            10.0 + 1000.0 / v + 400.0,
        );
        assert_eq!(sets(&o), want(&[&[S]]), "speed {v}");
        let o = go(
            &cfg_on(),
            &DEFAULT_REFS,
            &[(S, press(10.0, v, 700.0, 200.0, 100.0))],
            10.0 + 1000.0 / v + 400.0,
        );
        assert!(o.strokes.is_empty(), "stops short at speed {v}");
    }
}

/// A stretch key: T's finger reaches only 70 % of the travel. With the key's reach measured at 70 it has reached its
/// regular depth: it arrived, at any speed. With the reach left at 100 the same press is short of it.
#[test]
fn a_stretch_key_at_its_own_reach_is_in_and_the_same_press_at_a_full_reach_is_not() {
    let keys = [
        (S, press(10.0, 40.0, 1000.0, 600.0, 100.0)),
        (T, press(12.0, 10.0, 700.0, 100.0, 100.0)),
    ];
    let mut cfg = cfg_on();
    cfg.reach[T] = 70;
    assert_eq!(
        sets(&go(&cfg, &DEFAULT_REFS, &keys, 900.0)),
        want(&[&[S, T]])
    );
    let o = go(&cfg_on(), &DEFAULT_REFS, &keys, 900.0);
    assert_eq!(sets(&o), want(&[&[S]]));
    assert!(o.rejects.iter().any(|&(k, h)| k == T && h == how::SHALLOW));
}

/// A roll: S is down and lifts away, and only then does T land. Two strokes, in that order.
#[test]
fn a_roll_where_the_next_key_lands_after_the_last_one_lifted_is_two_strokes() {
    let o = go(
        &cfg_on(),
        &DEFAULT_REFS,
        &[
            (S, press(10.0, 40.0, 1000.0, 20.0, 100.0)),
            (T, press(60.0, 40.0, 1000.0, 20.0, 100.0)),
        ],
        200.0,
    );
    assert_eq!(sets(&o), want(&[&[S], &[T]]));
}

/// The same roll at a tenth of the speed and at ten times the speed: the same.
#[test]
fn a_slow_roll_is_read_like_a_fast_roll() {
    for s in [0.1, 1.0, 10.0] {
        let t = |t0: f64| press(t0 * s, 40.0 / s, 1000.0, 20.0 * s, 100.0 / s);
        let o = go(
            &cfg_on(),
            &DEFAULT_REFS,
            &[(S, t(10.0)), (T, t(70.0))],
            400.0 * s,
        );
        assert_eq!(sets(&o), want(&[&[S], &[T]]), "x{s}");
    }
}

/// T lands while S is held: a chord, however long after S.
#[test]
fn a_key_landing_while_the_other_is_held_joins_it_however_late() {
    let o = go(
        &cfg_on(),
        &DEFAULT_REFS,
        &[
            (S, press(10.0, 40.0, 1000.0, 700.0, 100.0)),
            (T, press(400.0, 40.0, 1000.0, 200.0, 100.0)),
        ],
        1000.0,
    );
    assert_eq!(sets(&o), want(&[&[S, T]]), "a slow chord is one stroke");
}

/// The bottom-out bounce: S bottoms and rebounds 5.5 % of the travel for about 1 ms. That is a fall of less than the
/// settling margin (60), so S is staying and T, landing afterwards, joins.
#[test]
fn a_bottom_out_bounce_is_not_a_release() {
    let o = go(
        &cfg_on(),
        &DEFAULT_REFS,
        &[
            (
                S,
                vec![
                    (0.0, 0.0),
                    (10.0, 0.0),
                    (35.0, 1000.0),
                    (50.0, 1000.0),
                    (50.5, 945.0),
                    (51.0, 1000.0),
                    (200.0, 1000.0),
                    (210.0, 0.0),
                ],
            ),
            (T, press(100.0, 40.0, 1000.0, 50.0, 100.0)),
        ],
        300.0,
    );
    assert_eq!(sets(&o), want(&[&[S, T]]));
}

/// A hesitating finger: S eases off by 4 % and comes back, then T lands: staying, so T joins. Eased off by 10 % and left
/// there (a controlled lift past the margin): T lands after the seal and is the next stroke.
#[test]
fn a_hesitating_finger_stays_and_a_controlled_lift_leaves() {
    let case = |dip: f64, back: bool| {
        let mut p = vec![
            (0.0, 0.0),
            (10.0, 0.0),
            (35.0, 1000.0),
            (60.0, 1000.0),
            (80.0, 1000.0 - dip),
        ];
        if back {
            p.push((100.0, 1000.0));
        } else {
            p.push((100.0, 1000.0 - dip));
        }
        p.extend([(300.0, p[p.len() - 1].1), (310.0, 0.0)]);
        go(
            &cfg_on(),
            &DEFAULT_REFS,
            &[(S, p), (T, press(75.0, 40.0, 1000.0, 50.0, 100.0))],
            400.0,
        )
    };
    assert_eq!(
        sets(&case(40.0, true)),
        want(&[&[S, T]]),
        "4 % is hesitation"
    );
    assert_eq!(
        sets(&case(100.0, false)),
        want(&[&[S], &[T]]),
        "10 % is leaving"
    );
}

/// An early tap: S is held, T tapped and let go, K lands after T's lift while S is still down. The stroke {S, T} is
/// sealed when its weight has let go (T gone, S starting); K is the next stroke. DEFENSIBLE ALTERNATIVES: S alone, T alone
/// and K alone; or S carried into K's stroke. The rule never reuses a key and needs no clock.
#[test]
fn an_early_tap_does_not_split_a_chord_of_three_but_seals_a_pair() {
    let o = go(
        &cfg_on(),
        &DEFAULT_REFS,
        &[
            (S, press(10.0, 40.0, 1000.0, 300.0, 100.0)),
            (T, press(10.0, 40.0, 1000.0, 300.0, 100.0)),
            (K, press(12.0, 40.0, 1000.0, 15.0, 100.0)),
        ],
        500.0,
    );
    // K let go early while two thirds of the hand holds: nothing is sealed until S and T go: one stroke of three
    assert_eq!(sets(&o), want(&[&[S, T, K]]));
}

/// The hand's own shake sets the margin: S lands, overshoots to the bottom and relaxes 10 % onto its plateau. On a key
/// whose held-down noise was measured at 6 (a steady bottom) that relaxation is more than the key's noise and the
/// settling of a held key: it is taken for a lift, and T, landing later, is a second stroke. On a key whose bottom
/// wobbles by 60 when leaned on (a heavy or shaky hand: measured) the same relaxation is inside what that hand does
/// anyway: staying, and T joins. Nothing is set by hand: the difference between the hands is in the measured frame.
#[test]
fn the_measured_held_down_noise_sets_the_margin() {
    let keys = [
        (
            S,
            vec![
                (0.0, 0.0),
                (10.0, 0.0),
                (35.0, 1000.0),
                (40.0, 1000.0),
                (60.0, 900.0),
                (300.0, 900.0),
                (310.0, 0.0),
            ],
        ),
        (T, press(100.0, 40.0, 1000.0, 50.0, 100.0)),
    ];
    let steady = frame_of(&[1.0], 100, 2, 6);
    assert_eq!(
        sets(&go(&steady.cfg, &steady.refs, &keys, 400.0)),
        want(&[&[S], &[T]])
    );
    let shaky = frame_of(&[1.0], 100, 20, 60);
    assert_eq!(
        sets(&go(&shaky.cfg, &shaky.refs, &keys, 400.0)),
        want(&[&[S, T]])
    );
}

/// The join key (`+`) is a holder: it arrives and departs on its own and is never part of a stroke.
#[test]
fn the_join_key_is_never_in_a_stroke() {
    let o = go(
        &cfg_on(),
        &DEFAULT_REFS,
        &[
            (JOIN_KEY, press(5.0, 40.0, 1000.0, 400.0, 100.0)),
            (S, press(40.0, 40.0, 1000.0, 40.0, 100.0)),
            (T, press(200.0, 40.0, 1000.0, 40.0, 100.0)),
        ],
        600.0,
    );
    assert_eq!(sets(&o), want(&[&[S], &[T]]));
}

/// Beginner and elite typist, the same order of events, very different speed, force and noise: the same strokes.
#[test]
fn a_beginner_and_an_elite_typist_get_the_same_strokes_for_the_same_order() {
    let order = [0usize, 1, 0, 2, 1, 2];
    let elite = {
        let f = frame_of(&[1.0], 100, 2, 4);
        let st = Style {
            gap: 12.0,
            descent: 120.0,
            lift_even: 120.0,
            lift_odd: 90.0,
        };
        let specs = specs_for(&f, &order, st);
        (
            run_specs(&f, &specs, t_end_for(3, st), 1, None),
            oracle(&f, &specs, t_end_for(3, st)),
        )
    };
    let beginner = {
        let f = frame_of(&[0.7], 60, 10, 50);
        let st = Style {
            gap: 400.0,
            descent: 6.0,
            lift_even: 3.0,
            lift_odd: 3.0,
        };
        let specs = specs_for(&f, &order, st);
        let amps = vec![(10u16, 50u16); NUM_KEYS];
        (
            run_specs(&f, &specs, t_end_for(3, st), 1, Some((&amps, 99))),
            oracle(&f, &specs, t_end_for(3, st)),
        )
    };
    assert_eq!(to_positions(&elite.0), elite.1);
    assert_eq!(to_positions(&beginner.0), beginner.1);
    assert_eq!(elite.1, beginner.1, "the same order, the same strokes");
    check_invariants(&elite.0, "elite");
    check_invariants(&beginner.0, "beginner");
}

// ---------------------------------------------------------------------------------------------------------------
// Sweeps: one parameter at a time, one clean boundary at the place the reasoning predicts

/// The sequence of a boolean along a sweep flips at most once (no flip-flop); returns the index of the first change.
fn single_flip(seq: &[bool]) -> Option<usize> {
    let flips = seq.windows(2).filter(|w| w[0] != w[1]).count();
    assert!(
        flips <= 1,
        "the decision flips {flips} times along the sweep: {seq:?}"
    );
    seq.windows(2).position(|w| w[0] != w[1]).map(|i| i + 1)
}

/// Whether H (the last key) is in the first stroke.
fn joined(o: &Outcome) -> bool {
    o.strokes.first().is_some_and(|s| s.0.contains(&H))
}

/// The first scan at which the weighted release of `members` (weight, depth at t) reaches one half, computed on the
/// exact traces.
fn first_half_scan(
    members: &[(u64, &dyn Fn(f64) -> f64)],
    margin: u64,
    t_end: f64,
) -> Option<usize> {
    let mut peaks = vec![0.0f64; members.len()];
    for n in 0..(t_end * 1000.0 / f64::from(STEP_US)) as usize {
        let t = n as f64 * f64::from(STEP_US) / 1000.0;
        let (mut num, mut den) = (0u64, 0u64);
        for (i, (q, f)) in members.iter().enumerate() {
            let d = f(t).round().clamp(0.0, 1000.0);
            peaks[i] = peaks[i].max(d);
            let fall = ((peaks[i] - d) as u64).saturating_sub(2);
            let c = if d as u64 + 2 <= 200 && peaks[i] > 200.0 {
                1000
            } else {
                fall * 1000 / (fall + margin)
            };
            num += q * c;
            den += q;
        }
        if num * 2 >= den * 1000 {
            return Some(n);
        }
    }
    None
}

/// (A) How fast S lifts, with T landing 2 ms after S starts to lift. S alone is sealed when it has fallen by its margin
/// (60), which takes 60 / v ms; T is in the stroke if it has arrived by then. The boundary is at v = 30 per ms.
#[test]
fn sweep_how_fast_the_only_key_lifts() {
    let t_h = 100.0 + 2.0;
    let mut seq = Vec::new();
    let mut seal_scans = Vec::new();
    for v in 1..=100 {
        let v = f64::from(v);
        let s = vec![
            (0.0, 0.0),
            (10.0, 0.0),
            (35.0, 1000.0),
            (100.0, 1000.0),
            (100.0 + 1000.0 / v, 0.0),
        ];
        let start = t_h - 918.0 / 40.0;
        let h = vec![
            (0.0, 0.0),
            (start, 0.0),
            (start + 25.0, 1000.0),
            (1700.0, 1000.0),
            (1720.0, 0.0),
        ];
        let o = go(&cfg_on(), &DEFAULT_REFS, &[(S, s), (H, h)], 1800.0);
        assert!(o.max_score < 500);
        seq.push(joined(&o));
        seal_scans.push(o.strokes[0].1);
    }
    let flip = single_flip(&seq).expect("a boundary");
    // seq[0] is v = 1: joined; the boundary index is the first v (minus 1) that splits
    assert!(seq[0] && !seq[99]);
    assert!(
        (28..=32).contains(&(flip + 1)),
        "boundary at v = {}",
        flip + 1
    );
    // the seal never comes later for a faster lift
    assert!(seal_scans.windows(2).all(|w| w[0] >= w[1]));
}

/// (B) How much of a chord of four lifts, all together, by `x` and stays: the stroke is sealed when the share of the
/// stroke that has let go reaches a half, which is when x / (x + margin) reaches one half: x = 60. A fifth key landing
/// after that is the next stroke, before it joins.
#[test]
fn sweep_how_far_a_whole_chord_lifts() {
    let mut seq = Vec::new();
    for x in 0..=120 {
        let x = f64::from(x);
        let fall = |t0: f64| {
            vec![
                (0.0, 0.0),
                (t0, 0.0),
                (t0 + 25.0, 1000.0),
                (100.0, 1000.0),
                (100.0 + x / 20.0, 1000.0 - x),
                (1500.0, 1000.0 - x),
                (1520.0, 0.0),
            ]
        };
        let keys = [
            (S, fall(10.0)),
            (T, fall(11.0)),
            (K, fall(12.0)),
            (P, fall(13.0)),
            (H, press(300.0, 40.0, 1000.0, 600.0, 100.0)),
        ];
        let o = go(&cfg_on(), &DEFAULT_REFS, &keys, 1800.0);
        assert!(o.max_score < 500);
        seq.push(joined(&o));
    }
    let flip = single_flip(&seq).expect("a boundary");
    assert_eq!(
        flip, 62,
        "the boundary is at a fall of one margin beyond the noise guard of 2"
    );
}

/// (D) How many of four keys let go (the others are held): the stroke is sealed when their weight is half of the hand's,
/// which with a full lift (back at rest: all of it let go) is one per lifted key: two of four is exactly a half. A fifth
/// key landing afterwards joins when none or one lifted and starts the next stroke when two, three or four did.
#[test]
fn sweep_how_many_of_four_let_go() {
    let held = |t0: f64| {
        vec![
            (0.0, 0.0),
            (t0, 0.0),
            (t0 + 25.0, 1000.0),
            (1500.0, 1000.0),
            (1520.0, 0.0),
        ]
    };
    let lifted = |t0: f64| {
        vec![
            (0.0, 0.0),
            (t0, 0.0),
            (t0 + 25.0, 1000.0),
            (100.0, 1000.0),
            (110.0, 0.0),
        ]
    };
    let mut seq = Vec::new();
    for l in 0..=4 {
        let ks = [S, T, K, P];
        let keys: Vec<(usize, Vec<(f64, f64)>)> = ks
            .iter()
            .enumerate()
            .map(|(i, &k)| {
                (
                    k,
                    if i < l {
                        lifted(10.0 + i as f64)
                    } else {
                        held(10.0 + i as f64)
                    },
                )
            })
            .chain([(H, press(200.0, 40.0, 1000.0, 600.0, 100.0))])
            .collect();
        let o = go(&cfg_on(), &DEFAULT_REFS, &keys, 1800.0);
        seq.push(joined(&o));
        if l >= 1 {
            // liveness: the stroke is sealed within one scan of the lifted share's reaching a half on the exact traces
            let fns: Vec<Box<dyn Fn(f64) -> f64>> = keys[..4]
                .iter()
                .map(|(_, p)| {
                    let p = p.clone();
                    Box::new(move |t| pw(&p)(t)) as Box<dyn Fn(f64) -> f64>
                })
                .collect();
            let members: Vec<(u64, &dyn Fn(f64) -> f64)> =
                fns.iter().map(|f| (1000u64, f.as_ref())).collect();
            if let Some(n) = first_half_scan(&members, 60, 150.0) {
                assert!(
                    o.strokes[0].1 <= n + 2,
                    "sealed at scan {} but half was reached at {n}",
                    o.strokes[0].1
                );
                assert!(o.strokes[0].1 + 2 >= n, "sealed early");
            } else {
                assert!(joined(&o), "never reached half and yet split");
            }
        }
    }
    // l = 0: nobody lifted; 1: a quarter: joined. 2: a half, 3, 4: split.
    assert_eq!(seq, vec![true, true, false, false, false]);
}

/// (a) How much of the stroke's weight is still held: one firm key lifts away fully, two lighter keys (engagement q) stay
/// held; a fifth key lands later. The firm key's release is 1 once it is back at rest; the stroke is sealed when 1 / (1 + 2q) reaches a
/// half, that is for q up to one half: a light key is half a key, a firm one a whole one.
#[test]
fn sweep_how_heavy_the_laggards_are() {
    let mut seq = Vec::new();
    let ps: Vec<u32> = (50..=100).map(|p| p * 10).collect();
    for &p in &ps {
        let p = f64::from(p);
        let light = |t0: f64| {
            vec![
                (0.0, 0.0),
                (t0, 0.0),
                (t0 + p / 40.0, p),
                (1500.0, p),
                (1520.0, 0.0),
            ]
        };
        let keys = [
            (S, press(10.0, 40.0, 1000.0, 60.0, 20.0)),
            (T, light(11.0)),
            (K, light(12.0)),
            (H, press(300.0, 40.0, 1000.0, 600.0, 100.0)),
        ];
        let o = go(&cfg_on(), &DEFAULT_REFS, &keys, 1800.0);
        assert!(o.max_score < 500);
        seq.push(joined(&o));
    }
    let flip = single_flip(&seq).expect("a boundary");
    let p_at_flip = f64::from(ps[flip]);
    // q = (p - lo) / (regular - lo) with lo = 200, regular = 998; the stroke waits while 943 / (1000 + 2 q) < 500
    let q = 1000.0 * (p_at_flip - 200.0) / 798.0;
    assert!(
        (440.0..=560.0).contains(&q),
        "boundary at peak {p_at_flip}: q = {q}"
    );
}

/// (b) How fast the laggard eases back: A lifts away at once, B eases back at r per ms (by distance, not by speed),
/// C holds, and H lands 6 ms later. The stroke is sealed when (c_A + c_B) / 3 reaches a half, which for these numbers is
/// B's fall of about 87 units after 6 ms: r of about 14.5 per ms. Below it H joins, above it H starts the next stroke
/// and the laggards are ghosts of the first.
#[test]
fn sweep_how_fast_the_laggard_eases_back() {
    let mut seq = Vec::new();
    let mut ghost_ok = true;
    for r in 1..=100 {
        let r = f64::from(r);
        let held = |t0: f64| {
            vec![
                (0.0, 0.0),
                (t0, 0.0),
                (t0 + 25.0, 1000.0),
                (1500.0, 1000.0),
                (1520.0, 0.0),
            ]
        };
        let a = vec![
            (0.0, 0.0),
            (10.0, 0.0),
            (35.0, 1000.0),
            (100.0, 1000.0),
            (110.0, 0.0),
        ];
        let b = vec![
            (0.0, 0.0),
            (11.0, 0.0),
            (36.0, 1000.0),
            (100.0, 1000.0),
            (100.0 + 1000.0 / r, 0.0),
        ];
        let h_start = 106.0 - 918.0 / 40.0;
        let h = vec![
            (0.0, 0.0),
            (h_start, 0.0),
            (h_start + 25.0, 1000.0),
            (1700.0, 1000.0),
            (1720.0, 0.0),
        ];
        let o = go(
            &cfg_on(),
            &DEFAULT_REFS,
            &[(S, a), (T, b), (K, held(12.0)), (H, h)],
            1800.0,
        );
        assert!(o.max_score < 500);
        seq.push(joined(&o));
        // the laggard K is in the first stroke and in no other
        ghost_ok &= o.strokes.iter().filter(|s| s.0.contains(&K)).count() == 1
            && o.strokes[0].0.contains(&K);
        // no hostage: the stroke is out long before the laggard lets go
        if !joined(&o) {
            assert!(
                o.strokes[0].1 as f64 * 0.125 < 100.0 + 1000.0 / r + 60.0,
                "r = {r}"
            );
        }
    }
    assert!(ghost_ok);
    let flip = single_flip(&seq).expect("a boundary");
    assert!(
        (12..=17).contains(&(flip + 1)),
        "boundary at r = {}",
        flip + 1
    );
}

/// (c) The speed of the new arrival: S lifts at 20 per ms from 100 ms and is sealed at 103 ms. H presses at v per ms,
/// starting at 80 ms; it arrives (at its regular depth less the stopping distance it still has to cover, 2 ms of its
/// speed) at 80 + (998 - 2 v) / v ms: before 103 for a fast press (it joins), after for a slow one. The boundary is at
/// v of about 40 per ms, and nothing is turned away for being slow: the slow ones start the next stroke.
#[test]
fn sweep_how_fast_the_new_key_arrives() {
    let mut seq = Vec::new();
    for v in (5..=200).step_by(1) {
        let v = f64::from(v);
        let s = vec![
            (0.0, 0.0),
            (10.0, 0.0),
            (35.0, 1000.0),
            (100.0, 1000.0),
            (150.0, 0.0),
        ];
        let h = press(80.0, v, 1000.0, 600.0, 100.0);
        let o = go(
            &cfg_on(),
            &DEFAULT_REFS,
            &[(S, s), (H, h)],
            900.0 + 1000.0 / v,
        );
        seq.push(joined(&o));
        // every H press is in some stroke
        assert!(o.sets().iter().any(|s| s.contains(&H)), "v = {v}");
    }
    let flip = single_flip(&seq).expect("a boundary");
    assert!(
        (36..=44).contains(&(flip + 5)),
        "boundary at v = {}",
        flip + 5
    );
}

/// (c') The depth of the new arrival: a press at 40 per ms stops at p. It arrives if its regular depth less the stopping
/// distance it still covers (80 units at 40 per ms) is reached: p of about 918. A press at 4 per ms covers 8: p of about
/// 990. Slower never needs more than the regular depth.
#[test]
fn sweep_how_deep_the_arrival_gets() {
    for (v, expect) in [(40.0, 918.0), (4.0, 990.0)] {
        let mut seq = Vec::new();
        let ps: Vec<u32> = (800..=1000).step_by(2).collect();
        for &p in &ps {
            let p = f64::from(p);
            let o = go(
                &cfg_on(),
                &DEFAULT_REFS,
                &[(S, press(10.0, v, p, 300.0, 100.0))],
                600.0 + p / v,
            );
            seq.push(!o.strokes.is_empty());
        }
        let flip = single_flip(&seq).expect("a boundary");
        let at = f64::from(ps[flip]);
        assert!(
            (at - expect).abs() <= 14.0,
            "speed {v}: boundary at {at}, expected {expect}"
        );
    }
}

/// (G) The size of the noise on a held key: noise of peak-to-peak A on a plateau, in a frame whose held-down noise was
/// measured at 20: the guard against it is 2 x 20 + 2 = 42 and the margin 60, so a fall of 102 is the first that counts:
/// never a stroke end below that, an end for sure well above it, once.
#[test]
fn sweep_how_big_the_noise_on_a_held_key_is() {
    let f = frame_of(&[1.0], 100, 0, 20);
    let plateau = |t: f64| pw(&[(0.0, 0.0), (20.0, 0.0), (45.0, 1000.0), (4000.0, 1000.0)])(t);
    let traces: Vec<Trace> = vec![(KEYS[0], &plateau as &dyn Fn(f64) -> f64)];
    let mut sealed_at = None;
    for a in (0..=120).step_by(5) {
        let mut any = false;
        let mut all = true;
        for seed in 1..=4u64 {
            let amps = vec![(0u16, a as u16); NUM_KEYS];
            let o = run(
                &f.cfg,
                &f.refs,
                &traces,
                3000.0,
                0,
                Some((&amps, seed)),
                &[],
            );
            any |= !o.strokes.is_empty();
            all &= !o.strokes.is_empty();
        }
        if a <= 95 {
            assert!(!any, "noise {a} sealed a held key");
        }
        if a >= 125 {
            assert!(all, "noise {a} did not seal in 3 s");
        }
        if any && sealed_at.is_none() {
            sealed_at = Some(a);
        }
        if sealed_at.is_some() && a >= 125 {
            assert!(any);
        }
    }
    assert!(
        sealed_at.unwrap() >= 100,
        "the noise guard and one margin: {sealed_at:?}"
    );
}

/// (H) The spring against the lift: with a large settling (a margin of 400) a lift at 40 per ms is a controlled one for a
/// stiff spring (it takes the whole margin to count) and a let-go for a weak one (it is falling at the knee speed of
/// its spring, so it counts after the speed window). One boundary, at a spring of 40 / 0.7 = 57.
#[test]
fn sweep_the_spring_against_the_lift() {
    let mut falls = Vec::new();
    for spring in (30..=200).step_by(2) {
        let mut refs = DEFAULT_REFS;
        refs[S].spring = spring as u8;
        set_tuning(Tuning {
            settle_pm: 400,
            ..Tuning::FROZEN
        });
        let cfg = cfg_on();
        let p = vec![
            (0.0, 0.0),
            (10.0, 0.0),
            (35.0, 1000.0),
            (100.0, 1000.0),
            (125.0, 0.0),
        ];
        let o = go(&cfg, &refs, &[(S, p)], 400.0);
        let ms = o.strokes[0].1 as f64 * 0.125 - 100.0;
        falls.push((spring, ms * 40.0));
    }
    assert!(
        falls.windows(2).all(|w| w[0].1 <= w[1].1 + 1e-9),
        "seal fall is not monotone in the spring: {falls:?}"
    );
    let controlled = falls
        .iter()
        .filter(|f| f.1 >= 380.0)
        .map(|f| f.0)
        .min()
        .unwrap();
    assert!(
        (52..=64).contains(&controlled),
        "boundary at spring {controlled}"
    );
    assert!(
        falls[0].1 < 250.0,
        "a weak spring: sealed on speed alone, after {} units",
        falls[0].1
    );
}

// ---------------------------------------------------------------------------------------------------------------
// Continuity, unanimity, liveness, ghosts, explain

/// Noise inside the held-down band moves the release score by no more than the bound the formulas give: a fall error
/// of d changes `fall / (fall + margin)` by at most d / margin, a speed error of d over the 2 ms window changes
/// `v / (v + knee)` by at most (d / 2 ms) / knee.
#[test]
fn the_score_moves_by_no_more_than_the_noise_allows() {
    let held = 12u16;
    let f = frame_of(&[1.0], 100, 0, held);
    let key = |t0: f64| {
        vec![
            (0.0, 0.0),
            (t0, 0.0),
            (t0 + 25.0, 1000.0),
            (100.0, 1000.0),
            (140.0, 960.0),
            (400.0, 960.0),
            (410.0, 0.0),
        ]
    };
    let ks = [(S, key(10.0)), (T, key(11.0)), (K, key(12.0))];
    let fns: Vec<Box<dyn Fn(f64) -> f64 + '_>> = ks
        .iter()
        .map(|(_, p)| Box::new(pw(p)) as Box<dyn Fn(f64) -> f64 + '_>)
        .collect();
    let traces: Vec<Trace> = ks
        .iter()
        .zip(&fns)
        .map(|((k, _), f)| (*k, f.as_ref()))
        .collect();
    let clean = run(&f.cfg, &f.refs, &traces, 300.0, 0, None, &[]);
    let amps = vec![(0u16, held); NUM_KEYS];
    let lv = lv(&f.cfg, &f.refs[S], S);
    let by_depth = 1000.0 * f64::from(held) / f64::from(lv.margin);
    let by_speed = 1000.0 * (f64::from(held) / 2.0) / 70.0 / 1.0;
    let bound = by_depth.max(by_speed) + 10.0;
    let mut worst = 0.0f64;
    for seed in 1..=6u64 {
        let noisy = run(&f.cfg, &f.refs, &traces, 300.0, 0, Some((&amps, seed)), &[]);
        for (a, b) in clean.scores.iter().zip(&noisy.scores) {
            worst = worst.max((f64::from(*a) - f64::from(*b)).abs());
        }
    }
    assert!(worst <= bound, "score moved by {worst}, bound {bound}");
    assert!(worst > 0.0, "the score does depend on the depth");
}

/// A chord whose keys behave alike is that chord at any lift speed and any number of keys; one early finger or one late
/// finger does not split it.
#[test]
fn a_unanimous_chord_is_that_chord_and_one_early_or_late_finger_does_not_split_it() {
    let cfg = cfg_on();
    for n in 2..=6usize {
        for v in [3.0, 10.0, 30.0, 60.0, 100.0] {
            let keys: Vec<(usize, Vec<(f64, f64)>)> = (0..n)
                .map(|i| {
                    (
                        KEYS[i],
                        press(10.0 + i as f64 * 2.0, 40.0, 1000.0, 100.0, v),
                    )
                })
                .collect();
            let o = go(&cfg, &DEFAULT_REFS, &keys, 300.0 + 1000.0 / v);
            assert_eq!(o.strokes.len(), 1, "n = {n} lifting at {v}: {:?}", o.sets());
            assert_eq!(o.strokes[0].0.len(), n);
        }
    }
    // one early finger (lifts 5 to 60 ms before the others) in chords of 3 to 6
    for n in 3..=6usize {
        for early in [5.0, 20.0, 60.0] {
            let keys: Vec<(usize, Vec<(f64, f64)>)> = (0..n)
                .map(|i| {
                    let hold = if i == 0 { 100.0 - early } else { 100.0 };
                    (
                        KEYS[i],
                        press(10.0 + i as f64 * 2.0, 40.0, 1000.0, hold, 100.0),
                    )
                })
                .collect();
            let o = go(&cfg, &DEFAULT_REFS, &keys, 500.0);
            assert_eq!(
                sets(&o),
                want(&[&KEYS[..n]]),
                "n = {n}, one finger {early} ms early"
            );
        }
    }
    // one late finger: lands while the others are held
    for n in 3..=6usize {
        for late in [5.0, 30.0, 70.0] {
            let keys: Vec<(usize, Vec<(f64, f64)>)> = (0..n)
                .map(|i| {
                    let t0 = if i == 0 {
                        10.0 + late
                    } else {
                        10.0 + i as f64 * 2.0
                    };
                    (
                        KEYS[i],
                        press(
                            t0,
                            40.0,
                            1000.0,
                            200.0 - if i == 0 { late } else { 0.0 },
                            100.0,
                        ),
                    )
                })
                .collect();
            let o = go(&cfg, &DEFAULT_REFS, &keys, 600.0);
            assert_eq!(
                sets(&o),
                want(&[&KEYS[..n]]),
                "n = {n}, one finger {late} ms late"
            );
        }
    }
}

/// The stagnating laggard: a stroke of four, three let go and one lingers for a second while new keys roll in. The
/// stroke is sent within a scan or two of the weight having left, the laggard is in it and in no later stroke, and the
/// next keys make their own strokes.
#[test]
fn a_lingering_finger_does_not_hold_the_stroke_hostage_or_chain_the_next_one() {
    let lift = |t0: f64| press(t0, 40.0, 1000.0, 60.0 - (t0 - 10.0), 100.0);
    let keys = [
        (S, lift(10.0)),
        (T, lift(11.0)),
        (K, lift(12.0)),
        (P, press(13.0, 40.0, 1000.0, 1500.0, 100.0)), // the laggard
        (W, press(150.0, 40.0, 1000.0, 40.0, 100.0)),
        (H, press(260.0, 40.0, 1000.0, 40.0, 100.0)),
    ];
    let o = go(&cfg_on(), &DEFAULT_REFS, &keys, 2400.0);
    assert_eq!(sets(&o), want(&[&[S, T, K, P], &[W], &[H]]));
    let first = o.strokes[0].1 as f64 * 0.125;
    assert!(
        first < 120.0,
        "the stroke was sent at {first} ms with a laggard held for 1.5 s"
    );
    assert_eq!(
        o.strokes.iter().filter(|s| s.0.contains(&P)).count(),
        1,
        "the laggard is in one stroke only"
    );
    // and by the weights: the three let-go keys are 3/4 of the hand, past one half long before they are fully up
    let tr = &o.traces[0];
    assert!(tr.z >= 500 && tr.z < 1000);
}

/// Every decision can be explained: the stroke's trace has the release score that sealed it and, per key, how it arrived,
/// how deep it got, what was asked of it and how far it had let go.
#[test]
fn every_stroke_can_be_explained() {
    let o = go(
        &cfg_on(),
        &DEFAULT_REFS,
        &[
            (S, press(10.0, 40.0, 1000.0, 60.0, 100.0)),
            (T, press(12.0, 40.0, 1000.0, 60.0, 100.0)),
            (
                H,
                vec![
                    (0.0, 0.0),
                    (20.0, 0.0),
                    (50.0, 350.0),
                    (60.0, 350.0),
                    (80.0, 0.0),
                ],
            ),
        ],
        300.0,
    );
    let tr = o.traces[0];
    let mut text = format!("Z = {} / 1000 (sealed at 500)", tr.z);
    for e in &tr.keys[..tr.n as usize] {
        text.push_str(&format!(
            "; key {} how {} deepest {} asked {} let go {}",
            e.key, e.how, e.peak, e.ask, e.release
        ));
    }
    assert!(tr.z >= 500, "{text}");
    assert_eq!(tr.n, 2);
    for e in &tr.keys[..2] {
        assert!(e.how == how::DEPTH || e.how == how::PROJECTED, "{text}");
        assert!(e.ask >= 900 && e.peak >= 990, "{text}");
        assert!(e.release > 0, "{text}");
    }
    assert_eq!(tr.left, 1);
    let touch = tr.keys[2];
    assert!(
        touch.key as usize == H
            && touch.how == how::SHALLOW
            && touch.ask >= 900
            && touch.peak <= 400,
        "{text} {touch:?}"
    );
}

// ---------------------------------------------------------------------------------------------------------------
// Online against offline

/// Whether two keys were engaged together: at some instant both had arrived and neither had fallen by its margin from
/// its plateau (well engaged, and not in opposite phases: neither lifting).
fn co_engaged(f: &Frame, specs: &[Spec], t_end: f64) -> Vec<Vec<bool>> {
    let fns = fns_of(f, specs);
    let n = specs.len();
    let mut peaks = vec![0.0f64; n];
    let mut m = vec![vec![false; n]; n];
    for s in 0..(t_end * 1000.0 / f64::from(STEP_US)) as usize {
        let t = s as f64 * f64::from(STEP_US) / 1000.0;
        let mut on = vec![false; n];
        for i in 0..n {
            let d = fns[i](t).round().clamp(0.0, 1000.0);
            if t >= specs[i].arrive {
                peaks[i] = peaks[i].max(d);
                let lv = lv(&f.cfg, &f.refs[specs[i].key], specs[i].key);
                on[i] = peaks[i] - d < f64::from(lv.margin);
            }
        }
        for i in 0..n {
            for j in 0..n {
                if on[i] && on[j] {
                    m[i][j] = true;
                }
            }
        }
    }
    m
}

/// Every set partition of `n` keys as a stroke index per key (restricted growth strings): Bell(n) of them.
fn partitions(n: usize) -> Vec<Vec<usize>> {
    fn rec(n: usize, cur: &mut Vec<usize>, max: usize, out: &mut Vec<Vec<usize>>) {
        if cur.len() == n {
            out.push(cur.clone());
            return;
        }
        for g in 0..=max {
            cur.push(g);
            rec(n, cur, if g == max { max + 1 } else { max }, out);
            cur.pop();
        }
    }
    let mut out = Vec::new();
    rec(n, &mut Vec::new(), 0, &mut out);
    out
}

/// The offline objective: pairs that were engaged together should share a stroke, pairs that never were should not (a
/// merge and a split cost the same, one unit a pair). The partition that maximises it, over every set partition.
fn pair_score(p: &[usize], co: &[Vec<bool>]) -> i32 {
    let mut s = 0;
    for i in 0..p.len() {
        for j in i + 1..p.len() {
            let same = p[i] == p[j];
            s += if same == co[i][j] { 1 } else { -1 };
        }
    }
    s
}

fn engine_partition(o: &Outcome, n: usize) -> Vec<usize> {
    let pos = to_positions(o);
    let mut p = vec![usize::MAX; n];
    for (g, s) in pos.iter().enumerate() {
        for &k in s {
            p[k] = g;
        }
    }
    p
}

/// Whether the engine's partition has a ghost overlapping a later stroke: a key of a stroke that was already sent was
/// still engaged when a key of a later stroke arrived.
fn ghost_overlap(p: &[usize], co: &[Vec<bool>]) -> bool {
    (0..p.len()).any(|g| (0..p.len()).any(|x| p[g] < p[x] && co[g][x]))
}

/// ONLINE against OFFLINE. The offline optimum is the best partition of the keys for the whole recording (every set
/// partition tried, pair score above). The online engine has to send a stroke when the hand has let go, before it can
/// know what comes after, so it can fall short of the offline optimum in two situations, and only these:
///
/// 1. a *ghost*: a key still held when its stroke was sent overlaps keys that arrive later, which the offline view
///    would have put in one stroke with it (the future was not known when the stroke had to go);
/// 2. a *slow easer*: a key of the stroke is only partly let go (it eases off) when the next key lands and the rest of
///    the stroke's weight is held, so the stroke is not yet half let go and the new key joins it.
///
/// With only spring-fast lifts (every released key is fully up before the next event) the second cannot happen, and
/// every regret is of the first kind, on every ordering of two, three and four keys. A pair never has regret. (Equally
/// good optima exist, a chain A-B, B-C with A and C never together; the engine picks the earliest.)
#[test]
fn the_online_strokes_are_an_offline_optimum_except_for_ghosts_and_slow_easers() {
    let f = unit_frame();
    let counts = std::cell::Cell::new([0usize; 4]); // checked, regret, regret with a ghost overlap, regret without
    let check = |order: &[usize], st: Style, n: usize, fast_only: bool| {
        let mut c = counts.get();
        let specs = specs_for(&f, order, st);
        let t_end = t_end_for(n, st);
        let o = run_specs(&f, &specs, t_end, 1_000_000, None);
        let co = co_engaged(&f, &specs, t_end);
        let best = partitions(n)
            .iter()
            .map(|p| pair_score(p, &co))
            .max()
            .unwrap();
        let p = engine_partition(&o, n);
        c[0] += 1;
        if pair_score(&p, &co) < best {
            c[1] += 1;
            if ghost_overlap(&p, &co) {
                c[2] += 1;
            } else {
                c[3] += 1;
                assert!(
                    !fast_only,
                    "order {order:?}: regret without a ghost although every lift is fast"
                );
                assert!(n > 2, "a pair has no regret: {order:?}");
            }
        }
        counts.set(c);
    };
    for n in [2usize, 3, 4] {
        for order in &orders(n) {
            check(order, Style::FAST, n, true);
        }
    }
    let fast = counts.get();
    for n in [2usize, 3, 4] {
        for order in &orders(n) {
            check(order, Style::REF, n, false);
        }
    }
    let mut rng = Rng(0x0FF11E);
    for _ in 0..200 {
        let n = rng.range(5, 6) as usize;
        let mut ev: Vec<usize> = (0..n).flat_map(|k| [k, k]).collect();
        for i in (1..ev.len()).rev() {
            ev.swap(i, rng.range(0, i as i64) as usize);
        }
        check(
            &ev,
            Style {
                gap: 20.0 + rng.unit() * 30.0,
                ..Style::REF
            },
            n,
            false,
        );
    }
    let counts = counts.get();
    assert!(counts[0] > 5000);
    assert!(
        fast[1] > 0 && fast[3] == 0,
        "fast lifts: regret only from ghosts ({fast:?})"
    );
    eprintln!(
        "fast lifts: {} orders, {} with regret, all ghost overlaps; mixed lifts and random 5-6 keys: {} traces, {} with regret ({} ghost, {} slow easer)",
        fast[0],
        fast[1],
        counts[0] - fast[0],
        counts[1] - fast[1],
        counts[2] - fast[2],
        counts[3]
    );
}

/// The reasoned table for three keys (fast lifts), the cases that matter. Each row is an order of events
/// (a = arrives, r = lets go, keys A B C) and the strokes the rule gives, with the reason:
///
/// | order | strokes | why |
/// |---|---|---|
/// | aA aB aC rA rB rC | {A B C} | all arrived before anything let go; one finger early is a third of the weight; the stroke is sent when the second lets go |
/// | aA aB aC rA rB rC (A early by a lot) | {A B C} | the same: how early does not matter, only how much weight has left |
/// | aA rA aB rB aC rC | {A} {B} {C} | each is gone before the next lands |
/// | aA aB rA aC rB rC | {A B} {C} | chain roll: A letting go is half of {A B}, so it is sent; C lands after, B is a ghost. DEFENSIBLE ALTERNATIVE: {A} {B C} (B held through C); the offline score ties or prefers it: this is the ghost regret |
/// | aA aB rA rB aC rC | {A B} {C} | a pair, then a key |
/// | aA aB rB aC rC rA | {A B} {C} | a long-held A under later strokes: B's lift is half of {A B}; A is a ghost and joins nothing later. DEFENSIBLE ALTERNATIVES: {A} {B} {C}, or {A B C} |
/// | aA aB rB aC rA rC | {A B} {C} | the same with A let go during C |
#[test]
fn the_triple_table_is_what_the_reasoning_says() {
    let f = unit_frame();
    let cases: [([usize; 6], &[&[usize]]); 6] = [
        ([0, 1, 2, 0, 1, 2], &[&[0, 1, 2]]),
        ([0, 0, 1, 1, 2, 2], &[&[0], &[1], &[2]]),
        ([0, 1, 0, 2, 1, 2], &[&[0, 1], &[2]]),
        ([0, 1, 0, 1, 2, 2], &[&[0, 1], &[2]]),
        ([0, 1, 1, 2, 2, 0], &[&[0, 1], &[2]]),
        ([0, 1, 1, 2, 0, 2], &[&[0, 1], &[2]]),
    ];
    for (order, want) in cases {
        let specs = specs_for(&f, &order, Style::FAST);
        let o = run_specs(&f, &specs, t_end_for(3, Style::FAST), 1, None);
        let want: Vec<Vec<usize>> = want.iter().map(|s| s.to_vec()).collect();
        assert_eq!(to_positions(&o), want, "order {order:?}");
    }
}

/// A pair never has regret against the offline optimum, with fast or slow lifts.
#[test]
fn a_pair_is_always_an_offline_optimum() {
    let f = unit_frame();
    for st in [Style::FAST, Style::REF] {
        for order in &orders(2) {
            let specs = specs_for(&f, order, st);
            let t_end = t_end_for(2, st);
            let o = run_specs(&f, &specs, t_end, 1, None);
            let co = co_engaged(&f, &specs, t_end);
            let best = partitions(2)
                .iter()
                .map(|p| pair_score(p, &co))
                .max()
                .unwrap();
            assert_eq!(
                pair_score(&engine_partition(&o, 2), &co),
                best,
                "pair {order:?}"
            );
        }
    }
}
