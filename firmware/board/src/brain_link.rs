//! The F723's wires to the ESP32-S3 brain (rev B, ARCHITECTURE.md 5): SPI master with DMA, the two IRQ lines, the
//! brain's `EN` and `GPIO0` (boot strap), and a UART to its ROM loader for recovery.
//!
//! The protocol and its state are in `steno-protocol` and `steno-hands`; this is only the hardware. Pins match the
//! routed rev B board; not run on hardware yet.

use embassy_stm32::exti::ExtiInput;
use embassy_stm32::gpio::{Level, Output, OutputOpenDrain, Speed};
use embassy_stm32::mode::Async;
use embassy_stm32::spi::{self, Spi, mode::Master};
use embassy_stm32::time::Hertz;
use embassy_stm32::usart::{self, Uart};

/// PIN MAP: must match pcb/brain-pins.md (rev B, routed; nets in pcb/kicad/netlist.md).
///
/// None of these is used elsewhere: not the ADC inputs (PA0-3, PA6-7, PB0-1, PC4-5), the mux selects and strobe
/// (PE7-10), USB HS (PB14/15), SWD (PA13/14), the ROM-loader pads (PA9/10 USART1, PA11/12 FS), HSE (PH0/1).
/// DMA1 only (the scan uses DMA2 streams 0 / 2 / 4); streams and request channels per RM0431 (DMA1 request mapping) and
/// stm32-metapac 21.0.0 (`STM32F723VE`), which embassy checks at compile time.
///
/// | Signal | Pin | Net | Brain | Use |
/// |---|---|---|---|---|
/// | SPI3_SCK | PC10 (AF6) | `BRAIN_SCK` | GPIO12 | SPI clock, F723 master |
/// | SPI3_MISO | PC11 (AF6) | `BRAIN_MISO` | GPIO13 | brain to F723 |
/// | SPI3_MOSI | PC12 (AF6) | `BRAIN_MOSI` | GPIO11 | F723 to brain |
/// | CS | PA15 (GPIO out) | `BRAIN_CS` | GPIO10 | chip select, low during a frame |
/// | IRQ in | PD12 (EXTI12, pull-up) | `BRAIN_IRQ` | GPIO9 | brain asks for a transfer, active low |
/// | IRQ out | PD13 (GPIO out) | `HOST_IRQ` | GPIO14 | F723 has a frame coming, active low |
/// | EN | PD14 (push-pull, slow) | `BRAIN_EN` | CHIP_PU | high = run; R400 100 k to GND: off until driven |
/// | GPIO0 | PD15 (open-drain) | `BRAIN_BOOT` | GPIO0 | boot strap, low at reset = ROM loader; R402 10 k up |
/// | USART2_TX | PD5 (AF7) | `BRAIN_RXD` | U0RXD (GPIO44) | ROM loader |
/// | USART2_RX | PD6 (AF7) | `BRAIN_TXD` | U0TXD (GPIO43) | ROM loader |
/// | DMA | DMA1 stream 7 / 0 ch 0 (SPI3 TX / RX), 6 / 5 ch 4 (USART2 TX / RX) | | | |
#[macro_export]
macro_rules! brain_link_pins {
    ($p:ident) => {
        (
            $p.SPI3,
            $p.PC10,
            $p.PC12,
            $p.PC11,
            $p.DMA1_CH7,
            $p.DMA1_CH0,
            $p.PA15,
            $p.PD12,
            $p.EXTI12,
            $p.PD13,
            $p.PD14,
            $p.PD15,
            $p.USART2,
            $p.PD6,
            $p.PD5,
            $p.DMA1_CH6,
            $p.DMA1_CH5,
        )
    };
}

/// SPI clock: APB1 54 MHz / 4. The brain's SPI slave takes far more; 13.5 MHz keeps the wires calm next to the
/// sensors. A 256-byte frame is about 150 us.
pub const SPI_HZ: u32 = 13_500_000;
/// The ESP32-S3 ROM loader's default baud rate.
pub const ROM_BAUD: u32 = 115_200;

/// The brain's wires.
pub struct BrainLink<'d> {
    spi: Spi<'d, Async, Master>,
    cs: Output<'d>,
    irq_in: ExtiInput<'d, Async>,
    irq_out: Output<'d>,
    en: Output<'d>,
    boot: OutputOpenDrain<'d>,
}

impl<'d> BrainLink<'d> {
    /// The link, the brain held in reset with its strap set for a normal boot; call [`Self::run`] to start it.
    pub const fn new(
        spi: Spi<'d, Async, Master>,
        cs: Output<'d>,
        irq_in: ExtiInput<'d, Async>,
        irq_out: Output<'d>,
        en: Output<'d>,
        boot: OutputOpenDrain<'d>,
    ) -> Self {
        Self {
            spi,
            cs,
            irq_in,
            irq_out,
            en,
            boot,
        }
    }

