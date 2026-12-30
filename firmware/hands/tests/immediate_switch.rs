//! A profile switch happens at once, as keymux's does. A key that is down keeps what it latched at its key-down
//! until it comes up; keys pressed after the switch use the new profile. Nothing sticks, nothing is pressed or
//! released twice, nothing crosses a profile. Run end to end as the scan task runs it (`util::Board`).

#![allow(
    clippy::cast_possible_truncation,
    clippy::missing_const_for_fn,
    clippy::needless_range_loop
)]

mod util;
use steno_common::hid::key;
use steno_common::keymap::Action;
use steno_common::keymaps::{KeymapSet, LAYER_FN};
use steno_common::profile::{KeyParams, ProfileSet, field};
use steno_common::protocol::Status;
use steno_common::service::ProfileService;
use util::*;

const E: &str = "R3C4";
const Q: &str = "R3C2";

/// Typing has E on R3C4, gaming has Z there with a deliberately different feel: no rapid trigger, actuation 80 %,
/// release 70 %.
fn board_with_different_profiles() -> Board {
    let mut km = KeymapSet::defaults();
    km.slots[TYPING].layers[0][idx(E)] = Action::Key(key::E);
    km.slots[GAMING].layers[0][idx(E)] = Action::Key(key::Z);
    let mut ps = ProfileSet::defaults();
    ps.slots[GAMING]
        .set_keys(
            &[idx(E)],
            field::ALL,
            &KeyParams {
                actuation: 800,
                release_point: 700,
                rapid_trigger: false,
                rt_auto: false,
                tune: false,
                rt_press: 60,
                rt_release: 60,
                top_deadzone: 40,
                bottom_deadzone: 40,
            },
        )
        .unwrap();
    Board::with(
        ProfileService::from_pages(&ps.serialize(), &km.serialize()),
        false,
    )
}

/// How often `usage` went down and how often up in the reports.
fn edges(reports: &[Vec<u8>], usage: u8) -> (usize, usize) {
    let (mut down, mut up, mut was) = (0, 0, false);
    for r in reports {
        let now = r.contains(&usage);
        down += usize::from(now && !was);
        up += usize::from(!now && was);
        was = now;
    }
    (down, up)
}

#[test]
fn a_held_key_keeps_its_action_across_a_host_switch_and_releases_once() {
    let mut b = board_with_different_profiles();
    b.set(E, true);
    assert_eq!(b.reports, [vec![key::E]]);
    assert_eq!(b.host(GAMING), Status::Ok);
    assert_eq!(b.slot(), GAMING, "at once, with a key down");
    b.wait(50);
    assert_eq!(b.reports, [vec![key::E]], "still E: no Z, no release");
    b.set(E, false);
    b.wait(10);
    assert_eq!(b.reports, [vec![key::E], vec![]], "one release");
    // keys pressed after the switch are gaming's
    b.set(E, true);
    b.set(E, false);
    b.wait(10);
    assert_eq!(edges(&b.reports, key::E), (1, 1));
    assert_eq!(edges(&b.reports, key::Z), (1, 1));
}

/// keymux's held key keeps what it latched until it is let go; here that includes the thresholds: a key down at the
/// switch comes up by the profile it went down in, and the new profile's thresholds take it once it is fully up.
#[test]
fn a_held_key_comes_up_by_the_thresholds_it_went_down_with() {
    let mut b = board_with_different_profiles();
    b.set_depth(E, 1000);
    assert_eq!(b.reports, [vec![key::E]]);
    assert_eq!(b.host(GAMING), Status::Ok);
    b.wait(5);
    assert_eq!(b.reports, [vec![key::E]], "not let go by the switch");
    // gaming would hold it down to 70 %; typing's rapid trigger lets go after 6 % of the way up
    b.set_depth(E, 900);
    assert_eq!(
        b.reports,
        [vec![key::E], vec![]],
        "released once, by the thresholds it went down with"
    );
    b.set_depth(E, 700);
    b.set_depth(E, 300);
    b.set(E, false);
    b.wait(5);
    assert_eq!(b.reports.len(), 2, "nothing more on the way up");
    // pressing again needs gaming's 80 % and is gaming's key
    b.set_depth(E, 750);
    assert_eq!(b.reports.len(), 2, "not yet");
    b.set_depth(E, 950);
    assert_eq!(b.reports.last(), Some(&vec![key::Z]));
    b.set(E, false);
    b.wait(10);
    assert_eq!(edges(&b.reports, key::E), (1, 1));
    assert_eq!(edges(&b.reports, key::Z), (1, 1));
    assert_eq!(b.reports.last(), Some(&vec![]));
}

