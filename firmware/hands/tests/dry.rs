//! Dry mode through the scan as the scan task runs it (`util::Board`): rapid trigger, the steno filter, the keymap,
//! the profile switches and the output gate. The board does everything it normally does; nothing reaches the host.

#![allow(clippy::pedantic, clippy::nursery)]

mod util;
use steno_common::hid::key;
use steno_common::keymap::Action;
use steno_common::plover::{Mode, encode};
use steno_common::protocol_keymap::{self as pk, ACTIONS_PER_REPORT};
use util::*;

const MO3: &str = "R6C3";
const MO5: &str = "R5C12";
const LT2: &str = "R3C1"; // tap: Tab
const TO4: &str = "R1C10";
const A: &str = "R4C2"; // a home-row mod-tap in typing, S1- in steno
const CMD_Q: &str = "R3C2"; // Cmd(20) on layer 5
const TG: &str = "R5C13";

fn layers(b: &mut Board) -> u8 {
    let slot = b.slot() as u8;
    match b
        .svc
        .handle_keymap(&pk::Request::GetLayers { slot }, &b.kb, b.ms)
    {
        pk::Response::Layers { on, .. } => on,
        r => panic!("{r:?}"),
    }
}

/// The page's beat (and the first "on").
fn beat(b: &mut Board) {
    b.svc.dry.set(true, b.ms);
}

fn dry_board(slot: usize, brain: bool) -> Board {
    let mut b = Board::in_slot(slot, brain);
    b.wait(5);
    b.clear();
    b.plover.clear();
    beat(&mut b);
    b.wait(5);
    b
}

fn assert_silent(b: &Board) {
    assert!(b.reports.is_empty(), "keyboard: {:?}", b.reports);
    assert!(b.seen.is_empty(), "keys: {:?}", b.seen);
    assert!(b.consumers.is_empty(), "consumer: {:?}", b.consumers);
    assert!(b.cmds.is_empty(), "commands: {:?}", b.cmds);
    assert!(b.plover.is_empty(), "plover: {:?}", b.plover);
}

fn set_action(b: &mut Board, slot: usize, id: &str, a: Action) {
    let mut actions = [Action::NoOp; ACTIONS_PER_REPORT];
    actions[0] = a;
    let r = pk::Request::SetKeymap {
        slot: slot as u8,
        layer: 0,
        first: idx(id) as u8,
        count: 1,
        actions,
    };
    b.svc.handle_keymap(&r, &b.kb, b.ms);
    b.wait(5);
}

/// Every slot that types, with and without the brain: the steno slot's plain keys and steno mode both.
const SLOTS: [(usize, bool); 3] = [(TYPING, true), (TYPING, false), (GAMING, true)];

#[test]
fn held_layer_keys_switch_the_layers_and_return() {
    for (slot, brain) in SLOTS {
        let mut b = dry_board(slot, brain);
        let keys: &[(&str, u8)] = if slot == TYPING {
            &[(FN, 1), (MO3, 3), (MO5, 5)]
        } else {
            &[(FN, 1), (MO5, 5)]
        };
        let base = layers(&mut b);
        for &(k, l) in keys {
            b.set(k, true);
            b.wait(400);
            assert_eq!(layers(&mut b), base | 1 << l, "{k} in slot {slot}");
            b.set(k, false);
            b.wait(20);
            assert_eq!(layers(&mut b), base, "{k} let go");
            beat(&mut b);
        }
        assert_silent(&b);
    }
}

#[test]
fn the_layer_tap_holds_its_layer_once_another_key_goes_down() {
    let mut b = dry_board(TYPING, true);
    let base = layers(&mut b);
    b.set(LT2, true);
    b.wait(200);
    b.set("R3C10", true);
    b.wait(20);
    assert_eq!(layers(&mut b), base | 1 << 2);
    b.set("R3C10", false);
    b.set(LT2, false);
    b.wait(20);
    assert_eq!(layers(&mut b), base);
    assert_silent(&b);
}

#[test]
fn to_and_tg_switch_and_stay() {
    let mut b = dry_board(TYPING, true);
    let base = layers(&mut b);
    b.tap(TO4);
    b.wait(20);
    assert_eq!(layers(&mut b), base | 1 << 4);
    set_action(&mut b, TYPING, TG, Action::Tg(3));
    beat(&mut b);
    b.tap(TG);
    b.wait(20);
    assert_eq!(layers(&mut b), base | 1 << 4 | 1 << 3);
    b.tap(TG);
    b.wait(20);
    assert_eq!(layers(&mut b), base | 1 << 4);
    assert_silent(&b);
}

