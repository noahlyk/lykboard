//! The wireless revision's pin map, all three chips, in this one file.
//!
//! F723 and keyboard radio: the rev C pin map from the board design (2026-12-10, phase 1: not routed or checked yet;
//! compare with `pcb/` before flashing a wireless board). Dongle: the receiver design's.
//!
//! A pin is `(port, number)`. F723: port letter. nRF52840: port 0 or 1.

/// STM32F723 (keyboard).
pub mod f723 {
    /// UART8 TX (AF8) to the radio. The app's pin macro (`radio_pins!` in `board`) names the same pins.
    pub const RADIO_TX: (u8, u8) = (b'E', 1);
    /// UART8 RX (AF8) from the radio.
    pub const RADIO_RX: (u8, u8) = (b'E', 0);
    /// Out, high while bytes are coming: the radio runs its UART receiver only then.
    pub const RADIO_WAKE: (u8, u8) = (b'E', 3);
    /// In (EXTI2), active high: the radio has a status the F723 has not asked for yet.
    pub const RADIO_IRQ: (u8, u8) = (b'E', 2);
    /// Out, open drain, low = radio in reset.
    pub const RADIO_RESET: (u8, u8) = (b'E', 4);
    /// SWD to the module (to flash it from the F723; not used by this firmware yet).
    pub const RADIO_SWDIO: (u8, u8) = (b'E', 5);
    pub const RADIO_SWCLK: (u8, u8) = (b'E', 6);
    /// Out: low or floating = sensors and muxes powered, high = off. The rail needs `power::RAIL_RAMP_US` to come up.
    pub const SENSORS_OFF: (u8, u8) = (b'E', 11);
    /// In: high = the power switch is in (on).
    pub const SWITCH_SENSE: (u8, u8) = (b'C', 13);
    pub const SWITCH_ON_LEVEL: bool = true;
    /// In, pull-up: the charger's PGOOD, low = USB 5 V present.
    pub const USB_POWER_N: (u8, u8) = (b'E', 14);
    /// In, pull-up: the charger's CHG, low = charging.
    pub const CHARGING_N: (u8, u8) = (b'E', 15);
    /// The charger's input limit. Left as inputs: 500 mA. EN1 low and EN2 high: about 700 mA.
    pub const CHARGER_EN1: (u8, u8) = (b'E', 12);
    pub const CHARGER_EN2: (u8, u8) = (b'E', 13);
    /// Analog: the USB-C CC pins (ADC1 channel).
    pub const CC1: (u8, u8) = (b'C', 3);
    pub const CC1_ADC_CHANNEL: u8 = 13;
    pub const CC2: (u8, u8) = (b'A', 5);
    pub const CC2_ADC_CHANNEL: u8 = 5;
    /// Analog: the cell through a divider (ADC1 channel).
    pub const BATTERY: (u8, u8) = (b'A', 4);
    pub const BATTERY_ADC_CHANNEL: u8 = 4;
    /// Cell voltage = pin voltage x NUM / DEN.
    pub const BATTERY_DIVIDER: (u32, u32) = (2, 1);
}

/// The keyboard's radio module (nRF52840, E73). 32.768 kHz crystal fitted; VDDH tied to VDD (3.3 V); no USB.
pub mod radio {
    /// UARTE TXD, to the F723's RX.
    pub const TXD: (u8, u8) = (0, 24);
    /// UARTE RXD, from the F723's TX.
    pub const RXD: (u8, u8) = (0, 13);
    /// In, pull-down: the F723 is about to send.
    pub const WAKE: (u8, u8) = (1, 9);
    /// Out, high: a status is waiting.
    pub const IRQ: (u8, u8) = (0, 5);
    /// nRESET is P0.18 (embassy-nrf sets UICR PSELRESET).
    pub const RESET: (u8, u8) = (0, 18);
}

/// The receiver dongle (nRF52840, E73-2G4M08S1C). No 32.768 kHz crystal; VDD = VDDH = 3.3 V.
pub mod dongle {
    /// LED, active high through 1 k (module pin 15).
    pub const LED: (u8, u8) = (0, 5);
    /// Pair button to GND, internal pull-up, active low (module pin 10).
    pub const BUTTON: (u8, u8) = (0, 30);
}
