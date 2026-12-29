//! The LED chain's wires: SPI1 MOSI (data, through the level shifter) and LED_EN (the 5 V load switch).
//!
//! Logic and timing are in `steno-leds`; this is only the hardware. On the first board the in-spec 4-bit encoding,
//! the frame's low lead, the data pin's pull-down ([`hold_data_low`]) and one transfer per frame drive all 76 LEDs
//! (one-key image, 2026-12-27); the old 5-bit encoding (T1H 889 ns) left LED1 dark (2026-12-22). Both images send
//! frames through [`Leds`].
//!
//! PIN MAP (to change a pin, change the constants here, the [`led_pins!`] macro and `docs/leds.md` together):
//!
//! | Signal | Pin | Use |
//! |---|---|---|
//! | `LED_DATA` | PB5 (SPI1_MOSI, AF5, LQFP-100 pin 91) | the chain's DIN through the 3.3 V to 5 V level shifter |
//! | `LED_EN` | PB8 (GPIO out, push-pull, pin 95) | high = the load switch passes VBUS to the LEDs; the switch's pull-down keeps them off at reset and in USB suspend |
//! | DMA | DMA2 stream 5, request channel 3 (SPI1_TX) | the ADCs use DMA2 streams 0 / 2 / 4 and are not touched |
//!
//! The DMA runs the whole frame without the CPU: no task, interrupt or flash stall can put a gap inside it (the SPI
//! only pauses if the DMA does not feed it; four bytes of FIFO are 9.5 us of slack against DMA2's arbitration with the
//! ADC streams, a few bus cycles a request). [`DmaDone`] stamps the end of each transfer in the interrupt so the time
//! on the wire is measured apart from the LED task's wake-up after it.
//!
//! PB8 was the old LED gate pin of the sensor-only board (`pcb/HISTORY.md`: "PB8 free"). SPI1 is on APB2 (108 MHz).
//! No SCK pin is used. The bit clock is chosen by `steno_leds::encode::pick_divisor` from the APB2 clock in
//! `steno_common::clocks`, never typed in by hand; the asserts below make the build fail if the SPI driver would pick
//! another divisor.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use embassy_stm32::gpio::{Level, Output, Speed};
use embassy_stm32::mode::Async;
use embassy_stm32::pac;
use embassy_stm32::spi::{self, Spi, mode::Master};
use embassy_stm32::time::Hertz;
use steno_common::clocks::PCLK2_HZ;
use steno_leds::encode::{self, LEAD_BYTES, RESET_BYTES, pick_divisor};

/// Data pin: port letter, pin.
#[cfg(not(feature = "led-pe6"))]
pub const LED_DATA: (u8, u8) = (b'B', 5);
/// Data pin with `led-pe6`: SPI4 MOSI on PE6 (LQFP-100 pin 5).
///
/// An alternative LED data pin, added while the first board's dark LED was blamed on PB5. That was wrong: PB5 works
/// (driven high and low, PE10 on the same line followed it), the fault was a damaged level shifter U501. Kept as an
/// option for a board whose PB5 really is lost; needs a wire from PE6 to R503 pad 1.
#[cfg(feature = "led-pe6")]
pub const LED_DATA: (u8, u8) = (b'E', 6);
/// Load-switch enable: port letter, pin.
pub const LED_EN: (u8, u8) = (b'B', 8);

/// `(SPI1, data pin, TX DMA stream, LED_EN pin)` from the peripherals. The one place that names them.
#[cfg(not(feature = "led-pe6"))]
#[macro_export]
macro_rules! led_pins {
    ($p:ident) => {
        ($p.SPI1, $p.PB5, $p.DMA2_CH5, $p.PB8)
    };
}
/// `led-pe6`: SPI4 (APB2 like SPI1, so the same divisor and timing), PE6, DMA2 stream 1 channel 4 (the ADCs use
/// streams 0 / 2 / 4).
#[cfg(feature = "led-pe6")]
#[macro_export]
macro_rules! led_pins {
    ($p:ident) => {
        ($p.SPI4, $p.PE6, $p.DMA2_CH1, $p.PB8)
    };
}

