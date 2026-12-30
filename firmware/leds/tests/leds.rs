#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::many_single_char_names,
    clippy::needless_range_loop,
    clippy::format_push_string,
    clippy::missing_const_for_fn,
    clippy::erasing_op,
    clippy::identity_op
)]

use steno_leds::NUM_LEDS;
use steno_leds::color::{Frame, Rgb};
use steno_leds::config::{DEFAULT_COLORS, LedConfig, Mode, PAGE_LEN, SLOTS, Sync};
use steno_leds::encode::{
    self, BYTES_PER_LED, FRAME_BYTES, LEAD_BYTES, PIXEL_MAX, RESET_BYTES, SYMBOLS, Symbols, Timing,
    decode, encode_frame, encode_pixel, encode_range, frame_len, led_offset, pick_divisor, spi_hz,
    wire_us,
};
use steno_leds::engine::*;
use steno_leds::fx::Pos;
use steno_leds::gamma::{self, GAMMA};
use steno_leds::power;

const APB2: u32 = 108_000_000;

/// The rig's game mode indicator LED (the board's is R1C1's, `ledmap::GAME_KEY`).
const GAME_LED: usize = 2;
/// The rig's four WASD LEDs (W over A S D, a cluster as on the board; the board's are the slot's `Extras::wasd`).
const WASD_LEDS: [usize; 4] = [20, 32, 33, 34];
const WASD_MASK: Mask = bit(20) | bit(32) | bit(33) | bit(34);
/// The rig's WASD toggle (Fn+G on the board).
const WASD_TOGGLE_LED: usize = 35;

/// A stand-in board for the engine tests: 13 columns x 6 rows at the 19.29 mm pitch (the real table is generated in
/// `steno-common`, `ledmap::LED_POS`).
const GRID: [Pos; NUM_LEDS] = {
    let mut t = [Pos::new(0, 0); NUM_LEDS];
    let mut i = 0;
    while i < NUM_LEDS {
        t[i] = Pos::new((96 + (i % 13) * 193) as u16, (96 + (i / 13) * 193) as u16);
        i += 1;
    }
    t
};

#[test]
fn gamma_table_is_the_formula() {
    for (i, &g) in GAMMA.iter().enumerate() {
        let want = (255.0 * (i as f64 / 255.0).powf(2.2)).round() as u8;
        assert_eq!(g, want, "entry {i}");
    }
    assert_eq!(gamma::correct(0), 0);
    assert_eq!(gamma::correct(1), 1, "a lit LED never rounds to dark");
    assert_eq!(gamma::correct(255), 255);
    assert!(GAMMA.windows(2).all(|w| w[0] <= w[1]));
}

#[test]
fn timing_from_the_apb2_clock() {
    // 108 MHz / 32 = 3.375 MHz
    assert_eq!(pick_divisor(APB2), Some(32));
    assert_eq!(spi_hz(APB2), Some(3_375_000));
    let t = Timing::of(APB2, 32);
    assert_eq!(t.bit_ns, 296);
    assert_eq!((t.t0h, t.t0l, t.t1h, t.t1l), (296, 888, 592, 592));
    assert_eq!(t.period, 1184);
    assert!(t.within_spec());
    // the neighbours are out: /16 is too fast, /64 too slow
    assert!(!Timing::of(APB2, 16).within_spec());
    assert!(!Timing::of(APB2, 64).within_spec());
}

#[test]
fn the_firmware_sends_the_in_spec_encoding() {
    assert_eq!(SYMBOLS, Symbols::IN_SPEC);
    assert_eq!(
        (encode::BITS_PER_LED_BIT, encode::ZERO, encode::ONE),
        (4, (1, 3), (2, 2))
    );
    for s in Symbols::ALL {
        assert!(s.well_formed(), "{s:?}");
    }
    // Of the one-key image's three encodings only IN_SPEC is inside the datasheet at 3.375 MHz: the old 5-bit one
    // (the first board's LED stayed dark with it) has T1H 888 ns, over 750; SHORT_ONE has T0L 1184, over 1050.
    let at = |s| Timing::of_symbols(APB2, 32, s);
    assert!(at(Symbols::IN_SPEC).within_spec());
    assert_eq!(at(Symbols::LONG_ONE).t1h, 888);
    assert!(!at(Symbols::LONG_ONE).within_spec());
    assert_eq!(at(Symbols::SHORT_ONE).t0l, 1184);
    assert!(!at(Symbols::SHORT_ONE).within_spec());
    // a pattern that is not a pulse (high, low, high) or a 1 no longer than the 0 is refused
    assert!(
        !Symbols {
            bits: 4,
            zero: 0b1000,
            one: 0b1010
        }
        .well_formed()
    );
    assert!(
        !Symbols {
            bits: 4,
            zero: 0b1100,
            one: 0b1000
        }
        .well_formed()
    );
}

#[test]
fn within_spec_edges() {
    let ok = Timing {
        bit_ns: 300,
        period: 1200,
        t0h: 300,
        t0l: 900,
        t1h: 600,
        t1l: 600,
    };
    assert!(ok.within_spec());
    let lo = Timing {
        bit_ns: 0,
        period: 650,
        t0h: 150,
        t0l: 750,
        t1h: 450,
        t1l: 450,
    };
    let hi = Timing {
        bit_ns: 0,
        period: 1850,
        t0h: 450,
        t0l: 1050,
        t1h: 750,
        t1l: 750,
    };
    assert!(
        lo.within_spec() && hi.within_spec(),
        "the window ends are inside"
    );
    for t in [
        Timing { t0h: 149, ..ok },
        Timing { t0h: 451, ..ok },
        Timing { t1h: 449, ..ok },
        Timing { t1h: 751, ..ok },
        Timing { t0l: 749, ..ok },
        Timing { t0l: 1051, ..ok },
        Timing { t1l: 449, ..ok },
        Timing { t1l: 751, ..ok },
        Timing { period: 649, ..ok },
        Timing { period: 1851, ..ok },
    ] {
        assert!(!t.within_spec(), "{t:?}");
    }
}

#[test]
fn timing_picks_a_divisor_for_other_clocks() {
    // 54 MHz (APB1-like): /16 gives the same bit time
    assert_eq!(pick_divisor(54_000_000), Some(16));
    // a clock too slow for any divisor to land in the windows
    assert_eq!(pick_divisor(1_000_000), None);
    // 100 MHz: /32 = 320 ns, in spec (/16 = 160 ns gives T0L 480, too short)
    assert_eq!(pick_divisor(100_000_000), Some(32));
}

#[test]
fn frame_size_and_time() {
    assert_eq!(BYTES_PER_LED, 12);
    assert_eq!(FRAME_BYTES, 128 + 76 * 12 + 54);
    assert_eq!(FRAME_BYTES, 1094);
    assert_eq!(led_offset(0), LEAD_BYTES);
    let hz = 3_375_000;
    // 1094 bytes: about 2.59 ms, of which the lead is 303 us, the LEDs 2.16 ms and the latch 128 us
    assert_eq!(wire_us(FRAME_BYTES, hz), 2594);
    assert_eq!(wire_us(76 * BYTES_PER_LED, hz), 2162);
    assert!(
        wire_us(LEAD_BYTES, hz) >= 280,
        "the lead resets 280 us clones"
    );
    assert!(wire_us(RESET_BYTES, hz) > 80);
}

/// One transfer per frame: lead, data, latch, back to back in one buffer of `frame_len` bytes; nothing inside the
/// data is a reset.
#[test]
fn a_frame_is_one_buffer_with_no_low_run_inside_the_data() {
    let mut f = Frame::BLACK;
    for (i, c) in f.0.iter_mut().enumerate() {
        *c = Rgb::new(i as u8, 0, 0); // LED 0 all black: the darkest data the chain gets
    }
    let mut out = [0xAAu8; FRAME_BYTES];
    encode::encode(&f, &mut out);
    for count in [1, 2, 40, 75, 76] {
        let len = frame_len(count);
        assert_eq!(len, LEAD_BYTES + count * BYTES_PER_LED + RESET_BYTES);
        let data = &out[LEAD_BYTES..len - RESET_BYTES];
        // every LED bit, 0 or 1, starts with a high SPI bit: the longest low inside the data is a 0's 3 bits plus
        // nothing (the next bit starts high), far from a reset
        let mut longest = 0;
        let mut run = 0;
        for &b in data {
            for k in (0..8).rev() {
                if b >> k & 1 == 0 {
                    run += 1;
                    longest = longest.max(run);
                } else {
                    run = 0;
                }
            }
        }
        assert_eq!(longest, 3, "{count}");
    }
    // Every SPI byte ends low (two whole LED bits, each ending low): if the DMA is late with the next byte, the SPI
    // holds the line low, stretching a low time, never a high one (the old 5-bit symbols straddled bytes).
    assert!(out[LEAD_BYTES..].iter().all(|&b| b & 0x11 == 0));
}

/// The whole-frame encoder (`encode`), the sliced one the firmware's LED task uses (`encode_range`, four slices) and
/// the one-key image's (`encode_frame` with `SYMBOLS` after the lead) give the same bytes.
#[test]
fn every_encoder_gives_the_same_frame() {
    let mut f = Frame::BLACK;
    for (i, c) in f.0.iter_mut().enumerate() {
        *c = Rgb::new((i * 3) as u8, 255 - i as u8, (i * 11) as u8);
    }
    let mut whole = [0xAAu8; FRAME_BYTES];
    encode::encode(&f, &mut whole);
    let mut sliced = [0u8; FRAME_BYTES];
    for s in 0..4 {
        encode_range(&f, &mut sliced, s * 19, (s + 1) * 19);
    }
    assert_eq!(whole, sliced);
    // the task's slices now: 19 of 4 LEDs
    let mut sliced = [0u8; FRAME_BYTES];
    for s in 0..19 {
        encode_range(&f, &mut sliced, s * 4, (s + 1) * 4);
    }
    assert_eq!(whole, sliced);
    let mut image = [0u8; FRAME_BYTES];
    let n = encode_frame(&f.0, SYMBOLS, &mut image[LEAD_BYTES..]);
    assert_eq!(n, NUM_LEDS * BYTES_PER_LED);
    assert_eq!(whole, image);
}

/// A known colour on the wire, byte for byte.
#[test]
fn known_colour_bytes() {
    let mut f = Frame::BLACK;
    f.0[0] = Rgb::new(0x00, 0xFF, 0x80); // wire order G 0xFF, R 0x00, B 0x80
    f.0[1] = Rgb::new(0xA5, 0x0F, 0xF0);
    let mut out = [0u8; FRAME_BYTES];
    encode::encode(&f, &mut out);
    let want0: [u8; 12] = [
        0xCC, 0xCC, 0xCC, 0xCC, // G 0xFF: 1100 x 8
        0x88, 0x88, 0x88, 0x88, // R 0x00: 1000 x 8
        0xC8, 0x88, 0x88, 0x88, // B 0x80: 1100 then 1000 x 7
    ];
    let want1: [u8; 12] = [
        0x88, 0x88, 0xCC, 0xCC, // G 0x0F
        0xC8, 0xC8, 0x8C, 0x8C, // R 0xA5 = 1010 0101
        0xCC, 0xCC, 0x88, 0x88, // B 0xF0
    ];
    assert_eq!(&out[led_offset(0)..led_offset(1)], &want0);
    assert_eq!(&out[led_offset(1)..led_offset(2)], &want1);
    assert!(out[..LEAD_BYTES].iter().all(|&b| b == 0));
    assert!(
        out[led_offset(2)..led_offset(3)].iter().all(|&b| b == 0x88),
        "black"
    );
}

#[test]
fn table_encoder_matches_the_bit_by_bit_one() {
    let mut f = Frame::BLACK;
    let colours = [
        Rgb::new(0x80, 0x00, 0xFF),
        Rgb::new(0x28, 0x81, 0x7e),
        Rgb::WHITE,
        Rgb::BLACK,
        Rgb::new(1, 2, 254),
    ];
    for (i, &c) in colours.iter().enumerate() {
        f.0[i] = c;
    }
    let mut out = [0u8; FRAME_BYTES];
    encode::encode(&f, &mut out);
    for (i, &c) in colours.iter().enumerate() {
        let mut px = [0u8; PIXEL_MAX];
        let n = encode_pixel(c, SYMBOLS, &mut px);
        assert_eq!(n, BYTES_PER_LED);
        assert_eq!(&out[led_offset(i)..led_offset(i + 1)], &px[..n], "LED {i}");
    }
}

#[test]
fn encoder_round_trips() {
    let mut f = Frame::BLACK;
    for (i, c) in f.0.iter_mut().enumerate() {
        *c = Rgb::new(i as u8, 255 - i as u8, (i * 7) as u8);
    }
    let mut out = [0xAAu8; FRAME_BYTES];
    encode::encode(&f, &mut out);
    let (bytes, n) = decode(&out).unwrap();
    assert_eq!(n, NUM_LEDS);
    for (i, c) in f.0.iter().enumerate() {
        assert_eq!(
            &bytes[i * 3..i * 3 + 3],
            &[c.g, c.r, c.b],
            "GRB order, LED {i}"
        );
    }
    assert!(out[..LEAD_BYTES].iter().all(|&b| b == 0), "lead is low");
    assert!(
        out[led_offset(NUM_LEDS)..].iter().all(|&b| b == 0),
        "reset tail is low"
    );
    // a lead that is not low is not a frame
    out[0] = 1;
    assert!(decode(&out).is_none());
}

#[test]
fn encoder_bit_patterns() {
    let mut f = Frame::BLACK;
    f.0[0] = Rgb::new(0x80, 0x00, 0xFF); // wire order G, R, B: green 0x00 first, then red 0x80
    let mut out = [0u8; FRAME_BYTES];
    encode::encode(&f, &mut out);
    let o = led_offset(0);
    // green 0x00: eight `1000` = 1000 1000 ... 32 bits
    assert_eq!(&out[o..o + 4], &[0b1000_1000; 4]);
    // red = 0x80: 1100 then seven 1000
    assert_eq!(&out[o + 4..o + 8], &[0b1100_1000, 0x88, 0x88, 0x88]);
    // blue 0xFF: eight `1100`
    assert_eq!(&out[o + 8..o + 12], &[0b1100_1100; 4]);
    // no run of high longer than 2 or of low longer than 3 inside the LED's data
    let mut bits = String::new();
    for b in &out[o..o + BYTES_PER_LED] {
        bits.push_str(&format!("{b:08b}"));
    }
    assert!(!bits.contains("111") && !bits.contains("10000"));
}

#[test]
fn partial_encode_touches_only_its_range() {
    let mut f = Frame::BLACK;
    f.0[3] = Rgb::new(9, 9, 9);
    let mut out = [0u8; FRAME_BYTES];
    encode::encode_range(&f, &mut out, 3, 4);
    assert!(out[..led_offset(3)].iter().all(|&b| b == 0));
    assert!(out[led_offset(3)..led_offset(4)].iter().any(|&b| b != 0));
    assert!(out[led_offset(4)..].iter().all(|&b| b == 0));
}

#[test]
fn power_estimate_and_cap() {
    assert_eq!(power::led_ua(Rgb::WHITE), 40_000);
    assert_eq!(power::idle_ma(), 76);
    let mut f = Frame::BLACK;
    assert_eq!(power::frame_ma(&f), 76);
    assert_eq!(
        power::limit(&mut f, 250),
        power::FULL,
        "dark frame: nothing to scale"
    );
    f.fill(Rgb::WHITE);
    assert!(power::frame_ma(&f) > 2000);
    let k = power::limit(&mut f, power::MAX_TOTAL_MA);
    assert!(k < power::FULL);
    assert!(
        power::frame_ma(&f) <= power::MAX_TOTAL_MA,
        "{}",
        power::frame_ma(&f)
    );
    // at this cap a white LED is down to about 7 of 255 per channel: the 8-bit floor is worth over 10 %
    assert!(
        power::frame_ma(&f) >= power::MAX_TOTAL_MA * 3 / 4,
        "not scaled further than needed: {}",
        power::frame_ma(&f)
    );
    // colours keep their ratio
    let mut g = Frame::BLACK;
    g.fill(Rgb::new(255, 128, 0));
    power::limit(&mut g, 250);
    let c = g.0[0];
    assert!(c.r > c.g && c.b == 0 && (c.r as i32 - 2 * c.g as i32).abs() <= 3);
    // the settings cannot raise the cap
    let mut h = Frame::BLACK;
    h.fill(Rgb::WHITE);
    power::limit(&mut h, 5000);
    assert!(power::frame_ma(&h) <= power::MAX_TOTAL_MA);
    // a lower cap
    let mut h = Frame::BLACK;
    h.fill(Rgb::WHITE);
    power::limit(&mut h, 100);
    assert!(power::frame_ma(&h) <= 100);
    // a cap under the idle current: everything dark
    let mut h = Frame::BLACK;
    h.fill(Rgb::WHITE);
    power::limit(&mut h, 10);
    assert!(h.all_black());
}

#[test]
fn config_defaults_and_page() {
    let d = LedConfig::DEFAULT;
    assert!(d.enabled && d.valid());
    assert_eq!(d.sync, Sync::Gapped);
    assert_eq!(u32::from(d.cap_ma), power::MAX_TOTAL_MA);
    assert!(d.brightness <= LedConfig::MAX_BRIGHTNESS);
    // four distinct, readable colours
    for a in 0..SLOTS {
        for b in a + 1..SLOTS {
            assert_ne!(DEFAULT_COLORS[a], DEFAULT_COLORS[b]);
        }
        let c = DEFAULT_COLORS[a];
        assert!(c.r.max(c.g).max(c.b) >= 200, "slot {a} bright enough");
    }
    let page = d.to_page();
    assert_eq!(page.len(), PAGE_LEN);
    assert_eq!(LedConfig::from_page(&page), Some(d));
    let mut c = d;
    c.brightness = 70;
    c.mode = Mode::Breathe;
    c.idle_minutes = 0;
    c.sync = Sync::Free;
    c.cap_ma = 100;
    c.colors[2] = Rgb::new(1, 2, 3);
    c.enabled = false;
    assert_eq!(LedConfig::from_page(&c.to_page()), Some(c));
}

