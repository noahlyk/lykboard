//! The default profile keys, end to end as the scan task runs them: rapid-trigger engine, steno filter, the active
//! slot's keymap, the switcher.
//!
//! The top-left key (R1C1) goes to the base profile in every profile and types nothing; the top-right key (R1C13)
//! enters steno from typing and gaming; F1 is "base, all layers off"; Esc, F8 and F10 are plain keys; Fn+Esc is Caps
//! Lock and Fn+top-right is F12. Leaving steno is the top-left key, F1 or the `{:engine:toggle}` stroke.

// Same pedantic opt-outs as the other host tests.
#![allow(
    clippy::cast_possible_truncation,
    clippy::missing_const_for_fn,
    clippy::needless_range_loop
)]

mod util;
use steno_common::hid::key;
use steno_common::keymap::Action;
use steno_common::keymaps::{Keymap, KeymapSet};
use steno_common::profile::{NUM_SLOTS, ProfileSet};
use steno_common::protocol::Status;
use steno_common::service::ProfileService;
use steno_hands::capture::{StenoMap, bit};
use util::*;

#[test]
fn the_thumbs_are_the_steno_vowel_keys_and_the_special_keys_are_not_steno_keys() {
    for (id, vowel) in THUMBS.into_iter().zip([bit::A, bit::O, bit::E, bit::U]) {
        assert_eq!(StenoMap::LYK.bits(idx(id)), vowel, "{id}");
    }
    for id in [F1, F8, F10, ESC, FN, TOP_LEFT, TOP_RIGHT] {
        assert!(
            !StenoMap::LYK.is_steno(idx(id)),
            "{id} must not be captured"
        );
        assert!(!StenoMap::PLOVER.is_steno(idx(id)), "{id}");
    }
}

/// The game mode decides which slot "the base profile" is.
fn base_of(from: usize) -> usize {
    if from == GAMING { GAMING } else { TYPING }
}

#[test]
fn the_top_left_key_goes_to_the_base_profile_from_every_profile_and_types_nothing() {
    for brain in [false, true] {
        for from in [GAMING, TYPING, STENO, RAW] {
            let mut b = Board::in_slot(from, brain);
            b.tap(TOP_LEFT);
            assert_eq!(b.slot(), base_of(from), "from {from}, brain {brain}");
            assert_eq!(b.seen, [], "types nothing (from {from})");
            assert_eq!(b.link.pending(), 0, "no stroke");
        }
    }
}

#[test]
fn the_top_left_key_leaves_the_layer_without_home_row_mods_too() {
    for slot in [GAMING, TYPING] {
        let mut b = Board::in_slot(slot, false);
        b.tap("R1C10"); // F9: the layer without home-row mods
        assert!(b.kb.layers().contains(&4), "slot {slot}: layer on");
        b.tap(TOP_LEFT);
        assert_eq!(b.kb.layers(), [0], "slot {slot}: back to the base alone");
        assert_eq!(b.slot(), slot);
    }
}

#[test]
fn f1_goes_to_the_base_profile_from_typing_and_steno_with_and_without_a_brain() {
    for brain in [false, true] {
        for from in [TYPING, STENO] {
            let mut b = Board::in_slot(from, brain);
            b.tap(F1);
            assert_eq!(b.slot(), TYPING, "F1 from {from}, brain {brain}");
            assert_eq!(b.seen, [], "no F key reaches the host");
        }
    }
}

#[test]
fn the_top_right_key_enters_steno_from_typing_and_gaming_and_does_nothing_in_steno() {
    for brain in [false, true] {
        for from in [TYPING, GAMING] {
            let mut b = Board::in_slot(from, brain);
            b.tap(TOP_RIGHT);
            assert_eq!(b.slot(), STENO, "from {from}, brain {brain}");
            assert_eq!(b.seen, [], "no F12 reaches the host");
        }
        let mut b = Board::in_slot(STENO, brain);
        b.tap(TOP_RIGHT);
        assert_eq!(b.slot(), STENO, "a no-op in steno, brain {brain}");
        assert_eq!(b.seen, []);
        assert_eq!(b.link.pending(), 0);
    }
}

#[test]
fn fn_plus_the_top_right_key_is_f12_and_the_application_key_is_fn_plus_pgup() {
    for slot in [GAMING, TYPING, STENO] {
        let mut b = Board::in_slot(slot, false);
        b.chord(&[FN, TOP_RIGHT]);
        assert_eq!(b.slot(), slot, "no profile change");
        assert!(b.seen.contains(&key::F12), "slot {slot}: {:?}", b.seen);
        assert!(!b.seen.contains(&key::APPLICATION));
    }
    for slot in [GAMING, TYPING] {
        let mut b = Board::in_slot(slot, false);
        b.chord(&[FN, "R5C13"]);
        assert!(b.seen.contains(&key::APPLICATION), "slot {slot}");
        assert!(!b.seen.contains(&key::PAGE_UP), "Fn replaces it");
    }
}

#[test]
fn f8_and_f10_are_plain_keys_with_their_fn_functions() {
    for slot in [GAMING, TYPING] {
        for (id, usage) in [(F8, key::F8), (F10, key::F10)] {
            let mut b = Board::in_slot(slot, false);
            b.tap(id);
            assert_eq!(b.slot(), slot, "{id} switches nothing");
            assert!(b.seen.contains(&usage), "{id} types itself in {slot}");
        }
        let mut b = Board::in_slot(slot, false);
        b.chord(&[FN, F10]);
        assert!(b.seen.contains(&key::SCROLL_LOCK));
        assert!(!b.seen.contains(&key::F10));
    }
    // Fn+F8 is the brightness knob key, not a key press
    let mut b = Board::in_slot(TYPING, false);
    b.chord(&[FN, F8]);
    assert!(!b.seen.contains(&key::F8));
    assert_eq!(b.slot(), TYPING);
}

