//! Mod-tap through the engine (keymux `actions/mt.rs`, the timing tests in `actions/mod.rs`). F is
//! `MT(F, LSFT)` and D is `MT(D, LCTL)` on the left hand, J is `MT(J, RCTL)` on the right hand; A, S (left) and
//! K, L (right) are plain keys.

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
    clippy::unused_self,
    clippy::missing_const_for_fn,
    clippy::assert_is_empty
)]

mod common;
use common::*;
use keyengine::Hand;
use keyengine::engine::{Action, Timing};
use keyengine::mt::MtConfig;

const K: u8 = 0x0E;
const L: u8 = 0x0F;

fn processor(cfg: MtConfig) -> P {
    let mut m = Map::new(1);
    m.set(0, F, Action::ModTap(F, LSFT))
        .set(0, D, Action::ModTap(D, LCTL))
        .set(0, J, Action::ModTap(J, RCTL));
    for k in [J, K, L] {
        m.hands[k as usize] = Hand::Right;
    }
    m.hands[S as usize] = Hand::Left;
    P::new(m, cfg, Timing::DEFAULT)
}

fn default() -> P {
    processor(MtConfig::DEFAULT)
}

#[test]
fn a_mod_tap_is_judged_by_when_it_happened() {
    let mut p = processor(MtConfig {
        hold_do_nothing_emits_tap: false,
        adaptive_timing: false,
        ..MtConfig::DEFAULT
    });
    assert_eq!(p.press(F, 1000), none());
    assert_eq!(p.release(F, 1050), tap(F));
    assert_eq!(p.press(F, 2000), none());
    assert_eq!(p.release(F, 2300), tap(LSFT), "held past the term: a hold");
}

#[test]
fn a_hold_that_did_nothing_types_the_tap_key_by_default() {
    let mut p = default();
    p.press(F, 1000);
    assert_eq!(p.release(F, 1400), tap(F));
}

#[test]
fn permissive_hold_puts_the_modifier_down_before_the_other_key() {
    let mut p = default();
    p.press(F, 1000);
    // Right hand, after the chord window: plain permissive hold.
    assert_eq!(p.press(K, 1100), vec![(LSFT, true), (K, true)]);
    assert_eq!(p.release(K, 1150), up(K));
    assert_eq!(p.release(F, 1200), up(LSFT));
}

#[test]
fn a_same_hand_roll_is_the_tap_key_and_it_comes_up_with_the_mod_tap() {
    let mut p = default();
    p.press(F, 1000);
    assert_eq!(p.press(S, 1040), vec![(F, true), (S, true)]);
    assert_eq!(
        p.release(F, 1060),
        up(F),
        "the board releases the rolled tap key (keymux leaves it down)"
    );
    assert_eq!(p.release(S, 1080), up(S));
}

#[test]
fn a_same_hand_key_after_the_roll_window_is_permissive_hold() {
    let mut p = default();
    p.press(F, 1000);
    assert_eq!(p.press(S, 1200), vec![(LSFT, true), (S, true)]);
}

#[test]
fn an_opposite_hand_chord_is_a_hold() {
    let mut p = processor(MtConfig {
        permissive_hold: false,
        ..MtConfig::DEFAULT
    });
    p.press(F, 1000);
    assert_eq!(p.press(K, 1030), vec![(LSFT, true), (K, true)]);
    // Outside the chord window, with permissive hold off: undecided, decided at release by time.
    let mut p = processor(MtConfig {
        permissive_hold: false,
        ..MtConfig::DEFAULT
    });
    p.press(F, 1000);
    assert_eq!(p.press(K, 1080), down(K));
    assert_eq!(p.release(F, 1100), tap(F));
}

#[test]
fn nothing_decides_early_with_every_rule_off() {
    let mut p = processor(MtConfig {
        permissive_hold: false,
        same_hand_roll_detection: false,
        opposite_hand_chord_detection: false,
        ..MtConfig::DEFAULT
    });
    p.press(F, 1000);
    assert_eq!(p.press(K, 1010), down(K));
    assert_eq!(p.release(F, 1020), tap(F));
}

#[test]
fn two_undecided_mod_taps_on_one_hand_both_hold() {
    let mut p = processor(MtConfig {
        permissive_hold: false,
        ..MtConfig::DEFAULT
    });
    p.press(F, 1000);
    assert_eq!(
        p.press(D, 1200),
        none(),
        "after the roll window: neither decided"
    );
    assert_eq!(
        p.press(K, 1300),
        vec![(LSFT, true), (LCTL, true), (K, true)],
        "in the order they went down"
    );
    assert_eq!(p.release(D, 1400), up(LCTL));
    assert_eq!(p.release(F, 1410), up(LSFT));
}

#[test]
fn a_mod_tap_on_the_other_hand_of_a_held_modifier_unwraps_to_its_tap_key() {
    let mut p = default();
    p.press(J, 1000);
    assert_eq!(p.press(L, 1200), vec![(RCTL, true), (L, true)]);
    assert_eq!(
        p.press(F, 1300),
        down(F),
        "cross-hand unwrap: F at once, not Shift"
    );
    assert_eq!(p.release(F, 1350), up(F));
    p.release(L, 1360);
    assert_eq!(p.release(J, 1400), up(RCTL));
    // With unwrap off it is an ordinary undecided mod-tap.
    let mut p = processor(MtConfig {
        cross_hand_unwrap: false,
        ..MtConfig::DEFAULT
    });
    p.press(J, 1000);
    p.press(L, 1200);
    assert_eq!(p.press(F, 1300), none());
}

