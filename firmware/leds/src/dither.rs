//! Temporal dithering: finer brightness than the LED's 8-bit PWM.
//!
//! **Why:** the SK6812MINI-E has no brightness input of its own. Each channel is a constant-current driver (12 mA)
//! switched by an 8-bit PWM, and the chip has no global current or brightness register (unlike an APA102's 5-bit
//! global field); the board has no other handle on it either: the LED supply is the TPS2553 load switch (`LED_EN`,
//! on or off, soft start 0.2-1.5 ms; its ILIM resistor R500 sets a protection limit of 314-397 mA, not a drive
//! current), and switching the supply off resets the chips. So the only way to dim is the PWM value, and near the
//! bottom one count is a large step of the light (1 to 2 doubles it; the steno look's resting keys sit at 2-5 counts).
//!
//! **How:** the effects render each LED in 1/256 of a count ([`Rgb16`]); this module sends that as a run of 8-bit
//! frames whose average is the value: each channel's value is rounded to [`STEPS`] steps per count (a quarter
//! count), and a per-LED, per-channel accumulator carries the remainder from frame to frame (first-order error
//! diffusion, a sigma-delta): the channel shows `n` or `n + 1`, never anything else, and `n + 1` on exactly the
//! share of frames the fraction asks for. The effective resolution is 8 + [`FRAC_BITS`] = 10 bits.
//!
//! **Flicker:** a constant fraction repeats every [`STEPS`] frames at most, so the slowest component it adds is
//! [`RATE_HZ`] / [`STEPS`] = 62.5 Hz (a quarter or three quarters; a half is 125 Hz), one count deep. The finer
//! choice, 3 bits (eighths), would put a 31 Hz component on the dimmest keys, where it can be seen; 2 bits keeps every
//! component above the flicker fusion of a dim light. The floor ([`crate::gamma::scale_lit16`]) holds the dimmest
//! step at one steady count, so no LED blinks between dark and lit. The LEDs start at different phases
//! ([`Dither::new`]), so keys in the same colour do not step together.
//!
//! **Rate:** one 8-bit frame every [`FRAME_MS`] (250 Hz); the effects still render every [`FRAMES_PER_CONTENT`]th
//! (16 ms, 62 Hz), and the frames between are further dither steps of the same content. A frame is 2.59 ms on the wire
//! (`encode::frame_len`), so 1.4 ms of every 4 ms are left for the render, the cap and the encode.

use crate::NUM_LEDS;
use crate::color::{Frame, Frame16, Rgb};

/// Bits below the count that the dither shows.
pub const FRAC_BITS: u32 = 2;
/// Steps per count (a quarter count each).
pub const STEPS: u8 = 1 << FRAC_BITS;
const SHIFT: u32 = 8 - FRAC_BITS;
/// One dithered frame this often (the LED task's tick).
pub const FRAME_MS: u32 = 4;
/// Frames a second.
pub const RATE_HZ: u32 = 1000 / FRAME_MS;
/// The effects render a new frame every this many dithered frames (16 ms); the others dither the same one.
pub const FRAMES_PER_CONTENT: u32 = 4;
/// The slowest flicker component a constant level makes, in tenths of a hertz: one count every [`STEPS`] frames.
pub const SLOWEST_FLICKER_DHZ: u32 = 10_000 / (FRAME_MS * STEPS as u32);
/// Effective bits per channel.
pub const EFFECTIVE_BITS: u32 = 8 + FRAC_BITS;

/// A channel value (1/256 counts) on the dither's grid: in steps of 1/[`STEPS`] count, rounded to the nearest.
pub const fn quantize(v: u16) -> u16 {
    ((v as u32 + (1 << (SHIFT - 1))) >> SHIFT) as u16
}

/// The largest count the dither sends for `v`: the count above it when it has a fraction on the grid, else its
/// count. Never more than `v` rounded up to a whole count (what the current cap counts on).
pub const fn peak(v: u16) -> u8 {
    let q = quantize(v) as u32;
    let n = q.div_ceil(STEPS as u32);
    if n > 255 { 255 } else { n as u8 }
}

/// Whether `v` sits between two counts on the grid (the dither moves it frame to frame).
pub const fn fractional(v: u16) -> bool {
    !quantize(v).is_multiple_of(STEPS as u16)
}

/// The accumulators: what each channel of each LED still owes, in steps (0 ..< [`STEPS`]).
#[derive(Clone, Debug)]
pub struct Dither {
    acc: [[u8; 3]; NUM_LEDS],
}

impl Default for Dither {
    fn default() -> Self {
        Self::new()
    }
}

impl Dither {
    /// Every LED starts at its own phase (3 x the chain index plus the channel, mod [`STEPS`]): neighbours on the
    /// chain sit next to each other on the board, so four of them in a row cover all four phases and the board's
    /// light stays even while each key dithers.
    pub const fn new() -> Self {
        let mut acc = [[0u8; 3]; NUM_LEDS];
        let mut i = 0;
        while i < NUM_LEDS {
            let mut ch = 0;
            while ch < 3 {
                acc[i][ch] = ((3 * i + ch) % STEPS as usize) as u8;
                ch += 1;
            }
            i += 1;
        }
        Self { acc }
    }

    /// The next 8-bit frame of LEDs `first..last` of `target` into `out` (the rest of `out` is not touched).
    pub fn step(&mut self, target: &Frame16, out: &mut Frame, first: usize, last: usize) {
        let last = last.min(NUM_LEDS);
        for i in first..last {
            let t = target.0[i];
            let acc = &mut self.acc[i];
            out.0[i] = Rgb::new(
                channel(&mut acc[0], t.r),
                channel(&mut acc[1], t.g),
                channel(&mut acc[2], t.b),
            );
        }
    }
}

/// One channel's next count; `acc` carries the remainder.
const fn channel(acc: &mut u8, v: u16) -> u8 {
    let q = quantize(v);
    let n = (q >> FRAC_BITS) as u8;
    let sum = *acc + (q as u8 & (STEPS - 1));
    if sum >= STEPS {
        *acc = sum - STEPS;
        n + 1
    } else {
        *acc = sum;
        n
    }
}
