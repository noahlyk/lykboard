//! LED data on the STB test pad (PE10) from timer TIM1, for the first board (feature `led-stb`).
//!
//! Added while the first board's dark LED was blamed on PB5 (a decay test that relied on R503 pulling the line low;
//! R503 does not). PB5 works: driven high and low with PE10 listening on the same line, PE10 followed. The real fault
//! was a damaged level shifter U501, now replaced. The first board still has the wire from the STB pad (TP11, PE10,
//! LQFP-100 pin 40) to R503 pad 1 (LED_DATA3V3, before U501), so with that wire fitted either this driver (PE10)
//! or the SPI on PB5 must drive the line, never both (the scan strobe on PE10 would fight PB5).
//!
//! PE10 has no SPI function; it is TIM1_CH2N (AF1), so each LED bit is one PWM period whose high time says 0 or 1. CCR2 is preloaded: the next bit is written during the current one, polling the update flag, with
//! interrupts off (24 bits x about 1.25 us per LED). Polled, so it suits a few LEDs (the one-key image), not the full
//! 76-LED frame of the app (that would need the update DMA).
//!
//! Output: CC2NE only (CC2E off), so OC2N = OC2REF; PWM mode 1, CCR2 = 0 between frames holds the line low, which is
//! the SK6812 reset.

use embassy_stm32::gpio::{Level, Output};
use embassy_stm32::pac;

/// Timer clock: APB2 is divided (by 2), so the timers run at twice PCLK2 = SYSCLK (216 MHz).
pub const TIMER_HZ: u32 = steno_common::clocks::SYSCLK_HZ;
/// Timer ticks per SPI bit of the SPI encoder (296.3 ns at 3.375 MHz), so the same symbols give the same times.
pub const TICKS_PER_SPI_BIT: u32 = TIMER_HZ / 3_375_000;
const _: () = assert!(TICKS_PER_SPI_BIT == 64);

const TIM1: usize = 0x4001_0000;
const CR1: usize = 0x00;
const SR: usize = 0x10;
const EGR: usize = 0x14;
const CCMR1: usize = 0x18;
const CCER: usize = 0x20;
const CNT: usize = 0x24;
const PSC: usize = 0x28;
const ARR: usize = 0x2C;
const CCR2: usize = 0x38;
const BDTR: usize = 0x44;

/// One LED bit as timer ticks: high time of a 0, high time of a 1, and the period.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BitTicks {
    pub zero_high: u32,
    pub one_high: u32,
    pub period: u32,
}

impl BitTicks {
    /// The same times as SPI symbols (`bits` SPI bits per LED bit; `zero`/`one` right-aligned patterns with their
    /// high bits first), e.g. `steno_poc::Symbols`.
    pub const fn from_symbols(bits: u8, zero: u8, one: u8) -> Self {
        Self {
            zero_high: high_bits(bits, zero) * TICKS_PER_SPI_BIT,
            one_high: high_bits(bits, one) * TICKS_PER_SPI_BIT,
            period: bits as u32 * TICKS_PER_SPI_BIT,
        }
    }
}

/// Leading high bits of a `bits`-wide right-aligned symbol.
const fn high_bits(bits: u8, pattern: u8) -> u32 {
    (pattern << (8 - bits)).leading_ones()
}

/// The LED supply switch (LED_EN) and the timer-driven data line on PE10.
pub struct TimLeds<'d> {
    en: Output<'d>,
}

impl<'d> TimLeds<'d> {
    /// Takes PE10 over from GPIO (call after the key scanner, which sets PE10 up as its strobe output) and starts
    /// TIM1 with the line low.
    pub fn new(en: Output<'d>) -> Self {
        let rcc = pac::RCC;
        rcc.apb2enr().modify(|w| w.set_tim1en(true));
        rcc.ahb1enr().modify(|w| w.set_gpioeen(true));
        cortex_m::asm::dsb();
        // SAFETY: TIM1 registers (this driver owns TIM1) and PE10's mode, alternate function, speed and pull bits.
        unsafe {
            let w = |off: usize, v: u32| ((TIM1 + off) as *mut u32).write_volatile(v);
            w(CR1, 0);
            w(PSC, 0);
            w(ARR, 255);
            w(CCR2, 0);
            // CC2S = output, OC2M = 110 (PWM mode 1), OC2PE = preload.
            w(CCMR1, (0b110 << 12) | (1 << 11));
            // CC2NE on, CC2NP 0 (active high), CC2E off.
            w(CCER, 1 << 6);
            // MOE: main output enable (TIM1 is an advanced timer).
            w(BDTR, 1 << 15);
            w(EGR, 1); // UG: load the preloaded registers now
            w(SR, 0);
            w(CR1, (1 << 7) | 1); // ARPE, CEN
        }
        let g = pac::GPIOE;
        g.pupdr()
            .modify(|w| w.set_pupdr(10, pac::gpio::vals::Pupdr::PULL_DOWN));
        g.ospeedr()
            .modify(|w| w.set_ospeedr(10, pac::gpio::vals::Ospeedr::MEDIUM_SPEED));
        g.otyper()
            .modify(|w| w.set_ot(10, pac::gpio::vals::Ot::PUSH_PULL));
        g.afr(1).modify(|w| w.set_afr(10 - 8, 1));
        g.moder()
            .modify(|w| w.set_moder(10, pac::gpio::vals::Moder::ALTERNATE));
        Self { en }
    }

    /// Meter test: the data line runs a steady PWM with `high` ticks of `period` (0 stops it, line low), so a DC meter
    /// reads the duty times the high level at every point of the data path. `send` must not run meanwhile.
    pub fn steady(&mut self, high: u32, period: u32) {
        // SAFETY: TIM1 registers only (owned by this driver).
        unsafe {
            let w = |off: usize, v: u32| ((TIM1 + off) as *mut u32).write_volatile(v);
            w(ARR, period.max(2) - 1);
            w(CCR2, high);
            w(EGR, 1);
        }
    }

    /// Switch the LED supply on or off.
    pub fn power(&mut self, on: bool) {
        self.en.set_level(if on { Level::High } else { Level::Low });
    }

    pub fn is_powered(&self) -> bool {
        self.en.is_set_high()
    }

    /// Sends `colours` in the SK6812's order (green, red, blue; MSB first) with the bit times `t`, then holds the line
    /// low (the reset). The caller leaves at least 280 us between calls.
    pub fn send(&mut self, colours: &[steno_leds::color::Rgb], t: BitTicks) {
        // SAFETY: TIM1 registers only (owned by this driver); interrupts off so no bit is stretched.
        cortex_m::interrupt::free(|_| unsafe {
            let r = |off: usize| ((TIM1 + off) as *const u32).read_volatile();
            let w = |off: usize, v: u32| ((TIM1 + off) as *mut u32).write_volatile(v);
            w(ARR, t.period - 1);
            w(CCR2, 0);
            w(EGR, 1); // restart the period with the new length, line low
            w(SR, 0);
            let wait = || {
                while r(SR) & 1 == 0 {}
                w(SR, 0);
            };
            for c in colours {
                for byte in [c.g, c.r, c.b] {
                    for i in (0..8).rev() {
                        w(
                            CCR2,
                            if byte >> i & 1 == 1 {
                                t.one_high
                            } else {
                                t.zero_high
                            },
                        );
                        wait();
                    }
                }
            }
            w(CCR2, 0);
            wait(); // the last bit runs to its end
            wait(); // and the line is low from here on
            let _ = r(CNT);
        });
    }
}
