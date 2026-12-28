//! SK6812 / WS2812 bit stream from an SPI MOSI line.
//!
//! The chip wants one wire, ~800 kHz: a bit is a high pulse then a low one, the high pulse long (`1`) or short (`0`).
//! SPI sends fixed-width bits, so each LED bit becomes [`SYMBOLS`]: 4 SPI bits at a clock `f`.
//!
//! | LED bit | SPI bits | high | low |
//! |---|---|---|---|
//! | 0 | `1000` | 1 bit | 3 bits |
//! | 1 | `1100` | 2 bits | 2 bits |
//!
//! At `f` = APB2 108 MHz / 32 = 3.375 MHz one SPI bit is 296.3 ns: code period 1185 ns, T0H 296, T0L 889, T1H 593,
//! T1L 593 ns. Windows (SK6812 datasheet: T0H 300, T1H 600, T0L 900, T1L 600 ns, each +-150 ns; period 1.25 us
//! +-600 ns; reset at least 80 us low): [`Timing::within_spec`]. The encoding before this one, 5 bits per LED bit
//! (`10000` / `11100`, [`Symbols::LONG_ONE`]), had T1H 889 ns, over the 750 ns limit: on the first board the LED stayed
//! dark with it although the chip sent correct frames (2026-12-22).
//!
//! Colour order on the wire is G, R, B, MSB first: 24 bits = 96 SPI bits = 12 bytes per LED. One colour byte is
//! exactly 4 SPI bytes and every SPI byte holds two whole LED bits, so any byte boundary falls where the line is low.
//!
//! A frame on the wire, one buffer ([`frame_len`]): [`LEAD_BYTES`] zero bytes (303 us low), the LEDs, [`RESET_BYTES`]
//! zero bytes (128 us, the latch). The lead is there because embassy's SPI write clears SPE at the start of every
//! transfer and the data pin is undriven while SPE is 0 (the board holds it with a pull-down,
//! `lykboard_board::leds::hold_data_low`): whatever the line does there, at least 280 us of low follow before the
//! first data bit, which resets every LED (280 us for WS2812B-V5 type clones, 80 us for the SK6812). Between two
//! frames the line is low for tail + idle + lead, at least 431 us.
//!
//! A frame always goes out as **one** DMA transfer of the whole buffer, never in pieces: any low time inside a frame
//! that a chip takes for a reset makes the next bytes land on the first LEDs again. Sending in 25-byte pieces between
//! scans did exactly that on the first board with all 76 LEDs (2026-12-27): only the first two LEDs lit, flickering
//! through colours like an activity light. The one-key image (`steno_poc`) sends these same bytes
//! ([`encode_frame`] with [`SYMBOLS`], after the lead) and drives the whole chain cleanly on that board.

use crate::NUM_LEDS;
use crate::color::{Frame, Rgb};
use crate::gamma;

/// How one LED data bit is sent as SPI bits (MSB first): a high pulse, then low.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Symbols {
    /// SPI bits per LED bit.
    pub bits: u8,
    /// The pattern for a 0, right-aligned in `bits`.
    pub zero: u8,
    /// The pattern for a 1, right-aligned in `bits`.
    pub one: u8,
}

impl Symbols {
    /// T0H 296, T0L 889, T1H 593, T1L 593 ns (period 1185) at 3.375 MHz: every time within the datasheet's +-150 ns.
    /// The firmware's encoding ([`SYMBOLS`]).
    pub const IN_SPEC: Self = Self {
        bits: 4,
        zero: 0b1000,
        one: 0b1100,
    };
    /// T0H 296, T0L 1185, T1H 889, T1L 593 ns (period 1481): the firmware's encoding before [`Self::IN_SPEC`]; T1H is
    /// over the 750 ns limit and the first board's LED stayed dark with it. Kept for the tests (it must fail the spec).
    pub const LONG_ONE: Self = Self {
        bits: 5,
        zero: 0b1_0000,
        one: 0b1_1100,
    };
    /// T0H 296, T0L 1185, T1H 593, T1L 889 ns: in-spec high times on the 1481 ns period (T0L is 135 ns over its
    /// window). Kept for the tests.
    pub const SHORT_ONE: Self = Self {
        bits: 5,
        zero: 0b1_0000,
        one: 0b1_1000,
    };
    /// All three (the order of the one-key image's old power-up test, shown red, green, blue).
    pub const ALL: [Self; 3] = [Self::LONG_ONE, Self::IN_SPEC, Self::SHORT_ONE];

