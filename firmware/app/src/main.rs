//! steno-board keyboard firmware (STM32F723VE, embassy).
//!
//! Tasks:
//! - `scan_task`: every 125 us, scan all keys (ADC1-3 + DMA, see `scan`), filter, calibrate, run the profile engine
//!   (rapid trigger per key, SOCD per pair; pending profile switches and live edits are applied at the start of
//!   the engine call, between scans), update the keyboard state and publish the reports when they change.
//! - `hid_task`: sends the NKRO (or boot-protocol) keyboard report and the consumer report over USB HS
//!   (bInterval 1 = 125 us = 8 kHz).
//! - `vendor_task`: answers the `calib` host tool (and keymux) on the vendor HID interface: calibration, status, reset,
//!   profiles and SOCD (RAM only, except `SaveProfile`, which writes the profile page in flash sector 7).
//! - `usb_task`: runs the USB device, which also carries a DFU runtime interface: `dfu-util -e` (or the Fn+B key)
//!   reboots into the DFU bootloader.
//!
//! Nothing here has run on hardware yet; see firmware/README.md for the hardware gate.

#![no_std]
#![no_main]
// Same pedantic opt-outs as common/src/lib.rs.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::float_cmp,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::map_unwrap_or,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::redundant_closure_for_method_calls,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self,
    // embassy tasks run on the single-core thread-mode executor; their futures never cross threads
    clippy::future_not_send
)]

mod scan;
mod store;

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use embassy_executor::Spawner;
use embassy_futures::select::{Either, select};
use embassy_stm32::bind_interrupts;
use embassy_stm32::flash::Flash;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Ticker, Timer};
use embassy_usb::class::dfu::app_mode::{self, DfuState};
use embassy_usb::class::dfu::consts::DfuAttributes;
use embassy_usb::class::hid::{
    self, HidBootProtocol, HidProtocolMode, HidReaderWriter, HidSubclass, HidWriter, ReportId,
    RequestHandler,
};
use embassy_usb::control::OutResponse;
use embassy_usb::{Builder, UsbDevice};
use panic_halt as _;
use static_cell::StaticCell;
use steno_board::boot_request::reboot_into_bootloader;
use steno_board::usb::{Driver, InterruptHandler};
use steno_common::calib::{
    CalError, CalPage, Calibration, Calibrator, KeyCalibration, PAGE_BYTES, PageError, Phase,
};
use steno_common::engine::{Engine, KeyTarget};
use steno_common::filter::Ema;
use steno_common::hid::{
    CONSUMER_REPORT_DESCRIPTOR, CONSUMER_REPORT_LEN, ConsumerReport, NKRO_REPORT_DESCRIPTOR,
    NKRO_REPORT_LEN, VENDOR_REPORT_DESCRIPTOR, VENDOR_REPORT_LEN,
};
use steno_common::keymap::{Keyboard, Reports};
use steno_common::keytable::{MUX_CHANNELS, NUM_KEYS, NUM_MUX, TABLE_HASH};
use steno_common::profile::{self, PAGE_BYTES as PROFILE_PAGE_BYTES, ProfileSet};
use steno_common::protocol::{
    self, Info, KEYS_PER_PROFILE_READ, KEYS_PER_STATUS, KeyStatus, Progress, ProfileInfo, Request,
    Response, Status, flag, profile_error_status,
};
use steno_common::scan::{Grid, keys_from_grid};
use steno_common::settings::{BOOT_REST_SAMPLES, CAL_REST_SAMPLES, CROSSTALK_K_Q16, FILTER_SHIFT};
use steno_common::socd::MAX_SOCD_PAIRS;
use steno_common::timing::{REPORT_PERIOD_NS, full_scan_ns};
use steno_common::{clocks, usb_ids};

bind_interrupts!(struct Irqs {
    OTG_HS => InterruptHandler;
});

const VERSION: &str = env!("STENO_FW_VERSION");
/// Calibration is abandoned after this long without a request from the host tool.
const CAL_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// State shared between the scan task and the vendor task.
struct Shared {
    cal: Calibration,
    calibrator: Calibrator,
    boot_rest: [u16; NUM_KEYS],
    raw: [u16; NUM_KEYS],
    distance: [u16; NUM_KEYS],
    pressed: [bool; NUM_KEYS],
    /// Active profile, every slot (RAM copy) and the per-key rapid trigger and SOCD state.
    engine: Engine,
    /// Slot the stored page boots into (the typing default if there is no valid page).
    boot_slot: u8,
    /// `profile::page_error_code` of the page read at power-up (0 = loaded).
    profile_page_error: u8,
}

