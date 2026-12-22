//! The one-key proof-of-concept logic on the host.

// Test arithmetic on small known values: the casts cannot truncate.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::range_plus_one
)]

use steno_leds::color::Rgb;
use steno_poc::{ADC_MAX, LINE_MAX, Phase, Poc, SupplyGuard, Tuning, depth_colour, format_line};

const T: Tuning = Tuning::POC;
const BLUE: Rgb = Rgb::new(0, 0, 40);

/// A `Poc` with a quiet baseline around `rest` (+-3 counts, so 6 peak to peak), and the time it is in `Idle` from.
fn at_rest(rest: u16) -> (Poc, u32) {
    let mut p = Poc::new(T);
    let mut t = 1000;
    let end = t + T.startup_ms + T.baseline_ms + 1;
    while t < end {
        let wiggle = [0, 3, 0, -3][(t % 4) as usize];
        p.update((rest as i32 + wiggle) as u16, t);
        t += 1;
    }
    assert_eq!(p.phase(), Phase::Idle);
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

#[test]
fn startup_and_baseline_show_nothing_then_rest_and_noise_are_measured() {
    let mut p = Poc::new(T);
    for t in 0..(T.startup_ms + T.baseline_ms) {
        let wiggle = [0, 3, 0, -3][(t % 4) as usize];
        let c = p.update((2000 + wiggle) as u16, t);
        assert_eq!(c, Rgb::BLACK, "LED off at {t} ms");
    }
    assert_eq!(p.phase(), Phase::Baseline);
    p.update(2000, T.startup_ms + T.baseline_ms);
    assert_eq!(p.phase(), Phase::Idle);
    assert_eq!(p.rest(), 2000);
    assert_eq!(p.noise(), 6);
    // 4 x 6 = 24 = the floor
    assert_eq!(p.threshold(), 24);
    assert_eq!(p.release_threshold(), 12);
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
    assert_eq!(p.phase(), Phase::Idle);
    assert_eq!(p.rest(), 1500);
    assert_eq!(p.noise(), 0);
}

#[test]
fn threshold_follows_the_measured_noise() {
    let mut p = Poc::new(T);
    for t in 0..(T.startup_ms + T.baseline_ms + 1) {
        let v = if t % 2 == 0 { 2040 } else { 2060 }; // 20 peak to peak
        p.update(v, t);
    }
    assert_eq!(p.noise(), 20);
    assert_eq!(p.threshold(), 80);
    assert_eq!(p.release_threshold(), 40);
}

#[test]
fn blink_is_half_a_second_on_half_a_second_off() {
    let (mut p, t0) = at_rest(2048);
    // Idle began at t0 - 1 (the sample that finished the baseline): measure from there
    let begin = t0 - 1;
    for dt in 0..3000u32 {
        let c = p.update(2048, begin + dt);
        let expect = if dt % 1000 < 500 { BLUE } else { Rgb::BLACK };
        assert_eq!(c, expect, "dt {dt}");
    }
}

#[test]
fn depth_colour_runs_red_yellow_green() {
    assert_eq!(depth_colour(0, 300), Rgb::new(255, 0, 0));
    assert_eq!(depth_colour(150, 300), Rgb::new(255, 255, 0));
    assert_eq!(depth_colour(300, 300), Rgb::new(0, 255, 0));
    assert_eq!(
        depth_colour(5000, 300),
        Rgb::new(0, 255, 0),
        "past the span stays green"
    );
    assert_eq!(
        depth_colour(10, 0),
        Rgb::new(0, 255, 0),
        "a zero span cannot divide"
    );
    // monotonic: red falls and green rises, never both moving the wrong way
    let mut prev = depth_colour(0, 300);
    for d in 1..=300 {
        let c = depth_colour(d, 300);
        assert!(c.g >= prev.g && c.r <= prev.r, "{d}: {prev:?} -> {c:?}");
        assert!(c.g == 255 || c.r == 255, "one channel is always full");
        prev = c;
    }
}

#[test]
fn pressing_shows_red_then_yellow_then_green_at_brightness_cap() {
    let (mut p, t) = at_rest(2048);
    // 25 counts: just over the threshold of 24, barely pressed: nearly red
    let (c, t) = hold(&mut p, 2048 + 25, t, 3);
    assert_eq!(p.phase(), Phase::Active);
    assert_eq!(c.b, 0);
    assert_eq!(
        c,
        Rgb::new(40, 7, 0),
        "25 of 300 counts: 42 of 510 along the ramp"
    );
    // the min span is 300: half of it is yellow
    let (c, t) = hold(&mut p, 2048 + 150, t, 3);
    assert_eq!(c, Rgb::new(40, 40, 0));
    // the full span is green
    let (c, _) = hold(&mut p, 2048 + 300, t, 3);
    assert_eq!(c, Rgb::new(0, 40, 0));
}

#[test]
fn auto_range_follows_the_largest_deflection_seen() {
    let (mut p, t) = at_rest(2048);
    assert_eq!(p.span(), 300);
    let (c, t) = hold(&mut p, 2048 + 1200, t, 3);
    assert_eq!(p.span(), 1200);
    assert_eq!(c, Rgb::new(0, 40, 0), "the deepest press seen is green");
    // later a half-depth press is yellow against the larger span
    let (c, _) = hold(&mut p, 2048 + 600, t, 3);
    assert_eq!(c, Rgb::new(40, 40, 0));
}

#[test]
fn inverted_polarity_works_the_same() {
    let (mut p, t) = at_rest(2048);
    let (c, t) = hold(&mut p, 2048 - 30, t, 3);
    assert_eq!(p.phase(), Phase::Active);
    assert_eq!(p.deviation(), -30);
    assert_eq!(c.r, 40);
    let (c, t) = hold(&mut p, 2048 - 150, t, 3);
    assert_eq!(c, Rgb::new(40, 40, 0));
    let (c, _) = hold(&mut p, 2048 - 400, t, 3);
    assert_eq!(c, Rgb::new(0, 40, 0));
}

#[test]
fn a_noisy_rest_does_not_trigger() {
    // 40 counts peak to peak at rest: threshold 160. The same noise afterwards must stay blue / off.
    let mut p = Poc::new(T);
    let mut t = 0;
    let noise = |t: u32| -> u16 { [2028, 2068, 2048, 2038, 2058, 2033, 2063][(t % 7) as usize] };
    while t < T.startup_ms + T.baseline_ms + 1 {
        p.update(noise(t), t);
        t += 1;
    }
    assert_eq!(p.phase(), Phase::Idle);
    assert_eq!(p.noise(), 40);
    assert_eq!(p.threshold(), 160);
    for _ in 0..20_000 {
        let c = p.update(noise(t), t);
        assert!(c == BLUE || c == Rgb::BLACK, "{c:?} at {t}");
        assert_eq!(p.phase(), Phase::Idle);
        t += 1;
    }
}

#[test]
fn motion_then_stillness_returns_to_the_blue_blink() {
    let (mut p, t) = at_rest(2048);
    let (_, t) = hold(&mut p, 2048 + 200, t, 50);
    assert_eq!(p.phase(), Phase::Active);
    // still deflected (held down): stays on the depth colour for as long as it is held
    let (c, t) = hold(&mut p, 2048 + 200, t, 5000);
    assert_eq!(p.phase(), Phase::Active);
    assert!(c.g > 0 && c.b == 0);
    // released: back at rest, but only after `still_ms` of stillness
    let back = t;
    let (_, t) = hold(&mut p, 2048, t, T.still_ms);
    assert_eq!(
        p.phase(),
        Phase::Active,
        "not still long enough (299 ms of it)"
    );
    let (c, t) = hold(&mut p, 2048, t, 1);
    assert_eq!(p.phase(), Phase::Idle);
    assert_eq!(
        t - back,
        T.still_ms + 1,
        "the sample 300 ms after the first quiet one"
    );
    assert_eq!(c, BLUE, "the blink restarts with the on phase");
    // and the blink keeps going
    let (c, _) = hold(&mut p, 2048, t, 500);
    assert_eq!(c, Rgb::BLACK);
}

#[test]
fn between_release_and_start_threshold_is_hysteresis() {
    let (mut p, t) = at_rest(2048);
    assert_eq!((p.threshold(), p.release_threshold()), (24, 12));
    let (_, t) = hold(&mut p, 2048 + 30, t, 5);
    assert_eq!(p.phase(), Phase::Active);
    // 20 counts is under the start threshold but over the release one: stays active forever
    let (_, t) = hold(&mut p, 2048 + 20, t, 5000);
    assert_eq!(p.phase(), Phase::Active);
    // flicker above the release threshold restarts the stillness timer
    let (_, t) = hold(&mut p, 2048 + 5, t, T.still_ms - 10);
    let (_, t) = hold(&mut p, 2048 + 20, t, 1);
    let (_, t) = hold(&mut p, 2048 + 5, t, T.still_ms);
    assert_eq!(p.phase(), Phase::Active);
    let (_, _) = hold(&mut p, 2048 + 5, t, 1);
    assert_eq!(p.phase(), Phase::Idle);
}

#[test]
fn adc_clipping_at_both_ends_is_a_full_press_not_an_overflow() {
    let (mut p, t) = at_rest(2048);
    let (c, t) = hold(&mut p, 0, t, 3);
    assert_eq!(c, Rgb::new(0, 40, 0));
    assert_eq!(p.deviation(), -2048);
    assert_eq!(p.span(), 2048);
    let (c, t) = hold(&mut p, ADC_MAX, t, 3);
    assert_eq!(
        c,
        Rgb::new(0, 40, 0),
        "2047 of a span of 2048 is green (red is 1 of 255, under one step at the cap)"
    );
    // a value over 12 bits (a bad read) is clamped, not wrapped
    let (c, _) = hold(&mut p, 65_535, t, 3);
    assert_eq!(p.deviation(), 2047);
    assert_eq!(c, Rgb::new(0, 40, 0));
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
        let begin = t - 1;
        // white blink at the cap, 100 ms on / 100 ms off
        for dt in 0..T.retry_ms - 1 {
            let c = p.update(rail, begin + dt);
            let expect = if dt % 200 < 100 {
                Rgb::new(40, 40, 40)
            } else {
                Rgb::BLACK
            };
            assert_eq!(c, expect, "rest {rail} dt {dt}");
        }
        // retry: measures again, now with a healthy sensor
        let t = begin + T.retry_ms;
        let mut t2 = t;
        while t2 < t + T.baseline_ms + 1 {
            p.update(2048, t2);
            t2 += 1;
        }
        assert_eq!(p.phase(), Phase::Idle);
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
}

#[test]
fn the_clock_may_wrap() {
    let mut p = Poc::new(T);
    let mut t = u32::MAX - 300;
    for _ in 0..(T.startup_ms + T.baseline_ms + 2) {
        p.update(2048, t);
        t = t.wrapping_add(1);
    }
    assert_eq!(p.phase(), Phase::Idle);
    let (c, _) = hold(&mut p, 2048 + 100, t, 2);
    assert_eq!(p.phase(), Phase::Active);
    assert!(c.g > 0);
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
    let n = format_line(2048, -12, Phase::Idle.letter(), &mut buf);
    assert_eq!(&buf[..n], b"2048 -12 I\r\n");
    let n = format_line(0, 0, Phase::Startup.letter(), &mut buf);
    assert_eq!(&buf[..n], b"0 0 S\r\n");
    let n = format_line(4095, 2047, Phase::Active.letter(), &mut buf);
    assert_eq!(&buf[..n], b"4095 2047 A\r\n");
    let n = format_line(65_535, i32::MIN, Phase::BadRest.letter(), &mut buf);
    assert_eq!(&buf[..n], b"65535 -2147483648 X\r\n");
    assert!(n <= LINE_MAX);
}
