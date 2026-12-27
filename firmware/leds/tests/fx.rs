//! The ambient effects (`steno_leds::fx`): the sine table, the pastel wheel, wave, aurora and ripples.

#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::many_single_char_names
)]

use steno_leds::NUM_LEDS;
use steno_leds::color::Rgb;
use steno_leds::fx::*;

/// 13 x 6 keys at the 19.29 mm pitch, tenths of a mm (the shape of the board; the real table is `ledmap::LED_POS`).
fn grid() -> Vec<Pos> {
    (0..NUM_LEDS)
        .map(|i| Pos::new((96 + (i % 13) * 193) as u16, (96 + (i / 13) * 193) as u16))
        .collect()
}

/// One 16 ms frame step, as the firmware renders.
const FRAME_MS: u32 = 16;

fn max_step(a: Rgb, b: Rgb) -> u8 {
    a.r.abs_diff(b.r)
        .max(a.g.abs_diff(b.g))
        .max(a.b.abs_diff(b.b))
}

fn peak(c: Rgb) -> u8 {
    c.r.max(c.g).max(c.b)
}

#[test]
fn sine_table_is_the_formula() {
    for (i, &v) in SIN_TABLE.iter().enumerate() {
        let want = ((i as f64) * std::f64::consts::TAU / 256.0).sin() * 32767.0;
        assert!(
            (f64::from(v) - want).abs() <= 1.0,
            "entry {i}: {v} vs {want}"
        );
    }
    assert_eq!(sin16(0), 0);
    assert_eq!(sin16(16384), 32767);
    assert_eq!(sin16(32768), 0);
    assert_eq!(sin16(49152), -32767);
    assert_eq!(cos16(0), 32767);
    // interpolated values stay within the table's error of the true sine
    for ph in (0..=u16::MAX).step_by(97) {
        let want = (f64::from(ph) * std::f64::consts::TAU / 65536.0).sin() * 32767.0;
        assert!((f64::from(sin16(ph)) - want).abs() < 6.0, "{ph}");
    }
}

#[test]
fn isqrt_is_the_floor_root() {
    for v in (0..3_000_000u32)
        .step_by(7)
        .chain([u32::MAX, 1 << 30, 4, 3, 1, 0])
    {
        let r = isqrt(v);
        assert!(u64::from(r) * u64::from(r) <= u64::from(v), "{v}");
        assert!(u64::from(r + 1) * u64::from(r + 1) > u64::from(v), "{v}");
    }
}

#[test]
fn time_phase_turns_once_per_period_with_no_jump_at_the_wrap() {
    assert_eq!(time_phase(0, 12_000), 0);
    assert_eq!(time_phase(6_000, 12_000), 32768);
    assert_eq!(time_phase(12_000, 12_000), 0);
    // just before the period ends the phase is just short of a full turn: no jump at the wrap
    let before = time_phase(11_999, 12_000);
    assert!(u16::MAX - before < 8, "{before}");
}

#[test]
fn the_pastel_wheel_stays_in_the_band_and_never_dark() {
    for value in [255u8, 220, 180, 160, 120, 80] {
        for hue in (0..=u16::MAX).step_by(64) {
            let c = pastel(hue, value);
            let s = saturation_pct(c);
            assert!(
                (SAT_MIN_PCT..=SAT_MAX_PCT).contains(&s),
                "hue {hue} value {value}: {c:?} saturation {s} %"
            );
            assert!(c.r.min(c.g).min(c.b) > 0, "no channel off: {c:?}");
            // the brightest channel is 190..220 of the wheel's 220: 86-100 % of the value
            let (pk, v) = (u32::from(peak(c)), u32::from(value));
            assert!(pk <= v && pk * 100 + 100 >= v * 86, "{c:?} {value}");
        }
    }
    // the three primaries' places on the wheel
    let red = pastel(0, 255);
    assert!(red.r > red.g && red.r > red.b && red.g == red.b, "{red:?}");
    let green = pastel(21845, 255);
    assert!(green.g > green.r && green.g > green.b, "{green:?}");
    let blue = pastel(43690, 255);
    assert!(blue.b > blue.r && blue.b > blue.g, "{blue:?}");
    assert_eq!(pastel(1234, 0), Rgb::BLACK);
}

