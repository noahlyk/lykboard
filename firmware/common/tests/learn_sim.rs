//! The range learner on simulated key traces (`learn`, `frontend`): realistic presses with sensor noise, single-scan
//! spikes and mux glitches, hard bottom-outs, light presses, temperature drift, a held key, bumps and a magnet on the
//! whole board, a weak and a noisy sensor, steno chords; and many random traces.
//!
//! The model (per scan, 8 kHz): a key sits at `rest` and moves `dir * span * x` with `x` its travel (0 rest, 1 the
//! physical bottom; a hard bottom-out flexes the plate to 1.08), plus Gaussian noise of `sigma` LSB. A press goes down
//! in 10-25 ms (smooth), stays 30-200 ms with a held-down wobble, and the spring returns it in 3-8 ms. The first
//! board's keys rest at 1400-1750 and fall about 1100-1400 LSB (`poc/src/lib.rs`).
//!
//! Typeable means: a full press (x >= 0.95) takes the depth past the actuation point, 900 (the steno slot), with the
//! slot's release at 850. No ghost means: the depth never reaches the typing slot's 400 while the key is up.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_lossless,
    clippy::too_many_lines,
    // a simulation, not firmware: plain arithmetic reads better than mul_add, and the board is passed whole
    clippy::suboptimal_flops,
    clippy::similar_names,
    clippy::large_types_passed_by_value,
    clippy::missing_const_for_fn
)]

use steno_common::calib::{Calibration, KeyCal, KeyCalibration, PageError};
use steno_common::frontend::{Frontend, KeyEvent};
use steno_common::keytable::NUM_KEYS;
use steno_common::learn::{LearnState, Way};
use steno_common::settings::{SCAN_HZ, TRAVEL_FULL};

const MS: usize = (SCAN_HZ / 1000) as usize;
const STENO: u16 = 900;
const TYPING: u16 = 400;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn f(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.f()
    }
    fn gauss(&mut self) -> f64 {
        let (a, b) = (self.f().max(1e-12), self.f());
        (-2.0 * a.ln()).sqrt() * (core::f64::consts::TAU * b).cos()
    }
}

#[derive(Clone, Copy)]
struct KeyModel {
    rest: f64,
    /// Signed: negative = the reading falls with a press.
    span: f64,
    sigma: f64,
}

impl KeyModel {
    const fn first_board(rest: f64, span: f64) -> Self {
        Self {
            rest,
            span: -span,
            sigma: 3.0,
        }
    }
}

/// The board: every key's model and travel, the frontend, an actuation per key.
struct Sim {
    rng: Rng,
    keys: [KeyModel; NUM_KEYS],
    x: [f64; NUM_KEYS],
    /// Added to every key's reading (a bump, a magnet), LSB.
    shift: f64,
    /// Drift of every rest, LSB.
    drift: f64,
    fe: Frontend,
    depth: [u16; NUM_KEYS],
    /// Actuated at `act`, released below `rel`.
    down: [bool; NUM_KEYS],
    act: u16,
    rel: u16,
    /// Actuations while the key was up (x < 0.1), per key.
    ghosts: [u32; NUM_KEYS],
    /// Single-scan spikes per scan (probability) and their size, LSB.
    spike_p: f64,
    spike: f64,
}

impl Sim {
    fn new(seed: u64, keys: [KeyModel; NUM_KEYS]) -> Self {
        let mut rng = Rng(seed | 1);
        let boot: [u16; NUM_KEYS] = core::array::from_fn(|i| keys[i].rest.round() as u16);
        let noise = [8u16; NUM_KEYS];
        let cal = Calibration::fallback(&boot, &noise, PageError::Erased);
        let fe = Frontend::new(&cal, Some(&boot));
        let _ = rng.next();
        Self {
            rng,
            keys,
            x: [0.0; NUM_KEYS],
            shift: 0.0,
            drift: 0.0,
            fe,
            depth: [0; NUM_KEYS],
            down: [false; NUM_KEYS],
            act: STENO,
            rel: 850,
            ghosts: [0; NUM_KEYS],
            spike_p: 0.0,
            spike: 0.0,
        }
    }

    fn board(seed: u64) -> Self {
        let mut r = Rng(seed ^ 0x9E37_79B9_7F4A_7C15);
        let keys = core::array::from_fn(|_| {
            KeyModel::first_board(r.range(1400.0, 1750.0), r.range(1100.0, 1400.0))
        });
        Self::new(seed, keys)
    }

