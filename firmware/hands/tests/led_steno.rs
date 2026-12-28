//! The steno profile's LED look through the LED service, with the firmware's steno map.

#![allow(
    clippy::cast_possible_truncation,
    clippy::missing_const_for_fn,
    clippy::needless_range_loop
)]

use steno_common::keymaps::{KeymapSet, LAYER_BASE, LAYER_FN};
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::ledmap::{LED_COUNT, led_of, mask_by_led};
use steno_common::ledsvc::{LedService, roles};
use steno_hands::capture::StenoMap;
use steno_hands::lights::steno_keys;
use steno_leds::color::{Frame, Rgb};
use steno_leds::config::{LedConfig, Mode, PAGE_LEN};
use steno_leds::engine::{Alert, CalState, Mask, Plan, Usb, bit};
use steno_leds::steno_look::{FADE_MS, HOLD_MS, StenoKeys};

const STENO: u8 = 2;

fn led(id: &str) -> usize {
    led_of(key_index(id).unwrap()).unwrap()
}

fn mask(ids: &[&str]) -> Mask {
    ids.iter().fold(0, |m, id| m | bit(led(id)))
}

fn lum(c: Rgb) -> u32 {
    u32::from(c.r) + u32::from(c.g) + u32::from(c.b)
}

fn keys() -> StenoKeys {
    steno_keys(&StenoMap::LYK)
}

struct Rig {
    s: LedService,
    now: u32,
}

impl Rig {
    fn new(brightness: u8) -> Self {
        let mut cfg = LedConfig::DEFAULT;
        cfg.brightness = brightness;
        let mut s = LedService::new(cfg);
        s.engine.steno.keys = keys();
        s.kb.usb = Usb::Configured;
        s.kb.slot = STENO;
        Self { s, now: 1000 }
    }

    fn frame(&mut self) -> (Plan, Frame) {
        self.now += 16;
        self.s.sample(&[0; NUM_KEYS]);
        let plan = self.s.begin(self.now);
        let mut f = Frame::BLACK;
        self.s.render(0, LED_COUNT, &mut f);
        self.s.finish(&mut f);
        (plan, f)
    }

    fn run(&mut self, ms: u32) -> Frame {
        let mut f = Frame::BLACK;
        for _ in 0..ms.div_ceil(16) {
            f = self.frame().1;
        }
        f
    }

    fn settle(&mut self) -> Frame {
        self.run(1500)
    }

    fn press(&mut self, ids: &[&str]) {
        self.s.kb.pressed = mask(ids);
    }
}

#[test]
fn the_lit_keys_are_the_steno_maps_keys_in_their_groups() {
    let k = keys();
    assert_eq!(k.all(), mask_by_led(|i| StenoMap::LYK.is_steno(i)));
    for (a, b) in [
        (k.consonant, k.vowel),
        (k.consonant, k.star),
        (k.consonant, k.number),
        (k.vowel, k.star),
        (k.vowel, k.number),
        (k.star, k.number),
    ] {
        assert_eq!(a & b, 0);
    }
    assert_eq!(k.vowel, mask(&["T1", "T2", "T3", "T4", "R3C2"]));
    assert_eq!(k.star, mask(&["R3C6", "R4C6", "R3C7", "R4C7"]));
    assert_eq!(k.number & bit(led("R5C2")), bit(led("R5C2")), "Z is a #");
}

#[test]
fn only_steno_keys_are_lit_and_dim_at_every_brightness() {
    for brightness in [1, 24, 160, 255] {
        let mut r = Rig::new(brightness);
        let f = r.settle();
        for l in 0..LED_COUNT {
            assert_eq!(
                f.0[l].is_black(),
                keys().all() & bit(l) == 0,
                "brightness {brightness} LED {l}: {:?}",
                f.0[l]
            );
        }
    }
    let mut r = Rig::new(160);
    let f = r.settle();
    r.press(&["R4C2"]);
    let lit = r.run(32);
    assert!(lum(f.0[led("R4C2")]) * 8 < lum(lit.0[led("R4C2")]));
    // the groups are told apart
    let [consonant, vowel, star] = ["R4C2", "T1", "R3C7"].map(|id| f.0[led(id)]);
    assert!(consonant != vowel && vowel != star && consonant != star);
}

