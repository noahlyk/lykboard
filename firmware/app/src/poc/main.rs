//! One-key proof of concept (`docs/poc-one-key.md`): a TEMPORARY app image that proves sensor -> mux -> ADC -> LED ->
//! level shifter on key R1C1 and LED1, with no calibration and no host tools, and, for bench testing while keys and
//! LEDs are being fitted, types every fitted key's name and a space when it is pressed (`R1C1 `, `R6C13 `, `T1 `) and
//! drives the whole LED chain.
//!
//! - Scans with the app's own scanner (`../scan.rs`, included below, unchanged) every 125 us and averages 8 scans into
//!   one sample per millisecond for every key.
//! - `steno_poc::KeyDetect` (host-tested), one per key: the rest at start (mean of 64 samples after 50), fitted if it
//!   rests at 1300 counts or more (later too, once it rests there), pressed 500 counts below rest, released within 250
//!   of rest, each for 2 samples in a row (bench guesses). `steno_poc::KeyBench` drops ghost presses: an empty socket
//!   floats and copies the conversion before it on its mux and its ADC, so it "presses" with a pressed neighbour; a
//!   press no deeper than a predecessor's drop (+80) is not typed, and a key types at most once per 60 ms. A press
//!   puts the key's name and a space on a 64-character queue (dropped if it does not fit whole); the keyboard task
//!   types them in order, one press report and one release report per character (Shift for the capitals).
//! - `steno_poc::Poc` (host-tested) takes R1C1's rest reading at start, learns the bottom from the deepest reading
//!   seen (either direction) and turns the sample into a depth for LED1 (its key state, down at 96 % of the learned
//!   travel and up below 92 %, is only printed on the UART line; it types nothing).
//! - `steno_poc::ChainShow` (host-tested) makes the frame for all 76 LEDs in chain order, every 20 ms once the
//!   baseline is done: at rest the pastel wave (`steno_leds::fx::wave`, level 64 before gamma, about 120 mA estimated
//!   for the chain, capped at 150 mA); a key pressed to 6 % of its travel or deeper shows the depth gradient on its own
//!   LED at once (blue just past 6 % -> magenta -> red at the bottom, capped at 40 of 255); 1 s at rest (below 4 %)
//!   without a break fades it back into the wave over 0.3 s. R1C1's depth is `Poc`'s learned travel, every other
//!   key's `KeyBench::depth` (fitted keys only, floating copies get none).
//! - The frame goes out in one `DEPTH_SYMBOLS` (`IN_SPEC`) transfer through the app's own SPI + DMA path
//!   (`lykboard_board::leds`): 128 low lead bytes, 76 x 12 pixel bytes, the latch (2.6 ms on the wire; the scan loop
//!   waits for it and catches up). LED_EN (PB8) is high only once the baseline is done and goes low on a fault
//!   (LED_FAULT, PE13, active low).
//! - One line per 100 ms on USART1 (PA9 = TP16 TX, 115200 8N1): `<raw> <rest> <bottom> <depth>% <up|down> <phase>`.
//! - USB (1209:0001): a boot keyboard (interface 0, 8-byte boot report, two per typed character) and the DFU
//!   runtime interface (1), so `dfu-util -e` and `cargo fw-poc-flash` get back to the bootloader. The bootloader
//!   (R1C1 held at power-up, three crashes, no valid app) is untouched.
//!
//! - The power switch: once it has read in steadily for a second, the switch out (30 ms) shuts the board down on USB
//!   too (`lykboard_board::wireless::power_off`: USB detached, LEDs and sensors off, a dim charge
//!   light, Stop mode until the switch is back in, then a reset). A sense that flickers (no cell fitted) never arms it.
//!   Powered up with the switch out (200 ms without a break): straight to off, before USB starts.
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
#[cfg(not(feature = "led-stb"))]
use embassy_stm32::spi::Spi;
use embassy_stm32::usart::{Config as UartConfig, UartTx};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::{Duration, Instant, Ticker};
use embassy_usb::class::dfu::app_mode::{self, DfuState};
use embassy_usb::class::dfu::consts::DfuAttributes;
use embassy_usb::class::hid::{
    self, HidBootProtocol, HidProtocolMode, HidSubclass, HidWriter, ReportId, RequestHandler,
};
use embassy_usb::control::OutResponse;
use embassy_usb::{Builder, UsbDevice};
use lykboard_board::boot_request::reboot_into_bootloader;
#[cfg(not(feature = "led-stb"))]
use lykboard_board::leds::Leds;
use lykboard_board::usb::{Driver, InterruptHandler};
use lykboard_board::watchdog;
use static_cell::StaticCell;
use steno_common::crash::HEALTHY_MS;
use steno_common::hid::BOOT_REPORT_LEN;
use steno_common::keytable::{KEY_IDS, MUX_CHANNELS, NUM_KEYS, NUM_MUX, key_index};
use steno_common::ledmap::{LED_COUNT, led_of};
use steno_common::power::Switch;
use steno_common::usb_ids;
use steno_leds::NUM_LEDS;
use steno_leds::color::Frame;
use steno_leds::encode::{LEAD_BYTES, frame_len};
use steno_poc::{
    ChainShow, DEPTH_SYMBOLS, FRAME_MS, KeyBench, LINE_MAX, Line, Poc, SupplyGuard, Tuning,
    char_report, encode_frame, format_line, typed,
};

bind_interrupts!(struct Irqs {
    OTG_HS => InterruptHandler;
});

// The LED chain's SPI1 TX DMA (DMA2 stream 5), as in the app.
#[cfg(not(any(feature = "led-pe6", feature = "led-stb")))]
bind_interrupts!(struct LedIrqs {
    DMA2_STREAM5 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH5>;
});
#[cfg(all(feature = "led-pe6", not(feature = "led-stb")))]
bind_interrupts!(struct LedIrqs {
    DMA2_STREAM1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH1>;
});

const VERSION: &str = env!("STENO_FW_VERSION");

/// The key that drives LED1 and its place in the scan (from the generated key table; the build fails if there is no
/// R1C1).
const KEY: usize = match key_index("R1C1") {
    Some(k) => k,
    None => panic!("no R1C1"),
};
/// One sample is the mean of this many scans (125 us apart): 8 scans = 1 ms.
const SCANS_PER_SAMPLE: u32 = 8;
/// Time the LED supply gets after LED_EN goes high before the first frame (TPS2553 soft start, U501's supply): the
/// full firmware's wait.
const SUPPLY_SETTLE_MS: u32 = steno_leds::engine::POWER_UP_MS;
/// UART line period.
const PRINT_MS: u32 = 100;
// The minimum travel is the calibration's own pass mark (`docs/bringup.md`), not a second guess.
const _: () = assert!(Tuning::POC.min_span == steno_common::calib::MIN_SPAN);

/// Characters still to type, in press order: the main loop puts a pressed key's name and a space here (never waits:
/// a name that does not fit whole is dropped), the keyboard task types them one by one.
const TYPE_QUEUE: usize = 64;
static TYPING: Channel<CriticalSectionRawMutex, u8, TYPE_QUEUE> = Channel::new();

