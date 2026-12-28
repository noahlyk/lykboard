//! The one-key proof-of-concept logic on the host.

// Test arithmetic on small known values: the casts cannot truncate.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::needless_range_loop,
    clippy::range_plus_one
)]

use steno_common::keytable::key_index;
use steno_common::learn::{DEFAULT_SPAN, EITHER_DEAD};
use steno_common::ledmap::{LED_COUNT, led_of};
use steno_leds::NUM_LEDS;
use steno_leds::color::{Frame, Rgb};
use steno_poc::{
    ADC_MAX, AMBIENT_FADE_MS, AMBIENT_RETURN_MS, ChainShow, DEPTH_FULL, DEPTH_SYMBOLS, FRAME_MS,
    GRADIENT_ENTER, LINE_MAX, LedShow, Line, PIXEL_MAX, Phase, Poc, REST_BELOW, SupplyGuard,
    Tuning, depth_colour, depth_gradient, encode_frame, encode_pixel, format_line,
};

const T: Tuning = Tuning::POC;
const RED: Rgb = Rgb::new(40, 0, 0);
const YELLOW: Rgb = Rgb::new(40, 40, 0);
const GREEN: Rgb = Rgb::new(0, 40, 0);

/// A `Poc` with a quiet baseline around `rest` (+-3 counts, so 6 peak to peak), and the time it is past it.
fn at_rest(rest: u16) -> (Poc, u32) {
    let mut p = Poc::new(T);
    let mut t = 1000;
    let end = t + T.startup_ms + T.baseline_ms + 1;
    while t < end {
        let wiggle = [0, 3, 0, -3][(t % 4) as usize];
        p.update((rest as i32 + wiggle) as u16, t);
        t += 1;
    }
    assert_eq!(p.phase(), Phase::Learning);
    assert_eq!(p.rest(), rest);
    (p, t)
}

/// Feeds `v` once per millisecond for `ms`; returns the last colour and the new time.
fn hold(p: &mut Poc, v: u16, mut t: u32, ms: u32) -> (Rgb, u32) {
    let mut last = Rgb::BLACK;
    for _ in 0..ms {
        last = p.update(v, t);
        t += 1;
    }
    (last, t)
}

/// One sample at rest + `dev`.
fn at(p: &mut Poc, rest: u16, dev: i32, t: &mut u32) -> Rgb {
    let c = p.update((rest as i32 + dev) as u16, *t);
    *t += 1;
    c
}

/// One whole press of the key at rest + `dev`: held 60 ms (a few learner windows), then 30 ms back at rest.
fn press(p: &mut Poc, rest: u16, dev: i32, t: &mut u32) {
    let (_, t1) = hold(p, (rest as i32 + dev) as u16, *t, 60);
    let (_, t2) = hold(p, rest, t1, 30);
    *t = t2;
}

/// Rest 2048 with a learned travel of `dev` (either sign) from three presses, back at rest afterwards.
fn learned(dev: i32) -> (Poc, u32) {
    let (mut p, mut t) = at_rest(2048);
    for _ in 0..3 {
        press(&mut p, 2048, dev, &mut t);
    }
    assert!(p.learned());
    assert_eq!(p.travel(), dev.unsigned_abs() as u16);
    assert!(!p.key_down());
    (p, t)
}

#[test]
fn startup_and_baseline_are_dark_then_the_led_is_red_at_rest() {
    let mut p = Poc::new(T);
    for t in 0..(T.startup_ms + T.baseline_ms) {
        let wiggle = [0, 3, 0, -3][(t % 4) as usize];
        let c = p.update((2000 + wiggle) as u16, t);
        assert_eq!(c, Rgb::BLACK, "LED off at {t} ms");
        assert!(!p.lit());
    }
    assert_eq!(p.phase(), Phase::Baseline);
    let c = p.update(2000, T.startup_ms + T.baseline_ms);
    assert_eq!(p.phase(), Phase::Learning);
    assert!(p.lit());
    assert_eq!(p.rest(), 2000);
    assert_eq!(p.noise(), 6);
    assert_eq!(p.bottom(), 2000);
    assert_eq!((p.travel(), p.depth()), (DEFAULT_SPAN, 0));
    assert_eq!(c, RED, "depth 0 is red, steady (no blink)");
    let (c, _) = hold(&mut p, 2000, T.startup_ms + T.baseline_ms + 1, 5000);
    assert_eq!(c, RED);
}

