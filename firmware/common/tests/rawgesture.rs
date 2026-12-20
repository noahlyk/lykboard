//! The Fn + Space gesture that enters and leaves the raw profile: a plain counter, no clock.

#![allow(clippy::missing_const_for_fn)]

use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::rawgesture::{RawGesture, TAPS_TO_ENTER, Tap, without_fn_space};

fn k(id: &str) -> usize {
    key_index(id).unwrap()
}

fn keys(ids: &[&str]) -> [bool; NUM_KEYS] {
    let mut d = [false; NUM_KEYS];
    for id in ids {
        d[k(id)] = true;
    }
    d
}

const FN: &str = "R6C11";
const SPACE: &str = "T1";

/// One tap: Fn and Space down, then up.
fn tap(g: &mut RawGesture, in_raw: bool) -> Tap {
    let t = g.scan(&keys(&[FN, SPACE]), in_raw);
    g.scan(&keys(&[]), in_raw);
    t
}

#[test]
fn the_third_tap_in_a_row_enters() {
    assert_eq!(TAPS_TO_ENTER, 3);
    let mut g = RawGesture::new();
    assert_eq!(tap(&mut g, false), Tap::None);
    assert_eq!(g.count(), 1);
    assert_eq!(tap(&mut g, false), Tap::None);
    assert_eq!(g.count(), 2);
    assert_eq!(tap(&mut g, false), Tap::Enter);
    assert_eq!(g.count(), 0, "entering resets the counter");
}

#[test]
fn another_key_going_down_resets_the_counter() {
    for other in ["R4C2", "R1C1", "R4C1", SPACE, "R6C3"] {
        let mut g = RawGesture::new();
        tap(&mut g, false);
        tap(&mut g, false);
        assert_eq!(g.count(), 2);
        g.scan(&keys(&[other]), false);
        g.scan(&keys(&[]), false);
        assert_eq!(g.count(), 0, "{other}");
        assert_eq!(tap(&mut g, false), Tap::None, "{other}");
        assert_eq!(tap(&mut g, false), Tap::None, "{other}");
        assert_eq!(tap(&mut g, false), Tap::Enter, "{other}: three more");
    }
}

#[test]
fn fn_alone_does_not_reset_and_neither_does_time() {
    let mut g = RawGesture::new();
    tap(&mut g, false);
    for _ in 0..3 {
        g.scan(&keys(&[FN]), false);
        g.scan(&keys(&[]), false);
    }
    for _ in 0..100_000 {
        g.scan(&keys(&[]), false);
    }
    assert_eq!(g.count(), 1);
}

#[test]
fn a_key_held_through_the_taps_is_not_a_new_key_but_a_key_added_is() {
    let mut g = RawGesture::new();
    // Fn held, Space tapped three times
    g.scan(&keys(&[FN]), false);
    assert_eq!(g.scan(&keys(&[FN, SPACE]), false), Tap::None);
    g.scan(&keys(&[FN]), false);
    assert_eq!(g.scan(&keys(&[FN, SPACE]), false), Tap::None);
    // another key held at the same time as one more tap: it was pressed after the second tap, so it resets
    g.scan(&keys(&[FN, "R4C2"]), false);
    assert_eq!(g.count(), 0);
    assert_eq!(g.scan(&keys(&[FN, "R4C2", SPACE]), false), Tap::None);
    assert_eq!(g.count(), 1);
}

#[test]
fn holding_both_keys_is_one_tap_and_either_order_counts() {
    let mut g = RawGesture::new();
    g.scan(&keys(&[SPACE]), false); // Space without Fn: another key
    assert_eq!(
        g.scan(&keys(&[SPACE, FN]), false),
        Tap::None,
        "Fn lands last: a tap"
    );
    assert_eq!(g.count(), 1);
    for _ in 0..500 {
        assert_eq!(g.scan(&keys(&[SPACE, FN]), false), Tap::None);
    }
    assert_eq!(g.count(), 1, "holding is one tap");
}

#[test]
fn in_raw_one_tap_leaves_and_the_counter_is_zero() {
    let mut g = RawGesture::new();
    assert_eq!(tap(&mut g, true), Tap::Leave);
    assert_eq!(g.count(), 0);
    // out of raw again: three taps are needed
    assert_eq!(tap(&mut g, false), Tap::None);
    assert_eq!(tap(&mut g, false), Tap::None);
    assert_eq!(tap(&mut g, false), Tap::Enter);
    // leaving after taps counted outside raw
    let mut g = RawGesture::new();
    tap(&mut g, false);
    assert_eq!(tap(&mut g, true), Tap::Leave);
    assert_eq!(g.count(), 0);
}

#[test]
fn space_is_taken_out_while_fn_is_down() {
    let mut d = keys(&[FN, SPACE, "R4C2"]);
    without_fn_space(&mut d);
    assert!(!d[k(SPACE)] && d[k(FN)] && d[k("R4C2")]);
    let mut d = keys(&[SPACE]);
    without_fn_space(&mut d);
    assert!(d[k(SPACE)], "a plain Space stays");
}
