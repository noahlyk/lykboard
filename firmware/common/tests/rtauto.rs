//! Rapid trigger `auto` mode: the binding classification, the engine's per-key enable, latching while a key is down,
//! the steno slot and the old true/false encodings.

// Same pedantic opt-outs as common/src/lib.rs.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::missing_const_for_fn,
    clippy::too_many_lines,
    clippy::uninlined_format_args
)]

use steno_common::engine::{Engine, KeyTarget};
use steno_common::hid::{consumer, key};
use steno_common::keymap::{Action, Keyboard, led};
use steno_common::keymaps::Keymap;
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::mouse::MouseAction;
use steno_common::profile::*;
use steno_common::rtauto::{allow_mask, classify, verdict};
use steno_common::service::ProfileService;

fn on(a: Action) -> bool {
    classify(a).on
}

#[test]
fn classification_of_every_action_type() {
    use keyengine::engine::Sub;
    // plain tap keys: on
    for a in [
        Action::Key(key::A),
        Action::Key(key::N1),
        Action::Key(key::SPACE),
        Action::Key(key::BACKSPACE),
        Action::Key(key::ENTER),
        Action::Key(key::LEFT),
        Action::Key(key::F5),
        Action::Key(key::ESC),
        Action::Key(key::TAB),
        Action::KeyMods(0x01, key::C),
        Action::Consumer(consumer::VOLUME_UP),
        Action::Consumer(consumer::VOLUME_DOWN),
        Action::Mouse(MouseAction::Left),
        Action::Mouse(MouseAction::Button(1)),
        Action::Socd(key::A, key::D),
    ] {
        assert!(on(a), "{a:?} should have rapid trigger");
    }
    // hold / toggle keys: off
    for a in [
        Action::Key(0xE0),
        Action::Key(0xE7),
        Action::Key(key::CAPS_LOCK),
        Action::Key(key::NUM_LOCK),
        Action::Consumer(consumer::BRIGHTNESS_UP),
        Action::Consumer(consumer::NEXT_TRACK),
        Action::Fn,
        Action::MouseLayer,
        Action::Mo(1),
        Action::Tg(2),
        Action::To(0),
        Action::ModTap(key::A, 0xE1),
        Action::ModTap(key::SPACE, keyengine::layer_hold(1)),
        Action::TapDance(Sub::Key(key::A), Sub::Key(key::B)),
        Action::OneShot(0xE1),
        Action::Cmd(3),
        Action::Profile(2, 0),
        Action::GameMode,
        Action::Led(led::TOGGLE),
        Action::Led(led::BRIGHTNESS_UP),
        Action::Knob(0),
        Action::ToggleWasd,
        Action::Bootloader,
        Action::Transparent,
        Action::NoOp,
    ] {
        assert!(!on(a), "{a:?} should not have rapid trigger");
    }
    assert_eq!(classify(Action::Key(0xE1)).why, "modifier");
}

#[test]
fn layers_decide_the_binding() {
    let map = Keymap::plain();
    let a = key_index("R4C2").unwrap();
    // base: the letter A, rapid trigger on; Fn layer on: A is Super, off
    assert!(verdict(&map, &[0], a).on);
    assert!(!verdict(&map, &[0, 1], a).on);
    // a key the Fn layer leaves alone falls through to its base action
    let h = key_index("R4C7").unwrap();
    assert!(allow_mask(&map, &[0])[h]);
    let fnk = key_index("R6C11").unwrap();
    assert!(!allow_mask(&map, &[0])[fnk]);
}

