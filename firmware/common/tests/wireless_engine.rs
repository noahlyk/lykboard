//! Wireless-only key engine features: the per-key noise floor and the two-scan press confirm. Both are off in
//! `Engine::new`, and switching them off again gives back exactly the wired engine (`wired_golden`).

#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::float_cmp,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::map_unwrap_or,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::redundant_closure_for_method_calls,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self
)]

#[path = "wired_golden.rs"]
mod golden;
mod util;

use steno_common::calib::{CalPage, Calibration, KeyCal};
use steno_common::engine::Engine;
use steno_common::keytable::NUM_KEYS;
use steno_common::noisefloor::{
    ACTUATION_MULT, DEADZONE_MULT, HYSTERESIS_MULT, MAX_DEADZONE, NoiseFloor, SENSITIVITY_MULT,
};
use steno_common::profile::ProfileSet;
use steno_common::settings::TRAVEL_FULL;

const K: usize = 10;

fn calibration(span: u16, noise: u16, radio: bool) -> Calibration {
    let keys = [KeyCal {
        rest: 1800,
        bottom: 1800 + span,
        noise,
        noise_bottom: 0,
    }; NUM_KEYS];
    Calibration::from_page(&CalPage { keys, radio })
}

fn engine() -> Engine {
    Engine::new(ProfileSet::defaults())
}

fn step(e: &mut Engine, depth: u16) -> bool {
    let mut d = [0u16; NUM_KEYS];
    d[K] = depth;
    e.process(&d)[K]
}

#[test]
fn switching_the_wireless_features_off_gives_the_wired_engine_back() {
    let floor = NoiseFloor::from_calibration(&calibration(600, 40, true));
    let mut e = engine();
    e.set_noise_floor(Some(floor));
    e.set_confirm(true);
    // they do something while on ...
    assert!(e.confirming() && e.noise_floor().is_some());
    e.process(&[0; NUM_KEYS]);
    // ... and nothing once off
    e.set_noise_floor(None);
    e.set_confirm(false);
    e.process(&[0; NUM_KEYS]);
    let fresh = engine();
    assert_eq!(e.running_config(K), fresh.running_config(K));
    // the same engine on the golden stream, after the round trip
    let mut again = engine();
    again.set_confirm(true);
    again.set_confirm(false);
    again.set_noise_floor(Some(NoiseFloor::from_calibration(&calibration(
        600, 40, true,
    ))));
    again.set_noise_floor(None);
    assert_eq!(golden::run(again), golden::GOLDEN);
}

#[test]
fn the_floor_follows_the_formula() {
    // span 600, noise 30 counts p2p: n = ceil(30 x 1000 / 600) = 50 travel units
    let floor = NoiseFloor::from_calibration(&calibration(600, 30, true));
    assert_eq!(floor.travel_noise(K), 50);
    let mut e = engine();
    let base = *e.running_config(K).unwrap();
    e.set_noise_floor(Some(floor));
    e.process(&[0; NUM_KEYS]);
    let c = *e.running_config(K).unwrap();
    let n = 50u32;
    assert!(u32::from(c.top_deadzone) >= DEADZONE_MULT * n, "{c:?}");
    let usable = u32::from(TRAVEL_FULL - c.top_deadzone - c.bottom_deadzone);
    let scaled = |mult: u32| mult * n * u32::from(TRAVEL_FULL) / usable;
    assert!(u32::from(c.rt_press_sensitivity) >= scaled(SENSITIVITY_MULT));
    assert!(u32::from(c.rt_release_sensitivity) >= scaled(SENSITIVITY_MULT));
    assert!(u32::from(c.release_hysteresis) >= scaled(HYSTERESIS_MULT));
    assert!(u32::from(c.actuation) >= scaled(ACTUATION_MULT));
    // nothing was lowered
    assert!(c.top_deadzone >= base.top_deadzone && c.actuation >= base.actuation);
    assert!(c.rt_press_sensitivity >= base.rt_press_sensitivity);
    assert!(c.validate().is_ok());
}

#[test]
fn a_quiet_board_is_left_alone_and_a_hopeless_key_is_capped() {
    let mut e = engine();
    let base = *e.running_config(K).unwrap();
    // 4 counts at span 600: 7 travel units, far under the profile's own thresholds
    let quiet = NoiseFloor::from_calibration(&calibration(600, 4, true));
    assert!(!quiet.capped(K));
    e.set_noise_floor(Some(quiet));
    e.process(&[0; NUM_KEYS]);
    assert_eq!(*e.running_config(K).unwrap(), base);
    // 200 counts of noise at span 250: more than the key can use
    let wild = NoiseFloor::from_calibration(&calibration(250, 200, true));
    assert!(wild.capped(K));
    e.set_noise_floor(Some(wild));
    e.process(&[0; NUM_KEYS]);
    let c = *e.running_config(K).unwrap();
    assert!(c.validate().is_ok());
    assert!(u32::from(c.top_deadzone) <= MAX_DEADZONE.max(u32::from(base.top_deadzone)));
    // no calibration, no floor
    let fallback = Calibration::fallback(
        &[2000; NUM_KEYS],
        &[0; NUM_KEYS],
        steno_common::calib::PageError::Erased,
    );
    assert_eq!(NoiseFloor::from_calibration(&fallback).travel_noise(K), 0);
}