#[test]
fn config_page_rejects_damage() {
    assert_eq!(LedConfig::from_page(&[0xFF; PAGE_LEN]), None, "erased");
    assert_eq!(LedConfig::from_page(&[]), None);
    let page = LedConfig::DEFAULT.to_page();
    for i in 0..PAGE_LEN {
        let mut p = page;
        p[i] ^= 0x01;
        assert_eq!(LedConfig::from_page(&p), None, "flipped bit in byte {i}");
    }
    // an unknown mode with a valid CRC: built by hand
    let mut p = page;
    p[7] = 9;
    let crc = {
        let mut c = !0u32;
        for &x in &p[..28] {
            c ^= u32::from(x);
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    (c >> 1) ^ 0xEDB8_8320
                } else {
                    c >> 1
                };
            }
        }
        !c
    };
    p[28..].copy_from_slice(&crc.to_le_bytes());
    assert_eq!(LedConfig::from_page(&p), None, "mode 9");
}

/// A page saved by older firmware (brightness up to 255, cap up to 250 mA) loads with both clamped and everything
/// else kept: the settings are not thrown away, and nothing over the limits is trusted.
#[test]
fn an_old_page_over_the_limits_is_clamped_not_refused() {
    let mut c = LedConfig::DEFAULT;
    c.brightness = 255;
    c.cap_ma = 250;
    c.mode = Mode::Solid;
    c.colors[1] = Rgb::new(9, 8, 7);
    let loaded = LedConfig::from_page(&c.to_page()).expect("kept");
    assert_eq!(loaded.brightness, LedConfig::MAX_BRIGHTNESS);
    assert_eq!(u32::from(loaded.cap_ma), power::MAX_TOTAL_MA);
    assert_eq!(
        (loaded.mode, loaded.colors[1]),
        (Mode::Solid, Rgb::new(9, 8, 7))
    );
    assert!(loaded.valid() && !c.valid());
    assert_eq!(c.clamped(), loaded);
    for cap in [0u16, 1, 46, 120, 121, 250, 1000, u16::MAX] {
        let mut c = LedConfig::DEFAULT;
        c.cap_ma = cap;
        let k = LedConfig::from_page(&c.to_page()).unwrap();
        assert_eq!(u32::from(k.cap_ma), u32::from(cap).min(power::MAX_TOTAL_MA));
    }
}

/// The owner's budget: the rest of the board plus the LEDs at the cap stay under the charger's USB500 input limit.
#[test]
fn the_cap_fits_the_charger_input_limit() {
    assert_eq!(power::INPUT_LIMIT_MIN_MA, 450);
    const {
        assert!(
            power::BOARD_TYPICAL_MA + power::MAX_TOTAL_MA + power::BUDGET_MARGIN_MA
                <= power::INPUT_LIMIT_MIN_MA
        );
    };
    // and the cap still lights the keys over what the dark chips take (76 mA at the datasheet's 1 mA)
    assert!(power::MAX_TOTAL_MA >= power::idle_ma() + 40);
}

#[test]
fn brightness_steps_clamp() {
    let mut c = LedConfig::DEFAULT;
    for _ in 0..20 {
        c.step_brightness(true);
    }
    assert_eq!(c.brightness, LedConfig::MAX_BRIGHTNESS);
    for _ in 0..20 {
        c.step_brightness(false);
    }
    assert_eq!(c.brightness, LedConfig::MIN_BRIGHTNESS);
    assert_eq!(Mode::Dark.next(), Mode::Wave);
    assert_eq!(Mode::Ripple.next(), Mode::Solid);
    assert_eq!(Mode::Solid.next(), Mode::Reactive);
}

// ---- engine ----

struct Rig {
    e: Engine,
    cfg: LedConfig,
    depth: [u16; NUM_LEDS],
    pressed: Mask,
    now: u32,
    usb: Usb,
    layer: Layer,
    layer_keys: Mask,
    hints: Hints,
    mod_keys: Mask,
    caps: Mask,
    game_mode: bool,
    game_keys: Mask,
    wasd_mode: bool,
    wasd_keys: Mask,
    wasd_rocket: bool,
    cal_keys: Mask,
    cal: CalState,
    slot: u8,
    brain: Brain,
    depth_view: bool,
    rescue: bool,
    led_keys: Mask,
    has_depth: Mask,
    /// Frames without the current cap: for tests that compare looks key by key between two rigs whose totals differ
    /// (the cap scales a whole frame by its total).
    uncapped: bool,
}

impl Rig {
    fn new() -> Self {
        Self {
            e: Engine::new(),
            cfg: LedConfig::DEFAULT,
            depth: [0; NUM_LEDS],
            pressed: 0,
            now: 1000,
            usb: Usb::Configured,
            layer: Layer::Base,
            layer_keys: 0,
            hints: Hints::default(),
            mod_keys: 0,
            caps: 0,
            game_mode: false,
            game_keys: bit(GAME_LED),
            wasd_mode: false,
            wasd_keys: WASD_MASK,
            wasd_rocket: false,
            cal_keys: bit(0),
            cal: CalState::Ok,
            slot: 1,
            brain: Brain::NotFitted,
            depth_view: false,
            rescue: false,
            led_keys: 0,
            has_depth: !0,
            uncapped: false,
        }
    }

    /// One 16 ms frame; the frame and the plan.
    fn frame(&mut self) -> (Plan, Frame) {
        self.now += 16;
        let inp = Inputs {
            now_ms: self.now,
            count: NUM_LEDS,
            depth: &self.depth,
            pressed: self.pressed,
            slot: self.slot,
            layer: self.layer,
            layer_keys: self.layer_keys,
            hints: self.hints,
            mod_keys: self.mod_keys,
            caps: self.caps,
            game_mode: self.game_mode,
            game_keys: self.game_keys,
            wasd_mode: self.wasd_mode,
            wasd_keys: self.wasd_keys,
            wasd_rocket: self.wasd_rocket,
            cal_keys: self.cal_keys,
            brain: self.brain,
            cal: self.cal,
            usb: self.usb,
            depth_view: self.depth_view,
            rescue: self.rescue,
            led_keys: self.led_keys,
            has_depth: self.has_depth,
            pos: &GRID,
        };
        let plan = self.e.begin(&self.cfg, &inp);
        let mut f = Frame::BLACK;
        // in slices, as the firmware does
        for s in 0..4 {
            self.e.render(&self.cfg, &inp, s * 19, (s + 1) * 19, &mut f);
        }
        if self.uncapped {
            let ua = self.e.gamma_range(&mut f, 0, NUM_LEDS);
            self.e.done(ua);
        } else {
            self.e.finish(&self.cfg, &mut f);
        }
        (plan, f)
    }

    /// One 16 ms frame in 1/256 counts, as the firmware renders and caps it for the dither.
    fn frame16(&mut self) -> steno_leds::color::Frame16 {
        self.now += 16;
        let inp = Inputs {
            now_ms: self.now,
            count: NUM_LEDS,
            depth: &self.depth,
            pressed: self.pressed,
            slot: self.slot,
            layer: self.layer,
            layer_keys: self.layer_keys,
            hints: self.hints,
            mod_keys: self.mod_keys,
            caps: self.caps,
            game_mode: self.game_mode,
            game_keys: self.game_keys,
            wasd_mode: self.wasd_mode,
            wasd_keys: self.wasd_keys,
            wasd_rocket: self.wasd_rocket,
            cal_keys: self.cal_keys,
            brain: self.brain,
            cal: self.cal,
            usb: self.usb,
            depth_view: self.depth_view,
            rescue: self.rescue,
            led_keys: self.led_keys,
            has_depth: self.has_depth,
            pos: &GRID,
        };
        self.e.begin(&self.cfg, &inp);
        let mut f = steno_leds::color::Frame16::BLACK;
        for s in 0..4 {
            self.e
                .render16(&self.cfg, &inp, s * 19, (s + 1) * 19, &mut f);
        }
        if !self.uncapped {
            self.e.finish16(&self.cfg, &mut f);
        }
        f
    }

    /// Runs until the fade-in is over; the last frame.
    fn settle(&mut self) -> Frame {
        let mut f = Frame::BLACK;
        for _ in 0..80 {
            f = self.frame().1;
        }
        f
    }
}

fn lum(c: Rgb) -> u32 {
    c.r as u32 + c.g as u32 + c.b as u32
}

#[test]
fn off_until_usb_is_configured() {
    let mut r = Rig::new();
    r.usb = Usb::Unconfigured;
    for _ in 0..50 {
        let (p, f) = r.frame();
        assert!(!p.power && !p.send);
        assert!(f.all_black());
    }
    r.usb = Usb::Configured;
    let (p, _) = r.frame();
    assert!(p.power, "power rises");
    assert!(!p.send, "but no frame in the first {POWER_UP_MS} ms");
    for _ in 0..3 {
        r.frame();
    }
    assert!(r.frame().0.send);
}

#[test]
fn suspend_switches_off_at_once() {
    let mut r = Rig::new();
    r.settle();
    r.usb = Usb::Suspended;
    let (p, f) = r.frame();
    assert!(!p.power && !p.send);
    assert!(f.all_black());
    // and comes back with a fade, not a jump
    r.usb = Usb::Configured;
    let first = r.frame().1;
    let settled = r.settle();
    assert!(lum(first.0[0]) < lum(settled.0[0]));
}

#[test]
fn disabled_or_dark_brightness_keeps_the_switch_low() {
    let mut r = Rig::new();
    r.cfg.enabled = false;
    for _ in 0..80 {
        assert!(!r.frame().0.power);
    }
    r.cfg.enabled = true;
    r.cfg.brightness = 0;
    for _ in 0..80 {
        assert!(!r.frame().0.power);
    }
    r.cfg.brightness = 96;
    r.settle();
    assert!(r.frame().0.power);
}

#[test]
fn profile_colours_are_distinct_and_follow_the_slot() {
    let mut r = Rig::new();
    r.cfg.mode = Mode::Solid;
    let mut seen = Vec::new();
    for slot in 0..4 {
        r.slot = slot;
        let f = r.settle();
        let c = f.0[10];
        assert!(!c.is_black());
        assert!(!seen.contains(&c), "slot {slot} colour {c:?}");
        seen.push(c);
    }
    // gaming is red-ish, typing blue-ish, steno green-ish
    r.slot = 0;
    let c = r.settle().0[10];
    assert!(c.r > c.g && c.r > c.b);
    r.slot = 1;
    let c = r.settle().0[10];
    assert!(c.b > c.r && c.b > c.g);
    r.slot = 2;
    let c = r.settle().0[10];
    assert!(c.g > c.r && c.g > c.b);
}

#[test]
fn glow_follows_depth_and_leaves_a_tail() {
    let mut r = Rig::new();
    // the neighbours' levels key by key: no cap
    r.uncapped = true;
    let rest = r.settle().0[20];
    let mut last = lum(rest);
    for d in [100u16, 300, 600, 1000] {
        r.depth[20] = d;
        let c = r.frame().1.0[20];
        // deeper is brighter (after the cap is not in play)
        assert!(lum(c) > last, "depth {d}: {c:?}");
        last = lum(c);
    }
    // neighbours do not glow
    assert_eq!(r.frame().1.0[21], rest);
    // release: the glow decays over about TAIL_MS, monotonically, back to the rest level
    r.depth[20] = 0;
    let mut prev = last;
    let mut frames = 0;
    loop {
        let c = r.frame().1.0[20];
        assert!(lum(c) <= prev);
        prev = lum(c);
        frames += 1;
        if c == rest || frames > 100 {
            break;
        }
    }
    let ms = frames * 16;
    assert!((200..=500).contains(&ms), "tail {ms} ms");
}

#[test]
fn rest_noise_does_not_glow() {
    let mut r = Rig::new();
    let rest = r.settle();
    r.depth[5] = GLOW_FLOOR - 1;
    assert_eq!(r.frame().1, rest);
}

#[test]
fn modes_differ() {
    let mut r = Rig::new();
    r.cfg.mode = Mode::Dark;
    assert!(r.settle().all_black());
    r.depth[3] = 800;
    assert!(!r.frame().1.0[3].is_black());
    assert!(r.frame().1.0[4].is_black());
    r.depth[3] = 0;
    r.cfg.mode = Mode::Breathe;
    let mut lo = u32::MAX;
    let mut hi = 0;
    for _ in 0..400 {
        let l = lum(r.frame().1.0[0]);
        lo = lo.min(l);
        hi = hi.max(l);
    }
    assert!(hi > lo * 2, "breathing {lo}..{hi}");
}

#[test]
fn layer_lights_its_keys() {
    let mut r = Rig::new();
    r.layer = Layer::Fn;
    r.layer_keys = bit(7) | bit(8);
    let f = r.settle();
    let c = f.0[7];
    // Fn is cyan: no red
    assert!(c.b > c.r && c.g > c.r, "{c:?}");
    assert!(lum(f.0[7]) > lum(f.0[30]) * 2, "bound keys stand out");
    r.layer = Layer::Mouse;
    let c = r.settle().0[7];
    assert!(c.r > c.g && c.b > c.g, "mouse is magenta: {c:?}");
}

/// A colour's distance from another, summed over the channels.
fn dist(a: Rgb, b: Rgb) -> u32 {
    u32::from(a.r.abs_diff(b.r)) + u32::from(a.g.abs_diff(b.g)) + u32::from(a.b.abs_diff(b.b))
}

#[test]
fn the_special_fn_keys_each_have_a_colour_of_their_own() {
    let mut r = Rig::new();
    r.cfg.brightness = 255;
    r.cfg.mode = Mode::Solid;
    r.layer = Layer::Fn;
    // LEDs 10 to 17: a plain layer key, Caps, F12, game mode, a knob key, the steno key, the raw key and the WASD
    // toggle
    r.layer_keys = (10..=17).fold(0, |m, i| m | bit(i));
    r.hints = Hints {
        caps: bit(11),
        f12: bit(12),
        game: bit(13),
        wasd: bit(17),
        knob: bit(14),
        profile: [0, 0, bit(15), bit(16)],
    };
    // the game key at its brightest pink: game mode on (off it is a dim white, `game_mode_shows_while_fn_is_held`)
    r.game_mode = true;
    // and the WASD toggle at its brightest gold
    r.wasd_mode = true;
    r.wasd_keys = 0;
    let f = r.settle();
    let plain = f.0[10];
    let [caps, f12, game, knob, steno, raw, wasd] = [11, 12, 13, 14, 15, 16, 17].map(|i| f.0[i]);
    // all eight are told apart from each other, with some margin (the gamma curve squeezes the dim values)
    let all = [plain, caps, f12, game, knob, steno, raw, wasd];
    for (i, a) in all.iter().enumerate() {
        for (j, b) in all.iter().enumerate().skip(i + 1) {
            // (at the top of the range, 192: the gamma leaves these as about half the counts they had at 255)
            assert!(dist(*a, *b) > 20, "{i} and {j}: {a:?} {b:?}");
        }
    }
    // and they are what they say: caps amber, F12 lime, game pink, knob violet, steno green, raw white
    assert!(caps.r > caps.g && caps.g > caps.b * 2, "caps {caps:?}");
    assert!(f12.g >= f12.r && f12.r > f12.b * 2, "f12 {f12:?}");
    assert!(game.r > game.b && game.b > game.g * 2, "game {game:?}");
    assert!(
        wasd.r > wasd.g && wasd.g > caps.g && wasd.b == 0,
        "wasd {wasd:?}"
    );
    assert!(knob.b > knob.r && knob.r > knob.g, "knob {knob:?}");
    assert!(steno.g > steno.r && steno.g > steno.b, "steno {steno:?}");
    assert!(
        raw.r.abs_diff(raw.g) < 20 && raw.g.abs_diff(raw.b) < 20 && raw.r > 30,
        "raw {raw:?}"
    );
    // the dim rest of the keyboard stays dim
    assert!(lum(plain) > lum(f.0[30]) * 2 && lum(caps) > lum(f.0[30]) * 2);
}

#[test]
fn a_special_key_off_its_layer_looks_as_before() {
    let mut r = Rig::new();
    r.layer = Layer::Base;
    r.hints.caps = bit(11);
    let with = r.settle().0[11];
    r.hints = Hints::default();
    let without = r.settle().0[11];
    assert_eq!(with, without, "hints only colour the keys of a layer");
}

#[test]
fn the_default_profile_colours_are_distinct_and_raw_is_white() {
    assert_eq!(DEFAULT_COLORS[3], Rgb::new(255, 255, 255));
    for i in 0..SLOTS {
        for j in i + 1..SLOTS {
            assert!(dist(DEFAULT_COLORS[i], DEFAULT_COLORS[j]) > 200, "{i} {j}");
        }
    }
}

#[test]
fn held_modifier_is_white() {
    let mut r = Rig::new();
    // the look, not the current cap (which takes the whole board down at this brightness)
    r.uncapped = true;
    r.cfg.brightness = 255;
    r.mod_keys = bit(11);
    r.pressed = bit(11) | bit(12);
    r.depth[11] = 900;
    r.depth[12] = 900;
    let f = r.settle();
    let c = f.0[11];
    assert!(c.r > 100 && c.g == c.r && c.b == c.r, "{c:?}");
    assert!(
        f.0[12].r != f.0[12].b,
        "a pressed plain key keeps the profile colour"
    );
}

#[test]
fn caps_lock_lights_the_caps_key() {
    let mut r = Rig::new();
    let off = r.settle().0[0];
    r.caps = bit(0);
    let c = r.settle().0[0];
    assert!(c.r > c.b && c.g > c.b && lum(c) > lum(off));
}

/// Rising edges of the hard (bright) blink on LED 0 and the frames of the soft pulse, over `ms`, beside a board that
/// needs no calibration (every other LED must match it).
fn cal_run(r: &mut Rig, ok: &mut Rig, ms: u32) -> (Vec<u32>, Vec<u32>) {
    let (mut hard, mut soft) = (Vec::new(), Vec::new());
    let mut was_hard = false;
    let start = r.now;
    for _ in 0..ms / 16 {
        let a = ok.frame().1;
        let f = r.frame().1;
        for i in 1..NUM_LEDS {
            assert_eq!(f.0[i], a.0[i], "LED {i} shows the normal mode");
        }
        let c = f.0[0];
        let t = r.now - start;
        // hard: full amber at the alert floor (red about 50 after gamma); soft: a few counts at most
        let is_hard = c.r >= 30 && c.r > a.0[0].r + 20 && c.g > c.b;
        if is_hard && !was_hard {
            hard.push(t);
        }
        was_hard = is_hard;
        if !is_hard && c != a.0[0] {
            soft.push(t);
        }
    }
    (hard, soft)
}

