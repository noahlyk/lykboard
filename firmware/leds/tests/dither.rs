//! Temporal dithering (`steno_leds::dither`): error bounds, the average light against the setting, hue, the current
//! cap on every dithered frame, and the frame timing.

#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::needless_range_loop
)]

use steno_leds::NUM_LEDS;
use steno_leds::color::{Frame, Frame16, Rgb, Rgb16};
use steno_leds::config::{DEFAULT_COLORS, LedConfig};
use steno_leds::dither::{
    self, Dither, EFFECTIVE_BITS, FRAME_MS, FRAMES_PER_CONTENT, RATE_HZ, SLOWEST_FLICKER_DHZ,
    STEPS, fractional, peak, quantize,
};
use steno_leds::encode::{frame_len, spi_hz, wire_us};
use steno_leds::gamma::{self, LINEAR, LINEAR_ONE};
use steno_leds::power::{self, MAX_TOTAL_MA};
use steno_leds::steno_look::{IDLE_LEVEL, NUMBER_LEVEL, PALETTE};

/// The colours the looks use, and some at their resting levels.
fn colours() -> Vec<Rgb> {
    let mut v: Vec<Rgb> = DEFAULT_COLORS.to_vec();
    v.extend(PALETTE);
    v.extend(PALETTE.iter().map(|c| c.scale(IDLE_LEVEL)));
    v.extend(PALETTE.iter().map(|c| c.scale(NUMBER_LEVEL)));
    v.extend([Rgb::WHITE, Rgb::new(255, 120, 0), Rgb::new(0, 200, 255)]);
    v
}

/// `n` dithered frames of `target` (a fresh dither); every frame.
fn frames(target: &Frame16, n: usize) -> Vec<Frame> {
    let mut d = Dither::new();
    (0..n)
        .map(|_| {
            let mut f = Frame::BLACK;
            d.step(target, &mut f, 0, NUM_LEDS);
            f
        })
        .collect()
}

/// One channel's sequence of counts for a sequence of targets (LED 0, red).
fn run(values: &[u16]) -> Vec<u8> {
    let mut d = Dither::new();
    values
        .iter()
        .map(|&v| {
            let mut t = Frame16::BLACK;
            t.0[0].r = v;
            let mut f = Frame::BLACK;
            d.step(&t, &mut f, 0, 1);
            f.0[0].r
        })
        .collect()
}

#[test]
fn the_grid_is_a_quarter_count_and_the_peak_is_the_count_above() {
    assert_eq!(STEPS, 4);
    assert_eq!(EFFECTIVE_BITS, 10);
    for v in 0..=Rgb16::MAX {
        let q = quantize(v);
        // the nearest quarter
        assert!(
            (f64::from(q) / 4.0 - f64::from(v) / 256.0).abs() <= 0.125 + 1e-9,
            "{v}"
        );
        assert!(
            u32::from(peak(v)) <= u32::from(v).div_ceil(256),
            "{v}: never past the count above"
        );
        assert!(u32::from(peak(v)) * 4 >= u32::from(q));
        assert_eq!(fractional(v), !q.is_multiple_of(4));
    }
    assert_eq!(quantize(Rgb16::MAX), 1020);
    assert_eq!(peak(Rgb16::MAX), 255);
}

/// The dither shows only the two counts around the value, and what it has shown never strays a whole count from what
/// was asked: for a steady value or one that keeps changing (a glide), at every frame.
#[test]
fn the_dither_error_stays_under_one_count() {
    let mut seqs: Vec<Vec<u16>> = (0..=1024u16).step_by(7).map(|v| vec![v; 64]).collect();
    // a glide up and down, a saw, a value that jumps between two levels every frame
    seqs.push((0..2000).map(|i| (i * 13 % 3000) as u16).collect());
    seqs.push((0..2000).map(|i| 4000 - (i * 2) as u16).collect());
    seqs.push(
        (0..400)
            .map(|i| if i % 2 == 0 { 300 } else { 1100 })
            .collect(),
    );
    seqs.push(vec![Rgb16::MAX; 32]);
    for s in &seqs {
        let out = run(s);
        let (mut want, mut got) = (0i64, 0i64);
        for (&v, &o) in s.iter().zip(&out) {
            let q = i64::from(quantize(v));
            let n = q / 4;
            let up = if q % 4 == 0 { n } else { n + 1 };
            assert!(i64::from(o) == n || i64::from(o) == up, "{v}: {o}");
            want += q;
            got += i64::from(o) * 4;
            assert!((got - want).abs() < 4, "{v}: {got} vs {want} quarters");
        }
    }
}