/// What goes on the wire, the full firmware's frame layout (`steno_leds::encode::frame_len`): [`LEAD_BYTES`] of low
/// (303 us, in the same DMA transfer: embassy's SPI write turns SPE off and on at the start of each transfer and the
/// data pin is undriven then, held low by its pull-down; any stray bit there is thrown away by the reset before the
/// data), the chain's `LED_COUNT` pixels in `DEPTH_SYMBOLS` and the reset tail. In SRAM1 (section `.dma`), which the
/// SPI DMA reaches, not the CPU-only DTCM.
const TX_BYTES: usize = frame_len(LED_COUNT);
const _: () = assert!(
    TX_BYTES
        == LEAD_BYTES + LED_COUNT * DEPTH_SYMBOLS.pixel_bytes() + steno_leds::encode::RESET_BYTES
);
#[unsafe(link_section = ".dma")]
static mut TX_BUF: core::mem::MaybeUninit<[u8; TX_BYTES]> = core::mem::MaybeUninit::uninit();

/// A panic or a fault: count it and reset (three in a row leave the board in the bootloader).
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    watchdog::crash_reset(steno_common::diag::StopReason::PANIC)
}

#[cortex_m_rt::exception]
unsafe fn HardFault(_: &cortex_m_rt::ExceptionFrame) -> ! {
    watchdog::crash_reset(steno_common::diag::StopReason::FAULT)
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
    // The power switch's sense (PC13); park_unused made it analog.
    lykboard_board::wireless::input(
        radio_link::pins::f723::SWITCH_SENSE,
        embassy_stm32::pac::gpio::vals::Pupdr::FLOATING,
    );
    // Plugged in with the switch out: off (charge light) at once, before USB starts, so the host never sees it.
    if lykboard_board::wireless::switched_off_at_boot(steno_common::clocks::SYSCLK_HZ) {
        lykboard_board::wireless::power_off();
    }
    lykboard_board::wireless::input(
        radio_link::pins::f723::CHARGING_N,
        embassy_stm32::pac::gpio::vals::Pupdr::PULL_UP,
    );
    lykboard_board::wireless::input(
        radio_link::pins::f723::USB_POWER_N,
        embassy_stm32::pac::gpio::vals::Pupdr::PULL_UP,
    );
    // LED_EN low as an output at once; the supply comes on only after the baseline.
    #[cfg(not(feature = "led-stb"))]
    let (led_spi, led_data, led_dma, led_en_pin) = lykboard_board::led_pins!(p);
    #[cfg(feature = "led-stb")]
    let (_, _, _, led_en_pin) = lykboard_board::led_pins!(p);
    let led_en = lykboard_board::leds::enable_pin(led_en_pin);
    // LED_FAULT (U500 pin 4, open drain, low = fault) has no pull-up on the board: the pin's own.
    let fault = Input::new(p.PE13, Pull::Up);

    let mut cp = cortex_m::Peripherals::take().expect("core peripherals");
    cp.SCB.enable_icache();

    let mut scanner = scan::Scanner::new(p.ADC1, p.ADC2, p.ADC3, p.DMA2);
    // The cell voltage (VBAT_SENSE, PA5) for DIAG_SWITCH_REQUEST: injected conversions on ADC1 between scans.
    lykboard_board::wireless::battery_sense_init();
    let mut analog = lykboard_board::wireless::Analog::new();
    let mut cell = steno_common::power::CellWatch::new();
    let mut analog_at = 0u32;
    let mut cell_at = 0u32;
    let mut cell_wait = 0u32;
    let mut chg_low = false;

    // USB: the keyboard, and the DFU runtime interface so the board can be sent back to the bootloader from the host.
    start_usb(spawner, p.USB_OTG_HS);

    // UART test pads: TX only, 115200 8N1, blocking (a line is about 1 ms).
    let mut uart = UartTx::new_blocking(p.USART1, p.PA9, UartConfig::default()).ok();

    #[cfg(not(feature = "led-stb"))]
    let spi = Spi::new_txonly_nosck(
        led_spi,
        led_data,
        led_dma,
        LedIrqs,
        lykboard_board::leds::spi_config(),
    );
    // `Leds::new` holds the data pin low whenever the SPI does not drive it (a pull-down: SPE off, before the first
    // frame and for a moment at the start of every transfer), as in the full firmware.
    #[cfg(not(feature = "led-stb"))]
    let mut leds = Leds::new(spi, led_en);
    // led-stb: the LED data comes from TIM1 on the STB pad (PE10), wired to R503 pad 1. After the scanner, which sets
    // PE10 up as its strobe output.
    #[cfg(feature = "led-stb")]
    let mut leds = lykboard_board::leds_tim::TimLeds::new(led_en);
    // SAFETY: the only reference to TX_BUF, taken once; the loader does not initialise `.dma`, so it is zeroed here
    // before the reference exists. Only the pixel bytes are ever written: the lead and the reset tail stay low.
    let tx: &'static mut [u8; TX_BYTES] = unsafe {
        let p = addr_of_mut!(TX_BUF);
        p.write(core::mem::MaybeUninit::new([0; TX_BYTES]));
        (*p).assume_init_mut()
    };

    let tuning = Tuning::POC;
    let mut poc = Poc::new(tuning);
    let mut guard = SupplyGuard::new(&tuning);
    let mut keys = [0u16; NUM_KEYS];
    let mut grid = [[0u16; MUX_CHANNELS]; NUM_MUX];
    let mut grid_ticks = 0u32;
    let (mut frozen, mut freeze_ticks) = (0xFFu8, 0u32);
    // Per key: the sum of this millisecond's scans, and its press detection.
    let mut acc = [0u32; NUM_KEYS];
    let mut scans = 0u32;
    let mut bench = KeyBench::new();
    let mut samples = [0u16; NUM_KEYS];
    let mut healthy = false;
    let mut powered_at: Option<u32> = None;
    let mut chain = ChainShow::new(&tuning);
    let mut frame = Frame::BLACK;
    let mut led_depth = [0u16; NUM_LEDS];
    let mut sent_at = 0u32;
    let mut printed_at = 0u32;
    // The switch, judged the same with or without a cell (`power::Switch`); `switch_since` is the raw sense's run for
    // DIAG_SWITCH_REQUEST.
    let mut switch = Switch::new();
    let mut switch_since: (bool, u32) = (false, 0);
    let mut tick = Ticker::every(Duration::from_micros(125));
    loop {
        tick.next().await;
        watchdog::pet();
        // DIAG_FREEZE_REQUEST: while frozen no scans, one plain conversion of mux 0 a millisecond instead.
        if freeze_tick(&mut scanner, &mut frozen, &mut freeze_ticks) {
            continue;
        }
        if scanner.scan_keys(&mut keys).is_err() {
            scanner.recover();
            continue;
        }
        for (d, &k) in DIAG_KEYS.iter().zip(keys.iter()) {
            d.store(k, core::sync::atomic::Ordering::Relaxed);
        }
        // One extra full scan every `GRID_EVERY_TICKS` for the raw [mux][channel] grid of `DIAG_GRID_REQUEST`.
        grid_ticks += 1;
        if grid_ticks >= GRID_EVERY_TICKS {
            grid_ticks = 0;
            if scanner.scan(&mut grid).is_ok() {
                for (d, &v) in DIAG_GRID.iter().zip(grid.iter().flatten()) {
                    d.store(v, core::sync::atomic::Ordering::Relaxed);
                }
            } else {
                scanner.recover();
            }
        }
        for (a, &k) in acc.iter_mut().zip(keys.iter()) {
            *a += u32::from(k);
        }
        scans += 1;
        if scans < SCANS_PER_SAMPLE {
            continue;
        }
        let raw = (acc[KEY] / scans) as u16;
        // Every fitted key types its name and a space when pressed, in key order within one sample; the presses of
        // empty sockets that copy a pressed neighbour are dropped (`steno_poc::KeyBench`).
        for (s, a) in samples.iter_mut().zip(acc.iter_mut()) {
            *s = (*a / scans) as u16;
            *a = 0;
        }
        bench.update(&samples, |k| {
            let name = KEY_IDS[k];
            if TYPING.free_capacity() > name.len() {
                for c in typed(name) {
                    let _ = TYPING.try_send(c);
                }
            }
        });
        for (k, d) in DIAG_SOCKETS.iter().enumerate() {
            d.store(bench.socket(k), core::sync::atomic::Ordering::Relaxed);
        }
        scans = 0;
        let now = now_ms();
        if !healthy && now >= HEALTHY_MS {
            healthy = true;
            watchdog::healthy();
        }
        // The power switch out: off, on USB too.
        let switch_on = lykboard_board::wireless::switch_on();
        if switch_on != switch_since.0 {
            // the run that just ended, for DIAG_SWITCH_REQUEST
            let run = now.wrapping_sub(switch_since.1);
            let max = if switch_since.0 {
                &SW_MAX_HIGH
            } else {
                &SW_MAX_LOW
            };
            max.fetch_max(run, core::sync::atomic::Ordering::Relaxed);
            SW_TRANSITIONS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
            switch_since = (switch_on, now);
        }
        SW_LEVEL.store(u32::from(switch_on), core::sync::atomic::Ordering::Relaxed);
        // The charger's CHG pin, every millisecond: changes since the last read.
        let chg = lykboard_board::wireless::charging();
        if chg != chg_low {
            chg_low = chg;
            CHG_TRANSITIONS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        }
        // The cell voltage: one conversion (about 20 us) every `VBAT_STEP_MS`, a reading every second one. The off
        // loop's cell rule is fed at the off loop's own times, from the latest reading.
        let mut cell_mv = None;
        if now.wrapping_sub(analog_at) >= VBAT_STEP_MS {
            analog_at = now;
            if let Some(r) = analog.step() {
                use core::sync::atomic::Ordering::Relaxed;
                cell_mv = Some(r.battery_mv);
                let mv = u32::from(r.battery_mv);
                VB_NOW.store(mv, Relaxed);
                VB_MIN.fetch_min(mv, Relaxed);
                VB_MAX.fetch_max(mv, Relaxed);
                VB_COUNT.fetch_add(1, Relaxed);
                if now.wrapping_sub(cell_at) >= cell_wait {
                    cell_at = now;
                    cell.push(r.battery_mv);
                    cell_wait = cell.wake_ms();
                    CELL_VERDICT.store(
                        if cell.ready() {
                            cell.verdict() as u32
                        } else {
                            0
                        },
                        Relaxed,
                    );
                }
            }
        }
        SW_RUN.store(
            now.wrapping_sub(switch_since.1),
            core::sync::atomic::Ordering::Relaxed,
        );
        switch.update(
            now,
            switch_on,
            cell_mv,
            !lykboard_board::wireless::usb_power(),
        );
        if switch.off() {
            lykboard_board::wireless::power_off();
        }

        poc.update(raw, now);

        // The supply: on once there is something to show, off on a sustained LED_FAULT.
        let on = guard.update(poc.lit(), fault.is_low(), now);
        DIAG_FLAGS.store(
            u32::from(on) | (u32::from(poc.lit()) << 1) | (u32::from(fault.is_low()) << 2),
            core::sync::atomic::Ordering::Relaxed,
        );
        DIAG_RAW.store(u32::from(raw), core::sync::atomic::Ordering::Relaxed);
        if on != leds.is_powered() {
            leds.power(on);
            powered_at = on.then_some(now);
            sent_at = now.wrapping_sub(FRAME_MS);
        }
        #[cfg(feature = "led-stb")]
        {
            static mut STEADY_ON: bool = false;
            let want = DIAG_STEADY.load(core::sync::atomic::Ordering::Relaxed);
            // SAFETY: only this loop touches STEADY_ON.
            let on_now = unsafe { STEADY_ON };
            if want != on_now {
                leds.steady(if want { 128 } else { 0 }, 256);
                // SAFETY: as above.
                unsafe { STEADY_ON = want };
            }
            if want {
                continue;
            }
        }
        // The whole chain, every FRAME_MS: the wave, and each pressed key's depth on its own LED (`ChainShow`).
        if let Some(at) = powered_at
            && now.wrapping_sub(at) >= SUPPLY_SETTLE_MS
            && now.wrapping_sub(sent_at) >= FRAME_MS
        {
            for k in 0..NUM_KEYS {
                if let Some(l) = led_of(k) {
                    led_depth[l] = if k == KEY {
                        poc.depth()
                    } else {
                        bench.depth(k)
                    };
                }
            }
            chain.frame(&led_depth, now, &mut frame);
            encode_frame(&frame.0[..LED_COUNT], DEPTH_SYMBOLS, &mut tx[LEAD_BYTES..]);
            #[cfg(not(feature = "led-stb"))]
            let sent = leds.send(&tx[..]).await;
            #[cfg(feature = "led-stb")]
            let sent: Result<(), ()> = {
                let t = lykboard_board::leds_tim::BitTicks::from_symbols(
                    DEPTH_SYMBOLS.bits,
                    DEPTH_SYMBOLS.zero,
                    DEPTH_SYMBOLS.one,
                );
                leds.send(&frame.0[..LED_COUNT], t);
                Ok(())
            };
            {
                use core::sync::atomic::Ordering::Relaxed;
                DIAG_FRAMES.fetch_add(1, Relaxed);
                if sent.is_err() {
                    DIAG_ERRORS.fetch_add(1, Relaxed);
                }
                // the first pixel on the wire (chain index 0), as the wire words below
                let first = frame.0[0];
                DIAG_COLOUR.store(
                    (u32::from(first.r) << 16) | (u32::from(first.g) << 8) | u32::from(first.b),
                    Relaxed,
                );
                for (i, w) in DIAG_WIRE.iter().enumerate() {
                    let b = &tx[LEAD_BYTES + 4 * i..LEAD_BYTES + 4 * i + 4];
                    w.store(u32::from_be_bytes([b[0], b[1], b[2], b[3]]), Relaxed);
                }
            }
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
                let n = format_line(&Line::of(&poc, raw, letter), &mut line);
                let _ = tx.blocking_write(&line[..n]);
            }
        }
    }
}

