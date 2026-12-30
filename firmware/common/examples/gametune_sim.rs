//! The gaming keys tuned to their noise (`gametune`) against the present thresholds, on the same simulated readings:
//! false presses at rest, a held key let go, a resting finger, drift, chatter of real presses, and the time gained.
//!
//!     cargo run --release -p steno-common --example gametune_sim [board-hours, default 1]
//!
//! The front end and the engine are the firmware's. The readings are made up: 76 keys with the spans (1,390 to 1,670
//! LSB) and stored rest noise (15 to 25 LSB peak to peak) read off the board on 2026-12-30, noise white and Gaussian
//! with sigma = stored / 4.9 after the filter (a 76-reading window's spread, the smallest meaning the stored figure
//! can have, so the largest noise), held-down noise taken as 1.25 times the rest noise (**never measured on the
//! board**). Nothing here ran on the keyboard.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::too_many_lines,
    clippy::format_push_string,
    clippy::large_stack_arrays,
    clippy::missing_const_for_fn,
    clippy::suboptimal_flops
)]

#[path = "../tests/util/gauss.rs"]
mod gauss;

use gauss::Gauss;
use steno_common::calib::{Calibration, KeyCal, KeyCalibration};
use steno_common::engine::{Engine, KeyTarget};
use steno_common::frontend::Frontend;
use steno_common::gametune::magnet_mm100;
use steno_common::keytable::NUM_KEYS;
use steno_common::noisefloor::NoiseFloor;
use steno_common::profile::{GAMING_SLOT, KeyParams, ProfileSet, field};

const HZ: f64 = 8000.0;
/// Peak-to-peak of 76 Gaussian readings, in sigma; and the raw sigma of a filtered one (`FILTER_SHIFT` 1).
const WINDOW_SIGMA: f64 = 4.9;
const RAW_OF_FILTERED: f64 = 1.732;

fn calibration() -> Calibration {
    let keys = core::array::from_fn(|i| {
        let span = 1390 + (i * 280 / (NUM_KEYS - 1)) as u16;
        let noise = 15 + (i * 7 % 11) as u16;
        KeyCalibration::Calibrated(KeyCal {
            rest: 2150,
            bottom: 2150 - span,
            noise,
            noise_bottom: noise * 5 / 4,
        })
    });
    Calibration {
        keys,
        radio: false,
        page_error: None,
    }
}

fn engine(cal: &Calibration, tuned: bool) -> Engine {
    let mut set = ProfileSet::defaults();
    set.boot_slot = GAMING_SLOT as u8;
    let mut e = Engine::new(set);
    e.set_noise_floor(Some(NoiseFloor::from_calibration(cal)));
    if tuned {
        let p = KeyParams {
            tune: true,
            ..KeyParams::gaming()
        };
        e.set_key_params(GAMING_SLOT, field::TUNE, KeyTarget::All, &p)
            .expect("gaming slot");
    }
    e
}

/// The board with both engines on the same readings.
struct Bench {
    cal: Vec<KeyCal>,
    front: Frontend,
    engines: [Engine; 2],
    down: [[bool; NUM_KEYS]; 2],
    /// Press and release edges, present and tuned.
    presses: [u64; 2],
    releases: [u64; 2],
    noise: Gauss,
    scale: f64,
}

impl Bench {
    /// `scale`: the noise against the stored one; `filter` false: every reading decides as it came.
    fn new(scale: f64, filter: bool, seed: u64) -> Self {
        let cal = calibration();
        let mut front = Frontend::new(&cal, None);
        if !filter {
            front.set_rate(1);
        }
        let keys = cal.keys.iter().map(|k| match k {
            KeyCalibration::Calibrated(c) => *c,
            _ => unreachable!(),
        });
        Self {
            front,
            engines: [engine(&cal, false), engine(&cal, true)],
            down: [[false; NUM_KEYS]; 2],
            presses: [0; 2],
            releases: [0; 2],
            cal: keys.collect(),
            noise: Gauss::new(seed),
            scale,
        }
    }

    /// One scan with every key at `depth(key)` thousandths of its range (below 0: above rest).
    fn scan(&mut self, depth: impl Fn(usize) -> f32) {
        let mut raw = [0u16; NUM_KEYS];
        for (i, r) in raw.iter_mut().enumerate() {
            let c = &self.cal[i];
            let d = depth(i);
            let stored = if d > 200.0 { c.noise_bottom } else { c.noise };
            let sigma = f64::from(stored) / WINDOW_SIGMA * RAW_OF_FILTERED * self.scale;
            let level = f32::from(c.rest) - d * f32::from(c.span()) / 1000.0;
            *r = (level + self.noise.next() * sigma as f32).round() as u16;
        }
        let mut depths = [0u16; NUM_KEYS];
        self.front.process(&raw, &mut depths);
        for (n, e) in self.engines.iter_mut().enumerate() {
            e.process(&depths);
            if !e.moved() {
                continue;
            }
            for (was, &now) in self.down[n].iter_mut().zip(e.outputs()) {
                self.presses[n] += u64::from(now && !*was);
                self.releases[n] += u64::from(!now && *was);
                *was = now;
            }
        }
    }

