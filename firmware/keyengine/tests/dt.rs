//! keymux `actions/dt.rs` tests: B is `DT(Key(B), Key(C))`, F1 is `DT(Key(F1), MO(nav))` with a 130 ms term and a
//! 250 ms window, D is a plain key. The idle path is `tick`.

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
use keyengine::engine::{Action, Sub, Timing};
use keyengine::mt::MtConfig;

const NAV: u8 = 1;

fn processor() -> P {
    let mut m = Map::new(2);
    m.set(0, B, Action::TapDance(Sub::Key(B), Sub::Key(C))).set(
        0,
        F1,
        Action::TapDance(Sub::Key(F1), Sub::Mo(NAV)),
    );
    let mt = MtConfig {
        tapping_term_ms: 130,
        ..MtConfig::DEFAULT
    };
    P::new(
        m,
        mt,
        Timing {
            dance_window_ms: 250,
            ..Timing::DEFAULT
        },
    )
}

#[test]
fn a_single_tap_is_typed_once_its_window_passes_with_no_second_tap() {
    let mut p = processor();
    let t = 1000;
    assert_eq!(p.press(B, t), none());
    assert_eq!(p.release(B, t + 50), none());
    assert_eq!(p.e.next_deadline(), Some(t + 50 + 250));
    assert_eq!(
        p.release(D, t + 100),
        none(),
        "nothing yet: the second tap could still come"
    );
    assert_eq!(p.tick(t + 300), tap(B));
    assert_eq!(p.e.next_deadline(), None);
    assert_eq!(p.tick(t + 400), none(), "nothing is typed twice");
}

#[test]
fn a_double_tap_presses_the_second_action_and_releases_it_with_the_key() {
    let mut p = processor();
    let t = 1000;
    p.press(B, t);
    p.release(B, t + 50);
    assert_eq!(p.press(B, t + 200), down(C));
    assert_eq!(p.release(B, t + 260), up(C));
    assert_eq!(p.tick(t + 1000), none());
    assert_eq!(
        p.press(B, t + 300),
        none(),
        "a third press starts a new dance"
    );
}

#[test]
fn a_double_tap_on_a_layer_holds_the_layer_until_the_key_comes_up() {
    let mut p = processor();
    let t = 1000;
    p.press(F1, t);
    p.release(F1, t + 50);
    assert_eq!(p.press(F1, t + 100), none());
    assert_eq!(p.layer(), NAV);
    assert_eq!(p.release(F1, t + 400), none());
    assert_eq!(p.layer(), 0);
}

#[test]
fn held_past_the_term_the_first_action_is_held_until_the_key_comes_up() {
    let mut p = processor();
    let t = 1000;
    assert_eq!(p.press(B, t), none());
    assert_eq!(p.e.next_deadline(), Some(t + 130));
    assert_eq!(p.tick(t + 130), down(B));
    assert_eq!(p.e.next_deadline(), None);
    assert_eq!(p.tick(t + 200), none());
    assert_eq!(p.release(B, t + 500), up(B));
}

#[test]
fn a_press_and_release_read_late_in_one_batch_are_judged_by_their_own_times() {
    let mut p = processor();
    let t = 1000;
    p.press(B, t);
    assert_eq!(p.release(B, t + 129), none());
    assert_eq!(p.tick(t + 2000), tap(B));
    let mut p = processor();
    p.press(B, t);
    assert_eq!(
        p.release(B, t + 130),
        tap(B),
        "past the term: a hold, pressed and released in one go"
    );
    assert_eq!(p.tick(t + 2000), none());
}

#[test]
fn a_second_press_outside_the_window_taps_the_first_and_starts_over() {
    let mut p = processor();
    let t = 1000;
    p.press(B, t);
    p.release(B, t + 50);
    assert_eq!(p.press(B, t + 350), tap(B));
    assert_eq!(p.release(B, t + 400), none());
    assert_eq!(p.press(B, t + 500), down(C));
}

#[test]
fn another_key_while_a_tap_waits_for_its_second_types_the_tap_first() {
    let mut p = processor();
    let t = 1000;
    p.press(B, t);
    p.release(B, t + 50);
    assert_eq!(p.press(D, t + 100), vec![(B, true), (B, false), (D, true)]);
    assert_eq!(p.release(D, t + 150), up(D));
    assert_eq!(p.tick(t + 2000), none());
}

#[test]
fn another_key_while_the_first_press_is_down_holds_the_first_action() {
    let mut p = processor();
    let t = 1000;
    p.press(B, t);
    assert_eq!(p.press(D, t + 30), vec![(B, true), (D, true)]);
    assert_eq!(p.release(D, t + 60), up(D));
    assert_eq!(p.release(B, t + 90), up(B));
    assert_eq!(p.e.next_deadline(), None);
}

#[test]
fn two_dances_at_once_each_keep_their_own_time() {
    let mut p = processor();
    let t = 1000;
    p.press(B, t);
    p.release(B, t + 40);
    assert_eq!(p.press(F1, t + 60), tap(B));
    assert_eq!(p.e.next_deadline(), Some(t + 60 + 130));
    assert_eq!(p.tick(t + 190), down(F1));
    assert_eq!(p.release(F1, t + 500), up(F1));
}

/// A tap-dance whose tap is a one-shot (`DT(OSM(LSFT), Key(C))`): a single tap, decided after the key came up, arms
/// the one-shot like a tap of an `OSM` key: it applies to the next key and expires on its own timeout. It used to
/// stay down for good (recorded as held by a key that was already up).
#[test]
fn a_dance_whose_tap_is_a_one_shot_arms_it_and_it_comes_up() {
    let mk = || {
        let mut m = Map::new(2);
        m.set(0, B, Action::TapDance(Sub::OneShot(LSFT), Sub::Key(C)));
        P::new(
            m,
            MtConfig {
                tapping_term_ms: 130,
                ..MtConfig::DEFAULT
            },
            Timing {
                dance_window_ms: 250,
                oneshot_timeout_ms: 500,
            },
        )
    };
    // Left alone: down when the window passes, up at the one-shot timeout
    let mut p = mk();
    let t = 1000;
    assert_eq!(p.press(B, t), none());
    assert_eq!(p.release(B, t + 50), none());
    assert_eq!(p.tick(t + 300), down(LSFT));
    assert!(!p.e.idle(), "armed");
    assert_eq!(p.tick(t + 300 + 500), up(LSFT));
    assert!(p.e.idle());
    // Used: the next key goes under it, and it comes up with that key
    let mut p = mk();
    p.press(B, t);
    p.release(B, t + 50);
    assert_eq!(p.tick(t + 300), down(LSFT));
    assert_eq!(p.press(A, t + 400), down(A));
    assert_eq!(p.release(A, t + 450), vec![(A, false), (LSFT, false)]);
    assert!(p.e.idle());
}