/// The USB device: a boot keyboard (interface 0) and the DFU runtime interface (1; `dfu-util -e` reboots into the
/// bootloader).
fn start_usb(
    spawner: Spawner,
    otg: embassy_stm32::Peri<'static, embassy_stm32::peripherals::USB_OTG_HS>,
) {
    static EP_OUT_BUF: StaticCell<[u8; 64]> = StaticCell::new();
    let driver = Driver::new(otg, Irqs, EP_OUT_BUF.init([0; 64]));

    let mut config = embassy_usb::Config::new(usb_ids::VID, usb_ids::PID_APP);
    config.manufacturer = Some(usb_ids::MANUFACTURER);
    config.product = Some(usb_ids::PRODUCT_APP);
    // One serial per board, the same in every mode and firmware version (`usb_ids::SERIAL_PREFIX`).
    static SERIAL: StaticCell<[u8; usb_ids::SERIAL_LEN]> = StaticCell::new();
    config.serial_number = Some(lykboard_board::usb::serial(
        SERIAL.init([0; usb_ids::SERIAL_LEN]),
    ));
    // A new bcdDevice so Windows reads the MS OS descriptors it cached as absent (`usb_ids::RELEASE_POC`).
    config.device_release = usb_ids::RELEASE_POC;
    config.max_power = 500;
    config.device_class = 0;
    config.device_sub_class = 0;
    config.device_protocol = 0;
    config.composite_with_iads = false;

    static CONFIG_DESC: StaticCell<[u8; 128]> = StaticCell::new();
    static BOS_DESC: StaticCell<[u8; steno_common::winusb::BOS_LEN]> = StaticCell::new();
    static MSOS_DESC: StaticCell<[u8; steno_common::winusb::MSOS_LEN]> = StaticCell::new();
    static CONTROL_BUF: StaticCell<[u8; 128]> = StaticCell::new();
    let mut builder = Builder::new(
        driver,
        config,
        CONFIG_DESC.init([0; 128]),
        BOS_DESC.init([0; steno_common::winusb::BOS_LEN]),
        MSOS_DESC.init([0; steno_common::winusb::MSOS_LEN]),
        CONTROL_BUF.init([0; 128]),
    );

    // The keyboard first. Its report descriptor is the boot layout itself, so boot and report protocol send the
    // same 8 bytes and SET_PROTOCOL needs no second format.
    static KB_STATE: StaticCell<hid::State> = StaticCell::new();
    static KB_HANDLER: StaticCell<KeyboardRequests> = StaticCell::new();
    let kb = HidWriter::<_, BOOT_REPORT_LEN>::new(
        &mut builder,
        KB_STATE.init(hid::State::new()),
        hid::Config {
            report_descriptor: BOOT_KEYBOARD_REPORT_DESCRIPTOR,
            request_handler: Some(KB_HANDLER.init(KeyboardRequests { boot: false })),
            poll_ms: 1, // raw bInterval, as in the app: 1 at high speed = 125 us
            max_packet_size: 8,
            hid_subclass: HidSubclass::Boot,
            hid_boot_protocol: HidBootProtocol::Keyboard,
        },
    );

    static DFU_STATE: StaticCell<DfuState<DetachToBootloader>> = StaticCell::new();
    // Interface 1, after the keyboard: WinUSB for this interface only on Windows (function subset, bFirstInterface
    // 1); the keyboard keeps the inbox HID driver (`winusb`).
    static DETACH_GUARD: StaticCell<steno_common::winusb::DetachGuard> = StaticCell::new();
    steno_common::winusb::dfu_runtime(
        &mut builder,
        DFU_STATE.init(DfuState::new(
            DetachToBootloader,
            DfuAttributes::CAN_DOWNLOAD | DfuAttributes::WILL_DETACH,
            Duration::from_millis(1000),
        )),
        DETACH_GUARD.init(steno_common::winusb::DetachGuard),
        steno_common::winusb::Scope::Function,
        usb_ids::GUID_DFU_RUNTIME,
    );
    static DIAG: StaticCell<DiagHandler> = StaticCell::new();
    builder.handler(DIAG.init(DiagHandler));
    spawner.spawn(usb_task(builder.build()).unwrap());
    spawner.spawn(keyboard_task(kb).unwrap());
}

