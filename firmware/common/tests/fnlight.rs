//! The rescue light: the Fn tap-tap-hold gesture (`fnlight`) and what the LED service does with it.

#![allow(clippy::missing_const_for_fn)]

use steno_common::fnlight::{FnLight, TAP_GAP_MS, TAP_MAX_MS, is_fn};
use steno_common::keymap::{Action, Keyboard, led};
use steno_common::keymaps::{KeymapSet, LAYER_BASE, LAYER_FN};
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::ledmap::{LED_COUNT, led_of};
use steno_common::ledsvc::{LedService, Reply, roles};
use steno_common::protocol_led::{Request, flag};
use steno_leds::color::{Frame, Frame16};
use steno_leds::config::{LedConfig, Mode};
use steno_leds::engine::{RESCUE_BRIGHTNESS, Usb, bit};
use steno_leds::power::idle_ma;

const FN: &str = "R6C11";
const SPACE: &str = "T1";

fn k(id: &str) -> usize {
    key_index(id).unwrap()
}

fn keys(ids: &[&str]) -> [bool; NUM_KEYS] {
    let mut d = [false; NUM_KEYS];
    for id in ids {
        d[k(id)] = true;
    }
    d
}

struct G {
    g: FnLight,
    now: u32,
}

impl G {
    fn new() -> Self {
        Self {
            g: FnLight::new(),
            now: 10_000,
        }
    }

    /// `ids` down from `after` ms after the last change.
    fn at(&mut self, after: u32, ids: &[&str]) -> bool {
        self.now = self.now.wrapping_add(after);
        self.g.scan(&keys(ids), |i| i == k(FN), self.now)
    }

    fn tap(&mut self) {
        assert!(!self.at(100, &[FN]));
        assert!(!self.at(100, &[]));
    }
}

#[test]
fn two_taps_and_a_hold_light_until_let_go() {
    let mut g = G::new();
    g.tap();
    g.tap();
    assert!(g.at(100, &[FN]), "lit at the press");
    assert!(g.at(5000, &[FN]));
    assert!(!g.at(10, &[]));
    // a long hold ends the run
    assert!(!g.at(100, &[FN]));
}

#[test]
fn a_fourth_and_later_press_lights_too() {
    let mut g = G::new();
    g.tap();
    g.tap();
    for n in 3..8 {
        assert!(g.at(100, &[FN]), "press {n}");
        assert!(!g.at(100, &[]));
    }
}

#[test]
fn the_times_are_limits() {
    for (held, gap, lit) in [
        (TAP_MAX_MS - 1, TAP_GAP_MS - 1, true),
        (TAP_MAX_MS, 100, false),
        (100, TAP_GAP_MS, false),
    ] {
        let mut g = G::new();
        for _ in 0..2 {
            g.at(gap, &[FN]);
            g.at(held, &[]);
        }
        assert_eq!(g.at(gap, &[FN]), lit, "held {held} gap {gap}");
    }
}

#[test]
fn a_plain_hold_and_one_tap_do_nothing() {
    let mut g = G::new();
    assert!(!g.at(100, &[FN]));
    assert!(!g.at(10_000, &[]));
    g.tap();
    assert!(!g.at(100, &[FN]));
}

#[test]
fn another_key_breaks_the_run() {
    // between taps, during a tap, held all along, and as a quick combo
    for case in 0..4 {
        let mut g = G::new();
        match case {
            0 => {
                g.tap();
                g.at(50, &["R4C2"]);
                g.at(50, &[]);
                g.tap();
            }
            1 => {
                g.tap();
                g.at(50, &[FN]);
                g.at(20, &[FN, "R4C7"]);
                g.at(20, &[FN]);
                g.at(20, &[]);
            }
            2 => {
                g.at(0, &["R5C1"]);
                for _ in 0..2 {
                    g.at(50, &["R5C1", FN]);
                    g.at(50, &["R5C1"]);
                }
            }
            _ => {
                for _ in 0..3 {
                    g.at(50, &[FN]);
                    assert!(!g.at(20, &[FN, "R4C7"]));
                    g.at(20, &[]);
                }
            }
        }
        assert!(!g.at(50, &[FN]), "case {case}");
    }
}