fn cal_rigs(mode: Mode) -> (Rig, Rig) {
    let mut ok = Rig::new();
    ok.cfg.mode = mode;
    let mut r = Rig::new();
    r.cfg.mode = mode;
    r.cal = CalState::Needed;
    // the keys are compared with the other rig's one by one: the 120 mA cap (a solid frame at the default brightness
    // is over it) would scale each by its own total
    ok.uncapped = true;
    r.uncapped = true;
    (r, ok)
}

#[test]
fn calibration_needed_is_five_hard_rounds_then_a_soft_pulse_on_its_key_only() {
    let (mut r, mut ok) = cal_rigs(Mode::Dark);
    let (hard, soft) = cal_run(&mut r, &mut ok, 30_000);
    // two blinks a round, exactly five rounds, all in the first 10 s (plus the fade-in)
    assert_eq!(hard.len() as u32, 2 * CAL_HARD_CYCLES, "{hard:?}");
    let end = *hard.last().unwrap();
    assert!(
        end < CAL_HARD_CYCLES * CAL_HARD_PERIOD_MS + FADE_MS + 100,
        "{hard:?}"
    );
    // then the soft pulse, only after the hard rounds, and it keeps going (seen in the last period of the run)
    assert!(!soft.is_empty() && soft[0] > end, "{soft:?}");
    assert!(*soft.last().unwrap() > 30_000 - CAL_PERIOD_MS);
    // the soft pulse is dim: at most the dim amber, before the brightness, after gamma
    let mut brightest = Rgb::BLACK;
    for _ in 0..(CAL_PERIOD_MS / 16) {
        let c = r.frame().1.0[0];
        if c.r > brightest.r {
            brightest = c;
        }
    }
    assert!(brightest.r > 0 && brightest.r > brightest.g && brightest.b == 0);
    assert!(brightest.r <= gamma::correct(CAL_LEVEL), "{brightest:?}");
    // the shapes
    assert_eq!(cal_look(0), CalLook::Hard(200));
    assert_eq!(cal_look(200), CalLook::Hard(0));
    assert_eq!(
        cal_look(CAL_HARD_CYCLES * CAL_HARD_PERIOD_MS - 1),
        CalLook::Hard(0)
    );
    assert_eq!(
        cal_look(CAL_HARD_CYCLES * CAL_HARD_PERIOD_MS),
        CalLook::Soft(0)
    );
    assert_eq!(cal_pulse(CAL_PULSE_MS / 2), 255);
    assert_eq!(cal_pulse(CAL_PULSE_MS), 0);
    assert_eq!(cal_pulse(CAL_PERIOD_MS - 1), 0);
    const { assert!(CAL_LEVEL <= 80 && CAL_PERIOD_MS >= 3000) };
}

#[test]
fn calibration_needed_soft_pulse_keeps_the_mode_and_its_brightness() {
    // over a lit mode: the soft pulse never outshines the key's normal colour; the hard blinks are brighter
    let (mut r, mut ok) = cal_rigs(Mode::Solid);
    let (hard, soft) = cal_run(&mut r, &mut ok, 20_000);
    assert_eq!(hard.len() as u32, 2 * CAL_HARD_CYCLES);
    assert_ne!(soft, [] as [u32; 0], "the soft pulse follows");
    let lit = ok.settle().0[0];
    for _ in 0..(CAL_PERIOD_MS / 16) {
        let c = r.frame().1.0[0];
        assert!(
            lum(c) <= lum(lit) + 2,
            "{c:?} vs {lit:?} (2 counts of rounding)"
        );
    }
    // no alert floor: brightness 0 is dark
    r.cfg.brightness = 0;
    assert!(r.settle().all_black());
}

#[test]
fn calibration_needed_restarts_on_plug_in_and_on_a_new_reset_not_on_suspend() {
    let (mut r, mut ok) = cal_rigs(Mode::Dark);
    let (hard, _) = cal_run(&mut r, &mut ok, 15_000);
    assert_eq!(hard.len() as u32, 2 * CAL_HARD_CYCLES);
    // a suspend and a wake: still the soft pulse
    r.usb = Usb::Suspended;
    ok.usb = Usb::Suspended;
    cal_run(&mut r, &mut ok, 1000);
    r.usb = Usb::Configured;
    ok.usb = Usb::Configured;
    let (hard, soft) = cal_run(&mut r, &mut ok, 6000);
    assert!(hard.is_empty() && !soft.is_empty(), "{hard:?}");
    // unplugged and plugged in again: the hard rounds again
    r.usb = Usb::Unconfigured;
    ok.usb = Usb::Unconfigured;
    cal_run(&mut r, &mut ok, 1000);
    r.usb = Usb::Configured;
    ok.usb = Usb::Configured;
    let (hard, _) = cal_run(&mut r, &mut ok, 15_000);
    assert_eq!(hard.len() as u32, 2 * CAL_HARD_CYCLES, "{hard:?}");
    // a valid page, then `calib reset` takes it away again: the hard rounds again
    r.cal = CalState::Ok;
    let (hard, soft) = cal_run(&mut r, &mut ok, 5000);
    assert!(hard.is_empty() && soft.is_empty(), "a page: nothing shows");
    r.cal = CalState::Needed;
    let (hard, _) = cal_run(&mut r, &mut ok, 15_000);
    assert_eq!(hard.len() as u32, 2 * CAL_HARD_CYCLES, "{hard:?}");
}

#[test]
fn calibration_needed_never_shows_with_a_page_or_under_other_states() {
    // a valid page (Ok): the key is the plain mode at every phase of the pulse
    let mut ok = Rig::new();
    let mut other = Rig::new();
    other.cal_keys = 0;
    other.cal = CalState::Needed;
    for _ in 0..(CAL_PERIOD_MS / 16) {
        let a = ok.frame().1;
        assert_eq!(other.frame().1, a, "no indicator key: nothing changes");
    }
    // calibration running wins: red / green, at the overlay floor
    let mut r = Rig::new();
    r.cal = CalState::Running(bit(2));
    let f = r.settle();
    assert!(f.0[2].g > f.0[2].r, "done = green");
    assert!(f.0[3].r > f.0[3].g, "not done = red");
    assert!(
        f.0[0].r > f.0[0].g,
        "the indicator key is a key like the others"
    );
    r.cfg.brightness = 8;
    assert!(lum(r.settle().0[3]) > 0, "visible even at a low brightness");
    // an alert, a test pattern and the depth view still cover it
    let mut r = Rig::new();
    r.cal = CalState::Needed;
    r.settle();
    r.e.raise(Alert::Error, r.now, 10_000);
    for _ in 0..(CAL_PERIOD_MS / 16) {
        let c = r.frame().1.0[0];
        assert!(c.g == 0 && c.b == 0, "the error blink: {c:?}");
    }
    r.e.raise(Alert::Error, r.now, 0);
    r.e.start_test(1, r.now).unwrap();
    for _ in 0..30 {
        let (_, f) = r.frame();
        assert_eq!(f.0[0], f.0[1], "the test pattern is the same on every LED");
    }
    r.e.stop_test();
    r.depth_view = true;
    r.depth[0] = 0;
    for _ in 0..(CAL_PERIOD_MS / 16) {
        let c = r.frame().1.0[0];
        assert!(
            c.r > 0 && c.g == 0 && c.b == 0,
            "depth view: red at rest, {c:?}"
        );
    }
}

#[test]
fn alerts_override_and_expire() {
    let mut r = Rig::new();
    r.settle();
    r.e.raise(Alert::Error, r.now, 1000);
    let mut red = false;
    let mut dark = false;
    for _ in 0..30 {
        let c = r.frame().1.0[10];
        // the whole board red is held by the cap: a dim red, but red
        red |= c.r > 10 && c.g == 0 && c.b == 0;
        dark |= c.is_black();
    }
    assert!(red && dark, "error blinks red");
    let c = r.settle().0[10];
    assert!(
        c.b > 0 || c.g > 0 || c.r > 0,
        "back to normal after it expires"
    );
    assert!(c.r <= c.b, "not the red alert any more");
    // DFU alert alternates white and blue (the look: the current cap takes a board-wide alert down to a few counts)
    r.uncapped = true;
    r.e.raise(Alert::Dfu, r.now, 500);
    let mut white = false;
    let mut blue = false;
    for _ in 0..20 {
        let c = r.frame().1.0[10];
        white |= c.r > 3 && c.g > 3;
        blue |= c.b > 3 && c.r == 0;
    }
    assert!(white && blue);
}

#[test]
fn the_host_alert_blinks_the_slot_number_in_the_colour_of_its_state() {
    use steno_leds::engine::{HOST_BLINK_PERIOD_MS, HostState};
    for (slot, state, colour) in [
        (1u8, HostState::Searching, (0u8, 80u8, 255u8)),
        (2, HostState::Connected, (0, 255, 0)),
        (3, HostState::Pairing, (255, 0, 255)),
    ] {
        let mut r = Rig::new();
        r.settle();
        r.e.raise(Alert::Host { slot, state }, r.now, 4 * HOST_BLINK_PERIOD_MS);
        // count the dark-to-lit changes over one round, one frame at a time
        let (mut lit, mut blinks, mut seen) = (false, 0, None);
        let start = r.now;
        while r.now - start < HOST_BLINK_PERIOD_MS {
            let c = r.frame().1.0[10];
            let on = !c.is_black();
            if on && !lit {
                blinks += 1;
            }
            if on {
                seen = Some(c);
            }
            lit = on;
        }
        // a round that starts mid-way may cut the first blink: count a whole round
        let c = seen.expect("lit at some time");
        assert!(
            blinks == u32::from(slot) || blinks == u32::from(slot) + 1,
            "{blinks} blinks for slot {slot}"
        );
        // the colour is the state's: the channel that is lit most is the same (the overlay brightness scales it)
        let strongest = |r: u8, g: u8, b: u8| {
            if g >= r && g >= b {
                'g'
            } else if b > r {
                'b'
            } else {
                'r'
            }
        };
        assert_eq!(
            strongest(c.r, c.g, c.b),
            strongest(colour.0, colour.1, colour.2),
            "{c:?} for {state:?}"
        );
    }
}

#[test]
fn alert_shows_even_when_idle_but_not_when_disabled() {
    let mut r = Rig::new();
    r.cfg.idle_minutes = 1;
    r.settle();
    r.now += 120_000;
    assert!(!r.frame().0.power || r.frame().0.power); // fade started
    for _ in 0..80 {
        r.frame();
    }
    assert!(!r.frame().0.power, "idle off");
    r.e.raise(Alert::Error, r.now, 2000);
    r.frame();
    assert!(r.frame().0.power, "an alert wakes the LEDs");
    let mut r = Rig::new();
    r.cfg.enabled = false;
    r.e.raise(Alert::Error, r.now, 2000);
    assert!(!r.frame().0.power, "disabled means disabled");
}

#[test]
fn test_patterns() {
    let mut r = Rig::new();
    r.cfg.brightness = 0;
    assert!(r.e.start_test(0, r.now).is_some());
    assert!(r.e.start_test(9, r.now).is_none());
    r.settle();
    // chain walk: exactly one LED is the bright one, and it moves in order
    let mut order = Vec::new();
    for _ in 0..40 {
        let f = r.frame().1;
        let bright: Vec<_> = (0..NUM_LEDS).filter(|&i| lum(f.0[i]) > 100).collect();
        assert_eq!(bright.len(), 1, "{bright:?}");
        if order.last() != bright.first() {
            order.push(bright[0]);
        }
    }
    assert!(
        order
            .windows(2)
            .all(|w| (w[1] + NUM_LEDS - w[0]) % NUM_LEDS == 1),
        "{order:?}"
    );
    // it ends by itself
    r.now += TEST_MS;
    r.frame();
    assert!(!r.e.testing());
    let mut r = Rig::new();
    r.e.start_test(1, r.now).unwrap();
    let mut colours = std::collections::HashSet::new();
    for _ in 0..300 {
        colours.insert(r.frame().1.0[0]);
    }
    assert!(colours.len() >= 4);
}

#[test]
fn idle_fades_off_and_a_key_wakes() {
    let mut r = Rig::new();
    r.cfg.idle_minutes = 2;
    r.settle();
    assert!(r.frame().0.power);
    r.now += 119_000;
    r.frame();
    assert!(r.frame().0.power, "not yet");
    r.now += 2_000;
    let bright = lum(r.frame().1.0[0]);
    let mut dimmer = false;
    for _ in 0..10 {
        let (p, f) = r.frame();
        assert!(p.power);
        dimmer |= lum(f.0[0]) < bright;
    }
    assert!(dimmer, "fades before it cuts");
    for _ in 0..80 {
        r.frame();
    }
    let (p, f) = r.frame();
    assert!(!p.power && !p.send && f.all_black(), "off after the fade");
    // wake on a key
    r.pressed = bit(4);
    r.depth[4] = 500;
    let (p, _) = r.frame();
    assert!(p.power);
    r.pressed = 0;
    r.depth[4] = 0;
    assert!(lum(r.settle().0[4]) > 0);
    // idle 0 = never
    let mut r = Rig::new();
    r.cfg.idle_minutes = 0;
    r.settle();
    r.now += 10 * 3_600_000;
    r.frame();
    assert!(r.frame().0.power);
}

#[test]
fn the_cap_holds_for_the_worst_frame() {
    let mut r = Rig::new();
    r.cfg.brightness = 255;
    r.cfg.mode = Mode::Solid;
    r.depth = [1000; NUM_LEDS];
    r.pressed = !0;
    r.settle();
    assert!(r.e.last_ma <= power::MAX_TOTAL_MA, "{}", r.e.last_ma);
    assert!(r.e.last_limit < 256);
    r.cfg.cap_ma = 100;
    r.settle();
    assert!(r.e.last_ma <= 100, "{}", r.e.last_ma);
}

/// 2026-12-28: raising the brightness with the LED knob reset the board. From off, step far past the top: the value
/// rises in equal steps to the top in eight steps and stays there, comes back down to off, and a step from any stored
/// value (an old page could hold up to 255) lands inside the range.
#[test]
fn brightness_keys_from_off_past_the_top_stay_in_range() {
    const TOP: u8 = LedConfig::MAX_BRIGHTNESS;
    assert!(TOP.is_multiple_of(LedConfig::BRIGHTNESS_STEP));
    let mut c = LedConfig::DEFAULT;
    c.brightness = 0;
    let mut seen = vec![0u8];
    for _ in 0..1000 {
        c.step_brightness(true);
        assert!(c.brightness <= TOP, "{}", c.brightness);
        assert!(c.brightness >= *seen.last().unwrap(), "never wraps");
        seen.push(c.brightness);
    }
    assert_eq!(seen.iter().position(|&b| b == TOP), Some(8), "{seen:?}");
    assert!(
        seen.windows(2)
            .take(8)
            .all(|w| w[1] - w[0] == LedConfig::BRIGHTNESS_STEP)
    );
    for _ in 0..1000 {
        c.step_brightness(false);
    }
    assert_eq!(c.brightness, LedConfig::MIN_BRIGHTNESS, "never off");
    for b in 0..=255u8 {
        for up in [true, false] {
            let mut c = LedConfig::DEFAULT;
            c.brightness = b;
            c.step_brightness(up);
            assert!(c.brightness <= TOP, "{b} {up}: {}", c.brightness);
        }
    }
}

/// Every look the engine can draw, at the top of the range and with an unclamped 255 the engine must not trust, with
/// every key pressed to the bottom: no panic (debug build: overflow checks on), and the estimate after the cap never
/// over it, frame after frame.
#[test]
fn the_brightest_frames_at_the_top_stay_under_the_cap() {
    let cap = power::MAX_TOTAL_MA;
    let mut worst = 0;
    for brightness in [LedConfig::MAX_BRIGHTNESS, 255] {
        for mode in [Mode::Solid, Mode::Reactive, Mode::Breathe, Mode::Dark] {
            for slot in 0..4u8 {
                for case in 0..11 {
                    let mut r = Rig::new();
                    r.cfg.brightness = brightness;
                    r.cfg.mode = mode;
                    r.cfg.colors = [Rgb::WHITE; SLOTS];
                    r.slot = slot;
                    r.depth = [1000; NUM_LEDS];
                    r.pressed = !0;
                    r.mod_keys = !0;
                    match case {
                        0 => {}
                        1 => {
                            r.layer = Layer::Fn;
                            r.layer_keys = !0;
                            r.hints.knob = !0;
                            r.mod_keys = 0;
                        }
                        2 => r.caps = !0,
                        3 => r.cal = CalState::Needed,
                        4 => r.depth_view = true,
                        5 => {
                            let now = r.now;
                            let _ = r.e.start_test(1, now);
                        }
                        6 => {
                            let now = r.now;
                            r.e.raise(Alert::Dfu, now, 60_000);
                        }
                        7 => {
                            // game mode on every key, Fn held over all of them
                            r.game_mode = true;
                            r.game_keys = !0;
                            r.layer = Layer::Fn;
                            r.layer_keys = !0;
                            r.hints.game = 0xFFFF;
                        }
                        8 => {
                            // analog WASD on every key, Fn held over all of them
                            r.wasd_mode = true;
                            r.wasd_keys = !0;
                            r.layer = Layer::Fn;
                            r.layer_keys = !0;
                            r.hints.wasd = 0xFFFF;
                        }
                        10 => {
                            // Rocket League mode on every key, Fn held over all of them
                            r.wasd_mode = true;
                            r.wasd_rocket = true;
                            r.wasd_keys = !0;
                            r.layer = Layer::Fn;
                            r.layer_keys = !0;
                            r.hints.wasd = 0xFFFF;
                        }
                        _ => r.cal = CalState::Running(!0),
                    }
                    for n in 0..80 {
                        // case 7: game mode toggles every 400 ms, so the flashes are in it too
                        if case == 7 && n % 25 == 24 {
                            r.game_mode = !r.game_mode;
                        }
                        // case 8: analog WASD toggles every 400 ms (in the same slot: its flashes)
                        if case == 8 && n % 25 == 24 {
                            r.wasd_mode = !r.wasd_mode;
                        }
                        // case 10: in and out of Rocket League mode (its purple pulses and the white flash)
                        if case == 10 && n % 25 == 24 {
                            r.wasd_rocket = !r.wasd_rocket;
                        }
                        let (plan, f) = r.frame();
                        let ma = power::frame_ma(&f);
                        assert!(
                            ma <= cap && r.e.last_ma <= cap,
                            "{brightness} {mode:?} slot {slot} case {case}: {ma} mA"
                        );
                        assert!(plan.power);
                        assert!(
                            r.e.last_burst_nc <= power::BURST_NC,
                            "{brightness} {mode:?} slot {slot} case {case}: burst {} nC",
                            r.e.last_burst_nc
                        );
                        worst = worst.max(ma);
                    }
                }
            }
        }
    }
    // the cap is what holds the worst of these, not luck (within the 8-bit floor of a dim white frame)
    assert!(worst >= cap * 3 / 4, "{worst}");
}

