//! The LED brightness knob on the board: the range's ends (never off), T3's blink when a held key pushes past one, and
//! the meter on row R5.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::needless_range_loop,
    clippy::similar_names,
    clippy::missing_const_for_fn
)]

use steno_common::engine::Engine as KeyEngine;
use steno_common::keymap::led;
use steno_common::keytable::key_index;
use steno_common::knob::{self, KnobInput, KnobSettings, Knobs, codes};
use steno_common::ledmap::{CAL_KEY, LED_POS, led_of};
use steno_common::ledsvc::{LedService, METER_ROW};
use steno_common::profile::ProfileSet;
use steno_common::protocol_led::{Request, field};
use steno_leds::NUM_LEDS;
use steno_leds::color::{Frame16, Rgb16};
use steno_leds::config::{LedConfig, Mode};
use steno_leds::engine::{Alert, FLASH_COLOUR, FLASH_PERIOD_MS, Usb};
use steno_leds::gamma::scale_lit16;
use steno_leds::knob_ui::*;
use steno_leds::power;

const MIN: u8 = LedConfig::MIN_BRIGHTNESS;
const MAX: u8 = LedConfig::MAX_BRIGHTNESS;
const DT: u32 = 16;

fn t3() -> usize {
    led_of(CAL_KEY).unwrap()
}

struct Rig {
    s: LedService,
    now: u32,
}

impl Rig {
    /// A settled board in a dark mode (only what the knob draws is lit).
    fn new(brightness: u8, mode: Mode) -> Self {
        let mut s = LedService::new(LedConfig::DEFAULT);
        s.kb.usb = Usb::Configured;
        s.cfg.mode = mode;
        s.cfg.brightness = brightness;
        let mut r = Self { s, now: 100 };
        r.run(1500);
        r
    }

    fn frame(&mut self) -> Frame16 {
        self.now += DT;
        self.s.begin(self.now);
        let mut f = Frame16::BLACK;
        self.s.render16(0, NUM_LEDS, &mut f);
        self.s.finish16(&mut f);
        f
    }

    fn run(&mut self, ms: u32) -> Frame16 {
        let mut f = self.frame();
        for _ in 0..ms / DT {
            f = self.frame();
        }
        f
    }

    /// T3 over `ms`: how often it changes, and its dimmest and brightest strongest channel.
    fn blink(&mut self, ms: u32) -> (u32, u16, u16) {
        let (mut changes, mut lo, mut hi) = (0, u16::MAX, 0);
        let mut last = None;
        for _ in 0..ms / DT {
            let v = self.frame().0[t3()].max();
            changes += u32::from(last.is_some_and(|l| l != v));
            last = Some(v);
            lo = lo.min(v);
            hi = hi.max(v);
        }
        (changes, lo, hi)
    }
}

#[test]
fn the_knob_and_the_keys_never_turn_the_leds_off() {
    let mut s = LedService::new(LedConfig::DEFAULT);
    for _ in 0..200 {
        s.nudge(-3);
        assert!(s.cfg.brightness >= MIN && s.cfg.enabled);
    }
    assert_eq!(s.cfg.brightness, MIN);
    s.nudge(i32::MIN);
    assert_eq!(s.cfg.brightness, MIN);
    for _ in 0..20 {
        s.on_key(led::BRIGHTNESS_DOWN);
    }
    assert_eq!(s.cfg.brightness, MIN);
    s.nudge(i32::MAX);
    assert_eq!(s.cfg.brightness, MAX);
    // a host's 0 is the bottom, not off
    let mut cfg = LedConfig::DEFAULT;
    cfg.brightness = 0;
    let _ = s.handle(
        Request::Set {
            mask: field::BRIGHTNESS,
            cfg,
            colors: 0,
        },
        0,
    );
    assert_eq!((s.cfg.brightness, s.cfg.enabled), (MIN, true));
    // the toggle still turns them off
    s.on_key(led::TOGGLE);
    assert!(!s.cfg.enabled);
}

