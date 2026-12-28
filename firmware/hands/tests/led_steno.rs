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
use steno_leds::color::{Frame, Frame16, Rgb, Rgb16};
use steno_leds::config::{LedConfig, Mode, PAGE_LEN};
use steno_leds::engine::{Alert, CalState, Mask, Plan, Usb, bit};
use steno_leds::steno_look::{
    FADE_MS, Group, HOLD_MS, IDLE_LEVEL, NUMBER_LEVEL, OVERLAY_SRGB, PALETTE, StenoKeys,
};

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

    /// One frame in 1/256 counts (what the firmware renders and dithers), capped for the dither.
    fn frame16(&mut self) -> Frame16 {
        self.now += 16;
        self.s.sample(&[0; NUM_KEYS]);
        self.s.begin(self.now);
        let mut f = Frame16::BLACK;
        self.s.render16(0, LED_COUNT, &mut f);
        self.s.finish16(&mut f);
        f
    }

    fn run16(&mut self, ms: u32) -> Frame16 {
        let mut f = Frame16::BLACK;
        for _ in 0..ms.div_ceil(16) {
            f = self.frame16();
        }
        f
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
    let groups = [k.left, k.vowel, k.right, k.star, k.number];
    for (i, a) in groups.iter().enumerate() {
        assert_ne!(*a, 0);
        for b in &groups[i + 1..] {
            assert_eq!(a & b, 0);
        }
    }
    assert_eq!(k.vowel, mask(&["T1", "T2", "T3", "T4"]));
    // `ə` (Q) is drawn in the left hand's colour on keymux's overlay (`extra_colors: {"ə": Left}`)
    assert_ne!(k.left & bit(led("R3C2")), 0, "ə is in the left group");
    assert_ne!(k.left & bit(led("R4C2")), 0, "S- (A)");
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
    // the overlay's colours at the full level: S- amber, A blue
    assert!(
        full.r > full.g && full.g > full.b && full.r > 60,
        "{full:?}"
    );
    let vowel = f.0[t];
    assert!(vowel.b > vowel.g && vowel.g > vowel.r, "{vowel:?}");
    assert_eq!(f.0[led("R3C3")], rest.0[led("R3C3")], "not in the stroke");
    // A comes up while the thumb is held, another key joins
    r.press(&["T1"]);
    let f = r.run(1000);
    assert_eq!((f.0[a], f.0[t]), (full, vowel));
    r.press(&["T1", "R3C3"]);
    let f = r.run(32);
    // T- is a left-hand key too: the same colour as S-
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

/// 2026-12-28 (owner): "lighting way better, though I hate the green; can you have similar colours to the diagram".
/// The diagram is keymux's steno overlay: its lit-key colours by part of the keyboard are keymux
/// `src/overlay/render.rs` lines 149-152 (`Theme::default`, main 4dfeb50). The look's colours come from that one
/// table (`steno_look::OVERLAY_SRGB`), slightly desaturated for the LED's purer primaries, and keep its hues.
#[test]
fn the_steno_colours_are_the_overlays() {
    assert_eq!(
        OVERLAY_SRGB,
        [
            [232, 162, 74],  // left: amber
            [91, 155, 213],  // vowel: blue
            [160, 122, 216], // right: purple
            [111, 174, 126], // misc (*, #, join): green
        ]
    );
    // what `firmware/docs/leds.md` lists
    assert_eq!(
        PALETTE.map(Rgb::to_bytes),
        [
            [0xdc, 0xa4, 0x5d],
            [0x66, 0x99, 0xc7],
            [0x9b, 0x7d, 0xc8],
            [0x78, 0xaa, 0x84]
        ]
    );
    for (src, led) in OVERLAY_SRGB.iter().zip(PALETTE) {
        let [r, g, b] = *src;
        let order = |x: [u8; 3]| {
            let mut i = [0, 1, 2];
            i.sort_by_key(|&k| std::cmp::Reverse(x[k]));
            i
        };
        assert_eq!(order(*src), order(led.to_bytes()), "{src:?} -> {led:?}");
        let spread = |x: [u8; 3]| u32::from(x.iter().max().unwrap() - x.iter().min().unwrap());
        assert!(spread(led.to_bytes()) < spread([r, g, b]), "less saturated");
        assert!(
            spread(led.to_bytes()) * 10 >= spread([r, g, b]) * 7,
            "not washed out"
        );
    }
    // at rest and in the stroke, every group shows its own colour's hue (in 1/256 counts: the dither's average; at
    // rest the keys are only a few counts, where 8 bits alone cannot hold a hue)
    let mut r = Rig::new(160);
    let rest = r.run16(1500);
    let keys = [
        ("R4C2", Group::Left),
        ("T1", Group::Vowel),
        ("R4C9", Group::Right),
        ("R3C7", Group::Misc),
    ];
    r.press(&keys.map(|(id, _)| id));
    let lit = r.run16(32);
    let order = |x: [u16; 3]| {
        let mut i = [0, 1, 2];
        i.sort_by_key(|&k| std::cmp::Reverse(x[k]));
        i
    };
    let wide = |c: Rgb| Rgb16::from_rgb(c).channels();
    let sum = |c: Rgb16| c.channels().iter().map(|&v| u32::from(v)).sum::<u32>();
    for (id, g) in keys {
        let want = order(wide(PALETTE[g as usize]));
        let (a, b) = (rest.0[led(id)], lit.0[led(id)]);
        assert_eq!(order(b.channels()), want, "{id} lit {b:?}");
        assert_eq!(order(a.channels()), want, "{id} at rest {a:?}");
        assert!(sum(b) > sum(a) * 8, "{id}: {a:?} -> {b:?}");
    }
    const { assert!(NUMBER_LEVEL < IDLE_LEVEL) };
}

/// What the firmware sends: the whole board in the stroke at the top, rendered in 1/256 counts, capped for the dither
/// and dithered: every 8-bit frame on the wire stays under the cap.
#[test]
fn every_dithered_frame_of_the_steno_look_stays_under_the_cap() {
    let mut r = Rig::new(LedConfig::MAX_BRIGHTNESS);
    r.run16(1500);
    let mut d = steno_leds::dither::Dither::new();
    for pressed in [0, keys().all(), !0] {
        r.s.kb.pressed = pressed;
        for _ in 0..40 {
            let hi = r.frame16();
            for _ in 0..steno_leds::dither::FRAMES_PER_CONTENT {
                let mut f = Frame::BLACK;
                d.step(&hi, &mut f, 0, LED_COUNT);
                assert!(steno_leds::power::frame_ma(&f) <= steno_leds::power::MAX_TOTAL_MA);
                for l in 0..LED_COUNT {
                    assert_eq!(f.0[l].is_black(), keys().all() & bit(l) == 0, "LED {l}");
                }
            }
        }
    }
}
