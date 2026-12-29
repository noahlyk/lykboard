//! The default profiles behave like the owner's keymux (its base layer with the Glove80 overrides, its layers,
//! `game_mode` and steno layout), run end to end as the scan task does. The expected events are keymux's.

#![allow(
    clippy::assert_is_empty,
    clippy::doc_markdown,
    clippy::missing_const_for_fn,
    clippy::too_many_lines
)]

mod util;
use steno_common::hid::{consumer, key as k};
use steno_common::keymap::Action;
use steno_common::keymaps::{Keymap, LAYER_NOHRM};
use steno_common::protocol::Status;
use steno_hands::capture::{StenoMap, bit};
use steno_protocol::link::{FRAME_LEN, Header, Message, decode, keys as typed};
use util::*;

/// The top-left key: the base profile, types nothing.
const CAPS: &str = "R1C1";
const F9: &str = "R1C10";
const NAV: &str = "R6C3";
const CMDS: &str = "R5C12";
const A: &str = "R4C2";
const S: &str = "R4C3";
const D: &str = "R4C4";
const FKEY: &str = "R4C5";
const G: &str = "R4C6";
const H: &str = "R4C7";
const J: &str = "R4C8";
const KKEY: &str = "R4C9";
const L: &str = "R4C10";
const SEMI: &str = "R4C11";
const W: &str = "R3C3";
const E: &str = "R3C4";

const HRM: [(&str, u8, u8); 8] = [
    (A, k::A, k::LGUI),
    (S, k::S, k::LALT),
    (D, k::D, k::LCTRL),
    (FKEY, k::F, k::LSHIFT),
    (J, k::J, k::RSHIFT),
    (KKEY, k::K, k::RCTRL),
    (L, k::L, k::RALT),
    (SEMI, k::SEMICOLON, k::RGUI),
];

fn typing() -> Board {
    let mut b = Board::new(false);
    b.clear();
    b
}

/// Down, `ms` later up, and the report gaps.
fn hold(b: &mut Board, id: &str, ms: u32) {
    b.set(id, true);
    b.wait(ms);
    b.set(id, false);
    b.wait(40);
}

#[test]
fn the_default_timing_is_the_owners_mt_config() {
    // raw has no mod-tap, so its timing is the plain defaults
    for slot in 0..RAW {
        let m = Keymap::default_for_slot(slot).mt.mt;
        assert_eq!(m.tapping_term_ms, 130);
        assert!(m.permissive_hold);
        assert!(!m.same_hand_roll_detection);
        assert!(m.opposite_hand_chord_detection);
        assert!(m.multi_mod_detection);
        assert_eq!(m.multi_mod_threshold, 2);
        assert!(m.adaptive_timing);
        assert!(m.predictive_scoring);
        assert_eq!(m.roll_detection_window_ms, 150);
        assert_eq!(m.chord_detection_window_ms, 50);
        assert!(m.double_tap_then_hold);
        assert_eq!(m.double_tap_window_ms, 100);
        assert!(m.cross_hand_unwrap);
        assert_eq!(m.adaptive_target_margin_ms, 15);
        assert!(m.hold_do_nothing_emits_tap);
        assert_eq!(Keymap::default_for_slot(slot).mt.learn, slot != GAMING);
    }
}

#[test]
fn home_row_mods_tap_and_hold() {
    for (id, tap, modifier) in HRM {
        let mut b = typing();
        hold(&mut b, id, 40);
        assert_eq!(b.reports, [vec![tap], vec![]], "{id} tapped");
        // held alone past the term: still the letter (hold_do_nothing_emits_tap)
        let mut b = typing();
        hold(&mut b, id, 400);
        assert_eq!(b.reports, [vec![tap], vec![]], "{id} held alone");
        // permissive hold: another key makes it the modifier at once
        let mut b = typing();
        b.set(id, true);
        b.wait(60);
        b.set("R3C6", true);
        b.wait(5);
        b.set("R3C6", false);
        b.set(id, false);
        b.wait(5);
        assert!(
            b.reports
                .iter()
                .any(|r| r.contains(&k::T) && r.contains(&modifier)),
            "{id}: {:?}",
            b.reports
        );
        assert!(!b.seen.contains(&tap), "{id}");
        assert_eq!(b.reports.last(), Some(&vec![]), "{id}: nothing stays down");
    }
}