/// The standard boot keyboard report descriptor (HID 1.11 appendix B.1): modifiers, a reserved byte, the five LED
/// output bits, six key slots.
#[rustfmt::skip]
const BOOT_KEYBOARD_REPORT_DESCRIPTOR: &[u8] = &[
    0x05, 0x01,       // Usage Page (Generic Desktop)
    0x09, 0x06,       // Usage (Keyboard)
    0xA1, 0x01,       // Collection (Application)
    0x05, 0x07,       //   Usage Page (Keyboard/Keypad)
    0x19, 0xE0,       //   Usage Minimum (Left Control)
    0x29, 0xE7,       //   Usage Maximum (Right GUI)
    0x15, 0x00,       //   Logical Minimum (0)
    0x25, 0x01,       //   Logical Maximum (1)
    0x75, 0x01,       //   Report Size (1)
    0x95, 0x08,       //   Report Count (8)
    0x81, 0x02,       //   Input (Data, Variable, Absolute): modifiers
    0x95, 0x01,       //   Report Count (1)
    0x75, 0x08,       //   Report Size (8)
    0x81, 0x01,       //   Input (Constant): reserved byte
    0x95, 0x05,       //   Report Count (5)
    0x75, 0x01,       //   Report Size (1)
    0x05, 0x08,       //   Usage Page (LEDs)
    0x19, 0x01,       //   Usage Minimum (Num Lock)
    0x29, 0x05,       //   Usage Maximum (Kana)
    0x91, 0x02,       //   Output (Data, Variable, Absolute): LEDs (accepted, unused)
    0x95, 0x01,       //   Report Count (1)
    0x75, 0x03,       //   Report Size (3)
    0x91, 0x01,       //   Output (Constant): padding
    0x95, 0x06,       //   Report Count (6)
    0x75, 0x08,       //   Report Size (8)
    0x15, 0x00,       //   Logical Minimum (0)
    0x25, 0x65,       //   Logical Maximum (101)
    0x05, 0x07,       //   Usage Page (Keyboard/Keypad)
    0x19, 0x00,       //   Usage Minimum (0)
    0x29, 0x65,       //   Usage Maximum (101)
    0x81, 0x00,       //   Input (Data, Array): six key slots
    0xC0,             // End Collection
];

/// Accepts the LED output report (caps lock: there is no LED for it) and either protocol (one report format).
struct KeyboardRequests {
    boot: bool,
}

impl RequestHandler for KeyboardRequests {
    fn get_protocol(&self) -> HidProtocolMode {
        if self.boot {
            HidProtocolMode::Boot
        } else {
            HidProtocolMode::Report
        }
    }

    fn set_protocol(&mut self, protocol: HidProtocolMode) -> OutResponse {
        self.boot = protocol == HidProtocolMode::Boot;
        OutResponse::Accepted
    }

    fn set_report(&mut self, _id: ReportId, _data: &[u8]) -> OutResponse {
        OutResponse::Accepted
    }
}

/// Types the queued characters ([`TYPING`]): each one as a press report, then an all-up report. Runs apart from the
/// scan loop: a blocked endpoint cannot stall the scan or starve the watchdog (the loop only ever `try_send`s). A write
/// error (bus reset, unplug) drops what is still queued, so a host that comes back gets no half-typed backlog.
#[embassy_executor::task]
async fn keyboard_task(mut kb: HidWriter<'static, Driver<'static>, BOOT_REPORT_LEN>) -> ! {
    loop {
        // configured by a host first
        kb.ready().await;
        let c = TYPING.receive().await;
        let Some(report) = char_report(c) else {
            continue;
        };
        if kb.write(&report).await.is_err() || kb.write(&[0; BOOT_REPORT_LEN]).await.is_err() {
            TYPING.clear();
        }
    }
}

/// DFU runtime: on DETACH, reboot into the bootloader (the same as the app).
struct DetachToBootloader;

