//! The wireless revision's pin map, all three chips, in this one file.
//!
//! F723 and keyboard radio: the rev C pin map from the board design (routed board, branch `wireless-experimental`;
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
    pub const RADIO_WAKE: (u8, u8) = (b'B', 6);
    /// In (EXTI9), active high: the radio has a status the F723 has not asked for yet.
    pub const RADIO_IRQ: (u8, u8) = (b'B', 9);
    /// Out, open drain, low = radio in reset.
    pub const RADIO_RESET: (u8, u8) = (b'D', 7);
    /// SWD to the module (to flash it from the F723; not used by this firmware yet).
    pub const RADIO_SWDIO: (u8, u8) = (b'D', 4);
    pub const RADIO_SWCLK: (u8, u8) = (b'D', 3);
    /// Out: low or floating = sensors and muxes powered, high = off.
    ///
    /// Driven low the rail needs `power::RAIL_RAMP_US` to come up; floating (after a reset) only R714 (1 M) pulls the
    /// gate against C704, and it takes about 10 ms.
    pub const SENSORS_OFF: (u8, u8) = (b'B', 11);
    /// In: high = the power switch is in (on).
    pub const SWITCH_SENSE: (u8, u8) = (b'C', 13);
    pub const SWITCH_ON_LEVEL: bool = true;
    /// In, pull-up: the charger's PGOOD, low = USB 5 V present.
    pub const USB_POWER_N: (u8, u8) = (b'E', 14);
    /// In, pull-up: the charger's CHG, low = charging.
    pub const CHARGING_N: (u8, u8) = (b'C', 2);
    // The charger's input limit is fixed at 500 mA on the board (EN2 low, EN1 high): no pins.
    /// Analog: the cell through a divider (ADC1 channel).
    pub const BATTERY: (u8, u8) = (b'A', 5);
    pub const BATTERY_ADC_CHANNEL: u8 = 5;
    /// Cell voltage = pin voltage x NUM / DEN.
    pub const BATTERY_DIVIDER: (u32, u32) = (2, 1);
    /// Brain link (feature `brain`; the `brain_link_pins!` macro in `board` names the same pins).
    pub const BRAIN_SCK: (u8, u8) = (b'C', 10);
    pub const BRAIN_MISO: (u8, u8) = (b'C', 11);
    pub const BRAIN_MOSI: (u8, u8) = (b'C', 12);
    pub const BRAIN_CS: (u8, u8) = (b'A', 15);
    pub const BRAIN_IRQ: (u8, u8) = (b'D', 12);
    pub const HOST_IRQ: (u8, u8) = (b'D', 13);
    pub const BRAIN_EN: (u8, u8) = (b'D', 14);
    pub const BRAIN_BOOT: (u8, u8) = (b'D', 15);
    /// USART2 TX, to the brain's U0RXD (ROM loader).
    pub const BRAIN_RXD: (u8, u8) = (b'D', 5);
    /// USART2 RX, from the brain's U0TXD.
    pub const BRAIN_TXD: (u8, u8) = (b'D', 6);
    /// LEDs: the chain's data (SPI1 MOSI) and the supply switch's enable.
    pub const LED_DATA3V3: (u8, u8) = (b'B', 5);
    pub const LED_EN: (u8, u8) = (b'B', 8);
    /// The LED switch's fault output (rev C: PE13, moved from PB7). The firmware never reads it; the pin is
    /// listed so the pin-map test covers it.
    pub const LED_FAULT: (u8, u8) = (b'E', 13);
    /// Scan-rate test pad.
    pub const SCAN_STROBE: (u8, u8) = (b'E', 10);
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

/// The receiver dongle: board v3 (`pcb/receiver`), Fanstel BC840M (nRF52840).
///
/// No 32.768 kHz crystal (internal RC);
/// VDD = VDDH = 3.3 V from the board's LDO, so the on-chip regulators run in plain LDO mode; the 5 V VBUS pin feeds
/// only the USB regulator and the VBUS detect. nRESET is P0.18 (the UICR is written by the firmware's first boot).
pub mod dongle {
    /// LED, active high through 1 k (module pad G7).
    pub const LED: (u8, u8) = (0, 5);
    /// Pair button to GND, internal pull-up, active low (module pad G1).
    pub const BUTTON: (u8, u8) = (0, 30);
    /// The RST test pad (module pad B4): nRESET once `UICR.PSELRESET[0..1]` = 18.
    pub const RESET: (u8, u8) = (0, 18);
    /// `UICR.PSELRESET[0]` and `[1]` (addresses 0x1000_1200 and 0x1000_1204): bit 31 = 0 (connected), pin = 18.
    pub const UICR_PSELRESET: u32 = 18;
    /// BC840M pad -> (board v3 net, nRF52840 pin).
    ///
    /// The nets are `pcb/receiver/fab/netlist.md`'s, the pins Fanstel's
    /// pin table (datasheet v1.08 p. 13-14) as audited by `pcb/receiver/tools/check.py`. USB D+ / D- / VBUS are fixed
    /// pins of the chip, not GPIO; SWD is the debug port.
    pub const PADS: [(&str, &str, &str); 10] = [
        ("G7", "LED", "P0.05"),
        ("G1", "BTN", "P0.30"),
        ("B4", "RESET", "P0.18"),
        ("A4", "DP", "D+"),
        ("A5", "DM", "D-"),
        ("B5", "VBUSF", "VBUS"),
        ("B1", "SWDIO", "SWDIO"),
        ("C1", "SWCLK", "SWDCLK"),
        ("F5", "+3V3", "VDD"),
        ("A7", "+3V3", "VDDH"),
    ];
}