    fn clear(&mut self) {
        self.presses = [0; 2];
        self.releases = [0; 2];
    }

    /// From rest to `to` over `ms`.
    fn ramp(&mut self, from: f32, to: f32, ms: f64) {
        let n = (ms * HZ / 1000.0) as u32;
        for i in 0..n {
            let d = from + (to - from) * (i + 1) as f32 / n as f32;
            self.scan(|_| d);
        }
    }
}

const NOISES: [(f64, bool); 4] = [(1.0, true), (1.5, true), (2.0, true), (2.0, false)];

fn label(scale: f64, filter: bool) -> String {
    format!(
        "{scale:.1}x noise{}",
        if filter { "" } else { ", no filter" }
    )
}

fn at_rest(hours: f64) {
    println!("\nhands off, {hours} board-hours x 76 keys a row: presses (present / tuned)");
    each(|(scale, filter)| {
        let mut b = Bench::new(scale, filter, 11);
        for _ in 0..(hours * 3600.0 * HZ) as u64 {
            b.scan(|_| 0.0);
        }
        format!(
            "  {:<22} {} / {}",
            label(scale, filter),
            b.presses[0],
            b.presses[1]
        )
    });
}

fn drift(hours: f64) {
    println!(
        "\nhands off, the rest level wandering +-3 % of the range in 10 min periods, {hours} board-hours: presses"
    );
    each(|(scale, filter)| {
        let mut b = Bench::new(scale, filter, 12);
        for n in 0..(hours * 3600.0 * HZ) as u64 {
            let t = n as f64 / HZ;
            let d = 30.0 * (t * std::f64::consts::TAU / 600.0).sin() as f32;
            b.scan(|_| d);
        }
        format!(
            "  {:<22} {} / {}",
            label(scale, filter),
            b.presses[0],
            b.presses[1]
        )
    });
}

fn held(hours: f64) {
    for (name, depth) in [("at the bottom", 1000.0f32), ("half way down", 500.0)] {
        println!(
            "\nheld {name}, the finger still, {hours} board-hours x 76 keys: early releases (present / tuned)"
        );
        each(|(scale, filter)| {
            let mut b = Bench::new(scale, filter, 13);
            b.ramp(0.0, depth, 20.0);
            b.clear();
            for _ in 0..(hours * 3600.0 * HZ) as u64 {
                b.scan(|_| depth);
            }
            format!(
                "  {:<22} {} / {}",
                label(scale, filter),
                b.releases[0],
                b.releases[1]
            )
        });
    }
}

/// A finger lands on every key, sags it, trembles (9 Hz) and leans in and out slowly (0.3 Hz) for 5 s, lifts.
fn resting_finger() {
    println!(
        "\na finger resting on a key: sag, tremor +-10 % of it, slow leaning +-20 %, 5 s, 10 landings x 76 keys:\n\
         share of the landings that press (present / tuned); sag in thousandths of the range, mm linear, mm by the field"
    );
    each_of(
        &[20.0f32, 30.0, 40.0, 50.0, 60.0, 80.0, 100.0, 120.0],
        |sag| {
            let mut line = format!(
                "  {sag:>4} {:>5.2} {:>5.2} ",
                sag * 0.0035,
                f64::from(magnet_mm100(sag as u16)) / 100.0
            );
            for scale in [1.0, 1.5, 2.0] {
                let mut b = Bench::new(scale, true, 14);
                let mut hit = [0u32; 2];
                for _ in 0..10 {
                    b.ramp(0.0, sag, 30.0);
                    let mut any = b.down;
                    for n in 0..(5.0 * HZ) as u64 {
                        let t = n as f64 / HZ * std::f64::consts::TAU;
                        let d = sag
                            * (1.0 + 0.1 * (9.0 * t).sin() as f32 + 0.2 * (0.3 * t).sin() as f32);
                        b.scan(|_| d);
                        for (a, d) in any.iter_mut().zip(&b.down) {
                            for (a, d) in a.iter_mut().zip(d) {
                                *a |= d;
                            }
                        }
                    }
                    for (h, a) in hit.iter_mut().zip(&any) {
                        *h += a.iter().filter(|&&x| x).count() as u32;
                    }
                    b.ramp(sag, 0.0, 30.0);
                    for _ in 0..800 {
                        b.scan(|_| 0.0);
                    }
                }
                let pc = |h: u32| f64::from(h) * 100.0 / 760.0;
                line += &format!("  {scale:.1}x: {:>5.1} / {:>5.1} %", pc(hit[0]), pc(hit[1]));
            }
            line
        },
    );
}