#[test]
fn a_same_hand_roll_is_a_hold_with_roll_detection_off() {
    // The owner has `enable_roll_detection: false`: A then S, rolled fast, is Super+S
    let mut b = typing();
    b.set(A, true);
    b.wait(30);
    b.set("R3C2", true);
    b.wait(10);
    b.set(A, false);
    b.wait(5);
    b.set("R3C2", false);
    b.wait(5);
    assert!(
        b.reports
            .iter()
            .any(|r| r.contains(&k::LGUI) && r.contains(&k::Q))
    );
    assert_eq!(b.reports.last(), Some(&vec![]));
}

#[test]
fn double_tap_then_hold_and_cross_hand_unwrap() {
    let mut b = typing();
    hold(&mut b, J, 40);
    b.clear();
    b.set(J, true);
    b.wait(400);
    assert_eq!(
        b.reports,
        [vec![k::J]],
        "tapped again within 100 ms: j stays down"
    );
    b.set(J, false);
    b.wait(5);
    assert_eq!(b.reports.last(), Some(&vec![]));
    // D held as Ctrl: J on the other hand is plain j
    let mut b = typing();
    b.set(D, true);
    b.wait(80);
    b.set(E, true);
    b.set(E, false);
    b.set(J, true);
    b.wait(5);
    assert!(b.reports.last().unwrap().contains(&k::J), "{:?}", b.reports);
    assert!(b.reports.last().unwrap().contains(&k::LCTRL));
}

#[test]
fn alt_key_holds_the_nav_layer() {
    for (id, usage) in [
        (A, k::LGUI),
        (S, k::LALT),
        (D, k::LCTRL),
        (FKEY, k::LSHIFT),
        (H, k::LEFT),
        (J, k::DOWN),
        (KKEY, k::UP),
        (L, k::RIGHT),
        ("R3C11", k::DELETE),
        ("R5C7", k::DELETE),
        ("R5C8", k::ENTER),
    ] {
        let mut b = typing();
        b.set(NAV, true);
        b.set(id, true);
        b.wait(5);
        assert_eq!(b.reports, [vec![usage]], "{id}: plain at once, no Alt");
        b.set(id, false);
        b.set(NAV, false);
        b.wait(5);
        assert_eq!(b.reports.last(), Some(&vec![]));
    }
    for (id, usage) in [
        ("R5C9", consumer::VOLUME_DOWN),
        ("R5C10", consumer::VOLUME_UP),
        ("R5C11", consumer::MUTE),
    ] {
        let mut b = typing();
        b.chord(&[NAV, id]);
        assert_eq!(b.consumers, [usage], "{id}");
        assert!(b.reports.is_empty());
    }
}

#[test]
fn command_keys_send_ids_and_type_nothing() {
    let mut b = typing();
    b.chord(&[NAV, "T4"]);
    assert_eq!(b.cmds, [1]);
    assert!(b.reports.is_empty());
    // the right Shift key holds the command layer: Space, Bksp, a-z, 1-9, 0 are ids 2..39
    let mut want = 2;
    let letters = [
        "R4C2", "R5C6", "R5C4", "R4C4", "R3C4", "R4C5", "R4C6", "R4C7", "R3C9", "R4C8", "R4C9",
        "R4C10", "R5C8", "R5C7", "R3C10", "R3C11", "R3C2", "R3C5", "R4C3", "R3C6", "R3C8", "R5C5",
        "R3C3", "R5C3", "R3C7", "R5C2",
    ];
    let digits = [
        "R2C2", "R2C3", "R2C4", "R2C5", "R2C6", "R2C7", "R2C8", "R2C9", "R2C10", "R2C11",
    ];
    for id in ["T1", "T4"].into_iter().chain(letters).chain(digits) {
        let mut b = typing();
        b.chord(&[CMDS, id]);
        assert_eq!(b.cmds, [want], "{id}");
        assert!(b.reports.is_empty(), "{id}: {:?}", b.reports);
        want += 1;
    }
    assert_eq!(want, 40);
}

