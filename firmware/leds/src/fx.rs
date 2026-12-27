//! Ambient effects over the board: pastel colours from each LED's position and the time, in integer maths.
//!
//! Everything here is a pure function of a [`Pos`] (the LED's place on the board) and a millisecond clock, so a frame
//! is deterministic and the same on the host and the board. Per LED a few table lookups and multiplies (no division
//! by a variable, no floats, no allocation): the 76 LEDs of a frame cost well under the 10 us a render slice may take.
//!
//! - [`pastel`]: a hue on a 16-bit wheel at a value, saturation held in the pastel band ([`SAT_MIN_PCT`] to
//!   [`SAT_MAX_PCT`]): three cosines 120 degrees apart around a high base, so no channel ever goes dark.
//! - [`wave`]: one hue wave travelling slowly across the board ([`WAVE_PERIOD_MS`]).
//! - [`aurora`]: drifting pastel clouds, a few sines over (x, y, t) that warp each other, with a gentle brightness
//!   swell (value [`AURORA_MIN`] to 255).
//! - [`Ripples`]: a press starts a soft ring that grows from its key ([`RIPPLE_SPEED`], [`RIPPLE_LIFE_MS`]).
//!
//! The values are full scale (the brightest channel near 255); the engine scales them to its level and the
//! brightness, then gamma and the current cap run as for every mode.

use crate::color::Rgb;

/// An LED's place on the board, tenths of a millimetre (`pcb/led-chain.json` `x`, `y`: x right, y down, origin at
/// the top-left of the key area).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Pos {
    pub x: u16,
    pub y: u16,
}

impl Pos {
    pub const fn new(x: u16, y: u16) -> Self {
        Self { x, y }
    }
}

/// A full turn of a phase (hue or angle): `u16` wraps at one turn.
pub const TURN: u32 = 1 << 16;

/// `sin(2 pi i / 256)` in Q15 (32767 = 1), one extra entry so the interpolation needs no wrap. Built at compile time
/// from a Taylor series (checked against `f64::sin` by the tests, within one count).
pub const SIN_TABLE: [i16; 257] = {
    let mut t = [0i16; 257];
    let mut i = 0;
    while i < 257 {
        // reduce to [-pi, pi] so 9 terms are exact to well under one count
        let mut x = i as f64 * (2.0 * core::f64::consts::PI) / 256.0;
        if x > core::f64::consts::PI {
            x -= 2.0 * core::f64::consts::PI;
        }
        let mut term = x;
        let mut sum = x;
        let mut n = 1;
        while n < 10 {
            term = -term * x * x / ((2 * n) as f64 * (2 * n + 1) as f64);
            sum += term;
            n += 1;
        }
        let v = sum * 32767.0;
        t[i] = if v >= 0.0 {
            (v + 0.5) as i16
        } else {
            (v - 0.5) as i16
        };
        i += 1;
    }
    t
};

/// Sine of a phase (one turn = 65536), Q15: -32767..=32767, linear between the table's 256 steps (smooth enough that
/// a slow phase never shows a step).
pub const fn sin16(phase: u16) -> i32 {
    let i = (phase >> 8) as usize;
    let f = (phase & 0xFF) as i32;
    let a = SIN_TABLE[i] as i32;
    let b = SIN_TABLE[i + 1] as i32;
    a + (b - a) * f / 256
}

/// Cosine, as [`sin16`].
pub const fn cos16(phase: u16) -> i32 {
    sin16(phase.wrapping_add((TURN / 4) as u16))
}

/// How far a clock is into a period, as a phase (one turn per `period_ms`). The period must be under 65 536 ms.
pub const fn time_phase(now_ms: u32, period_ms: u32) -> u16 {
    // (period - 1) x 65536 still fits a u32
    ((now_ms % period_ms) * TURN / period_ms) as u16
}

