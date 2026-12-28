//! The layers are one stack, the same in every profile: for each key the highest layer that binds it wins, a
//! transparent binding falls through, and in the steno profile the capture is part of the base layer, the bottom. So a
//! key goes into a stroke only if no layer above binds it, and who it goes to is fixed when it goes down.

#![allow(
    clippy::assert_is_empty,
    clippy::cast_possible_truncation,
    clippy::missing_const_for_fn,
    clippy::needless_range_loop
)]

mod util;
use steno_common::hid::key as k;
use steno_common::keymap::{Action, led};
use steno_common::keymaps::{LAYER_FN, LAYER_MOUSE};
use steno_common::keytable::{KEY_IDS, NUM_KEYS};
use steno_common::knob::{self, codes};
use steno_common::ledmap::led_of;
use steno_common::ledsvc::roles;
use steno_common::strokecfg::DepthStrokeCfg;
use steno_hands::capture::StenoMap;
use steno_protocol::link::{FRAME_LEN, Header, Message, decode};
use util::*;

const U: &str = "R3C8";
const I: &str = "R3C9";
const Y: &str = "R3C7";
const H: &str = "R4C7";
const Q: &str = "R3C2";
const S: &str = "R4C3";
const E: &str = "T3";
const O: &str = "T2";
const TAB: &str = "R3C1";

fn steno() -> Board {
    let mut b = Board::in_slot(STENO, true);
    b.clear();
    b
}

fn bits(id: &str) -> u32 {
    StenoMap::LYK.bits(idx(id))
}

/// The strokes the board sent, taking them off the link as the brain would.
fn strokes(b: &mut Board) -> Vec<u32> {
    let mut got = Vec::new();
    let mut frame = [0u8; FRAME_LEN];
    for seq in 1000..1200 {
        b.wait(2);
        b.link.next_frame(b.ms, &mut frame);
        let (header, message) = decode(&frame).unwrap();
        if let Message::Stroke { bits, .. } = message {
            got.push(bits);
        }
        let ack = Header {
            seq,
            ack: header.seq,
            flags: 0,
        };
        Message::Heartbeat { uptime_ms: b.ms }
            .encode(ack, &mut frame)
            .unwrap();
        b.link.on_frame(b.ms, &frame);
    }
    got
}

/// The knob end `code` was pressed by `id`.
fn knob_pressed(b: &mut Board, id: &str, code: u8) -> bool {
    let (knob, end) = knob::find(code).unwrap();
    let input = b.kb.take_knobs(b.svc.engine.scaled());
    input.0[knob].pressed[end] == Some(idx(id) as u8)
}

#[test]
fn fn_u_and_fn_i_change_the_led_brightness_and_send_no_stroke() {
    for (id, code) in [(U, codes::LED_DOWN), (I, codes::LED_UP)] {
        let mut b = steno();
        b.set(FN, true);
        b.set(id, true);
        assert!(knob_pressed(&mut b, id, code), "{id}");
        b.set(id, false);
        b.set(FN, false);
        assert_eq!(strokes(&mut b), [], "{id}");
        assert!(b.seen.is_empty(), "{id}: {:?}", b.seen);
    }
}

#[test]
fn every_steno_key_goes_where_the_stack_says_under_fn() {
    let mut bound = 0;
    for i in 0..NUM_KEYS {
        let id = KEY_IDS[i];
        // Fn + Space is the raw gesture, a board chord
        if !StenoMap::LYK.is_steno(i) || id == SPACE {
            continue;
        }
        let mut b = steno();
        let takes =
            b.svc.keymap(STENO).unwrap().layers[LAYER_FN as usize][i] != Action::Transparent;
        bound += usize::from(takes);
        b.chord(&[FN, id]);
        let want = if takes { vec![] } else { vec![bits(id)] };
        assert_eq!(strokes(&mut b), want, "{id}");
    }
    assert!(bound > 15, "{bound}");
}

#[test]
fn a_key_transparent_on_fn_still_strokes() {
    let mut b = steno();
    b.set(FN, true);
    b.set(O, true);
    b.set(E, true);
    b.set(O, false);
    b.set(E, false);
    b.set(FN, false);
    assert_eq!(strokes(&mut b), [bits(O) | bits(E)]);
}

#[test]
fn fn_in_the_middle_of_a_chord_takes_only_the_keys_pressed_under_it() {
    let mut b = steno();
    b.set(S, true);
    b.set(Y, true);
    b.set(FN, true);
    b.wait(50);
    assert_eq!(b.link.pending(), 0, "Fn alone sends nothing");
    // Y went down before Fn: it stays in the chord, U did not
    b.set(U, true);
    assert!(knob_pressed(&mut b, U, codes::LED_DOWN));
    b.set(U, false);
    assert_eq!(b.link.pending(), 0, "a layer key coming up sends nothing");
    b.set(Y, false);
    b.set(S, false);
    b.set(FN, false);
    assert_eq!(strokes(&mut b), [bits(S) | bits(Y)]);
    assert!(!b.seen.contains(&k::HOME));
}