#[test]
fn startup_samples_are_ignored() {
    let mut p = Poc::new(T);
    // garbage while the ADC settles must not reach the baseline
    for t in 0..T.startup_ms {
        p.update(if t % 2 == 0 { 0 } else { 4095 }, t);
    }
    let mut t = T.startup_ms;
    while t < T.startup_ms + T.baseline_ms + 1 {
        p.update(1500, t);
        t += 1;
    }
    assert_eq!(p.phase(), Phase::Learning);
    assert_eq!(p.rest(), 1500);
    assert_eq!(p.noise(), 0);
}

#[test]
fn a_reading_that_rises_with_the_press_is_learned() {
    let (mut p, mut t) = at_rest(2048);
    // the first press: full depth on the default span either way, at once
    let c = at(&mut p, 2048, 800, &mut t);
    assert_eq!(p.depth(), DEPTH_FULL);
    assert!(p.key_down());
    assert_eq!(c, GREEN);
    press(&mut p, 2048, 800, &mut t);
    assert_eq!(p.phase(), Phase::Ready);
    assert_eq!((p.bottom(), p.travel()), (2848, 800));
    let c = at(&mut p, 2048, 400, &mut t);
    assert_eq!(p.depth(), 500);
    assert_eq!(c, YELLOW);
    let c = at(&mut p, 2048, 0, &mut t);
    assert_eq!(p.depth(), 0);
    assert!(!p.key_down());
    assert_eq!(c, RED);
}

#[test]
fn a_reading_that_falls_with_the_press_is_learned_the_same() {
    let (mut p, mut t) = at_rest(2048);
    press(&mut p, 2048, -800, &mut t);
    assert_eq!((p.bottom(), p.travel()), (1248, 800));
    let c = at(&mut p, 2048, -800, &mut t);
    assert_eq!(p.depth(), DEPTH_FULL);
    assert!(p.key_down());
    assert_eq!(c, GREEN);
    let c = at(&mut p, 2048, -400, &mut t);
    assert_eq!(p.depth(), 500);
    assert_eq!(c, YELLOW);
    // the other way from rest counts as rest
    let c = at(&mut p, 2048, 300, &mut t);
    assert_eq!(p.depth(), 0);
    assert_eq!(p.bottom(), 1248);
    assert_eq!(c, RED);
}

#[test]
fn small_moves_inside_the_dead_zone_show_nothing_and_teach_nothing() {
    for sign in [1, -1] {
        let (mut p, mut t) = at_rest(2048);
        for dev in 0..=EITHER_DEAD as i32 {
            let c = at(&mut p, 2048, sign * dev, &mut t);
            assert_eq!(c, RED, "dev {}", sign * dev);
            assert_eq!(p.depth(), 0);
            assert!(!p.key_down());
            assert_eq!(p.phase(), Phase::Learning);
        }
        // held just short of a press for a long time: nothing learned
        let (_, mut t) = hold(&mut p, (2048 + sign * 190) as u16, t, 10_000);
        hold(&mut p, 2048, t, 50);
        t += 50;
        assert!(!p.key_down() && !p.learned());
        press(&mut p, 2048, sign * 600, &mut t);
        assert!(p.learned());
        assert_eq!(p.phase(), Phase::Ready);
    }
}

#[test]
fn single_samples_never_teach_a_direction_or_a_bottom() {
    let (mut p, mut t) = at_rest(2048);
    // glitches of one or a few samples either way: depth while they last, nothing learned
    for dev in [-900, 1500, -2000, 700] {
        at(&mut p, 2048, dev, &mut t);
        at(&mut p, 2048, dev, &mut t);
        hold(&mut p, 2048, t, 20);
        t += 20;
    }
    assert!(!p.learned());
    assert_eq!(p.travel(), DEFAULT_SPAN);
    // a real press teaches it
    press(&mut p, 2048, 250, &mut t);
    assert!(p.learned());
    assert_eq!(p.bottom(), 2298);
    // and the direction is now known: the other way is rest
    at(&mut p, 2048, -900, &mut t);
    assert_eq!(p.depth(), 0);
    assert!(!p.key_down());
}

#[test]
fn one_deep_press_does_not_stretch_the_bottom() {
    let (mut p, mut t) = learned(800);
    press(&mut p, 2048, 1000, &mut t);
    assert_eq!(p.travel(), 800, "the lower median of the presses");
    let (_, t2) = hold(&mut p, 2048 + 800, t, 5);
    t = t2;
    assert!(p.key_down(), "an ordinary press still reaches the bottom");
    hold(&mut p, 2048, t, 30);
    t += 30;
    // a shallower press against it
    at(&mut p, 2048, 400, &mut t);
    assert_eq!(p.depth(), 500);
}

