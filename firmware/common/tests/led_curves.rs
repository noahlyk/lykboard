//! The brightness setting's two curves: the resting look (base) and the effects, and the current cap favouring the
//! effects.

#![allow(clippy::cast_possible_truncation, clippy::missing_const_for_fn)]

use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::ledmap::led_of;
use steno_common::ledsvc::LedService;
use steno_common::protocol_led::{Request, field};
use steno_leds::NUM_LEDS;
use steno_leds::color::{Frame16, Rgb16};
use steno_leds::config::{Curve, LedConfig, Mode};
use steno_leds::engine::Usb;
use steno_leds::power::{self, Load, MAX_TOTAL_MA};

const MIN: u8 = LedConfig::MIN_BRIGHTNESS;
const MAX: u8 = LedConfig::MAX_BRIGHTNESS;
/// Positions of the knob in the four regions: the top, the upper middle, below the middle, the bottom.
const TOP: u8 = MAX;
const UPPER: u8 = 150;
const LOWER: u8 = 70;
const BOTTOM: u8 = MIN;

fn led(id: &str) -> usize {
    led_of(key_index(id).unwrap()).unwrap()
}

fn sum(c: Rgb16) -> u32 {
    c.channels().into_iter().map(u32::from).sum()
}

fn levels(c: &LedConfig, position: u8, base_full: u32) -> (u32, u32) {
    let p = u32::from(position) << 8;
    let effect = c.effect_curve.apply(
        p,
        u32::from(LedConfig::EFFECT_FLOOR) << 8,
        u32::from(Rgb16::MAX),
    );
    let base = c
        .base_curve
        .apply(p, u32::from(LedConfig::BASE_FLOOR) << 8, base_full);
    (base.min(effect), effect)
}

/// A settled board with `down` pressed to the bottom.
fn frame(brightness: u8, mode: Mode, down: &[usize]) -> (Frame16, LedService) {
    let mut cfg = LedConfig::DEFAULT;
    cfg.brightness = brightness;
    cfg.mode = mode;
    let mut s = LedService::new(cfg);
    s.kb.usb = Usb::Configured;
    let mut depth = [0u16; NUM_KEYS];
    for (k, d) in depth.iter_mut().enumerate() {
        if let Some(l) = led_of(k)
            && down.contains(&l)
        {
            *d = 1000;
            s.kb.pressed |= 1 << l;
        }
    }
    let mut f = Frame16::BLACK;
    for now in (0..1500).step_by(16) {
        s.sample(&depth);
        s.begin(1000 + now);
        f = Frame16::BLACK;
        s.render16(0, NUM_LEDS, &mut f);
        let ma = s.finish16(&mut f);
        assert!(ma <= MAX_TOTAL_MA, "{ma} mA");
    }
    (f, s)
}

#[test]
fn the_curves_have_four_regions() {
    let c = LedConfig::DEFAULT;
    let full = u32::from(Rgb16::MAX);
    let (tb, te) = levels(&c, TOP, full);
    let (ub, ue) = levels(&c, UPPER, full);
    let (lb, le) = levels(&c, LOWER, full);
    let (bb, be) = levels(&c, BOTTOM, full);
    assert_eq!((tb, te), (full, full), "top: both at full");
    assert!(ub < tb * 9 / 10 && ue == full, "upper middle: {ub} {ue}");
    assert!(lb < ub && le < ue, "below the middle: both fall");
    assert_eq!(
        (bb, be),
        (
            u32::from(LedConfig::BASE_FLOOR) << 8,
            u32::from(LedConfig::EFFECT_FLOOR) << 8
        )
    );
    // monotonic, the effects never under the base, whatever the knees
    for (at, level) in [(1, 0), (50, 40), (50, 100), (99, 100), (30, 70)] {
        let curve = Curve { at, level };
        let mut last = 0;
        for b in MIN..=MAX {
            let v = curve.apply(u32::from(b) << 8, 24 << 8, full);
            assert!(v >= last && v >= 24 << 8 && v <= full, "{at}:{level} {b}");
            last = v;
        }
        assert_eq!(last, full);
    }
}

#[test]
fn a_pressed_key_is_brighter_than_the_base_at_every_position() {
    let (key, rest) = (led("R2C3"), led("R2C5"));
    for mode in [Mode::Solid, Mode::Reactive, Mode::Breathe, Mode::Dark] {
        for b in [BOTTOM, 40, LOWER, 108, UPPER, TOP] {
            let (f, _) = frame(b, mode, &[key]);
            assert!(
                sum(f.0[key]) > sum(f.0[rest]),
                "{mode:?} {b}: {:?} {:?}",
                f.0[key],
                f.0[rest]
            );
        }
    }
}