static SHARED: Mutex<CriticalSectionRawMutex, RefCell<Option<Shared>>> =
    Mutex::new(RefCell::new(None));
static REPORTS: Signal<CriticalSectionRawMutex, Reports> = Signal::new();
static BOOT_PROTOCOL: AtomicBool = AtomicBool::new(false);
static SCAN_NS: AtomicU32 = AtomicU32::new(0);
static SCAN_ERRORS: AtomicU32 = AtomicU32::new(0);

fn with_shared<R>(f: impl FnOnce(&mut Shared) -> R) -> R {
    SHARED.lock(|s| {
        f(s.borrow_mut()
            .as_mut()
            .expect("shared state initialised in main"))
    })
}

type UsbDriver = Driver<'static>;

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let p = embassy_stm32::init(steno_board::clocks::config());

    // Cycle counter for measuring the scan time (reported by `calib info`).
    let mut cp = cortex_m::Peripherals::take().expect("core peripherals");
    cp.DCB.enable_trace();
    cp.DWT.enable_cycle_counter();

    let mut scanner = scan::Scanner::new(p.ADC1, p.ADC2, p.ADC3, p.DMA2);
    let mut store = store::Store::new(Flash::new_blocking(p.FLASH));

    // Rest levels at power-up (keys untouched), used when there is no valid calibration page.
    let mut sum = [0u32; NUM_KEYS];
    let mut keys = [0u16; NUM_KEYS];
    let mut good = 0u32;
    let mut grid: Grid = [[0; MUX_CHANNELS]; NUM_MUX];
    for _ in 0..BOOT_REST_SAMPLES {
        Timer::after_micros(125).await;
        match scanner.scan(&mut grid) {
            Ok(()) => {
                keys_from_grid(&grid, CROSSTALK_K_Q16, &mut keys);
                sum.iter_mut()
                    .zip(keys.iter())
                    .for_each(|(s, &k)| *s += k as u32);
                good += 1;
            }
            Err(_) => scanner.recover(),
        }
    }
    let boot_rest: [u16; NUM_KEYS] =
        core::array::from_fn(|i| sum[i].checked_div(good).map_or(2048, |v| v as u16));

    let mut page = [0u8; PAGE_BYTES];
    store.read(&mut page);
    let cal = Calibration::load(&page, &boot_rest);

    // Profiles: the saved page if it is valid, otherwise the typing defaults (every slot at its named default).
    let mut profile_page = [0u8; PROFILE_PAGE_BYTES];
    store.read_profiles(&mut profile_page);
    let (set, profile_page_error) = match ProfileSet::deserialize(&profile_page) {
        Ok(set) => (set, profile::page_error_code(None)),
        Err(e) => (ProfileSet::defaults(), profile::page_error_code(Some(e))),
    };
    let boot_slot = set.boot_slot;
    SHARED.lock(|s| {
        s.replace(Some(Shared {
            cal,
            calibrator: Calibrator::new(),
            boot_rest,
            raw: boot_rest,
            distance: [0; NUM_KEYS],
            pressed: [false; NUM_KEYS],
            engine: Engine::new(set),
            boot_slot,
            profile_page_error,
        }))
    });

    // USB: keyboard (boot subclass, NKRO report protocol), consumer control, vendor HID, DFU runtime.
    static EP_OUT_BUF: StaticCell<[u8; 256]> = StaticCell::new();
    let driver = Driver::new(p.USB_OTG_HS, Irqs, EP_OUT_BUF.init([0; 256]));

    let mut config = embassy_usb::Config::new(usb_ids::VID, usb_ids::PID_APP);
    config.manufacturer = Some(usb_ids::MANUFACTURER);
    config.product = Some(usb_ids::PRODUCT_APP);
    config.serial_number = Some(VERSION);
    config.max_power = 500;
    config.device_class = 0;
    config.device_sub_class = 0;
    config.device_protocol = 0;
    config.composite_with_iads = false;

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

    static KB_STATE: StaticCell<hid::State> = StaticCell::new();
    static KB_HANDLER: StaticCell<KeyboardRequests> = StaticCell::new();
    let kb = HidWriter::<_, NKRO_REPORT_LEN>::new(
        &mut builder,
        KB_STATE.init(hid::State::new()),
        hid::Config {
            report_descriptor: NKRO_REPORT_DESCRIPTOR,
            request_handler: Some(KB_HANDLER.init(KeyboardRequests)),
            poll_ms: 1, // raw bInterval: 1 at high speed = 2^(1-1) microframes = 125 us
            max_packet_size: 64,
            hid_subclass: HidSubclass::Boot,
            hid_boot_protocol: HidBootProtocol::Keyboard,
        },
    );

    static CC_STATE: StaticCell<hid::State> = StaticCell::new();
    let consumer = HidWriter::<_, CONSUMER_REPORT_LEN>::new(
        &mut builder,
        CC_STATE.init(hid::State::new()),
        hid::Config {
            report_descriptor: CONSUMER_REPORT_DESCRIPTOR,
            request_handler: None,
            poll_ms: 1,
            max_packet_size: 8,
            hid_subclass: HidSubclass::No,
            hid_boot_protocol: HidBootProtocol::None,
        },
    );

    static VENDOR_STATE: StaticCell<hid::State> = StaticCell::new();
    let vendor = HidReaderWriter::<_, VENDOR_REPORT_LEN, VENDOR_REPORT_LEN>::new(
        &mut builder,
        VENDOR_STATE.init(hid::State::new()),
        hid::Config {
            report_descriptor: VENDOR_REPORT_DESCRIPTOR,
            request_handler: None,
            poll_ms: 4, // 2^(4-1) microframes = 1 ms
            max_packet_size: 64,
            hid_subclass: HidSubclass::No,
            hid_boot_protocol: HidBootProtocol::None,
        },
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

    let usb = builder.build();

    spawner.spawn(usb_task(usb).unwrap());
    spawner.spawn(hid_task(kb, consumer).unwrap());
    spawner.spawn(vendor_task(vendor, store).unwrap());
    spawner.spawn(scan_task(scanner).unwrap());
}