#[test]
fn depth_colour_endpoints_and_ramp() {
    assert_eq!(depth_colour(0), Rgb::new(255, 0, 0));
    assert_eq!(depth_colour(500), Rgb::new(255, 255, 0));
    assert_eq!(depth_colour(DEPTH_FULL), Rgb::new(0, 255, 0));
    assert_eq!(
        depth_colour(u16::MAX),
        Rgb::new(0, 255, 0),
        "past full stays green"
    );
    let mut prev = depth_colour(0);
    for d in 1..=DEPTH_FULL {
        let c = depth_colour(d);
        assert!(c.g >= prev.g && c.r <= prev.r, "{d}: {prev:?} -> {c:?}");
        assert_eq!(c.b, 0);
        assert!(
            c.g == 255 || c.r == 255,
            "one channel is always full: never dark"
        );
        assert!(c.scale(T.brightness) != Rgb::BLACK);
        prev = c;
    }
}

#[test]
fn once_lit_the_led_is_never_dark() {
    let (mut p, mut t) = at_rest(2048);
    // every reading in both directions, before and after learning, held and swept
    for v in (0..=ADC_MAX).chain((0..=ADC_MAX).rev()).step_by(3) {
        let c = p.update(v, t);
        t += 1;
        assert_ne!(c, Rgb::BLACK, "{v}");
        assert!(p.lit());
    }
    let (c, _) = hold(&mut p, 2048, t, 60_000);
    assert_eq!(c, RED);
}

/// A wave-like stand-in for what the LED shows at rest.
const CALM: Rgb = Rgb::new(9, 5, 3);

#[test]
fn at_rest_the_led_shows_the_ambient_for_ever() {
    let mut s = LedShow::new(&T);
    for ms in 0..20_000 {
        let depth = [0, REST_BELOW - 1, GRADIENT_ENTER - 1][(ms % 3) as usize];
        let a = Rgb::new((ms % 7) as u8 + 1, 4, 2);
        assert_eq!(s.update(depth, 5000 + ms, a), a, "{ms}");
        assert!(!s.deep());
    }
}

#[test]
fn a_press_past_the_threshold_shows_the_gradient_at_once() {
    let mut s = LedShow::new(&T);
    assert_eq!(s.update(GRADIENT_ENTER - 1, 0, CALM), CALM);
    let out = s.update(GRADIENT_ENTER, 1, CALM);
    assert!(s.deep());
    assert_eq!(out, Rgb::new(0, 0, 40), "just past the threshold: blue");
    assert_eq!(
        s.update(DEPTH_FULL, 2, CALM),
        Rgb::new(40, 0, 0),
        "bottom: red"
    );
}

#[test]
fn the_ambient_comes_back_after_a_second_at_rest_with_a_fade() {
    assert_eq!((AMBIENT_RETURN_MS, AMBIENT_FADE_MS), (1000, 300));
    let mut s = LedShow::new(&T);
    s.update(DEPTH_FULL, 100, CALM);
    // at rest from t = 200: 999 ms later still the depth view, at 1000 ms the fade starts
    for t in 200..200 + AMBIENT_RETURN_MS {
        assert_eq!(
            s.update(0, t, CALM),
            Rgb::new(0, 0, 40),
            "rest in the depth view is blue: {t}"
        );
    }
    let back = 200 + AMBIENT_RETURN_MS;
    assert_eq!(
        s.update(0, back, CALM),
        Rgb::new(0, 0, 40),
        "the fade starts at the depth colour"
    );
    assert!(!s.deep());
    let mut prev = Rgb::new(0, 0, 40);
    for t in back + 1..back + AMBIENT_FADE_MS {
        let c = s.update(0, t, CALM);
        // (one count of rounding either way in the mix)
        assert!(
            c.b <= prev.b + 1 && c.r + 1 >= prev.r,
            "{t}: {prev:?} -> {c:?}"
        );
        assert_ne!(c, Rgb::BLACK);
        prev = c;
    }
    assert_eq!(s.update(0, back + AMBIENT_FADE_MS, CALM), CALM);
    assert_eq!(s.update(0, back + 5000, CALM), CALM);
}

