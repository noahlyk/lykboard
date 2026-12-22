//! Travel learned on the fly for keys with no calibration (`learn`, and how `calib` and `frontend` use it).

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

use steno_common::calib::{
    CalPage, Calibration, KeyCal, KeyCalibration, MIN_SPAN, NOISY_REST_P2P, PageError,
};
use steno_common::frontend::Frontend;
use steno_common::keytable::NUM_KEYS;
use steno_common::learn::{Baseline, MID_SCALE, RestLimits, Travel};
use steno_common::settings::TRAVEL_FULL;

#[test]
fn baseline_mean_and_spread() {
    let mut b = Baseline::new();
    assert_eq!(b.noise(), u16::MAX, "nothing measured is not quiet");
    for r in [2000, 2010, 1990, 2003, 9999] {
        b.add(r);
    }
    assert_eq!(b.count(), 5);
    assert_eq!(b.level(), (2000 + 2010 + 1990 + 2003 + 4095 + 2) / 5);
    assert_eq!(b.noise(), 4095 - 1990, "clamped to the ADC range");
}

#[test]
fn the_firmware_band_is_bootkeys_600_counts_around_mid_scale_and_the_noisy_limit() {
    let l = RestLimits::FIRMWARE;
    assert_eq!((l.min, l.max, l.max_noise), (1448, 2648, NOISY_REST_P2P));
    assert_eq!(MID_SCALE, 2048);
    assert!(l.credible(1448, 48) && l.credible(2648, 0) && l.credible(2048, 10));
    for (level, noise) in [
        (1447, 0),
        (2649, 0),
        (0, 0),
        (4095, 0),
        (2048, 49),
        (2048, u16::MAX),
    ] {
        assert!(!l.credible(level, noise), "{level} {noise}");
    }
    let poc = RestLimits::off_the_rails(32, 150);
    assert!(!poc.credible(32, 0) && poc.credible(33, 0) && poc.credible(4062, 150));
    assert!(!poc.credible(4063, 0) && !poc.credible(2000, 151));
}

#[test]
fn travel_locks_its_direction_at_min_span_and_only_grows() {
    for sign in [1i32, -1] {
        let at = |d: i32| (2000 + sign * d) as u16;
        let mut t = Travel::firmware(2000);
        t.feed(at(-150)); // the other way, before the lock: counts
        assert_eq!(t.bottom(), at(-150));
        assert!(!t.learned());
        assert_eq!(t.depth(at(-150)), 0);
        t.feed(at(199));
        assert_eq!((t.travel(), t.learned()), (199, false));
        assert_eq!(t.depth(at(199)), 0, "no depth before min_span");
        t.feed(at(200));
        assert!(t.learned());
        assert_eq!(t.depth(at(200)), TRAVEL_FULL);
        t.feed(at(-900)); // the other way after the lock: ignored
        assert_eq!(t.bottom(), at(200));
        t.feed(at(150)); // shallower: ignored
        t.feed(at(800));
        assert_eq!(t.travel(), 800);
        assert_eq!(t.depth(at(400)), TRAVEL_FULL / 2);
        assert_eq!(t.depth(at(-100)), 0, "the other way counts as rest");
        let c = t.cal().unwrap();
        for d in (-300..1000).step_by(7) {
            assert_eq!(t.depth(at(d)), c.distance(at(d)), "sign {sign} dev {d}");
        }
    }
}

const QUIET: [u16; NUM_KEYS] = [3; NUM_KEYS];
const KEY: usize = 7;

fn fallback(rest: u16, noise: u16) -> Calibration {
    let mut r = [2040u16; NUM_KEYS];
    let mut n = QUIET;
    r[KEY] = rest;
    n[KEY] = noise;
    Calibration::fallback(&r, &n, PageError::Erased)
}

/// Runs `scans` scans with every key at 2040 but `KEY` at `v`; returns `KEY`'s depth.
fn hold(fe: &mut Frontend, v: u16, scans: usize) -> u16 {
    let mut raw = [2040u16; NUM_KEYS];
    raw[KEY] = v;
    let mut d = [0u16; NUM_KEYS];
    for _ in 0..scans {
        fe.process(&raw, &mut d);
    }
    assert!(
        d.iter().enumerate().all(|(i, &x)| i == KEY || x == 0),
        "only the moved key has depth"
    );
    d[KEY]
}

/// Long enough for the filter to settle and the key to be visited (once every `NUM_KEYS` scans).
const SETTLE: usize = 400;

#[test]
fn a_learned_key_reaches_the_calibrated_depth_in_both_polarities() {
    for (rest, bottom) in [(1900u16, 2700u16), (2200, 1300)] {
        let mut fe = Frontend::new(&fallback(rest, 10), None);
        fe.set_tracking(false);
        assert!(fe.learning(KEY));
        assert_eq!(hold(&mut fe, rest, SETTLE), 0);
        // the first full press: the depth is full as soon as the travel passes MIN_SPAN
        assert_eq!(hold(&mut fe, bottom, SETTLE), TRAVEL_FULL);
        let learned = fe.learned(KEY).expect("learned");
        assert_eq!((learned.rest, learned.bottom), (rest, bottom));
        // from then on the depth is exactly the one a calibration with the same rest and bottom gives
        let cal = KeyCal {
            rest,
            bottom,
            noise: 0,
            noise_bottom: 0,
        };
        for frac in [0u32, 1, 3, 5, 8, 10] {
            let v =
                (i32::from(rest) + (i32::from(bottom) - i32::from(rest)) * frac as i32 / 10) as u16;
            let d = hold(&mut fe, v, SETTLE);
            assert_eq!(d, cal.distance(v), "rest {rest} bottom {bottom} at {v}");
            assert!(d.abs_diff((frac * 100) as u16) <= 1);
        }
        // past rest the other way: 0
        let away = if bottom > rest {
            rest - 150
        } else {
            rest + 150
        };
        assert_eq!(hold(&mut fe, away, SETTLE), 0);
    }
}

