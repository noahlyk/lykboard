//! Unused pins in analog mode.
//!
//! The F7 resets most GPIOs to floating inputs (and PA15, PB3 and PB4 to the JTAG functions). A floating input
//! with a Schmitt trigger can draw current and pick up noise next to the ADC inputs, so every pin the board does
//! not use is switched to analog mode (no input buffer, no pull) once, right after the HAL is up.

use embassy_stm32::pac;
use steno_common::keytable::{MUX_INPUTS, SELECT_PINS};

/// Pins that keep their function: the scan strobe test pad, USB HS (PB14/PB15) and SWD (PA13/PA14).
const OTHER_USED: [(u8, u8); 5] = [(b'E', 10), (b'B', 14), (b'B', 15), (b'A', 13), (b'A', 14)];

const MODER_ANALOG: u32 = 0b11;

/// Switches every pin of ports A-E that the scan, USB or SWD does not use to analog mode.
///
/// Call after `embassy_stm32::init`; the scanner, the USB driver and the brain link (feature `brain`, its pins in
/// `brain_link`) set up their own pins afterwards. Without `brain` its pins stay parked: R400 holds the brain's EN
/// low, so the brain stays off.
pub fn park_unused() {
    // Bit per pin that stays as it is, per port A-E.
    let mut keep = [0u16; 5];
    let mut mark = |port: u8, pin: u8| keep[(port - b'A') as usize] |= 1 << pin;
    for i in &MUX_INPUTS {
        mark(i.pin.port, i.pin.pin);
    }
    for p in &SELECT_PINS {
        mark(p.port, p.pin);
    }
    for (port, pin) in OTHER_USED {
        mark(port, pin);
    }

    pac::RCC.ahb1enr().modify(|w| w.0 |= 0b1_1111); // GPIOA-GPIOE clocks
    cortex_m::asm::dsb();
    for (n, kept) in keep.iter().enumerate() {
        let mut analog = 0u32;
        for pin in 0..16 {
            if kept & (1 << pin) == 0 {
                analog |= MODER_ANALOG << (2 * pin);
            }
        }
        let port = crate::bootkey::gpio(b'A' + n as u8);
        port.moder().modify(|w| w.0 = (w.0 & !analog) | analog);
    }
}