#[test]
fn the_top_left_key_types_nothing_and_f9_is_the_layer_without_home_row_mods() {
    let mut b = typing();
    b.tap(CAPS);
    assert!(b.reports.is_empty(), "the top-left key types nothing");
    b.clear();
    b.tap(F9);
    assert!(b.reports.is_empty());
    b.set(A, true);
    b.wait(1);
    assert_eq!(b.reports, [vec![k::A]], "plain, at once");
    b.set(A, false);
    b.clear();
    // F9 on this layer types F9; the top-left key leaves it
    b.tap(F9);
    assert_eq!(b.reports, [vec![k::F9], vec![]]);
    b.clear();
    b.tap(CAPS);
    assert!(b.reports.is_empty(), "no Esc");
    b.set(A, true);
    b.wait(1);
    assert!(b.reports.is_empty(), "home row mods again");
    b.set(A, false);
    // F1 leaves it too (after the double-tap window, so A is not simply held)
    b.tap(F9);
    b.tap(F1);
    b.wait(200);
    b.clear();
    b.set(A, true);
    b.wait(1);
    assert!(b.reports.is_empty());
}

#[test]
fn nav_still_works_without_home_row_mods() {
    let mut b = typing();
    b.tap(F9);
    b.clear();
    b.chord(&[NAV, J]);
    assert_eq!(b.reports, [vec![k::DOWN], vec![]]);
}

fn nohrm_is_on(b: &mut Board) -> bool {
    b.clear();
    b.set(J, true);
    b.wait(1);
    let on = b.reports == [vec![k::J]];
    b.set(J, false);
    b.wait(200);
    b.clear();
    on
}

#[test]
fn f9_from_steno_goes_to_typing_without_home_row_mods() {
    let mut b = Board::in_slot(STENO, true);
    b.tap(F9);
    assert_eq!(b.slot(), TYPING);
    assert!(nohrm_is_on(&mut b));
}

#[test]
fn the_gaming_profile_is_the_base_layer_with_the_game_mode_remaps() {
    let mut b = Board::in_slot(GAMING, false);
    for (id, usage) in [
        (A, k::A),
        (S, k::S),
        (D, k::D),
        (FKEY, k::F),
        (NAV, k::LALT),
    ] {
        b.clear();
        b.set(id, true);
        b.wait(1);
        assert_eq!(b.reports, [vec![usage]], "{id}: plain at once");
        b.set(id, false);
    }
    // SOCD: the last of an opposing pair wins and hands back
    for (one, two, u1, u2) in [(A, D, k::A, k::D), (W, S, k::W, k::S)] {
        b.clear();
        b.set(one, true);
        b.wait(2);
        b.set(two, true);
        b.wait(2);
        b.set(two, false);
        b.wait(2);
        b.set(one, false);
        b.wait(2);
        assert_eq!(b.reports, [vec![u1], vec![u2], vec![u1], vec![]]);
    }
    // keymux's game mode leaves the right hand's home row mods on
    b.clear();
    b.set(J, true);
    b.wait(5);
    assert!(b.reports.is_empty());
    b.set(J, false);
    b.clear();
    b.tap(CAPS);
    assert!(b.reports.is_empty(), "the top-left key types nothing");
    assert_eq!(b.slot(), GAMING, "and the game mode is still on");
}