#[test]
fn double_tap_then_hold_holds_the_tap_key() {
    let mut p = processor(MtConfig {
        double_tap_then_hold: true,
        ..MtConfig::DEFAULT
    });
    p.press(F, 1000);
    assert_eq!(p.release(F, 1050), tap(F));
    assert_eq!(p.press(F, 1200), down(F), "inside the 300 ms window");
    assert_eq!(p.release(F, 2000), up(F));
    // Outside the window it is a mod-tap again.
    p.press(F, 2400);
    assert_eq!(p.release(F, 2420), tap(F));
    assert_eq!(p.press(F, 2900), none());
}

#[test]
fn adaptive_timing_moves_the_threshold_with_the_taps() {
    let cfg = MtConfig {
        adaptive_timing: true,
        hold_do_nothing_emits_tap: false,
        ..MtConfig::DEFAULT
    };
    let mut p = processor(cfg);
    assert_eq!(p.e.mt().threshold(F as usize), 130);
    p.press(F, 1000);
    p.release(F, 1050);
    let s = p.e.mt().stats(F as usize).unwrap();
    assert_eq!(s.samples, 1);
    assert!((s.avg_tap_ms - 50.0).abs() < 1e-3);
    // keymux: 0.02 * (50 + 30) + 0.98 * 130 = 129.0
    assert!((s.threshold_ms - 129.0).abs() < 1e-3, "{}", s.threshold_ms);
    assert_eq!(p.e.mt().threshold(F as usize), 129);
    p.press(F, 2000);
    assert_eq!(p.release(F, 2129), tap(LSFT), "129 ms is now a hold");
    // Many quick taps pull it down to the clamp's floor at most.
    for i in 0..2000 {
        let t = 10_000 + i * 100;
        p.press(F, t);
        p.release(F, t + 10);
    }
    let thr = p.e.mt().stats(F as usize).unwrap().threshold_ms;
    assert!((50.0..=60.0).contains(&thr), "{thr}");
}

#[test]
fn learning_paused_keeps_the_statistics() {
    let mut p = processor(MtConfig {
        adaptive_timing: true,
        ..MtConfig::DEFAULT
    });
    p.e.set_learning(false);
    p.press(F, 1000);
    p.release(F, 1050);
    assert_eq!(p.e.mt().stats(F as usize).unwrap().samples, 0);
    assert_eq!(p.e.tap_stats().get(F as usize).unwrap().samples, 0);
}

#[test]
fn tap_statistics_learn_every_key_as_the_keyboard_timed_it() {
    let mut p = default();
    p.press(A, 1000);
    p.release(A, 1050);
    let a = p.e.tap_stats().get(A as usize).unwrap();
    assert_eq!(a.samples, 1);
    assert!((a.avg_tap_ms - 50.0).abs() < 1.0);
    // A press of 130 ms or more is not a tap.
    p.press(A, 2000);
    p.release(A, 2200);
    assert_eq!(p.e.tap_stats().get(A as usize).unwrap().samples, 1);
}

#[test]
fn predictive_scoring_favours_hold_when_another_mod_tap_is_undecided() {
    let mut p = processor(MtConfig {
        predictive_scoring: true,
        permissive_hold: false,
        same_hand_roll_detection: false,
        opposite_hand_chord_detection: false,
        multi_mod_detection: false,
        hold_do_nothing_emits_tap: false,
        ..MtConfig::DEFAULT
    });
    // Alone: score 0, a short press is a tap.
    p.press(J, 1000);
    assert_eq!(p.release(J, 1020), tap(J));
    // With F undecided when J goes down: score 0.3, still a tap (needs > 0.5).
    p.press(F, 2000);
    p.press(J, 2010);
    assert_eq!(p.release(J, 2020), tap(J));
}

#[test]
fn layer_change_never_changes_a_held_mod_tap() {
    let mut m = Map::new(2);
    m.set(0, F, Action::ModTap(F, LSFT))
        .set(0, A, Action::Mo(1))
        .set(1, F, Action::Key(C));
    let mut p = P::with(m);
    p.press(F, 1000);
    p.press(A, 1010); // a layer key does not resolve the mod-tap
    assert_eq!(p.release(F, 1020), tap(F));
}

/// keymux's `fix/mt-roll-release`: every key a mod-tap presses is released, whatever order the two keys come up in
/// and with or without permissive hold; nothing stays down and the next tap works.
#[test]
fn every_key_a_rolled_mod_tap_presses_is_released() {
    for permissive_hold in [true, false] {
        for nested in [false, true] {
            // S (plain) and D (mod-tap), same hand as F, within the roll window
            for second in [S, D] {
                let mut p = processor(MtConfig {
                    permissive_hold,
                    ..MtConfig::DEFAULT
                });
                let mut ev = p.press(F, 0);
                ev.extend(p.press(second, 50));
                let (one, two) = if nested { (second, F) } else { (F, second) };
                ev.extend(p.release(one, 90));
                ev.extend(p.release(two, 130));
                ev.extend(p.press(F, 700));
                ev.extend(p.release(F, 750));
                let mut down = std::collections::HashSet::new();
                for &(u, d) in &ev {
                    let changed = if d { down.insert(u) } else { down.remove(&u) };
                    assert!(changed, "{ev:?}");
                }
                assert!(down.is_empty(), "left down: {ev:?}");
                assert_eq!(ev[0], (F, true), "{ev:?}");
            }
        }
    }
}