#[test]
fn a_stroke_stays_lit_until_every_key_is_up_then_fades() {
    let mut r = Rig::new(160);
    let rest = r.settle();
    let (a, t) = (led("R4C2"), led("T1"));
    r.press(&["R4C2", "T1"]);
    let f = r.run(32);
    let full = f.0[a];
    assert!(
        full.r == full.g && full.g == full.b && full.r > 60,
        "{full:?}"
    );
    assert_eq!(f.0[t], full);
    assert_eq!(f.0[led("R3C3")], rest.0[led("R3C3")], "not in the stroke");
    // A comes up while the thumb is held, another key joins
    r.press(&["T1"]);
    let f = r.run(1000);
    assert_eq!((f.0[a], f.0[t]), (full, full));
    r.press(&["T1", "R3C3"]);
    let f = r.run(32);
    assert_eq!((f.0[a], f.0[led("R3C3")]), (full, full));
    // all up: held, then fading, then at rest
    r.press(&[]);
    assert_eq!(r.run(HOLD_MS).0[a], full);
    let mid = r.run(FADE_MS / 2).0[a];
    assert!(lum(mid) < lum(full) && lum(mid) > lum(rest.0[a]), "{mid:?}");
    assert_eq!(r.run(FADE_MS), rest);
}

#[test]
fn a_new_stroke_cancels_the_fade() {
    let mut r = Rig::new(160);
    let rest = r.settle();
    r.press(&["R4C2"]);
    let full = r.run(32).0[led("R4C2")];
    r.press(&[]);
    r.run(HOLD_MS + FADE_MS / 2);
    r.press(&["R3C3"]);
    let f = r.run(16);
    assert_eq!(f.0[led("R4C2")], rest.0[led("R4C2")]);
    assert_eq!(f.0[led("R3C3")], full);
    assert_eq!(r.run(1000).0[led("R3C3")], full, "no fade while held");
}

#[test]
fn a_tap_between_two_frames_is_part_of_the_stroke() {
    let mut r = Rig::new(160);
    let rest = r.settle();
    r.press(&["R4C2"]);
    r.s.sample(&[0; NUM_KEYS]);
    r.press(&[]);
    let f = r.frame().1;
    assert!(lum(f.0[led("R4C2")]) > lum(rest.0[led("R4C2")]) * 8);
}

#[test]
fn keys_that_are_not_steno_keys_stay_dark_when_pressed() {
    let mut r = Rig::new(160);
    r.settle();
    r.s.kb.roles.mod_keys = mask(&["R1C1"]);
    r.press(&["R1C1"]);
    r.s.sample(&{
        let mut d = [0; NUM_KEYS];
        d[key_index("R1C1").unwrap()] = 900;
        d
    });
    assert!(r.frame().1.0[led("R1C1")].is_black());
}

#[test]
fn fn_shows_the_layer_hints() {
    let map = KeymapSet::default();
    let mut r = Rig::new(160);
    r.settle();
    r.press(&["R4C2"]);
    r.run(32);
    r.s.kb.roles = roles(&map.slots[usize::from(STENO)], &[LAYER_BASE, LAYER_FN]);
    let layer = r.s.kb.roles.layer_keys;
    assert_ne!(layer & !keys().all(), 0);
    let f = r.run(400);
    for l in 0..LED_COUNT {
        if layer & bit(l) != 0 {
            assert!(!f.0[l].is_black(), "hint on LED {l}");
        } else if keys().all() & bit(l) == 0 {
            assert!(f.0[l].is_black(), "LED {l}");
        }
    }
    let a = f.0[led("R4C2")];
    assert!(
        layer & bit(led("R4C2")) != 0 || lum(a) < 20,
        "no stroke: {a:?}"
    );
}

