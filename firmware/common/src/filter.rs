//! Sample filtering: an integer exponential moving average and the mux crosstalk correction.

/// Fractional bits kept by the EMA. With 8 bits the steady-state error is below half an LSB for shifts up to 7,
/// so a constant input comes out exactly.
const FRAC: u32 = 8;

/// Exponential moving average, alpha = 1 / 2^shift. Shift 0 passes samples through unchanged.
#[derive(Clone, Copy, Debug, Default)]
pub struct Ema {
    acc: i32,
    primed: bool,
}

impl Ema {
    pub const fn new() -> Self {
        Self {
            acc: 0,
            primed: false,
        }
    }

    /// Forgets the history; the next sample is taken as-is.
    pub const fn reset(&mut self) {
        self.primed = false;
    }

    pub fn update(&mut self, x: u16, shift: u8) -> u16 {
        let x = (x as i32) << FRAC;
        if self.primed {
            self.acc += (x - self.acc) >> shift.min(15);
        } else {
            self.acc = x;
            self.primed = true;
        }
        self.value()
    }

    pub const fn value(&self) -> u16 {
        ((self.acc + (1 << (FRAC - 1))) >> FRAC) as u16
    }
}

/// Removes charge-sharing crosstalk from the previous channel on the same mux.
///
/// `V = (Vmeas - k * Vprev) / (1 - k)`, k in Q16 (65536 = 1.0). `k_q16 = 0` returns `meas` unchanged.
/// The result is clamped to the 12-bit ADC range.
pub fn crosstalk_correct(meas: u16, prev: u16, k_q16: u32) -> u16 {
    if k_q16 == 0 {
        return meas;
    }
    let k = k_q16.min(1 << 15) as i64; // k above 0.5 would be a broken board, not crosstalk
    let num = ((meas as i64) << 16) - k * prev as i64;
    let den = (1i64 << 16) - k;
    (num / den).clamp(0, 4095) as u16
}