/// DFU runtime: on DETACH, reboot into the bootloader (bitWillDetach: no USB reset needed from the host).
struct DetachToBootloader;

impl app_mode::Handler for DetachToBootloader {
    fn enter_dfu(&mut self) {
        reboot_into_bootloader();
    }
}

/// Keyboard interface control requests: boot/report protocol switch, LED output reports (ignored: no LEDs).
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

    fn set_report(&mut self, _id: ReportId, _data: &[u8]) -> OutResponse {
        OutResponse::Accepted
    }
}

#[embassy_executor::task]
async fn usb_task(mut usb: UsbDevice<'static, UsbDriver>) -> ! {
    usb.run().await
}

#[embassy_executor::task]
async fn hid_task(
    mut kb: HidWriter<'static, UsbDriver, NKRO_REPORT_LEN>,
    mut consumer: HidWriter<'static, UsbDriver, CONSUMER_REPORT_LEN>,
) -> ! {
    let mut last_consumer = ConsumerReport::default();
    loop {
        kb.ready().await;
        let r = REPORTS.wait().await;
        if r.bootloader {
            // Let the host see every key released before the device disappears.
            let empty = Reports::default();
            let _ = kb.write(&empty.keyboard.0).await;
            let _ = consumer.write(&empty.consumer.0).await;
            Timer::after_millis(20).await;
            reboot_into_bootloader();
        }
        let _ = if BOOT_PROTOCOL.load(Ordering::Relaxed) {
            kb.write(&r.keyboard.to_boot().0).await
        } else {
            kb.write(&r.keyboard.0).await
        };
        if r.consumer != last_consumer {
            let _ = consumer.write(&r.consumer.0).await;
            last_consumer = r.consumer;
        }
    }
}

