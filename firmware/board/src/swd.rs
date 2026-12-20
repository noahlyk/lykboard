//! The SWD port to the radio module on the F723's pins (feature `wireless`): SWCLK PD3, SWDIO PD4, nRESET PD7.
//!
//! `radio_link::swd::SwdPort` for the three nets that also go to J800. The pins stay in analog mode (`pins::park_unused`)
//! and PD7 stays an open-drain output released high (`wireless::init`) until a session starts; `park` puts them back
//! exactly so. Direct register access like the rest of this crate. **Never run on a chip**: the achievable clock is an
//! estimate from the cycle counts below (`firmware/docs/swd-flash.md`).
//!
//! Speed: each edge is one BSRR store (one cycle plus the bus), each half period a `cortex_m::asm::delay` of
//! `cpu_hz / (2 * khz * 1000) - OVERHEAD` cycles, so SWCLK is `khz` as long as that is larger than a handful of cycles;
//! at 216 MHz 4 MHz leaves 27 cycles a half period for the call and the store. The service refuses more than 4 MHz.

use embassy_stm32::pac;
use pac::gpio::vals::{Moder, Ospeedr, Pupdr};
use radio_link::pins::f723 as pins;
use radio_link::swd::SwdPort;

/// Cycles a half period spends outside the delay loop (the BSRR store, the call, the loop set-up): a guess to be
/// measured with a logic analyser.
const OVERHEAD: u32 = 12;

pub struct F723Swd {
    cpu_hz: u32,
    half_cycles: u32,
    clk_out: bool,
    dio_out: bool,
}

fn gpio(pin: (u8, u8)) -> pac::gpio::Gpio {
    crate::bootkey::gpio(pin.0)
}

fn mode(pin: (u8, u8), m: Moder) {
    gpio(pin).moder().modify(|w| w.set_moder(pin.1 as usize, m));
}

fn set(pin: (u8, u8), high: bool) {
    gpio(pin).bsrr().write(|w| {
        if high {
            w.set_bs(pin.1 as usize, true);
        } else {
            w.set_br(pin.1 as usize, true);
        }
    });
}

impl F723Swd {
    pub const fn new(cpu_hz: u32) -> Self {
        Self {
            cpu_hz,
            half_cycles: 0,
            clk_out: false,
            dio_out: false,
        }
    }

    /// Both pins fast and without pulls, once per session.
    fn configure() {
        for pin in [pins::RADIO_SWCLK, pins::RADIO_SWDIO] {
            pac::RCC.ahb1enr().modify(|w| w.0 |= 1 << (pin.0 - b'A'));
            cortex_m::asm::dsb();
            let g = gpio(pin);
            g.ospeedr()
                .modify(|w| w.set_ospeedr(pin.1 as usize, Ospeedr::VERY_HIGH_SPEED));
            g.pupdr()
                .modify(|w| w.set_pupdr(pin.1 as usize, Pupdr::FLOATING));
        }
    }
}

impl SwdPort for F723Swd {
    fn swclk(&mut self, high: bool) {
        if !self.clk_out {
            Self::configure();
            set(pins::RADIO_SWCLK, false);
            mode(pins::RADIO_SWCLK, Moder::OUTPUT);
            self.clk_out = true;
        }
        set(pins::RADIO_SWCLK, high);
    }

    fn swdio_out(&mut self, high: bool) {
        set(pins::RADIO_SWDIO, high);
        if !self.dio_out {
            mode(pins::RADIO_SWDIO, Moder::OUTPUT);
            self.dio_out = true;
        }
    }

    fn swdio_release(&mut self) {
        if self.dio_out {
            mode(pins::RADIO_SWDIO, Moder::INPUT);
            self.dio_out = false;
        }
    }

    fn swdio_read(&mut self) -> bool {
        gpio(pins::RADIO_SWDIO)
            .idr()
            .read()
            .idr(pins::RADIO_SWDIO.1 as usize)
            == pac::gpio::vals::Idr::HIGH
    }

    fn nreset(&mut self, asserted: bool) {
        // open drain: high = released
        set(pins::RADIO_RESET, !asserted);
    }

    fn set_clock_khz(&mut self, khz: u16) {
        let khz = u32::from(khz.clamp(50, 4000));
        self.half_cycles = (self.cpu_hz / (2 * khz * 1000)).saturating_sub(OVERHEAD);
    }

    fn half_period(&mut self) {
        if self.half_cycles > 0 {
            cortex_m::asm::delay(self.half_cycles);
        }
    }

    fn delay_us(&mut self, us: u32) {
        // a long wait must not starve the watchdog
        crate::watchdog::pet();
        crate::delay_us(us, self.cpu_hz);
    }

    fn park(&mut self) {
        // as `pins::park_unused` leaves them: analog, no input buffer
        mode(pins::RADIO_SWCLK, Moder::ANALOG);
        mode(pins::RADIO_SWDIO, Moder::ANALOG);
        // the module's reset line released (open drain, high), as `wireless::init` leaves it
        set(pins::RADIO_RESET, true);
        self.clk_out = false;
        self.dio_out = false;
    }
}
