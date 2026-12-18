//! The 2.4 GHz dongle: listens for the keyboard (`radio_link::air::Dongle`) and is a USB keyboard, consumer control,
//! mouse and gamepad to the PC. The vendor interface takes the pair key (`radio_link::vendor`, with the button held,
//! or when there is none yet).
//!
//! LED: fast blink = no key; one second on when the keyboard connects. Button held 5 s: forget the key. Updates need
//! SWD (there is no USB bootloader). Board v3 (BC840M). Compiled only, never run.

#![no_std]
#![no_main]
// Same pedantic opt-outs as steno-common.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::range_plus_one,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self,
    // embassy tasks run on the single-core thread-mode executor; their futures never cross threads
    clippy::future_not_send
)]

use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use embassy_executor::Spawner;
use embassy_futures::select::{Either, select};
use embassy_nrf::config::{HfclkSource, LfclkSource};
use embassy_nrf::gpio::{Input, Level, Output, OutputDrive, Pull};
use embassy_nrf::interrupt::typelevel::{Handler as IrqHandler, RADIO};
use embassy_nrf::nvmc::Nvmc;
use embassy_nrf::rng::Rng;
use embassy_nrf::usb::vbus_detect::HardwareVbusDetect;
use embassy_nrf::{bind_interrupts, peripherals, usb};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::channel::Channel;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer};
use embassy_usb::class::dfu::app_mode::{self, DfuState, Handler as DfuHandler};
use embassy_usb::class::dfu::consts::DfuAttributes;
use embassy_usb::class::hid::{
    self, HidBootProtocol, HidProtocolMode, HidReaderWriter, HidSubclass, HidWriter, ReportId,
    RequestHandler,
};
use embassy_usb::control::OutResponse;
use embassy_usb::{Builder, UsbDevice};
use lykboard_nrf::phy::{self, Phy};
use radio_link::air::{Dongle, Event, MAX_PACKET, NONCE_LEN, fingerprint, radio_address};
use radio_link::channels::{PROBE_US, Scan};
use radio_link::report::Report;
use radio_link::settings::Settings;
use radio_link::uart::{LinkState, Mode};
use radio_link::vendor::{DeviceStatus, Request, cmd, result};
use static_cell::StaticCell;
use steno_common::gamepad::{GAMEPAD_REPORT_DESCRIPTOR, GAMEPAD_REPORT_LEN};
use steno_common::hid::{
    CONSUMER_REPORT_DESCRIPTOR, CONSUMER_REPORT_LEN, ConsumerReport, NKRO_REPORT_DESCRIPTOR,
    NKRO_REPORT_LEN, NkroReport, VENDOR_REPORT_DESCRIPTOR, VENDOR_REPORT_LEN,
};
use steno_common::mouse::{MOUSE_REPORT_DESCRIPTOR, MOUSE_REPORT_LEN, MouseReport};
use steno_common::usb_ids;

const VERSION: &str = env!("STENO_FW_VERSION");

lykboard_nrf::image_meta!(radio_link::image::Kind::Dongle);

/// After this long without a reset the running image counts as good (the bootloader's trial boot ends).
const HEALTHY_AFTER_S: u64 = 5;

struct RadioInterrupt;

impl IrqHandler<RADIO> for RadioInterrupt {
    unsafe fn on_interrupt() {
        phy::on_interrupt();
    }
}

bind_interrupts!(struct Irqs {
    RADIO => RadioInterrupt;
    USBD => usb::InterruptHandler<peripherals::USBD>;
    CLOCK_POWER => usb::vbus_detect::InterruptHandler;
});

type Driver = usb::Driver<'static, HardwareVbusDetect>;

static KEYBOARD: Channel<ThreadModeRawMutex, NkroReport, 16> = Channel::new();
static CONSUMER: Channel<ThreadModeRawMutex, ConsumerReport, 8> = Channel::new();
static MOUSE: Channel<ThreadModeRawMutex, MouseReport, 8> = Channel::new();
static GAMEPAD: Signal<ThreadModeRawMutex, [u8; GAMEPAD_REPORT_LEN]> = Signal::new();
/// The pair key changed.
static REKEY: Signal<ThreadModeRawMutex, ()> = Signal::new();
static WAKE: Signal<ThreadModeRawMutex, ()> = Signal::new();
static SETTINGS: Mutex<ThreadModeRawMutex, core::cell::Cell<Option<Settings>>> =
    Mutex::new(core::cell::Cell::new(None));
