//! A key, its RC filter, the ADC's samples and four ways of deciding that it is pressed: what each costs in time and
//! what it gets wrong (`cargo run --release -p steno-common --example latency_model`).
//!
//! **Simulated, not measured.** The key moves at a constant speed (slow 0.05 m/s, normal 0.3, fast 0.8: a 4 mm travel
//! in 80, 13 and 5 ms), 375 LSB a millimetre (a 1,500 LSB span). Its reading goes through the board's RC (2.2 k x
//! 22 nF, tau 48.4 us; each key's own tau within 11 % of that: 1 % R, 10 % C) and is sampled every `T` at a random
//! phase with Gaussian noise (sigma 4 LSB: the owner's noisiest key, 24 LSB peak to peak; and 1.5 times that).
//! The press point is gaming's 12 % of the travel (180 LSB), the release point 8 %.
//!
//! The deciders, each on the samples alone:
//! - `filter`: the EMA of `FILTER_SHIFT` 1, as the firmware before round eight;
//! - `lead`: the reading itself once two in a row are beyond the noise band from the filtered value
//!   (`Frontend::set_lead`), the filtered value otherwise;
//! - `rc`: for a key that moved more than its band in the window (two samples in a row), the RC undone: `x + (tau / W) * (x - x_W)` with `x_W` the reading `W` ago (`W` = 125 us whatever
//!   `T`, so the noise gain is the same 1.44 at every rate). **An estimate of where the key is now: delay removed,
//!   not prediction;**
//! - `rc+N`: rc, and the travel the key will have made `N` us from now at its present speed, at most `CAP` LSB,
//!   only for a key moving down. **Prediction:** the press is reported before the key is at its point.
//!
//! Printed for each: the time from the key truly crossing its point to the sample that decides (mean and worst;
//! negative = before the key is there), the same for the release, the presses reported for a key that stops short of
//! its point (how many of those that stop within 0.2 mm above it, and how far short on average), and the presses of
//! a still key held 20 LSB above its point under the noise (per million samples). The wait for the sample is in the
//! numbers (T/2 on average); the scan, the work after it and USB are not.

#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::too_many_lines,
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::suboptimal_flops,
    clippy::while_float,
    clippy::imprecise_flops
)]