    /// Bytes one pixel takes (24 LED bits, padded with low bits to a whole byte).
    pub const fn pixel_bytes(self) -> usize {
        (24 * self.bits as usize).div_ceil(8)
    }

    /// SPI bits high at the start of `pattern` (the pulse).
    pub const fn high_bits(self, pattern: u8) -> u32 {
        let mut n = 0;
        while n < self.bits as u32 && pattern >> (self.bits as u32 - 1 - n) & 1 == 1 {
            n += 1;
        }
        n
    }

    /// Both patterns are a pulse: ones, then zeros, at least one of each (the line ends every LED bit low), and a 1
    /// is longer than a 0. `bits` is 2-8.
    pub const fn well_formed(self) -> bool {
        if self.bits < 2 || self.bits > 8 {
            return false;
        }
        let (h0, h1) = (self.high_bits(self.zero), self.high_bits(self.one));
        self.is_pulse(self.zero, h0) && self.is_pulse(self.one, h1) && h1 > h0
    }

    /// `pattern` is exactly `highs` ones followed by zeros, with at least one of each.
    const fn is_pulse(self, pattern: u8, highs: u32) -> bool {
        let bits = self.bits as u32;
        highs >= 1 && highs < bits && pattern as u32 == ((1u32 << highs) - 1) << (bits - highs)
    }
}

/// The encoding the firmware sends.
pub const SYMBOLS: Symbols = Symbols::IN_SPEC;
const _: () = assert!(SYMBOLS.well_formed());
pub const BITS_PER_LED_BIT: u32 = SYMBOLS.bits as u32;
/// SPI bytes per colour byte (8 LED bits of `BITS_PER_LED_BIT` SPI bits each).
pub const BYTES_PER_COLOUR: usize = SYMBOLS.bits as usize;
pub const BYTES_PER_LED: usize = SYMBOLS.pixel_bytes();
const _: () = assert!(BYTES_PER_LED == 3 * BYTES_PER_COLOUR);
/// Leading zero bytes, sent in the same DMA transfer as the frame: 128 bytes x 8 x 296.3 ns = 303 us (at least
/// 280 us; asserted against the real clock in `lykboard_board::leds`).
pub const LEAD_BYTES: usize = 128;
/// Trailing zero bytes (the latch): 54 bytes x 8 x 296.3 ns = 128 us (spec: > 80 us). Clones that want 280 us latch
/// at the next frame's lead.
pub const RESET_BYTES: usize = 54;
/// The largest frame (the buffer size): `NUM_LEDS` LEDs.
pub const FRAME_BYTES: usize = frame_len(NUM_LEDS);

/// Bytes of a frame for a chain of `count` LEDs: the lead, their data, then the latch.
pub const fn frame_len(count: usize) -> usize {
    LEAD_BYTES + count * BYTES_PER_LED + RESET_BYTES
}

/// Where LED `i`'s bytes start in the frame.
pub const fn led_offset(i: usize) -> usize {
    LEAD_BYTES + i * BYTES_PER_LED
}

/// SPI bits high / low for a `0` and a `1` of [`SYMBOLS`].
pub const ZERO: (u32, u32) = (
    SYMBOLS.high_bits(SYMBOLS.zero),
    BITS_PER_LED_BIT - SYMBOLS.high_bits(SYMBOLS.zero),
);
pub const ONE: (u32, u32) = (
    SYMBOLS.high_bits(SYMBOLS.one),
    BITS_PER_LED_BIT - SYMBOLS.high_bits(SYMBOLS.one),
);

/// Pulse widths in nanoseconds for an SPI bit time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    pub bit_ns: u32,
    pub period: u32,
    pub t0h: u32,
    pub t0l: u32,
    pub t1h: u32,
    pub t1l: u32,
}

impl Timing {
    /// Timing of [`SYMBOLS`] at SPI clock `pclk / div`.
    pub const fn of(pclk_hz: u32, div: u32) -> Self {
        Self::of_symbols(pclk_hz, div, SYMBOLS)
    }

