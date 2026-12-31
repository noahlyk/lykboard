//! The gaming keys tuned to their noise (`gametune`) against the present thresholds, on the same simulated readings:
//! false presses at rest, a held key let go, light holds, a resting finger, drift and jumps of the rest level, crosstalk,
//! bounce after a release, chatter of real presses, and the time gained.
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
use steno_common::profile::{GAMING_SLOT, KeyParams, ProfileSet, RtMode, SLOT_NAMES, field};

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
    /// One for each engine: what a front end takes for rest depends on what its engine has down.
    fronts: [Frontend; 2],
    /// `false`: no key gets near a held-still reading, so one front end serves both (half the time).
    apart: bool,
    /// The first front end is not told which keys are down: the rule from before it was asked (`light_hold`).
    untold: bool,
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
            fronts: [front.clone(), front],
            apart: false,
            untold: false,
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
        for (n, e) in self.engines.iter_mut().enumerate() {
            if n == 0 || self.apart {
                self.fronts[n].process(&raw, &mut depths);
            }
            e.process(&depths);
            let told = n == 1 || !self.untold;
            if !e.moved() {
                if self.apart {
                    self.fronts[n].note_visited(|i| (told && e.actuated(i), e.actuation(i)));
                }
                continue;
            }
            if self.apart {
                self.fronts[n].note_down(
                    &core::array::from_fn(|i| told && e.actuated(i)),
                    &core::array::from_fn(|i| e.actuation(i)),
                );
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

impl Bench {
    /// Every key at `depth` for `seconds`.
    fn stay(&mut self, depth: f32, seconds: f64) {
        for _ in 0..(seconds * HZ) as u64 {
            self.scan(|_| depth);
        }
    }

    fn count(&self) -> [usize; 2] {
        self.down.map(|d| d.iter().filter(|&&x| x).count())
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

/// A key held lightly for two minutes, the rest level staying or moving 40 thousandths after 5 s.
fn light_holds() {
    println!(
        "\nheld lightly and still for 120 s, 76 keys: down after the press, releases during the hold, still down 1 s after\n\
         the finger left (present; tuned)"
    );
    let mut cases = Vec::new();
    for shift in [0.0f32, 40.0] {
        for depth in [65.0f32, 80.0, 100.0, 125.0, 150.0] {
            for scale in [1.0, 2.0] {
                cases.push((shift, depth, scale));
            }
        }
    }
    each_of(&cases, |(shift, depth, scale)| {
        let mut b = Bench::new(scale, true, 17);
        b.apart = true;
        b.ramp(0.0, depth, 20.0);
        b.stay(depth, 0.1);
        let down = b.count();
        b.clear();
        b.stay(depth, 5.0);
        b.stay(depth + shift, 115.0);
        let lost = b.releases;
        b.ramp(depth + shift, shift, 20.0);
        b.stay(shift, 1.0);
        let stuck = b.count();
        format!(
            "  {depth:>4} thousandths, rest +{shift:<3} {scale:.1}x: {}, {}, {}; {}, {}, {}",
            down[0], lost[0], stuck[0], down[1], lost[1], stuck[1]
        )
    });
}

/// W held for two minutes by a finger that is alive: a 9 Hz tremor, a slow wander (a random walk pulled back with 8 s)
/// and a creep to one side, each key its own. Whether the front end ever takes the reading for the rest under it.
fn living_finger() {
    println!(
        "\nheld in the band for 120 s by a finger that trembles, wanders and creeps, 10 x 76 keys: holds cut off by the\n\
         rest being taken from under the finger; keys that moved out of their own press zone at some point (present held\n\
         at 155; tuned at 110). Wander: standard deviation, thousandths, mm by the field at 150, mm linear"
    );
    // wander, tremor (amplitude), creep over the two minutes (at most, either way)
    let grades = [
        (0.0f64, 0.0f64, 0.0f64),
        (3.0, 2.0, 5.0),
        (5.0, 2.0, 10.0),
        (8.0, 3.0, 10.0),
        (12.0, 5.0, 20.0),
        (18.0, 6.0, 30.0),
        (25.0, 8.0, 30.0),
    ];
    let mm = f64::from(magnet_mm100(200) - magnet_mm100(100)) / 1e4;
    each_of(&grades, |(wander, tremor, creep)| {
        let mut line = format!(
            "  wander {wander:>4} ({:.2}, {:.2}), tremor {tremor}, creep {creep:>2}:",
            wander * mm,
            wander * 0.0035
        );
        for (n, base) in [(0usize, 155.0f64), (1, 110.0)] {
            for scale in [1.0, 2.0] {
                let (mut cut, mut out) = (0, 0);
                for round in 0..10 {
                    let mut b = Bench::new(scale, true, 30 + round);
                    b.apart = true;
                    let mut rng = Gauss::new(77 + round);
                    let side: Vec<f64> = (0..NUM_KEYS)
                        .map(|_| f64::from(rng.unit()) * 2.0 - 1.0)
                        .collect();
                    let mut walk = [0f64; NUM_KEYS];
                    b.ramp(0.0, base as f32, 20.0);
                    let (mut taken, mut left) = ([false; NUM_KEYS], [false; NUM_KEYS]);
                    // the rest when the key last went down: it moving while the key stays down is the cut
                    let mut since = [None::<i16>; NUM_KEYS];
                    for ms in 0..120_000u32 {
                        let t = f64::from(ms) / 1000.0;
                        for w in &mut walk {
                            let pull = 0.001 / 8.0;
                            *w += -*w * pull + wander * (2.0 * pull).sqrt() * f64::from(rng.next());
                        }
                        let shake = tremor * (t * 9.0 * std::f64::consts::TAU).sin();
                        for _ in 0..8 {
                            b.scan(|k| {
                                (base + walk[k] + creep * side[k] * t / 120.0 + shake) as f32
                            });
                        }
                        for k in 0..NUM_KEYS {
                            let rest = b.fronts[n].drift(k);
                            if !b.down[n][k] {
                                left[k] = true;
                                since[k] = None;
                            } else if (*since[k].get_or_insert(rest) - rest).abs() > 3 {
                                taken[k] = true;
                            }
                        }
                    }
                    cut += taken.iter().filter(|&&x| x).count();
                    out += left.iter().filter(|&&x| x).count();
                }
                line += &format!("  {scale:.0}x {cut:>3}, {out:>3}");
            }
            line += if n == 0 { ";" } else { "" };
        }
        line
    });
}

/// Every profile as it comes, and with a press point of 12 % (what an owner may set) with rapid trigger and without:
/// the rule from before (a still reading just past rest is followed after 10 s, whoever holds it) against the one that
/// asks whether the key is down.
fn profiles() {
    let set = ProfileSet::defaults();
    let mut cases = Vec::new();
    for (slot, name) in SLOT_NAMES.iter().enumerate() {
        let own = set.slots[slot].keys[0];
        let light = KeyParams {
            actuation: 120,
            release_point: 80,
            ..own
        };
        cases.push((slot, *name, "", own));
        for (what, mode) in [("12 %, rt", RtMode::On), ("12 %, no rt", RtMode::Off)] {
            cases.push((slot, *name, what, light.with_mode(mode)));
        }
    }
    let bench = |slot: usize, p: KeyParams, scale: f64| {
        let mut b = Bench::new(scale, true, 21);
        for e in &mut b.engines {
            let mut set = ProfileSet::defaults();
            set.boot_slot = slot as u8;
            *e = Engine::new(set);
            e.set_noise_floor(Some(NoiseFloor::from_calibration(&calibration())));
            e.set_key_params(slot, field::ALL, KeyTarget::All, &p)
                .expect("valid");
        }
        b.apart = true;
        b.untold = true;
        b.stay(0.0, 0.1);
        b
    };
    println!(
        "\neach profile, a light hold of 120 s, 76 keys: down after the press, releases during the hold, still down 1 s\n\
         after the finger left (before; now)"
    );
    let mut holds = Vec::new();
    for &c in &cases {
        for (depth, shift) in [
            (110.0f32, 0.0f32),
            (145.0, 0.0),
            (150.0, 0.0),
            (150.0, -20.0),
            (110.0, 35.0),
        ] {
            for scale in [1.0, 2.0] {
                holds.push((c, depth, shift, scale));
            }
        }
    }
    each_of(&holds, |((slot, name, what, p), depth, shift, scale)| {
        let mut b = bench(slot, p, scale);
        // down to 155 first, then eased to the depth held
        b.ramp(0.0, 155.0, 20.0);
        b.ramp(155.0, depth, 100.0);
        b.stay(depth, 0.1);
        let down = b.count();
        b.clear();
        b.stay(depth, 5.0);
        b.stay(depth + shift, 115.0);
        let lost = b.releases;
        b.ramp(depth + shift, shift, 20.0);
        b.stay(shift, 1.0);
        let stuck = b.count();
        format!(
            "  {name:<7}{what:<12} {depth:>4}, rest {shift:>+4} {scale:.1}x: {}, {}, {}; {}, {}, {}",
            down[0], lost[0], stuck[0], down[1], lost[1], stuck[1]
        )
    });
    println!(
        "\neach profile, the rest level jumps with no finger on the key, 76 keys: down after 1 s, after 20 s; 0.1 s and\n\
         15 s after a tap; after 90 s without one (before; now)"
    );
    let mut jumps = Vec::new();
    for &c in &cases {
        for step in [100.0f32, 145.0, 150.0] {
            for scale in [1.0, 2.0] {
                jumps.push((c, step, scale));
            }
        }
    }
    each_of(&jumps, |((slot, name, what, p), step, scale)| {
        let mut b = bench(slot, p, scale);
        b.stay(step, 1.0);
        let first = b.count();
        b.stay(step, 19.0);
        let later = b.count();
        let mut tapped = bench(slot, p, scale);
        tapped.stay(step, 2.0);
        tapped.ramp(step, 1000.0, 15.0);
        tapped.stay(1000.0, 0.05);
        tapped.ramp(1000.0, step, 10.0);
        tapped.stay(step, 0.1);
        let tap = tapped.count();
        tapped.stay(step, 15.0);
        let after = tapped.count();
        b.stay(step, 70.0);
        let end = b.count();
        let row = |n: usize| {
            format!(
                "{}, {}, {}, {}, {}",
                first[n], later[n], tap[n], after[n], end[n]
            )
        };
        format!(
            "  {name:<7}{what:<12} {step:>4} {scale:.1}x: {}; {}",
            row(0),
            row(1)
        )
    });
}

/// The rest level of untouched keys jumps (a magnet put down, a field gone): no slow drift the tracking follows.
fn rest_steps() {
    println!(
        "\nthe rest level jumps with no finger on the key, 76 keys: down after 0.1 s, after 20 s, after a tap, after\n\
         90 s without one (present; tuned)"
    );
    let mut cases = Vec::new();
    for step in [40.0f32, 50.0, 60.0, 80.0, 100.0, 125.0, 150.0] {
        for scale in [1.0, 2.0] {
            cases.push((step, scale));
        }
    }
    each_of(&cases, |(step, scale)| {
        let run = |tap: bool| {
            let mut b = Bench::new(scale, true, 18);
            b.apart = true;
            b.stay(0.0, 0.5);
            b.stay(step, 0.1);
            let first = b.count();
            b.stay(step, 20.0);
            let later = b.count();
            if tap {
                b.ramp(step, 900.0, 30.0);
                b.ramp(900.0, step, 30.0);
                b.stay(step, 0.1);
            } else {
                b.stay(step, 70.0);
            }
            (first, later, b.count())
        };
        let (first, later, tapped) = run(true);
        let (_, _, waited) = run(false);
        format!(
            "  {step:>4} thousandths {scale:.1}x: {}, {}, {}, {}; {}, {}, {}, {}",
            first[0], later[0], tapped[0], waited[0], first[1], later[1], tapped[1], waited[1]
        )
    });
}

/// A key let go fast comes up in 10 ms, hits its stop and bounces back down: |sin| at 60 Hz dying with 8 ms.
fn rebound() {
    println!(
        "\nbounce at the top after a 10 ms spring return (a guess at its shape: 60 Hz, dying in 8 ms), 20 x 76 releases:\n\
         presses nobody made (present / tuned) by the first bounce's height, mm linear, mm by the field"
    );
    each_of(
        &[20.0f32, 40.0, 60.0, 80.0, 100.0, 125.0, 150.0, 200.0],
        |high| {
            let mut line = format!(
                "  {high:>4} {:>5.2} {:>5.2} ",
                high * 0.0035,
                f64::from(magnet_mm100(high as u16)) / 100.0
            );
            for scale in [1.0, 1.5, 2.0] {
                let mut b = Bench::new(scale, true, 19);
                // the first peak is a quarter period in, already damped
                let quarter = 1.0 / 240.0f64;
                let peak = (-quarter / 0.008).exp();
                for _ in 0..20 {
                    b.ramp(0.0, 1000.0, 15.0);
                    b.stay(1000.0, 0.05);
                    b.ramp(1000.0, 0.0, 10.0);
                    for n in 0..(0.1 * HZ) as u32 {
                        let t = f64::from(n) / HZ;
                        let swing = (t * 60.0 * std::f64::consts::TAU).sin().abs();
                        let d = f64::from(high) * (-t / 0.008).exp() * swing / peak;
                        b.scan(|_| d as f32);
                    }
                }
                line += &format!(
                    "  {scale:.1}x: {:>4} / {:>4}",
                    b.presses[0] - 1520,
                    b.presses[1] - 1520
                );
            }
            line
        },
    );
}

/// Every other key is typed on (8 presses a second); the keys between see a share of it (`pcb/README.md` 5.2: at most
/// 5 LSB calculated at 22 nF, 7 at 0.27 %).
fn crosstalk(hours: f64) {
    println!(
        "\ncrosstalk of 7 LSB from a neighbour pressed 8 times a second, {hours} board-hours x 38 idle keys: presses on\n\
         them (present / tuned)"
    );
    each(|(scale, filter)| {
        let mut b = Bench::new(scale, filter, 20);
        let mut hit = [0u64; 2];
        for n in 0..(hours * 3600.0 * HZ) as u64 {
            let at = (n % 1000) as f32;
            let d = if at < 400.0 {
                (at / 120.0).min(1.0)
            } else {
                (1.0 - (at - 400.0) / 80.0).max(0.0)
            };
            b.scan(|i| if i % 2 == 0 { d * 1000.0 } else { d * 5.0 });
            for (h, down) in hit.iter_mut().zip(&b.down) {
                *h += u64::from(down.iter().skip(1).step_by(2).any(|&x| x));
            }
        }
        format!("  {:<22} {} / {}", label(scale, filter), hit[0], hit[1])
    });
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
    light_holds();
    rest_steps();
    living_finger();
    profiles();
    rebound();
    crosstalk(hours / 5.0);
    at_rest(hours);
    held(hours);
    drift(hours);
}