#[test]
fn the_profile_keys_work_in_gaming_and_f1_stays_in_game_mode() {
    let mut b = Board::in_slot(GAMING, false);
    for id in [F1, F9] {
        let mut b = Board::in_slot(GAMING, false);
        b.tap(id);
        assert!(b.reports.is_empty(), "{id} types nothing");
    }
    for (id, usage) in [(F8, k::F8), (F10, k::F10)] {
        let mut b = Board::in_slot(GAMING, false);
        b.tap(id);
        assert_eq!(b.reports, [vec![usage], vec![]], "{id} is a plain key");
        assert_eq!(b.slot(), GAMING);
    }
    b.tap(TOP_RIGHT);
    assert_eq!(b.slot(), STENO);
    b.tap(F1);
    assert_eq!(b.slot(), GAMING, "the game mode is still on");
    b.tap(TOP_RIGHT);
    assert_eq!(b.slot(), STENO);
    b.tap(CAPS);
    assert_eq!(b.slot(), GAMING);
}

#[test]
fn fn_caps_turns_the_game_mode_on_and_off() {
    let mut b = typing();
    b.chord(&[FN, CAPS]);
    assert_eq!(b.slot(), GAMING);
    b.chord(&[FN, CAPS]);
    assert_eq!(b.slot(), TYPING);
    assert!(b.reports.is_empty());
    b.chord(&[FN, CAPS]);
    assert_eq!(b.slot(), GAMING);
    b.chord(&[FN, CAPS]);
    assert_eq!(b.slot(), TYPING, "Fn+top-left again leaves the game mode");
    b.tap(F1);
    assert_eq!(b.slot(), TYPING);
    // the layer without home row mods stays through it, as keymux's layers do
    b.tap(F9);
    b.chord(&[FN, CAPS]);
    assert_eq!(b.slot(), GAMING);
    assert!(nohrm_is_on(&mut b));
    b.chord(&[FN, CAPS]);
    assert!(nohrm_is_on(&mut b));
}

#[test]
fn fn_top_left_leaves_a_games_gaming_profile_from_every_layer() {
    // F9's layer stays on, right Shift holds the command layer; Fn's layer wins over both
    for (tapped, held) in [(None, None), (Some(F9), None), (None, Some("R5C12"))] {
        let mut b = typing();
        // as keymux does when a game window is focused
        assert_eq!(b.focus(GAMING), Status::Ok);
        if let Some(id) = tapped {
            b.tap(id);
        }
        if let Some(id) = held {
            b.set(id, true);
            b.wait(5);
        }
        b.chord(&[FN, CAPS]);
        assert_eq!(b.slot(), TYPING, "{tapped:?} {held:?}");
        // the override keymux reads the key press from, which also refuses a plain host switch
        assert_eq!(b.host(GAMING), Status::Overridden);
        b.chord(&[FN, CAPS]);
        assert_eq!(b.slot(), GAMING, "and back: {tapped:?} {held:?}");
    }
}

#[test]
fn a_host_switch_between_typing_and_gaming_keeps_the_layers() {
    let mut b = typing();
    b.tap(F9);
    assert_eq!(b.focus(GAMING), Status::Ok);
    assert!(nohrm_is_on(&mut b));
    assert_eq!(b.focus(TYPING), Status::Ok);
    assert!(nohrm_is_on(&mut b));
}

#[test]
fn a_focus_switch_ends_the_on_board_override() {
    let mut b = typing();
    b.tap(TOP_RIGHT);
    assert_eq!(
        b.host(GAMING),
        Status::Overridden,
        "an ordinary host switch"
    );
    assert_eq!(b.focus(GAMING), Status::Ok);
    assert_eq!(b.slot(), GAMING);
    assert_eq!(b.host(TYPING), Status::Ok, "the host has control again");
    // the focus switch also says whether a game is in front
    b.focus(GAMING);
    b.tap(TOP_RIGHT);
    b.focus(TYPING);
    b.tap(TOP_RIGHT);
    b.tap(F1);
    assert_eq!(b.slot(), TYPING);
}

