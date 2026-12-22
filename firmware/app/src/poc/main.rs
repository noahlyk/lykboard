//! One-key proof of concept (`docs/poc-one-key.md`): a TEMPORARY app image that proves sensor -> mux -> ADC -> LED ->
//! level shifter on key R1C1 and LED1, with no calibration, no host tools and no keyboard function.
//!
//! - Scans with the app's own scanner (`../scan.rs`, included below, unchanged) every 125 us and averages 8 scans into
//!   one sample per millisecond for R1C1.
//! - `steno_poc::Poc` (host-tested) turns the sample into an LED colour: blue blink at rest, red -> green with depth.
//! - The colour goes to LED1 as the first pixel of a one-LED frame, through the app's own SPI + DMA path
//!   (`lykboard_board::leds`) and the `steno_leds` encoder. LED_EN (PB8) is high only once the baseline is done and
//!   goes low on a fault (LED_FAULT, PE13, active low).
//! - The raw value is printed once per 100 ms on USART1 (PA9 = TP16 TX, 115200 8N1): `<raw> <deviation> <phase>`.
//! - USB carries only the DFU runtime interface (1209:0001), so `dfu-util -e` and `cargo fw-poc-flash` get back to the
//!   bootloader. The bootloader (R1C1 held at power-up, three crashes, no valid app) is untouched.
//!
//! Built only with `--features poc` (`cargo fw-poc-build`); the normal app does not contain any of this.
//! Nothing here has run on hardware.

#![no_std]
#![no_main]
// Same pedantic opt-outs as the app, plus: `scan.rs` is the app's file and has functions this image does not call.
#![allow(
    dead_code,
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::items_after_statements,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self,
    // embassy tasks run on the single-core thread-mode executor; their futures never cross threads
    clippy::future_not_send
)]

#[path = "../scan.rs"]
mod scan;

/// The counters `scan.rs` reports to (the app's `diag` module is not part of this image).
mod diag {
    use core::sync::atomic::AtomicU32;
    pub static DMA_RESTARTS: AtomicU32 = AtomicU32::new(0);
}

use core::ptr::addr_of_mut;

use embassy_executor::Spawner;
use embassy_stm32::bind_interrupts;
use embassy_stm32::gpio::{Input, Pull};
use embassy_stm32::spi::Spi;
use embassy_stm32::usart::{Config as UartConfig, UartTx};
use embassy_time::{Duration, Instant, Ticker};
use embassy_usb::class::dfu::app_mode::{self, DfuState};
use embassy_usb::class::dfu::consts::DfuAttributes;
use embassy_usb::{Builder, UsbDevice};
use lykboard_board::boot_request::reboot_into_bootloader;
use lykboard_board::leds::Leds;
use lykboard_board::usb::{Driver, InterruptHandler};
use lykboard_board::watchdog;
use static_cell::StaticCell;
use steno_common::crash::HEALTHY_MS;
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::usb_ids;
use steno_leds::color::Frame;
use steno_leds::encode::{FRAME_BYTES, encode_range, frame_len};
use steno_poc::{LINE_MAX, Poc, SupplyGuard, Tuning, format_line};

bind_interrupts!(struct Irqs {
    OTG_HS => InterruptHandler;
});

// The LED chain's SPI1 TX DMA (DMA2 stream 5), as in the app.
bind_interrupts!(struct LedIrqs {
    DMA2_STREAM5 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH5>;
});

const VERSION: &str = env!("STENO_FW_VERSION");

/// The key and its place in the scan (from the generated key table; the build fails if there is no R1C1).
const KEY: usize = match key_index("R1C1") {
    Some(k) => k,
    None => panic!("no R1C1"),
};
/// One sample is the mean of this many scans (125 us apart): 8 scans = 1 ms.
const SCANS_PER_SAMPLE: u32 = 8;
/// Time the LED supply gets after LED_EN goes high before the first frame (TPS2553 soft start, U501's supply).
const SUPPLY_SETTLE_MS: u32 = 20;
/// The LED is sent again at least this often even when the colour has not changed (cheap insurance against a glitch).
const REFRESH_MS: u32 = 100;
/// UART line period.
const PRINT_MS: u32 = 100;