#[test]
fn fn_space_never_counts() {
    let mut g = G::new();
    for _ in 0..5 {
        assert!(!g.at(50, &[FN]));
        assert!(!g.at(10, &[FN, SPACE]));
        assert!(!g.at(10, &[]));
    }
    // both in one scan
    for _ in 0..5 {
        assert!(!g.at(50, &[FN, SPACE]));
        assert!(!g.at(50, &[]));
    }
}

#[test]
fn keys_during_the_rescue_hold_leave_it_lit() {
    let mut g = G::new();
    g.tap();
    g.tap();
    assert!(g.at(100, &[FN]));
    assert!(g.at(100, &[FN, "R3C9"]));
    assert!(g.at(100, &[FN]));
    assert!(!g.at(100, &[]));
    assert!(!g.at(100, &[FN]), "and the run is over");
}

#[test]
fn reset_forgets_the_run() {
    let mut g = G::new();
    g.tap();
    g.tap();
    g.g.reset();
    assert!(!g.at(100, &[FN]));
}

#[test]
fn fn_is_the_action_in_every_profile_not_a_place() {
    let set = KeymapSet::defaults();
    for (slot, map) in set.slots.iter().enumerate() {
        assert!(is_fn(map, &[LAYER_BASE], k(FN)), "slot {slot}");
        assert!(!is_fn(map, &[LAYER_BASE], k(SPACE)), "slot {slot}");
    }
    let mut map = set.slots[1];
    map.layers[usize::from(LAYER_BASE)][k(FN)] = Action::NoOp;
    map.layers[usize::from(LAYER_BASE)][k("R6C10")] = Action::Fn;
    map.layers[usize::from(LAYER_BASE)][k("R6C12")] = Action::Mo(LAYER_FN);
    for id in ["R6C10", "R6C12"] {
        let mut g = FnLight::new();
        let mut now = 1000;
        let mut lit = false;
        for down in [true, false, true, false, true] {
            now += 100;
            let ids: &[&str] = if down { &[id] } else { &[] };
            lit = g.scan(&keys(ids), |i| is_fn(&map, &[LAYER_BASE], i), now);
        }
        assert!(lit, "{id}");
    }
    // and the keyboard agrees that it is on the Fn layer
    let mut kb = Keyboard::new();
    kb.press_in(&map, k("R6C12"));
    assert!(kb.fn_held());
}

// ---- the LED service ----

/// The typing profile with Fn held and the rescue light on or off.
fn service(cfg: LedConfig, rescue: bool) -> LedService {
    let mut s = LedService::new(cfg);
    s.kb.usb = Usb::Configured;
    s.kb.roles = roles(&KeymapSet::defaults().slots[1], &[LAYER_BASE, LAYER_FN]);
    s.kb.rescue = rescue;
    s
}

fn frames(s: &mut LedService, now: &mut u32) -> (bool, Frame, u32) {
    let mut out = (false, Frame::BLACK, 0);
    for _ in 0..60 {
        *now += 16;
        let plan = s.begin(*now);
        let mut f = Frame::BLACK;
        s.render(0, LED_COUNT, &mut f);
        let ma = s.finish(&mut f);
        out = (plan.send, f, ma);
    }
    out
}

fn off() -> LedConfig {
    LedConfig {
        enabled: false,
        ..LedConfig::DEFAULT
    }
}

fn bottom() -> LedConfig {
    LedConfig {
        brightness: LedConfig::MIN_BRIGHTNESS,
        ..LedConfig::DEFAULT
    }
}

#[test]
fn the_led_keys_are_known_on_the_fn_layer() {
    let r = roles(&KeymapSet::defaults().slots[1], &[LAYER_BASE, LAYER_FN]);
    let want = ["R3C8", "R3C9", "R4C12", "R2C1"]
        .iter()
        .fold(0, |m, id| m | bit(led_of(k(id)).unwrap()));
    assert_eq!(r.led_keys, want);
}