#[test]
fn wave_and_aurora_are_deterministic() {
    let g = grid();
    for t in [0u32, 1, 16, 4_321, 59_999, 1_000_000, u32::MAX] {
        for &p in &g {
            assert_eq!(wave(p, t), wave(p, t));
            assert_eq!(aurora(p, t), aurora(p, t));
        }
    }
    // pinned: a change to the maths shows here (update on purpose, with a look at the board)
    let sum = |f: fn(Pos, u32) -> Rgb, t: u32| -> u32 {
        g.iter()
            .map(|&p| {
                let c = f(p, t);
                u32::from(c.r) + 3 * u32::from(c.g) + 7 * u32::from(c.b)
            })
            .sum()
    };
    assert_eq!(sum(wave, 10_000), WAVE_SUM_10S);
    assert_eq!(sum(aurora, 10_000), AURORA_SUM_10S);
}

const WAVE_SUM_10S: u32 = 154_329;
const AURORA_SUM_10S: u32 = 118_719;

/// Every LED of the grid, every 16 ms frame for `secs`: pastel, never dark, small steps from frame to frame.
fn check_ambient(
    f: fn(Pos, u32) -> Rgb,
    secs: u32,
    min_peak: u8,
    max_frame_step: u8,
) -> (u8, u8, u8) {
    let g = grid();
    let mut prev: Vec<Rgb> = g.iter().map(|&p| f(p, 0)).collect();
    let (mut worst_step, mut lo, mut hi) = (0u8, 255u8, 0u8);
    let mut t = 0;
    while t < secs * 1000 {
        t += FRAME_MS;
        for (i, &p) in g.iter().enumerate() {
            let c = f(p, t);
            let s = saturation_pct(c);
            assert!(
                (SAT_MIN_PCT..=SAT_MAX_PCT).contains(&s),
                "LED {i} at {t} ms: {c:?} {s} %"
            );
            assert!(peak(c) >= min_peak, "LED {i} at {t} ms: {c:?} too dim");
            assert!(c.r.min(c.g).min(c.b) > 0, "LED {i} at {t} ms: {c:?}");
            let step = max_step(prev[i], c);
            assert!(
                step <= max_frame_step,
                "LED {i} at {t} ms: {:?} -> {c:?}",
                prev[i]
            );
            worst_step = worst_step.max(step);
            lo = lo.min(peak(c));
            hi = hi.max(peak(c));
            prev[i] = c;
        }
    }
    (worst_step, lo, hi)
}

#[test]
fn the_wave_is_pastel_never_dark_and_smooth() {
    let (step, lo, hi) = check_ambient(wave, 30, 218, 2);
    println!("wave: worst step per frame {step}, peak channel {lo}..{hi}");
    // the wave keeps its value: only the hue moves (the wheel's brightest channel itself goes 86-100 %)
    assert!(hi == 255 && lo >= 218, "{lo}..{hi}");
}

#[test]
fn the_aurora_is_pastel_never_dark_smooth_and_swells_gently() {
    let (step, lo, hi) = check_ambient(aurora, 60, 140, 4);
    println!("aurora: worst step per frame {step}, peak channel {lo}..{hi}");
    // a visible but gentle swell: the dimmest is about two thirds of the brightest
    assert!(hi >= 245 && lo <= 160, "{lo}..{hi}");
}

#[test]
fn the_wave_travels_and_every_led_goes_round_the_wheel() {
    let g = grid();
    // at one moment the board shows a spread of hues (the wave is across it, not a flat colour) ...
    let now: Vec<u16> = g.iter().map(|&p| wave_hue(p, 5_000)).collect();
    let left = now[0];
    let right = now[12];
    let spread = left.wrapping_sub(right);
    assert!(
        (20_000..60_000).contains(&spread),
        "spread across a row {spread}"
    );
    // ... and the band moves: a key one pitch to the right shows the colour its left neighbour had a moment ago
    let dt = (193 * WAVE_KX * WAVE_PERIOD_MS).div_ceil(TURN);
    let lag = wave_hue(g[1], 5_000 + dt).wrapping_sub(wave_hue(g[0], 5_000));
    assert!(!(64..=u16::MAX - 64).contains(&lag), "lag {lag}");
    // every LED sees red, green and blue lead in one period
    for &p in &g {
        let mut seen = [false; 3];
        for t in (0..WAVE_PERIOD_MS).step_by(50) {
            let c = wave(p, t);
            let lead = if c.r >= c.g && c.r >= c.b {
                0
            } else if c.g >= c.b {
                1
            } else {
                2
            };
            seen[lead] = true;
        }
        assert_eq!(seen, [true; 3], "{p:?}");
    }
}

