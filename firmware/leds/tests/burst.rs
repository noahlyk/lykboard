//! The current model against the SK6812MINI-E datasheet, and the burst limit (`steno_leds::power::Counts`,
//! `burst_factor`): the worst case of every chip's PWM period starting at the same instant.

#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::needless_range_loop
)]

use steno_leds::NUM_LEDS;
use steno_leds::color::{Frame, Frame16, Rgb, Rgb16};
use steno_leds::dither::Dither;
use steno_leds::power::{
    self, BURST_NC, BURST_SLACK_NC, CHANNEL_UA, Counts, FULL, MAX_TOTAL_MA, PWM_STEP_NS,
    QUIESCENT_UA, SHARE_MA, SWITCH_LIMIT_MA,
};
use steno_leds::steno_look::{IDLE_LEVEL, PALETTE};

fn counts16(f: &Frame16) -> Counts {
    let mut c = Counts::new();
    c.add16(f, 0, NUM_LEDS);
    c
}

fn counts8(f: &Frame) -> Counts {
    let mut c = Counts::new();
    c.add8(f, 0, NUM_LEDS);
    c
}

/// The cap as the firmware applies it: the average and the burst, the smaller factor.
fn cap(f: &mut Frame16, cap_ma: u32) -> u32 {
    let load = power::range_load(f, 0, NUM_LEDS);
    let k = power::factor16(load, cap_ma).min(power::burst_factor(&counts16(f)));
    power::scale16_range(f, 0, NUM_LEDS, k);
    k
}

/// A little xorshift, so the frames are the same every run.
struct Rand(u32);

impl Rand {
    const fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }
}

/// OPSCO SK6812MINI-E Rev 02: 12 mA a channel (section 9, the 12 mA version), IDD 1 mA (section 10), PWM 1.2 kHz.
/// The estimate may only be above those, never under.
#[test]
fn the_estimate_is_at_or_above_the_datasheet() {
    const {
        assert!(CHANNEL_UA >= 12_000);
        assert!(QUIESCENT_UA >= 1_000);
    }
    assert_eq!(power::led_ua(Rgb::WHITE), 40_000);
    // the 76 chips with every channel off
    assert_eq!(power::idle_ma(), 76);
    let mut f = Frame::BLACK;
    assert_eq!(power::frame_ma(&f), 76);
    f.0[0] = Rgb::new(255, 0, 0);
    assert_eq!(power::frame_ma(&f), 89);
    assert_eq!(PWM_STEP_NS, 3255);
}

/// The LEDs' share of the charger's input limit is the cap, and the cap still leaves light over the dark chips.
#[test]
fn the_share_is_the_cap_and_leaves_light() {
    assert_eq!(SHARE_MA, MAX_TOTAL_MA);
    assert_eq!(BURST_NC, 28_000);
    assert!(MAX_TOTAL_MA > power::idle_ma() + 40);
    // a cap under the dark chips draws nothing (`leds set --cap 40` is a black board now)
    let mut f = Frame16::BLACK;
    f.0.fill(Rgb16::from_rgb(Rgb::WHITE));
    power::limit16(&mut f, 40);
    assert!(f.0.iter().all(|c| c.is_black()));
}

#[test]
fn burst_of_simple_frames() {
    // the dark chips: under the share, no burst
    assert_eq!(counts8(&Frame::BLACK).burst_nc(), 0);
    // one white LED: 76 + 39 = 115 mA at the start of the period, still under 120
    let mut f = Frame::BLACK;
    f.0[5] = Rgb::WHITE;
    assert_eq!(counts8(&f).burst_nc(), 0);
    // two white LEDs at full: 154 mA for 255 of 256 steps, 34 mA over the share
    f.0[6] = Rgb::WHITE;
    let want = (34_000u64 * 255 * u64::from(PWM_STEP_NS)).div_ceil(1_000_000) as u32;
    assert_eq!(counts8(&f).burst_nc(), want);
    // a board of white: the load switch's limit holds the instant, the whole period over the share
    let mut w = Frame::BLACK;
    w.fill(Rgb::WHITE);
    let full = (u64::from((SWITCH_LIMIT_MA - SHARE_MA) * 1000) * 255 * u64::from(PWM_STEP_NS))
        .div_ceil(1_000_000) as u32;
    assert_eq!(counts8(&w).burst_nc(), full);
    assert!(full > 8 * BURST_NC);
    // short pulses: every channel of every LED at count 3 is 2 PWM steps... over the share only for 3 steps
    let mut d = Frame::BLACK;
    d.fill(Rgb::new(3, 3, 3));
    let e = counts8(&d).burst_nc();
    assert!(e > 0 && e < BURST_NC / 4, "{e}");
}