static BOOT_PROTOCOL: AtomicBool = AtomicBool::new(false);
/// The host's keyboard LEDs, sent back to the keyboard.
static LEDS: AtomicU8 = AtomicU8::new(0);
static LINKED: AtomicBool = AtomicBool::new(false);
static BUTTON_HELD: AtomicBool = AtomicBool::new(false);

fn settings() -> Settings {
    SETTINGS.lock(|s| s.get().unwrap_or_default())
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    cortex_m::peripheral::SCB::sys_reset()
}

#[cortex_m_rt::exception]
unsafe fn HardFault(_: &cortex_m_rt::ExceptionFrame) -> ! {
    cortex_m::peripheral::SCB::sys_reset()
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let mut config = embassy_nrf::config::Config::default();
    // Board v3 (BC840M, `radio_link::pins::dongle`): USB and the radio need the 32 MHz crystal (on the module);
    // there is no 32.768 kHz crystal, so the time driver runs on the calibrated internal RC.
    config.hfclk_source = HfclkSource::ExternalXtal;
    config.lfclk_source = LfclkSource::InternalRC;
    // VDD = VDDH = 3.3 V from the board's LDO: the high-voltage regulator (REG0) is not in use and the main
    // regulator (REG1) stays an LDO (the module's DC/DC inductors are not relied on; USB power, so no battery to save).
    config.dcdc.reg0 = false;
    config.dcdc.reg1 = false;
    // First boot on a blank chip: `embassy_nrf::init` writes UICR.PSELRESET[0] and [1] = 18 (P0.18 = the RST pad is
    // nRESET) and resets once. Without the `reset-pin-as-gpio` feature this is automatic; `radio-fw/README.md`
    // has the manual way.
    let p = embassy_nrf::init(config);

    SETTINGS.lock(|s| s.set(Some(lykboard_nrf::store::load())));

    let led = Output::new(p.P0_05, Level::Low, OutputDrive::Standard);
    let button = Input::new(p.P0_30, Pull::Up);
    let nvmc = Nvmc::new(p.NVMC);
    static NVMC: StaticCell<Nvmc<'static>> = StaticCell::new();
    let nvmc = NVMC.init(nvmc);
    // forgetting the key by button and writing it by USB share the flash
    static FLASH: StaticCell<
        Mutex<ThreadModeRawMutex, core::cell::RefCell<&'static mut Nvmc<'static>>>,
    > = StaticCell::new();
    let flash = &*FLASH.init(Mutex::new(core::cell::RefCell::new(nvmc)));

    let driver = usb::Driver::new(p.USBD, Irqs, HardwareVbusDetect::new(Irqs));
    let mut config = embassy_usb::Config::new(usb_ids::VID, usb_ids::PID_RECEIVER);
    config.manufacturer = Some(usb_ids::MANUFACTURER);
    config.product = Some(usb_ids::PRODUCT_RECEIVER);
    config.serial_number = Some(VERSION);
    config.max_power = 100;
    config.supports_remote_wakeup = true;
    config.composite_with_iads = false;
    config.device_class = 0;
    config.device_sub_class = 0;
    config.device_protocol = 0;

    static CONFIG_DESC: StaticCell<[u8; 256]> = StaticCell::new();
    static BOS_DESC: StaticCell<[u8; 64]> = StaticCell::new();
    static MSOS_DESC: StaticCell<[u8; 0]> = StaticCell::new();
    static CONTROL_BUF: StaticCell<[u8; 128]> = StaticCell::new();
    let mut builder = Builder::new(
        driver,
        config,
        CONFIG_DESC.init([0; 256]),
        BOS_DESC.init([0; 64]),
        MSOS_DESC.init([]),
        CONTROL_BUF.init([0; 128]),
    );
    let hid_config = |report_descriptor, max_packet_size| hid::Config {
        report_descriptor,
        request_handler: None,
        poll_ms: 1,
        max_packet_size,
        hid_subclass: HidSubclass::No,
        hid_boot_protocol: HidBootProtocol::None,
    };

    static KB_STATE: StaticCell<hid::State> = StaticCell::new();
    static KB_HANDLER: StaticCell<KeyboardRequests> = StaticCell::new();
    let mut kb_config = hid_config(NKRO_REPORT_DESCRIPTOR, 64);
    kb_config.request_handler = Some(KB_HANDLER.init(KeyboardRequests));
    kb_config.hid_subclass = HidSubclass::Boot;
    kb_config.hid_boot_protocol = HidBootProtocol::Keyboard;
    let kb = HidWriter::<_, NKRO_REPORT_LEN>::new(
        &mut builder,
        KB_STATE.init(hid::State::new()),
        kb_config,
    );
    static CC_STATE: StaticCell<hid::State> = StaticCell::new();
    let consumer = HidWriter::<_, CONSUMER_REPORT_LEN>::new(
        &mut builder,
        CC_STATE.init(hid::State::new()),
        hid_config(CONSUMER_REPORT_DESCRIPTOR, 8),
    );
    static MOUSE_STATE: StaticCell<hid::State> = StaticCell::new();
    let mouse = HidWriter::<_, MOUSE_REPORT_LEN>::new(
        &mut builder,
        MOUSE_STATE.init(hid::State::new()),
        hid_config(MOUSE_REPORT_DESCRIPTOR, 8),
    );
    static PAD_STATE: StaticCell<hid::State> = StaticCell::new();
    let pad = HidWriter::<_, GAMEPAD_REPORT_LEN>::new(
        &mut builder,
        PAD_STATE.init(hid::State::new()),
        hid_config(GAMEPAD_REPORT_DESCRIPTOR, 16),
    );
    static VENDOR_STATE: StaticCell<hid::State> = StaticCell::new();
    let vendor = HidReaderWriter::<_, VENDOR_REPORT_LEN, VENDOR_REPORT_LEN>::new(
        &mut builder,
        VENDOR_STATE.init(hid::State::new()),
        hid_config(VENDOR_REPORT_DESCRIPTOR, 64),
    );
    // USB DFU 1.1 runtime interface: `dfu-util -e` (detach) or the vendor command ENTER_DFU reboots into the
    // bootloader's DFU mode, where `dfu-util -D <image>` writes a signed image
    static DFU: StaticCell<DfuState<EnterDfu>> = StaticCell::new();
    let dfu = DFU.init(DfuState::new(
        EnterDfu { flash },
        DfuAttributes::CAN_DOWNLOAD | DfuAttributes::WILL_DETACH,
        Duration::from_millis(2500),
    ));
    app_mode::usb_dfu(&mut builder, dfu, |_| {});
    let usb = builder.build();

    static PHY: StaticCell<[u8; 1 + MAX_PACKET]> = StaticCell::new();
    spawner.spawn(usb_task(usb).unwrap());
    spawner.spawn(keyboard_task(kb).unwrap());
    spawner.spawn(consumer_task(consumer).unwrap());
    spawner.spawn(mouse_task(mouse).unwrap());
    spawner.spawn(gamepad_task(pad).unwrap());
    spawner.spawn(vendor_task(vendor, flash).unwrap());
    spawner.spawn(panel_task(led, button, flash).unwrap());
    spawner.spawn(healthy_task(flash).unwrap());
    spawner.spawn(
        radio_task(
            Phy::new(PHY.init([0; 1 + MAX_PACKET])),
            Rng::new_blocking(p.RNG),
        )
        .unwrap(),
    );
}