#[test]
fn service_follows_the_layers_that_are_on() {
    let mut svc = ProfileService::from_sets(
        ProfileSet::defaults(),
        0,
        steno_common::keymaps::KeymapSet::defaults(),
        0,
    );
    let (f, a) = (key_index("R6C11").unwrap(), key_index("R4C2").unwrap());
    let mut kb = Keyboard::new();
    kb.configure(svc.active_keymap());
    svc.sync_rt(&kb, false);
    // the engine takes the mask at its next scan
    let d = [0u16; NUM_KEYS];
    svc.engine.process(&d);
    assert!(
        !svc.engine.rt_active(f),
        "the Fn key itself has no rapid trigger"
    );
    kb.press_in(svc.active_keymap(), f);
    svc.sync_rt(&kb, false);
    svc.engine.process(&d);
    // whatever A is on the typing slot's Fn layer, it matches the classification of that binding
    let want = verdict(svc.active_keymap(), kb.layers(), a).on;
    assert_eq!(svc.engine.rt_active(a), want);
    kb.release_in(svc.active_keymap(), f);
    svc.sync_rt(&kb, false);
    svc.engine.process(&d);
    assert_eq!(
        svc.engine.rt_active(a),
        verdict(svc.active_keymap(), &[0], a).on
    );
}

const K: usize = 20;

fn depth(e: &mut Engine, d: u16) -> bool {
    let mut v = [0u16; NUM_KEYS];
    v[K] = d;
    e.process(&v)[K]
}

fn mask_without(k: usize) -> [bool; NUM_KEYS] {
    let mut m = [true; NUM_KEYS];
    m[k] = false;
    m
}

#[test]
fn auto_key_without_rapid_trigger_uses_the_fixed_release_point() {
    let mut e = Engine::new(ProfileSet::defaults()); // typing: actuation 400, release 350, rt_release 60
    assert!(e.rt_active(K));
    e.set_rt_allow(&mask_without(K));
    assert!(!depth(&mut e, 0));
    assert!(!e.rt_active(K));
    assert!(depth(&mut e, 800));
    // rapid trigger would release here (800 -> 700 is 100 >= 60): the fixed release point does not
    assert!(depth(&mut e, 700));
    assert!(depth(&mut e, 400));
    assert!(!depth(&mut e, 300));
    // another key keeps rapid trigger
    assert!(e.rt_active(K + 1));
}

#[test]
fn rapid_trigger_key_releases_on_the_way_up() {
    let mut e = Engine::new(ProfileSet::defaults());
    assert!(depth(&mut e, 800));
    assert!(!depth(&mut e, 700));
}

#[test]
fn a_layer_change_never_alters_a_key_that_is_down() {
    let mut e = Engine::new(ProfileSet::defaults());
    assert!(depth(&mut e, 800)); // down with rapid trigger on
    e.set_rt_allow(&mask_without(K)); // a layer key goes down meanwhile
    assert!(e.rt_active(K), "kept while down");
    assert!(
        !depth(&mut e, 700),
        "still released by rapid trigger, this stroke"
    );
    // back up, fully: now the new mode applies
    assert!(!depth(&mut e, 300));
    assert!(!depth(&mut e, 0));
    assert!(!e.rt_active(K));
    // and the other way: allow again while it is down without rapid trigger
    assert!(depth(&mut e, 800));
    e.set_rt_allow(&[true; NUM_KEYS]);
    assert!(!e.rt_active(K));
    assert!(depth(&mut e, 700), "no rapid trigger release mid-stroke");
    assert!(!depth(&mut e, 0));
    assert!(!depth(&mut e, 0));
    assert!(e.rt_active(K));
}

#[test]
fn explicit_modes_ignore_the_binding() {
    let mut set = ProfileSet::defaults();
    set.slots[1].keys[K] = set.slots[1].keys[K].with_mode(RtMode::Off);
    set.slots[1].keys[K + 1] = set.slots[1].keys[K + 1].with_mode(RtMode::On);
    let mut e = Engine::new(set);
    e.set_rt_allow(&[false; NUM_KEYS]);
    depth(&mut e, 0);
    assert!(!e.rt_active(K), "off stays off");
    assert!(
        e.rt_active(K + 1),
        "on stays on though the binding is a modifier"
    );
    assert!(!e.rt_active(K + 2), "auto follows the binding");
    e.set_rt_allow(&[true; NUM_KEYS]);
    depth(&mut e, 0);
    assert!(!e.rt_active(K));
    assert!(e.rt_active(K + 1));
    assert!(e.rt_active(K + 2));
}