/// A brightness over the top (a path that forgot to clamp) draws exactly what the top draws.
#[test]
fn the_engine_does_not_trust_a_brightness_over_the_top() {
    for mode in [Mode::Solid, Mode::Reactive, Mode::Breathe] {
        let mut a = Rig::new();
        let mut b = Rig::new();
        a.cfg.mode = mode;
        b.cfg.mode = mode;
        a.cfg.cap_ma = 1000;
        b.cfg.cap_ma = 1000;
        a.cfg.brightness = LedConfig::MAX_BRIGHTNESS;
        b.cfg.brightness = 255;
        a.depth[3] = 600;
        b.depth[3] = 600;
        for _ in 0..80 {
            assert_eq!(a.frame().1, b.frame().1, "{mode:?}");
        }
    }
}

/// The arithmetic under every frame, exhaustively where it is cheap: no input overflows (the tests run with overflow
/// checks on).
#[test]
fn colour_and_cap_arithmetic_cannot_overflow() {
    for a in 0..=255u8 {
        for k in 0..=255u8 {
            let m = steno_leds::color::mul(a, k);
            assert!(m <= a.max(k));
        }
        let _ = gamma::correct(a);
    }
    for total_ma in (0..=3000u32).step_by(7) {
        for cap in [0u32, 10, 46, 47, 100, 120, 250, 5000, u32::MAX / 1000] {
            let k = power::factor(total_ma * 1000, cap);
            assert!(k <= power::FULL);
        }
    }
    let mut f = Frame::BLACK;
    f.fill(Rgb::WHITE);
    let k = power::factor(power::range_ua(&f, 0, NUM_LEDS), u32::MAX / 1000);
    power::scale_range(&mut f, 0, NUM_LEDS, k);
    assert!(power::frame_ma(&f) <= power::MAX_TOTAL_MA);
}

#[test]
fn steno_without_brain_breathes() {
    let mut r = Rig::new();
    // the look, not the current cap
    r.uncapped = true;
    r.slot = 2;
    r.brain = Brain::Up;
    let steady = r.settle().0[0];
    r.brain = Brain::Down;
    let mut vals = std::collections::HashSet::new();
    for _ in 0..300 {
        vals.insert(r.frame().1.0[0]);
    }
    assert!(vals.len() > 10);
    r.brain = Brain::Up;
    assert_eq!(r.settle().0[0], steady);
}

#[test]
fn slices_equal_a_whole_frame() {
    let mut a = Rig::new();
    let mut b = Rig::new();
    a.depth[3] = 700;
    b.depth[3] = 700;
    a.settle();
    // `b` renders in one slice
    let mut fb = Frame::BLACK;
    for _ in 0..80 {
        b.now += 16;
        let inp = Inputs {
            now_ms: b.now,
            count: NUM_LEDS,
            depth: &b.depth,
            pressed: 0,
            slot: 1,
            layer: Layer::Base,
            layer_keys: 0,
            hints: Hints::default(),
            mod_keys: 0,
            caps: 0,
            game_mode: false,
            game_keys: 0,
            wasd_mode: false,
            wasd_keys: 0,
            wasd_rocket: false,
            cal_keys: 0,
            brain: Brain::NotFitted,
            cal: CalState::Ok,
            usb: Usb::Configured,
            depth_view: false,
            rescue: false,
            led_keys: 0,
            has_depth: 0,
            pos: &GRID,
        };
        b.e.begin(&b.cfg, &inp);
        b.e.render(&b.cfg, &inp, 0, NUM_LEDS, &mut fb);
        b.e.finish(&b.cfg, &mut fb);
    }
    assert_eq!(a.frame().1.0[3], {
        // one more frame on b
        b.now += 16;
        let inp = Inputs {
            now_ms: b.now,
            count: NUM_LEDS,
            depth: &b.depth,
            pressed: 0,
            slot: 1,
            layer: Layer::Base,
            layer_keys: 0,
            hints: Hints::default(),
            mod_keys: 0,
            caps: 0,
            game_mode: false,
            game_keys: 0,
            wasd_mode: false,
            wasd_keys: 0,
            wasd_rocket: false,
            cal_keys: 0,
            brain: Brain::NotFitted,
            cal: CalState::Ok,
            usb: Usb::Configured,
            depth_view: false,
            rescue: false,
            led_keys: 0,
            has_depth: 0,
            pos: &GRID,
        };
        b.e.begin(&b.cfg, &inp);
        b.e.render(&b.cfg, &inp, 0, NUM_LEDS, &mut fb);
        b.e.finish(&b.cfg, &mut fb);
        fb.0[3]
    });
}

#[test]
fn a_stored_page_with_the_old_practice_purple_gets_raw_white_and_other_colours_stay() {
    let mut old = LedConfig::DEFAULT;
    old.colors[3] = Rgb::new(170, 0, 255); // practice, as the earlier firmware saved it
    old.colors[0] = Rgb::new(1, 2, 3);
    let loaded = LedConfig::from_page(&old.to_page()).expect("the page still loads");
    assert_eq!(loaded.colors[3], Rgb::new(255, 255, 255));
    assert_eq!(
        loaded.colors[0],
        Rgb::new(1, 2, 3),
        "a colour the owner chose stays"
    );
    // a colour that was chosen for slot 3 is kept
    old.colors[3] = Rgb::new(10, 200, 30);
    assert_eq!(
        LedConfig::from_page(&old.to_page()).unwrap().colors[3],
        Rgb::new(10, 200, 30)
    );
}

// ---- depth view ----

#[test]
fn depth_colour_endpoints_clamp_and_never_off() {
    assert_eq!(depth_colour(Some(0)), DEPTH_REST);
    assert_eq!(depth_colour(Some(1000)), DEPTH_FULL);
    assert_eq!(depth_colour(Some(1001)), DEPTH_FULL);
    assert_eq!(depth_colour(Some(u16::MAX)), DEPTH_FULL);
    let mid = depth_colour(Some(500));
    assert!(mid.r > 100 && mid.g > 100 && mid.b == 0, "{mid:?}");
    let mut last = depth_colour(Some(0));
    for d in 0..=1100u16 {
        let c = depth_colour(Some(d));
        // red and green always add up to full: no depth is ever dark
        assert_eq!(c.r as u32 + c.g as u32, 255, "{d}: {c:?}");
        assert_eq!(c.b, 0);
        assert!(c.g >= last.g && c.r <= last.r, "monotonic at {d}");
        last = c;
    }
}

#[test]
fn no_data_is_its_own_dim_colour() {
    let n = depth_colour(None);
    assert_eq!(n, DEPTH_NO_DATA);
    assert!(!n.is_black());
    // no depth ever shows it (the travel has no blue), and it is dimmer than any depth
    assert!((0..=1000).all(|d| depth_colour(Some(d)) != n));
    assert!(lum(n) < lum(depth_colour(Some(500))) / 2);
}

#[test]
fn depth_view_shows_each_keys_travel_and_no_data_keys() {
    let mut r = Rig::new();
    r.cfg.mode = Mode::Dark;
    r.depth_view = true;
    r.has_depth = !bit(7);
    r.depth[3] = 1000;
    r.depth[5] = 500;
    r.depth[7] = 1000;
    let f = r.settle();
    let rest = f.0[0];
    assert!(
        rest.r > 0 && rest.g == 0 && rest.b == 0,
        "rest is red: {rest:?}"
    );
    let full = f.0[3];
    assert!(
        full.g > 0 && full.r == 0 && full.b == 0,
        "bottom is green: {full:?}"
    );
    let mid = f.0[5];
    assert!(mid.r > 0 && mid.g > 0, "{mid:?}");
    let none = f.0[7];
    assert!(
        none.b > 0 && none.r == 0 && none.g == 0,
        "no data: {none:?}"
    );
    assert!(lum(none) < lum(rest));
    // every LED lit, even in the dark mode
    assert!(f.0.iter().all(|c| !c.is_black()), "{f:?}");
    // no glow tail: the key that came back up is red again in the next frame
    r.depth[3] = 0;
    let g = r.frame().1;
    assert_eq!(g.0[3], g.0[0]);
}

#[test]
fn depth_view_lights_at_brightness_zero_and_idle_but_not_when_switched_off() {
    let mut r = Rig::new();
    r.cfg.brightness = 0;
    let (p, _) = r.frame();
    assert!(!p.power);
    r.depth_view = true;
    let f = r.settle();
    assert!(f.0.iter().all(|c| !c.is_black()), "{f:?}");
    // idle: still on
    r.cfg.brightness = 160;
    r.cfg.idle_minutes = 1;
    r.now += 120_000;
    let (p, f) = r.frame();
    assert!(p.power && f.0.iter().all(|c| !c.is_black()));
    r.cfg.enabled = false;
    for _ in 0..60 {
        r.frame();
    }
    let (p, f) = r.frame();
    assert!(!p.power && f.all_black());
}

#[test]
fn depth_view_respects_the_cap() {
    let mut r = Rig::new();
    r.depth_view = true;
    r.cfg.brightness = 255;
    for (i, d) in r.depth.iter_mut().enumerate() {
        *d = (i as u16 * 13) % 1001;
    }
    // (the chips alone take about 76 mA, so the lowest cap that can hold is above that)
    for cap in [250u16, 90] {
        r.cfg.cap_ma = cap;
        for _ in 0..80 {
            let (_, f) = r.frame();
            assert!(power::frame_ma(&f) <= u32::from(cap), "cap {cap}");
        }
    }
}

#[test]
fn calibration_alerts_and_tests_still_draw_over_the_depth_view() {
    let mut r = Rig::new();
    r.depth_view = true;
    r.cal = CalState::Running(bit(2));
    let f = r.settle();
    assert!(
        f.0[2].g > 0 && f.0[2].r == 0,
        "done key green: {:?}",
        f.0[2]
    );
    assert!(f.0[4].r > 0 && f.0[4].g == 0);
    // the not-done keys are the dim calibration red, not the depth view's full red
    r.cal = CalState::Ok;
    let g = r.frame().1;
    assert!(g.0[4].r > f.0[4].r);
    r.e.raise(Alert::Error, r.now, 3000);
    let f = r.frame().1;
    assert!(f.all_black() || f.0.iter().all(|c| c.g == 0 && c.b == 0));
    r.e.start_test(1, r.now);
    r.now += 2000; // blue second of the colour test
    let f = r.frame().1;
    assert!(
        f.0.iter().all(|c| c.b > 0 && c.r == 0 && c.g == 0),
        "{:?}",
        f.0[0]
    );
}

#[test]
fn leaving_the_depth_view_gives_back_exactly_the_normal_frames() {
    // two rigs fed the same: layer, hints, glow from presses, caps; one goes through the depth view and back
    let setup = |r: &mut Rig| {
        r.layer = Layer::Fn;
        r.layer_keys = bit(10) | bit(11);
        r.hints.caps = bit(11);
        r.caps = bit(20);
        r.mod_keys = bit(30);
        r.has_depth = !bit(4);
    };
    let mut a = Rig::new();
    let mut b = Rig::new();
    setup(&mut a);
    setup(&mut b);
    for n in 0..200u32 {
        let d = if (40..60).contains(&n) { 900 } else { 0 };
        for r in [&mut a, &mut b] {
            r.depth[30] = d;
            r.pressed = if d > 0 { bit(30) } else { 0 };
            r.depth[12] = (n * 7 % 1000) as u16;
        }
        b.depth_view = (30..90).contains(&n);
        let fa = a.frame();
        let fb = b.frame();
        if b.depth_view {
            assert_ne!(fa.1, fb.1, "frame {n}");
        } else {
            assert_eq!(fa, fb, "frame {n}");
        }
    }
    assert_eq!(a.cfg, b.cfg);
}

// ---- ambient modes (wave, aurora, ripple) ----

#[test]
fn every_mode_has_a_name_and_survives_the_page() {
    let names: Vec<&str> = (0..Mode::COUNT)
        .map(|v| Mode::from_u8(v).unwrap().name())
        .collect();
    assert_eq!(
        names,
        [
            "solid", "reactive", "breathe", "dark", "wave", "aurora", "ripple"
        ]
    );
    assert_eq!(Mode::from_u8(Mode::COUNT), None);
    assert_eq!(LedConfig::DEFAULT.mode, Mode::Reactive, "the default stays");
    for v in 0..Mode::COUNT {
        let mut c = LedConfig::DEFAULT;
        c.mode = Mode::from_u8(v).unwrap();
        assert_eq!(LedConfig::from_page(&c.to_page()), Some(c));
    }
}

#[test]
fn ambient_modes_light_every_led_and_stay_under_the_cap() {
    for mode in [Mode::Wave, Mode::Aurora, Mode::Ripple] {
        for brightness in [LedConfig::DEFAULT.brightness, 40, 255] {
            let mut r = Rig::new();
            r.cfg.mode = mode;
            r.cfg.brightness = brightness;
            r.settle();
            for _ in 0..200 {
                let (plan, f) = r.frame();
                assert!(plan.send);
                assert!(
                    f.0.iter().all(|c| !c.is_black()),
                    "{mode:?} at {brightness}: a dark LED"
                );
                assert!(power::frame_ma(&f) <= power::MAX_TOTAL_MA, "{mode:?}");
            }
        }
    }
}

#[test]
fn ambient_base_colours_are_pastel_before_the_brightness() {
    let rip = steno_leds::fx::Ripples::new();
    for t in (0..60_000).step_by(250) {
        for &p in &GRID {
            for mode in [Mode::Wave, Mode::Aurora, Mode::Ripple] {
                let c = ambient(mode, &rip, p, t);
                let s = steno_leds::fx::saturation_pct(c);
                assert!((30..=60).contains(&s), "{mode:?} {p:?} {t}: {c:?} {s} %");
            }
        }
    }
    assert_eq!(ambient(Mode::Reactive, &rip, GRID[0], 0), Rgb::BLACK);
}

#[test]
fn the_wave_moves_smoothly_frame_to_frame_on_the_wire() {
    for mode in [Mode::Wave, Mode::Aurora] {
        let mut r = Rig::new();
        r.cfg.mode = mode;
        let mut prev = r.settle();
        let mut changed = 0;
        for _ in 0..1000 {
            let f = r.frame().1;
            for (a, b) in prev.0.iter().zip(f.0.iter()) {
                let step =
                    a.r.abs_diff(b.r)
                        .max(a.g.abs_diff(b.g))
                        .max(a.b.abs_diff(b.b));
                assert!(step <= 2, "{mode:?}: {a:?} -> {b:?}");
                changed += usize::from(a != b);
            }
            prev = f;
        }
        assert!(changed > 1000, "{mode:?} hardly moves: {changed}");
    }
}

#[test]
fn a_press_in_ripple_mode_starts_a_ring_at_its_key() {
    let mut r = Rig::new();
    let mut calm = Rig::new();
    r.cfg.mode = Mode::Ripple;
    calm.cfg.mode = Mode::Ripple;
    // compared key by key: without the cap, which scales each frame by its own total
    r.uncapped = true;
    calm.uncapped = true;
    r.settle();
    calm.settle();
    assert_eq!(r.e.ripples().live(r.now), 0);
    let key = 13 * 2 + 6;
    r.pressed = bit(key);
    let (f, base) = (r.frame().1, calm.frame().1);
    assert_eq!(r.e.ripples().live(r.now), 1);
    assert_eq!(
        r.e.ripples().level(GRID[key], r.now),
        255,
        "the ring starts at the key"
    );
    assert_ne!(f.0[key], base.0[key]);
    assert_eq!(f.0[0], base.0[0], "far keys untouched at the start");
    // held: no new ring; a release and a new press: a second one
    r.frame();
    calm.frame();
    assert_eq!(r.e.ripples().live(r.now), 1);
    r.pressed = 0;
    r.frame();
    calm.frame();
    // about 260 ms on, the ring is two keys out and the pressed key is back to the wave
    for _ in 0..13 {
        r.frame();
        calm.frame();
    }
    let (f, base) = (r.frame().1, calm.frame().1);
    assert!(
        lum(f.0[key + 2]) > lum(base.0[key + 2]),
        "{:?} vs {:?}",
        f.0[key + 2],
        base.0[key + 2]
    );
    assert_eq!(f.0[key], base.0[key]);
    r.pressed = bit(key);
    r.frame();
    calm.frame();
    assert_eq!(r.e.ripples().live(r.now), 2);
    // gone after its life
    r.pressed = 0;
    for _ in 0..120 {
        r.frame();
        calm.frame();
    }
    assert_eq!(r.e.ripples().live(r.now), 0);
    assert_eq!(r.frame().1, calm.frame().1);
}

#[test]
fn presses_start_no_ring_in_the_other_modes() {
    for mode in [Mode::Wave, Mode::Aurora, Mode::Reactive] {
        let mut r = Rig::new();
        r.cfg.mode = mode;
        r.settle();
        r.pressed = bit(3);
        r.frame();
        assert_eq!(r.e.ripples().live(r.now), 0, "{mode:?}");
    }
}

// ---- brightness: hue, glide, knob steps ----

/// The exact final value of channel `v` at brightness `b` (gamma 2.2 on both).
fn ideal(v: u8, b: f64) -> f64 {
    255.0 * (f64::from(v) / 255.0).powf(2.2) * (b / 255.0).powf(2.2)
}

#[test]
fn the_linear_table_is_the_formula() {
    for i in 0..256 {
        let want = (f64::from(gamma::LINEAR_ONE) * (i as f64 / 255.0).powf(2.2)).round() as u32;
        assert_eq!(gamma::LINEAR[i], want, "{i}");
    }
    assert_eq!(gamma::LINEAR[256], gamma::LINEAR[255]);
    assert_eq!(gamma::linear_of_level(255 << 8), gamma::LINEAR_ONE);
    // interpolated levels rise with the level
    let mut last = 0;
    for l in 0..=(255u32 << 8) {
        let v = gamma::linear_of_level(l as u16);
        assert!(v >= last, "{l}");
        last = v;
    }
    // at full brightness the colour is the gamma table's, within a count
    for v in 0..=255u8 {
        let c = gamma::scale_lit(Rgb::new(v, v, v), 255 << 8);
        assert!(c.r.abs_diff(GAMMA[v as usize]) <= 1, "{v}: {c:?}");
    }
}