/// The resting steno look (every steno key at its resting level, brightness at the top) is not touched by the burst
/// limit: short pulses.
#[test]
fn the_resting_steno_look_is_not_dimmed_by_the_burst_limit() {
    let mut f = Frame16::BLACK;
    for i in 0..40 {
        let c = PALETTE[i % PALETTE.len()].scale(IDLE_LEVEL);
        f.0[i] = steno_leds::gamma::scale_lit16(c, 255 << 8);
    }
    assert_eq!(
        power::burst_factor(&counts16(&f)),
        FULL,
        "{}",
        counts16(&f).burst_nc()
    );
}

/// Every frame the cap lets out, and every dithered frame of it, has its burst under the limit: random frames, random
/// brightness, many lit and few lit.
#[test]
fn capped_frames_keep_every_dithered_burst_under_the_limit() {
    let mut r = Rand(0x1234_5678);
    let mut bursts_ruled = 0;
    for case in 0..600 {
        let mut f = Frame16::BLACK;
        let lit = 1 + (r.next() as usize % NUM_LEDS);
        let top = 1 + r.next() % u32::from(Rgb16::MAX);
        for i in 0..lit {
            let at = r.next() as usize % NUM_LEDS;
            let ch = |r: &mut Rand| (r.next() % top) as u16;
            f.0[at] = Rgb16::new(ch(&mut r), ch(&mut r), ch(&mut r));
            let _ = i;
        }
        let before = counts16(&f);
        let load = power::range_load(&f, 0, NUM_LEDS);
        if power::burst_factor(&before) < power::factor16(load, MAX_TOTAL_MA) {
            bursts_ruled += 1;
        }
        let k = cap(&mut f, MAX_TOTAL_MA);
        let after = counts16(&f);
        assert!(
            after.burst_nc() <= BURST_NC,
            "case {case}: {} nC after k {k}",
            after.burst_nc()
        );
        let mut d = Dither::new();
        for _ in 0..8 {
            let mut out = Frame::BLACK;
            d.step(&f, &mut out, 0, NUM_LEDS);
            assert!(counts8(&out).burst_nc() <= BURST_NC, "case {case}");
            assert!(power::frame_ma(&out) <= MAX_TOTAL_MA, "case {case}");
        }
    }
    // the burst limit really is a second limit, not the average again
    assert!(bursts_ruled > 0, "the burst never ruled");
}

/// The slack covers the rounding: the burst after the factor is at most the factor's share of the burst before plus
/// the slack.
#[test]
fn the_burst_shrinks_with_the_factor() {
    let mut r = Rand(99);
    for _ in 0..300 {
        let mut f = Frame16::BLACK;
        for c in &mut f.0 {
            *c = Rgb16::new(
                (r.next() % u32::from(Rgb16::MAX)) as u16,
                (r.next() % 4000) as u16,
                (r.next() % 30_000) as u16,
            );
        }
        let e = counts16(&f).burst_nc();
        let k = r.next() % FULL;
        power::scale16_range(&mut f, 0, NUM_LEDS, k);
        let e2 = counts16(&f).burst_nc();
        let bound = (u64::from(e) * u64::from(k)).div_ceil(u64::from(FULL)) as u32 + BURST_SLACK_NC;
        assert!(e2 <= bound, "{e2} > {bound} (k {k})");
    }
}

/// Typing at the old and the new estimate: ten keys of a stroke at the full colour with the resting look around them,
/// brightness at the top. The figures go in the report (`--nocapture`).
#[test]
fn a_stroke_at_the_cap() {
    let mut f = Frame16::BLACK;
    for i in 0..40 {
        let c = PALETTE[i % PALETTE.len()];
        let level = if i < 10 { 255 } else { IDLE_LEVEL };
        f.0[i] = steno_leds::gamma::scale_lit16(c.scale(level), 255 << 8);
    }
    let raw = counts16(&f);
    let load = power::range_load(&f, 0, NUM_LEDS);
    let k_avg = power::factor16(load, MAX_TOTAL_MA);
    let k_burst = power::burst_factor(&raw);
    let mut g = f;
    let k = cap(&mut g, MAX_TOTAL_MA);
    let after = counts16(&g);
    let l = power::range_load(&g, 0, NUM_LEDS);
    eprintln!(
        "stroke: raw {} mA avg, burst {} nC; k_avg {:.3} k_burst {:.3}; after: {} mA peak, burst {} nC",
        load.average_ua() / 1000,
        raw.burst_nc(),
        f64::from(k_avg) / f64::from(FULL),
        f64::from(k_burst) / f64::from(FULL),
        l.peak_ua() / 1000,
        after.burst_nc()
    );
    assert!(k < FULL && after.burst_nc() <= BURST_NC && l.peak_ua() <= MAX_TOTAL_MA * 1000);
}