#[embassy_executor::task]
async fn scan_task(mut scanner: scan::Scanner) -> ! {
    let mut ema = [Ema::new(); NUM_KEYS];
    let mut kb = Keyboard::new();
    let mut keys = [0u16; NUM_KEYS];
    let mut grid: Grid = [[0; MUX_CHANNELS]; NUM_MUX];
    let mut last = Reports::default();
    let mut ticker = Ticker::every(Duration::from_micros((REPORT_PERIOD_NS / 1000) as u64));
    loop {
        ticker.next().await;
        let t0 = cortex_m::peripheral::DWT::cycle_count();
        if scanner.scan(&mut grid).is_err() {
            SCAN_ERRORS.fetch_add(1, Ordering::Relaxed);
            scanner.recover();
            continue;
        }
        keys_from_grid(&grid, CROSSTALK_K_Q16, &mut keys);
        let cycles = cortex_m::peripheral::DWT::cycle_count().wrapping_sub(t0);
        SCAN_NS.store(
            (cycles as u64 * 1_000_000_000 / clocks::SYSCLK_HZ as u64) as u32,
            Ordering::Relaxed,
        );

        let calibrating = with_shared(|s| {
            s.calibrator.feed(&keys);
            let mut depths = [0u16; NUM_KEYS];
            for i in 0..NUM_KEYS {
                let filtered = ema[i].update(keys[i], FILTER_SHIFT);
                depths[i] = s.cal.keys[i].distance(filtered);
                s.raw[i] = keys[i];
                s.distance[i] = depths[i];
            }
            // Pending profile switches and live edits take effect here, between scans, never in the middle of one;
            // then rapid trigger per key and SOCD per pair give the keys that are down.
            let down = *s.engine.process(&depths);
            for (i, &d) in down.iter().enumerate() {
                if d != kb.is_pressed(i) {
                    if d {
                        kb.press(i);
                    } else {
                        kb.release(i);
                    }
                }
                s.pressed[i] = kb.is_pressed(i);
            }
            matches!(
                s.calibrator.phase(),
                Phase::Rest | Phase::RestDone | Phase::Press
            )
        });

        // Calibration presses every key: type nothing while it runs.
        let r = if calibrating {
            Reports::default()
        } else {
            kb.reports()
        };
        if r != last {
            REPORTS.signal(r);
            last = r;
        }
    }
}

#[embassy_executor::task]
async fn vendor_task(
    rw: HidReaderWriter<'static, UsbDriver, VENDOR_REPORT_LEN, VENDOR_REPORT_LEN>,
    mut store: store::Store,
) -> ! {
    let (mut reader, mut writer) = rw.split();
    let mut buf = [0u8; VENDOR_REPORT_LEN];
    loop {
        // The calib tool polls every few hundred ms while calibrating. If it goes quiet (killed, unplugged
        // cable), abort, so the board does not stay mute (it types nothing during calibration).
        match select(reader.read(&mut buf), Timer::after(CAL_IDLE_TIMEOUT)).await {
            Either::First(Ok(n)) if n > 0 => {}
            Either::First(_) => {
                reader.ready().await;
                continue;
            }
            Either::Second(()) => {
                with_shared(|s| {
                    if s.calibrator.phase() != Phase::Idle {
                        s.calibrator.abort();
                    }
                });
                continue;
            }
        }
        let req = match Request::decode_checked(&buf) {
            Ok(req) => req,
            Err(status) => {
                let _ = writer.write(&ack(buf[0], status, 0).encode()).await;
                continue;
            }
        };
        let resp = handle(req, &mut store);
        let _ = writer.write(&resp.encode()).await;
        if req == Request::Bootloader {
            Timer::after_millis(50).await;
            reboot_into_bootloader();
        }
    }
}

const fn ack(cmd: u8, status: Status, detail: u16) -> Response {
    Response::Ack {
        cmd,
        status,
        detail,
    }
}