/// A frame buffer the SPI DMA reaches (SRAM1, section `.dma`), not the CPU-only DTCM (as in the app's LED task).
#[unsafe(link_section = ".dma")]
static mut FRAME_BUF: core::mem::MaybeUninit<[u8; FRAME_BYTES]> = core::mem::MaybeUninit::uninit();

/// A panic or a fault: count it and reset (three in a row leave the board in the bootloader).
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    watchdog::crash_reset()
}

#[cortex_m_rt::exception]
unsafe fn HardFault(_: &cortex_m_rt::ExceptionFrame) -> ! {
    watchdog::crash_reset()
}

fn now_ms() -> u32 {
    Instant::now().as_millis() as u32
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let p = embassy_stm32::init(lykboard_board::clocks::config());
    // From here on a hang resets the board (and three in a row leave it in the bootloader). The loop below feeds it.
    watchdog::start(p.IWDG);
    lykboard_board::pins::park_unused();
    // LED_EN low as an output at once; the supply comes on only after the baseline.
    let (led_spi, led_data, led_dma, led_en_pin) = lykboard_board::led_pins!(p);
    let led_en = lykboard_board::leds::enable_pin(led_en_pin);
    // LED_FAULT (U500 pin 4, open drain, low = fault) has no pull-up on the board: the pin's own.
    let fault = Input::new(p.PE13, Pull::Up);

    let mut cp = cortex_m::Peripherals::take().expect("core peripherals");
    cp.SCB.enable_icache();

    let mut scanner = scan::Scanner::new(p.ADC1, p.ADC2, p.ADC3, p.DMA2);

    // USB: only the DFU runtime interface, so the board can be sent back to the bootloader from the host.
    start_usb(spawner, p.USB_OTG_HS);

    // UART test pads: TX only, 115200 8N1, blocking (a line is about 1 ms).
    let mut uart = UartTx::new_blocking(p.USART1, p.PA9, UartConfig::default()).ok();

    let spi = Spi::new_txonly_nosck(
        led_spi,
        led_data,
        led_dma,
        LedIrqs,
        lykboard_board::leds::spi_config(),
    );
    let mut leds = Leds::new(spi, led_en);
    // SAFETY: the only reference to FRAME_BUF, taken once; the loader does not initialise `.dma`, so it is zeroed
    // here before the reference exists. Zero bytes are a valid (all low) stream, and the reset tail stays zero.
    let buf: &'static mut [u8; FRAME_BYTES] = unsafe {
        let p = addr_of_mut!(FRAME_BUF);
        p.write(core::mem::MaybeUninit::new([0; FRAME_BYTES]));
        (*p).assume_init_mut()
    };

    let tuning = Tuning::POC;
    let mut poc = Poc::new(tuning);
    let mut guard = SupplyGuard::new(&tuning);
    let mut keys = [0u16; NUM_KEYS];
    let (mut acc, mut scans) = (0u32, 0u32);
    let mut healthy = false;
    let mut powered_at: Option<u32> = None;
    let mut last = steno_leds::color::Rgb::BLACK;
    let mut sent_at = 0u32;
    let mut printed_at = 0u32;
    let mut tick = Ticker::every(Duration::from_micros(125));
    loop {
        tick.next().await;
        watchdog::pet();
        if scanner.scan_keys(&mut keys).is_err() {
            scanner.recover();
            continue;
        }
        acc += u32::from(keys[KEY]);
        scans += 1;
        if scans < SCANS_PER_SAMPLE {
            continue;
        }
        let raw = (acc / scans) as u16;
        (acc, scans) = (0, 0);
        let now = now_ms();
        if !healthy && now >= HEALTHY_MS {
            healthy = true;
            watchdog::healthy();
        }

        let colour = poc.update(raw, now);

        // The supply: on once there is something to show, off on a sustained LED_FAULT.
        let on = guard.update(poc.phase().lit(), fault.is_low(), now);
        if on != leds.is_powered() {
            leds.power(on);
            powered_at = on.then_some(now);
            last = steno_leds::color::Rgb::BLACK;
            sent_at = now.wrapping_sub(REFRESH_MS);
        }
        // LED1 gets the colour as the first (only) pixel of the frame; every later LED of the chain is not fitted.
        if let Some(at) = powered_at
            && now.wrapping_sub(at) >= SUPPLY_SETTLE_MS
            && (colour != last || now.wrapping_sub(sent_at) >= REFRESH_MS)
        {
            let mut frame = Frame::BLACK;
            frame.0[0] = colour;
            encode_range(&frame, buf, 0, 1);
            let _ = leds.send(&buf[..frame_len(1)]).await;
            last = colour;
            sent_at = now;
        }

        if now.wrapping_sub(printed_at) >= PRINT_MS {
            printed_at = now;
            if let Some(tx) = uart.as_mut() {
                let mut line = [0u8; LINE_MAX];
                let letter = if guard.tripped() {
                    b'F'
                } else {
                    poc.phase().letter()
                };
                let n = format_line(raw, poc.deviation(), letter, &mut line);
                let _ = tx.blocking_write(&line[..n]);
            }
        }
    }
}