/// Pastel wheel: the mean channel level, of [`PASTEL_PEAK`].
pub const PASTEL_BASE: u32 = 160;
/// Pastel wheel: the swing of each channel around [`PASTEL_BASE`] (so channels stay in 100..220 of 220).
pub const PASTEL_SWING: u32 = 60;
/// The brightest a channel gets before the value: `PASTEL_BASE + PASTEL_SWING`.
pub const PASTEL_PEAK: u32 = PASTEL_BASE + PASTEL_SWING;
/// The pastel band, percent (saturation = (max - min) / max): the wheel is designed for 41-49 %; rounding at low
/// values may widen it a little, the tests hold it to these bounds.
pub const SAT_MIN_PCT: u32 = 35;
pub const SAT_MAX_PCT: u32 = 55;

/// A pastel colour: `hue` on a 16-bit wheel (0 red, 21845 green, 43690 blue), `value` the brightest channel can
/// reach (0-255). Each channel is a cosine 120 degrees from the last around a high base, so the saturation stays in
/// [`SAT_MIN_PCT`]..[`SAT_MAX_PCT`] and the dimmest channel is never under 45 % of the brightest.
pub const fn pastel(hue: u16, value: u8) -> Rgb {
    const THIRD: u16 = (TURN / 3) as u16;
    Rgb::new(
        pastel_channel(hue, value),
        pastel_channel(hue.wrapping_sub(THIRD), value),
        pastel_channel(hue.wrapping_sub(2 * THIRD), value),
    )
}

const fn pastel_channel(phase: u16, value: u8) -> u8 {
    // (BASE + SWING cos) in Q15, 100..220 x 32767: times 255 stays under 2^31
    let q = (PASTEL_BASE as i32 * 32767 + PASTEL_SWING as i32 * cos16(phase)) as u32;
    let den = PASTEL_PEAK * 32767;
    ((q * value as u32 + den / 2) / den) as u8
}

/// Saturation of a colour, percent: (max - min) / max; 0 for black.
pub const fn saturation_pct(c: Rgb) -> u32 {
    let max = max3(c.r, c.g, c.b) as u32;
    let min = min3(c.r, c.g, c.b) as u32;
    match ((max - min) * 100).checked_div(max) {
        Some(s) => s,
        None => 0,
    }
}

const fn max3(a: u8, b: u8, c: u8) -> u8 {
    let m = if a > b { a } else { b };
    if m > c { m } else { c }
}

const fn min3(a: u8, b: u8, c: u8) -> u8 {
    let m = if a < b { a } else { b };
    if m < c { m } else { c }
}

/// The wave goes once round the hue wheel in this long at any one place.
pub const WAVE_PERIOD_MS: u32 = 12_000;
/// Hue change per tenth of a millimetre across the board (x) and down it (y): one turn over about 300 mm along x, so
/// the 232 mm board shows about three quarters of the wheel at once, a diagonal band moving right to left.
pub const WAVE_KX: u32 = 22;
pub const WAVE_KY: u32 = 9;

/// The travelling wave at full value: hue from the clock less the position.
pub const fn wave(p: Pos, now_ms: u32) -> Rgb {
    pastel(wave_hue(p, now_ms), 255)
}

/// The wave's hue at `p` (also the ripples' base).
pub const fn wave_hue(p: Pos, now_ms: u32) -> u16 {
    let space = (p.x as u32 * WAVE_KX + p.y as u32 * WAVE_KY) as u16;
    time_phase(now_ms, WAVE_PERIOD_MS).wrapping_sub(space)
}

/// The aurora's dimmest value (of 255): its brightness swells between this and full.
pub const AURORA_MIN: u32 = 166;