/// 2026-12-28 (owner): "the brightness hard changes the colours rather than scaling right". Every channel of the
/// profile colours (and of every level the looks use) is the exact value rounded, from the top down to the dimmest
/// step, so the hue is what 8 bits can hold; a weak channel is never lifted on its own (the old path made a dim
/// red-orange orange, a dim blue cyan).
#[test]
fn a_colour_keeps_its_hue_at_every_brightness() {
    let mut colours: Vec<Rgb> = DEFAULT_COLORS.to_vec();
    colours.extend(DEFAULT_COLORS.iter().map(|c| c.scale(64)));
    colours.extend(DEFAULT_COLORS.iter().map(|c| c.scale(160)));
    colours.push(Rgb::new(0, 200, 255));
    colours.push(Rgb::new(255, 170, 0));
    for c in colours {
        for level in (1..=(u32::from(LedConfig::MAX_BRIGHTNESS) << 8)).step_by(37) {
            let b = f64::from(level) / 256.0;
            let out = gamma::scale_lit(c, level as u16);
            let want = [ideal(c.r, b), ideal(c.g, b), ideal(c.b, b)];
            let got = [out.r, out.g, out.b];
            let max = want.iter().copied().fold(0.0, f64::max);
            if max * 256.0 < 255.5 {
                // under one count: the dimmest visible step, the strongest channel at 1, any with half its share too,
                // the rest dark (a weak channel is not lifted on its own)
                for (w, g) in want.iter().zip(got) {
                    let lit = *w > 0.0 && *w * 2.0 >= max;
                    assert_eq!(g, u8::from(lit), "{c:?} at {b:.2}: {out:?}");
                }
                continue;
            }
            for (w, g) in want.iter().zip(got) {
                assert!(
                    (f64::from(g) - w).abs() <= 0.51,
                    "{c:?} at {b:.2}: {out:?}, want {want:?}"
                );
            }
        }
    }
}

/// Through the engine: the gaming colour (red-orange) at every brightness from the top down keeps its green share,
/// so it never turns orange as it dims.
#[test]
fn the_engine_dims_a_profile_colour_without_shifting_it() {
    for b in (8..=LedConfig::MAX_BRIGHTNESS).rev().step_by(8) {
        let mut r = Rig::new();
        r.uncapped = true;
        r.slot = 0;
        r.cfg.mode = Mode::Solid;
        r.cfg.brightness = b;
        let c = r.settle().0[30];
        let base = DEFAULT_COLORS[0].scale(160);
        // the base curve's level at this setting (uncapped: its full is full)
        let level = f64::from(r.cfg.base_curve.apply(
            u32::from(b) << 8,
            u32::from(LedConfig::BASE_FLOOR) << 8,
            u32::from(steno_leds::color::Rgb16::MAX),
        )) / 256.0;
        let want = [ideal(base.r, level), ideal(base.g, level)];
        if want[0] < 0.5 {
            // the dimmest visible step: red alone, the weak green not lifted
            assert_eq!((c.r, c.g, c.b), (1, 0, 0), "{b}");
            continue;
        }
        assert!(
            (f64::from(c.r) - want[0]).abs() <= 0.51,
            "{b}: {c:?} {want:?}"
        );
        assert!(
            (f64::from(c.g) - want[1]).abs() <= 0.51,
            "{b}: {c:?} {want:?}"
        );
    }
}

/// A jump of the setting is a short fade: the light rises every frame without a cut, and lands on the setting.
#[test]
fn a_brightness_change_glides() {
    let mut r = Rig::new();
    r.uncapped = true;
    r.cfg.mode = Mode::Solid;
    r.cfg.brightness = 8;
    let start = lum(r.settle().0[30]);
    r.cfg.brightness = LedConfig::MAX_BRIGHTNESS;
    let mut last = start;
    let mut frames = 0;
    for _ in 0..60 {
        let l = lum(r.frame().1.0[30]);
        assert!(l >= last, "never back down");
        last = l;
        frames += 1;
        if frames == 1 {
            assert!(
                l < start + (lum(Rig::new().settle().0[30]) - start) / 2,
                "not a cut"
            );
        }
    }
    let mut top = Rig::new();
    top.uncapped = true;
    top.cfg.mode = Mode::Solid;
    top.cfg.brightness = LedConfig::MAX_BRIGHTNESS;
    assert_eq!(last, lum(top.settle().0[30]), "lands on the setting");
}

/// Holding the knob deep (a step of `KNOB_STEP` every 36 ms, the knob's top rate) is a ramp: the light changes a
/// little every frame, the largest change of one frame far below the jump of the old 24-step key.
#[test]
fn the_knob_ramp_has_no_visible_jumps() {
    let mut r = Rig::new();
    r.uncapped = true;
    r.cfg.mode = Mode::Solid;
    r.cfg.colors[1] = Rgb::WHITE;
    r.cfg.brightness = 0;
    r.settle();
    // from where a white key is about 10 counts a channel: below that every count is itself a visible step (8-bit
    // PWM in the LED; dithering would be needed there)
    r.cfg.brightness = 96;
    let mut prev = lum(r.settle().0[30]);
    let mut worst_rel = 0.0f64;
    let mut t = 0;
    while r.cfg.brightness < LedConfig::MAX_BRIGHTNESS {
        if t % 36 < 16 {
            r.cfg.nudge_brightness(1);
        }
        t += 16;
        let l = lum(r.frame().1.0[30]);
        assert!(l >= prev);
        worst_rel = worst_rel.max(f64::from(l - prev) / f64::from(prev.max(1)));
        prev = l;
    }
    // one frame never brightens by more than a sixth (the 24-step key from 96 to 120 made it about 1.6 times as bright)
    assert!(worst_rel < 0.17, "{worst_rel}");
}

#[test]
fn knob_steps_stop_cleanly_at_both_ends() {
    let mut c = LedConfig::DEFAULT;
    for _ in 0..500 {
        c.nudge_brightness(1);
        assert!(c.brightness <= LedConfig::MAX_BRIGHTNESS);
    }
    assert_eq!(c.brightness, LedConfig::MAX_BRIGHTNESS);
    c.nudge_brightness(i32::MAX);
    assert_eq!(c.brightness, LedConfig::MAX_BRIGHTNESS);
    for _ in 0..500 {
        c.nudge_brightness(-1);
    }
    assert_eq!(c.brightness, LedConfig::MIN_BRIGHTNESS);
    c.nudge_brightness(i32::MIN);
    assert_eq!(c.brightness, LedConfig::MIN_BRIGHTNESS);
    assert_eq!(
        u32::from(LedConfig::MAX_BRIGHTNESS) / u32::from(LedConfig::KNOB_STEP),
        48
    );
}

/// 2026-12-28 (owner): "the LED brightness still kinda steps". Holding the knob from the dim end, the light of a dim
/// key (the reactive base, the steno look's resting level) changes in quarter counts with the dither instead of whole
/// counts: the largest change of one frame is a fraction of what 8 bits alone give, and it changes in more steps.
#[test]
fn the_dithered_knob_ramp_is_finer_at_the_dim_end() {
    use steno_leds::dither::quantize;
    for colour in [
        Rgb::WHITE,
        steno_leds::steno_look::PALETTE[0],
        DEFAULT_COLORS[1],
    ] {
        let mut r = Rig::new();
        r.uncapped = true;
        r.cfg.mode = Mode::Reactive;
        r.cfg.colors[1] = colour;
        r.cfg.brightness = 8;
        for _ in 0..80 {
            r.frame16();
        }
        let light = |c: steno_leds::color::Rgb16| -> (u32, u32) {
            let q: u32 = c.channels().iter().map(|&v| u32::from(quantize(v))).sum();
            let e = c.rounded();
            (q, 4 * (u32::from(e.r) + u32::from(e.g) + u32::from(e.b)))
        };
        let (mut prev, mut prev8) = light(r.frame16().0[30]);
        let (mut worst, mut worst8) = (0.0f64, 0.0f64);
        let (mut steps, mut steps8) = (0, 0);
        let mut t = 0;
        while r.cfg.brightness < LedConfig::MAX_BRIGHTNESS {
            if t % 36 < 16 {
                r.cfg.nudge_brightness(1);
            }
            t += 16;
            let (l, l8) = light(r.frame16().0[30]);
            assert!(l >= prev && l8 >= prev8, "{colour:?}");
            worst = worst.max(f64::from(l - prev) / f64::from(prev.max(4)));
            worst8 = worst8.max(f64::from(l8 - prev8) / f64::from(prev8.max(4)));
            steps += u32::from(l != prev);
            steps8 += u32::from(l8 != prev8);
            (prev, prev8) = (l, l8);
        }
        assert!(
            worst * 2.0 <= worst8 && steps >= steps8 * 2,
            "{colour:?}: worst step {worst:.3} (8 bits {worst8:.3}), {steps} steps (8 bits {steps8})"
        );
    }
}

// ---- the rescue light (Fn tapped twice and held) ----

const LED_KEY: usize = 3;
const LAYER_KEY: usize = 5;
const OTHER_KEY: usize = 7;

/// The Fn layer held: a LED key, another layer key.
fn fn_rig(cfg: impl FnOnce(&mut LedConfig)) -> Rig {
    let mut r = Rig::new();
    cfg(&mut r.cfg);
    r.layer = Layer::Fn;
    r.led_keys = bit(LED_KEY);
    r.layer_keys = bit(LED_KEY) | bit(LAYER_KEY);
    r
}

/// What the rescue light shows at brightness `b`, after gamma.
fn assert_rescue_look(f: &Frame, set: u8) {
    // the effects' level at the setting, at least the rescue light's floor
    let level = LedConfig::DEFAULT
        .effect_curve
        .apply(
            u32::from(set) << 8,
            u32::from(LedConfig::EFFECT_FLOOR) << 8,
            u32::from(steno_leds::color::Rgb16::MAX),
        )
        .max(u32::from(RESCUE_BRIGHTNESS) << 8) as u16;
    let fix = |c: Rgb| gamma::scale_lit(c, level);
    assert_eq!(f.0[LED_KEY], fix(RESCUE_LED_KEY), "LED keys white");
    assert_eq!(f.0[LAYER_KEY], fix(Layer::Fn.color().scale(110)));
    assert_eq!(f.0[OTHER_KEY], Rgb::BLACK, "keys without an Fn action");
    assert!(lum(f.0[LED_KEY]) > 2 * lum(f.0[LAYER_KEY]));
    assert!(!f.0[LAYER_KEY].is_black());
}

#[test]
fn rescue_raises_only_what_is_below_the_floor() {
    let floor = RESCUE_BRIGHTNESS;
    for set in [0, 24, floor - 1, floor, 160, 192] {
        let mut r = fn_rig(|c| c.brightness = set);
        r.settle();
        r.rescue = true;
        let f = r.settle();
        assert_rescue_look(&f, set);
        assert_eq!(r.cfg.brightness, set, "the setting is not touched");
    }
}

#[test]
fn rescue_lights_when_switched_off_dark_or_idle() {
    type Set = fn(&mut LedConfig);
    let cases: [(Set, u8); 3] = [
        // switched off counts as dark: the floor
        (|c| c.enabled = false, 0),
        (|c| c.mode = Mode::Dark, 160),
        (|c| c.idle_minutes = 1, 160),
    ];
    for (n, (set, shown)) in cases.into_iter().enumerate() {
        let mut r = fn_rig(set);
        r.settle();
        r.now += 120_000;
        r.rescue = true;
        // lit at once (after the supply's 20 ms), with no fade
        r.frame();
        r.frame();
        let (plan, f) = r.frame();
        assert!(plan.power && plan.send, "case {n}");
        assert_rescue_look(&f, shown);
    }
}

#[test]
fn letting_go_of_rescue_restores_what_was_there() {
    type Set = fn(&mut LedConfig);
    let cases: [Set; 4] = [
        |_| {},
        |c| c.brightness = 0,
        |c| c.enabled = false,
        |c| c.brightness = 24,
    ];
    for (n, set) in cases.into_iter().enumerate() {
        let mut plain = fn_rig(set);
        plain.settle();
        let (want_plan, want) = plain.frame();
        let mut r = fn_rig(set);
        r.settle();
        r.rescue = true;
        r.settle();
        r.rescue = false;
        // the very next frame, no fade out of the rescue light
        let (after, f) = r.frame();
        assert_eq!(after, want_plan, "case {n}");
        assert_eq!(f, want, "case {n}");
    }
}

#[test]
fn rescue_keeps_the_usb_rule_and_the_cap() {
    for usb in [Usb::Unconfigured, Usb::Suspended] {
        let mut r = fn_rig(|c| c.enabled = false);
        r.usb = usb;
        r.rescue = true;
        r.settle();
        assert!(!r.frame().0.power);
    }
    let mut r = fn_rig(|c| {
        c.brightness = 0;
        c.cap_ma = 90;
    });
    r.layer_keys = !0;
    r.led_keys = !0;
    r.rescue = true;
    r.settle();
    assert!(r.e.last_ma <= 90);
    assert!(r.e.last_limit < 256, "the cap did scale it");
}

/// The steno slot's look gives way too: on the Fn layer only the layer's keys and the LED keys are lit.
#[test]
fn rescue_shows_the_fn_layer_in_the_steno_slot() {
    let mut r = fn_rig(|c| c.brightness = 0);
    r.slot = 2;
    r.settle();
    r.rescue = true;
    let f = r.settle();
    assert_rescue_look(&f, 0);
}

// ---- game mode indicator (R1C1 on the board) ----

/// Every resting look: each mode, in each profile slot (the steno slot draws the steno look).
const LOOKS: [Mode; 7] = [
    Mode::Solid,
    Mode::Reactive,
    Mode::Breathe,
    Mode::Dark,
    Mode::Wave,
    Mode::Aurora,
    Mode::Ripple,
];

/// `n` frames in 1/256 counts; the last.
fn settle16(r: &mut Rig, n: usize) -> steno_leds::color::Frame16 {
    let mut f = steno_leds::color::Frame16::BLACK;
    for _ in 0..n {
        f = r.frame16();
    }
    f
}

/// The game indicator's pink (`GAME_ON`, `HINT_GAME`) as it comes out: red first, blue under it, no green.
fn is_pink(c: steno_leds::color::Rgb16) -> bool {
    c.g == 0 && c.r > c.b && c.b > 0
}

/// A rig and its twin with the same settings: one with game mode on, one off.
fn game_rigs(mode: Mode, slot: u8, brightness: u8) -> (Rig, Rig) {
    let mk = |on| {
        let mut r = Rig::new();
        r.cfg.mode = mode;
        r.cfg.brightness = brightness;
        r.slot = slot;
        r.game_mode = on;
        // key by key between two rigs
        r.uncapped = true;
        r
    };
    (mk(true), mk(false))
}

#[test]
fn game_mode_on_lights_the_game_key_pink_in_every_look_and_off_leaves_it_alone() {
    for brightness in [
        LedConfig::MIN_BRIGHTNESS,
        96,
        160,
        LedConfig::MAX_BRIGHTNESS,
    ] {
        for mode in LOOKS {
            for slot in 0..4u8 {
                let (mut on, mut off) = game_rigs(mode, slot, brightness);
                // the same rig with no indicator key at all: what the key shows without the feature
                let mut none = Rig::new();
                none.cfg = off.cfg;
                none.slot = slot;
                none.uncapped = true;
                none.game_keys = 0;
                none.game_mode = true;
                let (a, b, n) = (
                    settle16(&mut on, 80),
                    settle16(&mut off, 80),
                    settle16(&mut none, 80),
                );
                let what = format!("{mode:?} slot {slot} brightness {brightness}");
                assert!(is_pink(a.0[GAME_LED]), "{what}: on {:?}", a.0[GAME_LED]);
                assert_ne!(a.0[GAME_LED], b.0[GAME_LED], "{what}");
                // off: no indicator, the key looks like any other
                assert_eq!(b.0[GAME_LED], n.0[GAME_LED], "{what}: off");
                // only the game key changes (ambient modes move with the clock: both rigs share it)
                for i in 0..NUM_LEDS {
                    if i != GAME_LED {
                        assert_eq!(a.0[i], b.0[i], "{what}: LED {i}");
                    }
                }
            }
        }
    }
}

#[test]
fn the_game_indicator_is_as_bright_as_caps_and_reads_against_the_gaming_red() {
    let (mut on, _) = game_rigs(Mode::Solid, 0, 160);
    let mut caps = Rig::new();
    caps.cfg = on.cfg;
    caps.slot = 0;
    caps.uncapped = true;
    caps.caps = bit(GAME_LED);
    let (g, c) = (
        settle16(&mut on, 80).0[GAME_LED],
        settle16(&mut caps, 80).0[GAME_LED],
    );
    // the same level as the Caps Lock indicator (both 200 of 255 before the brightness): the red channels match
    assert_eq!(g.r, c.r, "{g:?} {c:?}");
    // the gaming profile is red-orange with no blue: the indicator's blue is what tells it apart
    let red = settle16(&mut on, 1).0[GAME_LED + 1];
    assert_eq!(red.b, 0, "{red:?}");
    assert!(is_pink(g), "{g:?}");
}

#[test]
fn game_mode_shows_while_fn_is_held_bright_pink_on_dim_white_off() {
    for mode in LOOKS {
        for slot in 0..4u8 {
            let (mut on, mut off) = game_rigs(mode, slot, 160);
            for r in [&mut on, &mut off] {
                r.layer = Layer::Fn;
                // the game key and a plain Fn key
                r.layer_keys = bit(GAME_LED) | bit(GAME_LED + 1);
                r.hints.game = bit(GAME_LED);
            }
            let (a, b) = (settle16(&mut on, 80), settle16(&mut off, 80));
            let what = format!("{mode:?} slot {slot}");
            let (pink, white) = (a.0[GAME_LED], b.0[GAME_LED]);
            assert!(is_pink(pink), "{what}: {pink:?}");
            // off: a dim neutral white, nothing like the pink, and not the Fn layer's cyan
            assert!(
                white.r == white.g && white.g == white.b && white.r > 0,
                "{what}: {white:?}"
            );
            assert!(white.r * 3 < pink.r, "{what}: dim against the pink");
            let cyan = b.0[GAME_LED + 1];
            assert!(cyan.r == 0 && cyan.b > 0, "{what}: {cyan:?}");
            // brighter than the indicator off Fn: holding Fn makes it stand out more
            let mut base = game_rigs(mode, slot, 160).0;
            assert!(pink.r > settle16(&mut base, 80).0[GAME_LED].r, "{what}");
        }
    }
}