fn handle(req: Request, store: &mut store::Store) -> Response {
    use protocol::cmd;
    match req {
        Request::Info => {
            let mut version = [0u8; 24];
            let v = VERSION.as_bytes();
            let n = v.len().min(version.len());
            version[..n].copy_from_slice(&v[..n]);
            // The per-key settings are in the profile; show key 0 of the active slot (all keys are equal unless
            // edited, and `steno-calib profile get` shows every key).
            let (page_error, k0) = with_shared(|s| {
                (
                    protocol::page_error_code(s.cal.page_error),
                    s.engine
                        .slot(s.engine.active_slot())
                        .map_or_else(profile::KeyParams::typing, |p| p.keys[0]),
                )
            });
            Response::Info(Info {
                protocol: protocol::PROTOCOL_VERSION,
                num_keys: NUM_KEYS as u8,
                num_mux: NUM_MUX as u8,
                table_hash: TABLE_HASH,
                page_error,
                scan_ns_calc: full_scan_ns(),
                scan_ns_measured: SCAN_NS.load(Ordering::Relaxed),
                actuation: k0.actuation,
                rt_press: k0.rt_press,
                rt_release: k0.rt_release,
                rapid_trigger: k0.rapid_trigger,
                version,
            })
        }
        Request::KeyStatus { first } => {
            let first = first as usize;
            if first >= NUM_KEYS {
                return ack(cmd::KEY_STATUS, Status::BadArgument, 0);
            }
            let count = (NUM_KEYS - first).min(KEYS_PER_STATUS);
            let mut keys = [KeyStatus::default(); KEYS_PER_STATUS];
            with_shared(|s| {
                for (n, k) in keys.iter_mut().take(count).enumerate() {
                    let i = first + n;
                    let mut flags = if s.pressed[i] { flag::PRESSED } else { 0 };
                    let (rest, bottom, noise) = match s.cal.keys[i] {
                        KeyCalibration::Calibrated(c) => {
                            flags |= flag::CALIBRATED;
                            if c.clipping() {
                                flags |= flag::CLIPPING;
                            }
                            if c.noisy() {
                                flags |= flag::NOISY;
                            }
                            (c.rest, c.bottom, c.noise)
                        }
                        KeyCalibration::Fallback { rest } => (rest, 0, 0),
                    };
                    *k = KeyStatus {
                        raw: s.raw[i],
                        distance: s.distance[i],
                        rest,
                        bottom,
                        noise,
                        flags,
                    };
                }
            });
            Response::KeyStatus {
                first: first as u8,
                count: count as u8,
                keys,
            }
        }
        Request::CalRest => {
            with_shared(|s| s.calibrator.start_rest(CAL_REST_SAMPLES));
            ack(cmd::CAL_REST, Status::Ok, 0)
        }
        Request::CalPress => match with_shared(|s| s.calibrator.start_press()) {
            Ok(()) => ack(cmd::CAL_PRESS, Status::Ok, 0),
            Err(_) => ack(cmd::CAL_PRESS, Status::WrongPhase, 0),
        },
        Request::CalProgress => with_shared(|s| {
            let mut done = [0u8; protocol::BITMAP_BYTES];
            for k in 0..NUM_KEYS {
                if s.calibrator.key_done(k) {
                    done[k / 8] |= 1 << (k % 8);
                }
            }
            Response::Progress(Progress {
                phase: s.calibrator.phase(),
                rest_samples: s.calibrator.rest_samples(),
                rest_target: s.calibrator.rest_target(),
                keys_done: s.calibrator.keys_done() as u8,
                done,
            })
        }),
        Request::CalSave => {
            let page: Result<CalPage, CalError> = with_shared(|s| s.calibrator.finish());
            match page {
                Err(CalError::WrongPhase) => ack(cmd::CAL_SAVE, Status::WrongPhase, 0),
                Err(CalError::KeysMissing { first, .. }) => {
                    ack(cmd::CAL_SAVE, Status::KeysMissing, first as u16)
                }
                Ok(page) => {
                    let stored = store.write(&page).is_ok();
                    with_shared(|s| {
                        if stored {
                            s.cal = Calibration::from_page(&page);
                        }
                        s.calibrator.abort();
                    });
                    ack(
                        cmd::CAL_SAVE,
                        if stored {
                            Status::Ok
                        } else {
                            Status::FlashError
                        },
                        0,
                    )
                }
            }
        }
        Request::CalAbort => {
            with_shared(|s| s.calibrator.abort());
            ack(cmd::CAL_ABORT, Status::Ok, 0)
        }
        Request::CalReset => match store.erase() {
            Ok(()) => {
                with_shared(|s| {
                    s.cal = Calibration::fallback(&s.boot_rest, PageError::Erased);
                    s.calibrator.abort();
                });
                ack(cmd::CAL_RESET, Status::Ok, 0)
            }
            Err(_) => ack(cmd::CAL_RESET, Status::FlashError, 0),
        },
        Request::Bootloader => ack(cmd::BOOTLOADER, Status::Ok, 0),
        Request::ProfileInfo => with_shared(|s| {
            Response::ProfileInfo(ProfileInfo {
                protocol: protocol::PROTOCOL_VERSION,
                slots: profile::NUM_SLOTS as u8,
                active: s.engine.active_slot() as u8,
                boot: s.boot_slot,
                num_keys: NUM_KEYS as u8,
                max_pairs: MAX_SOCD_PAIRS as u8,
                page_error: s.profile_page_error,
                key_params_len: profile::KEY_PARAMS_LEN as u8,
            })
        }),
        Request::ActivateProfile { slot } => {
            let r = with_shared(|s| s.engine.activate(slot as usize));
            profile_ack(cmd::ACTIVATE_PROFILE, r.map(|()| 0))
        }
        Request::GetProfile { slot, first } => with_shared(|s| {
            let Some(p) = s.engine.slot(slot as usize) else {
                return ack(cmd::GET_PROFILE, Status::BadSlot, 0);
            };
            let first = first as usize;
            if first >= NUM_KEYS {
                return ack(cmd::GET_PROFILE, Status::BadKey, first as u16);
            }
            let count = (NUM_KEYS - first).min(KEYS_PER_PROFILE_READ);
            let mut keys = [profile::KeyParams::typing(); KEYS_PER_PROFILE_READ];
            keys[..count].copy_from_slice(&p.keys[first..first + count]);
            Response::ProfileKeys {
                slot,
                first: first as u8,
                count: count as u8,
                keys,
            }
        }),
        Request::GetSocd { slot, pair } => with_shared(|s| {
            match s
                .engine
                .slot(slot as usize)
                .and_then(|p| p.socd.get(pair as usize))
            {
                Some(&cfg) => Response::Socd { slot, pair, cfg },
                None => ack(cmd::GET_SOCD, Status::BadPair, 0),
            }
        }),
        Request::SetKeyParams {
            slot,
            mask,
            target,
            params,
        } => {
            let mut idx = [0usize; NUM_KEYS];
            let n = target.indices(&mut idx);
            let r = with_shared(|s| {
                s.engine
                    .set_key_params(slot as usize, mask, KeyTarget::List(&idx[..n]), &params)
            });
            profile_ack(cmd::SET_KEY_PARAMS, r.map(|changed| changed as u16))
        }
        Request::SetSocd { slot, pair, cfg } => {
            let r = with_shared(|s| s.engine.set_socd(slot as usize, pair as usize, cfg));
            profile_ack(cmd::SET_SOCD, r.map(|()| 0))
        }
        Request::SaveProfile { slot } => save_profile(slot as usize, store),
        Request::LoadDefaults { slot } => {
            let r = with_shared(|s| s.engine.load_defaults(slot as usize));
            profile_ack(cmd::LOAD_DEFAULTS, r.map(|()| 0))
        }
    }
}