impl app_mode::Handler for DetachToBootloader {
    fn enter_dfu(&mut self) {
        // the LED supply drops with the reset (LED_EN's pull-down); switch it off first anyway
        lykboard_board::leds::force_off();
        reboot_into_bootloader(steno_common::diag::StopReason::DFU_DETACH);
    }
}

#[embassy_executor::task]
async fn usb_task(mut usb: UsbDevice<'static, Driver<'static>>) -> ! {
    usb.run().await
}

/// Diagnostic snapshot over USB (bring-up of the LED data line without a debug probe): a vendor IN request
/// (device recipient, bRequest [`DIAG_REQUEST`]) returns little-endian words: magic, GPIOB MODER / AFRL / PUPDR /
/// IDR / ODR, SPI1 CR1 / CR2 / SR, DMA2 stream 5 CR / NDTR, RCC AHB1ENR / APB2ENR, frames sent, send errors,
/// the first pixel's colour (chain index 0, 0x00RRGGBB), flags (bit 0 LED supply on), last raw sample, then the first
/// 16 wire bytes after the lead.
const DIAG_REQUEST: u8 = 0x50;
/// Vendor IN request: the latest single-scan ADC reading of up to 32 keys from key `wIndex` on (u16 little-endian,
/// key-table order), for measuring what fitted and empty sensor inputs read.
const DIAG_KEYS_REQUEST: u8 = 0x51;
/// Vendor IN request: is the leg of PB5 (LED data) / PB8 (LED_EN) soldered to its trace? Three bytes (PB5, PB8 and
/// the unconnected PB4 as a reference):
/// bit k set = the pin still read high k-th read after being driven high and released (reads at about 2, 5, 20 and
/// 100 us). Each trace has a 100 k pull-down (R503, R501), so a connected pin reads low within a few us; a lifted
/// leg has nothing to discharge it and stays high.
const DIAG_PIN_REQUEST: u8 = 0x52;
/// Vendor IN request: bridge scan of every GPIO of ports A-E except [`SCAN_KEEP`]. Each test pin is driven high in turn
/// with all others pulled down, then low with all others pulled up; every other pin that follows is reported as
/// `[driver, follower, pass]` (pin id = port x 16 + pin, port A = 0; pass 0 = high, 1 = low). Interrupts are off for
/// the few ms it takes; every register is restored.
const DIAG_BRIDGE_REQUEST: u8 = 0x53;
/// Vendor IN request: `wValue` 1 holds PB5 (LED data) as a plain output, high, so a meter on R503.1 shows whether the
/// pin reaches the board; 0 gives it back to the SPI. Returns one byte, the PB5 input level.
const DIAG_PB5_HOLD_REQUEST: u8 = 0x54;
/// Vendor IN request: the decay test of [`DIAG_PIN_REQUEST`] on any pin. `wIndex` = pin id (port x 16 + pin, A = 0),
/// `wValue` 1 = drive high and release (for a pull-down), 0 = drive low and release (for a pull-up). One byte: bit k
/// set = the pin still at the driven level at the k-th read (about 2, 5, 20, 100 and 500 us after release).
const DIAG_DECAY_REQUEST: u8 = 0x55;
/// Vendor IN request (led-stb): `wValue` = 1 runs the data line as a steady 50 % PWM (128 of 256 ticks, about 844 kHz)
/// for a DC meter at R503.1 (expect about half of 3.3 V), LD and LED pad 2 (about half of 5 V); 0 goes back to frames.
const DIAG_STEADY_REQUEST: u8 = 0x56;
static DIAG_STEADY: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// Vendor IN request: the power switch's sense (PC13) since the last read, sampled every millisecond. Thirteen u32
/// little-endian: level now, ms at that level so far, transitions, longest low run (ms), longest high run (ms), the
/// charger's CHG pin (PC2, low = charging), its PGOOD (PE14, low = USB 5 V); then the cell voltage (VBAT_SENSE, mV,
/// a reading every 20 ms): now, lowest and highest since the last read, CHG changes since the last read (sampled every
/// ms), the off loop's cell verdict (`power::Cell`: 0 unknown, 1 present, 2 absent; fed at the off loop's times), and
/// the cell readings since the last read. Reading clears the counts and extremes (with no reading since, lowest and
/// highest are the latest). For telling "switch in, no cell" from "switch out", and a missing cell from a fitted one.
const DIAG_SWITCH_REQUEST: u8 = 0x57;
/// Vendor IN request: the latest raw scan grid, straight from the scanner, not through the key table.
///
/// `NUM_MUX` x `MUX_CHANNELS` (10 x 8) u16 little-endian in [mux][channel] order: slot = mux x 8 + channel, where
/// mux is the scanner's input index (U201 = 0) and channel the select state (Y0 = 0). `wIndex` = first slot; returns
/// as many slots from there as fit the control buffer (64), so read slots 0-63 and then 64-79. Refreshed every
/// `GRID_EVERY_TICKS` scans (about 100 ms).
const DIAG_GRID_REQUEST: u8 = 0x58;
/// The main loop's 125 us ticks between two grid snapshots for [`DIAG_GRID_REQUEST`] (about 100 ms).
const GRID_EVERY_TICKS: u32 = 800;
static DIAG_GRID: [core::sync::atomic::AtomicU16; NUM_MUX * MUX_CHANNELS] =
    [const { core::sync::atomic::AtomicU16::new(0) }; NUM_MUX * MUX_CHANNELS];
/// Vendor IN request: what each socket looks like from its readings (`steno_poc::KeyBench::socket`).
///
/// One byte per key in key-table order: 1 = fitted (it has made a real, typed press), 0 = floating (rests below 1300
/// counts like an empty socket, or its last press was a ghost of a pressed neighbour), 2 = not decided yet (rests
/// like a fitted key but not pressed yet). `wIndex` = first key; returns as many keys from there as fit the control
/// buffer (64), so read keys 0-63 and then 64-75. Press every key once to fill it in.
const DIAG_SOCKETS_REQUEST: u8 = 0x5A;
/// Vendor IN request: the firmware version as ASCII (`0.1.0+gabcdef0`, as `lykboard-calib info` shows the app's).
/// The USB serial is the chip's unique ID (`usb_ids::serial`), so this is where the PoC image's version shows.
const DIAG_VERSION_REQUEST: u8 = 0x5F;
static DIAG_SOCKETS: [core::sync::atomic::AtomicU8; NUM_KEYS] =
    [const { core::sync::atomic::AtomicU8::new(steno_poc::SOCKET_UNKNOWN) }; NUM_KEYS];