const DIV: u32 = match pick_divisor(PCLK2_HZ) {
    Some(d) => d,
    None => panic!("no SPI divisor puts the APB2 clock inside the SK6812 timing"),
};
/// SPI clock in hertz: APB2 / divisor.
pub const SPI_HZ: u32 = PCLK2_HZ / DIV;

/// embassy's mapping from `kernel clock / frequency` to the baud-rate field (`spi::compute_baud_rate`), as a divisor.
const fn embassy_divisor(ratio: u32) -> u32 {
    match ratio {
        1..=2 => 2,
        3..=5 => 4,
        6..=11 => 8,
        12..=23 => 16,
        24..=39 => 32,
        40..=95 => 64,
        96..=191 => 128,
        _ => 256,
    }
}
const _: () = assert!(
    embassy_divisor(PCLK2_HZ / SPI_HZ) == DIV,
    "the SPI driver would not use the divisor the LED timing needs"
);
const _: () = assert!(encode::Timing::of(PCLK2_HZ, DIV).within_spec());
// The frame's low lead and latch at the real bit time (truncated to whole nanoseconds, so a little short: safe side).
const BIT_NS: u32 = encode::Timing::of(PCLK2_HZ, DIV).bit_ns;
const _: () = assert!(
    LEAD_BYTES as u32 * 8 * BIT_NS >= 280_000,
    "the lead must be at least 280 us low"
);
const _: () = assert!(
    RESET_BYTES as u32 * 8 * BIT_NS >= 80_000,
    "the latch must be at least 80 us low"
);

/// SPI configuration: mode 0, MSB first, [`SPI_HZ`].
///
/// Pin speed `Medium` (the F7's second slew class, about 25 MHz
/// class): the 296 ns pulses need edges well under 100 ns, and `Low` (about 4-8 MHz class) may round them; `High` and
/// above would only add edge energy next to the sensors. UNVERIFIED on a scope: this is the first thing to look at.
pub fn spi_config() -> spi::Config {
    let mut c = spi::Config::default();
    c.frequency = Hertz(SPI_HZ);
    c.mode = spi::MODE_0;
    c.gpio_speed = Speed::Medium;
    c
}

/// LED_EN as a push-pull output, low. Call as early as possible after the HAL is up.
pub fn enable_pin(pin: embassy_stm32::Peri<'_, impl embassy_stm32::gpio::Pin>) -> Output<'_> {
    Output::new(pin, Level::Low, Speed::Low)
}

/// Pull-down on the data pin (PB5): holds the chain's input low whenever the SPI does not drive it.
///
/// embassy's SPI write clears SPE at the start of every transfer (and `finish_dma` at its end) and the pin floats
/// while SPE is 0; the board's R503 (100 k) alone does not hold it. The SPI constructor sets the pin's pull to none,
/// so this goes after it; [`Leds::new`] calls it (both images).
pub fn hold_data_low() {
    crate::bootkey::gpio(LED_DATA.0).pupdr().modify(|w| {
        w.set_pupdr(
            LED_DATA.1 as usize,
            embassy_stm32::pac::gpio::vals::Pupdr::PULL_DOWN,
        );
    });
}

/// The LED outputs.
pub struct Leds<'d> {
    spi: Spi<'d, Async, Master>,
    en: Output<'d>,
}

impl<'d> Leds<'d> {
    /// `spi` is SPI1 on the data pin, made with [`spi_config`]; this also puts the pull-down on the pin
    /// ([`hold_data_low`]).
    pub fn new(spi: Spi<'d, Async, Master>, en: Output<'d>) -> Self {
        hold_data_low();
        Self { spi, en }
    }

    /// Switch the LED supply on or off.
    pub fn power(&mut self, on: bool) {
        self.en.set_level(if on { Level::High } else { Level::Low });
    }

    pub fn is_powered(&self) -> bool {
        self.en.is_set_high()
    }

