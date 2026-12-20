//! The raw profile (slot 3): what it is, how Fn + Space tapped three times in a row enters it, how one Fn + Space
//! leaves it, and what it keeps from the other profiles (nothing but the way out).

#![allow(
    clippy::cast_possible_truncation,
    clippy::missing_const_for_fn,
    clippy::needless_range_loop
)]

mod util;
use steno_common::hid::key;
use steno_common::keymap::{Action, BASE};
use steno_common::keymaps::{KeyMode, Keymap, LAYER_FN, NUM_LAYERS};
use steno_common::keytable::NUM_KEYS;
use steno_common::profile::{KeyParams, Profile, RAW_SLOT};
use steno_common::protocol::Status;
use util::*;

const A: &str = "R4C2";
const J: &str = "R4C8";
const W: &str = "R3C3";
const S: &str = "R4C3";

/// One Fn + Space tap with Fn pressed and let go each time.
fn tap_fn_space(b: &mut Board) {
    b.set(FN, true);
    b.set(SPACE, true);
    b.set(SPACE, false);
    b.set(FN, false);
    b.wait(3);
}

/// Three taps in a row: raw.
fn into_raw(b: &mut Board) {
    for _ in 0..3 {
        tap_fn_space(b);
    }
}

#[test]
fn raw_is_slot_3_and_the_plain_keys_on_one_layer() {
    assert_eq!(RAW, RAW_SLOT);
    let map = Keymap::default_for_slot(RAW);
    for l in 1..NUM_LAYERS {
        assert!(
            map.layers[l].iter().all(|&a| a == Action::Transparent),
            "layer {l} is empty: raw has one layer"
        );
    }
    let base = &map.layers[0];
    let mut profile_keys = 0;
    let mut fn_keys = 0;
    for (i, &a) in base.iter().enumerate() {
        match a {
            Action::Key(_) | Action::Consumer(_) => {}
            Action::Profile(1, 0) => profile_keys += 1,
            Action::Fn => fn_keys += 1,
            other => panic!("{}: {other:?} is not a plain key", id(i)),
        }
    }
    assert_eq!(profile_keys, 1, "the top-left key is the only profile key");
    assert_eq!(base[idx(TOP_LEFT)], Action::Profile(1, 0));
    assert_eq!(fn_keys, 1);
    // the plain QWERTY-position keys: Tab on Tab, F12 on F12, letters on letters
    assert_eq!(base[idx("R3C1")], Action::Key(key::TAB));
    assert_eq!(base[idx(TOP_RIGHT)], Action::Key(key::F12));
    for i in 0..NUM_KEYS {
        if ![idx("R3C1"), idx(TOP_RIGHT), idx(TOP_LEFT)].contains(&i) {
            assert_eq!(base[i], BASE[i], "{}", id(i));
        }
    }
    // no per-key modes, no learning, no timing features
    assert!(map.modes.iter().all(|&m| m == KeyMode::Normal));
    assert!(!map.mt.learn);
    assert_eq!(map.validate(), Ok(()));
}

#[test]
fn raw_settings_are_50_45_with_rapid_trigger_10_10() {
    let b = Board::in_slot(RAW, false);
    let p = *b.svc.engine.slot(RAW).unwrap();
    assert_eq!(p, Profile::default_for_slot(RAW));
    for k in &p.keys {
        assert_eq!(*k, KeyParams::raw());
        assert_eq!((k.actuation, k.release_point), (500, 450));
        assert!(k.rapid_trigger);
        assert_eq!((k.rt_press, k.rt_release), (100, 100));
    }
    // and they are the ones the scan runs
    let c = b.svc.engine.running_config(idx(A)).unwrap();
    assert_eq!(c.actuation, 500);
    assert_eq!(c.release_hysteresis, 50);
    assert_eq!(
        (c.rt_press_sensitivity, c.rt_release_sensitivity),
        (100, 100)
    );
    // no SOCD pair on, no binds, no analog WASD, no depth strokes
    assert!(p.socd.iter().all(|s| !s.is_active()));
    assert!(p.extras.binds.iter().all(|x| !x.enabled()));
    assert!(!p.stroke.enabled);
}