#[test]
fn game_mode_shows_on_the_other_layers_and_under_the_rescue_light() {
    for layer in [Layer::Mouse, Layer::Nav, Layer::NoHrm, Layer::Cmd] {
        let (mut on, mut off) = game_rigs(Mode::Reactive, 1, 160);
        on.layer = layer;
        off.layer = layer;
        let (a, b) = (settle16(&mut on, 80), settle16(&mut off, 80));
        assert!(is_pink(a.0[GAME_LED]), "{layer:?}");
        assert!(!is_pink(b.0[GAME_LED]), "{layer:?}");
    }
    let (mut on, _) = game_rigs(Mode::Dark, 1, 160);
    on.cfg.enabled = false;
    on.rescue = true;
    on.layer = Layer::Fn;
    assert!(is_pink(settle16(&mut on, 10).0[GAME_LED]), "rescue light");
}

#[test]
fn game_mode_shows_in_the_depth_view_while_its_key_is_at_rest() {
    let (mut on, mut off) = game_rigs(Mode::Reactive, 1, 160);
    on.depth_view = true;
    off.depth_view = true;
    let (a, b) = (settle16(&mut on, 80), settle16(&mut off, 80));
    assert!(is_pink(a.0[GAME_LED]), "{:?}", a.0[GAME_LED]);
    // off: the depth view's red at rest, like every key
    assert_eq!(b.0[GAME_LED], b.0[GAME_LED + 1]);
    // pressed, the key shows its travel like the others
    on.depth[GAME_LED] = 600;
    off.depth[GAME_LED] = 600;
    let (a, b) = (on.frame16(), off.frame16());
    assert_eq!(a.0[GAME_LED], b.0[GAME_LED]);
    assert!(a.0[GAME_LED].g > 0);
}

#[test]
fn game_mode_survives_the_knob_meter_and_a_brightness_edit_in_dark_mode() {
    let (mut on, _) = game_rigs(Mode::Dark, 1, 96);
    // the meter's row: R5 on the board, here the bottom row of the grid (never the game key)
    on.e.knob_ui.row = core::array::from_fn(|n| (60 + n) as u8);
    settle16(&mut on, 80);
    on.cfg.nudge_brightness(3);
    on.e.knob_ui.touch();
    let f = on.frame16();
    assert!(on.e.knob_ui.editing(on.now));
    assert!(is_pink(f.0[GAME_LED]), "{:?}", f.0[GAME_LED]);
}

#[test]
fn a_running_calibration_alerts_and_tests_cover_the_game_indicator() {
    let (mut on, mut off) = game_rigs(Mode::Reactive, 1, 160);
    on.cal = CalState::Running(0);
    off.cal = CalState::Running(0);
    assert_eq!(settle16(&mut on, 80), settle16(&mut off, 80), "calibration");
    let (mut on, mut off) = game_rigs(Mode::Reactive, 1, 160);
    let now = on.now;
    on.e.raise(Alert::Error, now, 60_000);
    off.e.raise(Alert::Error, now, 60_000);
    assert_eq!(settle16(&mut on, 80), settle16(&mut off, 80), "alert");
    let (mut on, mut off) = game_rigs(Mode::Reactive, 1, 160);
    let now = on.now;
    let _ = on.e.start_test(1, now);
    let _ = off.e.start_test(1, now);
    assert_eq!(
        settle16(&mut on, 80),
        settle16(&mut off, 80),
        "test pattern"
    );
    // and the calibration-needed key (its own LED) still blinks: the game key is another
    let (mut on, mut off) = game_rigs(Mode::Reactive, 1, 160);
    on.cal = CalState::Needed;
    off.cal = CalState::Needed;
    for _ in 0..200 {
        let (a, b) = (on.frame16(), off.frame16());
        assert_eq!(a.0[0], b.0[0]);
    }
}

/// What the game key shows frame by frame for `ms` after game mode changes to `to` (16 ms frames), beside a twin
/// already in that state (the rest of the board must match it).
fn game_flash_run(
    to: bool,
    ms: u32,
) -> Vec<(u32, steno_leds::color::Rgb16, steno_leds::color::Rgb16)> {
    let (mut r, mut twin) = game_rigs(Mode::Reactive, 1, 160);
    r.game_mode = !to;
    twin.game_mode = to;
    settle16(&mut r, 80);
    settle16(&mut twin, 80);
    r.game_mode = to;
    // times from the first frame that sees the change
    let start = r.now + 16;
    let mut out = Vec::new();
    for _ in 0..ms / 16 {
        let (f, t) = (r.frame16(), twin.frame16());
        for i in 0..NUM_LEDS {
            if i != GAME_LED {
                assert_eq!(f.0[i], t.0[i], "LED {i}");
            }
        }
        out.push((r.now - start, f.0[GAME_LED], t.0[GAME_LED]));
    }
    out
}

#[test]
fn turning_game_mode_on_flashes_its_key_pink_twice_then_steady() {
    let run = game_flash_run(true, 800);
    let lit: Vec<bool> = run.iter().map(|&(_, c, _)| is_pink(c)).collect();
    // two pulses: lit, dark, lit, then the steady indicator (lit again for good)
    let mut edges = Vec::new();
    for (n, w) in lit.windows(2).enumerate() {
        if w[0] != w[1] {
            edges.push(run[n + 1].0);
        }
    }
    assert!(lit[0], "the first frame after the change is lit");
    assert_eq!(edges.len(), 4, "{edges:?}");
    assert!(*edges.last().unwrap() <= 400, "over in 400 ms: {edges:?}");
    // the pulses are the full pink (`HINT_GAME`), brighter than the steady indicator after them
    let pulse = run[0].1;
    for &(t, c, steady) in &run {
        if t > GAME_FLASH_ON_MS {
            assert_eq!(c, steady, "{t} ms: steady");
        }
    }
    assert!(pulse.r > run.last().unwrap().1.r);
}

#[test]
fn turning_game_mode_off_flashes_its_key_white_once() {
    let run = game_flash_run(false, 800);
    let white = |c: steno_leds::color::Rgb16| c.r > 0 && c.r == c.g && c.g == c.b;
    let flash: Vec<u32> = run
        .iter()
        .filter(|&&(_, c, _)| white(c))
        .map(|&(t, ..)| t)
        .collect();
    assert!(!flash.is_empty() && flash[0] == run[0].0, "{flash:?}");
    // one run of frames, over within 400 ms
    assert!(flash.windows(2).all(|w| w[1] - w[0] == 16), "{flash:?}");
    assert!(*flash.last().unwrap() <= 400);
    for &(t, c, twin) in &run {
        if t > GAME_FLASH_OFF_MS {
            assert_eq!(c, twin, "{t} ms: as if it had always been off");
        }
    }
}

#[test]
fn the_game_flash_covers_the_glow_of_the_key_that_toggled_it() {
    let (mut r, _) = game_rigs(Mode::Reactive, 1, 160);
    r.layer = Layer::Fn;
    r.layer_keys = bit(GAME_LED);
    r.hints.game = bit(GAME_LED);
    r.game_mode = false;
    settle16(&mut r, 80);
    // Fn + the game key, pressed deep: game mode goes on
    r.depth[GAME_LED] = 900;
    r.pressed = bit(GAME_LED);
    r.game_mode = true;
    let f = r.frame16();
    assert!(
        is_pink(f.0[GAME_LED]),
        "on: the pink pulse over the glow {:?}",
        f.0[GAME_LED]
    );
}

#[test]
fn no_flash_at_power_up_with_game_mode_already_on() {
    let (mut r, _) = game_rigs(Mode::Reactive, 1, 160);
    let mut seen = Vec::new();
    for _ in 0..80 {
        seen.push(r.frame16().0[GAME_LED]);
    }
    // the fade in, never a dark pulse once lit
    let first_lit = seen.iter().position(|c| is_pink(*c)).unwrap();
    assert!(seen[first_lit..].iter().all(|c| is_pink(*c)), "{seen:?}");
}

#[test]
fn game_flash_timings() {
    assert_eq!(game_flash(true, 0), Some(HINT_GAME));
    assert_eq!(game_flash(true, 99), Some(HINT_GAME));
    assert_eq!(game_flash(true, 100), Some(Rgb::BLACK));
    assert_eq!(game_flash(true, 180), Some(HINT_GAME));
    assert_eq!(game_flash(true, 280), Some(Rgb::BLACK));
    assert_eq!(game_flash(true, GAME_FLASH_ON_MS), None);
    assert_eq!(game_flash(false, 0), Some(Rgb::WHITE));
    assert_eq!(game_flash(false, GAME_FLASH_OFF_MS), None);
    const { assert!(GAME_FLASH_ON_MS <= 400 && GAME_FLASH_OFF_MS <= 400) };
}

#[test]
fn low_power_and_switched_off_leds_show_no_game_indicator_and_no_flash() {
    // the low-power profile, unplugged, or a suspended host: the LEDs are off whatever game mode does
    for usb in [Usb::Unconfigured, Usb::Suspended] {
        let (mut r, _) = game_rigs(Mode::Solid, 0, 160);
        r.usb = usb;
        for n in 0..100 {
            if n % 10 == 9 {
                r.game_mode = !r.game_mode;
            }
            let (plan, f) = r.frame();
            assert!(!plan.power && f.all_black(), "{usb:?}");
        }
    }
    // the LEDs switched off (on / off key, `leds off`): nothing either
    let (mut r, _) = game_rigs(Mode::Solid, 0, 160);
    r.cfg.enabled = false;
    for n in 0..100 {
        if n % 10 == 9 {
            r.game_mode = !r.game_mode;
        }
        let (plan, f) = r.frame();
        assert!(!plan.power && f.all_black());
    }
}

#[test]
fn the_game_indicator_stays_under_the_cap() {
    let (mut r, _) = game_rigs(Mode::Solid, 0, LedConfig::MAX_BRIGHTNESS);
    r.uncapped = false;
    r.cfg.colors = [Rgb::WHITE; SLOTS];
    r.depth = [1000; NUM_LEDS];
    r.pressed = !0;
    for n in 0..200 {
        if n % 30 == 29 {
            r.game_mode = !r.game_mode;
        }
        let f = r.frame().1;
        assert!(power::frame_ma(&f) <= power::MAX_TOTAL_MA);
        assert!(r.e.last_ma <= power::MAX_TOTAL_MA);
    }
}

// ---- analog WASD indicator (the slot's four WASD keys on the board) ----

/// The WASD indicator's gold (`WASD_ON`, `HINT_WASD`) as it comes out: red first, green a good part of it (the gaming
/// red-orange and the Caps amber have far less), no blue.
fn is_gold(c: steno_leds::color::Rgb16) -> bool {
    c.b == 0 && c.g > 0 && c.r > c.g && u32::from(c.g) * 10 > u32::from(c.r) * 4
}

/// Fn held with the WASD mode key (Fn+G) on the layer, as the default keymap has it in gaming, typing and steno.
fn fn_layer(r: &mut Rig) {
    r.layer = Layer::Fn;
    r.layer_keys = bit(WASD_TOGGLE_LED);
    r.hints.wasd = bit(WASD_TOGGLE_LED);
}

/// A rig and its twin with the same settings: one with analog WASD on, one off.
fn wasd_rigs(mode: Mode, slot: u8, brightness: u8) -> (Rig, Rig) {
    let mk = |on| {
        let mut r = Rig::new();
        r.cfg.mode = mode;
        r.cfg.brightness = brightness;
        r.slot = slot;
        r.wasd_mode = on;
        r.uncapped = true;
        r
    };
    (mk(true), mk(false))
}

/// The gaming slot's analog WASD lights its four keys gold while gaming is the profile, in every look; in typing,
/// steno and raw (no Fn held) it colours nothing, on or off.
#[test]
fn analog_wasd_on_lights_its_four_keys_gold_in_gaming_in_every_look_and_nowhere_else() {
    for brightness in [
        LedConfig::MIN_BRIGHTNESS,
        96,
        160,
        LedConfig::MAX_BRIGHTNESS,
    ] {
        for mode in LOOKS {
            for slot in 0..4u8 {
                let (mut on, mut off) = wasd_rigs(mode, slot, brightness);
                // the same rig with no WASD keys at all: what the keys show without the feature
                let mut none = Rig::new();
                none.cfg = off.cfg;
                none.slot = slot;
                none.uncapped = true;
                none.wasd_keys = 0;
                none.wasd_mode = true;
                let (a, b, n) = (
                    settle16(&mut on, 80),
                    settle16(&mut off, 80),
                    settle16(&mut none, 80),
                );
                let what = format!("{mode:?} slot {slot} brightness {brightness}");
                for l in WASD_LEDS {
                    if slot == GAMING_SLOT {
                        assert!(is_gold(a.0[l]), "{what}: on, LED {l} {:?}", a.0[l]);
                        assert_ne!(a.0[l], b.0[l], "{what}: LED {l}");
                    } else {
                        // the gaming slot's mode is not this profile's: its keys type, nothing shows
                        assert_eq!(a.0[l], n.0[l], "{what}: not gaming, LED {l}");
                    }
                    // off: no indicator, the key looks like any other
                    assert_eq!(b.0[l], n.0[l], "{what}: off, LED {l}");
                    // the four keys alike
                    if slot == GAMING_SLOT {
                        assert_eq!(a.0[l], a.0[WASD_LEDS[0]], "{what}: LED {l}");
                    }
                }
                // only the four keys change
                for i in 0..NUM_LEDS {
                    if WASD_MASK & bit(i) == 0 {
                        assert_eq!(a.0[i], b.0[i], "{what}: LED {i}");
                    }
                }
            }
        }
    }
}

#[test]
fn the_wasd_gold_is_no_profile_colour_nor_the_game_pink_and_as_bright_as_caps() {
    // in the colour itself: every profile background and the pink differ from it in a whole channel
    for (n, c) in DEFAULT_COLORS.iter().enumerate() {
        let far = |a: u8, b: u8| a.abs_diff(b) >= 100;
        assert!(
            far(c.r, HINT_WASD.r) || far(c.g, HINT_WASD.g) || far(c.b, HINT_WASD.b),
            "profile {n} {c:?}"
        );
    }
    assert_ne!(HINT_WASD, HINT_GAME);
    const { assert!(HINT_GAME.b > 100 && HINT_WASD.b == 0 && HINT_WASD.g >= 200 && HINT_GAME.g == 0) };
    // as it comes out, beside each profile's own keys (outside gaming: the preview while Fn is held)
    for slot in [0u8, 1, 3] {
        let (mut on, _) = wasd_rigs(Mode::Solid, slot, 160);
        if slot != GAMING_SLOT {
            fn_layer(&mut on);
        }
        let f = settle16(&mut on, 80);
        let (w, bg) = (f.0[WASD_LEDS[0]], f.0[WASD_LEDS[0] + 1]);
        assert!(is_gold(w), "slot {slot}: {w:?}");
        assert!(
            !is_gold(bg),
            "slot {slot}: the background {bg:?} is not gold"
        );
    }
    // the game indicator beside it stays pink: the two never look alike
    let (mut on, _) = wasd_rigs(Mode::Solid, 0, 160);
    on.game_mode = true;
    let f = settle16(&mut on, 80);
    assert!(is_pink(f.0[GAME_LED]) && !is_gold(f.0[GAME_LED]));
    assert!(is_gold(f.0[WASD_LEDS[0]]) && !is_pink(f.0[WASD_LEDS[0]]));
    // the level of the Caps Lock indicator (200 of 255 before the brightness): the red channels match
    let (mut on, _) = wasd_rigs(Mode::Solid, 0, 160);
    let mut caps = Rig::new();
    caps.cfg = on.cfg;
    caps.slot = 0;
    caps.uncapped = true;
    caps.caps = bit(WASD_LEDS[0]);
    let (w, c) = (
        settle16(&mut on, 80).0[WASD_LEDS[0]],
        settle16(&mut caps, 80).0[WASD_LEDS[0]],
    );
    assert_eq!(w.r, c.r, "{w:?} {c:?}");
    // and not the Caps amber: far more green
    assert!(w.g > c.g * 2, "{w:?} {c:?}");
}

#[test]
fn analog_wasd_shows_while_fn_is_held_bright_gold_on_dim_white_off() {
    for mode in LOOKS {
        for slot in 0..4u8 {
            let (mut on, mut off) = wasd_rigs(mode, slot, 160);
            for r in [&mut on, &mut off] {
                r.layer = Layer::Fn;
                // the toggle, a plain Fn key, and W A S D themselves doing something on the layer too
                r.layer_keys = bit(WASD_TOGGLE_LED) | bit(WASD_TOGGLE_LED + 1) | WASD_MASK;
                r.hints.wasd = bit(WASD_TOGGLE_LED);
            }
            let (a, b) = (settle16(&mut on, 80), settle16(&mut off, 80));
            let what = format!("{mode:?} slot {slot}");
            let (gold, white) = (a.0[WASD_TOGGLE_LED], b.0[WASD_TOGGLE_LED]);
            assert!(is_gold(gold), "{what}: {gold:?}");
            // off: a dim neutral white, nothing like the gold, and not the Fn layer's cyan
            assert!(
                white.r == white.g && white.g == white.b && white.r > 0,
                "{what}: {white:?}"
            );
            assert!(white.r * 3 < gold.r, "{what}: dim against the gold");
            let cyan = b.0[WASD_TOGGLE_LED + 1];
            assert!(cyan.r == 0 && cyan.b > 0, "{what}: {cyan:?}");
            // the toggle is brighter than the indicator on W A S D, which stays on over the Fn layer
            for l in WASD_LEDS {
                assert!(is_gold(a.0[l]), "{what}: LED {l} {:?}", a.0[l]);
                assert!(gold.r > a.0[l].r, "{what}: the toggle stands out");
                assert!(!is_gold(b.0[l]), "{what}: off, LED {l}");
            }
        }
    }
}

#[test]
fn analog_wasd_shows_on_the_other_layers_and_under_the_rescue_light() {
    for layer in [Layer::Mouse, Layer::Nav, Layer::NoHrm, Layer::Cmd] {
        let (mut on, mut off) = wasd_rigs(Mode::Reactive, 0, 160);
        on.layer = layer;
        off.layer = layer;
        let (a, b) = (settle16(&mut on, 80), settle16(&mut off, 80));
        for l in WASD_LEDS {
            assert!(is_gold(a.0[l]), "{layer:?}");
            assert!(!is_gold(b.0[l]), "{layer:?}");
        }
    }
    let (mut on, _) = wasd_rigs(Mode::Dark, 0, 160);
    on.cfg.enabled = false;
    on.rescue = true;
    on.layer = Layer::Fn;
    let f = settle16(&mut on, 10);
    for l in WASD_LEDS {
        assert!(is_gold(f.0[l]), "rescue light: LED {l}");
    }
}