#[test]
fn a_saved_brightness_of_zero_loads_switched_off_at_the_bottom() {
    let mut old = LedConfig::DEFAULT;
    old.brightness = 0;
    let mut s = LedService::from_page(&old.to_page());
    assert_eq!((s.cfg.brightness, s.cfg.enabled), (MIN, false));
    s.on_key(led::TOGGLE);
    assert_eq!((s.cfg.brightness, s.cfg.enabled), (MIN, true));
    old.brightness = 5;
    let s = LedService::from_page(&old.to_page());
    assert_eq!((s.cfg.brightness, s.cfg.enabled), (MIN, true));
}

/// The bottom is plainly lit: more than one whole count on a full channel.
#[test]
fn the_bottom_is_visible() {
    let c = scale_lit16(steno_leds::color::Rgb::WHITE, u16::from(MIN) << 8);
    assert!(c.r > 256 && c.r < 3 * 256, "{}", c.r);
}

#[test]
fn the_meter_row_is_r5_left_to_right() {
    let mut want: Vec<usize> = (1..=13)
        .map(|c| led_of(key_index(&format!("R5C{c}")).unwrap()).unwrap())
        .collect();
    want.sort_by_key(|&l| LED_POS[l].x);
    assert_eq!(METER_ROW.map(usize::from).to_vec(), want);
    assert!(!want.contains(&t3()));
}

/// The owner's rule: keys left of the fill point full, right of it dark, the one it falls in at the fractional part,
/// perceptually (13 x 74 % = 9.62: nine full, the tenth at 62 %, three dark).
#[test]
fn the_meter_fill_is_exact() {
    let full = scale_lit16(
        steno_leds::color::Rgb::WHITE,
        u16::from(UI_MIN_BRIGHTNESS) << 8,
    );
    for pct in [0u32, 1, 50, 74, 99, 100] {
        let fill = (u64::from(pct) * METER_KEYS as u64 * u64::from(KEY_FULL) / 100) as u32;
        let exact = f64::from(pct) * 13.0 / 100.0;
        let whole = exact.floor() as usize;
        let frac = exact - exact.floor();
        for n in 0..METER_KEYS {
            let part = meter_part(n, fill);
            let c = dimmed(full, part);
            if n < whole {
                assert_eq!((part, c), (KEY_FULL, full), "{pct} % key {n}");
            } else if n > whole || frac == 0.0 {
                assert_eq!((part, c), (0, Rgb16::BLACK), "{pct} % key {n}");
            } else {
                let got = f64::from(part) / f64::from(KEY_FULL);
                assert!((got - frac).abs() < 0.001, "{pct} %: {got} {frac}");
                // perceptually: the light is the fraction through the gamma
                let light = f64::from(c.r) / f64::from(full.r);
                assert!(
                    (light - frac.powf(2.2)).abs() < 0.003,
                    "{pct} %: {light} {}",
                    frac.powf(2.2)
                );
            }
        }
    }
    assert_eq!((meter_part(9, 9 * KEY_FULL + KEY_FULL * 62 / 100)), 40_632);
    // the range's ends
    assert_eq!(meter_fill(u32::from(MIN) << 8), 0);
    assert_eq!(meter_fill(u32::from(MAX) << 8), 13 * KEY_FULL);
    assert_eq!(meter_fill(0), 0);
    assert_eq!(meter_fill(u32::from(MIN + MAX) << 7), 13 * KEY_FULL / 2);
}

/// `got` is `want`'s colour (its channels in the same ratios, within rounding), at any brightness.
fn same_hue(got: Rgb16, want: Rgb16) -> bool {
    let (gm, wm) = (f64::from(got.max()), f64::from(want.max()));
    gm > 0.0
        && got
            .channels()
            .into_iter()
            .zip(want.channels())
            .all(|(g, w)| (f64::from(g) / gm - f64::from(w) / wm).abs() < 0.03 + 256.0 / gm)
}

/// Keys of the meter row lit in `f`.
fn lit_keys(f: &Frame16) -> Vec<bool> {
    METER_ROW
        .iter()
        .map(|&l| f.0[usize::from(l)] != Rgb16::BLACK)
        .collect()
}

