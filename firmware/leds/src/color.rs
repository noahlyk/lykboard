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