#[test]
fn analog_wasd_keys_glow_when_pressed_and_hold_the_gold_at_rest() {
    let (mut on, _) = wasd_rigs(Mode::Reactive, 0, 160);
    let rest = settle16(&mut on, 80).0[WASD_LEDS[0]];
    // the stick pushed half way: the key glows over its gold, brighter, and gold again once let go
    on.depth[WASD_LEDS[0]] = 500;
    on.pressed = bit(WASD_LEDS[0]);
    let pushed = on.frame16().0[WASD_LEDS[0]];
    assert!(lum16(pushed) > lum16(rest), "{pushed:?} {rest:?}");
    on.depth[WASD_LEDS[0]] = 0;
    on.pressed = 0;
    let after = settle16(&mut on, 60).0[WASD_LEDS[0]];
    assert_eq!(after, rest);
}

fn lum16(c: steno_leds::color::Rgb16) -> u32 {
    u32::from(c.r) + u32::from(c.g) + u32::from(c.b)
}

#[test]
fn analog_wasd_shows_in_the_depth_view_while_its_keys_are_at_rest() {
    let (mut on, mut off) = wasd_rigs(Mode::Reactive, 0, 160);
    on.depth_view = true;
    off.depth_view = true;
    let (a, b) = (settle16(&mut on, 80), settle16(&mut off, 80));
    for l in WASD_LEDS {
        assert!(is_gold(a.0[l]), "{:?}", a.0[l]);
        // off: the depth view's red at rest, like every key
        assert_eq!(b.0[l], b.0[GAME_LED + 1]);
    }
    // pushed, a key shows its travel like the others (what the stick reads)
    on.depth[WASD_LEDS[1]] = 600;
    off.depth[WASD_LEDS[1]] = 600;
    let (a, b) = (on.frame16(), off.frame16());
    assert_eq!(a.0[WASD_LEDS[1]], b.0[WASD_LEDS[1]]);
    assert!(a.0[WASD_LEDS[1]].g > 0);
    assert!(is_gold(a.0[WASD_LEDS[2]]), "the others still gold");
}

#[test]
fn analog_wasd_survives_the_knob_meter_and_a_brightness_edit_in_dark_mode() {
    let (mut on, _) = wasd_rigs(Mode::Dark, 0, 96);
    on.e.knob_ui.row = core::array::from_fn(|n| (60 + n) as u8);
    settle16(&mut on, 80);
    on.cfg.nudge_brightness(3);
    on.e.knob_ui.touch();
    let f = on.frame16();
    assert!(on.e.knob_ui.editing(on.now));
    for l in WASD_LEDS {
        assert!(is_gold(f.0[l]), "{:?}", f.0[l]);
    }
}

#[test]
fn a_running_calibration_alerts_and_tests_cover_the_wasd_indicator() {
    let (mut on, mut off) = wasd_rigs(Mode::Reactive, 0, 160);
    on.cal = CalState::Running(0);
    off.cal = CalState::Running(0);
    assert_eq!(settle16(&mut on, 80), settle16(&mut off, 80), "calibration");
    // a toggle during calibration: no flash shows through it either
    let (mut on, mut off) = wasd_rigs(Mode::Reactive, 0, 160);
    on.cal = CalState::Running(0);
    off.cal = CalState::Running(0);
    settle16(&mut on, 80);
    settle16(&mut off, 80);
    on.wasd_mode = false;
    for _ in 0..30 {
        assert_eq!(on.frame16(), off.frame16(), "calibration over the flash");
    }
    let (mut on, mut off) = wasd_rigs(Mode::Reactive, 0, 160);
    let now = on.now;
    on.e.raise(Alert::Error, now, 60_000);
    off.e.raise(Alert::Error, now, 60_000);
    assert_eq!(settle16(&mut on, 80), settle16(&mut off, 80), "alert");
    let (mut on, mut off) = wasd_rigs(Mode::Reactive, 0, 160);
    let now = on.now;
    let _ = on.e.start_test(1, now);
    let _ = off.e.start_test(1, now);
    assert_eq!(
        settle16(&mut on, 80),
        settle16(&mut off, 80),
        "test pattern"
    );
}

/// What the WASD keys show frame by frame for `ms` after analog WASD is toggled to `to` in the same slot (16 ms
/// frames), beside a twin already in that state (the rest of the board must match it). The four keys show the same.
fn wasd_flash_run(
    to: bool,
    ms: u32,
) -> Vec<(u32, steno_leds::color::Rgb16, steno_leds::color::Rgb16)> {
    let (mut r, mut twin) = wasd_rigs(Mode::Reactive, 0, 160);
    r.wasd_mode = !to;
    twin.wasd_mode = to;
    settle16(&mut r, 80);
    settle16(&mut twin, 80);
    r.wasd_mode = to;
    let start = r.now + 16;
    let mut out = Vec::new();
    for _ in 0..ms / 16 {
        let (f, t) = (r.frame16(), twin.frame16());
        for i in 0..NUM_LEDS {
            if WASD_MASK & bit(i) == 0 {
                assert_eq!(f.0[i], t.0[i], "LED {i}");
            }
        }
        for l in WASD_LEDS {
            assert_eq!(f.0[l], f.0[WASD_LEDS[0]], "the four keys flash together");
        }
        out.push((r.now - start, f.0[WASD_LEDS[0]], t.0[WASD_LEDS[0]]));
    }
    out
}

#[test]
fn turning_analog_wasd_on_flashes_its_keys_gold_twice_then_steady() {
    let run = wasd_flash_run(true, 800);
    let lit: Vec<bool> = run.iter().map(|&(_, c, _)| is_gold(c)).collect();
    let mut edges = Vec::new();
    for (n, w) in lit.windows(2).enumerate() {
        if w[0] != w[1] {
            edges.push(run[n + 1].0);
        }
    }
    assert!(lit[0], "the first frame after the toggle is lit");
    assert_eq!(edges.len(), 4, "two pulses, then steady: {edges:?}");
    assert!(*edges.last().unwrap() <= 400, "over in 400 ms: {edges:?}");
    for &(t, c, steady) in &run {
        if t > WASD_FLASH_ON_MS {
            assert_eq!(c, steady, "{t} ms: steady");
        }
    }
    // the pulses are the full gold, brighter than the steady indicator after them
    assert!(run[0].1.r > run.last().unwrap().1.r);
}

#[test]
fn turning_analog_wasd_off_flashes_its_keys_white_once() {
    let run = wasd_flash_run(false, 800);
    let white = |c: steno_leds::color::Rgb16| c.r > 0 && c.r == c.g && c.g == c.b;
    let flash: Vec<u32> = run
        .iter()
        .filter(|&&(_, c, _)| white(c))
        .map(|&(t, ..)| t)
        .collect();
    assert!(!flash.is_empty() && flash[0] == run[0].0, "{flash:?}");
    assert!(flash.windows(2).all(|w| w[1] - w[0] == 16), "{flash:?}");
    assert!(*flash.last().unwrap() <= 400);
    for &(t, c, twin) in &run {
        if t > WASD_FLASH_OFF_MS {
            assert_eq!(c, twin, "{t} ms: as if it had always been off");
        }
    }
}

#[test]
fn the_wasd_flash_covers_the_glow_of_a_held_key() {
    let (mut r, _) = wasd_rigs(Mode::Reactive, 0, 160);
    r.wasd_mode = false;
    settle16(&mut r, 80);
    // W held deep while Fn+G turns analog WASD on
    r.depth[WASD_LEDS[0]] = 900;
    r.pressed = bit(WASD_LEDS[0]);
    r.wasd_mode = true;
    let f = r.frame16();
    assert!(is_gold(f.0[WASD_LEDS[0]]), "{:?}", f.0[WASD_LEDS[0]]);
}

#[test]
fn a_profile_switch_shows_or_hides_the_gaming_wasd_without_a_flash() {
    // the gaming slot analog, typing in front: typing's keys plain, as with it off
    let (mut r, _) = wasd_rigs(Mode::Solid, 1, 160);
    let (_, mut twin) = wasd_rigs(Mode::Solid, 1, 160);
    settle16(&mut r, 80);
    settle16(&mut twin, 80);
    let same = |r: &mut Rig, twin: &mut Rig, what: &str| {
        for _ in 0..30 {
            let (a, b) = (r.frame16(), twin.frame16());
            assert_eq!(a.0[WASD_LEDS[0]], b.0[WASD_LEDS[0]], "{what}");
        }
    };
    same(&mut r, &mut twin, "typing: no gold");
    // to gaming (the game mode key, keymux's game window): gold at once, no pulses
    r.slot = GAMING_SLOT;
    for _ in 0..30 {
        twin.frame16();
        assert!(is_gold(r.frame16().0[WASD_LEDS[0]]), "steady gold");
    }
    // and back: plain at once, no white flash
    r.slot = 1;
    same(&mut r, &mut twin, "back in typing: no white flash");
    // a toggle in gaming still flashes
    r.slot = GAMING_SLOT;
    settle16(&mut r, 80);
    r.wasd_mode = false;
    let f = r.frame16().0[WASD_LEDS[0]];
    assert!(f.r > 0 && f.r == f.g && f.g == f.b, "{f:?}");
}

/// Fn+G pressed in typing, steno or raw (Fn held): the gaming slot's new mode flashes on the Fn layer (W A S D gold
/// pulses) and G takes its colour; the same step without the Fn layer in front (`wasd toggle` from the host, Fn
/// let go) shows nothing on the keys.
#[test]
fn outside_gaming_a_wasd_step_flashes_on_the_fn_layer_only() {
    for slot in [1u8, 2, 3] {
        for fn_held in [true, false] {
            let (mut r, _) = wasd_rigs(Mode::Reactive, slot, 160);
            let (_, mut twin) = wasd_rigs(Mode::Reactive, slot, 160);
            if fn_held {
                fn_layer(&mut r);
                fn_layer(&mut twin);
            }
            // the twin had the gaming slot analog all along
            r.wasd_mode = false;
            twin.wasd_mode = true;
            settle16(&mut r, 80);
            settle16(&mut twin, 80);
            r.wasd_mode = true;
            let what = format!("slot {slot} Fn {fn_held}");
            let (f, t) = (r.frame16(), twin.frame16());
            if fn_held {
                assert!(
                    is_gold(f.0[WASD_LEDS[0]]),
                    "{what}: the pulse {:?}",
                    f.0[WASD_LEDS[0]]
                );
                assert!(is_gold(f.0[WASD_TOGGLE_LED]), "{what}: G gold");
                // a pulse, brighter than the steady preview beside it
                assert!(f.0[WASD_LEDS[0]].r > t.0[WASD_LEDS[0]].r, "{what}");
                // Fn let go in the middle of the pulses: the flash is gone at once with the preview
                for rig in [&mut r, &mut twin] {
                    rig.layer = Layer::Base;
                    rig.layer_keys = 0;
                    rig.hints.wasd = 0;
                }
                let (f, t) = (r.frame16(), twin.frame16());
                assert_eq!(f.0[WASD_LEDS[0]], t.0[WASD_LEDS[0]], "{what}: let go");
                assert!(!is_gold(f.0[WASD_LEDS[0]]), "{what}: no gold without Fn");
            } else {
                assert_eq!(f, t, "{what}: nothing on the keys");
            }
        }
    }
}

/// Outside gaming the other layers (without Fn+G), the depth view and the rescue light show no WASD colour either.
#[test]
fn outside_gaming_no_layer_look_or_view_shows_the_wasd_colour() {
    for slot in [1u8, 2, 3] {
        for layer in [Layer::Mouse, Layer::Nav, Layer::NoHrm, Layer::Cmd] {
            let (mut on, mut off) = wasd_rigs(Mode::Reactive, slot, 160);
            on.layer = layer;
            off.layer = layer;
            assert_eq!(
                settle16(&mut on, 80),
                settle16(&mut off, 80),
                "slot {slot} {layer:?}"
            );
        }
        let (mut on, mut off) = wasd_rigs(Mode::Reactive, slot, 160);
        on.depth_view = true;
        off.depth_view = true;
        assert_eq!(
            settle16(&mut on, 80),
            settle16(&mut off, 80),
            "slot {slot} depth view"
        );
        let (mut on, mut off) = wasd_rigs(Mode::Dark, slot, 160);
        for r in [&mut on, &mut off] {
            r.cfg.enabled = false;
            r.rescue = true;
            r.layer = Layer::Fn;
        }
        assert_eq!(
            settle16(&mut on, 10),
            settle16(&mut off, 10),
            "slot {slot} rescue"
        );
    }
    // the depth view with Fn held shows the preview (the keys at rest)
    let (mut on, _) = wasd_rigs(Mode::Reactive, 1, 160);
    on.depth_view = true;
    fn_layer(&mut on);
    let f = settle16(&mut on, 80);
    assert!(is_gold(f.0[WASD_LEDS[0]]), "{:?}", f.0[WASD_LEDS[0]]);
}

#[test]
fn no_flash_at_power_up_with_analog_wasd_already_on() {
    let (mut r, _) = wasd_rigs(Mode::Reactive, 0, 160);
    let mut seen = Vec::new();
    for _ in 0..80 {
        seen.push(r.frame16().0[WASD_LEDS[0]]);
    }
    let first_lit = seen.iter().position(|c| is_gold(*c)).unwrap();
    assert!(seen[first_lit..].iter().all(|c| is_gold(*c)), "{seen:?}");
}

#[test]
fn wasd_flash_timings() {
    assert_eq!(wasd_flash(true, 0), Some(HINT_WASD));
    assert_eq!(wasd_flash(true, 99), Some(HINT_WASD));
    assert_eq!(wasd_flash(true, 100), Some(Rgb::BLACK));
    assert_eq!(wasd_flash(true, 180), Some(HINT_WASD));
    assert_eq!(wasd_flash(true, 280), Some(Rgb::BLACK));
    assert_eq!(wasd_flash(true, WASD_FLASH_ON_MS), None);
    assert_eq!(wasd_flash(false, 0), Some(Rgb::WHITE));
    assert_eq!(wasd_flash(false, WASD_FLASH_OFF_MS), None);
    const { assert!(WASD_FLASH_ON_MS <= 400 && WASD_FLASH_OFF_MS <= 400) };
}

#[test]
fn analog_wasd_and_game_mode_show_side_by_side_and_flash_on_their_own() {
    let (mut r, _) = wasd_rigs(Mode::Reactive, 0, 160);
    r.game_mode = true;
    let f = settle16(&mut r, 80);
    assert!(is_pink(f.0[GAME_LED]) && is_gold(f.0[WASD_LEDS[0]]));
    // game mode goes off: only the game key flashes, the WASD keys stay steady gold
    r.game_mode = false;
    let f = r.frame16();
    assert!(is_gold(f.0[WASD_LEDS[0]]));
    let g = f.0[GAME_LED];
    assert!(
        g.r > 0 && g.r == g.g && g.g == g.b,
        "the game key's white flash {g:?}"
    );
}

#[test]
fn low_power_and_switched_off_leds_show_no_wasd_indicator_and_no_flash() {
    for usb in [Usb::Unconfigured, Usb::Suspended] {
        let (mut r, _) = wasd_rigs(Mode::Solid, 0, 160);
        r.usb = usb;
        for n in 0..100 {
            if n % 10 == 9 {
                r.wasd_mode = !r.wasd_mode;
            }
            let (plan, f) = r.frame();
            assert!(!plan.power && f.all_black(), "{usb:?}");
        }
    }
    let (mut r, _) = wasd_rigs(Mode::Solid, 0, 160);
    r.cfg.enabled = false;
    for n in 0..100 {
        if n % 10 == 9 {
            r.wasd_mode = !r.wasd_mode;
        }
        let (plan, f) = r.frame();
        assert!(!plan.power && f.all_black());
    }
}

#[test]
fn the_wasd_indicator_stays_under_the_cap() {
    let (mut r, _) = wasd_rigs(Mode::Solid, 0, LedConfig::MAX_BRIGHTNESS);
    r.uncapped = false;
    r.cfg.colors = [Rgb::WHITE; SLOTS];
    r.depth = [1000; NUM_LEDS];
    r.pressed = !0;
    r.wasd_keys = !0;
    r.game_mode = true;
    for n in 0..200 {
        if n % 30 == 29 {
            r.wasd_mode = !r.wasd_mode;
        }
        if n % 45 == 44 {
            r.game_mode = !r.game_mode;
        }
        let f = r.frame().1;
        assert!(power::frame_ma(&f) <= power::MAX_TOTAL_MA);
        assert!(r.e.last_ma <= power::MAX_TOTAL_MA);
    }
}

// ---- Rocket League mode (analog A and D only, W and S typing) ----

/// The rig's A and D LEDs: what Rocket League mode lights (`ledsvc::wasd_pad_mask` of the rocket map).
const ROCKET_MASK: Mask = bit(32) | bit(34);
const AD_LEDS: [usize; 2] = [32, 34];
const WS_LEDS: [usize; 2] = [20, 33];

/// Rocket League mode's purple (`ROCKET_ON`, `HINT_ROCKET`) as it comes out: blue first, some red, no green.
fn is_purple(c: steno_leds::color::Rgb16) -> bool {
    c.g == 0 && c.b > c.r && c.r > 0
}

/// A rig in each WASD state with the same settings: digital (no gamepad), analog (all four gold), rocket (A D).
fn rocket_rigs(mode: Mode, slot: u8, brightness: u8) -> [Rig; 3] {
    let mk = |wasd: bool, rocket: bool| {
        let mut r = Rig::new();
        r.cfg.mode = mode;
        r.cfg.brightness = brightness;
        r.slot = slot;
        r.wasd_mode = wasd;
        r.wasd_rocket = rocket;
        r.wasd_keys = if rocket { ROCKET_MASK } else { WASD_MASK };
        r.uncapped = true;
        r
    };
    [mk(false, false), mk(true, false), mk(true, true)]
}

