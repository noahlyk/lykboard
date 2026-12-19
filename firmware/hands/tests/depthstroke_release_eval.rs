//! v2 against the candidate v3 release evidence on the same depth traces and the same noise draws.
//! Heavy tables are `#[ignore]`d: `cargo test --release -p steno-hands --test depthstroke_release_eval -- --ignored --nocapture
//! --test-threads=1`. Results and what they mean: `firmware/docs/depth-strokes.md`, "v3: evaluated".
#![allow(
    clippy::pedantic,
    clippy::nursery,
    clippy::needless_range_loop,
    clippy::ptr_arg,
    clippy::approx_constant
)]

use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::refs::{DEFAULT_REFS, KeyRefs, Refs};
use steno_common::strokecfg::DepthStrokeCfg;
use steno_hands::capture::StenoMap;
use steno_hands::depthstroke::DepthStroke;
use steno_hands::release::{BANK, H_SEAL, KeyEvidence, Model, pooled, pooled_sum};

const STEP_US: u32 = 125;
const KEYS: [&str; 6] = ["R4C2", "R3C3", "R4C3", "R3C4", "R4C4", "R3C5"];

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn frame(rest: u16, held: u16) -> (DepthStrokeCfg, Refs) {
    let mut cfg = DepthStrokeCfg::OFF;
    cfg.enabled = true;
    cfg.reach = [100; NUM_KEYS];
    let mut refs = DEFAULT_REFS;
    for k in KEYS {
        refs[key_index(k).unwrap()] = KeyRefs {
            noise: rest,
            held,
            spring: 100,
            flags: 1,
        };
    }
    (cfg, refs)
}

/// Noisy depths per scan per key: press (40 per ms) to 1000, held, then lifted linearly at `frac` x spring from
/// `onset_i = t0 + i gap`.
fn depths(
    n: usize,
    frac: f64,
    gap: f64,
    rest: u16,
    held: u16,
    seed: u64,
    t_end: f64,
) -> (Vec<Vec<u16>>, f64) {
    let mut rng = Rng(seed | 1);
    let t0 = 90.0;
    let steps = (t_end * 1000.0 / f64::from(STEP_US)) as usize;
    let mut out = vec![vec![0u16; n]; steps];
    for (s, row) in out.iter_mut().enumerate() {
        let t = s as f64 * f64::from(STEP_US) / 1000.0;
        for i in 0..n {
            let on = t0 + gap * i as f64;
            let up = (40.0 * (t - 10.0 - 2.0 * i as f64)).clamp(0.0, 1000.0);
            let v = if t < on {
                up
            } else {
                (1000.0 - 100.0 * frac * (t - on)).max(0.0)
            };
            let amp = f64::from(if v >= 400.0 { held } else { rest });
            let d = v + (rng.unit() - 0.5) * amp;
            row[i] = d.round().clamp(0.0, 1000.0) as u16;
        }
    }
    (out, t0)
}

/// (v2 seal ms, v3 seal ms) after the first lift onset; None when not sealed in the run.
fn seal_times(
    n: usize,
    frac: f64,
    gap: f64,
    rest: u16,
    held: u16,
    seed: u64,
) -> (Option<f64>, Option<f64>, Option<f64>) {
    let t_end = 90.0 + gap * n as f64 + 1000.0 / (100.0 * frac) + 40.0;
    let (dep, t0) = depths(n, frac, gap, rest, held, seed, t_end);
    let (cfg, refs) = frame(rest, held);
    let map = StenoMap::LYK;
    let idx: Vec<usize> = KEYS[..n].iter().map(|k| key_index(k).unwrap()).collect();
    let mut ds = DepthStroke::new();
    let gh = 2 * held + 2;
    let model = Model::new(held, 100, gh);
    let mut ev: Vec<KeyEvidence> = vec![];
    let (mut v2, mut v3, mut v3s) = (None, None, None);
    let q = vec![1000u16; n];
    for (s, row) in dep.iter().enumerate() {
        let t = s as f64 * f64::from(STEP_US) / 1000.0;
        let mut d = [0u16; NUM_KEYS];
        for i in 0..n {
            d[idx[i]] = row[i];
        }
        ds.step(&cfg, &refs, &map, &d, 1000 + s as u32 * STEP_US);
        if v2.is_none() && ds.take_trace().is_some() {
            v2 = Some(t - t0);
        }
        if t >= 60.0 {
            if ev.is_empty() {
                ev = (0..n).map(|i| KeyEvidence::new(row[i])).collect();
            }
            for i in 0..n {
                ev[i].step(row[i], STEP_US, &model);
            }
            let lo: Vec<i32> = ev.iter().map(|e| e.log_odds(&model)).collect();
            if v3.is_none() && pooled(&lo, &q) >= H_SEAL {
                v3 = Some(t - t0);
            }
            let (sum, thr) = pooled_sum(&lo);
            if v3s.is_none() && sum >= thr {
                v3s = Some(t - t0);
            }
        }
    }
    (v2, v3, v3s)
}

fn median(v: &mut Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    if v.is_empty() {
        f64::NAN
    } else {
        v[v.len() / 2]
    }
}

