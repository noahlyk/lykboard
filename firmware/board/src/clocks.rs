//! embassy-stm32 RCC configuration: 25 MHz HSE crystal, PLL to 216 MHz, 48 MHz on PLL Q.

use embassy_stm32::Config;
use embassy_stm32::rcc::{
    AHBPrescaler, APBPrescaler, Hse, HseMode, Pll, PllPDiv, PllPreDiv, PllQDiv, PllSource, Sysclk,
    mux,
};
use embassy_stm32::time::Hertz;
use steno_common::clocks as c;

const PREDIV: PllPreDiv = PllPreDiv::DIV25;
const MUL: PllMul = PllMul::MUL432;
const DIVP: PllPDiv = PllPDiv::DIV2;
const DIVQ: PllQDiv = PllQDiv::DIV9;
use embassy_stm32::rcc::PllMul;

// The enum values above must say the same as the numbers in steno_common::clocks (which the tests check).
const _: () = {
    assert!(PREDIV.to_bits() as u32 == c::PLL_M);
    assert!(MUL.to_bits() as u32 == c::PLL_N);
    assert!(DIVQ.to_bits() as u32 == c::PLL_Q);
    // PLLP encodes /2 as 0
    assert!(DIVP.to_bits() == 0 && c::PLL_P == 2);
    assert!(c::AHB_DIV == 1 && c::APB1_DIV == 4 && c::APB2_DIV == 2);
};

pub fn config() -> Config {
    config_with(DIVP, APBPrescaler::DIV4, APBPrescaler::DIV2)
}

/// On the cell (wireless revision): SYSCLK 108 MHz.
///
/// Half the core's current, and every peripheral clock the same as at 216 MHz (APB1 54 MHz with its timers at 108, APB2 108 MHz, ADC 27 MHz), so no driver setting changes. Delays
/// counted in core cycles (the mux settle) take twice as long, which only widens them. 48 MHz stays for PLL Q.
#[cfg(feature = "wireless")]
pub fn config_battery() -> Config {
    config_with(PllPDiv::DIV4, APBPrescaler::DIV2, APBPrescaler::DIV1)
}

fn config_with(divp: PllPDiv, apb1: APBPrescaler, apb2: APBPrescaler) -> Config {
    let mut config = Config::default();
    config.rcc.hse = Some(Hse {
        freq: Hertz(steno_common::keytable::HSE_HZ),
        mode: HseMode::Oscillator,
    });
    config.rcc.pll_src = PllSource::HSE;
    config.rcc.pll = Some(Pll {
        prediv: PREDIV,
        mul: MUL,
        divp: Some(divp),
        divq: Some(DIVQ),
        divr: None,
    });
    config.rcc.sys = Sysclk::PLL1_P;
    config.rcc.ahb_pre = AHBPrescaler::DIV1;
    config.rcc.apb1_pre = apb1;
    config.rcc.apb2_pre = apb2;
    config.rcc.mux.clk48sel = mux::Clk48sel::PLL1_Q;
    config
}