#[test]
fn raw_is_less_sensitive_than_typing_but_still_rapid() {
    // typing actuates at 40 %, raw at 50 %: a key at 45 % travel is down in typing only
    let depth = 40 + 920 * 45 / 100; // 454 of 1000 with 4 % dead zones
    let mut typing = Board::in_slot(TYPING, false);
    typing.set_depth(A, depth);
    assert!(
        typing.kb.is_pressed(idx(A)) || !typing.reports.is_empty(),
        "typing presses"
    );
    let mut raw = Board::in_slot(RAW, false);
    raw.set_depth(A, depth);
    assert!(raw.reports.is_empty(), "raw does not yet");
    raw.set_depth(A, 560);
    assert_eq!(
        raw.reports,
        [vec![key::A]],
        "and then plain A, at once (no home-row mod)"
    );
    // rapid trigger: 10 % up releases, 10 % down presses again, anywhere in the travel
    raw.set_depth(A, 1000);
    raw.set_depth(A, 900); // 9 % of the travel: not enough
    assert_eq!(raw.reports.len(), 1);
    raw.set_depth(A, 800);
    assert_eq!(
        raw.reports.last(),
        Some(&vec![]),
        "released by rapid trigger"
    );
    raw.set_depth(A, 850); // 5 %
    assert_eq!(raw.reports.len(), 2);
    raw.set_depth(A, 920);
    assert_eq!(raw.reports.last(), Some(&vec![key::A]), "pressed again");
}

#[test]
fn three_taps_in_a_row_enter_raw_from_every_profile_and_take_the_override() {
    for from in [TYPING, GAMING, STENO] {
        for brain in [false, true] {
            let mut b = Board::in_slot(from, brain);
            tap_fn_space(&mut b);
            assert_ne!(b.slot(), RAW, "one tap, from {from}");
            tap_fn_space(&mut b);
            assert_ne!(b.slot(), RAW, "two taps, from {from}");
            tap_fn_space(&mut b);
            assert_eq!(b.slot(), RAW, "three taps, from {from}, brain {brain}");
            assert_eq!(
                b.host(TYPING),
                Status::Overridden,
                "an on-board switch takes the override"
            );
            assert_eq!(b.slot(), RAW);
            assert_eq!(b.svc.raw_taps(), 0, "the counter starts again");
            assert_eq!(b.seen, [], "the taps type nothing");
        }
    }
}

#[test]
fn any_other_key_between_the_taps_starts_the_count_again() {
    for other in [A, "R4C7", ESC, F1, TOP_RIGHT, "R3C1", SPACE] {
        let mut b = Board::in_slot(TYPING, false);
        tap_fn_space(&mut b);
        tap_fn_space(&mut b);
        b.tap(other); // for SPACE: a Space without Fn
        let slot = b.slot();
        assert_ne!(slot, RAW);
        tap_fn_space(&mut b);
        tap_fn_space(&mut b);
        assert_eq!(
            b.slot(),
            slot,
            "{other}: two taps after a reset are not enough"
        );
        tap_fn_space(&mut b);
        assert_eq!(b.slot(), RAW, "{other}: three more taps");
    }
}

#[test]
fn the_fn_key_alone_and_time_do_not_reset_the_count() {
    let mut b = Board::in_slot(TYPING, false);
    tap_fn_space(&mut b);
    b.set(FN, true);
    b.set(FN, false);
    b.wait(30_000); // no clock: half a minute makes no difference
    tap_fn_space(&mut b);
    b.set(FN, true);
    b.wait(5000);
    b.set(FN, false);
    tap_fn_space(&mut b);
    assert_eq!(b.slot(), RAW);
}