/// Vendor IN request: freeze the scan on one mux state and read mux 0 (U201's output, `MUX_INPUTS[0]`, PA0 = ADC1
/// IN0 on this board) with plain conversions, apart from the scanner's DMA.
///
/// `wValue` = select state 0-7 to hold (Y0 = 0), or 0xFF to go back to scanning (the scanner's ADCs and DMA are set
/// up again from scratch, so typing carries on). `wIndex` = ADC sample time code (SMPR: 1 = 15 cycles, the scanner's,
/// up to 7 = 480 cycles); 0 = 480 cycles. While frozen the main loop runs no scans (the select lines stay put, driven
/// push-pull to the held state) and does one injected conversion of that channel every 8 ticks (about 1 ms); the
/// power switch, charger and LED logic wait too. The watchdog is still fed.
///
/// Ten u32 little-endian: the state the loop held when the request came (0xFF = scanning; this request takes effect
/// on the next tick), conversions since the last read, last, lowest, highest (12-bit counts; with no conversion since,
/// lowest and highest are the last), GPIOA MODER, GPIOA PUPDR, PWR_CSR2 (bit 8 EWUP1 forces a pull-down on PA0),
/// ADC1 SMPR2, ADC1 CR2. Reading clears the count and the extremes.
const DIAG_FREEZE_REQUEST: u8 = 0x59;
/// The mux input the freeze reads: the first one (U201 on this board).
const FREEZE_INPUT: steno_common::keytable::AdcInput = steno_common::keytable::MUX_INPUTS[0];
const _: () = assert!(FREEZE_INPUT.adc == 1, "the freeze converts on ADC1");
/// Requested state (0-7, 0xFF = scanning) and sample time code, set by the request, applied by the main loop.
static FZ_WANT: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0xFF);
static FZ_SMP: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(7);
static FZ_HELD: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0xFF);
static FZ_COUNT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static FZ_LAST: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static FZ_MIN: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(u32::MAX);
static FZ_MAX: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// The main loop's freeze step for [`DIAG_FREEZE_REQUEST`]: `true` while frozen (the loop skips its scan and the rest
/// of the tick). `held` is the state the loop holds (0xFF = scanning), `ticks` counts ticks to the next conversion.
fn freeze_tick(scanner: &mut scan::Scanner, held: &mut u8, ticks: &mut u32) -> bool {
    use core::sync::atomic::Ordering::Relaxed;
    let want = FZ_WANT.load(Relaxed);
    if want > 7 {
        if *held != 0xFF {
            // back to scanning: the scanner's ADCs (sample times, sequences, DMA mode) and DMA streams from scratch
            scanner.recover();
            *held = 0xFF;
            FZ_HELD.store(0xFF, Relaxed);
        }
        return false;
    }
    let adc = embassy_stm32::pac::ADC1;
    if *held == 0xFF {
        // no regular conversions start while frozen; take ADC1 out of DMA mode anyway, and clear any overrun
        adc.cr2().modify(|w| {
            w.set_dma(false);
            w.set_cont(false);
        });
        adc.sr().write(|w| w.0 = 0);
        *ticks = 0;
    }
    if *held != want {
        hold_selects(want);
        *held = want;
        FZ_HELD.store(u32::from(want), Relaxed);
    }
    *ticks += 1;
    if *ticks >= SCANS_PER_SAMPLE {
        *ticks = 0;
        if let Some(v) = freeze_convert(FZ_SMP.load(Relaxed)) {
            let v = u32::from(v);
            FZ_LAST.store(v, Relaxed);
            FZ_MIN.fetch_min(v, Relaxed);
            FZ_MAX.fetch_max(v, Relaxed);
            FZ_COUNT.fetch_add(1, Relaxed);
        }
    }
    true
}

/// Drives the mux select lines to `state` (bit k on `SELECT_PINS[k]`), push-pull outputs as the scanner sets them.
fn hold_selects(state: u8) {
    let mut bsrr = 0u32;
    for (bit, p) in steno_common::keytable::SELECT_PINS.iter().enumerate() {
        bsrr |= if state & (1 << bit) != 0 {
            1 << p.pin
        } else {
            1 << (p.pin + 16)
        };
    }
    for p in &steno_common::keytable::SELECT_PINS {
        let b = GPIO_BASES[p.port_index()];
        let field = 3u32 << (2 * p.pin);
        // SAFETY: the select pins' OTYPER / MODER bits (owned by the scanner, which is idle while frozen) and BSRR.
        unsafe {
            let otyper = (b + 0x04) as *mut u32;
            otyper.write_volatile(otyper.read_volatile() & !(1 << p.pin));
            let moder = b as *mut u32;
            moder.write_volatile((moder.read_volatile() & !field) | 1 << (2 * p.pin));
        }
    }
    let b = GPIO_BASES[steno_common::keytable::SELECT_PINS[0].port_index()];
    // SAFETY: BSRR write, set/reset of the select pins only.
    unsafe { ((b + 0x18) as *mut u32).write_volatile(bsrr) };
}

/// One injected conversion of [`FREEZE_INPUT`] on ADC1 with sample time code `smp` (as `wireless::convert` does for
/// the cell). `None` if it does not finish.
fn freeze_convert(smp: u8) -> Option<u16> {
    let a = embassy_stm32::pac::ADC1;
    let ch = usize::from(FREEZE_INPUT.channel);
    let t = embassy_stm32::pac::adc::vals::SampleTime::from_bits(smp & 7);
    if ch < 10 {
        a.smpr2().modify(|w| w.set_smp(ch, t));
    } else {
        a.smpr1().modify(|w| w.set_smp(ch - 10, t));
    }
    a.jsqr().write(|w| {
        w.set_jl(0);
        w.set_jsq(3, FREEZE_INPUT.channel);
    });
    a.sr().modify(|w| w.set_jeoc(false));
    a.cr2().modify(|w| w.set_jswstart(true));
    for _ in 0..20_000 {
        if a.sr().read().jeoc() {
            return Some(a.jdr(0).read().0 as u16);
        }
    }
    None
}
/// A cell-voltage conversion this often (two make a reading).
const VBAT_STEP_MS: u32 = 10;
static VB_NOW: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static VB_MIN: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(u32::MAX);
static VB_MAX: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static VB_COUNT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static CHG_TRANSITIONS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static CELL_VERDICT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static SW_LEVEL: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static SW_RUN: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static SW_TRANSITIONS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static SW_MAX_LOW: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static SW_MAX_HIGH: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

fn any_pin_decay(id: u16, high: bool) -> u8 {
    const US: u32 = 216;
    let (port, pin) = (usize::from(id / 16), usize::from(id % 16));
    if port >= GPIO_BASES.len() || SCAN_KEEP.contains(&(port, pin)) {
        return 0xFF;
    }
    let b = GPIO_BASES[port];
    let field = 3u32 << (2 * pin);
    let mut bits = 0u8;
    // SAFETY: one GPIO pin's MODER / PUPDR / ODR bits, interrupts off, all put back.
    cortex_m::interrupt::free(|_| unsafe {
        let r = |off: usize| ((b + off) as *const u32).read_volatile();
        let w = |off: usize, v: u32| ((b + off) as *mut u32).write_volatile(v);
        let (moder, pupdr, odr) = (r(0x00), r(0x0C), r(0x14));
        w(0x0C, pupdr & !field);
        w(
            0x14,
            if high {
                odr | 1 << pin
            } else {
                odr & !(1 << pin)
            },
        );
        w(0x00, (moder & !field) | 1 << (2 * pin));
        cortex_m::asm::delay(10 * US);
        w(0x00, moder & !field);
        for (k, wait) in [2u32, 3, 15, 80, 400].into_iter().enumerate() {
            cortex_m::asm::delay(wait * US);
            if (r(0x10) >> pin & 1 == 1) == high {
                bits |= 1 << k;
            }
        }
        w(0x14, odr);
        w(0x0C, pupdr);
        w(0x00, moder);
    });
    bits
}
/// Pins the scans never touch: USB FS (PA11 / PA12, behind the USB switch), SWD (PA13 / PA14), USB HS PHY (PB14 / PB15).
const SCAN_KEEP: [(usize, usize); 6] = [(0, 11), (0, 12), (0, 13), (0, 14), (1, 14), (1, 15)];
const GPIO_BASES: [usize; 5] = [
    0x4002_0000,
    0x4002_0400,
    0x4002_0800,
    0x4002_0C00,
    0x4002_1000,
];