/// keymux swallows every key of a steno layer that neither makes a stroke nor has a remap on that layer.
#[test]
fn the_steno_profile_types_nothing_from_keys_that_are_not_steno_keys() {
    for brain in [false, true] {
        for i in 0..steno_common::keytable::NUM_KEYS {
            let id = steno_common::keytable::KEY_IDS[i];
            if StenoMap::LYK.is_steno(i) || [F1, F9, CAPS, FN, "R3C1"].contains(&id) {
                continue;
            }
            let mut b = Board::in_slot(STENO, brain);
            b.tap(id);
            assert!(b.reports.is_empty(), "{id}: {:?}", b.reports);
            assert!(b.consumers.is_empty() && b.cmds.is_empty(), "{id}");
            assert_eq!(b.slot(), STENO, "{id}");
        }
    }
    let mut b = Board::in_slot(STENO, false);
    b.tap(CAPS);
    assert_eq!(b.slot(), TYPING);
}

/// keymux's `qwerty` preset with the owner's overrides (`config.ron`'s steno layer `layout_overrides`, the Glove80's
/// too): the star on Y and H, the join key on T and G, the vowel key ə on Q (the preset's `S-|Q` gives way), `#` on Z
/// as well as on the number row.
#[test]
fn the_steno_keys_are_keymuxes() {
    let at = |id: &str| StenoMap::LYK.bits(idx(id));
    assert_eq!(at("R3C7"), bit::STAR);
    assert_eq!(at(H), bit::STAR);
    assert_eq!(at("R3C6"), bit::JOIN);
    assert_eq!(at(G), bit::JOIN);
    assert_eq!(at("R3C2"), bit::SCHWA);
    assert_eq!(at("R4C2"), bit::S);
    assert_eq!(at("R5C2"), bit::NUM);
    // keymux's default keeps Q as S-
    assert_eq!(StenoMap::PLOVER.bits(idx("R3C2")), bit::S);
}

fn strokes(b: &Board) -> usize {
    // the made-up brain never takes one, so the queue fills and the rest count as dropped
    b.link.pending() + b.keys.dropped as usize
}

/// keymux: tap a stroke, press it again within 300 ms and hold 300 ms: it repeats every 40 ms.
#[test]
fn a_stroke_tapped_then_held_repeats() {
    let mut b = Board::in_slot(STENO, true);
    b.tap(A);
    assert_eq!(strokes(&b), 1);
    b.wait(100);
    b.set(A, true);
    b.wait(290);
    assert_eq!(strokes(&b), 1, "not yet");
    b.wait(20);
    assert_eq!(strokes(&b), 2);
    b.wait(80);
    assert_eq!(strokes(&b), 4);
    b.set(A, false);
    b.wait(200);
    assert_eq!(strokes(&b), 4, "letting go sends nothing more");
    // held without a tap before it, or too long after: no repeat
    b.wait(400);
    b.set(A, true);
    b.wait(600);
    assert_eq!(strokes(&b), 4);
    b.set(A, false);
    b.wait(5);
    assert_eq!(strokes(&b), 5);
    // another key ends it
    b.set(A, true);
    b.wait(320);
    let n = strokes(&b);
    b.set(S, true);
    b.wait(400);
    assert_eq!(strokes(&b), n);
}

/// A BIOS asks for the boot protocol: there is no keymux there, so the board is a plain keyboard.
#[test]
fn under_the_boot_protocol_the_board_is_a_plain_keyboard() {
    for from in [TYPING, STENO, GAMING] {
        let mut b = Board::in_slot(from, true);
        b.boot_protocol = true;
        for (id, usage) in [
            (F1, k::F1),
            (F8, k::F8),
            (F9, k::F9),
            (F10, k::F10),
            (TOP_RIGHT, k::F12),
            (ESC, k::ESC),
            (A, k::A),
            (NAV, k::LALT),
            (CMDS, k::RSHIFT),
            ("T1", k::SPACE),
        ] {
            b.clear();
            b.set(id, true);
            b.wait(1);
            assert_eq!(b.reports, [vec![usage]], "{id} in {from}");
            b.set(id, false);
        }
        // the profile key at the top left does nothing at all under the boot protocol
        b.clear();
        b.tap(CAPS);
        assert!(b.reports.is_empty());
        assert_eq!(strokes(&b), 0);
        assert_eq!(b.slot(), from);
    }
}

