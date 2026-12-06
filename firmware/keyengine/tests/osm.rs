//! keymux `actions/osm.rs` tests: Caps (here key 0x39) is `OSM(LSFT)`, F1 is `TO(nav)`, tapping term 130 ms,
//! timeout 500 ms.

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
use keyengine::engine::{Action, Timing};

const OSM: u8 = 0x39;
/// The key that types Left Ctrl.
const CTL: u8 = 0x30;
const NAV: u8 = 1;
const TIMEOUT: u32 = 500;

fn processor() -> P {
    let mut m = Map::new(2);
    m.set(0, OSM, Action::OneShot(LSFT))
        .set(0, F1, Action::To(NAV))
        .set(0, CTL, Action::Key(LCTL));
    P::new(
        m,
        keyengine::mt::MtConfig::DEFAULT,
        Timing {
            oneshot_timeout_ms: TIMEOUT as u16,
            ..Timing::DEFAULT
        },
    )
}

fn tap_osm(p: &mut P, t: u32) {
    assert_eq!(p.press(OSM, t), down(LSFT));
    assert_eq!(p.release(OSM, t + 50), none());
}

#[test]
fn a_tap_holds_the_modifier_around_the_next_key_and_no_further() {
    let mut p = processor();
    tap_osm(&mut p, 1000);
    assert_eq!(p.press(A, 1200), down(A));
    assert_eq!(p.release(A, 1250), vec![(A, false), (LSFT, false)]);
    assert_eq!(p.press(B, 1300), down(B));
    assert_eq!(p.release(B, 1350), up(B));
}

#[test]
fn every_key_pressed_before_the_first_comes_up_is_under_it() {
    let mut p = processor();
    tap_osm(&mut p, 1000);
    assert_eq!(p.press(A, 1200), down(A));
    assert_eq!(p.press(B, 1220), down(B));
    assert_eq!(p.release(A, 1260), vec![(A, false), (LSFT, false)]);
    assert_eq!(p.release(B, 1280), up(B));
}

#[test]
fn held_past_the_term_it_is_an_ordinary_modifier() {
    let mut p = processor();
    assert_eq!(p.press(OSM, 1000), down(LSFT));
    assert_eq!(p.release(OSM, 1300), up(LSFT));
    assert_eq!(p.press(A, 1400), down(A));
    assert_eq!(p.release(A, 1450), up(A));
}

#[test]
fn a_key_pressed_under_it_makes_it_a_hold_however_short() {
    let mut p = processor();
    assert_eq!(p.press(OSM, 1000), down(LSFT));
    assert_eq!(p.press(A, 1020), down(A));
    assert_eq!(p.release(A, 1040), up(A));
    assert_eq!(p.release(OSM, 1060), up(LSFT));
    assert_eq!(p.e.next_deadline(), None);
}

#[test]
fn left_alone_past_the_timeout_it_comes_up_from_the_idle_path() {
    let mut p = processor();
    tap_osm(&mut p, 1000);
    assert_eq!(p.e.next_deadline(), Some(1050 + TIMEOUT));
    assert_eq!(p.tick(1050 + TIMEOUT), up(LSFT));
    assert_eq!(p.e.next_deadline(), None);
    assert_eq!(p.tick(3000), none());
    assert_eq!(p.press(A, 3100), down(A));
    assert_eq!(p.release(A, 3150), up(A));
}

#[test]
fn a_key_after_the_timeout_sees_it_come_up_first() {
    let mut p = processor();
    tap_osm(&mut p, 1000);
    assert_eq!(p.press(A, 1600), vec![(LSFT, false), (A, true)]);
    assert_eq!(p.release(A, 1650), up(A));
}

#[test]
fn tapped_again_while_armed_it_is_re_armed_without_a_second_press() {
    let mut p = processor();
    tap_osm(&mut p, 1000);
    assert_eq!(p.press(OSM, 1400), none());
    assert_eq!(p.release(OSM, 1450), none());
    assert_eq!(p.e.next_deadline(), Some(1450 + TIMEOUT));
    assert_eq!(p.press(A, 1800), down(A));
    assert_eq!(p.release(A, 1850), vec![(A, false), (LSFT, false)]);
}

#[test]
fn held_again_while_armed_it_is_a_plain_hold_let_go_once() {
    let mut p = processor();
    tap_osm(&mut p, 1000);
    assert_eq!(p.press(OSM, 1100), none());
    assert_eq!(p.release(OSM, 1400), up(LSFT));
    assert_eq!(p.e.next_deadline(), None);
    assert_eq!(p.press(A, 1500), down(A));
    assert_eq!(p.release(A, 1550), up(A));
}

#[test]
fn another_modifier_does_not_use_it_up() {
    let mut p = processor();
    tap_osm(&mut p, 1000);
    assert_eq!(p.press(CTL, 1100), down(LCTL));
    assert_eq!(p.press(A, 1150), down(A));
    assert_eq!(p.release(A, 1200), vec![(A, false), (LSFT, false)]);
    assert_eq!(p.release(CTL, 1250), up(LCTL));
}

#[test]
fn a_layer_switch_lets_it_go() {
    let mut p = processor();
    tap_osm(&mut p, 1000);
    assert_eq!(p.press(F1, 1100), up(LSFT));
    assert_eq!(p.layer(), NAV);
    assert_eq!(p.release(F1, 1150), none());
    assert_eq!(p.e.next_deadline(), None);
    assert_eq!(p.press(A, 1200), down(A));
    assert_eq!(p.release(A, 1250), up(A));
}