#[test]
fn esc_is_esc_and_fn_esc_is_caps_lock() {
    for slot in [GAMING, TYPING] {
        let mut b = Board::in_slot(slot, false);
        b.tap(ESC);
        assert_eq!(b.slot(), slot);
        assert!(b.seen.contains(&key::ESC));
        let mut b = Board::in_slot(slot, false);
        b.fn_esc();
        assert_eq!(b.slot(), slot, "Fn+Esc switches nothing in {slot}");
        assert!(b.seen.contains(&key::CAPS_LOCK), "slot {slot}");
        assert!(!b.seen.contains(&key::ESC));
    }
}

#[test]
fn only_the_top_left_key_f1_and_the_toggle_stroke_leave_steno() {
    for brain in [false, true] {
        for (id, leaves) in [
            (TOP_LEFT, true),
            (F1, true),
            (ESC, false),
            (F8, false),
            (F10, false),
        ] {
            let mut b = Board::in_slot(STENO, brain);
            b.tap(id);
            assert_eq!(b.slot() != STENO, leaves, "{id}, brain {brain}");
        }
        // Fn+Esc is Caps Lock now: it stays in steno
        let mut b = Board::in_slot(STENO, brain);
        b.fn_esc();
        assert_eq!(b.slot(), STENO, "brain {brain}");
        assert!(!b.seen.contains(&key::ESC));
    }
}

#[test]
fn round_trips_by_keys_alone() {
    for brain in [false, true] {
        let mut b = Board::new(brain);
        assert_eq!(b.slot(), TYPING, "boot");
        for (id, to) in [
            (TOP_RIGHT, STENO),
            (F1, TYPING),
            (TOP_RIGHT, STENO),
            (TOP_LEFT, TYPING),
            (TOP_RIGHT, STENO),
            (TOP_RIGHT, STENO),
            (F1, TYPING),
        ] {
            b.tap(id);
            assert_eq!(b.slot(), to, "{id}, brain {brain}");
        }
    }
}

#[test]
fn steno_captures_strokes_but_never_the_way_out() {
    let mut b = Board::in_slot(STENO, true);
    b.chord(&["R4C2", "T1"]);
    assert_eq!(b.link.pending(), 1, "capture is running");
    assert_eq!(b.seen, []);
    // a profile key pressed during a chord: the profile changes at once and the stroke is abandoned (keymux
    // `leave_mid_stroke: Discard`); the strokes do not start again until every finger is up
    b.set("R4C3", true);
    b.set(F1, true);
    b.set(F1, false);
    assert_eq!(b.slot(), TYPING, "the switch does not wait for the fingers");
    b.set("R4C3", false);
    b.scan();
    assert_eq!(b.slot(), TYPING);
    assert_eq!(b.link.pending(), 1, "no stroke from the abandoned chord");
    // and typing types again
    b.tap("R4C3");
    assert!(b.seen.contains(&key::S));
}

#[test]
fn an_on_board_switch_holds_off_the_host_until_the_current_slots_key() {
    // typing -> steno by the top-right key: the override is on
    let mut b = Board::in_slot(GAMING, false);
    b.tap(TOP_RIGHT);
    assert_eq!(b.slot(), STENO);
    assert_eq!(b.host(GAMING), Status::Overridden);
    assert_eq!(b.host(TYPING), Status::Overridden);
    // F1 goes to the base profile (the game mode is on: gaming) and keeps the override ...
    b.tap(F1);
    assert_eq!(b.slot(), GAMING);
    assert_eq!(b.host(TYPING), Status::Overridden);
    // ... until the same base key is pressed again: control goes back, nothing switches
    b.tap(F1);
    assert_eq!(b.slot(), GAMING, "no switch");
    assert_eq!(b.host(TYPING), Status::Ok, "F1 again hands control back");
    // the same key with no override takes it, although nothing switches
    let mut b = Board::new(false);
    b.tap(F1);
    assert_eq!(b.slot(), TYPING);
    assert_eq!(b.host(GAMING), Status::Overridden);
    b.tap(F1);
    assert_eq!(b.host(GAMING), Status::Ok);
}

#[test]
fn a_saved_keymap_wins_and_recovery_brings_the_defaults_back() {
    let mut saved = KeymapSet::defaults();
    saved.slots[TYPING].layers[0][idx(F1)] = Action::Key(key::F1);
    saved.slots[TYPING].layers[0][idx(TOP_RIGHT)] = Action::NoOp;
    let svc = ProfileService::from_pages(&ProfileSet::defaults().serialize(), &saved.serialize());
    let mut b = Board::with(svc, false);
    b.tap(F1);
    assert!(b.seen.contains(&key::F1));
    b.tap(TOP_RIGHT);
    assert_eq!(b.slot(), TYPING, "the saved keymap made it a no-op");

    b.svc.recover();
    b.scan();
    b.seen.clear();
    b.tap(F1);
    assert_eq!(b.seen, []);
    // F1 in typing took the override above; the top-right key still switches
    b.tap(TOP_RIGHT);
    assert_eq!(b.slot(), STENO);
    for slot in 0..NUM_SLOTS {
        assert_eq!(*b.svc.keymap(slot).unwrap(), Keymap::default_for_slot(slot));
    }
}
