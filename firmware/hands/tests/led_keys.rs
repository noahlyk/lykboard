//! The LED keys on the Fn layer of every default profile but raw: what they are, that they change no existing binding, and
//! that they reach the board (not the host) as events.

#![allow(
    clippy::cast_possible_truncation,
    clippy::missing_const_for_fn,
    clippy::needless_range_loop
)]

mod util;
use steno_common::keymap::{Action, LED_KEYS, led, slot_defaults};
use steno_common::keymaps::{KeyMode, Keymap, LAYER_FN, NUM_LAYERS};
use steno_common::keytable::{KEY_LEGENDS, NUM_KEYS, key_index};
use steno_common::knob::codes;
use steno_hands::capture::StenoMap;
use util::*;

const BRIGHT_DOWN: &str = "R3C8";
const BRIGHT_UP: &str = "R3C9";
const MODE: &str = "R4C12";
const TOGGLE: &str = "R2C1";

/// The slot's default keymap as it was before the LED keys: the same groups without them.
fn without_led_keys(slot: usize) -> Keymap {
    let mut map = Keymap::plain();
    for group in slot_defaults(slot) {
        if *group == LED_KEYS.as_slice() {
            continue;
        }
        for &(layer, id, action) in *group {
            map.layers[layer as usize][key_index(id).unwrap()] = action;
        }
    }
    map
}

#[test]
fn the_defaults_are_the_four_fn_keys() {
    // the brightness keys are knob keys: their steps come from `knob::Knobs`, not as LED events
    let want = [
        (BRIGHT_DOWN, Action::Knob(codes::LED_DOWN)),
        (BRIGHT_UP, Action::Knob(codes::LED_UP)),
        (MODE, Action::Led(led::NEXT_MODE)),
        (TOGGLE, Action::Led(led::TOGGLE)),
    ];
    assert_eq!(LED_KEYS.len(), want.len());
    // raw has none: its keymap is the plain keys and nothing else
    for slot in 0..RAW {
        let map = Keymap::default_for_slot(slot);
        for (id, action) in want {
            assert_eq!(
                map.layers[LAYER_FN as usize][idx(id)],
                action,
                "slot {slot} {id}"
            );
        }
    }
}

#[test]
fn no_existing_binding_changes() {
    for slot in 0..RAW {
        let old = without_led_keys(slot);
        let new = Keymap::default_for_slot(slot);
        let mut changed = Vec::new();
        for l in 0..NUM_LAYERS {
            for k in 0..NUM_KEYS {
                if old.layers[l][k] != new.layers[l][k] {
                    changed.push((l, k, old.layers[l][k]));
                }
            }
        }
        assert_eq!(changed.len(), 4, "slot {slot}: {changed:?}");
        for (l, k, was) in changed {
            assert_eq!(l, LAYER_FN as usize);
            assert_eq!(was, Action::Transparent, "{} was free on Fn", util::id(k));
            assert!(matches!(new.layers[l][k], Action::Led(_) | Action::Knob(_)));
        }
        assert_eq!(old.modes, [KeyMode::Normal; NUM_KEYS]);
    }
}

#[test]
fn the_keys_had_no_fn_legend_in_the_layout() {
    for id in [BRIGHT_DOWN, BRIGHT_UP, MODE, TOGGLE] {
        assert_eq!(KEY_LEGENDS[idx(id)].1, "", "{id}");
    }
}

#[test]
fn fn_plus_key_is_an_led_event_and_types_nothing_in_every_slot() {
    for slot in [GAMING, TYPING, STENO] {
        for brain in [false, true] {
            for (id, code) in [
                // the brightness keys make no LED event: the knobs step them (`common/tests/knob.rs`)
                (BRIGHT_DOWN, None),
                (BRIGHT_UP, None),
                (MODE, Some(led::NEXT_MODE)),
                (TOGGLE, Some(led::TOGGLE)),
            ] {
                // In steno with the brain the steno keys are taken before the keymap sees them (Fn + a steno
                // key is a chord): there only Fn+` reaches the LEDs.
                if slot == STENO && brain && StenoMap::LYK.is_steno(idx(id)) {
                    continue;
                }
                let mut b = Board::in_slot(slot, brain);
                b.chord(&[FN, id]);
                let want: Vec<u8> = code.into_iter().collect();
                assert_eq!(b.leds, want, "slot {slot} brain {brain} {id}");
                assert!(b.seen.is_empty(), "slot {slot} {id}: {:?}", b.seen);
                assert_eq!(b.consumers, []);
                assert_eq!(b.slot(), slot, "no profile change");
                // without Fn the same key is its own key, no LED event
                let mut b = Board::in_slot(slot, brain);
                b.tap(id);
                assert!(b.leds.is_empty(), "slot {slot} {id} without Fn");
            }
        }
    }
}

#[test]
fn an_led_key_acts_once_per_press() {
    let mut b = Board::in_slot(TYPING, false);
    b.set(FN, true);
    b.set(MODE, true);
    b.wait(300);
    b.set(MODE, false);
    b.set(FN, false);
    assert_eq!(b.leds, [led::NEXT_MODE]);
}

#[test]
fn the_led_action_encodes_and_validates() {
    for c in 0..led::COUNT {
        let a = Action::Led(c);
        assert_eq!(a.validate(), Ok(()));
        let bytes = a.encode().unwrap();
        assert_eq!(Action::decode(bytes), Some(a));
    }
    assert!(Action::Led(led::COUNT).validate().is_err());
    // the default keymaps still validate and survive the page round trip
    for slot in 0..4 {
        assert_eq!(Keymap::default_for_slot(slot).validate(), Ok(()));
    }
    let set = steno_common::keymaps::KeymapSet::defaults();
    let page = set.serialize();
    assert_eq!(
        steno_common::keymaps::KeymapSet::deserialize(&page).unwrap(),
        set
    );
}