#[test]
fn steno_slot_is_always_off_in_auto() {
    let mut set = ProfileSet::defaults();
    set.boot_slot = STENO_SLOT as u8;
    let mut e = Engine::new(set);
    assert!(!e.rt_active(K), "the steno default is off");
    // auto set by hand in the steno slot is still off, whatever the layers say
    e.set_key_params(
        STENO_SLOT,
        field::RAPID_TRIGGER,
        KeyTarget::All,
        &KeyParams::typing(),
    )
    .unwrap();
    e.set_rt_allow(&[true; NUM_KEYS]);
    depth(&mut e, 0);
    assert!((0..NUM_KEYS).all(|i| !e.rt_active(i)));
    // an explicit on is the owner's call
    e.set_key_params(
        STENO_SLOT,
        field::RAPID_TRIGGER,
        KeyTarget::One(K),
        &KeyParams::typing().with_mode(RtMode::On),
    )
    .unwrap();
    depth(&mut e, 0);
    assert!(e.rt_active(K));
    // switching to typing: auto keys come back on
    e.activate(1).unwrap();
    depth(&mut e, 0);
    assert!(e.rt_active(K + 1));
}

#[test]
fn defaults_are_auto_except_steno() {
    for (slot, m) in [
        (0, RtMode::Auto),
        (1, RtMode::Auto),
        (2, RtMode::Off),
        (3, RtMode::Auto),
    ] {
        let p = Profile::default_for_slot(slot);
        assert!(p.keys.iter().all(|k| k.mode() == m), "slot {slot}");
    }
}

#[test]
fn old_true_false_encodings_read_as_on_and_off() {
    let mut b = KeyParams::typing().encode();
    b[12] = 0x01; // what every older firmware and host wrote for "on"
    assert_eq!(KeyParams::decode(&b).unwrap().mode(), RtMode::On);
    b[12] = 0x00;
    assert_eq!(KeyParams::decode(&b).unwrap().mode(), RtMode::Off);
    b[12] = 0x02;
    assert_eq!(KeyParams::decode(&b).unwrap().mode(), RtMode::Auto);
    b[12] = 0x03;
    let k = KeyParams::decode(&b).unwrap();
    assert_eq!(k.mode(), RtMode::Auto);
    assert!(k.rapid_trigger);
    b[12] = 0x07; // bit 2: tuned to its noise (`gametune`), whatever the mode
    let k = KeyParams::decode(&b).unwrap();
    assert_eq!(
        (k.mode(), k.tune, k.encode()[12]),
        (RtMode::Auto, true, 0x07)
    );
    b[12] = 0x08;
    assert!(KeyParams::decode(&b).is_none());
    // round trip of every mode
    for m in [RtMode::Off, RtMode::On, RtMode::Auto] {
        let k = KeyParams::typing().with_mode(m);
        assert_eq!(KeyParams::decode(&k.encode()), Some(k));
        assert_eq!(k.mode(), m);
    }
    // an auto key encodes as flags 0b11: an older reader that only knows bit 0 sees rapid trigger on
    assert_eq!(KeyParams::typing().encode()[12], 0x03);
    assert_eq!(KeyParams::steno().encode()[12], 0x00);
    assert_eq!(KeyParams::typing().with_mode(RtMode::On).encode()[12], 0x01);
}

#[test]
fn a_whole_page_with_old_flags_loads_as_on() {
    let mut set = ProfileSet::defaults();
    for s in &mut set.slots {
        for k in &mut s.keys {
            *k = k.with_mode(RtMode::On);
        }
    }
    let page = set.serialize();
    let back = ProfileSet::deserialize(&page).expect("page");
    assert_eq!(back.slots[1].keys[0].mode(), RtMode::On);
    // converting is an explicit edit: auto for the whole slot
    let mut e = Engine::new(back);
    e.set_key_params(
        1,
        field::RAPID_TRIGGER,
        KeyTarget::All,
        &KeyParams::typing(),
    )
    .unwrap();
    assert_eq!(e.slot(1).unwrap().keys[5].mode(), RtMode::Auto);
}