    fn scan(&mut self) {
        let mut raw = [0u16; NUM_KEYS];
        for (i, r) in raw.iter_mut().enumerate() {
            let k = self.keys[i];
            let mut v =
                k.rest + self.drift + k.span * self.x[i] + self.shift + k.sigma * self.rng.gauss();
            if self.spike_p > 0.0 && self.rng.f() < self.spike_p {
                v += if self.rng.f() < 0.5 {
                    self.spike
                } else {
                    -self.spike
                };
            }
            *r = v.round().clamp(0.0, 4095.0) as u16;
        }
        self.fe.process(&raw, &mut self.depth);
        for i in 0..NUM_KEYS {
            let d = self.depth[i];
            if self.down[i] {
                self.down[i] = d >= self.rel;
            } else if d >= self.act {
                self.down[i] = true;
                if self.x[i] < 0.1 && self.shift == 0.0 {
                    self.ghosts[i] += 1;
                }
            }
        }
    }

    fn wait(&mut self, ms: usize) {
        for _ in 0..ms * MS {
            self.scan();
        }
    }

    /// One press of `keys` together to travel `to`, holding `hold_ms`, with the given down-stroke and spring return
    /// times. Returns, per key, whether it actuated during the press.
    fn press_with(
        &mut self,
        keys: &[usize],
        to: f64,
        down_ms: usize,
        hold_ms: usize,
        up_ms: usize,
    ) -> Vec<bool> {
        let mut hit = vec![false; keys.len()];
        let mut step = |s: &mut Self, x: f64| {
            for &k in keys {
                s.x[k] = x;
            }
            s.scan();
            for (h, &k) in hit.iter_mut().zip(keys) {
                *h |= s.down[k];
            }
        };
        let n = down_ms * MS;
        for t in 0..n {
            let u = (t + 1) as f64 / n as f64;
            step(self, to * u * u * (3.0 - 2.0 * u));
        }
        for _ in 0..hold_ms * MS {
            let w = 0.01 * self.rng.gauss();
            step(self, to + w);
        }
        let n = up_ms * MS;
        for t in 0..n {
            step(self, to * (1.0 - (t + 1) as f64 / n as f64));
        }
        for &k in keys {
            self.x[k] = 0.0;
        }
        hit
    }

    /// A typical keystroke of one key to `to`, then a typing gap.
    fn press(&mut self, key: usize, to: f64) -> bool {
        let (d, h, u, gap) = (
            self.rng.range(10.0, 25.0) as usize,
            self.rng.range(30.0, 150.0) as usize,
            self.rng.range(3.0, 8.0) as usize,
            self.rng.range(80.0, 300.0) as usize,
        );
        let hit = self.press_with(&[key], to, d, h, u)[0];
        self.wait(gap);
        hit
    }

    fn full(&mut self) -> f64 {
        self.rng.range(0.95, 1.02)
    }

    fn span(&self, key: usize) -> u16 {
        self.fe.learn_info(key).unwrap().span
    }
}

const K: usize = 20;

/// Teaches key `K` with `n` ordinary full presses.
fn taught(seed: u64, n: usize) -> Sim {
    let mut s = Sim::board(seed);
    s.wait(300);
    for _ in 0..n {
        let to = s.full();
        s.press(K, to);
    }
    s
}

#[test]
fn the_first_keystroke_types_at_a_steno_and_a_typing_actuation_point() {
    for seed in 1..=20 {
        for act in [STENO, TYPING] {
            let mut s = Sim::board(seed);
            s.act = act;
            s.rel = act - 50;
            s.wait(300);
            assert!(s.press(K, 1.0), "seed {seed}, actuation {act}");
            assert_eq!(s.ghosts, [0; NUM_KEYS]);
        }
    }
}

#[test]
fn ordinary_presses_learn_the_span_within_a_few_percent() {
    let s = taught(7, 10);
    let real = (-s.keys[K].span) as u16;
    let span = s.span(K);
    assert!(
        span.abs_diff(real) * 100 <= real * 6,
        "span {span} real {real}"
    );
    let info = s.fe.learn_info(K).unwrap();
    assert_eq!(info.way, Way::Falling);
    assert!(matches!(
        info.state,
        LearnState::Confident | LearnState::Locked
    ));
    assert_eq!(s.ghosts, [0; NUM_KEYS]);
}