#[test]
fn a_press_or_a_half_lift_during_the_wait_restarts_it() {
    let mut s = LedShow::new(&T);
    s.update(500, 0, CALM);
    for t in 1..900 {
        s.update(0, t, CALM);
    }
    s.update(GRADIENT_ENTER, 900, CALM); // pressed again: the wait starts over
    for t in 901..901 + AMBIENT_RETURN_MS {
        s.update(0, t, CALM);
        assert!(s.deep(), "{t}");
    }
    s.update(0, 901 + AMBIENT_RETURN_MS, CALM);
    assert!(!s.deep());
    // a press during the fade shows the depth again at once
    assert_eq!(
        s.update(DEPTH_FULL, 902 + AMBIENT_RETURN_MS, CALM),
        Rgb::new(40, 0, 0)
    );

    // between REST_BELOW and GRADIENT_ENTER is not rest: the depth view stays, and the rest timer restarts
    let mut s = LedShow::new(&T);
    s.update(DEPTH_FULL, 0, CALM);
    for t in 1..5000 {
        s.update(REST_BELOW, t, CALM);
        assert!(s.deep(), "{t}");
    }
    for t in 5000..5000 + AMBIENT_RETURN_MS {
        s.update(REST_BELOW - 1, t, CALM);
        assert!(s.deep(), "{t}");
    }
    s.update(REST_BELOW - 1, 5000 + AMBIENT_RETURN_MS, CALM);
    assert!(!s.deep());
}

#[test]
fn the_return_survives_the_clock_wrap() {
    let mut s = LedShow::new(&T);
    let t0 = u32::MAX - 400;
    s.update(DEPTH_FULL, t0, CALM);
    s.update(0, t0 + 1, CALM);
    s.update(0, t0.wrapping_add(AMBIENT_RETURN_MS), CALM);
    assert!(s.deep());
    s.update(0, t0.wrapping_add(1 + AMBIENT_RETURN_MS), CALM);
    assert!(!s.deep());
    assert_eq!(
        s.update(
            0,
            t0.wrapping_add(1 + AMBIENT_RETURN_MS + AMBIENT_FADE_MS),
            CALM
        ),
        CALM
    );
}

// ---- the whole chain (ChainShow) ----

/// R1C1's LED (LED1; chain index from the generated table).
const fn led1() -> usize {
    led_of(key_index("R1C1").unwrap()).unwrap()
}

#[test]
fn the_frame_drives_every_led_of_the_chain_with_the_wave() {
    assert_eq!(LED_COUNT, NUM_LEDS);
    assert_eq!(LED_COUNT, 76);
    let mut c = ChainShow::new(&T);
    let rest = [0u16; NUM_LEDS];
    let mut f = Frame::BLACK;
    let mut worst = 0;
    for t in (0..60_000).step_by(FRAME_MS as usize) {
        let ma = c.frame(&rest, t, &mut f);
        worst = worst.max(ma);
        for i in 0..LED_COUNT {
            assert_ne!(f.0[i], Rgb::BLACK, "LED {i} dark at {t} ms");
            // at rest every LED is the wave itself: the cap never has to cut in
            assert_eq!(f.0[i], c.ambient(i, t), "LED {i} at {t} ms");
            assert!(
                f.0[i].r.max(f.0[i].g).max(f.0[i].b) <= 16,
                "dim: {:?}",
                f.0[i]
            );
        }
        assert!(ma <= T.cap_ma);
    }
    println!("ChainShow at rest: at most {worst} mA (estimate, {LED_COUNT} LEDs)");
    // deterministic: the same time gives the same frame
    let mut again = ChainShow::new(&T);
    let mut g = Frame::BLACK;
    c.frame(&rest, 12_345, &mut f);
    again.frame(&rest, 12_345, &mut g);
    assert_eq!(f, g);
    // the wave is not one flat colour: neighbouring keys differ, and it moves
    let mut later = Frame::BLACK;
    c.frame(&rest, 14_345, &mut later);
    assert!((0..LED_COUNT).filter(|&i| f.0[i] != later.0[i]).count() > LED_COUNT / 2);
}

#[test]
fn a_pressed_key_shows_its_depth_and_the_others_keep_the_wave() {
    let mut c = ChainShow::new(&T);
    let mut depth = [0u16; NUM_LEDS];
    let mut f = Frame::BLACK;
    let l = led1();
    depth[l] = DEPTH_FULL;
    c.frame(&depth, 1000, &mut f);
    assert_eq!(
        f.0[l],
        depth_gradient(DEPTH_FULL).scale(T.brightness),
        "LED1 red at the bottom"
    );
    for i in (0..LED_COUNT).filter(|&i| i != l) {
        assert_eq!(f.0[i], c.ambient(i, 1000), "LED {i}");
    }
    // a key in the middle of the chain too, and every key at once stays under the cap
    depth[40] = GRADIENT_ENTER;
    c.frame(&depth, 1020, &mut f);
    assert_eq!(f.0[40], Rgb::new(0, 0, T.brightness));
    let all = [DEPTH_FULL / 2 + GRADIENT_ENTER / 2; NUM_LEDS];
    let ma = c.frame(&all, 1040, &mut f);
    assert!(ma <= T.cap_ma, "{ma}");
    assert!(f.0[..LED_COUNT].iter().all(|&p| p != Rgb::BLACK));
    // released: back to the wave after the wait and the fade
    let rest = [0u16; NUM_LEDS];
    for t in (1060..1060 + AMBIENT_RETURN_MS + AMBIENT_FADE_MS + 40).step_by(20) {
        c.frame(&rest, t, &mut f);
    }
    let t = 1060 + AMBIENT_RETURN_MS + AMBIENT_FADE_MS + 40;
    c.frame(&rest, t, &mut f);
    for i in 0..LED_COUNT {
        assert_eq!(f.0[i], c.ambient(i, t), "LED {i}");
        assert!(!c.led(i).deep());
    }
}