const fn profile_ack(c: u8, r: Result<u16, profile::ProfileError>) -> Response {
    match r {
        Ok(detail) => ack(c, Status::Ok, detail),
        Err(e) => {
            let (status, detail) = profile_error_status(e);
            ack(c, status, detail)
        }
    }
}

/// The only place the profile page is written: slot `slot` as it is in RAM now, the other slots as they are stored
/// (or their defaults if nothing valid is stored), booting into the slot that is active now.
fn save_profile(slot: usize, store: &mut store::Store) -> Response {
    let (live, active) = with_shared(|s| (s.engine.slot(slot).copied(), s.engine.active_slot()));
    let Some(live) = live else {
        return ack(protocol::cmd::SAVE_PROFILE, Status::BadSlot, 0);
    };
    let mut page = [0u8; PROFILE_PAGE_BYTES];
    store.read_profiles(&mut page);
    let base = ProfileSet::deserialize(&page).unwrap_or_default();
    let set = match ProfileSet::saved(base, slot, &live, active) {
        Ok(set) => set,
        Err(e) => {
            let (status, detail) = profile_error_status(e);
            return ack(protocol::cmd::SAVE_PROFILE, status, detail);
        }
    };
    if store.write_profiles(&set).is_err() {
        return ack(protocol::cmd::SAVE_PROFILE, Status::FlashError, 0);
    }
    with_shared(|s| {
        s.boot_slot = set.boot_slot;
        s.profile_page_error = profile::page_error_code(None);
    });
    ack(protocol::cmd::SAVE_PROFILE, Status::Ok, 0)
}