/// Through the service: the row shows the brightness's place between the bottom and the top the cap allows, in the
/// LED knob's colour, the rest of the row dark.
#[test]
fn the_meter_follows_the_brightness() {
    for b in [MIN, MIN + 4, 40, 52, 60, 68, 76] {
        let mut r = Rig::new(b, Mode::Dark);
        r.s.nudge(0);
        let f = r.run(160);
        let top = r.s.engine.top;
        assert!(b <= top, "{b} {top}");
        let fill = meter_fill_to(u32::from(b) << 8, top);
        let level = u16::from(b.max(UI_MIN_BRIGHTNESS)) << 8;
        let colour = MeterKnob::Led.colour();
        for (n, &l) in METER_ROW.iter().enumerate() {
            let want = dimmed(scale_lit16(colour, level), meter_part(n, fill));
            let got = f.0[usize::from(l)];
            // the bar may be scaled into what the cap leaves it, never brighter
            assert!(got.max() <= want.max(), "{b} key {n}");
            assert_eq!(got == Rgb16::BLACK, want == Rgb16::BLACK, "{b} key {n}");
            if want.max() >= 4 * 256 {
                assert!(same_hue(got, want), "{b} key {n}: {got:?} {want:?}");
            }
        }
    }
    // held up from the bottom: the bar grows key by key and is full where the knob stops
    let mut r = Rig::new(MIN, Mode::Dark);
    let mut last = 0;
    for _ in 0..200 {
        r.s.nudge(1);
        let f = r.run(48);
        let lit = lit_keys(&f).iter().filter(|&&l| l).count();
        assert!(lit >= last, "at {}: {lit} {last}", r.s.cfg.brightness);
        last = lit;
    }
    assert_eq!(r.s.cfg.brightness, r.s.engine.top);
    assert_eq!(last, METER_KEYS);
}

/// The owner's knob stopped brightening well before its end: the current cap (76 mA of its 120 to the chips alone)
/// scaled every frame above some level back to the same light. Now the knob ends there: up to the top every step is
/// brighter and uncapped, above it the cap would rule, and the knob does not go there.
#[test]
fn the_led_knob_ends_where_the_cap_starts() {
    // solid typing blue: the cap rules well under the old top
    let top = {
        let mut r = Rig::new(MAX, Mode::Solid);
        r.run(100);
        r.s.engine.top
    };
    assert!(top > MIN + 20 && top < MAX - 20, "{top}");
    let mut last = 0;
    for b in (MIN..=top).step_by(4) {
        let mut r = Rig::new(b, Mode::Solid);
        let f = r.run(100);
        assert_eq!(r.s.status().limit, 256, "{b}: uncapped up to the top");
        // (the dimmest steps hold a lit key at one count: `gamma::scale_lit16`'s floor)
        let v = f.0[other()].max();
        assert!(v > last || v == 256, "{b}: {v} {last}");
        last = v;
        assert_eq!(
            r.s.engine.top, top,
            "{b}: the top does not depend on where the knob is"
        );
    }
    let mut r = Rig::new(top + 8, Mode::Solid);
    r.run(100);
    assert!(r.s.status().limit < 256, "above the top the cap rules");
    // the knob, held up, stops at the top with the meter full and the frame under the cap
    let mut r = Rig::new(MIN, Mode::Solid);
    r.s.knob_held([900, 0]);
    for _ in 0..100 {
        r.s.nudge(2);
        r.run(32);
    }
    let f = r.run(300);
    assert_eq!(r.s.cfg.brightness, top);
    assert!(lit_keys(&f).iter().all(|&l| l), "full at the top");
    assert!(
        r.s.status().limit >= 250,
        "the meter fits beside the look: {}",
        r.s.status().limit
    );
    assert!(r.blink(1000).0 > 2, "pushing past the top blinks T3");
    // down from a setting above the top (a brighter look came): the first step is seen at once
    let mut r = Rig::new(MAX, Mode::Solid);
    r.run(100);
    r.s.nudge(-1);
    assert_eq!(r.s.cfg.brightness, top - LedConfig::KNOB_STEP);
    r.s.cfg.brightness = MAX;
    r.s.nudge(1);
    assert_eq!(
        r.s.cfg.brightness, MAX,
        "up from above the top changes nothing"
    );
    // a dark look has no top under the old one
    let mut r = Rig::new(MIN, Mode::Dark);
    r.run(100);
    assert_eq!(r.s.engine.top, MAX);
}