/// Drifting pastel clouds: three sines over x, y and time, each bending the next (a cheap domain warp, so the shapes
/// flow instead of sliding), a slow drift of the whole palette (one turn in 40 s), and a brightness swell from a
/// fourth sine. Every period is between 11 and 40 s: nothing flickers.
pub const fn aurora(p: Pos, now_ms: u32) -> Rgb {
    let x = p.x as u32;
    let y = p.y as u32;
    let s1 = sin16(
        x.wrapping_mul(28)
            .wrapping_add(time_phase(now_ms, 14_000) as u32) as u16,
    );
    let s2 = sin16(
        (y * 45)
            .wrapping_sub(time_phase(now_ms, 19_000) as u32)
            .wrapping_add((s1 / 4) as u32) as u16,
    );
    let s3 = sin16(
        ((x + y) * 17)
            .wrapping_add(time_phase(now_ms, 23_000) as u32)
            .wrapping_add((s2 / 4) as u32) as u16,
    );
    // the palette drifts round the wheel; the clouds spread it by up to a third of a turn either way
    let hue = (time_phase(now_ms, 40_000) as u32).wrapping_add(((s2 + s3) / 3) as u32) as u16;
    let b = sin16(
        (x * 22)
            .wrapping_sub(y * 30)
            .wrapping_add(time_phase(now_ms, 11_000) as u32)
            .wrapping_add((s3 / 4) as u32) as u16,
    );
    // b in -32767..=32767 -> value AURORA_MIN..=255
    let v = AURORA_MIN + ((b + 32767) as u32 * (255 - AURORA_MIN) + 32767) / 65534;
    pastel(hue, v as u8)
}

/// Rings at once (a new press past this many reuses the oldest ring).
pub const RIPPLES: usize = 8;
/// Ring speed: tenths of a millimetre per millisecond x 2 (3 = 150 mm/s), so a ring crosses the board in about 1.5 s.
pub const RIPPLE_SPEED_X2: u32 = 3;
/// Ring speed, mm/s (for the docs).
pub const RIPPLE_SPEED: u32 = RIPPLE_SPEED_X2 * 50;
/// A ring fades out over this long.
pub const RIPPLE_LIFE_MS: u32 = 1600;
/// Half the ring's width, tenths of a millimetre (about one key pitch across in all).
pub const RIPPLE_HALF_WIDTH: u32 = 160;

/// The rings started by presses: where and when.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ripples {
    rings: [Option<(Pos, u32)>; RIPPLES],
    next: usize,
}

impl Default for Ripples {
    fn default() -> Self {
        Self::new()
    }
}

impl Ripples {
    pub const fn new() -> Self {
        Self {
            rings: [None; RIPPLES],
            next: 0,
        }
    }

    /// A ring from `p`, starting `now_ms`.
    pub const fn start(&mut self, p: Pos, now_ms: u32) {
        self.rings[self.next] = Some((p, now_ms));
        self.next = (self.next + 1) % RIPPLES;
    }

    pub const fn clear(&mut self) {
        *self = Self::new();
    }

    /// Rings still visible at `now_ms`.
    pub fn live(&self, now_ms: u32) -> usize {
        self.rings
            .iter()
            .flatten()
            .filter(|(_, t)| now_ms.wrapping_sub(*t) < RIPPLE_LIFE_MS)
            .count()
    }

    /// How strongly the rings light `p` at `now_ms`, 0-255 (the strongest ring wins).
    pub fn level(&self, p: Pos, now_ms: u32) -> u8 {
        let mut best = 0;
        for &(o, t) in self.rings.iter().flatten() {
            let age = now_ms.wrapping_sub(t);
            if age >= RIPPLE_LIFE_MS {
                continue;
            }
            let dx = (p.x as i32 - o.x as i32).unsigned_abs();
            let dy = (p.y as i32 - o.y as i32).unsigned_abs();
            let d = isqrt(dx * dx + dy * dy);
            let r = age * RIPPLE_SPEED_X2 / 2;
            let off = d.abs_diff(r);
            if off >= RIPPLE_HALF_WIDTH {
                continue;
            }
            // smoothstep across the ring's width, times a linear fade over its life
            let q = 255 - off * 255 / RIPPLE_HALF_WIDTH;
            let soft = q * q * (3 * 255 - 2 * q) / (255 * 255);
            let l = soft * (RIPPLE_LIFE_MS - age) / RIPPLE_LIFE_MS;
            if l > best {
                best = l;
            }
        }
        best as u8
    }
}

/// Integer square root (floor), bit by bit: 16 steps, no division.
pub const fn isqrt(v: u32) -> u32 {
    let mut op = v;
    let mut res = 0u32;
    let mut one = 1u32 << 30;
    while one > op {
        one >>= 2;
    }
    while one != 0 {
        if op >= res + one {
            op -= res + one;
            res = (res >> 1) + one;
        } else {
            res >>= 1;
        }
        one >>= 2;
    }
    res
}