#[test]
fn the_aurora_differs_across_the_board_and_over_time() {
    let g = grid();
    let a: Vec<Rgb> = g.iter().map(|&p| aurora(p, 20_000)).collect();
    let distinct = a
        .iter()
        .enumerate()
        .filter(|(i, c)| a[..*i].iter().all(|o| o != *c))
        .count();
    assert!(distinct > NUM_LEDS / 2, "{distinct} distinct colours");
    let later: Vec<Rgb> = g.iter().map(|&p| aurora(p, 25_000)).collect();
    assert!(a.iter().zip(&later).filter(|(x, y)| x != y).count() > NUM_LEDS * 9 / 10);
}

#[test]
fn a_ripple_starts_at_its_key_and_grows_out() {
    let g = grid();
    let origin = g[13 * 2 + 6]; // row 3, the middle column
    let mut r = Ripples::new();
    assert_eq!(r.live(0), 0);
    assert!(
        g.iter().all(|&p| r.level(p, 0) == 0),
        "no ring before a press"
    );
    r.start(origin, 1000);
    assert_eq!(r.live(1000), 1);
    // at the start the ring is the key itself
    assert_eq!(r.level(origin, 1000), 255);
    let strongest = g.iter().map(|&p| r.level(p, 1000)).max().unwrap();
    assert_eq!(strongest, 255);
    assert!(
        g.iter()
            .filter(|&&p| p != origin)
            .all(|&p| r.level(p, 1000) < 255),
        "only the pressed key at full"
    );
    // two pitches out (38.6 mm) the ring arrives after about 257 ms; by then the key itself is dark again
    let two = g[13 * 2 + 8];
    let at = 1000 + 386 * 2 / RIPPLE_SPEED_X2;
    assert!(r.level(two, at) > 200, "{}", r.level(two, at));
    assert_eq!(r.level(origin, at), 0);
    assert!(r.level(two, 1000) == 0, "not yet there at the start");
    // the ring fades as it grows, and is gone after its life
    let near = r.level(origin, 1000);
    let far = r.level(g[13 * 2 + 12], 1000 + 6 * 193 * 2 / RIPPLE_SPEED_X2);
    assert!(far < near && far > 0, "{near} {far}");
    assert!(g.iter().all(|&p| r.level(p, 1000 + RIPPLE_LIFE_MS) == 0));
    assert_eq!(r.live(1000 + RIPPLE_LIFE_MS), 0);
}

#[test]
fn a_ripple_rises_and_falls_smoothly_at_every_key() {
    let g = grid();
    let mut r = Ripples::new();
    r.start(g[0], 0);
    for &p in &g {
        let mut prev = r.level(p, 0);
        for t in (FRAME_MS..RIPPLE_LIFE_MS + FRAME_MS).step_by(FRAME_MS as usize) {
            let l = r.level(p, t);
            // a 16 mm half-width ring moving 2.4 mm a frame: no LED jumps by more than about a fifth of full
            assert!(l.abs_diff(prev) <= 60, "{p:?} at {t}: {prev} -> {l}");
            prev = l;
        }
    }
}

#[test]
fn more_presses_than_rings_reuse_the_oldest() {
    let g = grid();
    let mut r = Ripples::new();
    for (i, &p) in g.iter().take(RIPPLES + 1).enumerate() {
        r.start(p, 100 + i as u32);
    }
    assert_eq!(r.live(100 + RIPPLES as u32), RIPPLES);
    // the first ring (at g[0], t = 100) was replaced by the last one
    let t = 100 + RIPPLES as u32;
    assert_eq!(r.level(g[RIPPLES], t), 255);
    assert!(r.level(g[0], t) < 255);
    r.clear();
    assert_eq!(r.live(t), 0);
}
