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

fn zero() -> LedConfig {
    LedConfig {
        brightness: 0,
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
/// frame; 0.6 mA a chip at rest is in it). All settings at the defaults but the thing that is off.
#[test]
fn rescue_current_is_small() {
    let set = KeymapSet::defaults();
    let mut worst = 0;
    for (slot, map) in set.slots.iter().enumerate() {
        for cfg in [off(), zero()] {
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
    assert!(worst < 100, "{worst} mA");
}

#[test]
fn brightness_up_from_off_shows_at_once_and_stays() {
    for cfg in [off(), zero()] {
        let mut s = service(cfg, true);
        let mut now = 1000;
        let before = frames(&mut s, &mut now).1;
        s.on_key(led::BRIGHTNESS_UP);
        assert!(s.cfg.enabled);
        // from 0: one step above the floor; switched off at a brightness above it: one step above that
        assert_eq!(
            s.cfg.brightness,
            cfg.brightness.max(RESCUE_BRIGHTNESS) + LedConfig::BRIGHTNESS_STEP
        );
        let after = frames(&mut s, &mut now).1;
        let l = led_of(k("R3C9")).unwrap();
        assert!(after.0[l].r > before.0[l].r, "visibly brighter");
        s.kb.rescue = false;
        assert!(frames(&mut s, &mut now).0, "stays on after release");
    }
}

/// The default Fn+I is the brightness knob, not an LED key: the same rule through `nudge`.
#[test]
fn the_brightness_knob_up_from_off_shows_at_once_and_stays() {
    for cfg in [off(), zero()] {
        let mut s = service(cfg, true);
        let mut now = 1000;
        let l = led_of(k("R3C9")).unwrap();
        let before = frames(&mut s, &mut now).1.0[l];
        s.nudge(1);
        assert!(s.cfg.enabled);
        if cfg.brightness == 0 {
            assert_eq!(
                s.cfg.brightness,
                RESCUE_BRIGHTNESS + LedConfig::BRIGHTNESS_STEP
            );
            assert!(
                frames(&mut s, &mut now).1.0[l].r > before.r,
                "visibly brighter"
            );
        } else {
            // switched off at a brightness above the floor: that brightness comes back, one step up
            assert_eq!(s.cfg.brightness, cfg.brightness + LedConfig::KNOB_STEP);
        }
        s.kb.rescue = false;
        assert!(frames(&mut s, &mut now).0, "stays on after release");
    }
    // without the rescue light the knob never touches the switch
    let mut s = service(off(), false);
    s.nudge(1);
    assert!(!s.cfg.enabled);
    // down is as ever
    let mut s = service(off(), true);
    s.nudge(-1);
    assert!(!s.cfg.enabled);
    assert_eq!(
        s.cfg.brightness,
        LedConfig::DEFAULT.brightness - LedConfig::KNOB_STEP
    );
}

#[test]
fn the_toggle_key_switches_on_whatever_is_off() {
    for cfg in [off(), zero()] {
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
    let mut s = service(zero(), true);
    s.on_key(led::BRIGHTNESS_DOWN);
    assert_eq!(s.cfg.brightness, 0);
    s.on_key(led::NEXT_MODE);
    assert_eq!(s.cfg.mode, Mode::Breathe);
    let mut s = service(zero(), false);
    s.on_key(led::BRIGHTNESS_UP);
    assert_eq!(s.cfg.brightness, LedConfig::BRIGHTNESS_STEP);
    let mut s = service(off(), false);
    s.on_key(led::BRIGHTNESS_UP);
    assert!(!s.cfg.enabled);
}

#[test]
fn a_rescue_hold_changes_no_setting_and_asks_for_no_save() {
    for cfg in [off(), zero(), LedConfig::DEFAULT] {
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
