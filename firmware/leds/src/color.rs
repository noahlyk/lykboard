//! Colours and the frame buffer.

use crate::NUM_LEDS;

/// 8-bit RGB (linear; gamma is applied when the frame is encoded).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Self = Self::new(0, 0, 0);
    pub const WHITE: Self = Self::new(255, 255, 255);

    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Multiplied by `k / 255`.
    pub const fn scale(self, k: u8) -> Self {
        Self::new(mul(self.r, k), mul(self.g, k), mul(self.b, k))
    }

    /// Saturating sum.
    pub const fn add(self, o: Self) -> Self {
        Self::new(
            self.r.saturating_add(o.r),
            self.g.saturating_add(o.g),
            self.b.saturating_add(o.b),
        )
    }

    /// `self` at `255 - t`, `o` at `t` (t = 0: self, 255: o).
    pub const fn mix(self, o: Self, t: u8) -> Self {
        self.scale(255 - t).add(o.scale(t))
    }

    pub const fn is_black(self) -> bool {
        self.r | self.g | self.b == 0
    }

    pub const fn to_bytes(self) -> [u8; 3] {
        [self.r, self.g, self.b]
    }
}

/// `a * k / 255`, rounded.
pub const fn mul(a: u8, k: u8) -> u8 {
    ((a as u32 * k as u32 + 127) / 255) as u8
}

/// One LED's final channel values (gamma, brightness and cap applied) in 1/256 of a count: the 8-bit value on the
/// wire times 256, plus a fraction. Most is 255 * 256. [`crate::dither`] turns it into 8-bit frames whose average
/// is this value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Rgb16 {
    pub r: u16,
    pub g: u16,
    pub b: u16,
}

impl Rgb16 {
    pub const BLACK: Self = Self::new(0, 0, 0);
    /// The largest channel value: 255 counts.
    pub const MAX: u16 = 255 * 256;

    pub const fn new(r: u16, g: u16, b: u16) -> Self {
        Self { r, g, b }
    }

    /// An 8-bit colour exactly (no fraction).
    pub const fn from_rgb(c: Rgb) -> Self {
        Self::new((c.r as u16) << 8, (c.g as u16) << 8, (c.b as u16) << 8)
    }

    /// Each channel rounded to the nearest count (what one frame shows without the dither).
    pub const fn rounded(self) -> Rgb {
        Rgb::new(round(self.r), round(self.g), round(self.b))
    }

    pub const fn is_black(self) -> bool {
        self.r | self.g | self.b == 0
    }

    pub const fn max(self) -> u16 {
        let m = if self.r > self.g { self.r } else { self.g };
        if self.b > m { self.b } else { m }
    }

    pub const fn channels(self) -> [u16; 3] {
        [self.r, self.g, self.b]
    }
}

/// A 1/256-count value rounded to a count.
const fn round(v: u16) -> u8 {
    let r = (v as u32 + 128) >> 8;
    if r > 255 { 255 } else { r as u8 }
}

/// One [`Rgb16`] per LED, in chain order: the frame the effects render and the cap scales, before the dither.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame16(pub [Rgb16; NUM_LEDS]);

impl Frame16 {
    pub const BLACK: Self = Self([Rgb16::BLACK; NUM_LEDS]);

    /// Every LED rounded to 8 bits.
    pub fn rounded(&self) -> Frame {
        let mut f = Frame::BLACK;
        for (o, c) in f.0.iter_mut().zip(self.0) {
            *o = c.rounded();
        }
        f
    }
}

impl Default for Frame16 {
    fn default() -> Self {
        Self::BLACK
    }
}

/// One colour per LED, in chain order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame(pub [Rgb; NUM_LEDS]);

impl Frame {
    pub const BLACK: Self = Self([Rgb::BLACK; NUM_LEDS]);

    pub fn fill(&mut self, c: Rgb) {
        self.0.fill(c);
    }

    pub fn all_black(&self) -> bool {
        self.0.iter().all(|c| c.is_black())
    }
}

impl Default for Frame {
    fn default() -> Self {
        Self::BLACK
    }
}