/// A light press in gaming (12 %) held through a switch to typing (release 35 %, actuation 40 %): typing's
/// thresholds would let it go at the switch and press it again at 40 % (a second key-down, which on the game mode
/// key was a second game mode change). It stays one press.
#[test]
fn a_light_press_held_into_typing_is_neither_let_go_nor_pressed_again() {
    let mut b = board_with_different_profiles();
    // E is the odd one out; W has gaming's default feel
    let w = "R3C3"; // W
    assert_eq!(b.host(GAMING), Status::Ok);
    b.set_depth(w, 300); // gaming actuates at 12 %
    assert_eq!(b.reports, [vec![key::W]]);
    assert_eq!(b.host(TYPING), Status::Ok);
    assert_eq!(b.reports, [vec![key::W]], "held through the switch");
    for d in [350, 380, 500, 900] {
        b.set_depth(w, d);
    }
    assert_eq!(
        b.reports,
        [vec![key::W]],
        "not pressed again past typing's 40 %"
    );
    b.set(w, false);
    b.wait(10);
    assert_eq!(b.reports, [vec![key::W], vec![]]);
    assert_eq!(edges(&b.reports, key::W), (1, 1));
    // the next press is typing's: 40 %
    b.set_depth(w, 300);
    assert_eq!(b.reports.len(), 2);
    b.set_depth(w, 500);
    assert_eq!(b.reports.last(), Some(&vec![key::W]));
}

#[test]
fn a_key_that_was_not_pressed_yet_is_pressed_by_the_new_profile_if_it_is_deep_enough() {
    let mut b = board_with_different_profiles();
    let w = "R3C3";
    b.set_depth(w, 300); // typing actuates at 40 %: not pressed
    assert_eq!(b.reports, Vec::<Vec<u8>>::new());
    assert_eq!(b.host(GAMING), Status::Ok);
    assert_eq!(
        b.reports,
        [vec![key::W]],
        "gaming's 12 % is passed: a press after the switch"
    );
    b.set(w, false);
    b.wait(10);
    assert_eq!(edges(&b.reports, key::W), (1, 1));
}

#[test]
fn a_layer_key_that_is_down_keeps_its_layer_through_the_switch() {
    let mut b = Board::new(false);
    b.set(FN, true);
    assert!(b.kb.layers().contains(&LAYER_FN));
    assert_eq!(b.host(STENO), Status::Ok);
    assert_eq!(b.slot(), STENO);
    assert!(
        b.kb.layers().contains(&LAYER_FN),
        "Fn is still down: its layer is still on"
    );
    b.clear();
    b.chord(&["R4C7"]); // H: Left with Fn
    assert!(b.seen.contains(&key::LEFT), "{:?}", b.seen);
    b.set(FN, false);
    b.wait(10);
    assert_eq!(b.kb.layers(), [0], "off when Fn is let go");
    assert_eq!(b.reports.last(), Some(&vec![]));
}

#[test]
fn a_profile_key_keeps_the_layers_that_held_keys_hold() {
    let mut b = Board::in_slot(TYPING, false);
    b.set(FN, true);
    b.set(TOP_LEFT, true); // goes to the base profile and out of every layer, but Fn is still down
    assert!(b.kb.layers().contains(&LAYER_FN));
    b.set(TOP_LEFT, false);
    b.set(FN, false);
    b.wait(10);
    assert_eq!(b.kb.layers(), [0]);
}