/// A steady value is exact over every run of `STEPS` frames, and repeats with that period at the longest: the
/// slowest flicker component is `RATE_HZ / STEPS`.
#[test]
fn a_steady_value_is_exact_every_four_frames() {
    for v in 0..=Rgb16::MAX {
        let out = run(&[v; 12]);
        for w in out.windows(usize::from(STEPS)) {
            let sum: u32 = w.iter().map(|&o| u32::from(o)).sum();
            assert_eq!(sum, u32::from(quantize(v)), "{v}: {out:?}");
        }
        assert_eq!(out[..4], out[4..8], "{v}: period 4");
    }
}

/// The light (the average of the dithered frames, every channel) never falls as the brightness rises, for every
/// colour the looks use, at every 1/256 step of the scale; and it rises in many more steps than 8 bits allow.
#[test]
fn the_average_light_rises_with_the_setting() {
    let top = u32::from(LedConfig::MAX_BRIGHTNESS) << 8;
    for c in colours() {
        let mut last = 0u32;
        let (mut levels16, mut levels8) = (0, 0);
        let mut last8 = 0u32;
        for level in 1..=top {
            let v = gamma::scale_lit16(c, level as u16);
            let light: u32 = v.channels().iter().map(|&x| u32::from(quantize(x))).sum();
            assert!(light >= last, "{c:?} at {level}: {light} < {last}");
            levels16 += u32::from(light != last);
            last = light;
            let r = v.rounded();
            let l8 = u32::from(r.r) + u32::from(r.g) + u32::from(r.b);
            levels8 += u32::from(l8 != last8);
            last8 = l8;
        }
        // (a colour that spends the range at the floor has nothing to gain)
        assert!(
            levels16 >= levels8,
            "{c:?}: {levels16} steps against {levels8}"
        );
        if levels8 >= 4 {
            assert!(
                levels16 >= levels8 * 2,
                "{c:?}: {levels16} steps against {levels8}"
            );
        }
    }
    // and the dither's own average over its period is that light
    for c in colours() {
        for level in (1..=top).step_by(97) {
            let mut t = Frame16::BLACK;
            t.0[5] = gamma::scale_lit16(c, level as u16);
            let f = frames(&t, usize::from(STEPS));
            for (ch, v) in t.0[5].channels().into_iter().enumerate() {
                let sum: u32 = f.iter().map(|f| u32::from(f.0[5].to_bytes()[ch])).sum();
                assert_eq!(sum, u32::from(quantize(v)), "{c:?} at {level}");
            }
        }
    }
}

fn ideal(v: u8, level: u32) -> f64 {
    let k = f64::from(gamma::linear_of_level(level as u16)) / f64::from(LINEAR_ONE);
    f64::from(LINEAR[v as usize]) / f64::from(LINEAR_ONE) * k * 255.0
}

/// No hue drift: above the floor every channel's average is the exact value within an eighth of a count (8 bits alone:
/// half a count, which at the steno look's resting levels of 1-5 counts is most of the colour), so the channels keep
/// their shares as the light dims; at the floor the colour is its share of one count on the strongest channel.
#[test]
fn the_dithered_colour_keeps_its_hue() {
    let top = u32::from(LedConfig::MAX_BRIGHTNESS) << 8;
    let mut worst = 0.0f64;
    for c in colours() {
        for level in (1..=top).step_by(29) {
            let v = gamma::scale_lit16(c, level as u16);
            let want = [ideal(c.r, level), ideal(c.g, level), ideal(c.b, level)];
            let max = want.iter().copied().fold(0.0, f64::max);
            for (ch, (&w, x)) in want.iter().zip(v.channels()).enumerate() {
                let avg = f64::from(quantize(x)) / 4.0;
                if max * 256.0 < 255.5 {
                    // the floor: the strongest at one count, the others at their share of it (in linear light)
                    let l = |v: u8| f64::from(LINEAR[v as usize]);
                    let share = l(c.to_bytes()[ch]) / l(c.r).max(l(c.g)).max(l(c.b));
                    let _ = w;
                    assert!(
                        (avg - share).abs() <= 0.125 + 1e-6,
                        "{c:?} {level} ch {ch}: {avg} {share}"
                    );
                } else {
                    let e = (avg - w).abs();
                    worst = worst.max(e);
                    // a quarter's half, plus the 1/256 rounding before it
                    assert!(e <= 0.13, "{c:?} {level} ch {ch}: {avg} want {w}");
                }
            }
        }
    }
    assert!(worst > 0.1, "the test reaches the grid's limit: {worst}");
}