#[test]
fn the_owners_rule_digital_no_colour_analog_wasd_gold_rocket_a_and_d_purple_in_every_look_in_gaming()
 {
    for brightness in [
        LedConfig::MIN_BRIGHTNESS,
        96,
        160,
        LedConfig::MAX_BRIGHTNESS,
    ] {
        for mode in LOOKS {
            for slot in 0..4u8 {
                let [mut dig, mut ana, mut roc] = rocket_rigs(mode, slot, brightness);
                // the board without the feature: no WASD keys at all
                let mut none = Rig::new();
                none.cfg = dig.cfg;
                none.slot = slot;
                none.uncapped = true;
                none.wasd_keys = 0;
                let (d, a, r, n) = (
                    settle16(&mut dig, 80),
                    settle16(&mut ana, 80),
                    settle16(&mut roc, 80),
                    settle16(&mut none, 80),
                );
                let what = format!("{mode:?} slot {slot} brightness {brightness}");
                if slot != GAMING_SLOT {
                    // typing, steno, raw: the gaming slot's mode shows nowhere without Fn
                    for f in [&d, &a, &r] {
                        assert_eq!(*f, n, "{what}: not gaming");
                    }
                    continue;
                }
                for l in WASD_LEDS {
                    // digital WASD (plain game mode, no gamepad): no WASD colour at all
                    assert_eq!(d.0[l], n.0[l], "{what}: digital, LED {l}");
                    // the gamepad: W A S D gold
                    assert!(is_gold(a.0[l]), "{what}: analog, LED {l} {:?}", a.0[l]);
                }
                // Rocket League: only A and D, purple; W and S as without the feature
                for l in AD_LEDS {
                    assert!(is_purple(r.0[l]), "{what}: rocket, LED {l} {:?}", r.0[l]);
                    assert!(!is_gold(r.0[l]), "{what}: rocket, LED {l}");
                    assert_eq!(r.0[l], r.0[AD_LEDS[0]], "{what}: A and D alike");
                }
                for l in WS_LEDS {
                    assert_eq!(r.0[l], n.0[l], "{what}: rocket, W/S LED {l} unlit by it");
                }
                for i in 0..NUM_LEDS {
                    if WASD_MASK & bit(i) == 0 {
                        assert_eq!(r.0[i], n.0[i], "{what}: LED {i}");
                    }
                }
            }
        }
    }
}

#[test]
fn the_rocket_purple_is_no_profile_colour_nor_gold_nor_the_game_pink() {
    for (n, c) in DEFAULT_COLORS.iter().enumerate() {
        let far = |a: u8, b: u8| a.abs_diff(b) >= 100;
        assert!(
            far(c.r, HINT_ROCKET.r) || far(c.g, HINT_ROCKET.g) || far(c.b, HINT_ROCKET.b),
            "profile {n} {c:?}"
        );
    }
    for other in [HINT_WASD, HINT_GAME, Layer::Fn.color()] {
        let far = |a: u8, b: u8| a.abs_diff(b) >= 100;
        assert!(
            far(other.r, HINT_ROCKET.r)
                || far(other.g, HINT_ROCKET.g)
                || far(other.b, HINT_ROCKET.b),
            "{other:?}"
        );
    }
    assert_eq!(
        ROCKET_ON,
        HINT_ROCKET.scale(200),
        "the other indicators' level"
    );
    // as it comes out, beside each profile's own keys and the game key (outside gaming: the Fn preview)
    for slot in 0..4u8 {
        let [.., mut roc] = rocket_rigs(Mode::Solid, slot, 160);
        roc.game_mode = true;
        if slot != GAMING_SLOT {
            fn_layer(&mut roc);
        }
        let f = settle16(&mut roc, 80);
        let (a, bg) = (f.0[AD_LEDS[0]], f.0[AD_LEDS[0] - 1]);
        assert!(
            is_purple(a) && !is_pink(a) && !is_gold(a),
            "slot {slot}: {a:?}"
        );
        assert!(!is_purple(bg), "slot {slot}: the background {bg:?}");
        assert!(is_pink(f.0[GAME_LED]) && !is_purple(f.0[GAME_LED]));
    }
}

#[test]
fn fn_held_shows_g_purple_in_rocket_gold_in_analog_dim_white_off() {
    for mode in LOOKS {
        for slot in 0..4u8 {
            let mut rigs = rocket_rigs(mode, slot, 160);
            for r in &mut rigs {
                r.layer = Layer::Fn;
                r.layer_keys = bit(WASD_TOGGLE_LED) | WASD_MASK;
                r.hints.wasd = bit(WASD_TOGGLE_LED);
            }
            let [d, a, r] = rigs.map(|mut r| settle16(&mut r, 80));
            let what = format!("{mode:?} slot {slot}");
            let (off, gold, purple) = (
                d.0[WASD_TOGGLE_LED],
                a.0[WASD_TOGGLE_LED],
                r.0[WASD_TOGGLE_LED],
            );
            assert!(
                off.r == off.g && off.g == off.b && off.r > 0,
                "{what}: {off:?}"
            );
            assert!(is_gold(gold), "{what}: {gold:?}");
            assert!(is_purple(purple), "{what}: {purple:?}");
            // A and D stay purple over the Fn layer, brighter G stands out; W and S show the layer, not purple
            for l in AD_LEDS {
                assert!(is_purple(r.0[l]), "{what}: LED {l}");
                assert!(purple.b > r.0[l].b, "{what}: the toggle stands out");
            }
            for l in WS_LEDS {
                assert!(
                    !is_purple(r.0[l]) && !is_gold(r.0[l]),
                    "{what}: LED {l} {:?}",
                    r.0[l]
                );
                assert_eq!(r.0[l], d.0[l], "{what}: W/S as with WASD digital");
            }
        }
    }
}

#[test]
fn rocket_shows_on_the_other_layers_in_the_depth_view_and_under_the_rescue_light() {
    for layer in [Layer::Mouse, Layer::Nav, Layer::NoHrm, Layer::Cmd] {
        let [mut dig, _, mut roc] = rocket_rigs(Mode::Reactive, 0, 160);
        dig.layer = layer;
        roc.layer = layer;
        let (d, r) = (settle16(&mut dig, 80), settle16(&mut roc, 80));
        for l in AD_LEDS {
            assert!(is_purple(r.0[l]), "{layer:?}");
        }
        for l in WS_LEDS {
            assert_eq!(r.0[l], d.0[l], "{layer:?}");
        }
    }
    let [mut dig, _, mut roc] = rocket_rigs(Mode::Reactive, 0, 160);
    dig.depth_view = true;
    roc.depth_view = true;
    let (d, r) = (settle16(&mut dig, 80), settle16(&mut roc, 80));
    for l in AD_LEDS {
        assert!(is_purple(r.0[l]), "depth view {:?}", r.0[l]);
    }
    for l in WS_LEDS {
        assert_eq!(
            r.0[l], d.0[l],
            "depth view: W/S show their travel like any key"
        );
    }
    let [.., mut roc] = rocket_rigs(Mode::Dark, 0, 160);
    roc.cfg.enabled = false;
    roc.rescue = true;
    roc.layer = Layer::Fn;
    let f = settle16(&mut roc, 10);
    for l in AD_LEDS {
        assert!(is_purple(f.0[l]), "rescue light: LED {l}");
    }
}

/// From `from` to `to` (`[wasd, rocket]`) in the same slot: A, D and W, S frame by frame (16 ms), beside a twin
/// already in `to` (every other LED must match it).
fn rocket_run(
    from: [bool; 2],
    to: [bool; 2],
    ms: u32,
) -> Vec<(
    u32,
    steno_leds::color::Rgb16,
    steno_leds::color::Rgb16,
    steno_leds::color::Rgb16,
)> {
    let set = |r: &mut Rig, s: [bool; 2]| {
        r.wasd_mode = s[0];
        r.wasd_rocket = s[1];
        r.wasd_keys = if s[1] { ROCKET_MASK } else { WASD_MASK };
    };
    let [mut r, mut twin, _] = rocket_rigs(Mode::Reactive, 0, 160);
    set(&mut r, from);
    set(&mut twin, to);
    settle16(&mut r, 80);
    settle16(&mut twin, 80);
    set(&mut r, to);
    let start = r.now + 16;
    let mut out = Vec::new();
    for _ in 0..ms / 16 {
        let (f, t) = (r.frame16(), twin.frame16());
        for i in 0..NUM_LEDS {
            if WASD_MASK & bit(i) == 0 {
                assert_eq!(f.0[i], t.0[i], "LED {i}");
            }
        }
        assert_eq!(f.0[AD_LEDS[0]], f.0[AD_LEDS[1]], "A and D flash together");
        out.push((
            r.now - start,
            f.0[AD_LEDS[0]],
            f.0[WS_LEDS[0]],
            t.0[AD_LEDS[0]],
        ));
    }
    out
}

fn pulses(
    run: &[(
        u32,
        steno_leds::color::Rgb16,
        steno_leds::color::Rgb16,
        steno_leds::color::Rgb16,
    )],
) -> Vec<u32> {
    let lit: Vec<bool> = run.iter().map(|&(_, c, ..)| is_purple(c)).collect();
    let mut edges = Vec::new();
    for (n, w) in lit.windows(2).enumerate() {
        if w[0] != w[1] {
            edges.push(run[n + 1].0);
        }
    }
    assert!(lit[0], "the first frame after the change is lit");
    edges
}

#[test]
fn entering_rocket_pulses_a_and_d_purple_twice_from_digital_and_from_analog() {
    for from in [[false, false], [true, false]] {
        let run = rocket_run(from, [true, true], 800);
        let edges = pulses(&run);
        assert_eq!(
            edges.len(),
            4,
            "{from:?}: two pulses, then steady: {edges:?}"
        );
        assert!(*edges.last().unwrap() <= 400, "{from:?}: {edges:?}");
        for &(t, ad, ws, steady) in &run {
            if t > WASD_FLASH_ON_MS {
                assert_eq!(ad, steady, "{from:?} {t} ms: steady purple");
            }
            assert!(
                !is_gold(ws) && !is_purple(ws),
                "{from:?} {t} ms: W/S unlit by it {ws:?}"
            );
        }
        assert!(
            run[0].1.b > run.last().unwrap().1.b,
            "the pulse is the full purple"
        );
    }
}

#[test]
fn leaving_rocket_flashes_a_and_d_white_once_and_plain_analog_pulses_gold() {
    // Fn+G: rocket to digital, A and D one white flash, then as without the feature
    let run = rocket_run([true, true], [false, false], 800);
    let white = |c: steno_leds::color::Rgb16| c.r > 0 && c.r == c.g && c.g == c.b;
    let flash: Vec<u32> = run
        .iter()
        .filter(|&&(_, c, ..)| white(c))
        .map(|&(t, ..)| t)
        .collect();
    assert!(!flash.is_empty() && flash[0] == run[0].0, "{flash:?}");
    assert!(*flash.last().unwrap() <= 400);
    for &(t, ad, ws, twin) in &run {
        if t > WASD_FLASH_OFF_MS {
            assert_eq!(ad, twin, "{t} ms: as if it had always been off");
        }
        assert!(!white(ws) || ws.r == 0, "{t} ms: W/S do not flash {ws:?}");
    }
    // rocket to the plain gamepad (a host `wasd set`): the four keys pulse gold
    let run = rocket_run([true, true], [true, false], 800);
    assert!(is_gold(run[0].1) && is_gold(run[0].2));
}

/// Fn+G pressed three times with Fn held, as the owner does it: each press shows its new state at once (the flash of
/// that step and G's colour for it): analog, the four keys pulse gold and G is gold; Rocket League, A and D pulse
/// purple and G is purple; off, A and D one white flash and G dim white.
#[test]
fn three_fn_g_presses_with_fn_held_show_each_step_at_once() {
    let white = |c: steno_leds::color::Rgb16| c.r > 0 && c.r == c.g && c.g == c.b;
    let set = |r: &mut Rig, s: [bool; 2]| {
        r.wasd_mode = s[0];
        r.wasd_rocket = s[1];
        r.wasd_keys = if s[1] { ROCKET_MASK } else { WASD_MASK };
    };
    let [mut r, ..] = rocket_rigs(Mode::Reactive, 0, 160);
    r.layer = Layer::Fn;
    r.layer_keys = bit(WASD_TOGGLE_LED) | WASD_MASK;
    r.hints.wasd = bit(WASD_TOGGLE_LED);
    let f = settle16(&mut r, 80);
    assert!(white(f.0[WASD_TOGGLE_LED]), "off: G dim white");
    // the A/D (or W) LED and G over 400 ms after a step, 16 ms frames
    let run =
        |r: &mut Rig, led: usize| -> Vec<(steno_leds::color::Rgb16, steno_leds::color::Rgb16)> {
            (0..25)
                .map(|_| {
                    let f = r.frame16();
                    (f.0[led], f.0[WASD_TOGGLE_LED])
                })
                .collect()
        };
    let edges = |lit: &[bool]| lit.windows(2).filter(|w| w[0] != w[1]).count();
    // 1: analog, the four keys pulse gold twice, G gold from the first frame
    set(&mut r, [true, false]);
    let a = run(&mut r, WASD_LEDS[0]);
    assert!(is_gold(a[0].0) && is_gold(a[0].1), "{:?}", a[0]);
    let lit: Vec<bool> = a.iter().map(|&(c, _)| is_gold(c)).collect();
    assert_eq!(edges(&lit), 4, "two gold pulses then steady: {lit:?}");
    assert!(a.iter().all(|&(_, g)| is_gold(g)), "G gold throughout");
    // 2: Rocket League, A and D pulse purple twice, G purple from the first frame; W and S neither
    set(&mut r, [true, true]);
    let p = run(&mut r, AD_LEDS[0]);
    assert!(is_purple(p[0].0) && is_purple(p[0].1), "{:?}", p[0]);
    let lit: Vec<bool> = p.iter().map(|&(c, _)| is_purple(c)).collect();
    assert_eq!(edges(&lit), 4, "two purple pulses then steady: {lit:?}");
    assert!(p.iter().all(|&(_, g)| is_purple(g)), "G purple throughout");
    let f = r.frame16();
    for l in WS_LEDS {
        assert!(!is_gold(f.0[l]) && !is_purple(f.0[l]), "W/S LED {l}");
    }
    // 3: off, A and D one white flash, G dim white from the first frame
    set(&mut r, [false, false]);
    let o = run(&mut r, AD_LEDS[0]);
    assert!(white(o[0].0) && white(o[0].1), "{:?}", o[0]);
    let lit: Vec<bool> = o.iter().map(|&(c, _)| white(c)).collect();
    assert!(edges(&lit) <= 1, "one flash: {lit:?}");
    assert!(
        o.iter().all(|&(_, g)| white(g) && !is_gold(g)),
        "G dim white throughout"
    );
}

#[test]
fn rocket_timings_and_no_flash_on_a_profile_switch_or_at_power_up() {
    assert_eq!(rocket_flash(true, 0), Some(HINT_ROCKET));
    assert_eq!(rocket_flash(true, 100), Some(Rgb::BLACK));
    assert_eq!(rocket_flash(true, 180), Some(HINT_ROCKET));
    assert_eq!(rocket_flash(true, WASD_FLASH_ON_MS), None);
    assert_eq!(rocket_flash(false, 0), Some(Rgb::WHITE));
    assert_eq!(rocket_flash(false, WASD_FLASH_OFF_MS), None);
    // power-up in rocket: steady from the first lit frame
    let [.., mut r] = rocket_rigs(Mode::Reactive, 0, 160);
    let seen: Vec<_> = (0..80).map(|_| r.frame16().0[AD_LEDS[0]]).collect();
    let first = seen.iter().position(|c| is_purple(*c)).unwrap();
    assert!(seen[first..].iter().all(|c| is_purple(*c)), "{seen:?}");
    // a switch to a slot in rocket: steady purple at once
    let [mut r, ..] = rocket_rigs(Mode::Solid, 1, 160);
    settle16(&mut r, 80);
    r.slot = 0;
    r.wasd_mode = true;
    r.wasd_rocket = true;
    r.wasd_keys = ROCKET_MASK;
    for _ in 0..30 {
        assert!(is_purple(r.frame16().0[AD_LEDS[0]]), "steady purple");
    }
}

#[test]
fn calibration_alerts_tests_low_power_and_leds_off_cover_rocket() {
    let [mut dig, _, mut roc] = rocket_rigs(Mode::Reactive, 0, 160);
    dig.cal = CalState::Running(0);
    roc.cal = CalState::Running(0);
    assert_eq!(
        settle16(&mut roc, 80),
        settle16(&mut dig, 80),
        "calibration"
    );
    let [mut dig, _, mut roc] = rocket_rigs(Mode::Reactive, 0, 160);
    let now = roc.now;
    roc.e.raise(Alert::Error, now, 60_000);
    dig.e.raise(Alert::Error, now, 60_000);
    assert_eq!(settle16(&mut roc, 80), settle16(&mut dig, 80), "alert");
    let [mut dig, _, mut roc] = rocket_rigs(Mode::Reactive, 0, 160);
    let now = roc.now;
    let _ = roc.e.start_test(1, now);
    let _ = dig.e.start_test(1, now);
    assert_eq!(
        settle16(&mut roc, 80),
        settle16(&mut dig, 80),
        "test pattern"
    );
    for usb in [Usb::Unconfigured, Usb::Suspended] {
        let [.., mut r] = rocket_rigs(Mode::Solid, 0, 160);
        r.usb = usb;
        for n in 0..100 {
            if n % 10 == 9 {
                r.wasd_rocket = !r.wasd_rocket;
            }
            let (plan, f) = r.frame();
            assert!(!plan.power && f.all_black(), "{usb:?}");
        }
    }
    let [.., mut r] = rocket_rigs(Mode::Solid, 0, 160);
    r.cfg.enabled = false;
    for n in 0..100 {
        if n % 10 == 9 {
            r.wasd_rocket = !r.wasd_rocket;
        }
        let (plan, f) = r.frame();
        assert!(!plan.power && f.all_black());
    }
}

#[test]
fn the_rocket_indicator_stays_under_the_cap() {
    let [.., mut r] = rocket_rigs(Mode::Solid, 0, LedConfig::MAX_BRIGHTNESS);
    r.uncapped = false;
    r.cfg.colors = [Rgb::WHITE; SLOTS];
    r.depth = [1000; NUM_LEDS];
    r.pressed = !0;
    r.wasd_keys = !0;
    r.game_mode = true;
    for n in 0..200 {
        if n % 30 == 29 {
            r.wasd_rocket = !r.wasd_rocket;
        }
        if n % 50 == 49 {
            r.wasd_mode = !r.wasd_mode;
        }
        let f = r.frame().1;
        assert!(power::frame_ma(&f) <= power::MAX_TOTAL_MA);
        assert!(r.e.last_ma <= power::MAX_TOTAL_MA);
    }
}