#[test]
fn fn_can_stay_down_for_all_three_taps() {
    let mut b = Board::in_slot(TYPING, false);
    b.set(FN, true);
    for _ in 0..3 {
        b.set(SPACE, true);
        b.set(SPACE, false);
    }
    b.set(FN, false);
    b.wait(3);
    assert_eq!(b.slot(), RAW);
    assert_eq!(b.seen, []);
}

#[test]
fn one_fn_space_leaves_raw_for_the_profile_it_came_from() {
    for (from, back) in [(TYPING, TYPING), (GAMING, GAMING)] {
        let mut b = Board::in_slot(from, false);
        into_raw(&mut b);
        assert_eq!(b.slot(), RAW);
        tap_fn_space(&mut b);
        assert_eq!(b.slot(), back, "from {from}");
        assert_eq!(b.host(TYPING), Status::Ok, "control is back with the host");
    }
    // typing with the game mode on goes back to gaming
    let mut b = Board::in_slot(TYPING, false);
    b.chord(&[FN, TOP_LEFT]); // game mode on
    assert_eq!(b.slot(), GAMING);
    into_raw(&mut b);
    tap_fn_space(&mut b);
    assert_eq!(b.slot(), GAMING);
    // and a game mode switched off while in raw (by the host) brings typing back
    let mut b = Board::in_slot(TYPING, false);
    into_raw(&mut b);
    tap_fn_space(&mut b);
    assert_eq!(b.slot(), TYPING);
    // from steno it goes back to steno
    let mut b = Board::in_slot(STENO, false);
    into_raw(&mut b);
    tap_fn_space(&mut b);
    assert_eq!(b.slot(), STENO);
}

#[test]
fn leaving_resets_the_counter_so_three_more_taps_are_needed() {
    let mut b = Board::in_slot(TYPING, false);
    into_raw(&mut b);
    tap_fn_space(&mut b);
    assert_eq!(b.slot(), TYPING);
    assert_eq!(b.svc.raw_taps(), 0);
    tap_fn_space(&mut b);
    tap_fn_space(&mut b);
    assert_eq!(b.slot(), TYPING, "two taps are not three");
    tap_fn_space(&mut b);
    assert_eq!(b.slot(), RAW);
}

#[test]
fn in_raw_fn_space_always_leaves_even_as_the_first_tap() {
    let mut b = Board::in_slot(RAW, false); // put there by the host
    tap_fn_space(&mut b);
    assert_eq!(b.slot(), TYPING);
    // the host's own switch: no override was taken, nothing to hand back, control is the host's
    assert_eq!(b.host(RAW), Status::Ok);
    assert_eq!(b.slot(), RAW);
}

#[test]
fn raw_keeps_the_override_against_window_changes_until_it_is_left() {
    let mut b = Board::in_slot(TYPING, false);
    into_raw(&mut b);
    assert_eq!(
        b.focus(GAMING),
        Status::Overridden,
        "keymux's window change is refused in raw"
    );
    assert_eq!(b.host(GAMING), Status::Overridden);
    assert_eq!(b.slot(), RAW);
    tap_fn_space(&mut b);
    assert_eq!(b.slot(), TYPING);
    assert_eq!(
        b.focus(GAMING),
        Status::Ok,
        "after leaving the host follows the windows again"
    );
    assert_eq!(b.slot(), GAMING);
}

#[test]
fn the_top_left_key_also_leaves_raw_and_the_other_keys_are_plain() {
    let mut b = Board::in_slot(TYPING, false);
    into_raw(&mut b);
    // nothing else switches: F1, Esc, F8, F10, the top-right key are plain keys
    for (id, usage) in [
        (F1, key::F1),
        (ESC, key::ESC),
        (F8, key::F8),
        (F10, key::F10),
        (TOP_RIGHT, key::F12),
        ("R3C1", key::TAB),
        ("R1C10", key::F9),
    ] {
        b.clear();
        b.tap(id);
        assert!(b.seen.contains(&usage), "{id}: {:?}", b.seen);
        assert_eq!(b.slot(), RAW, "{id} does not leave raw");
    }
    b.clear();
    b.tap(TOP_LEFT);
    assert_eq!(b.seen, [], "the top-left key types nothing");
    assert_eq!(b.slot(), TYPING);
}