/// A queue that is full (the host does not poll) loses its oldest: the newest state matters.
fn push<T, const N: usize>(q: &Channel<ThreadModeRawMutex, T, N>, mut v: T) {
    while let Err(embassy_sync::channel::TrySendError::Full(back)) = q.try_send(v) {
        let _ = q.try_receive();
        v = back;
    }
}

fn route(r: Report) {
    match r {
        Report::Keyboard(r) => push(&KEYBOARD, r),
        Report::Consumer(r) => push(&CONSUMER, r),
        Report::Mouse(r) => push(&MOUSE, r),
        Report::Gamepad(r) => GAMEPAD.signal(r.to_bytes()),
    }
    WAKE.signal(());
}

fn release_all() {
    radio_link::report::all_up().into_iter().for_each(route);
}

#[embassy_executor::task]
async fn radio_task(mut phy: Phy, mut rng: Rng<'static, embassy_nrf::mode::Blocking>) -> ! {
    loop {
        REKEY.reset();
        let Some(key) = settings().key else {
            LINKED.store(false, Ordering::Relaxed);
            REKEY.wait().await;
            continue;
        };
        phy.configure(radio_address(&key));
        let mut dongle = Dongle::new(key);
        while !REKEY.signaled() {
            // At start, and when alone for long: measure every channel and pick the quietest (`radio_link::channels`).
            // The radio is deaf for about 120 ms; the USB tasks get a turn between channels.
            if dongle.wants_scan(Instant::now().as_millis() as u32) {
                let mut scan = Scan::new();
                while let Some((ch, dwell)) = scan.next() {
                    scan.record(phy.energy(ch, dwell));
                    embassy_futures::yield_now().await;
                }
                dongle.apply_scan(scan.costs(), Instant::now().as_millis() as u32);
                continue;
            }
            let deadline = Instant::now() + Duration::from_millis(5);
            let packet = phy.receive(dongle.channel(), deadline).await;
            let now = Instant::now().as_millis() as u32;
            if let Some(p) = packet {
                dongle.set_leds(LEDS.load(Ordering::Relaxed));
                let reply = dongle.on_packet(p.bytes(), now, || {
                    let mut n = [0; NONCE_LEN];
                    rng.blocking_fill_bytes(&mut n);
                    n
                });
                if let Some(a) = reply.answer {
                    phy.answer(a.bytes());
                    // quiet for a while and just answered: the next packet is a keepalive away, so look at one more
                    // channel for `PROBE_US` (idle only; `Dongle::probe_request`)
                    let at = Instant::now().as_millis() as u32;
                    if let Some(ch) = dongle.probe_request(at) {
                        let r = phy.energy(ch, PROBE_US);
                        dongle.probe_done(ch, r, Instant::now().as_millis() as u32);
                    }
                }
                for e in reply.events.into_iter().flatten() {
                    match e {
                        Event::Connected => release_all(),
                        Event::Report(r) => route(r),
                    }
                }
            }
            dongle.tick(now).for_each(route);
            LINKED.store(dongle.linked(now), Ordering::Relaxed);
            // the USB tasks and the others get their turn even under a stream of packets
            embassy_futures::yield_now().await;
        }
    }
}