#[test]
fn mod_taps_command_keys_and_media_keys_run_and_say_nothing() {
    let mut b = dry_board(TYPING, true);
    // a home-row mod held while the other hand types, then tapped
    b.set(A, true);
    b.wait(200);
    b.set("R3C11", true);
    b.wait(20);
    assert!(b.kb.reports().keyboard.modifiers() != 0, "it holds");
    b.set("R3C11", false);
    b.set(A, false);
    b.tap(A);
    b.wait(50);
    // a command key on layer 5
    b.set(MO5, true);
    b.wait(20);
    b.tap(CMD_Q);
    b.set(MO5, false);
    // the Fn layer: media keys and whatever else is there
    b.set(FN, true);
    for k in steno_common::keytable::KEY_IDS {
        if k != FN && k != "R1C1" && !k.starts_with('T') && !matches!(k, "R5C6" | "R1C2") {
            b.tap(k);
            beat(&mut b);
        }
    }
    b.set(FN, false);
    b.wait(50);
    assert_silent(&b);
}

#[test]
fn profile_keys_switch_the_profile() {
    let mut b = dry_board(TYPING, true);
    b.tap(TOP_RIGHT);
    assert_eq!(b.slot(), STENO);
    b.tap(TOP_LEFT);
    assert_eq!(b.slot(), TYPING);
    assert_silent(&b);
}

#[test]
fn the_steno_slot_makes_no_stroke_and_types_nothing_but_can_be_left() {
    for brain in [true, false] {
        let mut b = dry_board(STENO, brain);
        let strokes = b.link.pending();
        b.chord(&[A, "R3C3", "R4C3"]);
        b.wait(50);
        assert_eq!(b.link.pending(), strokes, "brain {brain}: no stroke");
        assert_silent(&b);
        b.tap(TOP_LEFT);
        assert_eq!(b.slot(), TYPING, "brain {brain}: R1C1 leaves steno");
        assert_silent(&b);
    }
}

#[test]
fn plover_lets_go_on_entering_and_says_nothing_after() {
    for mode in [Mode::Mirror, Mode::Machine] {
        let mut b = Board::in_slot(STENO, true);
        let mut cfg = b.svc.engine.slot(STENO).unwrap().stroke;
        cfg.plover = mode;
        b.svc.engine.set_stroke(STENO, cfg, false).unwrap();
        b.wait(5);
        b.set(A, true);
        assert_eq!(b.plover.last(), Some(&encode(1)));
        b.plover.clear();
        beat(&mut b);
        b.wait(5);
        assert_eq!(b.plover, [encode(0)], "{mode:?}: the release on entering");
        b.plover.clear();
        b.set(A, false);
        b.chord(&[A, "R3C3"]);
        assert!(b.plover.is_empty(), "{mode:?}");
        // still held when dry ends: stays out until let go
        b.set(A, true);
        b.svc.dry.set(false, b.ms);
        b.wait(20);
        assert!(b.plover.is_empty(), "{mode:?}: no phantom");
        b.set(A, false);
        b.wait(5);
        b.set(A, true);
        assert_eq!(b.plover.last(), Some(&encode(1)), "{mode:?}: back");
    }
}

#[test]
fn leaving_dry_with_fn_held_types_nothing_until_pressed_again() {
    let mut b = dry_board(TYPING, true);
    b.set(FN, true);
    b.set("R4C3", true);
    b.wait(20);
    b.svc.dry.set(false, b.ms);
    b.wait(100);
    assert_eq!(layers(&mut b) & 2, 2, "the layer stays with the finger");
    assert_silent(&b);
    b.set("R4C3", false);
    b.set(FN, false);
    b.wait(20);
    assert_silent(&b);
    b.set(A, true);
    b.set(A, false);
    b.wait(20);
    assert!(b.seen.contains(&key::A), "typing again: {:?}", b.seen);
}

#[test]
fn a_tap_decided_by_the_release_after_dry_is_not_typed() {
    for k in [LT2, A] {
        let mut b = dry_board(TYPING, true);
        b.set(k, true);
        b.wait(5);
        b.svc.dry.set(false, b.ms);
        b.wait(5);
        b.set(k, false);
        b.wait(600);
        assert_silent(&b);
        b.tap(k);
        b.wait(600);
        assert!(!b.seen.is_empty(), "{k} types again");
    }
}

#[test]
fn the_heartbeat_running_out_restores_the_output() {
    let mut b = dry_board(TYPING, true);
    b.wait(steno_common::dry::TIMEOUT_MS + 10);
    b.set("R3C11", true);
    b.wait(5);
    assert!(b.seen.contains(&key::P), "{:?}", b.seen);
}

#[test]
fn a_command_held_on_entering_is_released_to_the_host_once() {
    let mut d = steno_common::dry::Dry::new();
    assert!(d.command(20, true, 0));
    d.set(true, 1);
    assert!(!d.command(21, true, 2));
    assert!(!d.command(21, false, 3));
    assert!(d.command(20, false, 4), "the host has this one down");
    assert!(!d.command(20, false, 5));
}
