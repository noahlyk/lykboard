//! The default profile keys, end to end as the scan task runs them: rapid-trigger engine, steno filter, the active
//! slot's keymap, the switcher.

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
fn the_practice_thumbs_are_the_steno_vowel_keys() {
    for (id, vowel) in THUMBS.into_iter().zip([bit::A, bit::O, bit::E, bit::U]) {
        assert_eq!(StenoMap::LYK.bits(idx(id)), vowel, "{id}");
    }
    for id in [F1, F8, F10, ESC, FN] {
        assert!(
            !StenoMap::LYK.is_steno(idx(id)),
            "{id} must not be captured"
        );
        assert!(!StenoMap::PLOVER.is_steno(idx(id)), "{id}");
    }
}

#[test]
fn f1_f10_f8_switch_in_typing_steno_and_practice_with_and_without_a_brain() {
    for brain in [false, true] {
        for from in [TYPING, STENO, PRACTICE] {
            for (id, to) in [(F1, TYPING), (F10, STENO), (F8, PRACTICE)] {
                let mut b = Board::in_slot(from, brain);
                b.tap(id);
                assert_eq!(b.slot(), to, "{id} from {from}, brain {brain}");
                assert_eq!(b.seen, [], "no F key reaches the host");
                assert_eq!(b.link.pending(), 0, "no stroke");
            }
        }
    }
}

#[test]
fn fn_esc_goes_to_steno_from_typing_and_to_typing_from_everywhere_else() {
    for brain in [false, true] {
        for (from, to) in [
            (GAMING, TYPING),
            (TYPING, STENO),
            (STENO, TYPING),
            (PRACTICE, TYPING),
        ] {
            let mut b = Board::in_slot(from, brain);
            b.fn_esc();
            assert_eq!(b.slot(), to, "from {from}, brain {brain}");
            assert!(!b.seen.contains(&key::ESC));
        }
    }
    // Esc without Fn is Esc in gaming and typing
    for slot in [GAMING, TYPING] {
        let mut b = Board::in_slot(slot, false);
        b.tap(ESC);
        assert_eq!(b.slot(), slot);
        assert!(b.seen.contains(&key::ESC));
    }
}

#[test]
fn esc_alone_leaves_steno_and_practice() {
    for brain in [false, true] {
        for from in [STENO, PRACTICE] {
            let mut b = Board::in_slot(from, brain);
            b.tap(ESC);
            assert_eq!(b.slot(), TYPING, "from {from}, brain {brain}");
            assert!(!b.seen.contains(&key::ESC));
        }
    }
}

#[test]
fn round_trips_by_keys_alone() {
    for brain in [false, true] {
        let mut b = Board::new(brain);
        assert_eq!(b.slot(), TYPING, "boot");
        for (ids, to) in [
            (&[F10][..], STENO),
            (&[F1], TYPING),
            (&[F8], PRACTICE),
            (&[F10], STENO),
            (&[F8], PRACTICE),
            (&[F1], TYPING),
            (&[FN, ESC], STENO),
            (&[FN, ESC], TYPING),
            (&[FN, ESC], STENO),
            (&[F8], PRACTICE),
            (&[FN, ESC], TYPING),
        ] {
            b.chord(ids);
            assert_eq!(b.slot(), to, "{ids:?}, brain {brain}");
        }
    }
}

#[test]
fn steno_captures_strokes_but_never_the_way_out() {
    let mut b = Board::in_slot(STENO, true);
    b.chord(&["R4C2", "T1"]);
    assert_eq!(b.link.pending(), 1, "capture is running");
    assert_eq!(b.seen, []);
    // a profile key pressed during a chord: the switch waits for every finger, and the stroke is abandoned
    // (keymux `leave_mid_stroke: Discard`)
    b.set("R4C3", true);
    b.set(F1, true);
    b.set(F1, false);
    assert_eq!(b.slot(), STENO);
    b.set("R4C3", false);
    b.scan();
    assert_eq!(b.slot(), TYPING);
    assert_eq!(b.link.pending(), 1);
    // and typing types again
    b.tap("R4C3");
    assert!(b.seen.contains(&key::S));
}

#[test]
fn practice_thumbs_type_c_v_n_m_and_nothing_is_captured() {
    for brain in [false, true] {
        let mut b = Board::in_slot(PRACTICE, brain);
        for (id, usage) in THUMBS.into_iter().zip([key::C, key::V, key::N, key::M]) {
            b.seen.clear();
            b.tap(id);
            assert_eq!(b.seen.first(), Some(&usage), "{id}");
            assert!(b.seen.iter().all(|&u| u == usage), "{id}: {:?}", b.seen);
        }
        b.seen.clear();
        b.tap("R4C2");
        assert!(b.seen.contains(&key::A));
        assert_eq!(b.link.pending(), 0);
    }
}

#[test]
fn an_on_board_switch_holds_off_the_host_until_the_current_slots_key() {
    for (id, slot) in [(F1, TYPING), (F10, STENO), (F8, PRACTICE)] {
        let mut b = Board::in_slot(GAMING, false);
        b.fn_esc();
        b.tap(id);
        if slot == TYPING {
            // already there: that press itself handed control back
            assert_eq!(b.host(GAMING), Status::Ok);
            continue;
        }
        assert_eq!(b.host(GAMING), Status::Overridden);
        assert_eq!(b.host(slot), Status::Overridden);
        b.tap(id);
        assert_eq!(b.slot(), slot, "no switch");
        assert_eq!(b.host(GAMING), Status::Ok, "{id} again hands control back");
        assert_eq!(b.slot(), GAMING);
    }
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
    saved.slots[TYPING].layers[1][idx(ESC)] = Action::Transparent;
    let svc = ProfileService::from_pages(&ProfileSet::defaults().serialize(), &saved.serialize());
    let mut b = Board::with(svc, false);
    b.tap(F1);
    assert!(b.seen.contains(&key::F1));
    b.fn_esc();
    assert_eq!(b.slot(), TYPING);

    b.svc.recover();
    b.scan();
    b.seen.clear();
    b.tap(F1);
    assert_eq!(b.seen, []);
    // F1 in typing took the override above; Fn+Esc still switches
    b.fn_esc();
    assert_eq!(b.slot(), STENO);
    for slot in 0..NUM_SLOTS {
        assert_eq!(*b.svc.keymap(slot).unwrap(), Keymap::default_for_slot(slot));
    }
}