/// Edges (presses, releases) of a key that is held at `depth` with rest noise of `noise` travel units p2p added.
fn edges(e: &mut Engine, depth: i32, noise: i32, scans: usize) -> (u32, u32) {
    let mut rng = util::Rng::new(7);
    let (mut p, mut r, mut last) = (0, 0, false);
    // first lift off from rest, then hold
    for i in 0..scans {
        let target = if i < 50 { depth * i as i32 / 50 } else { depth };
        let jitter = rng.range(-i64::from(noise) / 2, i64::from(noise) / 2) as i32;
        let down = step(e, (target + jitter).clamp(0, 1000) as u16);
        p += u32::from(down && !last);
        r += u32::from(!down && last);
        last = down;
    }
    (p, r)
}

#[test]
fn a_held_key_does_not_chatter_with_its_noise_floor() {
    // 80 units p2p of noise (48 counts at span 600) on a key held just past actuation: the profile's own 60-unit
    // rapid trigger sensitivity chatters, the key's own floor does not
    let noise_counts = 48;
    let hold = 440;
    let mut plain = engine();
    let (p, r) = edges(&mut plain, hold, 80, 5000);
    assert!(p + r > 4, "the control chatters: {p} {r}");
    let mut e = engine();
    e.set_noise_floor(Some(NoiseFloor::from_calibration(&calibration(
        600,
        noise_counts,
        true,
    ))));
    let (p, r) = edges(&mut e, hold, 80, 5000);
    assert!(p <= 1 && r == 0, "{p} presses {r} releases");
}

#[test]
fn a_press_needs_two_scans_in_a_row_and_a_release_is_immediate() {
    let mut e = engine();
    e.set_confirm(true);
    // one scan over the threshold, then gone: a single-sample burst never types
    assert!(!step(&mut e, 0));
    assert!(!step(&mut e, 900));
    assert!(!step(&mut e, 0));
    assert!(!step(&mut e, 0));
    // two scans: down at the second
    assert!(!step(&mut e, 900));
    assert!(step(&mut e, 900));
    assert!(step(&mut e, 900));
    // up at once
    assert!(!step(&mut e, 0));
    // the wired engine types at the first scan
    let mut w = engine();
    assert!(step(&mut w, 900));
}

#[test]
fn switching_confirm_does_not_press_or_release() {
    let mut e = engine();
    assert!(step(&mut e, 900));
    e.set_confirm(true);
    assert!(step(&mut e, 900), "held key stays down");
    e.set_confirm(false);
    assert!(step(&mut e, 900));
    assert!(!step(&mut e, 0));
    // confirm on with nothing held: nothing appears
    e.set_confirm(true);
    for _ in 0..5 {
        assert!(!step(&mut e, 0));
    }
}

#[test]
fn the_page_remembers_whether_its_noise_was_measured_with_the_radio() {
    let keys = [KeyCal {
        rest: 1800,
        bottom: 2400,
        noise: 5,
        noise_bottom: 0,
    }; NUM_KEYS];
    let wired = CalPage { keys, radio: false };
    let radio = CalPage { keys, radio: true };
    // wired pages are byte for byte what they were (the flag word was 0)
    assert_eq!(wired.serialize()[12..16], [0, 0, 0, 0]);
    assert_eq!(CalPage::deserialize(&wired.serialize()).unwrap(), wired);
    assert_eq!(CalPage::deserialize(&radio.serialize()).unwrap(), radio);
    assert!(Calibration::from_page(&radio).radio && !Calibration::from_page(&wired).radio);
}

mod blanking {
    use steno_common::blanking::{Blanking, MAX_HOLD};
    use steno_common::keytable::NUM_KEYS;

    const fn scan(v: u16) -> [u16; NUM_KEYS] {
        [v; NUM_KEYS]
    }

    #[test]
    fn off_it_touches_nothing() {
        let mut b = Blanking::new();
        assert!(!b.enabled());
        for i in 0..100u16 {
            let mut k = scan(i);
            assert!(!b.filter(i % 2 == 0, &mut k));
            assert_eq!(k, scan(i));
        }
        assert_eq!((b.blanked, b.forced), (0, 0));
    }

    #[test]
    fn an_overlapped_scan_is_replaced_by_the_one_before() {
        let mut b = Blanking::new();
        b.set_enabled(true);
        let mut k = scan(100);
        assert!(!b.filter(false, &mut k));
        let mut k = scan(999);
        assert!(b.filter(true, &mut k));
        assert_eq!(k, scan(100));
        let mut k = scan(101);
        assert!(!b.filter(false, &mut k));
        assert_eq!(k, scan(101));
        assert_eq!((b.blanked, b.forced), (1, 0));
    }

    #[test]
    fn a_stuck_line_cannot_freeze_the_keys() {
        let mut b = Blanking::new();
        b.set_enabled(true);
        let mut k = scan(0);
        b.filter(false, &mut k);
        let mut used = 0;
        for i in 1..=100u16 {
            let mut k = scan(i);
            if !b.filter(true, &mut k) {
                used += 1;
                assert_eq!(k, scan(i), "a used scan is passed on untouched");
            }
        }
        // every (MAX_HOLD + 1)th scan gets through
        assert_eq!(used, 100 / (u16::from(MAX_HOLD) + 1));
        assert_eq!(b.forced, u32::from(used));
    }

    #[test]
    fn the_first_scan_has_nothing_to_hold() {
        let mut b = Blanking::new();
        b.set_enabled(true);
        let mut k = scan(7);
        assert!(!b.filter(true, &mut k));
        assert_eq!(k, scan(7));
        assert_eq!(b.forced, 1);
        // switching off and on forgets the old scan
        b.set_enabled(false);
        b.set_enabled(true);
        let mut k = scan(9);
        assert!(!b.filter(true, &mut k));
        assert_eq!(k, scan(9));
    }
}