/// Writes the settings as the next record (`lykboard_nrf::store`).
fn save(flash: &mut Nvmc<'static>, s: &Settings) -> bool {
    lykboard_nrf::store::save_blocking(flash, s)
}

type Flash = &'static Mutex<ThreadModeRawMutex, core::cell::RefCell<&'static mut Nvmc<'static>>>;

fn set_key(flash: Flash, key: Option<[u8; 32]>) -> bool {
    let mut s = settings();
    s.key = key;
    SETTINGS.lock(|c| c.set(Some(s)));
    REKEY.signal(());
    release_all();
    flash.lock(|f| save(&mut f.borrow_mut(), &s))
}

#[embassy_executor::task]
async fn vendor_task(
    mut vendor: HidReaderWriter<'static, Driver, VENDOR_REPORT_LEN, VENDOR_REPORT_LEN>,
    flash: Flash,
) -> ! {
    let mut buf = [0u8; VENDOR_REPORT_LEN];
    loop {
        vendor.ready().await;
        if !matches!(vendor.read(&mut buf).await, Ok(n) if n > 0) || buf[0] < cmd::FIRST {
            continue;
        }
        let allowed = BUTTON_HELD.load(Ordering::Relaxed);
        let code = match Request::decode(&buf) {
            Some(Request::Status) => result::OK,
            Some(Request::SetKey(k)) => {
                if allowed || settings().key.is_none() {
                    if set_key(flash, Some(k)) {
                        result::OK
                    } else {
                        result::FLASH
                    }
                } else {
                    result::NEEDS_HAND
                }
            }
            Some(Request::Forget) => {
                if !allowed {
                    result::NEEDS_HAND
                } else if set_key(flash, None) {
                    result::OK
                } else {
                    result::FLASH
                }
            }
            _ => result::BAD_ARGUMENT,
        };
        // reboot into the bootloader's DFU mode after the answer is out
        let dfu = matches!(Request::decode(&buf), Some(Request::EnterDfu));
        let code = if dfu { result::OK } else { code };
        let status = DeviceStatus {
            mode: Mode::Dongle,
            link: Some(match settings().key {
                None => LinkState::NoKey,
                Some(_) if LINKED.load(Ordering::Relaxed) => LinkState::Connected,
                Some(_) => LinkState::Searching,
            }),
            fingerprint: settings().key.map_or([0; 4], |k| fingerprint(&k)),
            ..DeviceStatus::default()
        };
        let _ = vendor.write(&status.encode(buf[0], code)).await;
        if dfu {
            Timer::after_millis(50).await;
            enter_dfu(flash);
        }
    }
}