fn bridge_scan(out: &mut [u8]) -> usize {
    const US: u32 = 216;
    let mut mask = [0u32; 5];
    for (p, m) in mask.iter_mut().enumerate() {
        for n in 0..16 {
            if !SCAN_KEEP.contains(&(p, n)) {
                *m |= 1 << n;
            }
        }
    }
    let mut len = 0;
    // SAFETY: GPIO registers of ports A-E only, interrupts off, every register saved first and restored at the end.
    cortex_m::interrupt::free(|_| unsafe {
        let rd = |b: usize, off: usize| ((b + off) as *const u32).read_volatile();
        let wr = |b: usize, off: usize, v: u32| ((b + off) as *mut u32).write_volatile(v);
        let saved: [[u32; 3]; 5] = core::array::from_fn(|p| {
            let b = GPIO_BASES[p];
            [rd(b, 0x00), rd(b, 0x0C), rd(b, 0x14)]
        });
        for (pass, pull, high) in [(0u8, 0b10u32, true), (1u8, 0b01u32, false)] {
            for p in 0..5 {
                let (mut moder, mut pupdr) = (saved[p][0], saved[p][1]);
                for n in 0..16 {
                    if mask[p] >> n & 1 == 1 {
                        moder &= !(3 << (2 * n));
                        pupdr = (pupdr & !(3 << (2 * n))) | pull << (2 * n);
                    }
                }
                wr(GPIO_BASES[p], 0x0C, pupdr);
                wr(GPIO_BASES[p], 0x00, moder);
            }
            // the key lines carry 22 nF: give every pull time to settle (40 k x 22 nF = 0.9 ms)
            cortex_m::asm::delay(5_000 * US);
            for dp in 0..5 {
                for dn in 0..16 {
                    if mask[dp] >> dn & 1 == 0 {
                        continue;
                    }
                    let b = GPIO_BASES[dp];
                    let before: [u32; 5] =
                        core::array::from_fn(|p| rd(GPIO_BASES[p], 0x10) & mask[p]);
                    let odr = rd(b, 0x14);
                    wr(
                        b,
                        0x14,
                        if high {
                            odr | 1 << dn
                        } else {
                            odr & !(1 << dn)
                        },
                    );
                    let m = rd(b, 0x00);
                    wr(b, 0x00, (m & !(3 << (2 * dn))) | 1 << (2 * dn));
                    cortex_m::asm::delay(5 * US);
                    let during: [u32; 5] =
                        core::array::from_fn(|p| rd(GPIO_BASES[p], 0x10) & mask[p]);
                    wr(b, 0x00, m);
                    wr(b, 0x14, odr);
                    cortex_m::asm::delay(30 * US);
                    let after: [u32; 5] =
                        core::array::from_fn(|p| rd(GPIO_BASES[p], 0x10) & mask[p]);
                    for rp in 0..5 {
                        // followed the driver, and came back when it was released
                        let toward = if high {
                            during[rp]
                        } else {
                            !during[rp] & mask[rp]
                        };
                        let mut changed =
                            (during[rp] ^ before[rp]) & toward & !(after[rp] ^ before[rp]);
                        if rp == dp {
                            changed &= !(1 << dn);
                        }
                        while changed != 0 {
                            let rn = changed.trailing_zeros() as usize;
                            changed &= changed - 1;
                            if len + 3 <= out.len() {
                                out[len] = (dp * 16 + dn) as u8;
                                out[len + 1] = (rp * 16 + rn) as u8;
                                out[len + 2] = pass;
                                len += 3;
                            }
                        }
                    }
                }
            }
        }
        for (p, sv) in saved.iter().enumerate() {
            wr(GPIO_BASES[p], 0x14, sv[2]);
            wr(GPIO_BASES[p], 0x0C, sv[1]);
            wr(GPIO_BASES[p], 0x00, sv[0]);
        }
    });
    len
}

/// Holds PB5 as a plain output high (`hold`), or gives it back to the SPI (alternate function). Returns PB5's level.
fn pb5_hold(hold: bool) -> u8 {
    const B: usize = 0x4002_0400;
    // SAFETY: GPIOB MODER / ODR bit 5 only (PB5, the LED data pin, owned by this image).
    unsafe {
        let moder = (B as *mut u32).read_volatile() & !(3 << 10);
        let odr = ((B + 0x14) as *mut u32).read_volatile();
        if hold {
            ((B + 0x14) as *mut u32).write_volatile(odr | 1 << 5);
            (B as *mut u32).write_volatile(moder | 1 << 10);
        } else {
            (B as *mut u32).write_volatile(moder | 2 << 10);
            ((B + 0x14) as *mut u32).write_volatile(odr & !(1 << 5));
        }
        (((B + 0x10) as *const u32).read_volatile() >> 5 & 1) as u8
    }
}

/// Drives GPIOB `pin` high, releases it (input, no pull) and samples it; restores the pin's mode, pull and level.
fn pin_decay(pin: usize) -> u8 {
    const GPIOB: usize = 0x4002_0400;
    const MODER: *mut u32 = GPIOB as *mut u32;
    const PUPDR: *mut u32 = (GPIOB + 0x0C) as *mut u32;
    const IDR: *const u32 = (GPIOB + 0x10) as *const u32;
    const ODR: *mut u32 = (GPIOB + 0x14) as *mut u32;
    const US: u32 = 216; // core cycles per microsecond at 216 MHz
    let field = 3u32 << (2 * pin);
    let mut bits = 0u8;
    // SAFETY: GPIOB registers; interrupts are off for the ~130 us of the test, and every register is put back.
    cortex_m::interrupt::free(|_| unsafe {
        let (moder, pupdr, odr) = (
            MODER.read_volatile(),
            PUPDR.read_volatile(),
            ODR.read_volatile(),
        );
        PUPDR.write_volatile(pupdr & !field);
        ODR.write_volatile(odr | 1 << pin);
        MODER.write_volatile((moder & !field) | 1 << (2 * pin)); // output, high
        cortex_m::asm::delay(5 * US);
        MODER.write_volatile(moder & !field); // input, floating
        for (k, wait) in [2u32, 3, 15, 80].into_iter().enumerate() {
            cortex_m::asm::delay(wait * US);
            if IDR.read_volatile() >> pin & 1 == 1 {
                bits |= 1 << k;
            }
        }
        ODR.write_volatile(odr);
        PUPDR.write_volatile(pupdr);
        MODER.write_volatile(moder);
    });
    bits
}
static DIAG_KEYS: [core::sync::atomic::AtomicU16; NUM_KEYS] =
    [const { core::sync::atomic::AtomicU16::new(0) }; NUM_KEYS];
static DIAG_FRAMES: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static DIAG_ERRORS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static DIAG_COLOUR: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static DIAG_FLAGS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static DIAG_RAW: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static DIAG_WIRE: [core::sync::atomic::AtomicU32; 4] =
    [const { core::sync::atomic::AtomicU32::new(0) }; 4];

struct DiagHandler;

