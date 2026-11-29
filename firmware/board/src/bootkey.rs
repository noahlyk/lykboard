//! Reads the bootloader key (R1C1) once, straight out of reset.
//!
//! At reset the mux select lines float and their 100 k pull-downs hold every mux on channel 0, so the key's mux
//! output pin carries R1C1 without driving anything (pcb/BUILD-REPORT.md section 1). The CPU still runs on the
//! 16 MHz HSI: ADC clock = PCLK2 / 2 = 8 MHz, well under the limit. Every register touched is put back to its reset
//! state through the RCC reset bits, so the application starts from a clean chip.

use embassy_stm32::pac;
use pac::adc::vals::SampleTime;
use pac::adccommon::vals::Adcpre;
use pac::gpio::vals::Moder;
use steno_common::keytable::{AdcInput, BOOT_KEY, KEY_SLOTS, MUX_INPUTS};

/// Core clock out of reset (HSI).
const RESET_CPU_HZ: u32 = 16_000_000;
const SAMPLES: u32 = 16;
/// Wait between enabling the ADC and the first sample. The key's output sits behind 2.2 k and 22 nF to ground
/// (time constant 48 us) and starts from 0 V at power-up; the first conversions would otherwise read the charging
/// capacitor, which looks like a deep key press and sends every cold boot into the bootloader. 500 us is ten time
/// constants; the 16 samples then take about 1 ms more (480 cycles at 8 MHz each).
const SETTLE_US: u32 = 500;

pub(crate) fn gpio(port: u8) -> pac::gpio::Gpio {
    match port {
        b'A' => pac::GPIOA,
        b'B' => pac::GPIOB,
        b'C' => pac::GPIOC,
        b'D' => pac::GPIOD,
        b'E' => pac::GPIOE,
        _ => panic!("GPIO port not on LQFP100"),
    }
}

pub(crate) fn adc(n: u8) -> pac::adc::Adc {
    match n {
        1 => pac::ADC1,
        2 => pac::ADC2,
        3 => pac::ADC3,
        _ => panic!("no such ADC"),
    }
}

pub const fn input() -> AdcInput {
    MUX_INPUTS[KEY_SLOTS[BOOT_KEY].mux as usize]
}

/// Average of a few conversions of the bootloader key's mux output. Call before `embassy_stm32::init`.
pub fn read_raw() -> u16 {
    let inp = input();
    let port_bit = inp.pin.port_index();
    let rcc = pac::RCC;
    let a = adc(inp.adc);

    rcc.ahb1enr().modify(|w| w.0 |= 1 << port_bit);
    rcc.apb2enr().modify(|w| match inp.adc {
        1 => w.set_adc1en(true),
        2 => w.set_adc2en(true),
        _ => w.set_adc3en(true),
    });
    cortex_m::asm::dsb();
    gpio(inp.pin.port)
        .moder()
        .modify(|w| w.set_moder(inp.pin.pin as usize, Moder::ANALOG));
    pac::ADC123_COMMON
        .ccr()
        .modify(|w| w.set_adcpre(Adcpre::DIV2));

    // Long sampling time: the pin sees the 22 nF key capacitor through the mux, so this is about accuracy only.
    if inp.channel < 10 {
        a.smpr2()
            .modify(|w| w.set_smp(inp.channel as usize, SampleTime::CYCLES480));
    } else {
        a.smpr1()
            .modify(|w| w.set_smp(inp.channel as usize - 10, SampleTime::CYCLES480));
    }
    a.sqr1().modify(|w| w.set_l(0));
    a.sqr3().modify(|w| w.set_sq(0, inp.channel));
    a.cr2().modify(|w| w.set_adon(true));
    crate::delay_us(SETTLE_US, RESET_CPU_HZ); // covers tSTAB (a few us) and the key's RC (see SETTLE_US)

    let mut sum = 0u32;
    for _ in 0..SAMPLES {
        a.sr().modify(|w| w.set_eoc(false));
        a.cr2().modify(|w| w.set_swstart(true));
        let mut spins = 0u32;
        while !a.sr().read().eoc() {
            spins += 1;
            if spins > 100_000 {
                break; // never hang the boot path on a dead ADC; the result is then just wrong
            }
        }
        sum += a.dr().read().data() as u32;
    }

    // Back to reset state: ADC block and the GPIO port (GPIOA's reset value keeps SWD on PA13/PA14).
    a.cr2().modify(|w| w.set_adon(false));
    rcc.apb2rstr().modify(|w| w.set_adcrst(true));
    rcc.apb2rstr().modify(|w| w.set_adcrst(false));
    rcc.ahb1rstr().modify(|w| w.0 |= 1 << port_bit);
    rcc.ahb1rstr().modify(|w| w.0 &= !(1 << port_bit));
    rcc.apb2enr().modify(|w| {
        w.set_adc1en(false);
        w.set_adc2en(false);
        w.set_adc3en(false);
    });
    rcc.ahb1enr().modify(|w| w.0 &= !(1 << port_bit));

    (sum / SAMPLES) as u16
}