/// The next reset starts the bootloader's USB DFU mode: write the state word and reset.
fn enter_dfu(flash: Flash) -> ! {
    flash.lock(|f| {
        let _ = lykboard_nrf::boot::mark_dfu(&mut **f.borrow_mut());
    });
    cortex_m::peripheral::SCB::sys_reset()
}

struct EnterDfu {
    flash: Flash,
}

impl DfuHandler for EnterDfu {
    fn enter_dfu(&mut self) {
        enter_dfu(self.flash);
    }
}

/// Tells the bootloader this image runs: otherwise the next reset swaps the previous image back.
#[embassy_executor::task]
async fn healthy_task(flash: Flash) {
    Timer::after_secs(HEALTHY_AFTER_S).await;
    flash.lock(|f| {
        let _ = lykboard_nrf::boot::mark_booted(&mut **f.borrow_mut());
    });
}

/// The LED and the button.
#[embassy_executor::task]
async fn panel_task(mut led: Output<'static>, button: Input<'static>, flash: Flash) -> ! {
    let (mut held, mut linked, mut lit_until, mut n) = (0u32, false, 0u32, 0u32);
    loop {
        Timer::after_millis(50).await;
        n = n.wrapping_add(1);
        let down = button.is_low();
        BUTTON_HELD.store(down, Ordering::Relaxed);
        held = if down { held.saturating_add(1) } else { 0 };
        if held == 100 {
            set_key(flash, None);
        }
        let now = LINKED.load(Ordering::Relaxed);
        if now && !linked {
            lit_until = n.wrapping_add(20);
        }
        linked = now;
        let on = if settings().key.is_none() {
            n % 6 < 3
        } else {
            lit_until.wrapping_sub(n) <= 20 && lit_until != 0
        };
        led.set_level(if on { Level::High } else { Level::Low });
    }
}

struct KeyboardRequests;

impl RequestHandler for KeyboardRequests {
    fn get_protocol(&self) -> HidProtocolMode {
        if BOOT_PROTOCOL.load(Ordering::Relaxed) {
            HidProtocolMode::Boot
        } else {
            HidProtocolMode::Report
        }
    }

    fn set_protocol(&mut self, protocol: HidProtocolMode) -> OutResponse {
        BOOT_PROTOCOL.store(protocol == HidProtocolMode::Boot, Ordering::Relaxed);
        OutResponse::Accepted
    }

    fn set_report(&mut self, _id: ReportId, data: &[u8]) -> OutResponse {
        if let Some(&leds) = data.first() {
            LEDS.store(leds, Ordering::Relaxed);
        }
        OutResponse::Accepted
    }
}

#[embassy_executor::task]
async fn usb_task(mut usb: UsbDevice<'static, Driver>) -> ! {
    loop {
        usb.run_until_suspend().await;
        BOOT_PROTOCOL.store(false, Ordering::Relaxed);
        WAKE.reset();
        loop {
            match select(usb.wait_resume(), WAKE.wait()).await {
                Either::First(()) => break,
                Either::Second(()) => {
                    if usb.remote_wakeup().await.is_ok() {
                        break;
                    }
                }
            }
        }
    }
}

#[embassy_executor::task]
async fn keyboard_task(mut w: HidWriter<'static, Driver, NKRO_REPORT_LEN>) -> ! {
    loop {
        w.ready().await;
        let r = KEYBOARD.receive().await;
        let _ = if BOOT_PROTOCOL.load(Ordering::Relaxed) {
            w.write(&r.to_boot().0).await
        } else {
            w.write(&r.0).await
        };
    }
}

#[embassy_executor::task]
async fn consumer_task(mut w: HidWriter<'static, Driver, CONSUMER_REPORT_LEN>) -> ! {
    loop {
        w.ready().await;
        let r = CONSUMER.receive().await;
        let _ = w.write(&r.0).await;
    }
}

#[embassy_executor::task]
async fn mouse_task(mut w: HidWriter<'static, Driver, MOUSE_REPORT_LEN>) -> ! {
    loop {
        w.ready().await;
        let r = MOUSE.receive().await;
        let _ = w.write(&r.to_bytes()).await;
    }
}

#[embassy_executor::task]
async fn gamepad_task(mut w: HidWriter<'static, Driver, GAMEPAD_REPORT_LEN>) -> ! {
    loop {
        w.ready().await;
        let r = GAMEPAD.wait().await;
        let _ = w.write(&r).await;
    }
}