/// What the image sends (its `TX_BUF`: the lead, `encode_frame` with `DEPTH_SYMBOLS`, the latch) is byte for byte the
/// full firmware's transfer for the same colours (`steno_leds::encode`, encoded in the LED task's four slices, sent as
/// `buf[..frame_len(LED_COUNT)]`).
#[test]
fn the_image_sends_the_full_firmwares_frame_bytes() {
    use steno_leds::encode::{FRAME_BYTES, LEAD_BYTES, RESET_BYTES, encode_range, frame_len};
    let mut c = ChainShow::new(&T);
    let mut f = Frame::BLACK;
    let mut depth = [0u16; NUM_LEDS];
    depth[led1()] = DEPTH_FULL / 2;
    c.frame(&depth, 4321, &mut f);
    // the image's buffer
    let len = frame_len(LED_COUNT);
    let mut image = vec![0u8; len];
    encode_frame(&f.0[..LED_COUNT], DEPTH_SYMBOLS, &mut image[LEAD_BYTES..]);
    // the full firmware's, as its LED task fills it (slices of 19, clamped to the chain)
    let mut app = [0u8; FRAME_BYTES];
    let slice = LED_COUNT.div_ceil(4);
    for s in 0..4 {
        encode_range(
            &f,
            &mut app,
            (s * slice).min(LED_COUNT),
            ((s + 1) * slice).min(LED_COUNT),
        );
    }
    assert_eq!(&app[..len], &image[..], "one transfer, the same bytes");
    assert!(
        image[..LEAD_BYTES].iter().all(|&b| b == 0),
        "the 303 us lead"
    );
    assert!(
        image[len - RESET_BYTES..].iter().all(|&b| b == 0),
        "the latch"
    );
    assert!(
        image[LEAD_BYTES..len - RESET_BYTES]
            .iter()
            .any(|&b| b != 0x88),
        "a lit frame"
    );
}

#[test]
fn the_frame_goes_on_the_wire_in_chain_order() {
    let mut c = ChainShow::new(&T);
    let mut f = Frame::BLACK;
    let mut depth = [0u16; NUM_LEDS];
    depth[led1()] = DEPTH_FULL;
    c.frame(&depth, 777, &mut f);
    let n = DEPTH_SYMBOLS.pixel_bytes();
    let mut wire = vec![0xAAu8; LED_COUNT * n + 7];
    assert_eq!(
        encode_frame(&f.0[..LED_COUNT], DEPTH_SYMBOLS, &mut wire),
        LED_COUNT * n
    );
    for i in 0..LED_COUNT {
        let mut px = [0u8; PIXEL_MAX];
        encode_pixel(f.0[i], DEPTH_SYMBOLS, &mut px);
        assert_eq!(&wire[i * n..(i + 1) * n], &px[..n], "pixel {i}");
    }
    assert!(
        wire[LED_COUNT * n..].iter().all(|&b| b == 0xAA),
        "nothing written past the frame"
    );
}

#[test]
fn depth_gradient_blue_to_red() {
    assert_eq!(depth_gradient(0), Rgb::new(0, 0, 255));
    assert_eq!(depth_gradient(GRADIENT_ENTER), Rgb::new(0, 0, 255));
    assert_eq!(depth_gradient(DEPTH_FULL), Rgb::new(255, 0, 0));
    assert_eq!(
        depth_gradient(u16::MAX),
        Rgb::new(255, 0, 0),
        "past full stays red"
    );
    let mid = depth_gradient(GRADIENT_ENTER + (DEPTH_FULL - GRADIENT_ENTER) / 2);
    assert_eq!(mid, Rgb::new(255, 0, 255), "magenta halfway");
    let mut prev = depth_gradient(GRADIENT_ENTER);
    for d in GRADIENT_ENTER + 1..=DEPTH_FULL {
        let c = depth_gradient(d);
        assert!(c.r >= prev.r && c.b <= prev.b, "{d}: {prev:?} -> {c:?}");
        assert_eq!(c.g, 0);
        assert!(c.r == 255 || c.b == 255, "one channel always full");
        assert!(c.scale(T.brightness) != Rgb::BLACK);
        prev = c;
    }
}