#[test]
#[ignore]
fn delay_tables() {
    const DRAWS: u64 = 40;
    for (rest, held) in [(2u16, 4u16), (6, 12), (12, 30)] {
        println!("\n== noise rest {rest} held {held} pm p2p ==");
        for gap in [0.0, 3.0] {
            for n in [1usize, 2, 3, 4] {
                print!("gap {gap:>3} ms  n={n}  ");
                for frac in [0.02, 0.05, 0.10, 0.25, 0.50, 1.0] {
                    let (mut a, mut b, mut c, mut miss2, mut miss3) =
                        (vec![], vec![], vec![], 0, 0);
                    for s in 0..DRAWS {
                        let (x, y, z) = seal_times(n, frac, gap, rest, held, 7 + s * 977);
                        match x {
                            Some(x) => a.push(x),
                            None => miss2 += 1,
                        }
                        if let Some(z) = z {
                            c.push(z)
                        }
                        match y {
                            Some(y) => b.push(y),
                            None => miss3 += 1,
                        }
                    }
                    print!(
                        "| {:>3.0}%: {:>6.2}/{:>6.2}/{:>6.2}{}{} ",
                        frac * 100.0,
                        median(&mut a),
                        median(&mut b),
                        median(&mut c),
                        if miss2 > 0 { "!" } else { "" },
                        if miss3 > 0 { "?" } else { "" }
                    );
                }
                println!();
            }
        }
    }
    let _ = BANK;
}

/// Held keys (no lift at all): how many scans reach the seal level. `tremor`: half of the peak to peak is a 10 Hz
/// oscillation (random phase), the rest white noise; the model is told only the total peak to peak, as calibration would.
fn false_seals(n: usize, p2p: u16, tremor: bool, scans: u64, seed: u64) -> (u64, u64) {
    let mut rng = Rng(seed | 1);
    let model = Model::new(p2p, 100, 2 * p2p + 2);
    let q = vec![1000u16; n];
    let ph: Vec<f64> = (0..n).map(|_| rng.unit() * 6.2832).collect();
    let (white, amp) = if tremor {
        (f64::from(p2p) / 2.0, f64::from(p2p) / 4.0)
    } else {
        (f64::from(p2p), 0.0)
    };
    let mut ev: Vec<KeyEvidence> = (0..n).map(|_| KeyEvidence::new(600)).collect();
    let (mut a, mut b) = (0u64, 0u64);
    let mut lo = vec![0i32; n];
    for s in 0..scans {
        let t = s as f64 * 125e-6;
        for i in 0..n {
            let d = 600.0 + (rng.unit() - 0.5) * white + amp * (6.2832 * 10.0 * t + ph[i]).sin();
            ev[i].step(d.round() as u16, STEP_US, &model);
            lo[i] = ev[i].log_odds(&model);
        }
        let mut hit = false;
        if pooled(&lo, &q) >= H_SEAL {
            a += 1;
            hit = true;
        }
        let (sum, thr) = pooled_sum(&lo);
        if sum >= thr {
            b += 1;
            hit = true;
        }
        if hit {
            for e in ev.iter_mut() {
                *e = KeyEvidence::new(600);
            }
        }
    }
    (a, b)
}

#[test]
#[ignore]
fn false_seal_rates() {
    let scans: u64 = std::env::var("SCANS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(50_000_000);
    for (n, p2p, tremor) in [
        (3usize, 4u16, false),
        (3, 12, false),
        (3, 30, false),
        (1, 12, false),
        (3, 30, true),
        (3, 12, true),
    ] {
        let (a, b) = std::thread::scope(|sc| {
            let hs: Vec<_> = (0..4u64)
                .map(|t| sc.spawn(move || false_seals(n, p2p, tremor, scans / 4, 11 + t * 7919)))
                .collect();
            hs.into_iter()
                .map(|h| h.join().unwrap())
                .fold((0, 0), |x, y| (x.0 + y.0, x.1 + y.1))
        });
        println!(
            "n={n} held p2p {p2p:>2} pm tremor={tremor:<5}: scans {scans}  mean-pooled seals {a}  sum-pooled seals {b}"
        );
    }
}

/// v2 on held keys: scans with a stroke open and nothing lifting, noise inside the band.
#[test]
#[ignore]
fn v2_false_seals() {
    let scans: usize = std::env::var("SCANS2")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(4_000_000);
    for (rest, held, tremor) in [
        (2u16, 4u16, false),
        (6, 12, false),
        (12, 30, false),
        (12, 30, true),
    ] {
        let (cfg, refs) = frame(rest, held);
        let map = StenoMap::LYK;
        let idx: Vec<usize> = KEYS[..3].iter().map(|k| key_index(k).unwrap()).collect();
        let mut ds = DepthStroke::new();
        let mut rng = Rng(5);
        let mut seals = 0u64;
        for s in 0..scans {
            let t = s as f64 * 125e-6;
            let mut d = [0u16; NUM_KEYS];
            for (i, &k) in idx.iter().enumerate() {
                let up = (40.0 * (t * 1000.0 - 10.0 - 2.0 * i as f64)).clamp(0.0, 1000.0);
                let (w, a) = if tremor {
                    (f64::from(held) / 2.0, f64::from(held) / 4.0)
                } else {
                    (f64::from(held), 0.0)
                };
                let nz = if up >= 400.0 {
                    (rng.unit() - 0.5) * w + a * (6.2832 * 10.0 * t + i as f64).sin()
                } else {
                    (rng.unit() - 0.5) * f64::from(rest)
                };
                d[k] = (up + nz).round().clamp(0.0, 1000.0) as u16;
            }
            ds.step(
                &cfg,
                &refs,
                &map,
                &d,
                1000u32.wrapping_add(s as u32 * STEP_US),
            );
            while ds.take_trace().is_some() {
                seals += 1;
            }
        }
        println!("v2: rest {rest} held {held} tremor={tremor:<5}: scans {scans}  seals {seals}");
    }
}
