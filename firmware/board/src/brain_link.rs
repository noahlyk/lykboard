//! The F723's wires to the ESP32-S3 brain (rev B, ARCHITECTURE.md 5): SPI master with DMA, the two IRQ lines, the
//! brain's `EN` and `GPIO0` (boot strap), and a UART to its ROM loader for recovery.
//!
//! The protocol and its state are in `steno-protocol` and `steno-hands`; this is only the hardware. Not run on
//! hardware: the pins are not routed yet.

use embassy_stm32::exti::ExtiInput;
use embassy_stm32::gpio::{Level, Output, Speed};
use embassy_stm32::mode::Async;
use embassy_stm32::spi::{self, Spi, mode::Master};
use embassy_stm32::time::Hertz;
use embassy_stm32::usart::{self, Uart};

/// PIN MAP: must match pcb/brain-pins.md (written on branch `revb-pcb`; not seen yet, reconcile there).
///
/// Chosen from the pins rev A leaves free (`pcb/README.md` 5): not the ADC inputs (PA0-3, PA6-7, PB0-1, PC4-5), the
/// mux selects and strobe (PE7-10), USB HS (PB14/15), SWD (PA13/14), the ROM-loader pads (PA9/10 USART1, PA11/12
/// FS). SPI3 and USART3 use DMA1 only (the scan uses DMA2). Signals per STM32F723VE in stm32-metapac 21.0.0, which
/// has no PD8-PD10 for this part (USART3 is on PB10/PB11 there).
///
/// | Signal | Pin | Use |
/// |---|---|---|
/// | SPI3_SCK | PC10 (AF6) | SPI clock, F723 master |
/// | SPI3_MISO | PC11 (AF6) | brain to F723 |
/// | SPI3_MOSI | PC12 (AF6) | F723 to brain |
/// | CS | PA15 (GPIO out) | chip select, low during a frame |
/// | IRQ in | PD12 (EXTI12) | brain asks for a transfer, active low |
/// | IRQ out | PD13 (GPIO out) | F723 has a frame coming, active low |
/// | EN | PD14 (GPIO out) | brain enable / reset, high = run |
/// | GPIO0 | PD15 (GPIO out) | brain boot strap, low at reset = ROM loader |
/// | USART3_TX | PB10 (AF7) | to the brain's U0RXD (ROM loader) |
/// | USART3_RX | PB11 (AF7) | from the brain's U0TXD |
/// | DMA | DMA1 CH5 / CH0 (SPI3 TX / RX), CH3 / CH1 (USART3 TX / RX) | |
#[macro_export]
macro_rules! brain_link_pins {
    ($p:ident) => {
        (
            $p.SPI3,
            $p.PC10,
            $p.PC12,
            $p.PC11,
            $p.DMA1_CH5,
            $p.DMA1_CH0,
            $p.PA15,
            $p.PD12,
            $p.EXTI12,
            $p.PD13,
            $p.PD14,
            $p.PD15,
            $p.USART3,
            $p.PB11,
            $p.PB10,
            $p.DMA1_CH3,
            $p.DMA1_CH1,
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
    boot: Output<'d>,
}

impl<'d> BrainLink<'d> {
    /// The link, the brain held in reset with its strap set for a normal boot; call [`Self::run`] to start it.
    pub const fn new(
        spi: Spi<'d, Async, Master>,
        cs: Output<'d>,
        irq_in: ExtiInput<'d, Async>,
        irq_out: Output<'d>,
        en: Output<'d>,
        boot: Output<'d>,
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
    #[allow(clippy::future_not_send)]
    pub async fn transfer(&mut self, tx: &[u8], rx: &mut [u8]) -> Result<(), spi::Error> {
        self.irq_out.set_low();
        self.cs.set_low();
        let r = self.spi.transfer(rx, tx).await;
        self.cs.set_high();
        self.irq_out.set_high();
        r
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

    /// Hold the brain in reset (`EN` low).
    pub fn hold_reset(&mut self) {
        self.en.set_low();
    }

    /// Release reset with the boot strap set: `rom` true starts the brain's ROM loader (GPIO0 low), false the
    /// application. The caller holds reset at least 1 ms before ([`Self::hold_reset`]).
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

/// The GPIO outputs in their reset state: CS and IRQ out high (idle), EN low (brain in reset), GPIO0 high.
pub fn outputs<'d>(
    cs: embassy_stm32::Peri<'d, impl embassy_stm32::gpio::Pin>,
    irq_out: embassy_stm32::Peri<'d, impl embassy_stm32::gpio::Pin>,
    en: embassy_stm32::Peri<'d, impl embassy_stm32::gpio::Pin>,
    boot: embassy_stm32::Peri<'d, impl embassy_stm32::gpio::Pin>,
) -> (Output<'d>, Output<'d>, Output<'d>, Output<'d>) {
    (
        Output::new(cs, Level::High, Speed::VeryHigh),
        Output::new(irq_out, Level::High, Speed::Low),
        Output::new(en, Level::Low, Speed::Low),
        Output::new(boot, Level::High, Speed::Low),
    )
}

/// The ROM loader's UART, for recovery: the host streams SLIP frames (made by its own tool) through the vendor
/// interface, the app writes them here and reads the answers back.
pub type RomUart<'d> = Uart<'d, Async>;
