//! The LED service: the chain table, roles from the layers, key actions, requests, a tap shorter than a frame.

#![allow(
    clippy::many_single_char_names,
    clippy::missing_const_for_fn,
    clippy::too_many_lines
)]
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::needless_range_loop
)]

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
use steno_leds::engine::{CAL_PERIOD_MS, CalState, Layer, Usb, bit};

fn idx(id: &str) -> usize {
    key_index(id).unwrap()
}

/// LED of a key that must have one.
fn led(id: &str) -> usize {
    led_of(idx(id)).unwrap_or_else(|| panic!("{id} has no LED"))
}

#[test]
fn the_chain_table_is_a_partial_permutation_and_has_the_inverse() {
    const { assert!(LED_COUNT <= NUM_LEDS && LED_COUNT <= NUM_KEYS) };
    let mut seen = [false; NUM_LEDS];
    let mut with_led = 0;
    for k in 0..NUM_KEYS {
        let Some(l) = led_of(k) else { continue };
        with_led += 1;
        assert!(l < LED_COUNT && !seen[l], "key {} LED {l}", KEY_IDS[k]);
        seen[l] = true;
        assert_eq!(key_of(l), Some(k));
        assert_eq!(KEY_OF_LED[l] as usize, k);
    }
    assert_eq!(with_led, LED_COUNT, "every LED has a key");
    for l in (0..NUM_LEDS).skip(LED_COUNT) {
        assert_eq!(key_of(l), None);
        assert_eq!(KEY_OF_LED[l], NO_LED);
    }
    println!("LED chain: {LED_CHAIN_SOURCE}, {LED_COUNT} LEDs");
}

/// `LED_POS` is the chain file's `x`, `y` (tenths of a mm), chain order; every LED has its own place on the board.
#[test]
fn led_positions_are_the_chain_files() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../pcb/led-chain.json"
    ))
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    for e in v.as_array().unwrap() {
        let i = e["index"].as_u64().unwrap() as usize;
        let tenths = |k: &str| (e[k].as_f64().unwrap() * 10.0).round() as u16;
        assert_eq!(
            (LED_POS[i].x, LED_POS[i].y),
            (tenths("x"), tenths("y")),
            "{e}"
        );
    }
    // R1C1 (LED1) is the top-left key, half a pitch in from the key area's corner
    assert_eq!((LED_POS[led("R1C1")].x, LED_POS[led("R1C1")].y), (96, 96));
    for a in 0..LED_COUNT {
        assert!(LED_POS[a].x < 2600 && LED_POS[a].y < 1300, "{a}");
        for b in 0..a {
            assert_ne!(LED_POS[a], LED_POS[b], "LEDs {a} and {b}");
        }
    }
    for p in LED_POS.iter().skip(LED_COUNT) {
        assert_eq!((p.x, p.y), (0, 0));
    }
}

/// The committed chain file (`pcb/led-chain.json`) is the table: every entry, and no LED for any key it leaves out.
#[test]
fn the_committed_chain_file_is_the_table() {
    assert_eq!(LED_CHAIN_SOURCE, "pcb/led-chain.json");
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../pcb/led-chain.json"
    ))
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let list = v.as_array().unwrap();
    assert_eq!(list.len(), LED_COUNT);
    let mut listed = std::collections::HashSet::new();
    for e in list {
        let key = e["key"].as_str().unwrap();
        listed.insert(key.to_string());
        assert_eq!(
            led_of(idx(key)),
            Some(e["index"].as_u64().unwrap() as usize),
            "{key}"
        );
    }
    for k in 0..NUM_KEYS {
        if !listed.contains(KEY_IDS[k]) {
            assert_eq!(led_of(k), None, "{} is not in the file", KEY_IDS[k]);
        }
    }
    // the keys the LED effects name must have one
    assert!(
        led_of(CAPS_KEY).is_some(),
        "the Caps indicator needs the Caps key's LED"
    );
    // Caps Lock is Fn+Esc now: the indicator is on Esc, not on the top-left key
    assert_eq!(CAPS_KEY, idx("R4C1"));
    // the game mode indicator is the game mode key, top-left (Fn + R1C1)
    assert_eq!(GAME_KEY, idx("R1C1"));
    assert!(
        led_of(GAME_KEY).is_some(),
        "the game mode indicator needs R1C1's LED"
    );
    // the calibration-needed indicator is T3 (LED1)
    assert_eq!(CAL_KEY, idx("T3"));
    assert!(
        led_of(CAL_KEY).is_some(),
        "the calibration indicator needs T3's LED"
    );
}