#[test]
fn press_at_96_release_below_92_percent() {
    assert_eq!((T.press_percent, T.release_percent), (96, 92));
    // travel 1000 counts: percent = counts / 10
    let (mut p, mut t) = learned(1000);
    let steps: [(i32, bool); 12] = [
        (900, false),
        (959, false),
        (960, true), // 96 %: down
        (990, true),
        (930, true),
        (921, true),
        (920, true),  // exactly 92 % is not below it
        (919, false), // below 92 %: up
        (940, false), // between the two: stays up
        (959, false),
        (960, true),
        (0, false),
    ];
    for (dev, down) in steps {
        at(&mut p, 2048, dev, &mut t);
        assert_eq!(p.key_down(), down, "dev {dev}");
    }
    assert_eq!(p.travel(), 1000, "nothing changed the learned span");
}

#[test]
fn hysteresis_holds_in_the_other_polarity() {
    let (mut p, mut t) = learned(-1000);
    for (dev, down) in [
        (-959, false),
        (-960, true),
        (-920, true),
        (-919, false),
        (-959, false),
    ] {
        at(&mut p, 2048, dev, &mut t);
        assert_eq!(p.key_down(), down, "dev {dev}");
    }
}

#[test]
fn the_very_first_full_press_types() {
    for sign in [1, -1] {
        let (mut p, mut t) = at_rest(2048);
        let mut went_down = None;
        let mut downs = 0;
        // a press 1 count per ms down to 800 counts, then back up
        for dev in (0..=800).chain((0..800).rev()) {
            let before = p.key_down();
            at(&mut p, 2048, sign * dev, &mut t);
            if p.key_down() && !before {
                downs += 1;
                went_down.get_or_insert(dev);
            }
            if dev == 800 {
                assert!(p.key_down(), "down at the bottom");
                assert_eq!(p.depth(), DEPTH_FULL);
            }
        }
        // the default span either way: 96 % of the 450 counts past the 150 dead zone
        assert_eq!(went_down, Some(582), "down on the default span");
        assert_eq!(downs, 1, "one press, no chatter");
        assert!(!p.key_down());
        // the level held for a whole 8 ms window at the turn, a few counts short of the peak sample
        assert!(
            (790..=800).contains(&p.travel()),
            "learned from that press: {}",
            p.travel()
        );
    }
}

#[test]
fn noise_at_rest_never_presses() {
    // 40 counts peak to peak, before and after the travel is learned
    let noise = |t: u32| -> i32 { [-20, 20, 0, -10, 10, -15, 15][(t % 7) as usize] };
    let mut p = Poc::new(T);
    let mut t = 0;
    while t < T.startup_ms + T.baseline_ms + 1 {
        p.update((2048 + noise(t)) as u16, t);
        t += 1;
    }
    assert_eq!(p.phase(), Phase::Learning);
    assert_eq!(p.noise(), 40);
    for _ in 0..20_000 {
        let c = p.update((2048 + noise(t)) as u16, t);
        t += 1;
        assert!(!p.key_down());
        assert_eq!(p.depth(), 0);
        assert_eq!(c, RED);
    }
    // learn 800 counts, then the same noise at rest
    press(&mut p, 2048, 800, &mut t);
    for _ in 0..20_000 {
        p.update((2048 + noise(t)) as u16, t);
        t += 1;
        assert!(!p.key_down());
        assert!(p.depth() <= 25, "{}", p.depth());
    }
}

#[test]
fn a_railed_rest_is_reported_and_measured_again() {
    for rail in [0u16, 10, ADC_MAX, ADC_MAX - 10] {
        let mut p = Poc::new(T);
        let mut t = 0;
        while t < T.startup_ms + T.baseline_ms + 1 {
            p.update(rail, t);
            t += 1;
        }
        assert_eq!(p.phase(), Phase::BadRest, "rest {rail}");
        assert_eq!(p.phase().letter(), b'X');
        let begin = t - 1;
        // depth 0: steady red, never a blink, never a key
        for dt in 1..T.retry_ms {
            let v = if dt % 2 == 0 { rail } else { 2048 };
            let c = p.update(v, begin + dt);
            assert_eq!(c, RED, "rest {rail} dt {dt}");
            assert!(!p.key_down());
        }
        // retry: measures again (the LED stays red), now with a healthy sensor
        let t = begin + T.retry_ms;
        let mut t2 = t;
        while t2 < t + T.baseline_ms + 1 {
            assert_eq!(p.update(2048, t2), RED);
            t2 += 1;
        }
        assert_eq!(p.phase(), Phase::Learning);
        assert_eq!(p.rest(), 2048);
    }
}