/// The owner: one colour per knob, whatever the profile, mode or steno look.
#[test]
fn each_knob_has_its_own_meter_colour_in_every_slot_and_mode() {
    let colours = [
        MeterKnob::Led,
        MeterKnob::Volume,
        MeterKnob::Mic,
        MeterKnob::Display,
    ]
    .map(MeterKnob::colour);
    for (a, ca) in colours.iter().enumerate() {
        for cb in &colours[a + 1..] {
            assert_ne!(ca, cb);
        }
    }
    for knob in [
        MeterKnob::Led,
        MeterKnob::Volume,
        MeterKnob::Mic,
        MeterKnob::Display,
    ] {
        for slot in 0..4u8 {
            for mode in [Mode::Solid, Mode::Reactive, Mode::Dark, Mode::Aurora] {
                let mut r = Rig::new(60, mode);
                r.s.kb.slot = slot;
                r.run(100);
                let level = HostLevel {
                    permille: 1000,
                    muted: false,
                };
                r.s.host_levels([Some(level); 3], r.now);
                match knob.host_index() {
                    None => r.s.nudge(0),
                    Some(i) => r.s.host_knobs(1 << i),
                }
                let f = r.frame();
                let want = scale_lit16(knob.colour(), 96 << 8);
                assert_ne!(f.0[usize::from(METER_ROW[0])], Rgb16::BLACK);
                for n in [0, 6, 12] {
                    let got = f.0[usize::from(METER_ROW[n])];
                    assert!(
                        got == Rgb16::BLACK || same_hue(got, want),
                        "{knob:?} slot {slot} {mode:?} key {n}: {got:?}"
                    );
                }
            }
        }
    }
}

/// The PC's knobs: the bar is the level keymux sent, in that knob's colour; muted, a dim bar.
#[test]
fn the_pc_knobs_show_the_level_keymux_sent() {
    let mut r = Rig::new(60, Mode::Dark);
    let vol = MeterKnob::Volume.host_index().unwrap();
    let mut levels = [None; 3];
    levels[vol] = Some(HostLevel {
        permille: 500,
        muted: false,
    });
    r.s.host_levels(levels, r.now);
    r.s.host_knobs(1 << vol);
    let f = r.frame();
    // 13 x 50 % = 6.5: six full, the seventh at half, six dark
    let lit = lit_keys(&f);
    assert_eq!(lit, (0..13).map(|n| n <= 6).collect::<Vec<_>>());
    let full = f.0[usize::from(METER_ROW[0])];
    let half = f.0[usize::from(METER_ROW[6])];
    assert!(half.max() < full.max() && half.max() > 0);
    // the volume goes up while the key is held: the bar follows
    levels[vol] = Some(HostLevel {
        permille: 1000,
        muted: false,
    });
    r.s.host_levels(levels, r.now);
    r.s.host_knobs(1 << vol);
    let f = r.frame();
    assert!(lit_keys(&f).iter().all(|&l| l));
    // muted: the same bar, dim
    levels[vol] = Some(HostLevel {
        permille: 1000,
        muted: true,
    });
    r.s.host_levels(levels, r.now);
    r.s.host_knobs(1 << vol);
    let muted = r.frame();
    for &l in &METER_ROW {
        let (m, f) = (muted.0[usize::from(l)], f.0[usize::from(l)]);
        assert!(m.max() > 0 && m.max() * 2 < f.max(), "{m:?} {f:?}");
    }
    // it holds, then fades like the LED meter
    r.run(METER_HOLD_MS + METER_FADE_MS + 100);
    assert!(lit_keys(&r.frame()).iter().all(|&l| !l));
    // the LED meter keeps its own: a knob's meter never wears another's colour
    r.s.nudge(0);
    let f = r.frame();
    assert!(same_hue(
        f.0[usize::from(METER_ROW[0])],
        scale_lit16(MeterKnob::Led.colour(), 96 << 8)
    ));
}