/// One of each event, each on a freshly taught key: the very next ordinary press types at the steno point (except
/// where noted), and so does every one after it.
#[test]
fn no_single_event_makes_a_key_untypeable() {
    type Event = fn(&mut Sim);
    let events: [(&str, Event); 9] = [
        ("single-scan spike to the rail at the bottom", |s| {
            s.press_with(&[K], 1.0, 15, 40, 5);
            s.keys[K].sigma = 3.0;
            s.x[K] = 1.0;
            let r = s.keys[K];
            s.keys[K].rest = -5000.0; // one scan at 0
            s.scan();
            s.keys[K] = r;
            s.x[K] = 0.0;
            s.wait(200);
        }),
        ("mux glitch: three scans 300 LSB deeper", |s| {
            s.x[K] = 1.0;
            s.wait(20);
            s.keys[K].rest -= 300.0;
            for _ in 0..3 {
                s.scan();
            }
            s.keys[K].rest += 300.0;
            s.wait(20);
            s.x[K] = 0.0;
            s.wait(200);
        }),
        ("hard bottom-out (plate flex, 8 % past the bottom)", |s| {
            s.press(K, 1.08);
        }),
        ("a hard press 25 % past the bottom", |s| {
            s.press(K, 1.25);
        }),
        ("a bump: every key jolted 250 LSB for 4 ms", |s| {
            s.shift = -250.0;
            s.wait(4);
            s.shift = 0.0;
            s.wait(200);
        }),
        ("a magnet: every key pulled 900 LSB for 1.5 s", |s| {
            s.shift = -900.0;
            s.wait(1500);
            s.shift = 0.0;
            s.wait(300);
        }),
        ("a key held down for 5 s", |s| {
            s.press_with(&[K], 1.0, 15, 5000, 5);
            s.wait(200);
        }),
        ("a press the wrong way (a knock from below)", |s| {
            s.keys[K].span = -s.keys[K].span;
            s.press(K, 0.6);
            s.keys[K].span = -s.keys[K].span;
        }),
        ("a resting finger at 30 % for 3 s", |s| {
            s.press_with(&[K], 0.3, 50, 3000, 50);
            s.wait(200);
        }),
    ];
    for seed in 1..=6u64 {
        for (name, ev) in events {
            let mut s = taught(seed * 31, 8);
            ev(&mut s);
            for n in 0..8 {
                let to = s.full();
                assert!(
                    s.press(K, to),
                    "seed {seed}, after {name}: press {n} at {to:.2} did not type (span {})",
                    s.span(K)
                );
            }
            assert_eq!(s.ghosts, [0; NUM_KEYS], "seed {seed}, {name}");
        }
    }
}

#[test]
fn a_wrong_way_glitch_before_the_first_press_does_not_lock_the_key_backwards() {
    for seed in 1..=10 {
        let mut s = Sim::board(seed);
        s.wait(300);
        // a knock that moves the key's reading the other way for 40 ms before anyone typed on it
        s.keys[K].span = -s.keys[K].span;
        s.press_with(&[K], 0.5, 10, 40, 10);
        s.keys[K].span = -s.keys[K].span;
        s.wait(200);
        // the first press may go unrecognised (the key was taught backwards); within two it types, for good
        let typed: Vec<bool> = (0..6).map(|_| s.press(K, 1.0)).collect();
        assert!(typed[2..].iter().all(|&t| t), "seed {seed}: {typed:?}");
        assert_eq!(s.fe.learn_info(K).unwrap().way, Way::Falling, "seed {seed}");
    }
}

#[test]
fn presses_that_fall_short_shrink_the_span_until_they_type() {
    for seed in 1..=10 {
        let mut s = taught(seed, 10);
        // from now on only light presses, 60 % of the travel
        let typed: Vec<bool> = (0..10).map(|_| s.press(K, 0.6)).collect();
        let first = typed.iter().position(|&t| t).expect("never typed");
        assert!(first <= 4, "seed {seed}: {typed:?}");
        assert!(typed[first..].iter().all(|&t| t), "seed {seed}: {typed:?}");
    }
}

