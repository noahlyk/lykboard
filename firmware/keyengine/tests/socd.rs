//! The SOCD action (keymux `actions/socd.rs`): of two opposing keys the one pressed last is the only one down, and
//! letting it go hands the press back. The oracle is keymux's own tests and its `emit_socd` (no mod-tap is decided
//! by an SOCD key).

#![allow(
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::missing_const_for_fn
)]

mod common;
use common::*;
use keyengine::engine::Action;

const W: u8 = 0x1A;

fn processor() -> P {
    let mut m = Map::new(1);
    m.set(0, A, Action::Socd(A, D))
        .set(0, D, Action::Socd(D, A))
        .set(0, W, Action::Socd(W, S))
        .set(0, S, Action::Socd(S, W))
        .set(0, F, Action::ModTap(F, LSFT));
    P::with(m)
}

#[test]
fn the_key_pressed_last_wins_and_hands_back_on_release() {
    let mut p = processor();
    assert_eq!(p.press(A, 0), down(A));
    assert_eq!(p.press(D, 10), vec![(A, false), (D, true)]);
    assert_eq!(p.release(D, 20), vec![(D, false), (A, true)]);
    assert_eq!(p.release(A, 30), up(A));
}

#[test]
fn releasing_the_loser_says_nothing_and_pairs_do_not_mix() {
    let mut p = processor();
    p.press(A, 0);
    assert_eq!(p.press(W, 5), down(W), "another pair");
    p.press(D, 10);
    assert_eq!(p.release(A, 20), none());
    assert_eq!(p.press(S, 30), vec![(W, false), (S, true)]);
    assert_eq!(p.release(D, 40), up(D));
    assert_eq!(p.release(W, 50), none());
    assert_eq!(p.release(S, 60), up(S));
}

#[test]
fn an_socd_key_decides_no_mod_tap() {
    let mut p = processor();
    assert_eq!(p.press(F, 0), none());
    assert_eq!(p.press(W, 100), down(W));
}