#[test]
fn per_key_values_land_on_the_keys_led() {
    let mut keys = [0u16; NUM_KEYS];
    keys[idx("R4C5")] = 321;
    let dark = (0..NUM_KEYS).find(|&k| led_of(k).is_none()); // none on the 76-LED board
    if let Some(k) = dark {
        keys[k] = 999; // no LED: goes nowhere
    }
    let mut out = [0u16; NUM_LEDS];
    depth_by_led(&keys, &mut out);
    assert_eq!(out[led("R4C5")], 321);
    assert_eq!(out.iter().filter(|&&d| d != 0).count(), 1);
    let mut peak = [0u16; NUM_LEDS];
    peak_by_led(&keys, &mut peak);
    keys[idx("R4C5")] = 100;
    peak_by_led(&keys, &mut peak);
    assert_eq!(peak[led("R4C5")], 321, "peak holds");
    assert_eq!(peak.iter().filter(|&&d| d != 0).count(), 1);
    let m = mask_by_led(|k| k == idx("T1"));
    assert_eq!(m, bit(led("T1")));
    if let Some(d) = dark {
        assert_eq!(mask_by_led(|k| k == d), 0);
    }
}

#[test]
fn roles_follow_the_layers() {
    let set = KeymapSet::defaults();
    let typing = &set.slots[1];
    let base = roles(typing, &[LAYER_BASE]);
    assert_eq!(base.layer, Layer::Base);
    assert_eq!(base.layer_keys, 0);
    // the bottom row's plain Shift / Ctrl / Super / Alt keys are modifiers on the base layer
    for id in ["R5C1", "R6C1", "R6C2", "R6C12"] {
        assert!(base.mod_keys & bit(led(id)) != 0, "{id}");
    }
    // a letter and a home-row mod-tap are not (a mod-tap is mostly a letter)
    assert_eq!(base.mod_keys & bit(led("R3C4")), 0);
    assert_eq!(base.mod_keys & bit(led("R4C5")), 0, "mod-tap F");

    let fnl = roles(typing, &[LAYER_BASE, LAYER_FN]);
    assert_eq!(fnl.layer, Layer::Fn);
    // Fn does something on the F row (media), the arrows and the LED keys; not on the plain space bar
    for id in ["R1C2", "R4C7", "R3C8", "R3C9", "R4C12", "R2C1"] {
        assert!(fnl.layer_keys & bit(led(id)) != 0, "{id}");
    }
    // Fn + Space is the raw profile's gesture, which no keymap says: it lights as the raw key
    assert!(fnl.layer_keys & bit(led("T1")) != 0);
    assert_eq!(fnl.layer_keys & bit(led("T2")), 0, "Enter is plain");
    // the special keys of the Fn layer each have a hint of their own
    assert_eq!(fnl.hints.caps, bit(led("R4C1")), "Fn+Esc is Caps Lock");
    assert_eq!(fnl.hints.f12, bit(led("R1C13")), "Fn+top-right is F12");
    assert_eq!(
        fnl.hints.game,
        bit(led("R1C1")),
        "Fn+top-left is the game mode"
    );
    assert_eq!(fnl.hints.wasd, bit(led("R4C6")), "Fn+G toggles analog WASD");
    for id in ["R1C3", "R1C4", "R1C8", "R1C9", "R3C8", "R3C9"] {
        assert!(fnl.hints.knob & bit(led(id)) != 0, "{id} is a knob key");
    }
    assert_eq!(fnl.hints.knob & bit(led("R4C7")), 0, "an arrow is not");
    assert_eq!(fnl.hints.profile[3], bit(led("T1")), "the raw gesture key");
    assert_eq!(fnl.hints.profile[2], 0);
    assert_eq!(
        base.hints,
        steno_leds::engine::Hints::default(),
        "no hints off a layer"
    );
    // A S D F are plain modifiers while Fn is held
    for id in ["R4C2", "R4C3", "R4C4", "R4C5"] {
        assert!(fnl.mod_keys & bit(led(id)) != 0, "{id}");
    }

    assert_eq!(roles(typing, &[LAYER_BASE, LAYER_NAV]).layer, Layer::Nav);
    assert_eq!(roles(typing, &[LAYER_BASE, LAYER_CMD]).layer, Layer::Cmd);
    assert_eq!(
        roles(typing, &[LAYER_BASE, LAYER_MOUSE]).layer,
        Layer::Mouse
    );
    let nav = roles(typing, &[LAYER_BASE, LAYER_NAV]);
    assert!(nav.layer_keys & bit(led("R4C7")) != 0, "arrows on nav");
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

/// The LED brightness knob held deep sends step after step: from the bottom, a thousand steps up end at the top of the range,
/// and every frame on the way stays under the cap; a stored page or a host asking for more gets the top.
#[test]
fn the_brightness_knob_held_past_the_top_stays_in_range() {
    let mut s = LedService::new(LedConfig::DEFAULT);
    s.kb.usb = Usb::Configured;
    s.cfg.mode = Mode::Solid;
    s.cfg.brightness = LedConfig::MIN_BRIGHTNESS;
    let mut now = 100;
    for _ in 0..1000 {
        s.on_key(led::BRIGHTNESS_UP);
        assert!(s.cfg.brightness <= LedConfig::MAX_BRIGHTNESS);
        now += 16;
        let (_, f) = frame(&mut s, now);
        assert!(steno_leds::power::frame_ma(&f) <= steno_leds::power::MAX_TOTAL_MA);
    }
    assert_eq!(s.cfg.brightness, LedConfig::MAX_BRIGHTNESS);
    assert!(u32::from(s.status().ma) <= steno_leds::power::MAX_TOTAL_MA);
    for _ in 0..1000 {
        s.on_key(led::BRIGHTNESS_DOWN);
    }
    assert_eq!(s.cfg.brightness, LedConfig::MIN_BRIGHTNESS);
    // the knob's fine steps, many at once (the LED task takes what the scan task added since its last tick)
    for _ in 0..100 {
        s.nudge(3);
        assert!(s.cfg.brightness <= LedConfig::MAX_BRIGHTNESS);
    }
    assert_eq!(s.cfg.brightness, LedConfig::MAX_BRIGHTNESS);
    s.nudge(-1);
    assert_eq!(
        s.cfg.brightness,
        LedConfig::MAX_BRIGHTNESS - LedConfig::KNOB_STEP
    );
    s.nudge(-1000);
    assert_eq!(s.cfg.brightness, LedConfig::MIN_BRIGHTNESS);
    // a page from older firmware
    let mut old = LedConfig::DEFAULT;
    old.brightness = 255;
    old.cap_ma = 250;
    let s = LedService::from_page(&old.to_page());
    assert_eq!(s.cfg.brightness, LedConfig::MAX_BRIGHTNESS);
    assert_eq!(u32::from(s.cfg.cap_ma), steno_leds::power::MAX_TOTAL_MA);
    assert_eq!(
        s.status().flags & flag::UNSAVED,
        0,
        "clamped is what counts as saved"
    );
    // a constructed config that skipped the page
    let s = LedService::new(old);
    assert!(s.cfg.valid());
    // a host's Set
    let mut s = LedService::new(LedConfig::DEFAULT);
    let mut want = LedConfig::DEFAULT;
    want.brightness = 255;
    let _ = s.handle(
        Request::Set {
            mask: field::BRIGHTNESS,
            cfg: want,
            colors: 0,
        },
        0,
    );
    assert_eq!(s.cfg.brightness, LedConfig::MAX_BRIGHTNESS);
}

#[test]
fn requests_set_get_save_defaults_and_test() {
    let mut s = LedService::new(LedConfig::DEFAULT);
    let mut cfg = LedConfig::DEFAULT;
    cfg.brightness = 40;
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
    assert_eq!(st.cfg.brightness, 40);
    assert!(st.flags & flag::UNSAVED != 0);
    let Reply::Save(c) = s.handle(Request::Save, 0) else {
        panic!()
    };
    assert_eq!(c.brightness, 40);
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
    // low enough that the press does not put the frame over the cap (the neighbour is compared)
    s.cfg.brightness = 60;
    let mut now = 1000;
    let mut last = Frame::BLACK;
    for _ in 0..60 {
        now += 16;
        last = frame(&mut s, now).1;
    }
    let k = idx("R3C4");
    let l = led_of(k).unwrap();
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
fn calibration_needed_shows_on_t3_only_through_the_service() {
    let mut ok = LedService::new(LedConfig::DEFAULT);
    let mut s = LedService::new(LedConfig::DEFAULT);
    ok.kb.usb = Usb::Configured;
    s.kb.usb = Usb::Configured;
    s.kb.cal = CalState::Needed;
    let t3 = led("T3");
    let mut differs = false;
    let mut now = 1000;
    for _ in 0..(2 * CAL_PERIOD_MS / 16) {
        now += 16;
        let a = frame(&mut ok, now).1;
        let f = frame(&mut s, now).1;
        for l in 0..NUM_LEDS {
            if l != t3 {
                assert_eq!(f.0[l], a.0[l], "LED {l} shows the normal mode");
            }
        }
        differs |= f.0[t3] != a.0[t3];
    }
    assert!(differs, "T3 blinks, then pulses");
    // the state is still reported: the status tool reads the calibration page, not the LEDs
    s.kb.cal = CalState::Ok;
    for _ in 0..(CAL_PERIOD_MS / 16) {
        now += 16;
        assert_eq!(
            frame(&mut s, now).1,
            frame(&mut ok, now).1,
            "a page: nothing shows"
        );
    }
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
        assert!(steno_leds::power::frame_ma(&f) <= steno_leds::power::MAX_TOTAL_MA);
    }
    let st = s.status();
    assert!(st.flags & flag::POWERED != 0 && st.flags & flag::SENDING != 0);
    assert!(st.flags & flag::USB_CONFIGURED != 0);
    assert!(u32::from(st.ma) <= steno_leds::power::MAX_TOTAL_MA && st.ma > 40);
}

#[test]
fn the_depth_view_is_a_runtime_toggle_that_leaves_the_settings_alone() {
    let mut s = LedService::new(LedConfig::DEFAULT);
    s.kb.usb = Usb::Configured;
    s.kb.has_depth = !0;
    assert!(!s.depth_view, "off at power-up");
    let cfg0 = s.cfg;
    s.on_key(led::DEPTH_VIEW);
    assert!(s.depth_view);
    let st = s.status();
    assert!(st.flags & flag::DEPTH_VIEW != 0);
    assert_eq!(
        st.flags & flag::UNSAVED,
        0,
        "not a setting: nothing to save"
    );
    assert_eq!(s.cfg, cfg0);
    s.on_key(led::DEPTH_VIEW);
    assert!(!s.depth_view);
    assert_eq!(s.status().flags & flag::DEPTH_VIEW, 0);
    // the host command answers with the status
    let Reply::Status(st) = s.handle(Request::DepthView(true), 0) else {
        panic!()
    };
    assert!(st.flags & flag::DEPTH_VIEW != 0);
    // Defaults is about the settings: the view stays as it is
    let Reply::Status(st) = s.handle(Request::Defaults, 0) else {
        panic!()
    };
    assert!(st.flags & flag::DEPTH_VIEW != 0);
    // a Save carries no depth view (the stored page cannot hold one)
    assert_eq!(s.handle(Request::Save, 0), Reply::Save(LedConfig::DEFAULT));
    let Reply::Status(st) = s.handle(Request::DepthView(false), 0) else {
        panic!()
    };
    assert_eq!(st.flags & flag::DEPTH_VIEW, 0);
}

#[test]
fn the_depth_view_follows_the_sampled_depth_through_the_service() {
    let mut s = LedService::new(LedConfig::DEFAULT);
    s.kb.usb = Usb::Configured;
    let k = idx("R3C4");
    let l = led_of(k).unwrap();
    let nd = idx("R3C5");
    let lnd = led_of(nd).unwrap();
    s.kb.has_depth = !bit(lnd);
    s.on_key(led::DEPTH_VIEW);
    let mut now = 1000;
    let mut f = Frame::BLACK;
    let mut depth = [0u16; NUM_KEYS];
    depth[k] = 1000;
    depth[nd] = 1000;
    for _ in 0..60 {
        now += 16;
        s.sample(&depth);
        f = frame(&mut s, now).1;
    }
    assert!(
        f.0[l].g > 0 && f.0[l].r == 0,
        "full travel green: {:?}",
        f.0[l]
    );
    assert!(
        f.0[lnd].b > 0 && f.0[lnd].r == 0 && f.0[lnd].g == 0,
        "no data: {:?}",
        f.0[lnd]
    );
    let other = led("R4C4");
    assert!(
        f.0[other].r > 0 && f.0[other].g == 0,
        "rest red: {:?}",
        f.0[other]
    );
    assert!(f.0[..LED_COUNT].iter().all(|c| !c.is_black()));
    // off again: the profile colour (typing blue, reactive) and the key's glow, no depth colours
    s.on_key(led::DEPTH_VIEW);
    now += 16;
    s.sample(&depth);
    let g = frame(&mut s, now).1;
    assert!(g.0[other].b > g.0[other].r, "{:?}", g.0[other]);
}

/// The firmware's path (`render16` and `load_slice` in slices, `cap16`, `scale16_slice`, `done`) gives the
/// frame, the burst and the cap of the one-call path (`finish16`): the slices' counts add up to the frame's. In
/// the firmware's 19 slices of 4 LEDs, in the four of 19 it had before, and in slices that do not divide the chain.
#[test]
fn the_sliced_cap_matches_the_one_call_cap_burst_included() {
    use steno_leds::color::Frame16;
    use steno_leds::power::{BURST_NC, Load};
    for (slices, (brightness, mode, pressed)) in [19usize, 4, 7, 76].into_iter().flat_map(|n| {
        [
            (192u8, Mode::Solid, 0u128),
            (192, Mode::Reactive, !0u128),
            (100, Mode::Reactive, 0xFF00),
            (24, Mode::Breathe, 0),
        ]
        .map(|c| (n, c))
    }) {
        let mut cfg = LedConfig::DEFAULT;
        cfg.brightness = brightness;
        cfg.mode = mode;
        let mut a = LedService::new(cfg);
        a.kb.usb = Usb::Configured;
        let mut depth = [0u16; NUM_KEYS];
        for k in 0..NUM_KEYS {
            if let Some(l) = led_of(k)
                && pressed & (1u128 << l) != 0
            {
                depth[k] = 900;
            }
        }
        let mut b = a.clone();
        for now in (1000..3000).step_by(16) {
            a.sample(&depth);
            b.sample(&depth);
            a.begin(now);
            b.begin(now);
            let mut one = Frame16::BLACK;
            a.render16(0, LED_COUNT, &mut one);
            let ma_one = a.finish16(&mut one);
            let size = LED_COUNT.div_ceil(slices);
            // as the LED task cuts them: the last slice ends with the chain
            let slice = |i: usize| ((i * size).min(LED_COUNT), ((i + 1) * size).min(LED_COUNT));
            let mut sliced = Frame16::BLACK;
            let (mut load, mut base) = (Load::default(), Load::default());
            for i in 0..slices {
                let (first, last) = slice(i);
                b.render16(first, last, &mut sliced);
                let (l, u) = b.load_slice(&sliced, first, last);
                (load, base) = (load.add(l), base.add(u));
            }
            let k = b.cap16(load, base);
            let mut after = Load::default();
            for i in 0..slices {
                let (first, last) = slice(i);
                after = after.add(b.scale16_slice(&mut sliced, first, last, k));
            }
            let k = b.burst16();
            if k < steno_leds::power::FULL {
                after = Load::default();
                for i in 0..slices {
                    let (first, last) = slice(i);
                    after = after.add(b.burst_slice(&mut sliced, first, last, k));
                }
            }
            let ma_sliced = b.done(after.peak_ua());
            assert_eq!(
                sliced, one,
                "{slices} slices, {brightness} {mode:?} at {now}"
            );
            assert_eq!(ma_sliced, ma_one);
            assert_eq!(b.engine.last_burst_nc, a.engine.last_burst_nc);
            assert_eq!(b.engine.last_limit, a.engine.last_limit);
            assert!(a.engine.last_burst_nc <= BURST_NC);
        }
    }
}

/// `roles` as it was before it was built key by key: every mask its own pass over the keys.
fn roles_mask_by_mask(map: &steno_common::keymaps::Keymap, layers: &[u8]) -> Roles {
    use steno_common::hid::key as hk;
    use steno_common::keymap::Action;
    use steno_common::knob::codes;
    use steno_leds::engine::Hints;
    let top = layers.last().copied().unwrap_or(LAYER_BASE);
    let layer = Layer::from_u8(top);
    let is_mod = |a: Action| match a {
        Action::Key(u) => keyengine::is_modifier(u),
        Action::OneShot(_) => true,
        _ => false,
    };
    let own = |k: usize| {
        let a = resolve(map, layers, k);
        a != map.layers[LAYER_BASE as usize][k] && a != Action::Transparent && a != Action::NoOp
    };
    let mut layer_keys = if layer == Layer::Base {
        0
    } else {
        mask_by_led(own)
    };
    let mut hints = Hints::default();
    let mut led_keys = 0;
    if layer != Layer::Base {
        let of = |pick: &dyn Fn(Action) -> bool| {
            mask_by_led(|k| own(k) && pick(resolve(map, layers, k)))
        };
        hints.caps = of(&|a| a == Action::Key(hk::CAPS_LOCK));
        hints.f12 = of(&|a| a == Action::Key(hk::F12));
        hints.game = of(&|a| a == Action::GameMode);
        hints.wasd = of(&|a| a == Action::ToggleWasd);
        hints.knob = of(&|a| matches!(a, Action::Knob(_)));
        led_keys = of(&|a| {
            matches!(
                a,
                Action::Led(_) | Action::Knob(codes::LED_UP | codes::LED_DOWN)
            )
        });
        for (n, m) in hints.profile.iter_mut().enumerate() {
            *m = of(&|a| matches!(a, Action::Profile(s, _) if s as usize == n));
        }
    }
    if layer == Layer::Fn
        && let Some(l) = led_of(RAW_GESTURE_KEY)
    {
        layer_keys |= bit(l);
        hints.profile[steno_common::profile::RAW_SLOT] |= bit(l);
    }
    let mod_keys = mask_by_led(|k| is_mod(resolve(map, layers, k)));
    Roles {
        layer,
        layer_keys,
        hints,
        mod_keys,
        led_keys,
    }
}

#[test]
fn roles_built_key_by_key_are_the_roles_built_mask_by_mask() {
    use steno_common::keymap::Action;
    let set = KeymapSet::defaults();
    let all = [LAYER_BASE, LAYER_FN, LAYER_NAV, LAYER_CMD, LAYER_MOUSE];
    // every stack of up to three layers over the base (and without it), in every order
    let mut stacks: Vec<Vec<u8>> = vec![vec![]];
    for &a in &all {
        stacks.push(vec![a]);
        for &b in &all {
            stacks.push(vec![a, b]);
            for &c in &all {
                stacks.push(vec![a, b, c]);
            }
        }
    }
    // the stored keymaps, and each with actions of every hinted kind scattered over its layers
    let mut maps: Vec<steno_common::keymaps::Keymap> = set.slots.to_vec();
    let mut x = 0x2545_F491u32;
    let mut rnd = move |n: u32| {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x % n
    };
    for slot in 0..set.slots.len() {
        for _ in 0..6 {
            let mut m = set.slots[slot];
            for _ in 0..120 {
                let (l, k) = (
                    rnd(m.layers.len() as u32) as usize,
                    rnd(NUM_KEYS as u32) as usize,
                );
                m.layers[l][k] = match rnd(13) {
                    0 => Action::Transparent,
                    1 => Action::NoOp,
                    2 => Action::Key(steno_common::hid::key::CAPS_LOCK),
                    3 => Action::Key(steno_common::hid::key::F12),
                    4 => Action::GameMode,
                    5 => Action::Knob(steno_common::knob::codes::LED_UP),
                    6 => Action::Knob(rnd(8) as u8),
                    7 => Action::Led(rnd(5) as u8),
                    8 => Action::Profile(rnd(6) as u8, rnd(3) as u8),
                    9 => Action::OneShot(0xE1),
                    10 => Action::Key(0xE0 + rnd(8) as u8),
                    11 => Action::ToggleWasd,
                    _ => Action::Key(4 + rnd(20) as u8),
                };
            }
            maps.push(m);
        }
    }
    let mut compared = 0;
    for map in &maps {
        for layers in &stacks {
            let want = roles_mask_by_mask(map, layers);
            assert_eq!(roles(map, layers), want, "layers {layers:?}");
            // in the LED task's slices, and in ragged ones
            for step in [1usize, 5, 19, 40, NUM_KEYS, 200] {
                let mut b = RolesBuild::new(layers);
                let mut steps = 0;
                while !b.step(map, layers, step) {
                    steps += 1;
                    assert!(steps <= NUM_KEYS, "the build ends");
                }
                assert_eq!(b.roles(), want, "layers {layers:?} in steps of {step}");
                compared += 1;
            }
        }
    }
    assert!(compared > 20_000, "{compared} builds compared");
}

/// The service's `kb.game` (the app sets it from `ProfileService::game_mode`) lights R1C1 pink, and only R1C1; the
/// Fn layer's game key says on or off.
#[test]
fn game_mode_lights_r1c1_through_the_service() {
    let mk = |game| {
        let mut s = LedService::new(LedConfig::DEFAULT);
        s.kb.usb = Usb::Configured;
        s.kb.slot = 1;
        s.kb.game = game;
        // low enough to stay under the cap, so the two compare key by key
        s.cfg.brightness = 60;
        s
    };
    let (mut on, mut off) = (mk(true), mk(false));
    let r1c1 = led("R1C1");
    let mut now = 1000;
    let (mut a, mut b) = (Frame::BLACK, Frame::BLACK);
    for _ in 0..80 {
        now += 16;
        a = frame(&mut on, now).1;
        b = frame(&mut off, now).1;
    }
    let pink = a.0[r1c1];
    assert!(pink.r > pink.b && pink.b > pink.g, "{pink:?}");
    assert_ne!(pink, b.0[r1c1]);
    for l in 0..NUM_LEDS {
        if l != r1c1 {
            assert_eq!(a.0[l], b.0[l], "LED {l}");
        }
    }
    // Fn held: the game key is in the Fn layer's roles, bright pink on, a grey off
    let map = KeymapSet::defaults().slots[1];
    let fn_roles = roles(&map, &[LAYER_BASE, LAYER_FN]);
    assert_ne!(
        fn_roles.hints.game & bit(r1c1),
        0,
        "Fn + R1C1 is the game mode key"
    );
    on.kb.roles = fn_roles;
    off.kb.roles = fn_roles;
    for _ in 0..80 {
        now += 16;
        a = frame(&mut on, now).1;
        b = frame(&mut off, now).1;
    }
    let (p, w) = (a.0[r1c1], b.0[r1c1]);
    assert!(p.r > p.b && p.b > p.g, "on {p:?}");
    assert!(w.r == w.g && w.g == w.b && w.r > 0, "off {w:?}");
}

/// The service's `kb.wasd` and `kb.wasd_keys` (the app sets them from the active slot's extras) light the four WASD
/// keys gold, and only them; the Fn layer's G says on or off.
#[test]
fn analog_wasd_lights_its_four_keys_through_the_service() {
    use steno_common::extras::DEFAULT_WASD_KEYS;
    let keys = wasd_mask(&DEFAULT_WASD_KEYS);
    assert_eq!(keys.count_ones(), 4, "the default W A S D all have LEDs");
    for id in ["R3C3", "R4C2", "R4C3", "R4C4"] {
        assert_ne!(keys & bit(led(id)), 0, "{id}");
    }
    // a key index out of range (never valid, but never a panic either) lights nothing
    let lit = [0usize, 1, 2]
        .iter()
        .filter(|&&k| led_of(k).is_some())
        .count();
    assert_eq!(wasd_mask(&[0, 1, 2, 255]).count_ones() as usize, lit);
    let mk = |on| {
        let mut s = LedService::new(LedConfig::DEFAULT);
        s.kb.usb = Usb::Configured;
        s.kb.slot = 0;
        s.kb.wasd = on;
        s.kb.wasd_keys = keys;
        s.cfg.brightness = 60;
        s
    };
    let (mut on, mut off) = (mk(true), mk(false));
    let mut now = 1000;
    let (mut a, mut b) = (Frame::BLACK, Frame::BLACK);
    for _ in 0..80 {
        now += 16;
        a = frame(&mut on, now).1;
        b = frame(&mut off, now).1;
    }
    let gold = |c: steno_leds::color::Rgb| {
        c.b == 0 && c.g > 0 && c.r > c.g && u32::from(c.g) * 10 > u32::from(c.r) * 4
    };
    for l in 0..NUM_LEDS {
        if keys & bit(l) != 0 {
            assert!(gold(a.0[l]), "LED {l} {:?}", a.0[l]);
            assert!(!gold(b.0[l]), "off: the gaming red {:?}", b.0[l]);
        } else {
            assert_eq!(a.0[l], b.0[l], "LED {l}");
        }
    }
    // Fn held: G is in the Fn layer's roles, bright gold on, a grey off
    let map = KeymapSet::defaults().slots[0];
    let fn_roles = roles(&map, &[LAYER_BASE, LAYER_FN]);
    let g = led("R4C6");
    assert_ne!(fn_roles.hints.wasd & bit(g), 0, "Fn + G is the WASD toggle");
    on.kb.roles = fn_roles;
    off.kb.roles = fn_roles;
    for _ in 0..80 {
        now += 16;
        a = frame(&mut on, now).1;
        b = frame(&mut off, now).1;
    }
    let (y, w) = (a.0[g], b.0[g]);
    assert!(gold(y), "on {y:?}");
    assert!(w.r == w.g && w.g == w.b && w.r > 0, "off {w:?}");
}

/// Only the gaming profile's WASD mode runs, so the app gives the service the gaming slot's in every profile: in
/// typing and steno it colours no key until Fn is held, and then (the slot's own Fn layer, from its default keymap)
/// G and W A S D preview it: gold for analog, A and D purple for Rocket League.
#[test]
fn outside_gaming_the_wasd_mode_shows_only_on_the_fn_layer() {
    use steno_common::extras::{DEFAULT_WASD_KEYS, WasdMap};
    let gold = |c: steno_leds::color::Rgb| {
        c.b == 0 && c.g > 0 && c.r > c.g && u32::from(c.g) * 10 > u32::from(c.r) * 4
    };
    let purple = |c: steno_leds::color::Rgb| c.g == 0 && c.b > c.r && c.r > 0;
    let g = led("R4C6");
    for slot in [1u8, 2] {
        for rocket in [false, true] {
            let map = if rocket {
                WasdMap::ROCKET
            } else {
                WasdMap::STICK
            };
            let keys = wasd_pad_mask(&DEFAULT_WASD_KEYS, map);
            let mk = |on: bool| {
                let mut s = LedService::new(LedConfig::DEFAULT);
                s.kb.usb = Usb::Configured;
                s.kb.slot = slot;
                s.kb.wasd = on;
                s.kb.wasd_keys = keys;
                s.kb.wasd_rocket = on && rocket;
                s.cfg.brightness = 60;
                s
            };
            let (mut on, mut off) = (mk(true), mk(false));
            let mut now = 1000;
            let (mut a, mut b) = (Frame::BLACK, Frame::BLACK);
            for _ in 0..80 {
                now += 16;
                a = frame(&mut on, now).1;
                b = frame(&mut off, now).1;
            }
            assert_eq!(a, b, "slot {slot} rocket {rocket}: nothing without Fn");
            let km = KeymapSet::defaults().slots[slot as usize];
            let fn_roles = roles(&km, &[LAYER_BASE, LAYER_FN]);
            assert_ne!(
                fn_roles.hints.wasd & bit(g),
                0,
                "slot {slot}: Fn + G is the WASD toggle"
            );
            on.kb.roles = fn_roles;
            off.kb.roles = fn_roles;
            for _ in 0..80 {
                now += 16;
                a = frame(&mut on, now).1;
                b = frame(&mut off, now).1;
            }
            let lit = if rocket { purple } else { gold };
            assert!(lit(a.0[g]), "slot {slot} rocket {rocket}: G {:?}", a.0[g]);
            for l in 0..NUM_LEDS {
                if keys & bit(l) != 0 {
                    assert!(
                        lit(a.0[l]),
                        "slot {slot} rocket {rocket}: LED {l} {:?}",
                        a.0[l]
                    );
                    assert!(!lit(b.0[l]), "slot {slot}: off, LED {l}");
                }
            }
        }
    }
}

/// Rocket League mode through the service, as the app sets it from the active slot's extras: `wasd_pad_mask` of the
/// rocket map is A and D only, they light purple, W and S stay as without the feature, and Fn's G is purple too.
#[test]
fn rocket_mode_lights_only_a_and_d_through_the_service() {
    use steno_common::extras::{DEFAULT_WASD_KEYS, WasdMap};
    let all = wasd_pad_mask(&DEFAULT_WASD_KEYS, WasdMap::STICK);
    assert_eq!(all, wasd_mask(&DEFAULT_WASD_KEYS), "stick: all four");
    assert_eq!(
        wasd_pad_mask(&DEFAULT_WASD_KEYS, WasdMap::RACING),
        all,
        "racing: all four"
    );
    let ad = wasd_pad_mask(&DEFAULT_WASD_KEYS, WasdMap::ROCKET);
    assert_eq!(ad, bit(led("R4C2")) | bit(led("R4C4")), "rocket: A and D");
    let mk = |wasd, rocket| {
        let mut s = LedService::new(LedConfig::DEFAULT);
        s.kb.usb = Usb::Configured;
        s.kb.slot = 0;
        s.kb.wasd = wasd;
        s.kb.wasd_keys = if rocket { ad } else { all };
        s.kb.wasd_rocket = rocket;
        s.cfg.brightness = 60;
        s
    };
    let (mut on, mut off) = (mk(true, true), mk(false, false));
    let mut now = 1000;
    let (mut a, mut b) = (Frame::BLACK, Frame::BLACK);
    for _ in 0..80 {
        now += 16;
        a = frame(&mut on, now).1;
        b = frame(&mut off, now).1;
    }
    let purple = |c: steno_leds::color::Rgb| c.g == 0 && c.b > c.r && c.r > 0;
    for l in 0..NUM_LEDS {
        if ad & bit(l) != 0 {
            assert!(purple(a.0[l]), "LED {l} {:?}", a.0[l]);
        } else {
            assert_eq!(
                a.0[l], b.0[l],
                "LED {l}: W, S and the rest as with WASD digital"
            );
        }
    }
    let map = KeymapSet::defaults().slots[0];
    let fn_roles = roles(&map, &[LAYER_BASE, LAYER_FN]);
    on.kb.roles = fn_roles;
    for _ in 0..80 {
        now += 16;
        a = frame(&mut on, now).1;
    }
    assert!(purple(a.0[led("R4C6")]), "Fn + G {:?}", a.0[led("R4C6")]);
}