    /// Timing of `s` at SPI clock `pclk / div`.
    pub const fn of_symbols(pclk_hz: u32, div: u32, s: Symbols) -> Self {
        let bit_ns = (div as u64 * 1_000_000_000 / pclk_hz as u64) as u32;
        let (h0, h1) = (s.high_bits(s.zero), s.high_bits(s.one));
        let bits = s.bits as u32;
        Self {
            bit_ns,
            period: bit_ns * bits,
            t0h: bit_ns * h0,
            t0l: bit_ns * (bits - h0),
            t1h: bit_ns * h1,
            t1l: bit_ns * (bits - h1),
        }
    }

    /// Inside the SK6812 datasheet windows: T0H 300, T1H 600, T0L 900, T1L 600 ns, each +-150 ns; period 1250 +-600 ns.
    pub const fn within_spec(&self) -> bool {
        self.t0h >= 150
            && self.t0h <= 450
            && self.t1h >= 450
            && self.t1h <= 750
            && self.t0l >= 750
            && self.t0l <= 1050
            && self.t1l >= 450
            && self.t1l <= 750
            && self.period >= 650
            && self.period <= 1850
    }
}

/// The SPI baud-rate divisor (a power of two, 2-256) for APB2 clock `pclk_hz` that meets the spec, the fastest such.
pub const fn pick_divisor(pclk_hz: u32) -> Option<u32> {
    let mut div = 2;
    while div <= 256 {
        if Timing::of(pclk_hz, div).within_spec() {
            return Some(div);
        }
        div *= 2;
    }
    None
}

/// SPI clock in hertz for [`pick_divisor`].
pub const fn spi_hz(pclk_hz: u32) -> Option<u32> {
    match pick_divisor(pclk_hz) {
        Some(d) => Some(pclk_hz / d),
        None => None,
    }
}

/// Time on the wire for `bytes` at SPI clock `hz`, in microseconds (rounded up).
pub const fn wire_us(bytes: usize, hz: u32) -> u32 {
    ((bytes as u64 * 8 * 1_000_000).div_ceil(hz as u64)) as u32
}

const fn lut_entry(v: u8) -> [u8; BYTES_PER_COLOUR] {
    let mut bits: u64 = 0;
    let mut i = 0;
    while i < 8 {
        let one = v & (0x80 >> i) != 0;
        let sym = if one { SYMBOLS.one } else { SYMBOLS.zero };
        bits = (bits << BITS_PER_LED_BIT) | sym as u64;
        i += 1;
    }
    // 8 x BITS_PER_LED_BIT bits, MSB first
    let mut out = [0u8; BYTES_PER_COLOUR];
    let mut k = 0;
    while k < BYTES_PER_COLOUR {
        out[k] = (bits >> (8 * (BYTES_PER_COLOUR - 1 - k))) as u8;
        k += 1;
    }
    out
}

const fn build_lut() -> [[u8; BYTES_PER_COLOUR]; 256] {
    let mut t = [[0u8; BYTES_PER_COLOUR]; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = lut_entry(i as u8);
        i += 1;
    }
    t
}

/// One colour byte as [`BYTES_PER_COLOUR`] SPI bytes.
static LUT: [[u8; BYTES_PER_COLOUR]; 256] = build_lut();

/// Encodes LEDs `first..last` of `frame` (final values: gamma and brightness already applied) into `out` at their
/// place. The lead and the reset tail are not touched; they stay zero.
pub fn encode_range(frame: &Frame, out: &mut [u8; FRAME_BYTES], first: usize, last: usize) {
    const C: usize = BYTES_PER_COLOUR;
    let last = last.min(NUM_LEDS);
    for (i, &c) in frame.0.iter().enumerate().take(last).skip(first) {
        let o = led_offset(i);
        out[o..o + C].copy_from_slice(&LUT[c.g as usize]);
        out[o + C..o + 2 * C].copy_from_slice(&LUT[c.r as usize]);
        out[o + 2 * C..o + 3 * C].copy_from_slice(&LUT[c.b as usize]);
    }
}

/// The whole frame, gamma already applied by the caller.
pub fn encode(frame: &Frame, out: &mut [u8; FRAME_BYTES]) {
    out[..LEAD_BYTES].fill(0);
    encode_range(frame, out, 0, NUM_LEDS);
    out[led_offset(NUM_LEDS)..].fill(0);
}