#[test]
fn a_key_pressed_under_fn_stays_fn_until_it_is_up() {
    let mut b = steno();
    b.set(FN, true);
    b.set(Y, true);
    b.set(FN, false);
    b.wait(50);
    assert_eq!(b.reports, [vec![k::HOME]], "still Home");
    // a chord made beside it does not get it
    b.tap(S);
    b.set(Y, false);
    assert_eq!(strokes(&mut b), [bits(S)]);
    assert_eq!(b.reports.last(), Some(&vec![]));
    // and the next press is a steno key again
    b.tap(Y);
    assert_eq!(strokes(&mut b), [bits(Y)]);
}

#[test]
fn space_already_in_the_chord_stays_when_fn_comes_down() {
    let mut b = steno();
    b.set(SPACE, true);
    b.set(S, true);
    b.set(FN, true);
    b.wait(20);
    b.set(S, false);
    b.wait(20);
    b.set(SPACE, false);
    b.set(FN, false);
    assert_eq!(strokes(&mut b), [bits(SPACE) | bits(S)]);
}

#[test]
fn the_top_left_key_under_fn_is_no_escape_after_fn_is_up() {
    let mut b = steno();
    b.set(S, true);
    b.set(FN, true);
    b.set(TOP_LEFT, true);
    b.set(FN, false);
    b.wait(20);
    b.set(TOP_LEFT, false);
    b.set(S, false);
    assert_eq!(b.slot(), STENO);
    assert_eq!(strokes(&mut b), [bits(S)], "the stroke was not discarded");
}

#[test]
fn a_held_layer_tap_is_a_layer_of_the_same_stack() {
    let mut b = steno();
    let mouse = b.svc.keymap(STENO).unwrap().layers[LAYER_MOUSE as usize];
    assert_ne!(mouse[idx(H)], Action::Transparent);
    assert_eq!(mouse[idx(Q)], Action::Transparent);
    // held: the mouse layer binds H, and leaves Q to the base (steno)
    b.set(TAB, true);
    b.wait(300);
    b.set(H, true);
    assert!(b.kb.mouse_active());
    b.set(H, false);
    b.tap(Q);
    b.set(TAB, false);
    b.wait(40);
    assert_eq!(strokes(&mut b), [bits(Q)]);
    assert!(!b.seen.contains(&k::TAB), "it was a hold");
    // let go, H is a steno key again; a tap of the Tab key is Tab
    b.tap(H);
    assert_eq!(strokes(&mut b), [bits(H)]);
    b.tap(TAB);
    assert!(b.seen.contains(&k::TAB));
}

#[test]
fn the_depth_stroke_engine_does_not_see_the_layers_keys() {
    let mut b = steno();
    let mut cfg = DepthStrokeCfg::OFF;
    cfg.enabled = true;
    b.svc.engine.set_stroke(STENO, cfg, false).unwrap();
    b.wait(20);
    // under Fn, partly down and then all the way, then Fn up first and a slow release
    b.set(FN, true);
    b.set_depth(U, 600);
    b.wait(30);
    b.set_depth(U, 1000);
    b.wait(30);
    b.set(FN, false);
    b.set_depth(U, 600);
    b.wait(30);
    b.set_depth(U, 100);
    b.wait(30);
    b.set(U, false);
    b.wait(100);
    assert_eq!(strokes(&mut b), []);
    // without Fn the engine strokes it
    b.set(U, true);
    b.wait(50);
    b.set(U, false);
    b.wait(100);
    assert_eq!(strokes(&mut b), [bits(U)]);
}

#[test]
fn plover_hid_reports_no_key_a_layer_took() {
    let mut b = Board::in_slot(STENO, true);
    let mut cfg = DepthStrokeCfg::OFF;
    cfg.plover = steno_common::plover::Mode::Machine;
    b.svc.engine.set_stroke(STENO, cfg, false).unwrap();
    b.wait(20);
    b.clear();
    b.plover.clear();
    b.set(FN, true);
    b.set(Y, true);
    b.wait(20);
    assert_eq!(b.reports, [vec![k::HOME]]);
    b.set(Y, false);
    b.set(FN, false);
    b.wait(20);
    assert!(b.plover.is_empty(), "{:?}", b.plover);
}

#[test]
fn fn_toggles_the_leds_in_steno_and_shows_what_the_keys_do() {
    let mut b = steno();
    b.chord(&[FN, "R2C1"]);
    assert_eq!(b.leds, [led::TOGGLE]);
    let lit = roles(b.svc.keymap(STENO).unwrap(), &[0, LAYER_FN]).layer_keys;
    for id in [U, I, Y, "R2C2"] {
        assert_ne!(lit & (1 << led_of(idx(id)).unwrap()), 0, "{id}");
    }
}

#[test]
fn the_typing_profile_resolves_by_the_same_rule() {
    let mut b = Board::new(false);
    b.clear();
    b.set(FN, true);
    b.set(Y, true);
    b.set(FN, false);
    b.wait(30);
    b.set(Y, false);
    b.wait(30);
    assert_eq!(b.reports, [vec![k::HOME], vec![]]);
    assert_eq!(b.link.pending(), 0);
}
