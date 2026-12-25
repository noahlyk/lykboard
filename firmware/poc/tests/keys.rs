//! Every-key bench test logic on the host: fitted detection, press / release, typing.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

use steno_common::keytable::{KEY_IDS, NUM_KEYS};
use steno_poc::{
    CONFIRM_SAMPLES, FITTED_REST, KEY_REST_SAMPLES, KEY_SETTLE_SAMPLES, KeyDetect, KeyEdge,
    PRESS_DROP, RELEASE_DROP, char_report, typed,
};

/// No edges.
const NONE: [KeyEdge; 0] = [];
const START: u16 = KEY_SETTLE_SAMPLES + KEY_REST_SAMPLES;

/// Feeds `v` `n` times; returns every edge seen.
fn feed(k: &mut KeyDetect, v: u16, n: u32) -> Vec<KeyEdge> {
    (0..n).filter_map(|_| k.update(v)).collect()
}

/// A key past its start with a still rest of `rest`.
fn started(rest: u16) -> KeyDetect {
    let mut k = KeyDetect::new();
    assert_eq!(feed(&mut k, rest, u32::from(START)), NONE);
    assert!(k.ready());
    k
}

#[test]
fn rest_is_the_mean_after_the_settle_samples() {
    let mut k = KeyDetect::new();
    // settle samples are ignored
    feed(&mut k, 0, u32::from(KEY_SETTLE_SAMPLES));
    assert!(!k.ready());
    for i in 0..KEY_REST_SAMPLES {
        k.update(if i % 2 == 0 { 1500 } else { 1600 });
    }
    assert!(k.ready());
    assert_eq!(k.rest(), 1550);
    assert!(k.fitted());
}

#[test]
fn fitted_threshold() {
    assert!(started(FITTED_REST).fitted());
    assert!(!started(FITTED_REST - 1).fitted());
    assert!(started(1750).fitted());
}

#[test]
fn gnd_tied_input_is_never_fitted_and_never_presses() {
    let mut k = started(0);
    assert_eq!(feed(&mut k, 0, 100_000), NONE);
    assert!(!k.fitted());
}

#[test]
fn empty_socket_wander_never_triggers() {
    // floats about 430-1100 and wanders: a slow sweep plus fast jitter over the whole range, for a minute
    for base in [430u16, 700, 1000] {
        let mut k = KeyDetect::new();
        let mut edges = 0;
        for t in 0..60_000u32 {
            let slow = ((t / 7) % 200) as i32 - 100; // -100..100 triangle-ish
            let fast = [0, 37, -41, 12, -8, 29][(t % 6) as usize];
            let v = (i32::from(base) + slow + fast).clamp(430, 1100) as u16;
            edges += usize::from(k.update(v).is_some());
        }
        assert_eq!(edges, 0, "base {base}");
        assert!(!k.fitted(), "base {base}");
    }
}

#[test]
fn press_and_release_with_hysteresis_one_press_while_held() {
    let rest = 1500;
    let mut k = started(rest);
    // just above the press level: nothing
    assert_eq!(feed(&mut k, rest - PRESS_DROP + 1, 100), NONE);
    // at the press level: one press after CONFIRM_SAMPLES, none while held
    let mut seen = Vec::new();
    for i in 0..1000 {
        if let Some(e) = k.update(350) {
            seen.push((i, e));
        }
    }
    assert_eq!(seen, vec![(u32::from(CONFIRM_SAMPLES) - 1, KeyEdge::Press)]);
    assert!(k.down());
    // between the release and press levels: still held
    assert_eq!(feed(&mut k, rest - RELEASE_DROP - 1, 1000), NONE);
    assert!(k.down());
    // back within RELEASE_DROP of rest: released
    assert_eq!(
        feed(&mut k, rest - RELEASE_DROP, 10),
        vec![KeyEdge::Release]
    );
    assert!(!k.down());
    // and again
    assert_eq!(feed(&mut k, 350, 10), vec![KeyEdge::Press]);
    assert_eq!(feed(&mut k, rest, 10), vec![KeyEdge::Release]);
}

#[test]
fn one_sample_spike_does_not_press_or_release() {
    let rest = 1500;
    let mut k = started(rest);
    for _ in 0..50 {
        assert_eq!(k.update(300), None);
        assert_eq!(k.update(rest), None);
    }
    assert_eq!(feed(&mut k, 300, 2), vec![KeyEdge::Press]);
    for _ in 0..50 {
        assert_eq!(k.update(rest), None);
        assert_eq!(k.update(300), None);
    }
    assert!(k.down());
}

#[test]
fn rest_follows_slow_drift_but_not_a_press() {
    let mut k = started(1500);
    // drifts up by 40 counts: within the band, rest follows
    feed(&mut k, 1540, 10_000);
    assert!(k.rest().abs_diff(1540) <= 2, "rest {}", k.rest());
    // a long press does not pull rest down
    feed(&mut k, 350, 20_000);
    assert!(k.rest().abs_diff(1540) <= 2, "rest {}", k.rest());
    // a half press held outside the band, not pressed: rest stays
    feed(&mut k, 1540, 10);
    feed(&mut k, 1300, 20_000);
    assert!(k.rest().abs_diff(1540) <= 2, "rest {}", k.rest());
}

#[test]
fn key_held_at_power_up_becomes_fitted_once_released() {
    let mut k = started(350);
    assert!(!k.fitted());
    assert_eq!(feed(&mut k, 1500, 1000), NONE);
    assert!(k.fitted());
    assert_eq!(feed(&mut k, 350, 10), vec![KeyEdge::Press]);
}

#[test]
fn every_key_name_types() {
    for id in KEY_IDS.iter().take(NUM_KEYS) {
        for c in typed(id) {
            assert!(char_report(c).is_some(), "{id}: {}", c as char);
        }
    }
    let s: Vec<u8> = typed("R6C13").collect();
    assert_eq!(s, b"R6C13 ");
}

#[test]
fn char_reports() {
    assert_eq!(char_report(b'R'), Some([0x02, 0, 0x15, 0, 0, 0, 0, 0]));
    assert_eq!(char_report(b'C'), Some([0x02, 0, 0x06, 0, 0, 0, 0, 0]));
    assert_eq!(char_report(b'T'), Some([0x02, 0, 0x17, 0, 0, 0, 0, 0]));
    assert_eq!(char_report(b'r'), Some([0, 0, 0x15, 0, 0, 0, 0, 0]));
    assert_eq!(char_report(b'1'), Some([0, 0, 0x1E, 0, 0, 0, 0, 0]));
    assert_eq!(char_report(b'9'), Some([0, 0, 0x26, 0, 0, 0, 0, 0]));
    assert_eq!(char_report(b'0'), Some([0, 0, 0x27, 0, 0, 0, 0, 0]));
    assert_eq!(char_report(b' '), Some([0, 0, 0x2C, 0, 0, 0, 0, 0]));
    assert_eq!(char_report(b'-'), None);
}