/// Without keymux (no level, or none for 3 s) a PC knob shows no meter: never a guessed level.
#[test]
fn no_meter_for_the_pc_knobs_without_keymux() {
    let base = Rig::new(60, Mode::Solid).frame();
    for knob in [MeterKnob::Volume, MeterKnob::Mic, MeterKnob::Display] {
        let i = knob.host_index().unwrap();
        let mut r = Rig::new(60, Mode::Solid);
        r.s.host_knobs(1 << i);
        assert_eq!(r.frame(), base, "{knob:?}: never heard");
        // another knob's level is not this one's
        let mut levels = [Some(HostLevel {
            permille: 700,
            muted: false,
        }); 3];
        levels[i] = None;
        r.s.host_levels(levels, r.now);
        r.s.host_knobs(1 << i);
        assert_eq!(r.frame(), base, "{knob:?}: not sent");
        // a stale level: keymux stopped sending
        levels[i] = Some(HostLevel {
            permille: 700,
            muted: false,
        });
        r.s.host_levels(levels, r.now);
        r.run(HOST_FRESH_MS + 100);
        r.s.host_knobs(1 << i);
        assert_eq!(r.frame(), base, "{knob:?}: stale");
        // and the PC's knobs light nothing that is off
        assert!(!r.s.editing());
    }
}

#[test]
fn the_meter_overrides_only_its_row_holds_then_fades() {
    let mut r = Rig::new(60, Mode::Solid);
    let before = r.run(100);
    r.s.nudge(1);
    let on = r.run(160);
    let row_changed = |f: &Frame16| {
        METER_ROW
            .iter()
            .any(|&l| f.0[usize::from(l)] != before.0[usize::from(l)])
    };
    assert!(row_changed(&on));
    // the right end of the bar is dark at this brightness
    assert_eq!(on.0[usize::from(METER_ROW[12])], Rgb16::BLACK);
    // the rest of the board only got a step brighter (or, with the lit meter over the current cap, the cap's share of
    // that)
    let limit = u32::from(r.s.status().limit);
    for l in 0..NUM_LEDS {
        if !METER_ROW.iter().any(|&m| usize::from(m) == l) {
            assert!(
                u32::from(on.0[l].max()) + 256 >= u32::from(before.0[l].max()) * limit / 256,
                "LED {l} (limit {limit})"
            );
            assert!(on.0[l].max() < before.0[l].max() + before.0[l].max() / 4 + 256);
        }
    }
    r.run(METER_HOLD_MS - 300);
    assert_eq!(
        r.frame().0[usize::from(METER_ROW[12])],
        Rgb16::BLACK,
        "held"
    );
    // fading: between the bar and the normal look
    let normal_later = {
        let mut n = Rig::new(64, Mode::Solid);
        n.run(100)
    };
    let mid = r.run(300);
    let k = usize::from(METER_ROW[12]);
    assert!(
        mid.0[k].max() > 0 && mid.0[k].max() < normal_later.0[k].max(),
        "{:?}",
        mid.0[k]
    );
    let after = r.run(METER_FADE_MS);
    assert_eq!(after, normal_later);
}

#[test]
fn a_held_knob_key_keeps_the_meter_up() {
    let mut r = Rig::new(100, Mode::Dark);
    r.s.knob_held([600, 0]);
    let f = r.run(4000);
    assert_ne!(f.0[usize::from(METER_ROW[0])], Rgb16::BLACK);
    r.s.knob_held([0, 0]);
    let f = r.run(METER_HOLD_MS + METER_FADE_MS + 100);
    assert_eq!(f, Frame16::BLACK);
}