    /// The SPI configuration: mode 0, MSB first, [`SPI_HZ`].
    pub fn spi_config() -> spi::Config {
        let mut c = spi::Config::default();
        c.frequency = Hertz(SPI_HZ);
        c.mode = spi::MODE_0;
        c
    }

    /// The ROM loader's UART configuration: 8N1 at [`ROM_BAUD`].
    pub fn uart_config() -> usart::Config {
        let mut c = usart::Config::default();
        c.baudrate = ROM_BAUD;
        c
    }

    /// One frame each way: `IRQ out` low, CS low, both buffers clocked at once, CS high, `IRQ out` high. (Runs on
    /// the one thread-mode executor, so the future need not be `Send`.)
    ///
    /// `Ok(true)`: the brain's line was still low when the last bit was clocked. The brain lets go of it when it sees
    /// the select fall, so that is an old request (it was away from its link: a slice of a stroke, a flash write) and
    /// not a new one: its slave is not armed again until the line has been high.
    #[allow(clippy::future_not_send)]
    pub async fn transfer(&mut self, tx: &[u8], rx: &mut [u8]) -> Result<bool, spi::Error> {
        self.irq_out.set_low();
        self.cs.set_low();
        let r = self.spi.transfer(rx, tx).await;
        let stale = self.irq_in.is_low();
        self.cs.set_high();
        self.irq_out.set_high();
        r.map(|()| stale)
    }

    /// Ask the brain for a transfer (`steno_protocol::link::caps::READY_LINE`): `IRQ out` low with CS still high.
    /// The brain pulls its line once its slave is armed ([`Self::wait_irq`]); [`Self::transfer`] follows and lets
    /// the line go at its end, also when the grant never came.
    pub fn request(&mut self) {
        self.irq_out.set_low();
    }

    /// Whether the brain asks for a transfer now (its IRQ line low).
    pub fn wants(&self) -> bool {
        self.irq_in.is_low()
    }

    /// Wait for the brain's IRQ line to go low.
    #[allow(clippy::future_not_send)]
    pub async fn wait_irq(&mut self) {
        self.irq_in.wait_for_low().await;
    }

    /// Wait for the brain to let go of its IRQ line (high).
    #[allow(clippy::future_not_send)]
    pub async fn wait_released(&mut self) {
        self.irq_in.wait_for_high().await;
    }

    /// Hold the brain in reset (`EN` low).
    pub fn hold_reset(&mut self) {
        self.en.set_low();
    }

    /// Release reset with the boot strap set: `rom` true starts the brain's ROM loader (GPIO0 low), false the
    /// application (GPIO0 released to R402). The caller holds reset at least 50 us before ([`Self::hold_reset`],
    /// ESP32-S3 tRST) and keeps the strap 3 ms after (tH) before [`Self::release_strap`].
    pub fn run(&mut self, rom: bool) {
        if rom {
            self.boot.set_low();
        } else {
            self.boot.set_high();
        }
        self.en.set_high();
    }

    /// Let go of the strap once the brain has sampled it (a few ms after [`Self::run`]).
    pub fn release_strap(&mut self) {
        self.boot.set_high();
    }
}

/// The GPIO outputs in their reset state: CS and IRQ out high (idle), EN low (brain in reset), GPIO0 released
/// (open-drain, R402 pulls it up: the F723 never drives the brain's strap high).
pub fn outputs<'d>(
    cs: embassy_stm32::Peri<'d, impl embassy_stm32::gpio::Pin>,
    irq_out: embassy_stm32::Peri<'d, impl embassy_stm32::gpio::Pin>,
    en: embassy_stm32::Peri<'d, impl embassy_stm32::gpio::Pin>,
    boot: embassy_stm32::Peri<'d, impl embassy_stm32::gpio::Pin>,
) -> (Output<'d>, Output<'d>, Output<'d>, OutputOpenDrain<'d>) {
    (
        Output::new(cs, Level::High, Speed::VeryHigh),
        Output::new(irq_out, Level::High, Speed::Low),
        Output::new(en, Level::Low, Speed::Low),
        OutputOpenDrain::new(boot, Level::High, Speed::Low),
    )
}

/// The ROM loader's UART, for recovery: the host streams SLIP frames (made by its own tool) through the vendor
/// interface, the app writes them here and reads the answers back.
pub type RomUart<'d> = Uart<'d, Async>;