/// The dimmest step does not flicker: every frame of a colour held at the floor is the same, and never dark.
#[test]
fn the_floor_is_steady_and_lit() {
    for c in colours() {
        let mut t = Frame16::BLACK;
        t.0.fill(gamma::scale_lit16(c, 1));
        assert_eq!(
            t.0[0].max(),
            256,
            "{c:?}: one count on the strongest channel"
        );
        let f = frames(&t, 16);
        for i in 0..NUM_LEDS {
            let main = (0..3).max_by_key(|&ch| t.0[i].channels()[ch]).unwrap();
            for fr in &f {
                assert_eq!(fr.0[i].to_bytes()[main], 1, "{c:?}");
            }
        }
    }
}

/// The cap holds for every dithered frame, not only their average: white everywhere at the top, the looks' colours,
/// a few keys bright on a dim board, at every cap the settings allow; and the cap does not throw much light away.
#[test]
fn the_cap_holds_for_every_dithered_frame() {
    let top = (u16::from(LedConfig::MAX_BRIGHTNESS)) << 8;
    let mut cases: Vec<Frame16> = Vec::new();
    for c in colours() {
        let mut f = Frame16::BLACK;
        f.0.fill(gamma::scale_lit16(c, top));
        cases.push(f);
        let mut g = Frame16::BLACK;
        for i in 0..NUM_LEDS {
            g.0[i] = gamma::scale_lit16(c.scale((i * 255 / NUM_LEDS) as u8), 255 << 8);
        }
        cases.push(g);
    }
    let mut dim = Frame16::BLACK;
    dim.0
        .fill(gamma::scale_lit16(PALETTE[0].scale(IDLE_LEVEL), top));
    for i in 0..12 {
        dim.0[i * 6] = gamma::scale_lit16(Rgb::WHITE, 255 << 8);
    }
    cases.push(dim);
    for cap in [20, 40, 80, 100, MAX_TOTAL_MA, 250] {
        for f in &cases {
            let mut f = *f;
            let k = power::limit16(&mut f, cap);
            let load = power::range_load(&f, 0, NUM_LEDS);
            let cap = cap.min(MAX_TOTAL_MA);
            if cap * 1000 < power::idle_ma() * 1000 {
                // under what the chips take with every LED off: nothing can be lit
                assert_eq!((k, load.units), (0, 0));
                continue;
            }
            assert!(
                load.peak_ua() <= cap * 1000,
                "peak {} over {cap}",
                load.peak_ua()
            );
            for out in frames(&f, 16) {
                assert!(
                    power::frame_ma(&out) <= cap,
                    "{} over {cap}",
                    power::frame_ma(&out)
                );
            }
            if k < power::FULL && cap > 50 {
                // capped: the average uses most of the room
                assert!(
                    load.average_ua() * 10 >= cap * 1000 * 7,
                    "{} of {cap}",
                    load.average_ua()
                );
            }
        }
    }
}

/// The timing the firmware's LED task runs on: one dithered frame every 4 ms (250 Hz), a frame on the wire is
/// 2.59 ms, so it fits with 1.4 ms to spare for the slices; the content changes every 16 ms as before; the slowest
/// flicker component the dither adds is 62.5 Hz.
#[test]
fn the_frame_timing_fits() {
    let hz = spi_hz(108_000_000).unwrap();
    let wire = wire_us(frame_len(NUM_LEDS), hz);
    assert_eq!(wire, 2594);
    assert_eq!(RATE_HZ, 250);
    assert_eq!(FRAME_MS * FRAMES_PER_CONTENT, 16);
    assert!(wire + 1000 <= FRAME_MS * 1000, "{wire} us");
    assert_eq!(SLOWEST_FLICKER_DHZ, 625);
    // the SPI line is busy this share of the time with the dither on (62 Hz before: 16 %)
    assert_eq!(wire * 100 / (FRAME_MS * 1000), 64);
    // 3 bits would go under 40 Hz: that is why it is 2
    let eighths_dhz = 10_000 / (FRAME_MS * 8);
    assert_eq!((eighths_dhz, dither::FRAC_BITS), (312, 2));
}