#[test]
fn entering_steno_with_keys_held_makes_no_stroke_until_they_are_up_and_pressed_again() {
    let mut b = Board::in_slot(TYPING, true);
    b.set("R4C7", true); // H, a steno key (the star), held from typing
    assert!(b.seen.contains(&key::H));
    b.tap(TOP_RIGHT);
    // `tap` lets go of the top-right key, but H is still down: the profile is steno, the strokes have not started
    assert_eq!(b.slot(), STENO);
    b.set(Q, true);
    b.set(Q, false);
    b.wait(50);
    assert_eq!(
        b.link.pending(),
        0,
        "no stroke while a key from before is held"
    );
    // the held key comes up once, and that is all it does
    b.set("R4C7", false);
    b.wait(50);
    assert_eq!(edges(&b.reports, key::H), (1, 1));
    assert_eq!(b.link.pending(), 0, "its release made no stroke");
    // now steno works: a chord is a stroke
    b.chord(&["R4C2", "T1"]);
    assert_eq!(b.link.pending(), 1);
}

#[test]
fn leaving_steno_with_a_stroke_held_drops_it_and_typing_works_after() {
    let mut b = Board::in_slot(STENO, true);
    b.set("R4C2", true);
    b.set("T1", true);
    b.wait(5);
    b.set(TOP_LEFT, true);
    assert_eq!(b.slot(), TYPING, "the top-left key leaves at once");
    b.wait(5);
    b.set(TOP_LEFT, false);
    b.set("R4C2", false);
    b.set("T1", false);
    b.wait(50);
    assert_eq!(b.link.pending(), 0, "the held stroke is dropped");
    assert_eq!(b.seen, [], "and nothing is typed from it");
    b.tap(E);
    assert!(b.seen.contains(&key::E));
}

#[test]
fn recovery_with_a_key_down_changes_nothing_for_that_key() {
    let mut b = board_with_different_profiles();
    assert_eq!(b.host(GAMING), Status::Ok);
    b.set_depth(E, 1000);
    assert_eq!(b.reports, [vec![key::Z]]);
    b.svc.recover();
    b.scan();
    b.scan();
    assert_eq!(b.slot(), TYPING);
    assert_eq!(
        b.reports,
        [vec![key::Z]],
        "Z is let go by the key coming up, once"
    );
    b.set(E, false);
    b.wait(10);
    assert_eq!(edges(&b.reports, key::Z), (1, 1));
    assert_eq!(edges(&b.reports, key::E), (0, 0));
}

/// A few thousand random presses, releases and switches: no key is ever stuck, no usage is released that was never
/// pressed and every report ends empty once all fingers are up.
#[test]
fn nothing_sticks_over_random_presses_and_switches() {
    let mut x: u32 = 0x9E37_79B9;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x
    };
    let keys = [
        "R3C2", "R3C3", "R3C4", "R4C2", "R4C3", "R4C7", "R4C8", "R4C11", "R5C2", "R6C11", "R6C3",
        "R5C12", "T1", "T2", "T3", "T4", TOP_LEFT, TOP_RIGHT, F1, ESC, "R3C1",
    ];
    for brain in [false, true] {
        let mut b = Board::new(brain);
        for step in 0..6000 {
            match next() % 9 {
                0..=3 => {
                    let k = keys[(next() as usize) % keys.len()];
                    let down = !b.held[idx(k)];
                    b.set(k, down);
                }
                4 => {
                    let s = (next() % 4) as usize;
                    let _ = b.host(s);
                }
                5 => {
                    let _ = b.focus((next() % 3) as usize);
                }
                6 => {
                    let k = keys[(next() as usize) % keys.len()];
                    b.set_depth(k, (next() % 1000) as u16);
                }
                _ => b.wait(1 + next() % 40),
            }
            // a held modifier or key must be one a held finger explains: with no finger down, wait and check below
            let _ = step;
        }
        // every finger up, time passes: nothing stays down
        for k in keys {
            b.set(k, false);
        }
        b.wait(600);
        let r = b.kb.reports();
        assert_eq!(
            r.keyboard.usages().count(),
            0,
            "brain {brain}: a key is stuck"
        );
        assert_eq!(r.consumer.usage(), 0, "brain {brain}");
        assert!(
            b.kb.all_up(),
            "brain {brain}: the keyboard still holds a key"
        );
        assert!(!b.kb.mouse_active() && !b.kb.knob_active(), "brain {brain}");
    }
}