#[test]
fn a_burst_of_hard_presses_recovers_within_two_presses() {
    for seed in 1..=10 {
        let mut s = taught(seed, 10);
        for _ in 0..3 {
            s.press(K, 1.3);
        }
        let typed: Vec<bool> = (0..6)
            .map(|_| {
                let to = s.full();
                s.press(K, to)
            })
            .collect();
        assert!(typed[2..].iter().all(|&t| t), "seed {seed}: {typed:?}");
        assert!(
            typed[0],
            "seed {seed}: three outliers of eight do not move the lower median: {typed:?}"
        );
    }
}

#[test]
fn noise_spikes_and_a_noisy_sensor_never_type_on_their_own() {
    for seed in 1..=4 {
        let mut s = taught(seed, 10);
        s.act = TYPING;
        s.rel = TYPING - 50;
        // a noisy sensor (p2p about 50 LSB) and realistic spikes (120 LSB, the filter halves them), 20 s hands off
        s.keys[K].sigma = 8.0;
        s.spike_p = 0.002;
        s.spike = 120.0;
        s.wait(20_000);
        assert_eq!(s.ghosts, [0; NUM_KEYS], "seed {seed}");
        // and it still types
        assert!(s.press(K, 1.0));
        let m = s.fe.learn_info(K).unwrap().measured;
        assert!(
            m.rest_noise >= 20 && m.rest_noise <= 90,
            "rest noise {}",
            m.rest_noise
        );
    }
}

#[test]
fn a_weak_sensor_types_from_its_second_press() {
    for seed in 1..=10 {
        let mut s = Sim::board(seed);
        s.keys[K] = KeyModel::first_board(1600.0, 350.0);
        let mut b = s.keys.map(|k| k.rest as u16);
        b[K] = 1600;
        s.fe = Frontend::new(
            &Calibration::fallback(&b, &[8; NUM_KEYS], PageError::Erased),
            Some(&b),
        );
        s.wait(300);
        s.press(K, 1.0);
        for n in 0..6 {
            assert!(
                s.press(K, 1.0),
                "seed {seed}: press {n}, span {}",
                s.span(K)
            );
        }
    }
}

#[test]
fn steno_chords_of_light_presses_register() {
    let chord = [3usize, 4, 5, 14, 15, 16, 40, 41];
    for seed in 1..=6 {
        let mut s = Sim::board(seed);
        s.act = 600;
        s.rel = 400;
        s.wait(300);
        for n in 0..12 {
            let to = s.rng.range(0.6, 0.75);
            let hit = s.press_with(&chord, to, 20, 120, 5);
            s.wait(150);
            assert!(hit.iter().all(|&h| h), "seed {seed}, chord {n}: {hit:?}");
        }
        assert_eq!(s.ghosts, [0; NUM_KEYS]);
        // the chord was not taken for a bump: the keys learned
        assert!(s.fe.learn_info(3).unwrap().presses >= 10);
    }
}

#[test]
fn a_bump_or_a_magnet_on_the_whole_board_teaches_nothing() {
    let mut s = taught(3, 10);
    let before: Vec<u16> = (0..NUM_KEYS).map(|k| s.span(k)).collect();
    let presses = s.fe.learn_info(K).unwrap().presses;
    for _ in 0..5 {
        s.shift = -900.0;
        s.wait(400);
        s.shift = 0.0;
        s.wait(300);
    }
    let after: Vec<u16> = (0..NUM_KEYS).map(|k| s.span(k)).collect();
    assert_eq!(before, after);
    assert_eq!(s.fe.learn_info(K).unwrap().presses, presses);
}

#[test]
fn drift_is_followed_and_a_held_key_is_not_taken_for_rest() {
    let mut s = taught(5, 10);
    s.act = TYPING;
    s.rel = TYPING - 50;
    // the board warms up: every rest creeps 60 LSB over 60 s
    for t in 0..600 {
        s.drift = -0.1 * f64::from(t);
        s.wait(100);
    }
    assert_eq!(s.ghosts, [0; NUM_KEYS]);
    s.act = STENO;
    s.rel = 850;
    assert!(s.press(K, 1.0));
    // a key held at 60 % for 20 s: its rest does not walk
    let rest = s.fe.rest(K);
    s.press_with(&[K], 0.6, 15, 20_000, 5);
    assert!(
        s.fe.rest(K).abs_diff(rest) <= 3,
        "{} -> {}",
        rest,
        s.fe.rest(K)
    );
    s.wait(200);
    assert!(s.press(K, 1.0));
}