#[test]
fn the_brightness_keys_show_the_meter_too() {
    let mut r = Rig::new(100, Mode::Dark);
    r.s.on_key(led::BRIGHTNESS_UP);
    let f = r.run(200);
    assert_ne!(f.0[usize::from(METER_ROW[0])], Rgb16::BLACK);
}

#[test]
fn t3_blinks_only_when_pushing_past_an_end() {
    let still = |b: u8, held: [u16; 2]| {
        let mut r = Rig::new(b, Mode::Dark);
        r.s.knob_held(held);
        r.blink(2000)
    };
    // in the middle of the range, and pushing away from an end: T3 is not touched
    // (60: under the top the cap allows for the solid look an edit shows in dark mode)
    for (b, held) in [
        (60, [900, 0]),
        (60, [0, 900]),
        (MIN, [900, 0]),
        (MAX, [0, 900]),
        (MIN, [0, 0]),
    ] {
        assert!(still(b, held).0 <= 1, "{b} {held:?}: steady");
    }
    // (an edit's first frame may move T3 once, as the meter's room catches up with the look: no blink)
    for (b, held) in [(MIN, [0, 900]), (MAX, [900, 0])] {
        let (changes, lo, hi) = still(b, held);
        assert!(
            changes > 10 && lo == 0 && hi > 10 * 256,
            "{b}: {changes} {lo} {hi}"
        );
    }
}

#[test]
fn t3_blinks_harder_the_deeper_the_key() {
    let at = |d: u16| {
        let mut r = Rig::new(MIN, Mode::Dark);
        r.s.knob_held([0, d]);
        r.blink(2800)
    };
    let (slow, soft_lo, soft_hi) = at(300);
    let (mid, mid_lo, _) = at(620);
    let (fast, hard_lo, hard_hi) = at(950);
    assert!(slow < mid && mid < fast, "{slow} {mid} {fast}");
    assert!(
        soft_lo > mid_lo && mid_lo > hard_lo,
        "{soft_lo} {mid_lo} {hard_lo}"
    );
    assert!(soft_lo > 0 && hard_lo == 0 && soft_hi == hard_hi);
    assert_eq!(
        (intensity(0), intensity(PUSH_DEEP), intensity(1000)),
        (0, 255, 255)
    );
}

#[test]
fn t3_stops_at_once_on_release_or_off_the_limit() {
    let mut r = Rig::new(MAX, Mode::Solid);
    r.s.knob_held([900, 0]);
    r.run(500);
    r.s.knob_held([0, 0]);
    let normal = r.frame().0[t3()];
    assert_ne!(normal, Rgb16::BLACK);
    assert_eq!(r.blink(500).0, 0, "released: steady");
    r.s.knob_held([900, 0]);
    assert!(r.blink(500).0 > 2);
    r.s.nudge(-1);
    // (the shown brightness glides there)
    r.run(1500);
    assert_eq!(r.blink(500).0, 0, "off the limit: steady");
}

/// The meter and the blink go through the current cap like everything else.
#[test]
fn the_cap_holds_with_the_meter_and_the_blink() {
    let mut r = Rig::new(MAX, Mode::Solid);
    r.s.cfg.colors = [steno_leds::color::Rgb::WHITE; 4];
    r.s.knob_held([1000, 0]);
    for _ in 0..200 {
        let f = r.frame();
        let load = power::range_load(&f, 0, NUM_LEDS);
        assert!(
            load.peak_ua() <= power::MAX_TOTAL_MA * 1000,
            "{}",
            load.peak_ua()
        );
    }
}

/// The knob engine tells which LED knob keys are held and how deep, and nothing once they are up.
#[test]
fn the_knobs_report_the_held_led_keys() {
    let mut knobs = Knobs::new();
    let engine = KeyEngine::new(ProfileSet::defaults());
    let settings = KnobSettings::DEFAULT;
    let mut input = KnobInput::IDLE;
    input.hold(codes::LED_UP, 1, 700);
    input.hold(codes::LED_DOWN, 2, 0);
    let out = knobs.step(&input, &engine, &settings, false, 10);
    // netted: the deeper end alone
    assert_eq!(out.led_held, [700, 0]);
    let out = knobs.step(&KnobInput::IDLE, &engine, &settings, false, 11);
    assert_eq!(out.led_held, [0, 0]);
    assert_eq!(
        knob::find(codes::LED_UP).unwrap().0,
        knob::find(codes::LED_DOWN).unwrap().0
    );
}