/// Real presses through the magnet's curve or a linear one: edges beside the one wanted, and the time to the press.
fn presses() {
    println!(
        "\nreal presses, 3.5 mm down, 50 ms held, up; 50 x 76 keys: press edges beyond one each (present / tuned), and\n\
         ms by which the tuned press is sooner (mean; the finger at one speed from first touch)"
    );
    // where the reading is for a finger at `mm`
    let field: Vec<f32> = {
        let mut inverse = vec![0f32; 351];
        let mut pm = 0u16;
        for (mm100, x) in inverse.iter_mut().enumerate() {
            while pm < 1000 && usize::from(magnet_mm100(pm)) < mm100 {
                pm += 1;
            }
            *x = f32::from(pm);
        }
        inverse
    };
    let field = &field;
    let mut cases = Vec::new();
    for curve in ["linear", "field"] {
        for speed in [5.0f64, 30.0, 100.0, 300.0] {
            cases.push((curve, speed));
        }
    }
    each_of(&cases, |(curve, speed)| {
        let mut line = format!("  {curve:<7}{speed:>4} mm/s");
        for scale in [1.0, 2.0] {
            let mut b = Bench::new(scale, true, 15);
            let depth = |mm: f64| {
                if curve == "linear" {
                    (mm / 3.5 * 1000.0) as f32
                } else {
                    let x = mm * 100.0;
                    let i = (x as usize).min(349);
                    field[i] + (field[i + 1] - field[i]) * (x - i as f64) as f32
                }
            };
            let steps = (3.5 / speed * HZ) as u32;
            let mut first = [0u64; 2];
            for _ in 0..50 {
                let mut seen = [[false; NUM_KEYS]; 2];
                for i in 0..steps {
                    let d = depth(3.5 * f64::from(i + 1) / f64::from(steps));
                    b.scan(|_| d);
                    for (n, s) in seen.iter_mut().enumerate() {
                        for (s, d) in s.iter_mut().zip(&b.down[n]) {
                            *s |= d;
                            first[n] += u64::from(!*s);
                        }
                    }
                }
                for _ in 0..400 {
                    b.scan(|_| 1000.0);
                }
                for i in 0..steps {
                    let d = depth(3.5 * (1.0 - f64::from(i + 1) / f64::from(steps)));
                    b.scan(|_| d);
                }
                for _ in 0..400 {
                    b.scan(|_| 0.0);
                }
            }
            let gain = (first[0] as f64 - first[1] as f64) / 3800.0 / HZ * 1000.0;
            line += &format!(
                "  {scale:.1}x: {:>5} / {:>5}, {gain:.2} ms",
                b.presses[0] - 3800,
                b.presses[1] - 3800
            );
        }
        line
    });
}

/// Held for 30 s while the rest level moves under it (rest tracking waits for the key to be up), then let go for 5 s.
fn drift_under_a_hold() {
    println!(
        "\nthe rest level moves during a 30 s hold, then the key is let go: keys still down after 50 ms, presses in the\n\
         next 5 s (present; tuned), of 76"
    );
    for drift in [10.0f32, 20.0, 30.0, 40.0, 60.0] {
        let mut line = format!("  {drift:>4} thousandths");
        for scale in [1.0, 2.0] {
            let mut b = Bench::new(scale, true, 16);
            b.ramp(0.0, 900.0, 20.0);
            b.ramp(900.0, 900.0 + drift, 30_000.0);
            b.ramp(900.0 + drift, drift, 20.0);
            b.ramp(drift, drift, 50.0);
            let stuck = b.down.map(|d| d.iter().filter(|&&x| x).count());
            b.clear();
            b.ramp(drift, drift, 5000.0);
            line += &format!(
                "  {scale:.1}x: {}, {}; {}, {}",
                stuck[0], b.presses[0], stuck[1], b.presses[1]
            );
        }
        println!("{line}");
    }
}

fn each(f: impl Fn((f64, bool)) -> String + Sync) {
    each_of(&NOISES, f);
}

/// Four at a time, printed in order.
fn each_of<T: Copy + Send + Sync>(cases: &[T], f: impl Fn(T) -> String + Sync) {
    let f = &f;
    for four in cases.chunks(4) {
        std::thread::scope(|s| {
            let runs: Vec<_> = four.iter().map(|&c| s.spawn(move || f(c))).collect();
            for r in runs {
                println!("{}", r.join().expect("simulation"));
            }
        });
    }
}

fn main() {
    let hours = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(1.0);
    let cal = calibration();
    let engines = [engine(&cal, false), engine(&cal, true)];
    for (name, mut e) in ["present", "tuned"].into_iter().zip(engines) {
        e.process(&[0; NUM_KEYS]);
        println!("{name}: key 0 {:?}", e.running_config(0).expect("key"));
    }
    resting_finger();
    presses();
    drift_under_a_hold();
    at_rest(hours);
    held(hours);
    drift(hours);
}