#[test]
fn a_baseline_that_was_not_still_is_rejected() {
    let mut p = Poc::new(T);
    let mut t = 0;
    while t < T.startup_ms + T.baseline_ms + 1 {
        p.update(if t % 2 == 0 { 1500 } else { 2500 }, t);
        t += 1;
    }
    assert_eq!(p.phase(), Phase::BadRest);
    assert!(p.lit());
}

#[test]
fn the_clock_may_wrap() {
    let mut p = Poc::new(T);
    let mut t = u32::MAX - 300;
    for _ in 0..(T.startup_ms + T.baseline_ms + 2) {
        p.update(2048, t);
        t = t.wrapping_add(1);
    }
    assert_eq!(p.phase(), Phase::Learning);
    let (c, t) = hold(&mut p, 2048 + 800, t, 60);
    assert!(p.key_down());
    assert_eq!(c, GREEN);
    hold(&mut p, 2048, t, 30);
    assert_eq!(p.phase(), Phase::Ready);
}

#[test]
fn adc_values_past_12_bits_are_clamped() {
    let (mut p, mut t) = at_rest(2048);
    press(&mut p, 2048, 65_535 - 2048, &mut t);
    assert_eq!(p.travel(), 2000, "within the largest credible span");
    assert_eq!(p.bottom(), 2048 + 2000);
    let c = p.update(0, t);
    assert_eq!(c, RED, "the other way from rest");
}

#[test]
fn no_colour_channel_exceeds_the_brightness_cap() {
    let (mut p, mut t) = at_rest(2048);
    let mut worst = 0u8;
    for v in (0..=ADC_MAX).step_by(7).chain([ADC_MAX]) {
        let c = p.update(v, t);
        t += 1;
        worst = worst.max(c.r).max(c.g).max(c.b);
    }
    assert_eq!(worst, T.brightness);
    assert!(
        u32::from(T.brightness) * 4 < 255,
        "under a quarter of full scale"
    );
}

#[test]
fn supply_guard_follows_want_and_trips_on_a_sustained_fault() {
    let mut g = SupplyGuard::new(&T);
    assert!(!g.update(false, false, 0));
    assert!(g.update(true, false, 1));
    // a short blip is ignored
    assert!(g.update(true, true, 100));
    assert!(g.update(true, true, 100 + T.fault_ms - 1));
    assert!(g.update(true, false, 100 + T.fault_ms));
    // a sustained fault switches it off ...
    assert!(g.update(true, true, 200));
    assert!(!g.update(true, true, 200 + T.fault_ms));
    assert!(g.tripped());
    // ... and it stays off, even if the pin recovers, until the retry time
    assert!(!g.update(true, false, 300));
    assert!(!g.update(true, false, 200 + T.fault_ms + T.fault_retry_ms - 1));
    assert!(g.update(true, false, 200 + T.fault_ms + T.fault_retry_ms));
    assert!(!g.tripped());
    // a persisting fault trips it again
    assert!(g.update(true, true, 5000));
    assert!(!g.update(true, true, 5000 + T.fault_ms));
    // not wanted: off
    assert!(!g.update(false, false, 6000));
}

#[test]
fn supply_guard_survives_the_clock_wrap() {
    let mut g = SupplyGuard::new(&T);
    let t = u32::MAX - 5;
    assert!(g.update(true, true, t));
    assert!(!g.update(true, true, t.wrapping_add(T.fault_ms)));
    assert!(!g.update(true, false, t.wrapping_add(T.fault_ms + 100)));
    assert!(g.update(true, false, t.wrapping_add(T.fault_ms + T.fault_retry_ms)));
}

#[test]
fn uart_line_format() {
    let mut buf = [0u8; LINE_MAX];
    let mut line = |l: Line| {
        let n = format_line(&l, &mut buf);
        assert!(n <= LINE_MAX);
        String::from_utf8(buf[..n].to_vec()).unwrap()
    };
    let l = Line {
        raw: 1730,
        rest: 2048,
        bottom: 1650,
        depth: 799,
        down: false,
        letter: b'R',
    };
    assert_eq!(line(l), "1730 2048 1650 79% up R\r\n");
    assert_eq!(
        line(Line {
            depth: 1000,
            down: true,
            ..l
        }),
        "1730 2048 1650 100% down R\r\n"
    );
    assert_eq!(
        line(Line {
            raw: 0,
            rest: 0,
            bottom: 0,
            depth: 0,
            down: false,
            letter: b'S'
        }),
        "0 0 0 0% up S\r\n"
    );
    // the widest line fits
    assert_eq!(
        line(Line {
            raw: u16::MAX,
            rest: u16::MAX,
            bottom: u16::MAX,
            depth: u16::MAX,
            down: true,
            letter: b'F'
        }),
        "65535 65535 65535 6553% down F\r\n"
    );
}