    /// Sends `bytes` by DMA (the buffer must be in SRAM the DMA reaches: the `.dma` section). Returns when the
    /// transfer is done. Each call is a new transfer (SPE off and on): a frame should start with
    /// `steno_leds::encode::LEAD_BYTES` of zeros in the same call (`encode::frame_len`).
    #[allow(clippy::future_not_send)]
    pub async fn send(&mut self, bytes: &[u8]) -> Result<(), spi::Error> {
        self.spi.write(bytes).await
    }
}

/// The DMA stream of the LED transfer (see [`led_pins!`]).
#[cfg(not(feature = "led-pe6"))]
const DMA_STREAM: usize = 5;
#[cfg(feature = "led-pe6")]
const DMA_STREAM: usize = 1;

/// Cycle counter (DWT, `SYSCLK`) when the DMA moved the last byte of a transfer to the SPI, and whether that happened
/// since [`dma_done_clear`]: set by [`DmaDone`].
static DMA_DONE_AT: AtomicU32 = AtomicU32::new(0);
static DMA_DONE: AtomicBool = AtomicBool::new(false);

/// Forget the last transfer's end; call right before a transfer starts.
pub fn dma_done_clear() {
    DMA_DONE.store(false, Ordering::Release);
}

/// The cycle count at the end of the transfer since [`dma_done_clear`], if [`DmaDone`] saw it (an image that does not
/// bind it gets `None`).
pub fn dma_done_at() -> Option<u32> {
    DMA_DONE
        .load(Ordering::Acquire)
        .then(|| DMA_DONE_AT.load(Ordering::Relaxed))
}

/// Stamps the end of an LED transfer (the cycle counter, at the DMA's transfer-complete interrupt).
///
/// Bind it before embassy's DMA handler on the same interrupt, which clears the flag:
/// `DMA2_STREAM5 => lykboard_board::leds::DmaDone, embassy_stm32::dma::InterruptHandler<DMA2_CH5>`.
///
/// The last byte is then in the SPI's FIFO: about five bytes (12 us, the latch's zeros) are still to go out, and the
/// interrupt may wait for another one of the same priority (a few us). Both are small against the 50 us that counts
/// a transfer as slow.
pub struct DmaDone;

impl DmaDone {
    fn stamp() {
        let at = cortex_m::peripheral::DWT::cycle_count();
        if embassy_stm32::pac::DMA2
            .isr(DMA_STREAM / 4)
            .read()
            .tcif(DMA_STREAM % 4)
        {
            DMA_DONE_AT.store(at, Ordering::Relaxed);
            DMA_DONE.store(true, Ordering::Release);
        }
    }
}

#[cfg(not(feature = "led-pe6"))]
impl embassy_stm32::interrupt::typelevel::Handler<embassy_stm32::interrupt::typelevel::DMA2_STREAM5>
    for DmaDone
{
    unsafe fn on_interrupt() {
        Self::stamp();
    }
}

#[cfg(feature = "led-pe6")]
impl embassy_stm32::interrupt::typelevel::Handler<embassy_stm32::interrupt::typelevel::DMA2_STREAM1>
    for DmaDone
{
    unsafe fn on_interrupt() {
        Self::stamp();
    }
}

/// The LED estimate of the frame on the wire, for the brown-out guard's record.
///
/// `steno_common::diag::StopReason::led_detail` (0 = supply off, else mA / 2), kept by the LED task; the brown-out
/// guard (`crate::pvd`) records it with its stop reason.
pub static ON_WIRE: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

/// LED_EN low, right now, without the HAL: for a panic or a fault (`watchdog::crash_reset`), where the pin may be
/// any mode. The load switch's pull-down and the reset state do the same a moment later.
pub fn force_off() {
    let port = crate::bootkey::gpio(LED_EN.0);
    let pin = LED_EN.1 as usize;
    port.bsrr().write(|w| w.set_br(pin, true));
    port.moder()
        .modify(|w| w.set_moder(pin, embassy_stm32::pac::gpio::vals::Moder::OUTPUT));
}