#[test]
fn the_board_in_the_four_regions() {
    let (key, rest) = (led("R2C3"), led("R2C5"));
    // the resting board, and the pressed key on a board with it down
    let at = |b| {
        let (calm, _) = frame(b, Mode::Reactive, &[]);
        let (f, _) = frame(b, Mode::Reactive, &[key]);
        (sum(calm.0[rest]), sum(f.0[key]))
    };
    let (top, upper, lower, bottom) = (at(TOP), at(UPPER), at(LOWER), at(BOTTOM));
    assert!(upper.0 < top.0, "the base falls: {upper:?} {top:?}");
    assert!(
        upper.1 * 100 >= top.1 * 95,
        "the effect stays: {upper:?} {top:?}"
    );
    assert!(
        lower.0 < upper.0 && lower.1 < upper.1,
        "{lower:?} {upper:?}"
    );
    assert!(bottom.0 <= lower.0 && bottom.1 < lower.1, "{bottom:?}");
    assert!(bottom.0 > 0 && bottom.1 > bottom.0, "dim, not dark");
}

/// Over the cap the base gives way first: a press takes from the resting keys, not from the pressed one.
#[test]
fn the_cap_scales_the_base_before_the_effects() {
    let keys = [led("R2C3"), led("R3C3")];
    let rest = led("R2C5");
    let (calm, _) = frame(TOP, Mode::Solid, &[]);
    let (f, s) = frame(TOP, Mode::Solid, &keys);
    assert!(sum(f.0[rest]) < sum(calm.0[rest]), "the base makes room");
    assert!(s.status().limit < 256);
    for k in keys {
        // what the press added over the resting look is all there
        let pressed = u32::from(Rgb16::MAX);
        assert!(sum(f.0[k]) > pressed / 2, "{:?}", f.0[k]);
        assert!(sum(f.0[k]) > 4 * sum(f.0[rest]));
    }
    // typing never blinks the board dark: with a few keys down the resting keys are still about a quarter lit
    let four = [keys[0], keys[1], led("R4C3"), led("R2C8")];
    let (f4, _) = frame(TOP, Mode::Solid, &four);
    assert!(
        sum(f4.0[rest]) * 6 > sum(calm.0[rest]),
        "{:?} {:?}",
        f4.0[rest],
        calm.0[rest]
    );
    assert!(sum(f4.0[keys[0]]) > 4 * sum(f4.0[rest]));
    // everything pressed: the effects alone are over the cap, and scaled (checked under it in `frame`)
    let all: Vec<usize> = (0..NUM_LEDS).collect();
    let (f, s) = frame(TOP, Mode::Solid, &all);
    assert!(s.status().limit < 256 && sum(f.0[keys[0]]) > 0);
}

#[test]
fn the_split_factors() {
    let load = |units: u32, peak: u32| Load {
        leds: 76,
        units,
        peak,
        lit: 0,
        fractional: 0,
    };
    let count = 256;
    // 13 mA a count of 255: the room over the 76 dark chips is 44 mA, about 863 counts
    let under = power::split16(load(800 * count, 800), load(500 * count, 500), 120);
    assert_eq!(under, power::Split::NONE);
    let base_gives = power::split16(load(1200 * count, 1200), load(900 * count, 900), 120);
    assert_eq!(base_gives.effect, power::FULL);
    assert!(base_gives.base > 0 && base_gives.base < power::FULL);
    let both = power::split16(load(2000 * count, 2000), load(400 * count, 400), 120);
    // the base keeps a quarter of what it would get alone (all of its 400 counts fit: a quarter of full)
    assert_eq!(both.base, power::FULL / power::BASE_KEEPS);
    assert!(both.effect > 0 && both.effect < power::FULL);
}

#[test]
fn curves_are_saved_and_older_settings_keep_working() {
    let mut cfg = LedConfig::DEFAULT;
    cfg.base_curve = Curve { at: 40, level: 20 };
    cfg.effect_curve = Curve { at: 60, level: 90 };
    cfg.brightness = 77;
    assert_eq!(LedConfig::from_page(&cfg.to_page()), Some(cfg));
    // a page from before the curves has zeros there
    let mut old = cfg;
    old.base_curve = Curve::KEEP;
    old.effect_curve = Curve::KEEP;
    let page = old.to_page();
    assert_eq!(page[24..28], [0; 4]);
    let got = LedConfig::from_page(&page).unwrap();
    assert_eq!(
        (got.base_curve, got.effect_curve, got.brightness),
        (Curve::BASE, Curve::EFFECT, 77)
    );
    // a host from before them sends zeros: the curves stay
    let mut s = LedService::new(cfg);
    let _ = s.handle(
        Request::Set {
            mask: field::ALL,
            cfg: old,
            colors: 0x0F,
        },
        0,
    );
    assert_eq!(
        (s.cfg.base_curve, s.cfg.effect_curve),
        (cfg.base_curve, cfg.effect_curve)
    );
    // and one with them changes them, through the report's bytes
    let mut new = old;
    new.effect_curve = Curve {
        at: 200,
        level: 200,
    };
    let report = Request::Set {
        mask: 0,
        cfg: new,
        colors: 0,
    }
    .encode();
    let _ = s.handle(Request::decode(&report).unwrap(), 0);
    assert_eq!(s.cfg.base_curve, cfg.base_curve);
    assert_eq!(s.cfg.effect_curve, Curve { at: 99, level: 100 });
}