/// The PC's knobs held, for their meters: the volume pair (the microphone with Shift, as its tuning) and the display
/// brightness pair; the LED and scroll pairs are not among them.
#[test]
fn the_knobs_report_the_held_pc_knobs() {
    let mut knobs = Knobs::new();
    let engine = KeyEngine::new(ProfileSet::defaults());
    let settings = KnobSettings::DEFAULT;
    let bit = |k: MeterKnob| 1u8 << k.host_index().unwrap();
    let step = |knobs: &mut Knobs, code: u8, shift: bool, now: u32| {
        let mut input = KnobInput::IDLE;
        input.hold(code, 1, 400);
        knobs.step(&input, &engine, &settings, shift, now).meter
    };
    assert_eq!(
        step(&mut knobs, codes::VOL_DOWN, false, 10),
        bit(MeterKnob::Volume)
    );
    assert_eq!(
        step(&mut knobs, codes::VOL_UP, true, 11),
        bit(MeterKnob::Mic)
    );
    assert_eq!(
        step(&mut knobs, codes::BRI_UP, false, 12),
        bit(MeterKnob::Display)
    );
    assert_eq!(step(&mut knobs, codes::LED_UP, false, 13), 0);
    assert_eq!(step(&mut knobs, codes::SCROLL_UP, false, 14), 0);
    assert_eq!(
        knobs
            .step(&KnobInput::IDLE, &engine, &settings, false, 15)
            .meter,
        0
    );
}

/// An update of the board: T3 alternates magenta and black at 4 Hz over the knob's blink, for as long as it lasts.
#[test]
fn t3_blinks_magenta_while_the_board_is_updated() {
    let mut r = Rig::new(MIN, Mode::Dark);
    r.s.knob_held([0, 900]);
    r.s.kb.flashing = true;
    let magenta = scale_lit16(FLASH_COLOUR, 160 << 8);
    let mut seen = Vec::new();
    for _ in 0..(1000 / DT) {
        let c = r.frame().0[t3()];
        assert!(c == Rgb16::BLACK || c == magenta, "{c:?}");
        seen.push(c);
    }
    let changes = seen.windows(2).filter(|w| w[0] != w[1]).count();
    assert!((6..=8).contains(&changes), "4 Hz: {changes}");
    assert_eq!(FLASH_PERIOD_MS, 250);
    // it stops with the update
    r.s.kb.flashing = false;
    r.s.knob_held([0, 0]);
    r.run(METER_HOLD_MS + METER_FADE_MS + 100);
    assert_eq!(r.frame().0[t3()], Rgb16::BLACK);
}

#[test]
fn the_indicator_follows_the_switch_and_shows_on_dfu() {
    let mut r = Rig::new(MIN, Mode::Solid);
    r.s.raise(Alert::Dfu, 2000);
    // the whole board's DFU flash is under the current cap: T3 is magenta, scaled with it
    let c = r.frame().0[t3()];
    assert!(c.r > 0 && c.r == c.b && c.g == 0, "{c:?}");
    r.run(3000);
    r.s.on_key(led::TOGGLE);
    r.s.kb.flashing = true;
    r.run(3000);
    assert!(!r.s.begin(r.now + DT).power, "switched off stays off");
    r.s.on_key(led::TOGGLE);
    r.s.kb.usb = Usb::Suspended;
    assert!(!r.s.begin(r.now + 2 * DT).power);
}

// ---- while editing, the edited brightness shows, whatever would hide it ----

/// The LED under a key on no meter row and not T3.
fn other() -> usize {
    led_of(key_index("R2C3").unwrap()).unwrap()
}