const TAU: f64 = 48.4;
const LSB_PER_MM: f64 = 375.0;
const SPAN: f64 = 1500.0;
const ACT: f64 = 180.0;
const REL: f64 = 120.0;
/// The window of the RC's derivative, us.
const WINDOW: f64 = 125.0;
/// The most travel a prediction may add, LSB (0.1 mm).
const CAP: f64 = 37.5;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 11) as f64 + 1.0) / (1u64 << 53) as f64
    }

    fn gauss(&mut self) -> f64 {
        (-2.0 * self.next().ln()).sqrt() * (core::f64::consts::TAU * self.next()).cos()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Decider {
    Filter,
    Lead,
    Rc,
    RcAhead(f64),
}

/// One decider's state over the samples of one key.
struct Key {
    how: Decider,
    /// The key's noise band, LSB peak to peak (`KeyCal::noise`).
    band: f64,
    f: f64,
    side: u8,
    hist: Vec<f64>,
    down: bool,
}

impl Key {
    fn new(how: Decider, band: f64, t: f64, at: f64) -> Self {
        Self {
            how,
            band,
            f: at,
            side: 0,
            hist: vec![at; (WINDOW / t).round() as usize],
            down: at >= ACT,
        }
    }

    /// A sample; returns the value decided on.
    fn sample(&mut self, r: f64) -> f64 {
        self.f += (r - self.f) / 2.0;
        let back = self.hist.len() - 1;
        let old = self.hist[0];
        self.hist.rotate_left(1);
        self.hist[back] = r;
        // moving: the firmware's rule for `lead` (the reading against the filtered value); for the RC's undoing the
        // reading against the one a window ago, which does not shrink with the sample period
        let (step, limit) = if self.how == Decider::Lead {
            (r - self.f, self.band)
        } else {
            (r - old, self.band)
        };
        let side = if step.abs() <= limit {
            0
        } else if step > 0.0 {
            1
        } else {
            2
        };
        let lead = side != 0 && side == self.side;
        self.side = side;
        let v = match self.how {
            Decider::Filter => self.f,
            _ if !lead => self.f,
            Decider::Lead => r,
            Decider::Rc => r + TAU / WINDOW * (r - old),
            Decider::RcAhead(us) => {
                let slope = (r - old) / WINDOW;
                let now = r + TAU * slope;
                if slope > 0.0 {
                    now + (slope * us).min(CAP)
                } else {
                    now
                }
            }
        };
        if v >= ACT {
            self.down = true;
        } else if v <= REL {
            self.down = false;
        }
        v
    }
}

/// The reading behind the RC `dt` later, the key at `x`.
fn rc(y: f64, x: f64, dt: f64, tau: f64) -> f64 {
    x + (y - x) * (-dt / tau).exp()
}

#[derive(Default)]
struct Stat {
    n: u32,
    sum: f64,
    worst: f64,
    best: f64,
}

impl Stat {
    fn add(&mut self, v: f64) {
        if self.n == 0 {
            self.worst = v;
            self.best = v;
        }
        self.n += 1;
        self.sum += v;
        self.worst = self.worst.max(v);
        self.best = self.best.min(v);
    }

    fn mean(&self) -> f64 {
        self.sum / f64::from(self.n.max(1))
    }
}

/// A key moving at `speed` LSB/us from `from` towards `to` (stopping there), sampled every `t`: when the decider's
/// state first becomes `want`, in us after the key truly crosses `point` (`None`: it never does).
#[allow(clippy::too_many_arguments)]
fn run(
    how: Decider,
    band: f64,
    t: f64,
    speed: f64,
    from: f64,
    to: f64,
    want: bool,
    point: f64,
    sigma: f64,
    rng: &mut Rng,
) -> Option<f64> {
    let tau = TAU * (1.0 + 0.11 * (2.0 * rng.next() - 1.0));
    let dir = if to > from { 1.0 } else { -1.0 };
    let mut key = Key::new(how, band, t, from);
    let (mut x, mut y) = (from, from);
    let start = 400.0 + rng.next() * t;
    let cross = start + (point - from).abs() / speed;
    let end = start + (to - from).abs() / speed + 3000.0;
    let mut now = 0.0;
    // 5 us steps of the key and its RC between samples
    let step = 5.0;
    let mut next_sample = t;
    while now < end {
        now += step;
        if now > start {
            x = (from + dir * speed * (now - start)).clamp(from.min(to), from.max(to));
        }
        y = rc(y, x, step, tau);
        if now >= next_sample {
            next_sample += t;
            key.sample(y + sigma * rng.gauss());
            if key.down == want {
                return Some(now - cross);
            }
        }
    }
    None
}

fn main() {
    let mut rng = Rng(2026);
    let speeds = [
        ("slow 0.05 m/s", 0.05),
        ("normal 0.3 m/s", 0.3),
        ("fast 0.8 m/s", 0.8),
    ];
    let deciders = [
        ("filter", Decider::Filter),
        ("lead", Decider::Lead),
        ("rc", Decider::Rc),
        ("rc+50", Decider::RcAhead(50.0)),
        ("rc+100", Decider::RcAhead(100.0)),
        ("rc+200", Decider::RcAhead(200.0)),
    ];
    println!(
        "noise gain of rc: {:.2} (white noise, window {WINDOW} us); the cap of a prediction: {:.2} mm",
        ((1.0 + TAU / WINDOW).powi(2) + (TAU / WINDOW).powi(2)).sqrt(),
        CAP / LSB_PER_MM
    );
    // the noisiest key of the owner's board (24 LSB peak to peak) and the quietest (9), at the board's rate and at
    // four samples a period
    for (t, band, noise) in [
        (125.0, 24.0, 1.0),
        (125.0, 24.0, 1.5),
        (125.0, 9.0, 1.0),
        (125.0, 9.0, 1.5),
        (31.25, 24.0, 1.0),
        (31.25, 9.0, 1.0),
    ] {
        {
            let sigma = band / 6.0 * noise;
            println!(
                "\nT = {t} us ({:.0} samples a second), band {band} LSB, noise {noise} x (sigma {sigma} LSB)",
                1e6 / t
            );
            println!(
                "{:<8} {:<15} {:>22} {:>22} {:>26} {:>14}",
                "decider",
                "key",
                "press us mean / worst",
                "release us mean/worst",
                "short stops fired (mm short)",
                "still, /1e6"
            );
            for (dname, how) in deciders {
                // a still key 20 LSB above its point (shallower): presses per million samples
                let mut key = Key::new(how, band, t, ACT - 20.0);
                let mut still = 0u32;
                let n = 1_000_000;
                for _ in 0..n {
                    let was = key.down;
                    key.sample(ACT - 20.0 + sigma * rng.gauss());
                    still += u32::from(key.down && !was);
                    key.down = false;
                }
                for (sname, mps) in speeds {
                    let speed = mps * 1000.0 * LSB_PER_MM / 1e6;
                    let (mut press, mut release) = (Stat::default(), Stat::default());
                    let (mut shorts, mut fired, mut short_by) = (0u32, 0u32, 0.0);
                    for _ in 0..4000 {
                        if let Some(d) =
                            run(how, band, t, speed, 0.0, SPAN, true, ACT, sigma, &mut rng)
                        {
                            press.add(d);
                        }
                        if let Some(d) =
                            run(how, band, t, speed, SPAN, 0.0, false, REL, sigma, &mut rng)
                        {
                            release.add(d);
                        }
                        // a key that stops within 0.2 mm above its point
                        let short = 1.0 + rng.next() * 0.2 * LSB_PER_MM;
                        shorts += 1;
                        if run(
                            how,
                            band,
                            t,
                            speed,
                            0.0,
                            ACT - short,
                            true,
                            ACT,
                            sigma,
                            &mut rng,
                        )
                        .is_some()
                        {
                            fired += 1;
                            short_by += short / LSB_PER_MM;
                        }
                    }
                    println!(
                        "{dname:<8} {sname:<15} {:>10.0} / {:<9.0} {:>10.0} / {:<9.0} {:>8} of {} ({:.3}) {:>14}",
                        press.mean(),
                        press.worst,
                        release.mean(),
                        release.worst,
                        fired,
                        shorts,
                        if fired == 0 {
                            0.0
                        } else {
                            short_by / f64::from(fired)
                        },
                        still
                    );
                }
            }
        }
    }
}
