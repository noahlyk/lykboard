//! keymux `layer_stack.rs` and `actions/layer.rs` tests, by layer id instead of name (0 = base).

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
use keyengine::engine::Action;
use keyengine::layers::{LayerStack, MAX_LAYERS};

fn stack(p: &[(usize, u8)]) -> LayerStack {
    LayerStack::new(MAX_LAYERS, priorities(p))
}

#[test]
fn starts_on_the_base_layer() {
    let s = stack(&[]);
    assert_eq!(s.layers(), [0]);
    assert_eq!(s.current(), 0);
}

#[test]
fn layers_that_do_not_say_have_priority_1_and_the_newest_is_on_top() {
    let mut s = stack(&[]);
    s.activate(1);
    s.activate(2);
    assert_eq!(s.layers(), [0, 1, 2]);
    assert_eq!(s.current(), 2);
}

#[test]
fn a_higher_priority_layer_stays_on_top_whichever_was_turned_on_first() {
    let (low, high) = (1, 2);
    let mut s = stack(&[(low, 1), (high, 5)]);
    s.activate(high as u8);
    s.activate(low as u8);
    assert_eq!(s.layers(), [0, 1, 2]);
    assert_eq!(s.current(), 2);
}

#[test]
fn turning_a_layer_off_keeps_the_order_of_the_rest() {
    let mut s = stack(&[(1, 1), (2, 3), (3, 2)]);
    for l in [3, 2, 1] {
        s.activate(l);
    }
    assert_eq!(s.layers(), [0, 1, 3, 2]);
    s.deactivate(3);
    assert_eq!(s.layers(), [0, 1, 2]);
}

#[test]
fn layers_with_the_same_priority_stack_in_the_order_they_were_turned_on() {
    let mut s = stack(&[(1, 4), (2, 4), (3, 4)]);
    for l in [2, 3, 1] {
        s.activate(l);
    }
    assert_eq!(s.layers(), [0, 2, 3, 1]);
}

#[test]
fn turning_on_a_layer_that_is_already_on_raises_it_among_layers_of_its_priority() {
    let mut s = stack(&[(1, 1), (2, 1), (3, 9)]);
    for l in [1, 2, 3] {
        s.activate(l);
    }
    s.activate(1);
    assert_eq!(s.layers(), [0, 2, 1, 3]);
    s.deactivate(1);
    assert_eq!(s.layers(), [0, 2, 3]);
}

#[test]
fn a_layer_with_priority_0_is_above_base_but_below_the_default() {
    let mut s = stack(&[(1, 0), (2, 1)]);
    s.activate(2);
    s.activate(1);
    assert_eq!(s.layers(), [0, 1, 2]);
}

#[test]
fn the_base_layer_is_always_at_the_bottom_and_cannot_be_raised_or_turned_off() {
    let mut s = stack(&[(1, 0)]);
    s.activate(1);
    s.activate(0);
    s.deactivate(0);
    assert_eq!(s.layers(), [0, 1]);
}

#[test]
fn layers_beyond_the_count_are_ignored() {
    let mut s = LayerStack::new(3, priorities(&[]));
    s.activate(3);
    s.activate(7);
    s.toggle(5);
    assert_eq!(s.layers(), [0]);
}

#[test]
fn new_priorities_resort_the_layers_that_are_on() {
    let mut s = stack(&[(1, 1), (2, 2)]);
    s.activate(1);
    s.activate(2);
    s.set_priorities(MAX_LAYERS, priorities(&[(1, 5), (2, 2)]));
    assert_eq!(s.layers(), [0, 2, 1]);
}

// Layer actions through the engine (keymux actions/layer.rs).

fn engine() -> P {
    let mut m = Map::new(4);
    m.set(0, F1, Action::To(2)) // nohrm-style TO
        .set(0, A, Action::Mo(1))
        .set(0, B, Action::Tg(3))
        .set(2, F1, Action::To(0))
        .set(1, D, Action::Key(C));
    P::with(m)
}

#[test]
fn to_turns_off_every_other_layer_and_stays_on() {
    let mut p = engine();
    p.press(B, 0); // TG 3
    p.release(B, 10);
    assert_eq!(p.e.layers().layers(), [0, 3]);
    assert_eq!(p.press(F1, 20), none());
    assert_eq!(
        p.release(F1, 30),
        none(),
        "releasing must not turn the layer off"
    );
    assert_eq!(p.e.layers().layers(), [0, 2]);
    // TO(base) leaves every layer that was switched into
    p.press(F1, 40);
    assert_eq!(p.e.layers().layers(), [0]);
}

#[test]
fn mo_holds_a_layer_until_it_is_released() {
    let mut p = engine();
    p.press(A, 0);
    assert_eq!(p.layer(), 1);
    assert_eq!(p.press(D, 10), down(C));
    p.release(A, 20);
    assert_eq!(p.layer(), 0);
    // Latched at key-down: D keeps typing C until it comes up.
    assert_eq!(p.release(D, 30), up(C));
    assert_eq!(p.press(D, 40), down(D));
}

#[test]
fn tg_latches_and_a_second_tap_turns_it_off() {
    let mut p = engine();
    p.press(B, 0);
    p.release(B, 10);
    assert_eq!(p.layer(), 3);
    p.press(B, 20);
    p.release(B, 30);
    assert_eq!(p.e.layers().layers(), [0]);
}

#[test]
fn a_transparent_entry_falls_through_to_the_layer_below() {
    let mut p = engine();
    p.press(A, 0);
    assert_eq!(p.press(C, 5), down(C), "layer 1 has nothing on C");
}