#[test]
fn no_depth_before_min_span() {
    for dir in [1i32, -1] {
        let mut fe = Frontend::new(&fallback(2000, 10), None);
        for dev in (0..i32::from(MIN_SPAN) - 8).step_by(10) {
            assert_eq!(
                hold(&mut fe, (2000 + dir * dev) as u16, 100),
                0,
                "dev {dev}"
            );
        }
        assert_eq!(fe.learned(KEY), None);
        // noise around rest for a long time: never
        for i in 0..2000 {
            let v = 2000 + ((i * 37) % 120) as u16 - 60;
            assert_eq!(hold(&mut fe, v, 3), 0);
        }
        assert_eq!(fe.learned(KEY), None);
    }
}

#[test]
fn a_stored_calibration_always_wins() {
    let mut keys = [KeyCal {
        rest: 2000,
        bottom: 2400,
        noise: 4,
        noise_bottom: 0,
    }; NUM_KEYS];
    keys[3] = KeyCal::DISABLED;
    let page = CalPage { keys, radio: false }.serialize();
    let cal = Calibration::load(&page, &[2040; NUM_KEYS], &QUIET);
    assert!(cal.is_calibrated());
    let mut fe = Frontend::new(&cal, None);
    fe.set_tracking(false);
    for k in 0..NUM_KEYS {
        assert!(!fe.learning(k));
    }
    // every key at rest, then KEY far beyond its stored bottom, then half way: the stored span (400) still rules
    let mut d = [0u16; NUM_KEYS];
    for _ in 0..SETTLE {
        fe.process(&[2000; NUM_KEYS], &mut d);
    }
    let mut raw = [2000u16; NUM_KEYS];
    raw[KEY] = 3500;
    for _ in 0..SETTLE {
        fe.process(&raw, &mut d);
    }
    assert_eq!(fe.learned(KEY), None);
    raw[KEY] = 2200;
    for _ in 0..SETTLE {
        fe.process(&raw, &mut d);
    }
    assert_eq!(d[KEY], TRAVEL_FULL / 2);
    // a key the page disables stays disabled, whatever it reads
    raw[3] = 3500;
    for _ in 0..SETTLE {
        fe.process(&raw, &mut d);
    }
    assert_eq!(d[3], 0);
    assert!(!fe.learning(3));
}

#[test]
fn implausible_or_noisy_rests_stay_disabled_and_never_press() {
    for (rest, noise) in [
        (0, 0),
        (4095, 0),
        (40, 2),
        (1447, 5),
        (2649, 5),
        (3800, 1),
        (2048, NOISY_REST_P2P + 1),
        (2048, u16::MAX),
    ] {
        let cal = fallback(rest, noise);
        assert_eq!(cal.keys[KEY], KeyCalibration::Disabled, "{rest} {noise}");
        let mut fe = Frontend::new(&cal, None);
        assert!(!fe.learning(KEY));
        // swing it over the whole range, both ways, many times
        for _ in 0..20 {
            for v in [rest, 0, 4095, 1000, 3000, rest] {
                assert_eq!(hold(&mut fe, v, 50), 0, "{rest} {noise} at {v}");
            }
        }
        assert_eq!(fe.learned(KEY), None);
    }
    // the edges of the band are credible
    for rest in [1448, 2648] {
        assert_eq!(
            fallback(rest, NOISY_REST_P2P).keys[KEY],
            KeyCalibration::Fallback { rest }
        );
    }
}

/// The partly built board: one sensor fitted, every other input dead at a rail or noisy. The real key learns and
/// works; nothing else ever has depth.
#[test]
fn one_fitted_sensor_among_dead_inputs() {
    let mut rest = [0u16; NUM_KEYS];
    let mut noise = [0u16; NUM_KEYS];
    for i in 0..NUM_KEYS {
        (rest[i], noise[i]) = match i % 3 {
            0 => (0, 0),
            1 => (4095, 2),
            _ => (2048, 900), // floating: anything
        };
    }
    rest[0] = 1850;
    noise[0] = 12;
    let cal = Calibration::fallback(&rest, &noise, PageError::Erased);
    assert_eq!(cal.keys[0], KeyCalibration::Fallback { rest: 1850 });
    assert!(cal.keys[1..].iter().all(|k| *k == KeyCalibration::Disabled));
    let mut fe = Frontend::new(&cal, Some(&rest));
    let mut d = [0u16; NUM_KEYS];
    let mut seed = 1u32;
    let mut full = 0;
    for scan in 0..20_000u32 {
        let mut raw = [0u16; NUM_KEYS];
        for (i, r) in raw.iter_mut().enumerate() {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *r = (seed >> 20) as u16; // the dead inputs read anything
            if i == 0 {
                // presses down to 1350 (falling), 400 scans down, 400 up
                *r = if (scan / 400) % 2 == 1 { 1350 } else { 1850 };
            }
        }
        fe.process(&raw, &mut d);
        assert!(d[1..].iter().all(|&x| x == 0), "scan {scan}");
        full += u32::from(d[0] == TRAVEL_FULL);
    }
    let c = fe.learned(0).unwrap();
    assert_eq!((c.rest, c.bottom), (1850, 1350));
    assert!(
        full > 5000,
        "the fitted key reached full depth for {full} scans"
    );
}