/// What the LEDs add while the rescue light is held, per profile, as the firmware computes it (the brightest dithered
/// frame; 1 mA a chip at rest is in it). All settings at the defaults but the thing that is off.
#[test]
fn rescue_current_is_small() {
    let set = KeymapSet::defaults();
    let mut worst = 0;
    for (slot, map) in set.slots.iter().enumerate() {
        for cfg in [off(), bottom()] {
            let mut s = service(cfg, true);
            s.kb.slot = u8::try_from(slot).unwrap();
            s.kb.roles = roles(map, &[LAYER_BASE, LAYER_FN]);
            let mut now = 1000;
            frames(&mut s, &mut now);
            let mut hi = Frame16::BLACK;
            s.render16(0, LED_COUNT, &mut hi);
            let ma = s.finish16(&mut hi);
            println!(
                "rescue light, slot {slot}: {ma} mA (chips at rest {} mA)",
                idle_ma()
            );
            worst = worst.max(ma);
        }
    }
    assert!(worst > idle_ma(), "something is lit");
    // under the cap, and the light itself (over the dark chips) a few tens of mA
    assert!(worst <= steno_leds::power::MAX_TOTAL_MA, "{worst} mA");
    assert!(worst - idle_ma() <= 45, "{worst} mA");
}

/// Editing the brightness with the rescue light held (Fn+I, or a brighter key) takes one ordinary step and leaves the
/// switch alone: the LEDs show the edited value while it lasts.
#[test]
fn an_edit_under_the_rescue_light_raises_nothing() {
    for cfg in [off(), bottom()] {
        for knob in [true, false] {
            let mut s = service(cfg, true);
            let mut now = 1000;
            frames(&mut s, &mut now);
            if knob {
                s.nudge(1);
            } else {
                s.on_key(led::BRIGHTNESS_UP);
            }
            let step = if knob {
                LedConfig::KNOB_STEP
            } else {
                LedConfig::BRIGHTNESS_STEP
            };
            assert_eq!(
                (s.cfg.enabled, s.cfg.brightness),
                (cfg.enabled, cfg.brightness + step)
            );
            assert!(frames(&mut s, &mut now).0, "lit during the edit");
        }
    }
}

#[test]
fn the_toggle_key_switches_on_whatever_is_off() {
    // switched off, also as older firmware saved it (brightness 0 loads switched off)
    let mut old = LedConfig::DEFAULT;
    old.brightness = 0;
    let saved_dark = LedService::from_page(&old.to_page()).cfg;
    for cfg in [off(), saved_dark] {
        let mut s = service(cfg, true);
        s.on_key(led::TOGGLE);
        assert!(s.cfg.enabled);
        assert!(s.cfg.brightness >= RESCUE_BRIGHTNESS);
    }
    // visibly on: the key switches off as ever; the rescue light stays while held
    let mut s = service(LedConfig::DEFAULT, true);
    s.on_key(led::TOGGLE);
    assert!(!s.cfg.enabled);
    assert!(frames(&mut s, &mut 1000).0);
}

#[test]
fn other_led_keys_and_a_normal_hold_act_as_ever() {
    let mut s = service(bottom(), true);
    s.on_key(led::BRIGHTNESS_DOWN);
    assert_eq!(s.cfg.brightness, LedConfig::MIN_BRIGHTNESS);
    s.on_key(led::NEXT_MODE);
    assert_eq!(s.cfg.mode, Mode::Breathe);
    let mut s = service(bottom(), false);
    s.on_key(led::BRIGHTNESS_UP);
    assert_eq!(
        s.cfg.brightness,
        LedConfig::MIN_BRIGHTNESS + LedConfig::BRIGHTNESS_STEP
    );
    let mut s = service(off(), false);
    s.on_key(led::BRIGHTNESS_UP);
    assert!(!s.cfg.enabled);
}

#[test]
fn a_rescue_hold_changes_no_setting_and_asks_for_no_save() {
    for cfg in [off(), bottom(), LedConfig::DEFAULT] {
        let mut s = service(cfg, true);
        let mut now = 1000;
        frames(&mut s, &mut now);
        s.kb.rescue = false;
        frames(&mut s, &mut now);
        assert_eq!(s.cfg, cfg);
        assert_eq!(s.status().flags & flag::UNSAVED, 0);
        // only the host's Save request writes
        assert!(!matches!(s.handle(Request::Get, now), Reply::Save(_)));
    }
}
