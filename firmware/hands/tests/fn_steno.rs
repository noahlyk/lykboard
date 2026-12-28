//! Fn in the steno profile on a board where only some keys have switches: the layer comes on and shows on the LEDs,
//! and every fitted key does what its Fn binding says.

#![allow(
    clippy::assert_is_empty,
    clippy::cast_possible_truncation,
    clippy::needless_range_loop
)]

mod util;
use steno_common::engine::KeyTarget;
use steno_common::hid::key as k;
use steno_common::keymap::Action;
use steno_common::keymaps::LAYER_FN;
use steno_common::keytable::NUM_KEYS;
use steno_common::ledmap::LED_COUNT;
use steno_common::ledsvc::{LedService, roles};
use steno_common::profile::{KeyParams, field};
use steno_hands::capture::StenoMap;
use steno_hands::lights::steno_keys;
use steno_leds::color::Frame;
use steno_leds::config::LedConfig;
use steno_leds::engine::{Layer, Usb};
use util::*;

/// The keys with a switch, Fn and Space aside (Fn + Space is the raw gesture and the dongle chord).
const W: &str = "R3C3";
const A: &str = "R4C2";
const S: &str = "R4C3";
const D: &str = "R4C4";
const T3: &str = "T3";
const T4: &str = "T4";

/// The steno profile as the board in use has it saved: every key actuates at 600, lets go at 400, no rapid trigger.
fn steno() -> Board {
    let mut b = Board::in_slot(STENO, true);
    let params = KeyParams {
        actuation: 600,
        release_point: 400,
        ..KeyParams::steno()
    };
    b.svc
        .engine
        .set_key_params(STENO, field::ALL, KeyTarget::All, &params)
        .unwrap();
    b.clear();
    b
}

/// The steno profile's LEDs, settled, with `layers` on.
fn frame(b: &Board, layers: &[u8]) -> Frame {
    let mut s = LedService::new(LedConfig::DEFAULT);
    s.engine.steno.keys = steno_keys(&StenoMap::LYK);
    s.kb.usb = Usb::Configured;
    s.kb.slot = STENO as u8;
    s.kb.roles = roles(b.svc.keymap(STENO).unwrap(), layers);
    let mut f = Frame::BLACK;
    for i in 0..100 {
        s.sample(&[0; NUM_KEYS]);
        s.begin(1000 + i * 16);
        s.render(0, LED_COUNT, &mut f);
        s.finish(&mut f);
    }
    f
}

#[test]
fn fn_held_turns_the_fn_layer_on_and_the_leds_show_it() {
    let mut b = steno();
    b.set(FN, true);
    assert_eq!(b.kb.layers().last(), Some(&LAYER_FN));
    let map = b.svc.keymap(STENO).unwrap();
    assert_eq!(roles(map, b.kb.layers()).layer, Layer::Fn);
    let (base, held) = (frame(&b, &[0]), frame(&b, b.kb.layers()));
    assert_ne!(base.0, held.0);
    b.set(FN, false);
    assert_eq!(b.kb.layers(), [0]);
    assert_eq!(b.link.pending(), 0);
}

#[test]
fn fn_and_a_left_hand_key_is_a_bare_modifier_or_media_stop() {
    for (id, usage) in [(A, k::LGUI), (S, k::LALT), (D, k::LCTRL)] {
        let mut b = steno();
        b.chord(&[FN, id]);
        assert_eq!(b.reports, [vec![usage], vec![]], "{id}");
        assert_eq!(b.link.pending(), 0, "{id}: no stroke");
    }
    let mut b = steno();
    b.chord(&[FN, W]);
    assert_eq!(b.consumers, [0xb7]);
    assert!(b.seen.is_empty());
    assert_eq!(b.link.pending(), 0);
}

#[test]
fn fn_and_the_top_corners_are_game_mode_and_f12() {
    let mut b = steno();
    b.chord(&[FN, TOP_LEFT]);
    assert!(b.seen.is_empty());
    // only the mode changes in steno, the profile stays
    assert_eq!(b.slot(), STENO);
    assert_eq!(b.link.pending(), 0);
    let mut b = steno();
    b.chord(&[FN, TOP_RIGHT]);
    assert!(b.seen.contains(&k::F12));
}

#[test]
fn the_right_thumbs_have_no_fn_binding() {
    let b = steno();
    let map = b.svc.keymap(STENO).unwrap();
    for id in [SPACE, T3, T4] {
        assert_eq!(
            map.layers[LAYER_FN as usize][idx(id)],
            Action::Transparent,
            "{id}"
        );
    }
}

/// Fn takes its profile's actuation point like every other key: 0.6 of the travel in steno, 0.4 in typing.
#[test]
fn fn_actuates_as_deep_as_the_steno_keys() {
    let mut b = steno();
    b.set_depth(FN, 550);
    assert_eq!(b.kb.layers(), [0]);
    b.set_depth(FN, 700);
    assert_eq!(b.kb.layers().last(), Some(&LAYER_FN));
    let mut b = Board::in_slot(TYPING, true);
    b.set_depth(FN, 550);
    assert_eq!(b.kb.layers().last(), Some(&LAYER_FN));
}