/// Applies gamma to every channel (what [`encode`] wants).
pub fn gamma_frame(frame: &mut Frame) {
    for c in &mut frame.0 {
        c.r = gamma::correct(c.r);
        c.g = gamma::correct(c.g);
        c.b = gamma::correct(c.b);
    }
}

/// Bytes of the longest pixel of [`Symbols::ALL`].
pub const PIXEL_MAX: usize = 15;
const _: () = {
    let mut i = 0;
    while i < Symbols::ALL.len() {
        assert!(Symbols::ALL[i].pixel_bytes() <= PIXEL_MAX);
        i += 1;
    }
    assert!(BYTES_PER_LED <= PIXEL_MAX);
};

/// One pixel in the SK6812's order (green, red, blue; most significant bit first) with any encoding `s`, bit by bit
/// (the one-key image's encoder; the full firmware's frames use the table in [`encode_range`], the same bytes for
/// [`SYMBOLS`]). Returns the bytes written; any padding bits at the end are low.
pub fn encode_pixel(rgb: Rgb, s: Symbols, out: &mut [u8; PIXEL_MAX]) -> usize {
    *out = [0; PIXEL_MAX];
    let mut bit = 0usize;
    for byte in [rgb.g, rgb.r, rgb.b] {
        for i in (0..8).rev() {
            let sym = if byte >> i & 1 == 1 { s.one } else { s.zero };
            for k in (0..s.bits).rev() {
                if sym >> k & 1 == 1 {
                    out[bit / 8] |= 0x80 >> (bit % 8);
                }
                bit += 1;
            }
        }
    }
    s.pixel_bytes()
}

/// `pixels` one after the other with `s` into the start of `out`; returns the bytes written (the one-key image puts
/// them right after [`LEAD_BYTES`] of its frame, so with [`SYMBOLS`] its frame is byte for byte [`encode`]'s).
///
/// Every encoding is a whole number of bytes per pixel, so they join with no gap. The rest of `out` is not touched;
/// `out` must hold them.
pub fn encode_frame(pixels: &[Rgb], s: Symbols, out: &mut [u8]) -> usize {
    let n = s.pixel_bytes();
    let mut px = [0u8; PIXEL_MAX];
    for (i, &c) in pixels.iter().enumerate() {
        encode_pixel(c, s, &mut px);
        out[i * n..(i + 1) * n].copy_from_slice(&px[..n]);
    }
    pixels.len() * n
}
const _: () = {
    let mut i = 0;
    while i < Symbols::ALL.len() {
        assert!((24 * Symbols::ALL[i].bits as usize).is_multiple_of(8));
        i += 1;
    }
};

/// Decodes a frame back to LED bytes (G, R, B per LED) by reading each LED bit's symbol; for tests and a
/// logic-analyser comparison. `None` if the lead is not low or a bit pattern is neither of [`SYMBOLS`].
pub fn decode(bytes: &[u8]) -> Option<([u8; NUM_LEDS * 3], usize)> {
    const C: usize = BYTES_PER_COLOUR;
    let mask = (1u64 << BITS_PER_LED_BIT) - 1;
    let mut out = [0u8; NUM_LEDS * 3];
    if bytes.len() < LEAD_BYTES || bytes[..LEAD_BYTES].iter().any(|&b| b != 0) {
        return None;
    }
    let leds = (bytes.len().saturating_sub(LEAD_BYTES + RESET_BYTES)) / BYTES_PER_LED;
    for led in 0..leds.min(NUM_LEDS) {
        for ch in 0..3 {
            let o = led_offset(led) + ch * C;
            let mut bits: u64 = 0;
            for &b in &bytes[o..o + C] {
                bits = (bits << 8) | b as u64;
            }
            let mut v = 0u8;
            for k in 0..8 {
                let sym = (bits >> (BITS_PER_LED_BIT * (7 - k))) & mask;
                v = (v << 1)
                    | match sym {
                        s if s == SYMBOLS.one as u64 => 1,
                        s if s == SYMBOLS.zero as u64 => 0,
                        _ => return None,
                    };
            }
            out[led * 3 + ch] = v;
        }
    }
    Some((out, leds))
}