#[test]
fn dark_when_off_and_overrides_still_draw() {
    let mut r = Rig::new(0);
    r.press(&["R4C2"]);
    let (p, f) = {
        r.settle();
        r.frame()
    };
    assert!(!p.power && f.all_black());
    let mut r = Rig::new(160);
    r.s.cfg.enabled = false;
    r.press(&["R4C2"]);
    r.settle();
    assert!(r.frame().1.all_black());

    let mut r = Rig::new(160);
    r.settle();
    r.s.kb.cal = CalState::Running(0);
    assert!(!r.run(32).0[led("R1C1")].is_black());
    r.s.kb.cal = CalState::Ok;
    r.s.raise(Alert::Error, 3000);
    assert!((0..20).any(|_| r.frame().1.0[led("R1C1")].r > 0));
}

#[test]
fn the_current_cap_holds_with_the_whole_board_in_the_stroke() {
    let mut r = Rig::new(255);
    r.settle();
    r.s.kb.pressed = keys().all();
    for _ in 0..80 {
        let f = r.frame().1;
        assert!(steno_leds::power::frame_ma(&f) <= 250);
        for l in 0..LED_COUNT {
            assert_eq!(f.0[l].is_black(), keys().all() & bit(l) == 0, "LED {l}");
        }
    }
}

#[test]
fn other_slots_and_a_switched_off_look_are_the_plain_mode() {
    for (slot, look) in [(0, true), (1, true), (3, true), (STENO, false)] {
        for mode in [Mode::Reactive, Mode::Wave] {
            let mut a = Rig::new(160);
            let mut b = Rig::new(160);
            b.s.engine.steno.keys = StenoKeys::EMPTY;
            for r in [&mut a, &mut b] {
                r.s.kb.slot = slot;
                r.s.cfg.mode = mode;
                r.s.cfg.steno_look = look;
                r.settle();
                r.press(&["R4C2"]);
            }
            for _ in 0..40 {
                assert_eq!(a.frame().1, b.frame().1, "slot {slot} {mode:?}");
            }
        }
    }
}

#[test]
fn a_page_from_before_the_look_has_it_on_and_off_is_kept() {
    let on = LedConfig::DEFAULT.to_page();
    assert_eq!(on[5], 1, "the default page is unchanged");
    let mut cfg = LedConfig::DEFAULT;
    cfg.steno_look = false;
    let off: [u8; PAGE_LEN] = cfg.to_page();
    assert_eq!(off[5] & 1, 1, "old firmware still reads enabled");
    assert_eq!(LedConfig::from_page(&off), Some(cfg));
    assert_eq!(LedConfig::from_page(&on), Some(LedConfig::DEFAULT));
}

/// The steno look draws with the clamped brightness: a service told 255 (and one whose setting was forced past the
/// clamp) shows exactly what the top of the range shows, the whole board in the stroke stays under the cap.
#[test]
fn the_steno_look_keeps_to_the_top_brightness_and_the_cap() {
    let top = LedConfig::MAX_BRIGHTNESS;
    let mut a = Rig::new(top);
    let mut b = Rig::new(255);
    let mut c = Rig::new(top);
    c.s.cfg.brightness = 255;
    assert_eq!(b.s.cfg.brightness, top, "clamped on the way in");
    for r in [&mut a, &mut b, &mut c] {
        r.settle();
        r.press(&["R4C2", "T1", "R3C7"]);
    }
    for _ in 0..40 {
        let (fa, fb, fc) = (a.frame().1, b.frame().1, c.frame().1);
        assert_eq!(fa, fb);
        assert_eq!(fa, fc);
        assert!(steno_leds::power::frame_ma(&fa) <= steno_leds::power::MAX_TOTAL_MA);
    }
    c.s.kb.pressed = !0;
    for _ in 0..40 {
        let f = c.frame().1;
        assert!(steno_leds::power::frame_ma(&f) <= steno_leds::power::MAX_TOTAL_MA);
    }
}
