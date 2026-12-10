//! The LED service: the chain table, roles from the layers, key actions, requests, a tap shorter than a frame.

#![allow(
    clippy::many_single_char_names,
    clippy::missing_const_for_fn,
    clippy::too_many_lines
)]
#![allow(clippy::cast_possible_truncation, clippy::needless_range_loop)]

use steno_common::keymap::led;
use steno_common::keymaps::{KeymapSet, LAYER_BASE, LAYER_CMD, LAYER_FN, LAYER_MOUSE, LAYER_NAV};
use steno_common::keytable::{KEY_IDS, NUM_KEYS, key_index};
use steno_common::ledmap::*;
use steno_common::ledsvc::*;
use steno_common::protocol::Status;
use steno_common::protocol_led::{Request, TEST_STOP, field, flag};
use steno_leds::NUM_LEDS;
use steno_leds::color::Frame;
use steno_leds::config::{LedConfig, Mode};
use steno_leds::engine::{Layer, Usb, bit};

fn idx(id: &str) -> usize {
    key_index(id).unwrap()
}

#[test]
fn the_chain_table_is_a_permutation_and_has_the_inverse() {
    assert_eq!(NUM_KEYS, NUM_LEDS);
    let mut seen = [false; NUM_LEDS];
    for k in 0..NUM_KEYS {
        let l = led_of(k);
        assert!(l < NUM_LEDS && !seen[l], "key {} LED {l}", KEY_IDS[k]);
        seen[l] = true;
        assert_eq!(key_of(l), k);
        assert_eq!(KEY_OF_LED[l] as usize, k);
    }
    println!("LED chain from: {LED_CHAIN_SOURCE}");
}

#[test]
fn per_key_values_land_on_the_keys_led() {
    let mut keys = [0u16; NUM_KEYS];
    keys[idx("R4C5")] = 321;
    let mut out = [0u16; NUM_LEDS];
    depth_by_led(&keys, &mut out);
    assert_eq!(out[led_of(idx("R4C5"))], 321);
    assert_eq!(out.iter().filter(|&&d| d != 0).count(), 1);
    let mut peak = [0u16; NUM_LEDS];
    peak_by_led(&keys, &mut peak);
    keys[idx("R4C5")] = 100;
    peak_by_led(&keys, &mut peak);
    assert_eq!(peak[led_of(idx("R4C5"))], 321, "peak holds");
    let m = mask_by_led(|k| k == idx("T2"));
    assert_eq!(m, bit(led_of(idx("T2"))));
}

#[test]
fn roles_follow_the_layers() {
    let set = KeymapSet::defaults();
    let typing = &set.slots[1];
    let base = roles(typing, &[LAYER_BASE]);
    assert_eq!(base.layer, Layer::Base);
    assert_eq!(base.layer_keys, 0);
    // the bottom row's plain Shift / Ctrl / Super / Alt keys are modifiers on the base layer
    for id in ["R5C1", "R6C1", "R6C2", "R6C10"] {
        assert!(base.mod_keys & bit(led_of(idx(id))) != 0, "{id}");
    }
    // a letter and a home-row mod-tap are not (a mod-tap is mostly a letter)
    assert_eq!(base.mod_keys & bit(led_of(idx("R3C4"))), 0);
    assert_eq!(base.mod_keys & bit(led_of(idx("R4C5"))), 0, "mod-tap F");

    let fnl = roles(typing, &[LAYER_BASE, LAYER_FN]);
    assert_eq!(fnl.layer, Layer::Fn);
    // Fn does something on the F row (media), the arrows and the LED keys; not on the plain space bar
    for id in ["R1C2", "R4C7", "R3C8", "R3C9", "R4C12", "R2C1"] {
        assert!(fnl.layer_keys & bit(led_of(idx(id))) != 0, "{id}");
    }
    assert_eq!(fnl.layer_keys & bit(led_of(idx("T1"))), 0);
    // A S D F are plain modifiers while Fn is held
    for id in ["R4C2", "R4C3", "R4C4", "R4C5"] {
        assert!(fnl.mod_keys & bit(led_of(idx(id))) != 0, "{id}");
    }

    assert_eq!(roles(typing, &[LAYER_BASE, LAYER_NAV]).layer, Layer::Nav);
    assert_eq!(roles(typing, &[LAYER_BASE, LAYER_CMD]).layer, Layer::Cmd);
    assert_eq!(
        roles(typing, &[LAYER_BASE, LAYER_MOUSE]).layer,
        Layer::Mouse
    );
    let nav = roles(typing, &[LAYER_BASE, LAYER_NAV]);
    assert!(
        nav.layer_keys & bit(led_of(idx("R4C7"))) != 0,
        "arrows on nav"
    );
}