/// R2C3 at `brightness` on a board that is plainly on, in `mode`.
fn plain(brightness: u8, mode: Mode) -> Rgb16 {
    Rig::new(brightness, mode).frame().0[other()]
}

/// The first frame of an edit, and the frames at the end of it. Returns the edited brightness: a step down from the
/// setting, or from the top the cap allows when the setting is above it.
fn edit_shows_then_returns(r: &mut Rig, brightness: u8) -> u8 {
    let dark = |r: &mut Rig| r.frame().0[other()] == Rgb16::BLACK;
    assert!(dark(r));
    let edited = brightness.min(r.s.engine.top) - LedConfig::KNOB_STEP;
    r.s.knob_held([0, 600]);
    r.s.nudge(-1);
    // at once (past the supply's start), at the edited value: no fade in
    r.run(64);
    assert_eq!(r.s.cfg.brightness, edited);
    // (a step from above the top glides further)
    let got = r.run(800);
    // the true level, or (the lit meter taking the frame over the current cap) that level scaled by the cap
    let want = plain(r.s.cfg.brightness, Mode::Solid);
    let limit = u32::from(r.s.status().limit);
    if limit >= 256 {
        assert_eq!(got.0[other()], want, "true level");
    } else {
        let g = got.0[other()];
        for (g, w) in g.channels().into_iter().zip(want.channels()) {
            assert!(
                g <= w && u32::from(g) + 256 >= u32::from(w) * limit / 256,
                "{g} {w} (limit {limit})"
            );
        }
    }
    assert_ne!(got.0[usize::from(METER_ROW[0])], Rgb16::BLACK);
    // let go: the meter's tail keeps it, then the board goes back
    r.s.knob_held([0, 0]);
    r.run(METER_HOLD_MS - 100);
    assert!(!dark(r), "still in the tail");
    r.run(METER_FADE_MS + 1000);
    assert!(dark(r));
    edited
}

#[test]
fn an_edit_with_the_leds_off_shows_and_returns_to_off() {
    let mut r = Rig::new(100, Mode::Solid);
    r.s.on_key(led::TOGGLE);
    r.run(2000);
    let edited = edit_shows_then_returns(&mut r, 100);
    assert!(!r.s.cfg.enabled && !r.s.begin(r.now + DT).power);
    // the edited value is what comes on next
    r.s.on_key(led::TOGGLE);
    assert_eq!(r.run(1500).0[other()], plain(edited, Mode::Solid));
}

#[test]
fn an_edit_of_idle_faded_leds_shows_and_returns() {
    let mut r = Rig::new(100, Mode::Solid);
    r.s.cfg.idle_minutes = 1;
    r.now += 61_000;
    r.run(2000);
    edit_shows_then_returns(&mut r, 100);
}

#[test]
fn an_edit_in_dark_mode_shows_the_profile_and_returns_to_dark() {
    let mut r = Rig::new(100, Mode::Dark);
    edit_shows_then_returns(&mut r, 100);
    assert_eq!(r.s.cfg.mode, Mode::Dark);
}

/// The owner holds Fn for Fn+U / Fn+I, so the rescue light may well be on: it raises nothing during an edit.
#[test]
fn the_rescue_light_stands_back_during_an_edit() {
    for enabled in [true, false] {
        let mut r = Rig::new(40, Mode::Solid);
        r.s.cfg.enabled = enabled;
        r.run(2000);
        r.s.kb.rescue = true;
        r.run(200);
        r.s.knob_held([600, 0]);
        r.s.nudge(1);
        let got = r.run(600);
        assert_eq!((r.s.cfg.brightness, r.s.cfg.enabled), (44, enabled));
        assert_eq!(got.0[other()], plain(44, Mode::Solid), "{enabled}");
        // after the tail the rescue light is back while still held
        r.s.knob_held([0, 0]);
        let after = r.run(METER_HOLD_MS + METER_FADE_MS + 200);
        assert_ne!(after.0[other()], got.0[other()]);
    }
}