#[test]
fn uart_line_of_the_machine() {
    let (mut p, mut t) = at_rest(2048);
    press(&mut p, 2048, -400, &mut t);
    at(&mut p, 2048, -400, &mut t);
    let l = Line::of(&p, 1648, p.phase().letter());
    assert_eq!(
        l,
        Line {
            raw: 1648,
            rest: 2048,
            bottom: 1648,
            depth: 1000,
            down: true,
            letter: b'R'
        }
    );
}

mod symbols {
    use steno_leds::color::Rgb;
    use steno_poc::{PIXEL_MAX, Symbols, encode_pixel};

    /// Splits the SPI bit stream back into LED bits; panics on a pattern that is neither symbol.
    fn decode(bytes: &[u8], s: Symbols) -> [u8; 3] {
        let bit = |i: usize| (bytes[i / 8] >> (7 - i % 8)) & 1;
        let mut out = [0u8; 3];
        for led_bit in 0..24 {
            let mut sym = 0u8;
            for k in 0..s.bits as usize {
                sym = sym << 1 | bit(led_bit * s.bits as usize + k);
            }
            let v = if sym == s.one {
                1
            } else {
                assert_eq!(sym, s.zero, "bit {led_bit}");
                0
            };
            out[led_bit / 8] |= v << (7 - led_bit % 8);
        }
        out
    }

    #[test]
    fn every_encoding_round_trips_in_grb_order() {
        for s in Symbols::ALL {
            for rgb in [
                Rgb::new(255, 0, 0),
                Rgb::new(0, 255, 0),
                Rgb::new(0, 0, 255),
                Rgb::new(0x28, 0x81, 0x7e),
            ] {
                let mut out = [0u8; PIXEL_MAX];
                let n = encode_pixel(rgb, s, &mut out);
                assert_eq!(n, s.pixel_bytes());
                assert_eq!(decode(&out[..n], s), [rgb.g, rgb.r, rgb.b], "{s:?} {rgb:?}");
                assert!(out[n..].iter().all(|&b| b == 0), "nothing after the pixel");
            }
        }
    }

    #[test]
    fn sizes_and_the_original_encoding() {
        assert_eq!(Symbols::LONG_ONE.pixel_bytes(), 15);
        assert_eq!(Symbols::IN_SPEC.pixel_bytes(), 12);
        assert_eq!(Symbols::SHORT_ONE.pixel_bytes(), 15);
        // The bytes the full firmware's encoder made before it moved to IN_SPEC, for green 0: 10000 x 8.
        let mut out = [0u8; PIXEL_MAX];
        encode_pixel(Rgb::new(0, 0, 0), Symbols::LONG_ONE, &mut out);
        assert_eq!(&out[..5], &[0x84, 0x21, 0x08, 0x42, 0x10]);
        // The image's depth encoding is the full firmware's: 1000 x 8 for green 0.
        assert_eq!(steno_leds::encode::SYMBOLS, Symbols::IN_SPEC);
        encode_pixel(Rgb::new(0, 0, 0), Symbols::IN_SPEC, &mut out);
        assert_eq!(&out[..4], &[0x88; 4]);
    }

    #[test]
    fn in_spec_times_are_within_the_datasheet() {
        // 296.3 ns per SPI bit; datasheet: T0H 150-450, T1H 450-750, T0L 750-1050, T1L 450-750.
        let ns = |n: u32| n * 2963 / 10;
        let s = Symbols::IN_SPEC;
        let highs = |p: u8| (p << (8 - s.bits)).leading_ones();
        let (t0h, t1h) = (ns(highs(s.zero)), ns(highs(s.one)));
        let (t0l, t1l) = (ns(u32::from(s.bits)) - t0h, ns(u32::from(s.bits)) - t1h);
        assert!((150..=450).contains(&t0h), "{t0h}");
        assert!((450..=750).contains(&t1h), "{t1h}");
        assert!((750..=1050).contains(&t0l), "{t0l}");
        assert!((450..=750).contains(&t1l), "{t1l}");
    }
}
