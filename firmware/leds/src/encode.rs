//! SK6812 / WS2812 bit stream from an SPI MOSI line.
//!
//! The chip wants one wire, ~800 kHz: a bit is a high pulse then a low one, the high pulse long (`1`) or short (`0`).
//! SPI sends fixed-width bits, so each LED bit becomes 5 SPI bits at a clock `f`:
//!
//! | LED bit | SPI bits | high | low |
//! |---|---|---|---|
//! | 0 | `10000` | 1 bit | 4 bits |
//! | 1 | `11100` | 3 bits | 2 bits |
//!
//! At `f` = APB2 108 MHz / 32 = 3.375 MHz one SPI bit is 296.3 ns: code period 1481 ns, T0H 296, T0L 1185, T1H 889,
//! T1L 593 ns. Why not 4 bits (the obvious 1.2 us at 3.33 MHz)? The OPSCO SK6812MINI-E datasheet asks for a code
//! period of at least 1.20 us and 108 MHz / 32 / 4 = 1.185 us is under it. Windows used (OPSCO SK6812MINI-E
//! datasheet, copies differ slightly, the narrowest taken): period >= 1200, T0H 200-400, T0L >= 800, T1H 580-1000,
//! T1L >= 200, reset (low) > 80 us. See [`Timing::within_spec`].
//!
//! Colour order on the wire is G, R, B, MSB first, 24 bits = 120 SPI bits = 15 bytes per LED. The line must idle
//! low between frames (the reset); [`RESET_BYTES`] zero bytes at the end are 128 us.

use crate::NUM_LEDS;
use crate::color::Frame;
use crate::gamma;

pub const BITS_PER_LED_BIT: u32 = 5;
pub const BYTES_PER_LED: usize = 15;
/// Trailing zero bytes (the latch): 54 bytes x 8 x 296.3 ns = 128 us (spec: > 80 us).
pub const RESET_BYTES: usize = 54;
/// The largest frame (the buffer size): `NUM_LEDS` LEDs.
pub const FRAME_BYTES: usize = NUM_LEDS * BYTES_PER_LED + RESET_BYTES;

/// Bytes of a frame for a chain of `count` LEDs: their data, then the latch.
pub const fn frame_len(count: usize) -> usize {
    count * BYTES_PER_LED + RESET_BYTES
}

/// Piece size of a frame sent between scans (`Sync::Gapped`), bytes: five colour bytes' worth. A multiple of 5 so a
/// piece boundary falls between colour bytes, where the line is low (every LED bit ends low). At 3.375 MHz a piece is
/// 59.3 us; with one piece per 125 us scan period the gap between pieces is 65.7 us, under the 80 us latch time.
pub const GAP_CHUNK_BYTES: usize = 25;

/// SPI bits high / low for a `0` and a `1`.
pub const ZERO: (u32, u32) = (1, 4);
pub const ONE: (u32, u32) = (3, 2);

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
    /// Timing of SPI clock `pclk / div`.
    pub const fn of(pclk_hz: u32, div: u32) -> Self {
        let bit_ns = (div as u64 * 1_000_000_000 / pclk_hz as u64) as u32;
        Self {
            bit_ns,
            period: bit_ns * BITS_PER_LED_BIT,
            t0h: bit_ns * ZERO.0,
            t0l: bit_ns * ZERO.1,
            t1h: bit_ns * ONE.0,
            t1l: bit_ns * ONE.1,
        }
    }

    /// Inside the datasheet windows (see the module comment).
    pub const fn within_spec(&self) -> bool {
        self.period >= 1200
            && self.t0h >= 200
            && self.t0h <= 400
            && self.t0l >= 800
            && self.t1h >= 580
            && self.t1h <= 1000
            && self.t1l >= 200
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

const fn lut_entry(v: u8) -> [u8; 5] {
    let mut bits: u64 = 0;
    let mut i = 0;
    while i < 8 {
        let one = v & (0x80 >> i) != 0;
        let sym: u64 = if one { 0b11100 } else { 0b10000 };
        bits = (bits << 5) | sym;
        i += 1;
    }
    // 40 bits, MSB first
    [
        (bits >> 32) as u8,
        (bits >> 24) as u8,
        (bits >> 16) as u8,
        (bits >> 8) as u8,
        bits as u8,
    ]
}

const fn build_lut() -> [[u8; 5]; 256] {
    let mut t = [[0u8; 5]; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = lut_entry(i as u8);
        i += 1;
    }
    t
}

/// One colour byte as five SPI bytes.
static LUT: [[u8; 5]; 256] = build_lut();

/// Encodes LEDs `first..last` of `frame` (final values: gamma and brightness already applied) into `out` at their
/// place. The reset tail is not touched; it stays zero.
pub fn encode_range(frame: &Frame, out: &mut [u8; FRAME_BYTES], first: usize, last: usize) {
    let last = last.min(NUM_LEDS);
    for (i, &c) in frame.0.iter().enumerate().take(last).skip(first) {
        let o = i * BYTES_PER_LED;
        out[o..o + 5].copy_from_slice(&LUT[c.g as usize]);
        out[o + 5..o + 10].copy_from_slice(&LUT[c.r as usize]);
        out[o + 10..o + 15].copy_from_slice(&LUT[c.b as usize]);
    }
}

/// The whole frame, gamma already applied by the caller.
pub fn encode(frame: &Frame, out: &mut [u8; FRAME_BYTES]) {
    encode_range(frame, out, 0, NUM_LEDS);
    out[NUM_LEDS * BYTES_PER_LED..].fill(0);
}

/// Applies gamma to every channel (what [`encode`] wants).
pub fn gamma_frame(frame: &mut Frame) {
    for c in &mut frame.0 {
        c.r = gamma::correct(c.r);
        c.g = gamma::correct(c.g);
        c.b = gamma::correct(c.b);
    }
}

/// Decodes a stream back to LED bytes (G, R, B per LED) by sampling the middle of each LED bit; for tests and a
/// logic-analyser comparison. `None` if a bit pattern is neither `10000` nor `11100`.
pub fn decode(bytes: &[u8]) -> Option<([u8; NUM_LEDS * 3], usize)> {
    let mut out = [0u8; NUM_LEDS * 3];
    let leds = (bytes.len().saturating_sub(RESET_BYTES)) / BYTES_PER_LED;
    for led in 0..leds.min(NUM_LEDS) {
        for ch in 0..3 {
            let o = led * BYTES_PER_LED + ch * 5;
            let mut bits: u64 = 0;
            for &b in &bytes[o..o + 5] {
                bits = (bits << 8) | b as u64;
            }
            let mut v = 0u8;
            for k in 0..8 {
                let sym = (bits >> (35 - 5 * k)) & 0b11111;
                v = (v << 1)
                    | match sym {
                        0b11100 => 1,
                        0b10000 => 0,
                        _ => return None,
                    };
            }
            out[led * 3 + ch] = v;
        }
    }
    Some((out, leds))
}