/// The core clock now, from the PLL factors and the AHB divider (the cell and USB boots differ).
pub fn hclk_hz() -> u32 {
    let pll = pac::RCC.pllcfgr().read().0;
    let (m, n, p) = (pll & 0x3F, (pll >> 6) & 0x1FF, 2 * (((pll >> 16) & 3) + 1));
    let hpre = (pac::RCC.cfgr().read().0 >> 4) & 0xF;
    let ahb = match hpre {
        0..=7 => 1,
        8..=11 => 2 << (hpre - 8),
        h => 64 << (h - 12),
    };
    steno_common::keytable::HSE_HZ / m.max(1) * n / p / ahb
}

/// The LED supply without the HAL's SPI driver, for [`send_pixel`]. On: the data pin is an output held low first;
/// the supply then needs its settle time before the first frame. Off: data low, supply off.
#[cfg(not(feature = "led-stb"))]
pub fn pixel_supply(on: bool) {
    let port = crate::bootkey::gpio(LED_DATA.0);
    let pin = LED_DATA.1 as usize;
    port.bsrr().write(|w| w.set_br(pin, true));
    if on {
        pac::RCC
            .ahb1enr()
            .modify(|w| w.0 |= 1 << (LED_DATA.0 - b'A') | 1 << (LED_EN.0 - b'A'));
        cortex_m::asm::dsb();
        port.moder()
            .modify(|w| w.set_moder(pin, pac::gpio::vals::Moder::OUTPUT));
        port.ospeedr()
            .modify(|w| w.set_ospeedr(pin, pac::gpio::vals::Ospeedr::VERY_HIGH_SPEED));
        let en = crate::bootkey::gpio(LED_EN.0);
        let en_pin = LED_EN.1 as usize;
        en.bsrr().write(|w| w.set_bs(en_pin, true));
        en.moder()
            .modify(|w| w.set_moder(en_pin, pac::gpio::vals::Moder::OUTPUT));
    } else {
        force_off();
    }
}

/// One pixel (G, R, B, MSB first) on the LED data pin, bit-banged.
///
/// Against the cycle counter, interrupts masked for its 30 us: for images and moments without the SPI and DMA path (the bootloader, the charge light). SK6812 timing:
/// 0.3 / 0.6 us high for 0 / 1 in a 1.25 us bit, then over 80 us low to latch. Only LED1 gets a colour; the others
/// keep the dark they powered up with. Call [`pixel_supply`] first.
#[cfg(not(feature = "led-stb"))]
pub fn send_pixel(g: u8, r: u8, b: u8) {
    // SAFETY: the debug block's trace enable and the DWT cycle counter; nothing else uses them here.
    let cyc = unsafe {
        let mut cp = cortex_m::Peripherals::steal();
        cp.DCB.enable_trace();
        cortex_m::peripheral::DWT::unlock();
        cp.DWT.enable_cycle_counter();
        &(*cortex_m::peripheral::DWT::PTR).cyccnt
    };
    let per_us = hclk_hz() / 1_000_000;
    let (t0h, t1h, bit) = (per_us * 3 / 10, per_us * 6 / 10, per_us * 5 / 4);
    let port = crate::bootkey::gpio(LED_DATA.0);
    let pin = LED_DATA.1 as usize;
    critical_section::with(|_| {
        let mut start = cyc.read().wrapping_sub(bit);
        for byte in [g, r, b] {
            for k in (0..8).rev() {
                let high = if byte >> k & 1 == 1 { t1h } else { t0h };
                while cyc.read().wrapping_sub(start) < bit {}
                start = cyc.read();
                port.bsrr().write(|w| w.set_bs(pin, true));
                while cyc.read().wrapping_sub(start) < high {}
                port.bsrr().write(|w| w.set_br(pin, true));
            }
        }
    });
    let latch = cyc.read();
    while cyc.read().wrapping_sub(latch) < per_us * 100 {}
}

/// `led-stb` boards take the LED data from TIM1 on the STB pad: no bit-banged pixel there.
#[cfg(feature = "led-stb")]
pub const fn pixel_supply(_: bool) {}
#[cfg(feature = "led-stb")]
pub const fn send_pixel(_: u8, _: u8, _: u8) {}