/// The USB device with only the DFU runtime interface (`dfu-util -e` reboots into the bootloader).
fn start_usb(
    spawner: Spawner,
    otg: embassy_stm32::Peri<'static, embassy_stm32::peripherals::USB_OTG_HS>,
) {
    static EP_OUT_BUF: StaticCell<[u8; 64]> = StaticCell::new();
    let driver = Driver::new(otg, Irqs, EP_OUT_BUF.init([0; 64]));

    let mut config = embassy_usb::Config::new(usb_ids::VID, usb_ids::PID_APP);
    config.manufacturer = Some(usb_ids::MANUFACTURER);
    config.product = Some("lykboard PoC one key");
    config.serial_number = Some(VERSION);
    config.max_power = 500;
    config.device_class = 0;
    config.device_sub_class = 0;
    config.device_protocol = 0;
    config.composite_with_iads = false;

    static CONFIG_DESC: StaticCell<[u8; 128]> = StaticCell::new();
    static BOS_DESC: StaticCell<[u8; 64]> = StaticCell::new();
    static MSOS_DESC: StaticCell<[u8; 0]> = StaticCell::new();
    static CONTROL_BUF: StaticCell<[u8; 128]> = StaticCell::new();
    let mut builder = Builder::new(
        driver,
        config,
        CONFIG_DESC.init([0; 128]),
        BOS_DESC.init([0; 64]),
        MSOS_DESC.init([]),
        CONTROL_BUF.init([0; 128]),
    );

    static DFU_STATE: StaticCell<DfuState<DetachToBootloader>> = StaticCell::new();
    app_mode::usb_dfu(
        &mut builder,
        DFU_STATE.init(DfuState::new(
            DetachToBootloader,
            DfuAttributes::CAN_DOWNLOAD | DfuAttributes::WILL_DETACH,
            Duration::from_millis(1000),
        )),
        |_| {},
    );
    spawner.spawn(usb_task(builder.build()).unwrap());
}

/// DFU runtime: on DETACH, reboot into the bootloader (the same as the app).
struct DetachToBootloader;

impl app_mode::Handler for DetachToBootloader {
    fn enter_dfu(&mut self) {
        // the LED supply drops with the reset (LED_EN's pull-down); switch it off first anyway
        lykboard_board::leds::force_off();
        reboot_into_bootloader();
    }
}

#[embassy_executor::task]
async fn usb_task(mut usb: UsbDevice<'static, Driver<'static>>) -> ! {
    usb.run().await
}