#[test]
fn recovery_restores_these_defaults() {
    let mut b = typing();
    b.chord(&[FN, CAPS]);
    b.svc.recover();
    b.clear();
    assert_eq!(b.slot(), TYPING);
    b.tap(F1);
    assert_eq!(b.slot(), TYPING, "recovery also ends the game mode");
    assert_eq!(
        b.svc.keymap(TYPING).unwrap().layers[0][idx(F9)],
        Action::To(LAYER_NOHRM)
    );
}

const TABKEY: &str = "R3C1";

/// The key left of Q: tap Tab, hold the mouse layer, with the home-row mods' timing and rules.
#[test]
fn the_key_left_of_q_taps_tab_and_holds_the_mouse_layer() {
    for slot in [TYPING, STENO, RAW] {
        let mut b = Board::in_slot(slot, false);
        b.clear();
        hold(&mut b, TABKEY, 40);
        assert_eq!(b.reports, [vec![k::TAB], vec![]], "tapped, {slot}");
        b.wait(200);
        b.clear();
        hold(&mut b, TABKEY, 400);
        assert_eq!(b.reports, [vec![k::TAB], vec![]], "held alone, {slot}");
    }
    // another key while it is down: the mouse layer, for that key too, even pressed at once
    for after in [1, 80, 400] {
        let mut b = typing();
        b.set(TABKEY, true);
        b.wait(after);
        b.set(J, true);
        b.wait(5);
        assert!(
            b.kb.mouse_layer() && b.kb.mouse_active(),
            "after {after} ms"
        );
        b.set(J, false);
        b.set(TABKEY, false);
        b.wait(40);
        assert!(!b.kb.mouse_layer());
        assert!(b.reports.is_empty(), "no Tab, no j: {:?}", b.reports);
    }
    // a key the mouse layer does not take falls through, with its own home-row role
    let mut b = typing();
    b.set(TABKEY, true);
    b.wait(200);
    b.set(SEMI, true);
    b.wait(5);
    assert!(
        b.reports.is_empty(),
        "; is still a mod-tap: {:?}",
        b.reports
    );
    b.set(SEMI, false);
    b.set(TABKEY, false);
    b.wait(40);
    assert_eq!(b.reports, [vec![k::SEMICOLON], vec![]]);
}

#[test]
fn tab_shortcuts_and_a_held_tab() {
    // Alt+Tab with the home-row Alt, Ctrl+Tab with either home-row Ctrl and the Ctrl key
    for (id, modifier) in [
        (S, k::LALT),
        (D, k::LCTRL),
        (KKEY, k::RCTRL),
        ("R6C1", k::LCTRL),
    ] {
        let mut b = typing();
        b.set(id, true);
        b.wait(60);
        b.set(TABKEY, true);
        b.wait(30);
        b.set(TABKEY, false);
        b.wait(40);
        b.set(id, false);
        b.wait(40);
        assert!(
            b.reports.contains(&vec![modifier, k::TAB]),
            "{id}: {:?}",
            b.reports
        );
        assert_eq!(b.reports.last(), Some(&vec![]));
    }
    // tapped, then held: Tab stays down and the host repeats it
    let mut b = typing();
    hold(&mut b, TABKEY, 40);
    b.wait(20);
    b.clear();
    b.set(TABKEY, true);
    b.wait(1);
    assert_eq!(b.reports, [] as [Vec<u8>; 0], "past the 100 ms window");
    b.set(TABKEY, false);
    b.wait(40);
    b.clear();
    b.set(TABKEY, true);
    b.set(TABKEY, false);
    b.wait(10);
    b.set(TABKEY, true);
    b.wait(400);
    assert_eq!(b.reports.last(), Some(&vec![k::TAB]));
    b.set(TABKEY, false);
    b.wait(5);
    assert_eq!(b.reports.last(), Some(&vec![]));
}