impl embassy_usb::Handler for DiagHandler {
    fn control_in<'a>(
        &'a mut self,
        req: embassy_usb::control::Request,
        buf: &'a mut [u8],
    ) -> Option<embassy_usb::control::InResponse<'a>> {
        use core::sync::atomic::Ordering::Relaxed;
        use embassy_usb::control::{Recipient, RequestType};
        if req.request_type != RequestType::Vendor || req.recipient != Recipient::Device {
            return None;
        }
        if req.request == DIAG_VERSION_REQUEST {
            let v = VERSION.as_bytes();
            let n = v.len().min(buf.len()).min(usize::from(req.length));
            buf[..n].copy_from_slice(&v[..n]);
            return Some(embassy_usb::control::InResponse::Accepted(&buf[..n]));
        }
        if req.request == DIAG_SWITCH_REQUEST {
            let vb_now = VB_NOW.load(Relaxed);
            let vb_count = VB_COUNT.swap(0, Relaxed);
            let (vb_min, vb_max) = (VB_MIN.swap(u32::MAX, Relaxed), VB_MAX.swap(0, Relaxed));
            let (vb_min, vb_max) = if vb_count == 0 {
                (vb_now, vb_now)
            } else {
                (vb_min, vb_max)
            };
            let w = [
                SW_LEVEL.load(Relaxed),
                SW_RUN.load(Relaxed),
                SW_TRANSITIONS.swap(0, Relaxed),
                SW_MAX_LOW.swap(0, Relaxed),
                SW_MAX_HIGH.swap(0, Relaxed),
                u32::from(lykboard_board::wireless::read(
                    radio_link::pins::f723::CHARGING_N,
                )),
                u32::from(lykboard_board::wireless::read(
                    radio_link::pins::f723::USB_POWER_N,
                )),
                vb_now,
                vb_min,
                vb_max,
                CHG_TRANSITIONS.swap(0, Relaxed),
                CELL_VERDICT.load(Relaxed),
                vb_count,
            ];
            for (i, v) in w.iter().enumerate() {
                buf[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
            return Some(embassy_usb::control::InResponse::Accepted(
                &buf[..w.len() * 4],
            ));
        }
        if req.request == DIAG_FREEZE_REQUEST {
            FZ_SMP.store(
                match req.index {
                    1..=7 => req.index as u8,
                    _ => 7,
                },
                Relaxed,
            );
            FZ_WANT.store(
                if req.value <= 7 {
                    req.value as u8
                } else {
                    0xFF
                },
                Relaxed,
            );
            let last = FZ_LAST.load(Relaxed);
            let count = FZ_COUNT.swap(0, Relaxed);
            let (min, max) = (FZ_MIN.swap(u32::MAX, Relaxed), FZ_MAX.swap(0, Relaxed));
            let (min, max) = if count == 0 { (last, last) } else { (min, max) };
            // SAFETY: plain reads of peripheral registers (no read side effects on these).
            let r = |a: usize| unsafe { core::ptr::read_volatile(a as *const u32) };
            let w = [
                FZ_HELD.load(Relaxed),
                count,
                last,
                min,
                max,
                r(0x4002_0000),
                r(0x4002_000C),
                r(0x4000_700C),
                r(0x4001_2010),
                r(0x4001_2008),
            ];
            for (i, v) in w.iter().enumerate() {
                buf[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
            return Some(embassy_usb::control::InResponse::Accepted(
                &buf[..w.len() * 4],
            ));
        }
        if req.request == DIAG_STEADY_REQUEST {
            DIAG_STEADY.store(req.value == 1, core::sync::atomic::Ordering::Relaxed);
            buf[0] = u8::from(req.value == 1);
            return Some(embassy_usb::control::InResponse::Accepted(&buf[..1]));
        }
        if req.request == DIAG_DECAY_REQUEST {
            buf[0] = any_pin_decay(req.index, req.value == 1);
            return Some(embassy_usb::control::InResponse::Accepted(&buf[..1]));
        }
        if req.request == DIAG_BRIDGE_REQUEST {
            let n = bridge_scan(buf);
            return Some(embassy_usb::control::InResponse::Accepted(&buf[..n]));
        }
        if req.request == DIAG_PB5_HOLD_REQUEST {
            buf[0] = pb5_hold(req.value == 1);
            return Some(embassy_usb::control::InResponse::Accepted(&buf[..1]));
        }
        if req.request == DIAG_PIN_REQUEST {
            // PB4 (pin 90, next to PB5) is not connected on the board: the reference for a leg with nothing on it.
            let r = [pin_decay(5), pin_decay(8), pin_decay(4)];
            buf[..3].copy_from_slice(&r);
            return Some(embassy_usb::control::InResponse::Accepted(&buf[..3]));
        }
        if req.request == DIAG_GRID_REQUEST {
            let first = usize::from(req.index).min(DIAG_GRID.len());
            let mut n = 0;
            for v in &DIAG_GRID[first..] {
                if n + 2 > buf.len() {
                    break;
                }
                buf[n..n + 2].copy_from_slice(&v.load(Relaxed).to_le_bytes());
                n += 2;
            }
            return Some(embassy_usb::control::InResponse::Accepted(&buf[..n]));
        }
        if req.request == DIAG_SOCKETS_REQUEST {
            let first = usize::from(req.index).min(NUM_KEYS);
            let mut n = 0;
            for (b, d) in buf.iter_mut().zip(&DIAG_SOCKETS[first..]) {
                *b = d.load(Relaxed);
                n += 1;
            }
            return Some(embassy_usb::control::InResponse::Accepted(&buf[..n]));
        }
        if req.request == DIAG_KEYS_REQUEST {
            let first = usize::from(req.index).min(NUM_KEYS);
            let mut n = 0;
            for k in DIAG_KEYS[first..].iter().take(32) {
                if n + 2 > buf.len() {
                    break;
                }
                buf[n..n + 2]
                    .copy_from_slice(&k.load(core::sync::atomic::Ordering::Relaxed).to_le_bytes());
                n += 2;
            }
            return Some(embassy_usb::control::InResponse::Accepted(&buf[..n]));
        }
        if req.request != DIAG_REQUEST {
            return None;
        }
        // SAFETY: plain reads of peripheral registers (no read side effects on these).
        let r = |a: usize| unsafe { core::ptr::read_volatile(a as *const u32) };
        let words: [u32; 21] = [
            0x4C45_4444,
            r(0x4002_0400),
            r(0x4002_0420),
            r(0x4002_040C),
            r(0x4002_0410),
            r(0x4002_0414),
            r(0x4001_3000),
            r(0x4001_3004),
            r(0x4001_3008),
            r(0x4002_6488),
            r(0x4002_648C),
            r(0x4002_3830),
            r(0x4002_3844),
            DIAG_FRAMES.load(Relaxed),
            DIAG_ERRORS.load(Relaxed),
            DIAG_COLOUR.load(Relaxed),
            DIAG_FLAGS.load(Relaxed),
            DIAG_RAW.load(Relaxed),
            DIAG_WIRE[0].load(Relaxed),
            DIAG_WIRE[1].load(Relaxed),
            DIAG_WIRE[2].load(Relaxed),
        ];
        let mut n = 0;
        for w in words {
            if n + 4 > buf.len() {
                break;
            }
            buf[n..n + 4].copy_from_slice(&w.to_le_bytes());
            n += 4;
        }
        Some(embassy_usb::control::InResponse::Accepted(&buf[..n]))
    }
}