#[test]
fn consistent_presses_lock_in_with_the_noise_and_spring_measured_then_short_presses_unlock() {
    let mut s = Sim::board(11);
    s.wait(300);
    let mut locked = None;
    for _ in 0..30 {
        let to = s.full();
        s.press_with(&[K], to, 15, 80, 4);
        s.wait(250);
        while let Some((k, e)) = s.fe.take_event() {
            if let (true, KeyEvent::Locked { cal, spring }) = (k == K, e) {
                locked = Some((cal, spring));
            }
        }
        if locked.is_some() {
            break;
        }
    }
    let (cal, spring): (KeyCal, u8) = locked.expect("locked in");
    let real = (-s.keys[K].span) as u16;
    assert!(
        cal.span() <= real && u32::from(cal.span()) * 100 >= u32::from(real) * 90,
        "span {} real {real}",
        cal.span()
    );
    assert!(cal.noise > 0 && cal.noise_bottom > 0);
    // 4 ms from the bottom to rest: 80 % to 20 % in about 2.4 ms = 250 thousandths a ms
    assert!((180..=255).contains(&spring), "spring {spring}");
    assert!(!s.fe.learning(K));
    assert_eq!(s.fe.learn_info(K).unwrap().state, LearnState::Locked);
    // locked: still types, the range no longer moves on a hard press
    assert!(s.press(K, 1.0));
    s.press(K, 1.3);
    assert_eq!(s.span(K), cal.span());
    // presses that stop at 70 % (the user lightened up): three in a row unlock it and it types them
    let typed: Vec<bool> = (0..6).map(|_| s.press(K, 0.7)).collect();
    assert!(matches!(
        s.fe.take_event(),
        Some((K, KeyEvent::Unlocked { .. }))
    ));
    assert!(typed[3..].iter().all(|&t| t), "{typed:?}");
}

#[test]
fn a_stored_lock_is_used_as_a_calibration_after_a_replug() {
    let mut s = taught(13, 4);
    let c = KeyCal {
        rest: 1600,
        bottom: 400,
        noise: 12,
        noise_bottom: 9,
    };
    s.fe.set_key(K, KeyCalibration::Calibrated(c));
    assert_eq!(s.fe.learn_info(K).unwrap().state, LearnState::Locked);
    assert_eq!(s.span(K), 1200);
}

/// Random keys and random mixes of presses and events: every full press after the first two types, nothing types
/// while the key is up.
#[test]
fn random_traces_never_lose_a_full_press_and_never_ghost() {
    for seed in 1..=24u64 {
        let mut s = Sim::board(seed * 7919);
        let mut r = Rng(seed * 104_729);
        let span = r.range(300.0, 1800.0);
        // near the others (a key far off them is only trusted once it has settled: `frontend`)
        let rest = r.range(1500.0, 1650.0);
        let falls = r.f() < 0.8;
        s.keys[K] = KeyModel {
            rest,
            span: if falls { -span } else { span },
            sigma: r.range(0.5, 7.0),
        };
        let mut b = s.keys.map(|k| k.rest.round() as u16);
        b[K] = rest.round() as u16;
        s.fe = Frontend::new(
            &Calibration::fallback(&b, &[8; NUM_KEYS], PageError::Erased),
            Some(&b),
        );
        s.spike_p = 0.0005;
        s.spike = 100.0;
        s.wait(300);
        let mut fulls = 0;
        for n in 0..40 {
            let p = r.f();
            if p < 0.65 {
                let to = r.range(0.95, 1.03);
                let hit = s.press(K, to);
                fulls += 1;
                assert!(
                    hit || fulls <= 2,
                    "seed {seed}, press {n} at {to:.2}: span {} real {span:.0}",
                    s.span(K)
                );
            } else if p < 0.85 {
                let to = r.range(0.5, 0.85);
                s.press(K, to);
            } else if p < 0.9 {
                s.press(K, r.range(1.05, 1.3));
            } else if p < 0.95 {
                s.shift = r.range(-400.0, 400.0);
                s.wait(r.range(2.0, 600.0) as usize);
                s.shift = 0.0;
                s.wait(200);
            } else {
                s.press_with(
                    &[K],
                    r.range(0.1, 0.3),
                    40,
                    r.range(500.0, 3000.0) as usize,
                    40,
                );
                s.wait(200);
            }
        }
        assert_eq!(s.ghosts, [0; NUM_KEYS], "seed {seed}");
        let _ = TRAVEL_FULL;
    }
}