#[test]
fn in_gaming_and_in_a_bios_the_key_left_of_q_is_plain_tab() {
    for boot in [false, true] {
        let mut b = Board::in_slot(GAMING, false);
        b.boot_protocol = boot;
        b.clear();
        b.set(TABKEY, true);
        b.wait(1);
        assert_eq!(b.reports, [vec![k::TAB]], "boot {boot}");
        b.set(TABKEY, false);
    }
    let mut b = typing();
    b.chord(&[FN, TABKEY]);
    b.wait(40);
    assert_eq!(b.reports, [vec![k::TAB], vec![]], "Fn still gives Tab");
}

/// What the brain is told: a made-up one that takes every frame.
fn told(b: &mut Board, seq: &mut u16) -> Vec<Told> {
    let mut got = Vec::new();
    for _ in 0..64 {
        let mut frame = [0u8; FRAME_LEN];
        b.link.next_frame(b.ms, &mut frame);
        let (header, message) = decode(&frame).unwrap();
        match message {
            Message::Keys { text } => got.push(Told::Keys(text.to_vec())),
            Message::Stroke { bits, .. } => got.push(Told::Stroke(bits)),
            _ => {}
        }
        *seq += 1;
        let ack = Header {
            seq: *seq,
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

#[derive(Debug, PartialEq, Eq)]
enum Told {
    Keys(Vec<u8>),
    Stroke(u32),
}

fn escapes(got: &[Told]) -> usize {
    let escape = Told::Keys(typed::ESCAPE.to_string().into_bytes());
    got.iter().filter(|t| **t == escape).count()
}

/// The top-left key is `{:normal}` besides leaving, every time; Fn with it is the game mode, not a way out. The Esc
/// key is `{:normal}` too, staying in steno. F8 and F10 do nothing there.
#[test]
fn the_top_left_key_puts_the_engine_back_to_normal_and_leaves() {
    let mut b = Board::in_slot(STENO, true);
    let mut seq = 1000;
    for _ in 0..2 {
        b.tap(TOP_RIGHT);
        if b.slot() != STENO {
            b.tap(TOP_RIGHT);
        }
        assert_eq!(b.slot(), STENO);
        told(&mut b, &mut seq);
        b.tap(CAPS);
        assert_eq!(escapes(&told(&mut b, &mut seq)), 1);
        assert_eq!(b.slot(), TYPING);
    }
    let mut b = Board::in_slot(STENO, true);
    told(&mut b, &mut seq);
    b.chord(&[FN, CAPS]);
    assert_eq!(escapes(&told(&mut b, &mut seq)), 0);
    assert_eq!(b.slot(), STENO);
    for id in [ESC, F8, F10, TOP_RIGHT] {
        b.tap(id);
        let want = usize::from(id == ESC);
        assert_eq!(escapes(&told(&mut b, &mut seq)), want, "{id}");
        assert_eq!(b.slot(), STENO, "{id} does not leave steno");
    }
}

/// keymux's `leave_mid_stroke: Discard`: the keys held when steno is left, and any added to them, make no stroke.
#[test]
fn leaving_steno_mid_stroke_drops_the_stroke() {
    for leave in [F1, CAPS] {
        let mut b = Board::in_slot(STENO, true);
        let mut seq = 1000;
        told(&mut b, &mut seq);
        b.set(A, true);
        b.set(leave, true);
        b.wait(2);
        b.set(S, true);
        b.wait(400);
        for id in [S, A, leave] {
            b.set(id, false);
        }
        b.wait(2);
        let got = told(&mut b, &mut seq);
        assert!(
            !got.iter().any(|t| matches!(t, Told::Stroke(_))),
            "{leave}: {got:?}"
        );
    }
}