#[test]
fn raw_has_no_mod_tap_no_layers_no_socd_and_no_game_mode() {
    let mut b = Board::in_slot(RAW, false);
    // home row: a held A is A at once (typing waits to see whether it is a modifier)
    b.clear();
    b.set(A, true);
    b.wait(1);
    assert_eq!(b.reports, [vec![key::A]]);
    b.wait(400);
    assert_eq!(b.reports, [vec![key::A]], "never a Super");
    b.set(A, false);
    // Alt is Alt, not the nav layer; right Shift is Shift, not the command layer
    b.clear();
    b.set("R6C3", true);
    b.set(J, true);
    let mut chord = b.reports.last().unwrap().clone();
    chord.sort_unstable();
    assert_eq!(chord, [key::J, key::LALT], "Alt+J");
    b.set(J, false);
    b.set("R6C3", false);
    // W and S together: both down (no SOCD)
    b.clear();
    b.set(W, true);
    b.set(S, true);
    let mut chord = b.reports.last().unwrap().clone();
    chord.sort_unstable();
    assert_eq!(chord, [key::S, key::W], "no SOCD");
    b.set(W, false);
    b.set(S, false);
    // Fn does nothing but be Fn: no layer content at all, no game mode, no LED event, no knob
    b.clear();
    b.chord(&[FN, TOP_RIGHT]);
    assert!(b.seen.contains(&key::F12));
    assert_eq!(b.slot(), RAW);
    b.clear();
    b.chord(&[FN, "R3C8"]); // U: Fn+U is a LED key in the other profiles
    assert_eq!(b.leds, Vec::<u8>::new());
    b.chord(&[FN, "R4C7"]); // H
    assert!(b.seen.contains(&key::H), "Fn+H is H: {:?}", b.seen);
    assert!(b.kb.layers() == [0] || b.kb.layers() == [0, LAYER_FN]);
    assert_eq!(b.cmds, Vec::<u16>::new());
}

#[test]
fn fn_space_does_not_type_a_space_in_any_profile() {
    for slot in [GAMING, TYPING, STENO, RAW] {
        let mut b = Board::in_slot(slot, false);
        b.clear();
        tap_fn_space(&mut b);
        assert!(!b.seen.contains(&key::SPACE), "slot {slot}: {:?}", b.seen);
        assert!(b.consumers.is_empty() && b.cmds.is_empty());
    }
}

#[test]
fn the_gesture_reports_what_it_used_so_the_dongle_chord_can_stand_aside() {
    use steno_common::rawgesture::Tap;
    let mut b = Board::in_slot(TYPING, false);
    let mut taps = Vec::new();
    for _ in 0..3 {
        b.set(FN, true);
        b.set(SPACE, true);
        taps.push(b.tap);
        b.set(SPACE, false);
        b.set(FN, false);
    }
    assert_eq!(taps, [Tap::None, Tap::None, Tap::Enter]);
    b.set(FN, true);
    b.set(SPACE, true);
    assert_eq!(b.tap, Tap::Leave);
}

#[test]
fn a_recovery_puts_raw_back_to_its_defaults_and_ends_the_gesture_state() {
    let mut b = Board::in_slot(TYPING, false);
    tap_fn_space(&mut b);
    tap_fn_space(&mut b);
    assert_eq!(b.svc.raw_taps(), 2);
    b.svc.recover();
    assert_eq!(b.svc.raw_taps(), 0);
    b.scan();
    b.scan();
    assert_eq!(*b.svc.keymap(RAW).unwrap(), Keymap::default_for_slot(RAW));
    assert_eq!(
        *b.svc.engine.slot(RAW).unwrap(),
        Profile::default_for_slot(RAW)
    );
    assert_eq!(b.slot(), TYPING);
}