#[test]
fn led_keys_change_the_settings() {
    let mut s = LedService::new(LedConfig::DEFAULT);
    let b0 = s.cfg.brightness;
    s.on_key(led::BRIGHTNESS_UP);
    assert_eq!(s.cfg.brightness, b0 + LedConfig::BRIGHTNESS_STEP);
    s.on_key(led::BRIGHTNESS_DOWN);
    s.on_key(led::BRIGHTNESS_DOWN);
    assert!(s.cfg.brightness < b0);
    s.on_key(led::NEXT_MODE);
    assert_eq!(s.cfg.mode, Mode::Breathe);
    s.on_key(led::TOGGLE);
    assert!(!s.cfg.enabled);
    s.on_key(led::TOGGLE);
    assert!(s.cfg.enabled);
    s.on_key(200);
    assert!(s.status().flags & flag::UNSAVED != 0);
}

#[test]
fn requests_set_get_save_defaults_and_test() {
    let mut s = LedService::new(LedConfig::DEFAULT);
    let mut cfg = LedConfig::DEFAULT;
    cfg.brightness = 10;
    let Reply::Status(st) = s.handle(
        Request::Set {
            mask: field::BRIGHTNESS,
            cfg,
            colors: 0,
        },
        0,
    ) else {
        panic!()
    };
    assert_eq!(st.cfg.brightness, 10);
    assert!(st.flags & flag::UNSAVED != 0);
    let Reply::Save(c) = s.handle(Request::Save, 0) else {
        panic!()
    };
    assert_eq!(c.brightness, 10);
    s.saved(c);
    let Reply::Status(st) = s.handle(Request::Get, 0) else {
        panic!()
    };
    assert_eq!(st.flags & flag::UNSAVED, 0);
    let Reply::Status(st) = s.handle(Request::Defaults, 0) else {
        panic!()
    };
    assert_eq!(st.cfg, LedConfig::DEFAULT);
    assert!(
        st.flags & flag::UNSAVED != 0,
        "defaults are RAM only until saved"
    );
    assert_eq!(s.handle(Request::Test(0), 5), Reply::Ack(Status::Ok, 0));
    assert!(s.status().flags & flag::TESTING != 0);
    assert_eq!(
        s.handle(Request::Test(TEST_STOP), 6),
        Reply::Ack(Status::Ok, 0)
    );
    assert_eq!(s.status().flags & flag::TESTING, 0);
    assert_eq!(
        s.handle(Request::Test(9), 6),
        Reply::Ack(Status::BadArgument, 1)
    );
}

fn frame(s: &mut LedService, now: u32) -> (steno_leds::engine::Plan, Frame) {
    let plan = s.begin(now);
    let mut f = Frame::BLACK;
    for i in 0..4 {
        s.render(i * 19, (i + 1) * 19, &mut f);
    }
    s.finish(&mut f);
    (plan, f)
}

#[test]
fn a_tap_shorter_than_a_frame_still_lights_the_key() {
    let mut s = LedService::new(LedConfig::DEFAULT);
    s.kb.usb = Usb::Configured;
    s.kb.slot = 1;
    let mut now = 1000;
    let mut last = Frame::BLACK;
    for _ in 0..60 {
        now += 16;
        last = frame(&mut s, now).1;
    }
    let k = idx("R3C4");
    let l = led_of(k);
    let rest = last.0[l];
    // the key goes down and up between two frames: the samples (every 4 ms) catch it
    let mut depth = [0u16; NUM_KEYS];
    depth[k] = 900;
    s.sample(&depth);
    depth[k] = 0;
    s.sample(&depth);
    now += 16;
    let f = frame(&mut s, now).1;
    let lum = |c: steno_leds::color::Rgb| u32::from(c.r) + u32::from(c.g) + u32::from(c.b);
    assert!(lum(f.0[l]) > lum(rest) * 2, "{:?} vs {:?}", f.0[l], rest);
    assert_eq!(f.0[(l + 1) % NUM_LEDS], last.0[(l + 1) % NUM_LEDS]);
    // the peak is consumed: it fades from there
    now += 16;
    let g = frame(&mut s, now).1;
    assert!(lum(g.0[l]) < lum(f.0[l]));
}

#[test]
fn the_cap_and_power_rules_hold_through_the_service() {
    let mut s = LedService::new(LedConfig::DEFAULT);
    s.cfg.brightness = 255;
    s.cfg.mode = Mode::Solid;
    s.kb.usb = Usb::Unconfigured;
    let (p, f) = frame(&mut s, 100);
    assert!(!p.power && f.all_black(), "off until USB is configured");
    s.kb.usb = Usb::Configured;
    let mut now = 100;
    for _ in 0..100 {
        now += 16;
        let (_, f) = frame(&mut s, now);
        assert!(steno_leds::power::frame_ma(&f) <= 250);
    }
    let st = s.status();
    assert!(st.flags & flag::POWERED != 0 && st.flags & flag::SENDING != 0);
    assert!(st.flags & flag::USB_CONFIGURED != 0);
    assert!(st.ma <= 250 && st.ma > 40);
}
