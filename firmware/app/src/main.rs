//! lykboard keyboard firmware (STM32F723VE, embassy).
//!
//! Tasks:
//! - `scan_task`: every 125 us, scan all keys (ADC1-3 + DMA, see `scan`), filter, calibrate, run the profile engine
//!   (rapid trigger per key, SOCD per pair; pending profile switches and live edits are applied at the start of
//!   the engine call, between scans), update the keyboard state and publish the reports when they change.
//! - `hid_task`: sends the NKRO (or boot-protocol) keyboard report over USB HS (bInterval 1 = 125 us = 8 kHz);
//!   `consumer_task` sends the consumer report on its own interface, so a host that never polls it cannot stall keys.
//! - `vendor_task`: answers the `calib` host tool (and keymux) on the vendor HID interface: calibration, status, reset,
//!   profiles, SOCD, keymaps (RAM only, except `SaveProfile`, `CalSave` and `CalReset`, which write the settings
//!   store in flash sectors 2-3), and sends the board's events (profile switches, command keys, raw-key handover);
//!   the steno / tag-team range 0x80-0xBF (protocol 6) goes to `steno.rs`.
//! - `plover_task`: Plover HID reports (`steno_common::plover`), one per change of the steno keys, queued in order; a
//!   host that never reads the interface cannot stall it (a write that takes more than 20 ms makes the history stale).
//! - `usb_task`: runs the USB device, which also carries a DFU runtime interface: `dfu-util -e` (or the Fn+B key)
//!   reboots into the DFU bootloader. While the bus is suspended a key press requests a remote wakeup.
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

mod autocal;
mod diag;
mod hot;
mod itcm;
mod leds;
mod sampler;
mod scan;
mod sof;
mod sram;
mod steno;

/// The key printed as Space: part of a steno chord, the Fn + Space gesture does not take it back.
#[cfg(not(feature = "wireless"))]
const SPACE_KEY: usize = match steno_common::keytable::key_index(steno_common::rawgesture::SPACE_ID)
{
    Some(k) => k,
    None => panic!("no Space key in pcb/layout.json"),
};
mod store;
/// The WASD fast path: with the scan's lock on the host's frames, and its switches, which are the wireless board's
/// vendor commands. Without either there is only this.
#[cfg(all(feature = "sof_follow", feature = "wireless"))]
mod wasd;
#[cfg(not(all(feature = "sof_follow", feature = "wireless")))]
#[path = "wasd_off.rs"]
mod wasd;
#[cfg(feature = "wireless")]
mod wireless;

use core::cell::{Cell, RefCell};
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use embassy_executor::Spawner;
use embassy_futures::select::{Either, select};
use embassy_futures::select::{Either4, select4};
use embassy_stm32::bind_interrupts;
use embassy_stm32::flash::Flash;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, ThreadModeRawMutex};
use embassy_sync::channel::Channel;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use embassy_usb::class::dfu::app_mode;
use embassy_usb::class::dfu::consts::DfuAttributes;
use embassy_usb::class::hid::{self, HidBootProtocol, HidReaderWriter, HidSubclass, HidWriter};
use embassy_usb::{Builder, Handler, UsbDevice};
use lykboard_board::boot_request::reboot_into_bootloader;
use lykboard_board::usb::{Driver, InterruptHandler};
use lykboard_board::watchdog;
use static_cell::StaticCell;
use steno_common::calib::{
    CalError, CalPage, Calibration, Calibrator, KeyCalibration, PageError, Phase,
};
use steno_common::crash::HEALTHY_MS;
use steno_common::debug::DebugState;
use steno_common::diag::{pass_phase, rest_part, task};
use steno_common::early::{First, Gate};
use steno_common::extras::WasdMode;
use steno_common::fnlight::{self, FnLight};
use steno_common::frontend::{Frontend, Stepped};
use steno_common::gamepad::{GAMEPAD_REPORT_DESCRIPTOR, GAMEPAD_REPORT_LEN, GamepadReport};
use steno_common::health::{ScanHealth, ScanStep};
use steno_common::hid::{
    CONSUMER_REPORT_DESCRIPTOR, CONSUMER_REPORT_LEN, ConsumerReport, NKRO_REPORT_DESCRIPTOR,
    NKRO_REPORT_LEN, NkroReport, VENDOR_REPORT_DESCRIPTOR, VENDOR_REPORT_LEN,
};
use steno_common::keymap::{BoardEvent, Keyboard, Reports};
use steno_common::keymaps::{Keymap, KeymapSet};
use steno_common::keytable::{MUX_CHANNELS, NUM_KEYS, NUM_MUX, TABLE_HASH};
use steno_common::knob::{self, Knobs};
use steno_common::learn::Baseline;
use steno_common::modes::Change;
use steno_common::mouse::{MOUSE_REPORT_DESCRIPTOR, MOUSE_REPORT_LEN, MouseKeys, MouseReport};
use steno_common::plover::{
    self, REPORT_DESCRIPTOR as PLOVER_REPORT_DESCRIPTOR, REPORT_LEN as PLOVER_REPORT_LEN,
};
use steno_common::profile::{KeyParams, NUM_SLOTS, ProfileSet};
use steno_common::protocol::{
    self, Info, KEYS_PER_LEARN, KEYS_PER_STATUS, KeyStatus, LearnEntry, Progress, Request,
    Response, Status, flag, flag2,
};
use steno_common::protocol_keymap::{self as pk, Event};
use steno_common::protocol_knob as knobp;
use steno_common::protocol_led as ledp;
use steno_common::recovery::Detector;
use steno_common::rest::{Kept, Probe, Rest};
use steno_common::sampler::{Newest, Plan, Reader};
use steno_common::scan::{Grid, keys_from_grid, step_keys_of};
use steno_common::service::{Handled, ProfileService};
use steno_common::settings::{BOOT_REST_SAMPLES, CAL_REST_SAMPLES, CROSSTALK_K_Q16};
use steno_common::stream::{self, STREAM_REPORT_DESCRIPTOR, STREAM_REPORT_LEN};
use steno_common::suspend::{Policy, Suspend};
use steno_common::timing::{MsClock, REPORT_PERIOD_NS, full_scan_ns};
use steno_common::usbpower::Grant;
use steno_common::{clocks, usb_ids, usbkbd, winusb};
use steno_hands::scankeys::{DepthsRead, KeymapLayers};
use steno_leds::engine::Alert;

bind_interrupts!(struct Irqs {
    OTG_HS => InterruptHandler;
});

// The brown-out guard (`lykboard_board::pvd`, `steno_common::pvd`).
bind_interrupts!(struct PvdIrqs {
    PVD => lykboard_board::pvd::InterruptHandler;
});

#[cfg(feature = "wireless")]
bind_interrupts!(struct RadioIrqs {
    UART8 => embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::UART8>;
});

// The LED chain's SPI1 TX DMA (DMA2 stream 5); the scan's ADC streams 0 / 2 / 4 are polled and untouched. `DmaDone`
// first: it stamps the end of the transfer before embassy's handler clears the flag.
#[cfg(not(feature = "led-pe6"))]
bind_interrupts!(struct LedIrqs {
    DMA2_STREAM5 => lykboard_board::leds::DmaDone, embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH5>;
});
#[cfg(feature = "led-pe6")]
bind_interrupts!(struct LedIrqs {
    DMA2_STREAM1 => lykboard_board::leds::DmaDone, embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH1>;
});

const VERSION: &str = env!("STENO_FW_VERSION");
/// Calibration is abandoned after this long without a request from the host tool.
const CAL_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// The vendor task's beat (`vendor_tick`).
const VENDOR_TICK: Duration = Duration::from_secs(2);

/// State shared between the scan task and the vendor task.
struct Shared {
    cal: Calibration,
    /// Filter, calibrated depth and rest tracking per key, built from `cal` (rebuilt when it changes).
    front: Frontend,
    calibrator: Calibrator,
    boot_rest: [u16; NUM_KEYS],
    /// Rest noise (peak to peak) at power-up: with `boot_rest`, which keys may learn without a calibration.
    boot_noise: [u16; NUM_KEYS],
    raw: [u16; NUM_KEYS],
    distance: [u16; NUM_KEYS],
    pressed: [bool; NUM_KEYS],
    /// Some key of `pressed` is (kept with it: the scan asks on every pass, `autocal::on_scan`).
    any_pressed: bool,
    /// Profile slots (RAM copies), the active one, per-key rapid trigger and SOCD state, and the profile commands.
    profiles: ProfileService<&'static mut [Keymap; NUM_SLOTS]>,
    /// Read-only measurement mode (off at power-up); see `common/src/debug.rs`.
    debug: &'static mut DebugState,
    /// Depth stream (off at power-up): which scans become frames, and the frame counter.
    stream: stream::Pacer,
    stream_seq: u32,
    /// Keys down and what each latched, run on the active slot's keymap (`keyengine`).
    kb: Keyboard,
    /// The knobs' tunings and measured spring speeds (`protocol_knob` edits them, the store keeps them).
    knobs: knob::KnobSettings,
    /// The measured reference frame of every key (`steno_common::refs`): rest and held-down noise, spring speed. Rebuilt
    /// whenever the calibration or the spring speeds change; read by the depth-stroke engine.
    refs: steno_common::refs::Refs,
    /// Keys locked in or unlocked since the store was written (`autocal`).
    autocal: autocal::State,
}

/// Rebuilds `Shared::refs` from the calibration in use and the measured spring speeds.
fn refresh_refs(s: &mut Shared) {
    for i in 0..NUM_KEYS {
        s.refs[i] = steno_common::refs::KeyRefs::of(&s.cal.keys[i], s.knobs.speeds[i]);
    }
}

// Every task runs on the one thread-mode executor and no interrupt handler touches these, so thread-mode mutexes
// are enough: unlike a critical section they never mask interrupts (a scan's worth of engine work under a critical
// section would hold off the USB interrupt and the scan timer by tens of microseconds). They panic if ever used
// from an interrupt, which would be a bug.
// The state itself lives in a `StaticCell` (zero-initialised RAM); an `Option<Shared>` here would be a 34 KB
// initialised static, copied from flash at every boot.
static SHARED: Mutex<ThreadModeRawMutex, RefCell<Option<&'static mut Shared>>> =
    Mutex::new(RefCell::new(None));
/// Latest keyboard report (latest wins: a host poll sees the state, not the history).
///
/// Taken by `hid_task`, which runs on an executor of its own in an interrupt (`hid_exec`), so the report is in the
/// endpoint's FIFO a few microseconds after the pass signals it, whatever task has the CPU: hence the mutex.
static REPORTS: Signal<CriticalSectionRawMutex, Reports> = Signal::new();
/// Measurement mode: the reports `hid_task` has written (scan number, scan end, cycle counter at the write), for
/// the scan task to record (`debug_scan`): the measurement's state is thread mode's.
static REPORTS_WRITTEN: Channel<CriticalSectionRawMutex, (u32, u32, u32), 4> = Channel::new();
/// Latest consumer usage; its own task so a host that never polls that interface cannot block key reports.
static CONSUMER: Signal<ThreadModeRawMutex, ConsumerReport> = Signal::new();
/// Latest left stick (analog WASD). Only the newest matters: a stick is a state, not a stream of events.
/// Taken on the keyboard report's executor (`hid_exec`): the WASD fast path gives it from the scan timer's interrupt.
static GAMEPAD: Signal<CriticalSectionRawMutex, GamepadReport> = Signal::new();
/// Latest depth frame; a reader that is slower than the scan skips frames (the frame number shows it).
static STREAM: Signal<ThreadModeRawMutex, [u8; STREAM_REPORT_LEN]> = Signal::new();
/// Mouse motion not sent yet. Motion is relative, so unlike the other reports it must add up while the host is slow
/// to poll, never be overwritten: the scan task adds, the mouse task takes all of it.
static MOUSE_PENDING: Mutex<ThreadModeRawMutex, Cell<MouseReport>> =
    Mutex::new(Cell::new(MouseReport::ZERO));
static MOUSE_WAKE: Signal<ThreadModeRawMutex, ()> = Signal::new();
/// Plover HID reports (`steno_common::plover`), oldest first: unlike the other reports each one is a change the host
/// builds its strokes from, so they queue instead of overwriting each other.
static PLOVER: Channel<ThreadModeRawMutex, [u8; PLOVER_REPORT_LEN], 32> = Channel::new();
/// The bitmap of the newest report (the F7 has no 64-bit atomics).
static PLOVER_LATEST: Mutex<ThreadModeRawMutex, Cell<u64>> = Mutex::new(Cell::new(0));
/// The queue overflowed or a write timed out (nobody reads the interface): the history is stale, so the next report
/// sent is the state as it is now, which is all a host needs to be right again.
static PLOVER_STALE: AtomicBool = AtomicBool::new(false);
/// Events for the host (vendor interface, sent unasked). A full queue drops the newest: they are hints, the host can
/// always ask for the state.
static EVENTS: Channel<ThreadModeRawMutex, Event, 8> = Channel::new();
/// A key changed while the bus is suspended: ask the host to wake up (remote wakeup).
static WAKE: Signal<ThreadModeRawMutex, ()> = Signal::new();
static SUSPENDED: AtomicBool = AtomicBool::new(false);
/// USB suspend policy and wakeup bookkeeping (`steno_common::suspend`); thread mode only.
static SUSPEND: Mutex<ThreadModeRawMutex, Cell<Suspend>> =
    Mutex::new(Cell::new(Suspend::new(Policy::KeepSensors)));

fn with_suspend<R>(f: impl FnOnce(&mut Suspend) -> R) -> R {
    SUSPEND.lock(|c| {
        let mut s = c.get();
        let r = f(&mut s);
        c.set(s);
        r
    })
}
/// A USB reset or suspend clears dry mode (`steno_common::dry`): set by the bus handler, taken by the scan.
static DRY_CLEAR: AtomicBool = AtomicBool::new(false);
/// The configuration the host set (`usbpower::Grant`), 0 after a bus reset.
static USB_GRANT: AtomicU8 = AtomicU8::new(0);
/// A host has sent a SETUP since power-up (a charger never does).
static USB_HOST: AtomicBool = AtomicBool::new(false);

/// Every SETUP packet, before the USB stack handles it.
fn usb_setup(packet: [u8; 8]) {
    USB_HOST.store(true, Ordering::Relaxed);
    KEYBOARD.setup(packet);
    if let Some(g) = Grant::from_setup(packet) {
        USB_GRANT.store(g as u8, Ordering::Relaxed);
    }
    steno::usb_setup(packet);
}

/// The host reads 8-byte boot reports (a BIOS, a KVM switch; `steno_common::usbkbd`): the scan's BIOS mode too. Written by
/// [`KEYBOARD`] only, on USB events, so it stays false without a USB host.
static BOOT_PROTOCOL: AtomicBool = AtomicBool::new(false);
/// The keyboard interface's side of the host: the format it reads, its requests, the idle rate.
static KEYBOARD: usbkbd::Keyboard =
    usbkbd::Keyboard::new(usb_ids::IF_KEYBOARD, &BOOT_PROTOCOL, &steno::LEDS);
/// The USB device and its report tasks were started (USB 5 V at boot): `hid_task` is the one that takes `REPORTS`.
static USB_TASKS: AtomicBool = AtomicBool::new(false);
static SCAN_CYCLES: AtomicU32 = AtomicU32::new(0);
static SCAN_ERRORS: AtomicU32 = AtomicU32::new(0);
/// Mirror of `Shared::debug.enabled()`, so the scan and USB tasks pay one relaxed load when it is off.
static DEBUG_ON: AtomicBool = AtomicBool::new(false);
/// Scan number and end time of the report most recently handed to the USB task (debug mode only).
static REPORT_SEQ: AtomicU32 = AtomicU32::new(0);
static REPORT_END: AtomicU32 = AtomicU32::new(0);

/// A panic or a fault must not leave the keyboard frozen with keys held: count it and reset (the host sees the
/// device go and releases everything). After several in a row the bootloader stays in DFU mode.
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    watchdog::crash_reset(steno_common::diag::StopReason::PANIC)
}

#[cortex_m_rt::exception]
unsafe fn HardFault(_: &cortex_m_rt::ExceptionFrame) -> ! {
    watchdog::crash_reset(steno_common::diag::StopReason::FAULT)
}

/// Spawns a task named for the poll times (`Diag` page 5, `lykboard_board::tasktime`).
fn spawn_named<S>(spawner: Spawner, code: u8, token: embassy_executor::SpawnToken<S>) {
    #[cfg(feature = "tasktime")]
    lykboard_board::tasktime::name(token.id(), code);
    #[cfg(not(feature = "tasktime"))]
    let _ = code;
    spawner.spawn(token);
}

fn push_event(e: Event) {
    let _ = EVENTS.try_send(e);
}

/// Board time in milliseconds (embassy ticks are microseconds; it wraps). The scan has `pass_time`.
fn now_ms() -> u32 {
    let ms = Instant::now().as_millis() as u32;
    // the embassy clock stands still in Stop mode
    #[cfg(feature = "wireless")]
    let ms = ms.wrapping_add(wireless::slept_ms());
    ms
}

/// Counts the times another task than the scan may have changed the shared state (`with_shared`): what the scan's
/// rest passes look at to know that nothing was edited under them (`steno_common::rest::Probe::epoch`).
static SHARED_EPOCH: AtomicU32 = AtomicU32::new(0);

/// The bench switch (`radio_link::vendor::bench::FULL_PASSES`): no rest passes.
#[cfg_attr(not(feature = "wireless"), allow(clippy::missing_const_for_fn))]
fn rest_off() -> bool {
    #[cfg(feature = "wireless")]
    {
        wireless::full_passes()
    }
    #[cfg(not(feature = "wireless"))]
    {
        false
    }
}

/// The bench switch (`radio_link::vendor::bench::WALK_FIRST`): no key edge's report goes first
/// (`steno_common::early`).
#[cfg_attr(not(feature = "wireless"), allow(clippy::missing_const_for_fn))]
fn early_off() -> bool {
    #[cfg(feature = "wireless")]
    {
        wireless::walk_first()
    }
    #[cfg(not(feature = "wireless"))]
    {
        false
    }
}

/// The bench switch (`radio_link::vendor::bench::SOF_FOLLOW`): the timer's scan follows the host's frames
/// (`sof::follow`).
#[cfg(feature = "sof_follow")]
#[cfg_attr(not(feature = "wireless"), allow(clippy::missing_const_for_fn))]
fn sof_follow() -> bool {
    #[cfg(feature = "wireless")]
    {
        wireless::sof_follow()
    }
    #[cfg(not(feature = "wireless"))]
    {
        false
    }
}

/// The bench switch (`radio_link::vendor::bench::LEAD`): a moving key's newest reading decides
/// (`Frontend::set_lead`). Off unless set.
#[cfg_attr(not(feature = "wireless"), allow(clippy::missing_const_for_fn))]
fn lead_on() -> bool {
    #[cfg(feature = "wireless")]
    {
        wireless::lead()
    }
    #[cfg(not(feature = "wireless"))]
    {
        false
    }
}

/// The bench switch (`radio_link::vendor::bench::LOOP_SCAN`): the scan task's loop takes the samples, not the timer.
#[cfg_attr(not(feature = "wireless"), allow(clippy::missing_const_for_fn))]
fn loop_scan() -> bool {
    #[cfg(feature = "wireless")]
    {
        wireless::loop_scan()
    }
    #[cfg(not(feature = "wireless"))]
    {
        false
    }
}

/// The shared state, for every task but the scan: whatever `f` does, the scan's next pass runs in full.
fn with_shared<R>(f: impl FnOnce(&mut Shared) -> R) -> R {
    shared_touched();
    scan_shared(f)
}

/// Another task changed the shared state (or may have): the scan's next pass runs in full. `with_shared` says so by
/// itself; a request that turned out to change something says so after the fact (`handle`).
fn shared_touched() {
    // thread mode only, like the mutex: no other writer between the load and the store
    SHARED_EPOCH.store(
        SHARED_EPOCH.load(Ordering::Relaxed).wrapping_add(1),
        Ordering::Relaxed,
    );
}

/// The shared state, for the scan task itself, and for the measurement mode's bookkeeping (`Shared::debug`, which
/// no scan stage reads).
fn scan_shared<R>(f: impl FnOnce(&mut Shared) -> R) -> R {
    SHARED.lock(|s| {
        f(s.borrow_mut()
            .as_deref_mut()
            .expect("shared state initialised in main"))
    })
}

/// The shared state, to read only (the LED task's snapshot every frame): the scan's rest passes go on.
fn peek_shared<R>(f: impl FnOnce(&Shared) -> R) -> R {
    SHARED.lock(|s| {
        f(s.borrow()
            .as_deref()
            .expect("shared state initialised in main"))
    })
}

type UsbDriver = Driver<'static>;

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    #[cfg(not(feature = "wireless"))]
    let (usb_up, clocks) = (true, lykboard_board::clocks::config());
    // On the cell: no USB, half the core clock (`wireless`). The pin is read before the clocks are set up (HSI, 16 MHz)
    #[cfg(feature = "wireless")]
    let (usb_up, clocks) = if lykboard_board::wireless::take_usb_seen()
        || lykboard_board::wireless::usb_power_at_boot(16_000_000)
    {
        (true, lykboard_board::clocks::config())
    } else {
        (false, lykboard_board::clocks::config_battery())
    };
    let p = embassy_stm32::init(clocks);
    // The scan's hot code into the ITCM, before anything can call it (`itcm.rs`)
    itcm::load();
    steno::init();
    wasd::init();
    diag::boot();
    // From here on a hang resets the board. The scan task feeds it; so does every flash erase.
    watchdog::start(p.IWDG);
    // Brown-out guard before any flash write: below about 2.9 V lock the flash, drop to the HSI and wait for a good
    // supply, then reset (`steno_common::pvd`). Not armed when the supply already reads low here.
    let _ = lykboard_board::pvd::enable(PvdIrqs);
    lykboard_board::pins::park_unused();
    #[cfg(feature = "wireless")]
    lykboard_board::wireless::init();
    // LED_EN low as an output at once: the LED supply stays off until the host has configured the USB device
    let (led_spi, led_data, led_dma, led_en_pin) = lykboard_board::led_pins!(p);
    let led_en = lykboard_board::leds::enable_pin(led_en_pin);

    // Cycle counter for measuring the scan time (reported by `calib info`).
    let mut cp = cortex_m::Peripherals::take().expect("core peripherals");
    cp.DCB.enable_trace();
    cp.DWT.enable_cycle_counter();
    #[cfg(feature = "tasktime")]
    lykboard_board::tasktime::set_clock(clocks::SYSCLK_HZ);
    // embassy sets the flash wait states for 216 MHz but enables neither cache: without the instruction cache every
    // instruction fetch from flash (AXIM) pays about 8 cycles. Flash holds code only here (the data pages are read
    // through the plain bus), so the instruction cache cannot go stale.
    cp.SCB.enable_icache();
    // The data cache too: the scan's work per pass is mostly loads from SRAM (the stack, the steno state, the
    // keymaps) and flash (tables), each one over the bus matrix without it. The MPU keeps the DMA buffers, the
    // boot words and the settings store's sectors out of it (`lykboard_board::cache`). Before any DMA starts.
    lykboard_board::cache::enable_dcache(&mut cp.MPU, &mut cp.SCB, &mut cp.CPUID);
    diag::cpu_boot();

    let mut scanner = scan::Scanner::new(p.ADC1, p.ADC2, p.ADC3, p.DMA2);
    let mut store = store::Store::new(Flash::new_blocking(p.FLASH));
    // The newest settings image (calibration, profiles, keymaps); each page falls back to its defaults on its own.
    let pages = store::boot_pages();
    store.read(pages);
    leds::load(&pages.leds);
    // The switch rule (a board flag), and off at once if the keyboard powered up switched off
    #[cfg(feature = "wireless")]
    {
        wireless::load_flags(store.flags());
        wireless::off_at_boot(usb_up);
        // Under 100 mA until the host has configured the board (`steno_common::usbpower`): half clock from here on
        if usb_up {
            lykboard_board::clocks::set_low(true);
        }
    }

    // Rest levels and rest noise at power-up (keys untouched), used when there is no valid calibration page: a key
    // whose rest is credible learns its range on the fly, the others stay disabled (`steno_common::learn`). The
    // same samples tell whether the recovery combo is held.
    let mut base = [Baseline::new(); NUM_KEYS];
    let mut keys = [0u16; NUM_KEYS];
    let mut good = 0u32;
    let mut grid: Grid = [[0; MUX_CHANNELS]; NUM_MUX];
    let mut combo = Detector::new();
    for _ in 0..BOOT_REST_SAMPLES {
        Timer::after_micros(125).await;
        match scanner.scan(&mut grid) {
            Ok(()) => {
                keys_from_grid(&grid, CROSSTALK_K_Q16, &mut keys);
                base.iter_mut()
                    .zip(keys.iter())
                    .for_each(|(b, &k)| b.add(k));
                good += 1;
                combo.sample(&keys, &pages.cal);
            }
            Err(_) => scanner.recover(),
        }
    }
    steno::restore_unicode_mode(store.setting());
    // No good scan: mid-scale, and noise u16::MAX (`Baseline::noise`), so no key learns.
    let boot_rest: [u16; NUM_KEYS] =
        core::array::from_fn(|i| if good == 0 { 2048 } else { base[i].level() });
    let boot_noise: [u16; NUM_KEYS] = core::array::from_fn(|i| base[i].noise());

    let cal = Calibration::load(&pages.cal, &boot_rest, &boot_noise);

    // Profiles and keymaps: the saved pages if valid, otherwise the defaults (every slot at its named default).
    let keymap_store = sram::place!(KEYMAPS: [Keymap; NUM_SLOTS] = KeymapSet::defaults().slots);
    let mut profiles = ProfileService::from_pages_in(&pages.profiles, &pages.keymaps, keymap_store);
    let mut knob_settings = knobp::from_page(&pages.knobs);
    if combo.requested() {
        // Recovery combo: every profile and keymap back to its default, saved (calibration kept). A failed save
        // still runs the defaults now.
        profiles.recover();
        knob_settings.tunes = knob::TUNES;
        pages.knobs = knobp::to_page(&knob_settings);
        pages.profiles = ProfileSet::defaults().serialize();
        pages.keymaps = KeymapSet::defaults().serialize();
        let _ = store.save(pages);
    }
    let mut kb = Keyboard::new();
    kb.switch_to(profiles.active_keymap());
    // The profile that was active when the chip restarted itself for the cable
    #[cfg(feature = "wireless")]
    if let Some(slot) = lykboard_board::wireless::take_kept() {
        profiles.board_toggle(slot);
    }
    static SHARED_CELL: StaticCell<Shared> = StaticCell::new();
    let refs: steno_common::refs::Refs = core::array::from_fn(|i| {
        steno_common::refs::KeyRefs::of(&cal.keys[i], knob_settings.speeds[i])
    });
    let shared = SHARED_CELL.init(Shared {
        front: Frontend::new(&cal, Some(&boot_rest)),
        cal,
        calibrator: Calibrator::new(),
        boot_rest,
        boot_noise,
        raw: boot_rest,
        distance: [0; NUM_KEYS],
        pressed: [false; NUM_KEYS],
        any_pressed: false,
        profiles,
        debug: sram::place!(
            DEBUG: DebugState = DebugState::new(
                clocks::SYSCLK_HZ,
                (clocks::SYSCLK_HZ as u64 * REPORT_PERIOD_NS as u64 / 1_000_000_000) as u32,
            )
        ),
        stream: stream::Pacer::new(),
        stream_seq: 0,
        kb,
        knobs: knob_settings,
        refs,
        autocal: autocal::State::new(),
    });
    SHARED.lock(|s| s.replace(Some(shared)));

    if usb_up {
        start_usb(spawner, p.USB_OTG_HS, store);
    }
    #[cfg(feature = "wireless")]
    {
        let radio_tx = sram::place!(RADIO_TX: [u8; 256] = [0; 256]);
        let radio_rx = sram::place!(RADIO_RX: [u8; 128] = [0; 128]);
        let (uart, rx, tx) = lykboard_board::radio_pins!(p);
        let uart = embassy_stm32::usart::BufferedUart::new(
            uart,
            rx,
            tx,
            radio_tx,
            radio_rx,
            RadioIrqs,
            wireless::uart_config(),
        )
        .expect("UART8 at 1 Mbaud");
        spawn_named(spawner, task::RADIO, wireless::radio_task(uart).unwrap());
    }
    // The scan's timer, off for this power-up after a watchdog reset or a crash (it may have been the cause)
    {
        use steno_common::diag::StopReason;
        let stop = diag::boot_stop().0;
        sampler::init(
            p.TIM8,
            diag::boot_reset().unexpected()
                || stop == StopReason::PANIC
                || stop == StopReason::FAULT,
        );
        // (it lowered every other line to one level: the keyboard report's executor goes back to the lowest)
        hid_exec::lowest();
    }
    #[cfg(feature = "wireless")]
    spawn_named(
        spawner,
        task::SCAN,
        scan_task(scanner, wireless::Rig::new(usb_up)).unwrap(),
    );
    #[cfg(not(feature = "wireless"))]
    spawn_named(spawner, task::SCAN, scan_task(scanner).unwrap());
    {
        let spi = embassy_stm32::spi::Spi::new_txonly_nosck(
            led_spi,
            led_data,
            led_dma,
            LedIrqs,
            lykboard_board::leds::spi_config(),
        );
        spawn_named(
            spawner,
            task::LEDS,
            leds::led_task(lykboard_board::leds::Leds::new(spi, led_en)).unwrap(),
        );
    }
    #[cfg(feature = "brain")]
    {
        use embassy_stm32::{exti::ExtiInput, gpio::Pull, spi::Spi};
        let (
            spi,
            sck,
            mosi,
            miso,
            tx_dma,
            rx_dma,
            cs,
            irq_in,
            exti_ch,
            irq_out,
            en,
            boot,
            usart,
            uart_rx,
            uart_tx,
            uart_tx_dma,
            uart_rx_dma,
        ) = lykboard_board::brain_link_pins!(p);
        let spi = Spi::new(
            spi,
            sck,
            mosi,
            miso,
            tx_dma,
            rx_dma,
            steno::BrainIrqs,
            lykboard_board::brain_link::BrainLink::spi_config(),
        );
        let irq_in = ExtiInput::new(irq_in, exti_ch, Pull::Up, steno::BrainIrqs);
        let (cs, irq_out, en, boot) = lykboard_board::brain_link::outputs(cs, irq_out, en, boot);
        let link = lykboard_board::brain_link::BrainLink::new(spi, cs, irq_in, irq_out, en, boot);
        // The ROM loader's UART (recovery): DMA both ways, reception into a ring the DMA keeps filling
        let uart = embassy_stm32::usart::Uart::new(
            usart,
            uart_rx,
            uart_tx,
            uart_tx_dma,
            uart_rx_dma,
            steno::BrainIrqs,
            lykboard_board::brain_link::BrainLink::uart_config(),
        )
        .expect("USART2 at the ROM loader's rate");
        let (uart_tx, uart_rx) = uart.split();
        let steno::BrainBufs {
            tx,
            rx,
            uart_tx: out,
            uart_rx: ring,
        } = steno::brain_bufs();
        let uart_rx = uart_rx.into_ring_buffered(ring);
        spawn_named(
            spawner,
            task::BRAIN,
            steno::brain_task(link, uart_tx, uart_rx, tx, rx, out).unwrap(),
        );
    }
}

/// The USB device and its tasks: keyboard (boot subclass, NKRO report protocol), consumer control, vendor HID (which
/// owns the settings store), DFU runtime, gamepad, depth stream, mouse.
fn start_usb(
    spawner: Spawner,
    otg: embassy_stm32::Peri<'static, embassy_stm32::peripherals::USB_OTG_HS>,
    store: store::Store,
) {
    let mut driver = Driver::new(otg, Irqs, sram::place!(EP_OUT_BUF: [u8; 256] = [0; 256]));
    driver.observe_setup(usb_setup);

    let mut config = embassy_usb::Config::new(usb_ids::VID, usb_ids::PID_APP);
    config.manufacturer = Some(usb_ids::MANUFACTURER);
    config.product = Some(usb_ids::PRODUCT_APP);
    // One serial per board, the same in every mode and firmware version (`usb_ids::SERIAL_PREFIX`).
    static SERIAL: StaticCell<[u8; usb_ids::SERIAL_LEN]> = StaticCell::new();
    config.serial_number = Some(lykboard_board::usb::serial(
        SERIAL.init([0; usb_ids::SERIAL_LEN]),
    ));
    // A new bcdDevice so Windows reads the MS OS descriptors it cached as absent (`usb_ids::RELEASE_APP`).
    config.device_release = usb_ids::RELEASE_APP;
    // One configuration asking one unit load, so every host configures it behind a bus-powered hub too; the board
    // draws more (`steno_common::usbpower`).
    config.max_power = steno_common::usbpower::DECLARED_MA;
    // Remote wakeup: a key press wakes a suspended host (see `usb_task`).
    config.supports_remote_wakeup = true;
    config.device_class = 0;
    config.device_sub_class = 0;
    config.device_protocol = 0;
    config.composite_with_iads = false;

    // (the descriptors: read at enumeration)
    let mut builder = Builder::new(
        driver,
        config,
        sram::place!(CONFIG_DESC: [u8; 256] = [0; 256]),
        sram::place!(BOS_DESC: [u8; winusb::BOS_LEN] = [0; winusb::BOS_LEN]),
        sram::place!(MSOS_DESC: [u8; winusb::MSOS_LEN] = [0; winusb::MSOS_LEN]),
        sram::place!(CONTROL_BUF: [u8; 128] = [0; 128]),
    );

    static KB_STATE: StaticCell<hid::State> = StaticCell::new();
    static KB_HANDLER: StaticCell<usbkbd::Requests> = StaticCell::new();
    let kb = HidWriter::<_, NKRO_REPORT_LEN>::new(
        &mut builder,
        KB_STATE.init(hid::State::new()),
        hid::Config {
            report_descriptor: NKRO_REPORT_DESCRIPTOR,
            request_handler: Some(KB_HANDLER.init(KEYBOARD.requests())),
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
            // 2^(1-1) microframes = 125 us: a request and its answer in about 0.3 ms (a dictionary push makes 171,000
            // of them; docs/board-sync.md "Full pushes faster")
            poll_ms: 1,
            max_packet_size: 64,
            hid_subclass: HidSubclass::No,
            hid_boot_protocol: HidBootProtocol::None,
        },
    );

    static DFU: StaticCell<winusb::DfuRuntime<DetachToBootloader>> = StaticCell::new();
    // WinUSB for this interface only on Windows; the HID interfaces keep the inbox HID driver (`winusb`).
    winusb::dfu_runtime(
        &mut builder,
        DFU.init(winusb::DfuRuntime::new(
            DetachToBootloader,
            DfuAttributes::CAN_DOWNLOAD | DfuAttributes::WILL_DETACH,
            1000,
        )),
        winusb::Scope::Function,
        usb_ids::GUID_DFU_RUNTIME,
    );

    // Registered after DFU so the older interface numbers stay put (`usb_ids`).
    static PAD_STATE: StaticCell<hid::State> = StaticCell::new();
    let pad = HidWriter::<_, GAMEPAD_REPORT_LEN>::new(
        &mut builder,
        PAD_STATE.init(hid::State::new()),
        hid::Config {
            report_descriptor: GAMEPAD_REPORT_DESCRIPTOR,
            request_handler: None,
            poll_ms: 1,
            max_packet_size: 16,
            hid_subclass: HidSubclass::No,
            hid_boot_protocol: HidBootProtocol::None,
        },
    );
    static STREAM_STATE: StaticCell<hid::State> = StaticCell::new();
    let depth_stream = HidWriter::<_, STREAM_REPORT_LEN>::new(
        &mut builder,
        STREAM_STATE.init(hid::State::new()),
        hid::Config {
            report_descriptor: STREAM_REPORT_DESCRIPTOR,
            request_handler: None,
            poll_ms: 1, // every microframe: up to 8000 frames a second
            max_packet_size: 256,
            hid_subclass: HidSubclass::No,
            hid_boot_protocol: HidBootProtocol::None,
        },
    );

    static MOUSE_STATE: StaticCell<hid::State> = StaticCell::new();
    let mouse = HidWriter::<_, MOUSE_REPORT_LEN>::new(
        &mut builder,
        MOUSE_STATE.init(hid::State::new()),
        hid::Config {
            report_descriptor: MOUSE_REPORT_DESCRIPTOR,
            request_handler: None,
            poll_ms: 1,
            max_packet_size: 8,
            hid_subclass: HidSubclass::No,
            hid_boot_protocol: HidBootProtocol::None,
        },
    );

    // Plover HID: interface 7 (`usb_ids::IF_PLOVER`), after the mouse. The report is the ID and 8 bytes.
    static PLOVER_STATE: StaticCell<hid::State> = StaticCell::new();
    let plover_hid = HidWriter::<_, PLOVER_REPORT_LEN>::new(
        &mut builder,
        PLOVER_STATE.init(hid::State::new()),
        hid::Config {
            report_descriptor: PLOVER_REPORT_DESCRIPTOR,
            request_handler: None,
            poll_ms: 1,
            max_packet_size: 16,
            hid_subclass: HidSubclass::No,
            hid_boot_protocol: HidBootProtocol::None,
        },
    );

    static USB_EVENTS: StaticCell<UsbEvents> = StaticCell::new();
    builder.handler(USB_EVENTS.init(UsbEvents));

    let usb = builder.build();
    USB_TASKS.store(true, Ordering::Relaxed);

    spawn_named(spawner, task::USB, usb_task(usb).unwrap());
    // not named: its polls are an interrupt's, inside whatever task it preempts (`lykboard_board::tasktime`); the
    // report's latency is timed by itself (`diag`, pages 8 and 9)
    let reports = hid_exec::start();
    reports.spawn(hid_task(kb).unwrap());
    reports.spawn(gamepad_task(pad).unwrap());
    spawn_named(spawner, task::CONSUMER, consumer_task(consumer).unwrap());
    spawn_named(spawner, task::STREAM, stream_task(depth_stream).unwrap());
    spawn_named(spawner, task::MOUSE, mouse_task(mouse).unwrap());
    spawn_named(spawner, task::PLOVER, plover_task(plover_hid).unwrap());
    spawn_named(spawner, task::VENDOR, vendor_task(vendor, store).unwrap());
    // not named: it waits for a DETACH and never polls long (12 named slots, `steno_common::diag::TASK_SLOTS`)
    spawner.spawn(dfu_task().unwrap());
}

/// DFU runtime: on DETACH, reboot into the bootloader (bitWillDetach: no USB reset needed from the host).
struct DetachToBootloader;

impl app_mode::Handler for DetachToBootloader {
    fn enter_dfu(&mut self) {
        DFU_DETACHED.signal(());
    }
}

/// DETACH was asked: [`dfu_task`] reboots once the LEDs had a frame.
static DFU_DETACHED: Signal<ThreadModeRawMutex, ()> = Signal::new();

/// The reboot of a DFU DETACH, after one frame of the update indicator (as the other ways into the bootloader do).
#[embassy_executor::task]
async fn dfu_task() -> ! {
    DFU_DETACHED.wait().await;
    leds::alert(Alert::Dfu);
    Timer::after_millis(if leds::lit() { 45 } else { 5 }).await;
    reboot_into_bootloader(steno_common::diag::StopReason::DFU_DETACH);
}

/// Bus events the keyboard cares about.
struct UsbEvents;

impl Handler for UsbEvents {
    /// HID 1.11 F.3: after a bus reset the device is back in the report protocol. Without this a host that switched
    /// to the boot protocol (a BIOS) and then reset the bus (an OS taking over) would keep getting 8-byte boot
    /// reports where it expects the 29-byte NKRO report (`steno_common::usbkbd`: until the OS has read the report
    /// descriptor, a host that chose no protocol gets boot reports).
    fn reset(&mut self) {
        KEYBOARD.bus_reset();
        leds::USB_CONFIGURED.store(false, Ordering::Relaxed);
        // embassy-usb leaves the suspend on a reset without calling `suspended(false)`; the typer waits on this flag
        SUSPENDED.store(false, Ordering::Relaxed);
        USB_GRANT.store(0, Ordering::Relaxed);
        diag::BUS_RESETS.fetch_add(1, Ordering::Relaxed);
        with_suspend(|s| s.bus(false, now_ms()));
        steno::bus_reset();
        DRY_CLEAR.store(true, Ordering::Relaxed);
    }

    fn suspended(&mut self, suspended: bool) {
        SUSPENDED.store(suspended, Ordering::Relaxed);
        DRY_CLEAR.store(true, Ordering::Relaxed);
        with_suspend(|s| s.bus(suspended, now_ms()));
        let (n, c) = with_suspend(|s| (s.suspends, s.resumes));
        diag::SUSPENDS.store(n, Ordering::Relaxed);
        diag::RESUMES.store(c, Ordering::Relaxed);
        if suspended {
            // the LED supply goes off at once, not at the LED task's next tick
            lykboard_board::leds::force_off();
        }
    }

    fn configured(&mut self, configured: bool) {
        leds::USB_CONFIGURED.store(configured, Ordering::Relaxed);
        if configured {
            // the OTG core and PHY have run: read their IDs and state into the status
            diag::usb_started();
        }
    }
}

/// Runs the USB device; while the bus is suspended, a key press asks the host to wake up (if it enabled remote
/// wakeup).
#[embassy_executor::task]
async fn usb_task(usb: UsbDevice<'static, UsbDriver>) -> ! {
    // With the keyboard report's interrupt held off during every poll (`hid_exec::apart`): the USB driver's
    // thread-side code (resets, endpoint 0, `stop_ep0_in`) was written with no other task beside it.
    hid_exec::apart(usb_run(usb)).await
}

async fn usb_run(mut usb: UsbDevice<'static, UsbDriver>) -> ! {
    loop {
        usb.run_until_suspend().await;
        WAKE.reset();
        loop {
            match select(usb.wait_resume(), WAKE.wait()).await {
                Either::First(()) => break,
                Either::Second(()) => {
                    if usb.remote_wakeup().await.is_ok() {
                        with_suspend(|s| s.woke(now_ms()));
                        diag::REMOTE_WAKEUPS.fetch_add(1, Ordering::Relaxed);
                        break;
                    }
                }
            }
        }
    }
}

#[embassy_executor::task]
async fn hid_task(mut kb: HidWriter<'static, UsbDriver, NKRO_REPORT_LEN>) -> ! {
    use steno_common::diag::latency;
    // the scan start of the report last written and the host's count of reports taken before and after its write
    let mut timed = None;
    let mut out = [0u8; NKRO_REPORT_LEN];
    loop {
        kb.ready().await;
        let r = match KEYBOARD.idle_ms() {
            None => REPORTS.wait().await,
            Some(ms) => {
                let Ok(r) = with_timeout(Duration::from_millis(ms.into()), REPORTS.wait()).await
                else {
                    // HID 1.11 7.2.4: the idle period passed without a change, the current report goes again
                    let n = KEYBOARD.encode(&KEYBOARD.current(), &mut out);
                    let _ = kb.write(&out[..n]).await;
                    continue;
                };
                r
            }
        };
        WRITE.store(WRITING, Ordering::Relaxed);
        KEYBOARD.set_current(&r.keyboard);
        // The report before this one: when the host took it (`lykboard_board::usb::keyboard_sent`). Not timed when it
        // is still in the endpoint (this report came within the same microframe).
        if let Some((Some(t0), sent, fast)) = timed.take() {
            use steno_common::wasd_meter::Completion;
            let (n, at) = lykboard_board::usb::keyboard_sent();
            let (before, after) = sent;
            if Completion::of(before, after, n) == Completion::Last {
                diag::report_at(latency::HOST, t0, at);
                if let Some(since) = fast {
                    wasd::taken(at.wrapping_sub(since));
                }
            }
        }
        // (only a report of a pass that ran in full is timed: the typer's have no scan that saw their key)
        let t0 = diag::report_t0();
        let fast = diag::report_fast();
        if boot_asked() {
            // Let the host see every key released before the device disappears, but never wait for a host that
            // is not polling (suspended, or a BIOS that stopped reading): the reboot must happen.
            let n = KEYBOARD.encode(&NkroReport::default(), &mut out);
            let _ = with_timeout(Duration::from_millis(20), kb.write(&out[..n])).await;
            // a flash of the LEDs (white / blue) if they are on: one frame needs about 20 ms; the bootloader keeps
            // them off (the reset drops LED_EN)
            leds::alert(Alert::Dfu);
            Timer::after_millis(if leds::lit() { 45 } else { 5 }).await;
            reboot_into_bootloader(steno_common::diag::StopReason::BOOT_KEY);
        }
        let sent_before = lykboard_board::usb::keyboard_sent().0;
        // the boot report to a host that reads only that (`steno_common::usbkbd`), else the NKRO one
        let n = KEYBOARD.encode(&r.keyboard, &mut out);
        let wrote = kb.write(&out[..n]).await;
        WRITE.store(if wrote.is_ok() { 0 } else { FAILED }, Ordering::Relaxed);
        if wrote.is_err() {
            BOOT_ASKED.store(0, Ordering::Relaxed);
        }
        // Every report taken is counted on its way out: one that is in no counter never left the board
        if wrote.is_ok() {
            let now = cortex_m::peripheral::DWT::cycle_count();
            if let Some(t0) = t0 {
                diag::report_at(latency::FIFO, t0, now);
                if fast {
                    wasd::in_fifo(now.wrapping_sub(t0));
                }
            }
            // (more than before the write: it waited for the report before it to be taken)
            let sent_after = lykboard_board::usb::keyboard_sent().0;
            timed = Some((t0, (sent_before, sent_after), fast.then_some(now)));
            if wasd::metering() {
                wasd::written(&r.keyboard, sent_before, sent_after);
            }
            diag::REPORTS_SENT.fetch_add(1, Ordering::Relaxed);
        } else {
            diag::REPORT_WRITE_ERRORS.fetch_add(1, Ordering::Relaxed);
        }
        if DEBUG_ON.load(Ordering::Relaxed) {
            let sent = cortex_m::peripheral::DWT::cycle_count();
            let (seq, end) = (
                REPORT_SEQ.load(Ordering::Relaxed),
                REPORT_END.load(Ordering::Relaxed),
            );
            // (a full queue: the scan task is four reports behind, and the measurement loses one)
            let _ = REPORTS_WRITTEN.try_send((seq, end, sent));
        }
    }
}

/// The keyboard report's own executor: `hid_task` (and the gamepad's, which has the same work to do and the same
/// reason to be here), polled in an interrupt of the lowest priority.
///
/// Every other task shares the thread-mode executor, where a woken task waits for whichever task holds the CPU and
/// for every task woken after it (the run queue is a stack). Read on the board (`bc6df27`): a report was in the
/// endpoint's FIFO about 95 us on average after the pass had handed it over. Here the hand-over
/// (`REPORTS.signal`) pends this interrupt, which preempts thread mode at once: the report is encoded and written
/// to the FIFO (about 10 us) before the pass that made it goes on. Every interrupt handler still comes first
/// (the scan's timer above all), and nothing here touches what thread mode owns (`SHARED`: `hid_task` reads
/// atomics, `REPORTS` and its endpoint, whose FIFO write is a critical section). The USB task alone is never
/// preempted by it (`apart`).
///
/// It also means a report can no longer be replaced unsent because the scan task did not let the USB task run
/// (the lost mod-tap letters of 2026-12-30): the scan task's wait after every pass stays, for the other tasks.
mod hid_exec {
    use core::future::Future;
    use core::sync::atomic::{AtomicBool, Ordering};

    use embassy_executor::{InterruptExecutor, SendSpawner};
    use embassy_stm32::interrupt;
    use embassy_stm32::interrupt::{InterruptExt, Priority};

    static EXECUTOR: InterruptExecutor = InterruptExecutor::new();
    static STARTED: AtomicBool = AtomicBool::new(false);

    /// CAN1's status-change line: the board has no CAN, the peripheral's clock is never enabled, so nothing but the
    /// executor ever pends it.
    #[interrupt]
    unsafe fn CAN1_SCE() {
        // SAFETY: this is the handler of the interrupt the executor was started with, and only it calls this.
        unsafe { EXECUTOR.on_interrupt() }
    }

    /// Starts the executor (once). Its interrupt is the lowest of all: it preempts thread mode only.
    pub fn start() -> SendSpawner {
        lowest();
        STARTED.store(true, Ordering::Relaxed);
        EXECUTOR.start(interrupt::CAN1_SCE)
    }

    /// Runs `f` with the executor's interrupt held off during each of its polls: the keyboard report's task never
    /// runs in the middle of one (a report signalled meanwhile is taken when the poll ends). For the USB task,
    /// whose driver code (bus resets, the endpoints' set-up, endpoint 0 and its stop) shares the OTG core with the
    /// report's write and was only ever interleaved with it at an `await`.
    pub async fn apart<F: Future>(f: F) -> F::Output {
        let mut f = core::pin::pin!(f);
        core::future::poll_fn(|cx| {
            interrupt::CAN1_SCE.disable();
            let r = f.as_mut().poll(cx);
            if STARTED.load(Ordering::Relaxed) {
                // SAFETY: the executor was started with this interrupt; its handler is above.
                unsafe { interrupt::CAN1_SCE.enable() };
            }
            r
        })
        .await
    }

    /// The interrupt's priority, again: `sampler::init` puts every line but its own one level below the top.
    pub fn lowest() {
        interrupt::CAN1_SCE.set_priority(Priority::P15);
    }
}

/// Consumer control reports. Separate from the keyboard task: if the host does not poll this interface (BIOS, a
/// driver that did not bind it) the write never completes, and that must not hold up key reports.
#[embassy_executor::task]
async fn consumer_task(mut consumer: HidWriter<'static, UsbDriver, CONSUMER_REPORT_LEN>) -> ! {
    loop {
        consumer.ready().await;
        let c = CONSUMER.wait().await;
        let _ = consumer.write(&c.0).await;
    }
}

/// Gamepad reports (analog WASD). Its own task for the same reason as the consumer one: a host that never polls the
/// pad must not hold up key reports.
#[embassy_executor::task]
async fn gamepad_task(mut pad: HidWriter<'static, UsbDriver, GAMEPAD_REPORT_LEN>) -> ! {
    loop {
        pad.ready().await;
        let g = GAMEPAD.wait().await;
        let _ = pad.write(&g.to_bytes()).await;
    }
}

/// Mouse reports (mouse keys). Sends everything that has added up since the last report.
#[embassy_executor::task]
async fn mouse_task(mut mouse: HidWriter<'static, UsbDriver, MOUSE_REPORT_LEN>) -> ! {
    loop {
        mouse.ready().await;
        MOUSE_WAKE.wait().await;
        let m = take_mouse();
        let _ = mouse.write(&m.to_bytes()).await;
    }
}

/// All the motion that has added up; the buttons stay as they are.
fn take_mouse() -> MouseReport {
    MOUSE_PENDING.lock(|p| {
        let m = p.get();
        p.set(MouseReport {
            buttons: m.buttons,
            ..MouseReport::ZERO
        });
        m
    })
}

/// Adds one scan's mouse motion to what the mouse task will send.
fn queue_mouse(m: MouseReport) {
    MOUSE_PENDING.lock(|p| {
        let q = p.get();
        p.set(MouseReport {
            buttons: m.buttons,
            dx: q.dx.saturating_add(m.dx),
            dy: q.dy.saturating_add(m.dy),
            wheel: q.wheel.saturating_add(m.wheel),
            pan: q.pan.saturating_add(m.pan),
        });
    });
    MOUSE_WAKE.signal(());
}

/// Plover HID reports (`steno_common::plover`): every change of the steno keys, in order. A host that never reads the
/// interface cannot hold anything up: a write that does not complete in 20 ms marks the history stale, and what goes
/// out next is the state as it is (the host is right again from that report on).
#[embassy_executor::task]
async fn plover_task(mut out: HidWriter<'static, UsbDriver, PLOVER_REPORT_LEN>) -> ! {
    loop {
        out.ready().await;
        let queued = PLOVER.receive().await;
        let r = if PLOVER_STALE.swap(false, Ordering::Relaxed) {
            PLOVER.clear();
            plover::encode(PLOVER_LATEST.lock(Cell::get))
        } else {
            queued
        };
        if with_timeout(Duration::from_millis(20), out.write(&r))
            .await
            .is_err()
        {
            PLOVER_STALE.store(true, Ordering::Relaxed);
        }
    }
}

/// A Plover HID report from the scan: queued for the plover task.
fn queue_plover(r: [u8; PLOVER_REPORT_LEN]) {
    if let Some(bitmap) = plover::decode(&r) {
        PLOVER_LATEST.lock(|c| c.set(bitmap));
    }
    if PLOVER.try_send(r).is_err() {
        PLOVER_STALE.store(true, Ordering::Relaxed);
    }
}

/// Depth frames for the host (see `common/src/stream.rs`). Off until the host asks for them.
#[embassy_executor::task]
async fn stream_task(mut out: HidWriter<'static, UsbDriver, STREAM_REPORT_LEN>) -> ! {
    loop {
        out.ready().await;
        let f = STREAM.wait().await;
        let _ = out.write(&f).await;
    }
}

/// A keyboard report of the WASD fast path (`wasd`), from the scan timer's interrupt.
#[cfg_attr(
    not(all(feature = "sof_follow", feature = "wireless")),
    allow(dead_code)
)]
fn fast_report(keyboard: NkroReport) {
    diag::report_from_visit(sampler::last_started());
    signal_report(Reports {
        keyboard,
        ..Reports::default()
    });
}

/// What the scan task keeps from one pass to the next.
struct Pass {
    keys: [u16; NUM_KEYS],
    last: Reports,
    /// What the keys send, rebuilt only on a scan where something can have changed (a key edge, output still
    /// stepping, or a tap-dance / one-shot waiting on time).
    held: Reports,
    was_busy: bool,
    last_pad: GamepadReport,
    mouse: MouseKeys,
    knobs: Knobs,
    last_buttons: u8,
    /// Which passes may leave out everything after the rapid-trigger engine (`steno_common::rest`)
    rest: Rest,
    /// The engine's outputs at the last pass that ran in full (`steno_common::early`)
    prev_out: [bool; NUM_KEYS],
    /// The keys the front end has filtered in the scan under way (`Scanner::scan_stepped`)
    stepped: Stepped,
    fn_light: FnLight,
}

/// The cycle counter at a pass's wake, at its start and at the end of its ADC scan (`diag`).
#[derive(Clone, Copy)]
struct Stamps {
    wake: u32,
    start: u32,
    adc: u32,
}

/// One reading of the time driver as the board's milliseconds and microseconds (what `now_ms` and `now_us` give),
/// without their 64-bit division (`MsClock`): a pass reads the clock at its wake and once more after its scan.
fn pass_time(clock: &mut MsClock, micros: u64) -> (u32, u32) {
    let (ms, us) = (clock.ms(micros), micros as u32);
    #[cfg(feature = "wireless")]
    let (ms, us) = {
        let slept = wireless::slept_ms();
        (
            ms.wrapping_add(slept),
            us.wrapping_add(slept.wrapping_mul(1000)),
        )
    };
    (ms, us)
}

/// The timer's scans stop coming for this long: the loop takes over (`sampler::give_up`).
const SAMPLER_SILENT_MS: u64 = 2;

#[embassy_executor::task]
async fn scan_task(
    mut scanner: scan::Scanner,
    #[cfg(feature = "wireless")] mut rig: wireless::Rig,
) -> ! {
    let mut grid: Grid = [[0; MUX_CHANNELS]; NUM_MUX];
    let mut p = Pass {
        keys: [0u16; NUM_KEYS],
        last: Reports::default(),
        held: Reports::default(),
        was_busy: false,
        last_pad: GamepadReport::ZERO,
        mouse: MouseKeys::new(),
        knobs: Knobs::new(),
        last_buttons: 0,
        rest: Rest::new(),
        prev_out: [false; NUM_KEYS],
        stepped: Stepped::new(),
        fn_light: FnLight::new(),
    };
    // Not a `Ticker`: behind schedule it would run scan after scan without yielding to USB (`health`)
    #[cfg(not(feature = "wireless"))]
    let period = (REPORT_PERIOD_NS / 1000) as u64;
    let mut deadline = Instant::now().as_micros();
    let mut health = ScanHealth::new();
    let mut clock = MsClock::new();
    let mut healthy = false;
    #[cfg(not(feature = "wireless"))]
    let mut rig = Rig;
    #[cfg(feature = "sof_lock")]
    let mut sof = sof::Sched::new();
    #[cfg(feature = "sof_follow")]
    let mut follow = sof::follow::Follow::new();
    // The timer's scans (`sampler`): where this task is in their stream, and whether the filter has had its first
    // scan (the loop's; the timer is started after it).
    let mut reader = Reader::new(0);
    let mut primed = false;
    let mut passes = 0u32;
    loop {
        #[cfg(feature = "wireless")]
        let period = rig.period_us();
        // The timer takes the samples (`sampler`, `steno_common::sampler`) at the full rate with the sensors on
        // throughout and the core at its full clock; this task's loop does otherwise (the first scan, the cell's
        // tiers, the bench flag, crosstalk correction, `sof_lock`, and for good once the timer has failed).
        #[cfg(feature = "wireless")]
        let board_ready = rig.ungated() && rig.full_clock();
        #[cfg(not(feature = "wireless"))]
        let board_ready = true;
        let timed = cfg!(not(feature = "sof_lock"))
            && CROSSTALK_K_Q16 == 0
            && primed
            && board_ready
            && period == u64::from(REPORT_PERIOD_NS / 1000)
            && sampler::allowed()
            && !loop_scan();
        if timed != sampler::running() {
            if timed {
                sampler::start(&mut scanner, now_ms());
                reader = Reader::new(0);
            } else {
                sampler::stop(&mut scanner);
                deadline = Instant::now().as_micros();
            }
        }
        // In timer mode: wait for a scan, or for enough of one to start on. No word from the timer for 2 ms, or a
        // step that never finished: the loop takes over until the next power-up.
        let plan = if timed {
            // After a pass the other tasks get their turn first, whatever waits in the ring (`Reader::must_wait`:
            // without it the USB task never ran between a tap's press and its release, and the host saw neither).
            // No word for 2 ms: the loop below finds out why.
            if reader.must_wait() {
                select(sampler::next_word(), Timer::after_millis(SAMPLER_SILENT_MS)).await;
            }
            let plan = loop {
                let (done, steps) = sampler::progress();
                let plan = reader.plan(done, steps);
                if plan.newest.is_some() {
                    break Some(plan);
                }
                if sampler::faulted() {
                    break None;
                }
                let woken = select(sampler::wait(), Timer::after_millis(SAMPLER_SILENT_MS)).await;
                if matches!(woken, Either::Second(())) {
                    break None;
                }
            };
            if plan.is_none() {
                SCAN_ERRORS.fetch_add(1, Ordering::Relaxed);
                sampler::give_up(&mut scanner, !sampler::faulted());
                deadline = Instant::now().as_micros();
                p.rest.clear();
                continue;
            }
            plan
        } else {
            None
        };
        diag::PERIOD_US.store(period as u32, Ordering::Relaxed);
        let erases = diag::ERASES.load(Ordering::Relaxed);
        if plan.is_none() {
            let prev = deadline;
            deadline = health.next_deadline(deadline, Instant::now().as_micros(), period);
            // the slots of the grid the last pass ran past (its work, or another task holding the executor)
            let missed = health.missed_slots(prev, deadline, period);
            if missed != 0 {
                diag::MISSED_SLOTS.fetch_add(missed as u32, Ordering::Relaxed);
            }
        }
        #[cfg(not(feature = "wireless"))]
        if plan.is_none() {
            // `sof_lock` (off by default): the scan time comes from the SOF phase controller, unless scans keep failing
            #[cfg(feature = "sof_lock")]
            if health.faulty() {
                Timer::at(Instant::from_micros(deadline)).await;
            } else {
                sof.wait().await;
                deadline = Instant::now().as_micros();
            }
            #[cfg(not(feature = "sof_lock"))]
            Timer::at(Instant::from_micros(deadline)).await;
        }
        #[cfg(feature = "wireless")]
        if plan.is_none() {
            #[cfg(feature = "sof_lock")]
            if rig.ungated() && period == 125 && !health.faulty() {
                sof.wait().await;
                deadline = Instant::now().as_micros();
            } else {
                deadline = rig.wait(&mut scanner, deadline).await;
            }
            #[cfg(not(feature = "sof_lock"))]
            {
                deadline = rig.wait(&mut scanner, deadline).await;
            }
        }
        let t_wake = cortex_m::peripheral::DWT::cycle_count();
        if plan.is_some() {
            // from the interrupt that woke this task to the task running: the executor's and the other tasks' share
            diag::woke_after(t_wake.wrapping_sub(sampler::word_at()));
        }
        // the one clock reading of the wake: the lateness, the watchdog's healthy mark, the cycle counter's rate
        let woke = Instant::now().as_micros();
        // a scan that begins more than half a period late (a long flash erase, a stalled task)
        #[cfg(not(feature = "sof_lock"))]
        if plan.is_none() {
            let late = woke.saturating_sub(deadline);
            if late > period / 2 {
                diag::LATE_SCANS.fetch_add(1, Ordering::Relaxed);
            }
            // a flash erase during the wait stalls everything; the saves line shows that
            if diag::ERASES.load(Ordering::Relaxed) == erases {
                diag::MAX_LATE_US
                    .fetch_max(late.min(u64::from(u32::MAX)) as u32, Ordering::Relaxed);
            }
        }
        #[cfg(feature = "sof_lock")]
        let _ = erases;
        // every scan that goes through the filter counts: the merged ones too
        diag::SCANS.fetch_add(plan.map_or(1, |n| n.merge + 1), Ordering::Relaxed);
        passes = passes.wrapping_add(1);
        watchdog::pet();
        if !healthy && pass_time(&mut clock, woke).0 >= HEALTHY_MS {
            healthy = true;
            watchdog::healthy();
        }
        let mut t0 = cortex_m::peripheral::DWT::cycle_count();
        diag::clock_sample(passes, t0, woke as u32);
        // Without crosstalk correction the readings come straight out of the DMA buffers, one lookup per key; and at
        // the full rate with the sensors on throughout, a mux state at a time while the next one converts, each
        // key's filter and depth done in that wait (`Scanner::scan_stepped`, `Frontend::step`: the same scan,
        // `common/tests/frontend_step.rs`). Not the first scan (it primes the filter), and not the gated scans on
        // the cell, whose readings `Rig::after_scan` corrects before the filter.
        let mut in_steps = false;
        let scanned = if let Some(Plan {
            lost,
            first,
            merge,
            newest: Some(Newest { seq, in_flight }),
        }) = plan
        {
            // The timer's scans. The pass's times count from its scan's first interrupt.
            t0 = sampler::started(seq);
            let mut overrun = 0;
            let whole = scan_shared(|s| {
                let Shared {
                    front,
                    distance,
                    profiles,
                    ..
                } = s;
                // Older scans waiting with it: the filter, the depth and the learner, and the learner's note as a
                // rest pass leaves it; the engine and what follows it run once, on the newest
                for q in (0..merge).map(|i| first.wrapping_add(i)) {
                    sampler::filter_scan(front, q, false, &mut p.keys, distance, &mut p.stepped);
                    front.finish(p.stepped.deepest());
                    let engine = &profiles.engine;
                    front.note_visited(|i| (engine.actuated(i), engine.actuation(i)));
                    if !steno_common::sampler::intact(q, sampler::progress().0) {
                        overrun += 1;
                    }
                }
                sampler::filter_scan(front, seq, in_flight, &mut p.keys, distance, &mut p.stepped)
            });
            sampler::consumed(lost + overrun, merge, lost + merge + 1);
            if whole {
                in_steps = true;
                Ok(())
            } else {
                Err(scan::ScanTimeout { adc: 0 })
            }
        } else if CROSSTALK_K_Q16 == 0 {
            #[cfg(feature = "wireless")]
            let whole = rig.gated();
            #[cfg(not(feature = "wireless"))]
            let whole = false;
            scan_shared(|s| {
                if whole || !s.front.primed() {
                    return scanner.scan_keys(&mut p.keys);
                }
                let Shared {
                    front, distance, ..
                } = s;
                p.stepped.begin();
                let r = scanner.scan_stepped(|step, read| {
                    front.step(
                        step_keys_of(step),
                        |key| read.key(key),
                        &mut p.keys,
                        distance,
                        &mut p.stepped,
                    );
                });
                if r.is_ok() {
                    in_steps = true;
                } else {
                    // a failed scan leaves the filter and the depths as they were, as the whole scan does
                    front.undo(&mut p.stepped, distance);
                }
                r
            })
        } else {
            scanner
                .scan(&mut grid)
                .map(|()| keys_from_grid(&grid, CROSSTALK_K_Q16, &mut p.keys))
        };
        let t_adc = cortex_m::peripheral::DWT::cycle_count();
        // the ADCs are done: a `gapped` LED frame may start now
        leds::scan_finished();
        if let Err(e) = scanned {
            SCAN_ERRORS.fetch_add(1, Ordering::Relaxed);
            if timed {
                // a step of the timer's scan never came: the loop from here on
                sampler::give_up(&mut scanner, false);
                deadline = Instant::now().as_micros();
            } else {
                diag::ADC_TIMEOUTS[e.adc.min(2)].fetch_add(1, Ordering::Relaxed);
                scanner.recover();
            }
        }
        match health.on_scan(scanned.is_ok()) {
            ScanStep::Use => {}
            ScanStep::Skip => {
                p.rest.clear();
                continue;
            }
            ScanStep::ReleaseAll => {
                p.rest.clear();
                leds::alert(Alert::Error);
                release_all();
                p.fn_light.reset();
                leds::set_rescue(false);
                p.held = Reports::default();
                p.last = Reports::default();
                p.was_busy = false;
                p.mouse.reset();
                p.knobs.reset();
                leds::knob_held([0; 2]);
                p.last_buttons = 0;
                p.last_pad = GamepadReport::ZERO;
                continue;
            }
        }
        // The ADC scan itself (`info`'s "measured", the faults page's longest scan): the loop's from its first select
        // write to its last reading in, the filter of each step inside its wait; the timer's from its first interrupt
        // to the end of its last (`sampler::scan_cycles`: the recent mean and the longest; 0 before its second scan),
        // whenever this task got to it. How old the scan was when its pass began is another number
        // (`diag::sample_age`, page 9).
        let (cycles, longest) = if timed {
            diag::sample_age(t_adc.wrapping_sub(t0));
            sampler::scan_cycles()
        } else {
            let c = t_adc.wrapping_sub(t0);
            (c, c)
        };
        // The pass's clock, read once. The radio board's work after a good scan (the cell's gated scans, the analog
        // readings when due) is asked for first: on nearly every pass there is none (`Rig::after_scan_due`), and
        // when there was, it may have waited, so the clock is read again.
        #[cfg_attr(not(feature = "wireless"), allow(unused_mut))]
        let (mut ms, mut us) = pass_time(&mut clock, Instant::now().as_micros());
        #[cfg(feature = "wireless")]
        // (with the timer running: only in the quiet part of a period, the injected conversion shares ADC1)
        if scanned.is_ok() && rig.after_scan_due(ms) && sampler::quiet() {
            rig.after_scan(&mut scanner, &mut p.keys, ms).await;
            (ms, us) = pass_time(&mut clock, Instant::now().as_micros());
        }
        // Stored as cycles: turning them into nanoseconds is a 64-bit division, which belongs to whoever asks.
        if cycles != 0 {
            SCAN_CYCLES.store(cycles, Ordering::Relaxed);
            diag::MAX_SCAN_CYCLES.fetch_max(longest, Ordering::Relaxed);
        }
        let stamps = Stamps {
            // a timer scan began before this task woke: no stretch between the wake and the scan
            wake: if timed { t0 } else { t_wake },
            start: t0,
            adc: t_adc,
        };
        // Everything after the scan, from the ITCM
        let reported = scan_pass(&mut p, &mut rig, in_steps, stamps, ms, us);
        primed = true;
        #[cfg(feature = "sof_lock")]
        if let Some(work) = reported {
            sof.work(work);
        }
        // The timer's scan follows the host's frames when the bench flag asks; the flag's fall puts it back
        #[cfg(feature = "sof_follow")]
        // (and so does a pass of anything but the timer's scan: the loop, a gated scan, a fault)
        follow.step(
            (sof_follow() || wasd::switched_on()) && in_steps && timed,
            (plan.and_then(|p| p.newest).map_or(0, |n| n.seq), t0),
            diag::first_fifo_cycles(),
            wasd::aim(),
        );
        #[cfg(not(feature = "sof_lock"))]
        let _ = reported;
    }
}

/// No radio and no cell on a wired board: nothing to plan.
#[cfg(not(feature = "wireless"))]
struct Rig;
#[cfg(feature = "wireless")]
type Rig = wireless::Rig;

/// What a full pass's stages hand on (`full_stages`).
struct FullOut {
    reports: Option<Reports>,
    /// The keys' report went first: the pass's end finds the same one, or counts it as replaced.
    went_first: bool,
    any_down: bool,
    gesture_keys: (bool, bool),
    mouse_input: Option<steno_common::mouse::MouseInput>,
    knob: knob::KnobOut,
    /// The cycle counter at the end of the stages before the keymap and at the end of the keymap's (`diag`).
    t_keys: u32,
    t_keymap: u32,
    /// And inside those two: the gestures done (before the keyboard's clock and the steno capture), the reports
    /// built (before mouse, knobs and the calm check) (`diag::edge_split`).
    t_gestures: u32,
    t_reports: u32,
}

/// What a full pass is given by the part of the pass before it (`scan_pass`).
#[derive(Clone, Copy)]
struct FullIn {
    calibrating: bool,
    boot: bool,
    steno_slot: usize,
    probe: Probe,
    /// What `scan_pass` knows of the conditions for the keys' report to go first (`steno_common::early::Gate`): the
    /// pass before was quiet, the steno side rests, its filter's state was touched.
    quiet: bool,
    steno_rests: bool,
    touched: bool,
    /// The cycle counter at the scan's start, at its last key filtered and at the gate (`diag`).
    t0: u32,
    t_adc: u32,
    t_gate: u32,
    ms: u32,
    us: u32,
}

/// A key edge's report first (`steno_common::early`): the keymap's part of the pass for the keys the engine moved,
/// and their report handed to the host now, before the stages that do not make it, when `Gate` is open. The walk
/// that follows gets what was done.
#[cold]
#[inline(never)]
#[cfg_attr(not(feature = "wireless"), allow(unused_variables))]
fn edge_first(
    s: &mut Shared,
    rig: &Rig,
    knobs: &Knobs,
    held: &Reports,
    last: &mut Reports,
    prev_out: &[bool; NUM_KEYS],
    given: &FullIn,
) -> First {
    let gate = Gate {
        quiet: given.quiet,
        steno_rests: given.steno_rests,
        knobs_idle: knobs.idle(),
        #[cfg(feature = "wireless")]
        radio_calm: rig.radio_calm(&s.distance),
        #[cfg(not(feature = "wireless"))]
        radio_calm: true,
        calibrating: given.calibrating,
        touched: given.touched,
        boot: given.boot,
        dry: given.probe.dry,
        steno: given.steno_slot == steno::STENO_SLOT,
        measuring: DEBUG_ON.load(Ordering::Relaxed),
        suspended: SUSPENDED.load(Ordering::Relaxed),
        off: early_off(),
    };
    if !gate.open() {
        return First::default();
    }
    let Shared { kb, profiles, .. } = s;
    let pre =
        steno_common::early::first(profiles, kb, prev_out, steno::text_keys(), given.ms, held);
    if let Some(mut r) = pre.report {
        r.keyboard.merge(profiles.engine.taps());
        if r.keyboard != last.keyboard {
            #[cfg(feature = "wireless")]
            wireless::report(radio_link::report::Report::Keyboard(r.keyboard));
            // the pass's end finds its report sent
            last.keyboard = r.keyboard;
            // the report's own executor takes it from here, in its interrupt, while this pass goes on
            let mut now = 0;
            if give_report(&r, || now = diag::stamp_first(given.t0)) {
                diag::report_first(given.t0, given.t_adc, given.t_gate, now);
            }
        }
    }
    pre
}

/// Puts a report in the report task's slot (the newest wins).
fn signal_report(r: Reports) {
    if REPORTS.signaled() {
        diag::REPORT_DROPS.fetch_add(1, Ordering::Relaxed);
    }
    diag::REPORTS_GIVEN.fetch_add(1, Ordering::Relaxed);
    if r.bootloader {
        BOOT_ASKED.store(now_ms().max(1), Ordering::Relaxed);
    }
    REPORTS.signal(r);
}

/// Hands the pass's report over: with the four movement keys as the WASD fast path has them while it does, and then
/// only if that changes anything. `stamp` (what the report task reads of its times) runs just before it goes: the task
/// preempts this one with it. Returns whether it went.
fn give_report(r: &Reports, stamp: impl FnOnce()) -> bool {
    if wasd::armed() {
        return wasd::give(r, stamp);
    }
    stamp();
    signal_report(*r);
    true
}

/// The keyboard report that reached the endpoint last, unless one is on its way there; one that no report is when the
/// last write failed.
#[cfg(all(feature = "sof_follow", feature = "wireless"))]
fn endpoint_has() -> Option<NkroReport> {
    match WRITE.load(Ordering::Relaxed) {
        _ if REPORTS.signaled() => None,
        WRITING => None,
        FAILED => Some(NkroReport([0xFF; NKRO_REPORT_LEN])),
        _ => Some(KEYBOARD.current()),
    }
}

/// Where the report task is with the report it took: `WRITING` it, done, or the write `FAILED`.
static WRITE: AtomicU8 = AtomicU8::new(0);
const WRITING: u8 = 1;
const FAILED: u8 = 2;
/// When the bootloader key last asked for the reboot, milliseconds (0: it did not): still meant when a newer report has
/// taken its report's place in the slot behind a busy endpoint. Not past a failed write (a cable pulled before it was
/// taken), nor past `BOOT_ASKED_MS`: a computer that was asleep would have the board restart when it wakes up.
static BOOT_ASKED: AtomicU32 = AtomicU32::new(0);
const BOOT_ASKED_MS: u32 = 1000;

/// The bootloader key asks for the reboot, and did so just now.
fn boot_asked() -> bool {
    match BOOT_ASKED.load(Ordering::Relaxed) {
        0 => false,
        at if now_ms().wrapping_sub(at) < BOOT_ASKED_MS => true,
        _ => {
            BOOT_ASKED.store(0, Ordering::Relaxed);
            false
        }
    }
}

/// A pass's keyboard report, changed, handed over at its end. Returns the cycles from the pass's start (`t0`).
#[inline(never)]
fn hand_over(
    r: &Reports,
    went_first: bool,
    dbg_scan: Option<(u32, u32)>,
    t0: u32,
    t_adc: u32,
    edge: &[u32; 5],
) -> Option<u32> {
    // the report that went first is not the one this pass ends with, after dry mode, the typer and the knobs
    if went_first {
        diag::first_wrong();
    }
    if let Some((seq, end)) = dbg_scan {
        if REPORTS.signaled() {
            scan_shared(|s| s.debug.on_report_overwritten());
        }
        REPORT_SEQ.store(seq, Ordering::Relaxed);
        REPORT_END.store(end, Ordering::Relaxed);
    }
    let mut now = 0;
    if !give_report(r, || now = diag::stamp_given(t0, edge)) {
        return None;
    }
    diag::report_given(t0, t_adc, edge, now);
    Some(now.wrapping_sub(t0))
}

/// The stages after the rapid-trigger engine on a pass that does not rest (`steno_common::rest`): the Fn + Space
/// gesture, the radio's chords, the steno capture, key modes, the rescue light, the keymap's presses and releases,
/// profile keys, reports, mouse and knobs. One function of its own, in flash: the pass around it runs from the ITCM
/// (`scan_pass`) and has to stay small, and 98 passes in 100 never come here.
#[inline(never)]
#[cfg_attr(not(feature = "wireless"), allow(unused_variables))]
#[allow(clippy::too_many_arguments)]
fn full_stages(
    s: &mut Shared,
    rig: &mut Rig,
    fn_light: &mut FnLight,
    knobs: &mut Knobs,
    held: &Reports,
    last: &mut Reports,
    prev_out: &mut [bool; NUM_KEYS],
    was_busy: &mut bool,
    rest: &mut Rest,
    given: FullIn,
) -> FullOut {
    // The newest reading decides from the next scan on (`Frontend::set_lead`) when the bench switch asks, outside
    // the steno profile: a stroke's keys are judged by depth and speed as they were tuned, on the filtered travel.
    // (A profile switch and the bench switch both make a pass run in full, so this is always up to date.)
    let engine = &s.profiles.engine;
    s.front.set_lead(
        lead_on() && given.steno_slot != steno::STENO_SLOT,
        engine.steps_stamp(),
        |i| engine.least_step(i),
    );
    // The keys' report first, when nothing but the keymap makes it; the walk below then runs on a keyboard that
    // already has the keys
    let pre = edge_first(s, rig, knobs, held, last, prev_out, &given);
    let FullIn {
        calibrating,
        boot,
        steno_slot,
        probe,
        t_gate,
        ms,
        us,
        ..
    } = given;
    let dwt = cortex_m::peripheral::DWT::cycle_count;
    let mut edges = pre.edges;
    let mut mouse_input = None;
    let mut knob = knob::KnobOut::default();
    // something happened on this pass besides its keys: the next one runs in full too, and no report goes first
    let mut happened = calibrating;
    // Steno with the brain takes its keys out first (`steno.rs`); calibration takes every key. `any_down`
    // is about the fingers, whatever was taken.
    #[cfg_attr(not(feature = "wireless"), allow(unused_mut))]
    let mut scanned = *s.profiles.engine.outputs();
    // The range learner judges presses by whether the key actuated by its own thresholds, before SOCD, the
    // Fn gestures or the radio take keys out (a key they consumed did type) (`frontend::note_down`).
    let actuated: [bool; NUM_KEYS] = core::array::from_fn(|i| s.profiles.engine.actuated(i));
    let actuation: [u16; NUM_KEYS] = core::array::from_fn(|i| s.profiles.engine.actuation(i));
    s.front.note_down(&actuated, &actuation);
    let physical = scanned;
    // Fn + Space, three taps in a row: the raw profile (one tap leaves it). Read from the physical keys, before
    // the radio takes its chords out.
    let raw_tap = if boot || calibrating {
        steno_common::rawgesture::Tap::None
    } else {
        s.profiles.raw_scan(&scanned)
    };
    happened |= raw_tap != steno_common::rawgesture::Tap::None;
    // Fn + a thumb key runs the radio, and a BLE passkey is typed to it
    let stroke_keys = steno::stroke_keys();
    #[cfg(feature = "wireless")]
    if !calibrating {
        rig.radio_keys(
            &mut scanned,
            &s.distance,
            &stroke_keys,
            ms,
            raw_tap != steno_common::rawgesture::Tap::None,
        );
    }
    // without the radio nothing else takes Fn + Space: it is the gesture's, not a space
    #[cfg(not(feature = "wireless"))]
    {
        let _ = raw_tap;
        if !stroke_keys[SPACE_KEY] {
            steno_common::rawgesture::without_fn_space(&mut scanned);
        }
    }
    #[cfg(feature = "wireless")]
    let _ = &stroke_keys;
    // the keys the fingers hold, whatever the profile does with them (a key's mode is latched at key-down)
    let fingers = scanned;
    let t_gestures = dwt();
    // `any_down` feeds the wireless power plan and the dry-mode hold-off
    let steno::Scan {
        keys: mut down,
        any_down,
    } = {
        // The steno slot's depth-stroke settings and depths: used only in the steno profile with the brain
        // alive (`steno_hands::scankeys`); any other profile never looks at them
        if s.profiles.engine.take_stroke_reset() {
            steno::reset_engine();
        }
        let Shared {
            kb, profiles, refs, ..
        } = &mut *s;
        // The layers the steno capture sits under, as they are this scan: a switch and the time first. A window that
        // takes typed text has the steno profile's keys go through the typing profile's keymap
        profiles.set_text_keys(steno::text_keys());
        profiles.sync_keyboard(kb);
        let map = profiles.keymap_for(boot);
        if !pre.ticked {
            kb.tick(map, ms);
        }
        let mut layers = KeymapLayers { kb, map, ms };
        let stroke = profiles.engine.slot(steno::STENO_SLOT).map(|p| &p.stroke);
        let plover_mode = stroke.map_or(plover::Mode::Off, |cfg| cfg.plover);
        let scan = steno::filter(
            steno_slot,
            calibrating,
            scanned,
            stroke.map(|cfg| steno_hands::scankeys::Depths {
                depth: profiles.engine.scaled(),
                cfg,
                refs: &*refs,
                now_us: us,
                actuation: &actuation,
            }),
            plover_mode,
            &mut layers,
            ms,
        );
        // Plover HID: a report when the steno keys changed (never at the scan rate); quiet, only the release
        if let Some(r) = steno::take_plover() {
            happened = true;
            queue_plover(r);
        }
        scan
    };
    let t_keys = dwt();
    let Shared { kb, profiles, .. } = &mut *s;
    let map = profiles.keymap_for(boot);
    // Raw-mode keys go to the host while its heartbeat lasts; a key keeps the mode it went down with.
    let modes = map.modes;
    match profiles.modes.update(&modes, ms, &fingers) {
        Change::RawOn => {
            happened = true;
            push_event(Event::Raw { on: true });
        }
        Change::RawOff => {
            happened = true;
            push_event(Event::Raw { on: false });
        }
        Change::None => {}
    }
    // keymux's WASD for the game in front lasts as long as its heartbeat
    profiles.host_tick(ms);
    let raw = *profiles.modes.raw();
    let map = profiles.keymap_for(boot);
    // Fn tapped twice and held: the rescue light. It only watches the keys (`fnlight`).
    if calibrating {
        fn_light.reset();
    }
    // (the layers a key was pressed on: as they were before the keys of a report that went first)
    let layers = if pre.ticked {
        pre.layers.get()
    } else {
        kb.layers()
    };
    leds::set_rescue(
        !calibrating && fn_light.scan(&physical, |i| fnlight::is_fn(map, layers, i), ms),
    );
    // Knob keys let go at the release point, not by rapid trigger: easing off slows the repeat.
    knob::keep_down(&mut down, kb, &profiles.engine);
    for (i, &d) in down.iter().enumerate() {
        let d = d && !raw[i];
        if d != kb.is_pressed(i) {
            edges = true;
            if d {
                kb.press_in(map, i);
            } else {
                kb.release_in(map, i);
            }
        }
    }
    // Auto rapid trigger follows the layers now on (applied to each key when it is up).
    profiles.sync_rt(kb, boot);
    // A steno stroke that leaves steno (`{:engine:toggle}`): to the typing profile, like its Esc key.
    if steno::take_leave() {
        happened = true;
        if profiles.target_slot() == steno::STENO_SLOT {
            profiles.board_toggle(steno::TYPING_SLOT);
        }
    }
    // Command keys and on-board profile keys.
    while let Some(e) = kb.take_event() {
        happened = true;
        match e {
            BoardEvent::Cmd { id, down } => {
                if profiles.dry.command(id, down, ms) {
                    push_event(Event::Cmd { id, down });
                }
            }
            e @ (BoardEvent::Profile(..) | BoardEvent::GameMode) => {
                profiles.board_event(e);
            }
            BoardEvent::Led(code) => leds::key(code),
        }
    }
    // A profile switch happens now, keys held or not; the host hears of every switch.
    profiles.on_scan();
    if let Some(e) = profiles.take_profile_event() {
        happened = true;
        push_event(Event::Profile(e));
    }
    let busy = kb.busy();
    let stepping = busy || *was_busy || kb.next_deadline().is_some();
    let rebuild = edges || stepping;
    *was_busy = busy;
    let reports = rebuild.then(|| kb.reports());
    let t_reports = dwt();
    // The key status's "down" is what the fingers hold, so a raw key (test mode: the board sends nothing for it)
    // still shows as pressed to the host.
    s.pressed = fingers;
    s.any_pressed = fingers.contains(&true);
    if s.kb.mouse_active() {
        mouse_input = Some(s.kb.mouse_input(s.profiles.engine.scaled()));
    }
    // The analog knobs; calibration presses every key and must send nothing.
    let input = s.kb.take_knobs(s.profiles.engine.scaled());
    if calibrating {
        knobs.reset();
    } else {
        // Shift, either side, selects the microphone's tuning for the volume pair
        let modifiers = reports.as_ref().unwrap_or(held).keyboard.modifiers();
        let shift = modifiers & 0x22 != 0;
        knob = knobs.step(&input, &s.profiles.engine, &s.knobs, shift, ms);
        if knob.led != 0 {
            leds::knob(knob.led);
        }
    }
    leds::knob_held(knob.led_held);
    leds::knob_meter(knob.meter);
    // Fn + G: the next WASD mode (digital, analog, Rocket League, digital ...), once, at key-down. The engine applies
    // it at the start of the next scan.
    if s.kb.take_toggle() {
        happened = true;
        s.profiles.engine.cycle_wasd();
    }
    // for the dry escape gesture: the Esc key and the Fn layer
    let gesture_keys = (physical[steno_common::dry::ESC_KEY], s.kb.fn_held());
    // Quiet: nothing happened on this pass but its keys and their report, and no stage would do anything on the
    // same keys at any later time: the next key's report may go first (`steno_common::early`). Calm: no key
    // either. Only then may the passes after it rest.
    let quiet = !happened
        && !stepping
        && mouse_input.is_none()
        && knob == knob::KnobOut::default()
        && knobs.idle()
        && s.kb.calm()
        && s.profiles.settled()
        && steno::keys_calm();
    #[cfg(feature = "wireless")]
    let quiet = quiet && rig.radio_calm(&s.distance);
    let calm = quiet && !edges && !s.profiles.engine.moved();
    *prev_out = *s.profiles.engine.outputs();
    if wasd::armed() {
        wasd::recheck(s);
    }
    rest.ran(
        calm,
        quiet,
        probe,
        Kept {
            any_down,
            esc: gesture_keys.0,
            fn_held: gesture_keys.1,
        },
    );
    let t_keymap = dwt();
    diag::record_part(pass_phase::KEYS, t_keys.wrapping_sub(t_gate));
    diag::record_part(pass_phase::KEYMAP, t_keymap.wrapping_sub(t_keys));
    FullOut {
        reports,
        went_first: pre.report.is_some(),
        any_down,
        gesture_keys,
        mouse_input,
        knob,
        t_keys,
        t_keymap,
        t_gestures,
        t_reports,
    }
}

/// Measurement mode's record of a scan (`steno_common::debug`): its number and the cycle counter at its end. Off
/// unless a bench asks, so not in the ITCM with the pass.
#[cold]
#[inline(never)]
fn debug_scan(s: &mut Shared, t0: u32) -> (u32, u32) {
    let end = cortex_m::peripheral::DWT::cycle_count();
    // the reports written since the last pass (`hid_task` runs in an interrupt and may not touch `s`)
    while let Ok((seq, scan_end, sent)) = REPORTS_WRITTEN.try_receive() {
        s.debug.on_report_sent(seq, scan_end, sent);
    }
    let (front, out) = (&s.front, s.profiles.engine.outputs());
    let seq = s.debug.on_scan(t0, end, |i| (front.filtered(i), out[i]));
    (seq, end)
}

/// The depth stream's frame for this scan, when the stream's filter wants one (`steno_common::stream`). Called on
/// the scans the pacer picks, with the stream on: not in the ITCM with the pass.
#[cold]
#[inline(never)]
fn stream_frame(s: &mut Shared, us: u32) -> Option<[u8; STREAM_REPORT_LEN]> {
    let outputs = s.profiles.engine.outputs();
    let watch = pk::watched(s.profiles.active_keymap());
    let why = s
        .profiles
        .stream_filter
        .check(us, &s.distance, outputs, watch.as_ref())?;
    let mut flags = 0;
    if s.profiles.engine.wasd_mode() == WasdMode::Analog {
        flags |= stream::flag::ANALOG_WASD;
    }
    if s.kb.mouse_layer() {
        flags |= stream::flag::MOUSE_LAYER;
    }
    s.stream_seq = s.stream_seq.wrapping_add(1);
    Some(
        stream::Frame {
            seq: s.stream_seq,
            flags,
            slot: s.profiles.engine.active_slot() as u8,
            depths: s.distance,
            down: *outputs,
            time_us: us,
            why,
        }
        .encode(),
    )
}

/// The front end's whole pass over a scan that was not filtered in steps (the first scan, the cell's gated scans).
#[cold]
#[inline(never)]
fn front_whole(s: &mut Shared, keys: &[u16; NUM_KEYS]) {
    s.front.process(keys, &mut s.distance);
}

/// The rapid-trigger engine's pass on a scan on which readings led (`Frontend::set_lead`): only presses are theirs.
#[cold]
#[inline(never)]
fn led_rapid_trigger(s: &mut Shared) {
    let engine = &mut s.profiles.engine;
    let leads = s.front.leads();
    // a key on trial is fed its actuation point's depth, for this pass of the engine alone
    let mut fed = s.distance;
    let led = engine.lead_begin(leads, &mut fed);
    s.front.led(led);
    hot::rapid_trigger(engine, &fed);
    engine.lead_end();
}

/// The mouse keys' step for a scan with a mouse key held.
#[cold]
#[inline(never)]
#[cfg_attr(not(feature = "wireless"), allow(unused_variables))]
fn mouse_step(
    mouse: &mut MouseKeys,
    input: &steno_common::mouse::MouseInput,
    rig: &Rig,
) -> MouseReport {
    #[cfg(not(feature = "wireless"))]
    {
        mouse.step(input)
    }
    #[cfg(feature = "wireless")]
    {
        mouse.step_for(input, i32::from(rig.scan_div()))
    }
}

/// A pass after its scan: the front end's last step, the rapid-trigger engine, the gate (does the pass rest?), the
/// stages when it does not (`full_stages`), then the stream, the power plan, dry mode, the typer and the reports.
/// Returns the cycles from the pass's start to a keyboard report handed over, when one was.
///
/// In the ITCM with everything inlined into it (`itcm.rs`): as two pieces of 23 KB and 15 KB in flash, behind an 8 KB
/// instruction cache, a pass that rested spent most of its 72 us fetching its own code. What a rest pass still calls
/// in flash is short (`firmware/README.md`, round four). Anything added here has to fit: the link fails when the
/// ITCM is within 256 bytes of full (`memory.x`; `tools/itcm-budget.sh` prints the table), and what a rest pass does not
/// run belongs in a function of its own (`#[cold]`, `#[inline(never)]`).
#[unsafe(link_section = ".itcm.hot")]
#[inline(never)]
#[cfg_attr(not(feature = "wireless"), allow(unused_variables))]
fn scan_pass(
    p: &mut Pass,
    rig: &mut Rig,
    in_steps: bool,
    stamps: Stamps,
    ms: u32,
    us: u32,
) -> Option<u32> {
    let Stamps {
        wake: t_wake,
        start: t0,
        adc: t_adc,
    } = stamps;
    let mut reported = None;
    let mut dbg_scan = None;
    let mut frame = None;
    let mut pad = GamepadReport::ZERO;
    let mut taps = NkroReport::default();
    let mut mouse_input = None;
    let mut knob = knob::KnobOut::default();
    let mut gaming = false;
    let mut went_first = false;
    let mut open = false;
    // Dry mode: everything runs, only the output to the host is cut (`steno_common::dry`).
    let dry = scan_shared(|s| {
        if DRY_CLEAR.swap(false, Ordering::Relaxed) {
            s.profiles.dry.reset();
        }
        s.profiles.dry.quiet(ms)
    });
    // A rest pass part by part (`diag::record_rest`, `rest_part`): the cycle counter at the end of each
    let mut marks = [0u32; rest_part::COUNT];
    let mut rested = false;
    // A full pass's marks for the report's latency (`diag::report_given`): the gate, the stages before the keymap,
    // the keymap. All the same on a rest pass.
    let mut edge = [0u32; 5];
    let (calibrating, reports, unsettled, gesture_keys) = scan_shared(|s| {
        let dwt = cortex_m::peripheral::DWT::cycle_count;
        let t_in = dwt();
        s.calibrator.feed(&p.keys);
        let calibrating = matches!(
            s.calibrator.phase(),
            Phase::Rest | Phase::RestDone | Phase::Press
        );
        // Filter, calibrated depth and rest tracking: one pass, no division (`frontend`). The calibration
        // procedure measures the rest itself, so tracking pauses while it runs.
        s.front.set_tracking(!calibrating);
        s.front.set_learning(!calibrating);
        if in_steps {
            // every key has been through the filter during the scan: the rest of the front end's pass
            s.front.finish(p.stepped.deepest());
        } else {
            front_whole(s, &p.keys);
        }
        autocal::on_scan(s, ms);
        s.raw = p.keys;
        let t_front = dwt();
        // Pending profile switches and live edits take effect here, between scans, never in the middle of one;
        // then rapid trigger per key and SOCD per pair give the keys that are down.
        let slot = s.profiles.target_slot();
        let boot = BOOT_PROTOCOL.load(Ordering::Relaxed);
        gaming = !boot && s.profiles.engine.active_slot() == steno::GAMING_SLOT;
        if wasd::armed() {
            wasd::rapid_trigger(
                s,
                !(calibrating || boot || dry),
                &mut p.last,
                &mut p.last_pad,
            );
        } else if s.front.leads().is_empty() && !s.profiles.engine.on_trial() {
            hot::rapid_trigger(&mut s.profiles.engine, &s.distance);
        } else {
            led_rapid_trigger(s);
        }
        let t_rt = dwt();
        // The steno side as it is now (every pass), then: does anything after the engine have work on this pass?
        // Not when the pass before was calm, no key moved and nothing those stages read has changed
        // (`steno_common::rest`): then the pass rests.
        let steno_slot = if boot { 1 } else { slot };
        let before = steno::before_scan(
            boot,
            dry,
            ms,
            steno_slot,
            s.profiles.engine.slot(steno::STENO_SLOT).map(|p| &p.stroke),
        );
        let t_prelude = dwt();
        let probe = Probe {
            epoch: SHARED_EPOCH.load(Ordering::Relaxed),
            slot: slot as u8,
            boot,
            dry,
            host_alive: s.profiles.modes.host_alive(ms),
            brain: before.brain,
            leave: before.leave,
        };
        let moved = calibrating
            || rest_off()
            || before.touched
            || s.profiles.engine.moved()
            || match before.depths {
                DepthsRead::No => false,
                DepthsRead::Scaled => s.profiles.engine.scaled_moved(),
                DepthsRead::Always => true,
            };
        #[cfg(feature = "wireless")]
        let moved = moved || !rig.radio_calm(&s.distance);
        // (asked before `rests`, which forgets the pass before when it says no)
        let quiet = p.rest.quiet_at(&probe);
        // the WASD fast path lets go when this pass's report is not the keymap's alone
        open = before.first && !(calibrating || boot || dry);
        if !open && wasd::armed() {
            wasd::close(s, &mut p.last, &mut p.last_pad);
        }
        let resting = p.rest.rests(&probe, moved);
        let t_gate = dwt();
        diag::record_part(pass_phase::FRONT, t_front.wrapping_sub(t_in));
        diag::record_part(pass_phase::RT, t_rt.wrapping_sub(t_front));
        diag::record_part(pass_phase::GATE, t_gate.wrapping_sub(t_rt));
        let (reports, any_down, gesture_keys) = if let Some(kept) = resting {
            // A rest pass. What the skipped stages would have left behind that is not already there: the range
            // learner's note for the key the filter visited on this pass, and the depths in the knobs' history.
            let engine = &s.profiles.engine;
            s.front
                .note_visited(|i| (engine.actuated(i), engine.actuation(i)));
            p.knobs.rest(engine, ms);
            (None, kept.any_down, (kept.esc, kept.fn_held))
        } else {
            let full = full_stages(
                s,
                rig,
                &mut p.fn_light,
                &mut p.knobs,
                &p.held,
                &mut p.last,
                &mut p.prev_out,
                &mut p.was_busy,
                &mut p.rest,
                FullIn {
                    calibrating,
                    boot,
                    steno_slot,
                    probe,
                    quiet,
                    steno_rests: before.first,
                    touched: before.touched,
                    t0,
                    t_adc,
                    t_gate,
                    ms,
                    us,
                },
            );
            mouse_input = full.mouse_input;
            knob = full.knob;
            went_first = full.went_first;
            edge = [
                t_gate,
                full.t_keys,
                full.t_keymap,
                full.t_gestures,
                full.t_reports,
            ];
            (full.reports, full.any_down, full.gesture_keys)
        };
        let t_stages = dwt();
        // Measurement mode: read-only, after everything above has run; one load and branch when it is off.
        if DEBUG_ON.load(Ordering::Relaxed) {
            dbg_scan = Some(debug_scan(s, t0));
        }
        if s.stream.tick() {
            frame = stream_frame(s, us);
        }
        pad = s.profiles.engine.gamepad();
        taps = *s.profiles.engine.taps();
        let t_stream = dwt();
        #[cfg(feature = "wireless")]
        {
            let slot = s.profiles.engine.active_slot();
            if rig.update(s, &mut p.knobs, any_down, slot == steno::STENO_SLOT, ms) {
                // the cable was plugged or unplugged: start over as the other keyboard (on the cell the rail
                // may be gated off right now: switched on first, or the bootloader reads a press)
                lykboard_board::wireless::keep(slot as u8, !rig.usb_boot());
                lykboard_board::wireless::reset_with_sensors_on(
                    steno_common::diag::StopReason::CABLE,
                );
            }
        }
        #[cfg(not(feature = "wireless"))]
        let _ = any_down;
        let t_tail = dwt();
        rested = resting.is_some();
        marks[rest_part::AFTER] = t_in;
        marks[rest_part::FRONT] = t_front;
        marks[rest_part::RT] = t_rt;
        marks[rest_part::PRELUDE] = t_prelude;
        marks[rest_part::GATE] = t_gate;
        marks[rest_part::NOTES] = t_stages;
        marks[rest_part::STREAM] = t_stream;
        marks[rest_part::POWER] = t_tail;
        diag::record_part(pass_phase::TAIL, t_tail.wrapping_sub(t_stages));
        diag::record_part(
            if resting.is_some() {
                pass_phase::REST
            } else {
                pass_phase::FULL
            },
            t_tail.wrapping_sub(t_in),
        );
        // for the dry hold-off: a finger on a key, or a tap still to come from one
        (
            calibrating,
            reports,
            any_down || s.kb.pending(),
            gesture_keys,
        )
    });
    diag::RESTED.store(p.rest.rested, Ordering::Relaxed);
    diag::FULL.store(p.rest.full, Ordering::Relaxed);
    let t_engine = cortex_m::peripheral::DWT::cycle_count();
    if let Some(f) = frame {
        STREAM.signal(f);
    }

    // Calibration presses every key: type nothing while it runs.
    if let Some(r) = reports {
        p.held = r;
    }
    let mut m = MouseReport::ZERO;
    let mut wake = false;
    // Nothing goes out while dry, nor after it until every finger is up (`dry::Dry::suppress`)
    let quiet = scan_shared(|s| {
        let (esc, func) = gesture_keys;
        s.profiles.dry.watch(esc, func, &p.held.keyboard, ms);
        s.profiles.dry.suppress(ms, unsettled)
    });
    marks[rest_part::DRY] = cortex_m::peripheral::DWT::cycle_count();
    let r = if calibrating || quiet {
        steno::interrupt();
        pad = GamepadReport::ZERO;
        p.mouse.reset();
        Reports::default()
    } else {
        match mouse_input {
            Some(input) => m = mouse_step(&mut p.mouse, &input, rig),
            None => p.mouse.reset(),
        }
        let mut r = p.held;
        r.keyboard.merge(&taps);
        // An arrow knob's step
        if knob.key != 0 {
            r.keyboard.set(knob.key);
        }
        m.wheel = m.wheel.saturating_add(knob.wheel);
        m.pan = m.pan.saturating_add(knob.pan);
        steno::observe(&mut r.keyboard, m.buttons, gaming, ms);
        // A knob step takes the consumer report while it is down.
        let mut consumer = if knob.consumer == 0 {
            r.consumer.usage()
        } else {
            knob.consumer
        };
        let suspended = SUSPENDED.load(Ordering::Relaxed);
        let delivered = !REPORTS.signaled();
        #[cfg(feature = "wireless")]
        let delivered = delivered && wireless::paced(ms);
        // (text that came up in this very pass: the four keys go back first, before the next pass's engine)
        if !wasd::holds_typer() {
            wake = steno::typing(&mut r.keyboard, &mut consumer, ms, delivered, suspended);
        }
        r.consumer = ConsumerReport::new(consumer);
        r
    };
    marks[rest_part::TYPER] = cortex_m::peripheral::DWT::cycle_count();
    if !m.is_still() || m.buttons != p.last_buttons {
        p.last_buttons = m.buttons;
        queue_mouse(m);
    }
    if pad != p.last_pad {
        if !wasd::has_pad() {
            GAMEPAD.signal(pad);
        }
        p.last_pad = pad;
    }
    if r.consumer != p.last.consumer {
        CONSUMER.signal(r.consumer);
        #[cfg(feature = "wireless")]
        wireless::report(radio_link::report::Report::Consumer(r.consumer));
    }
    #[cfg(feature = "wireless")]
    if r.keyboard != p.last.keyboard {
        wireless::report(radio_link::report::Report::Keyboard(r.keyboard));
    }
    if r.keyboard != p.last.keyboard || r.bootloader != p.last.bootloader {
        reported = hand_over(&r, went_first, dbg_scan, t0, t_adc, &edge);
    }
    if (wake || r != p.last)
        && SUSPENDED.load(Ordering::Relaxed)
        && with_suspend(|s| s.may_wake(ms))
    {
        WAKE.signal(());
    }
    p.last = r;
    if wasd::any() {
        wasd::end_of_pass(p, open, t0);
    }
    let t_end = cortex_m::peripheral::DWT::cycle_count();
    if in_steps {
        diag::STEPPED.fetch_add(1, Ordering::Relaxed);
    }
    if rested {
        marks[rest_part::TOP] = t_adc;
        marks[rest_part::REPORTS] = t_end;
        diag::record_rest(t0.wrapping_sub(t_wake), &marks);
    }
    diag::record_phases([
        t_adc.wrapping_sub(t0),
        t_engine.wrapping_sub(t_adc),
        t_end.wrapping_sub(t_engine),
        t_end.wrapping_sub(t0),
    ]);
    reported
}

/// carries on (status, DFU, calibration commands).
fn release_all() {
    wasd::drop_keys();
    with_shared(|s| {
        s.kb = Keyboard::new();
        s.kb.switch_to(s.profiles.active_keymap());
        s.pressed = [false; NUM_KEYS];
        s.any_pressed = false;
        s.distance = [0; NUM_KEYS];
    });
    steno::release_all();
    #[cfg(feature = "wireless")]
    {
        wireless::report(radio_link::report::Report::Keyboard(NkroReport::default()));
        wireless::report(radio_link::report::Report::Consumer(
            ConsumerReport::default(),
        ));
    }
    if REPORTS.signaled() {
        diag::REPORT_DROPS.fetch_add(1, Ordering::Relaxed);
    }
    diag::REPORTS_GIVEN.fetch_add(1, Ordering::Relaxed);
    diag::report_untimed();
    REPORTS.signal(Reports::default());
    CONSUMER.signal(ConsumerReport::default());
    GAMEPAD.signal(GamepadReport::ZERO);
    queue_mouse(MouseReport::ZERO);
}

/// The vendor task's beat: a calibration whose host went quiet for `CAL_IDLE_TIMEOUT` (calib killed, cable out) is
/// aborted, so the board does not stay mute (it types nothing while calibrating); the learner's store is written
/// when a save is due (`autocal::maybe_store`).
fn vendor_tick(store: &mut store::Store, last_request: Instant) {
    if last_request.elapsed() >= CAL_IDLE_TIMEOUT {
        with_shared(|s| {
            if s.calibrator.phase() != Phase::Idle {
                s.calibrator.abort();
            }
        });
    }
    autocal::maybe_store(store);
}

#[embassy_executor::task]
async fn vendor_task(
    rw: HidReaderWriter<'static, UsbDriver, VENDOR_REPORT_LEN, VENDOR_REPORT_LEN>,
    mut store: store::Store,
) -> ! {
    let (mut reader, mut writer) = rw.split();
    let mut buf = [0u8; VENDOR_REPORT_LEN];
    let mut last_request = Instant::now();
    // The vendor task's own beat (`vendor_tick`): not reset by requests, so a host that polls all the time
    // (keymux's heartbeat) or no USB at all does not hold off the learner's saves or the calibration timeout.
    let mut next_tick = Instant::now() + VENDOR_TICK;
    loop {
        // Events for the host go out in between requests.
        match select4(
            reader.read(&mut buf),
            Timer::at(next_tick),
            EVENTS.receive(),
            steno::OUT.wait(),
        )
        .await
        {
            Either4::First(Ok(n)) if n > 0 => last_request = Instant::now(),
            Either4::First(_) => {
                // not configured (no USB, wireless on battery): wait for it, and keep the beat meanwhile
                if matches!(
                    select(reader.ready(), Timer::at(next_tick)).await,
                    Either::Second(())
                ) {
                    vendor_tick(&mut store, last_request);
                    next_tick = Instant::now() + VENDOR_TICK;
                }
                continue;
            }
            Either4::Fourth(()) => {
                // Tag-team reports: update answers the brain gave, Unicode, offload questions, engine commands
                while let Some(r) = steno::take_report() {
                    let _ = with_timeout(Duration::from_millis(20), writer.write(&r)).await;
                }
                // A stroke chose another Unicode input mode (one flash sector, a few hundred ms)
                if let Some(mode) = steno::take_save() {
                    let _ = store.save_setting(mode);
                }
                continue;
            }
            Either4::Second(()) => {
                vendor_tick(&mut store, last_request);
                next_tick = Instant::now() + VENDOR_TICK;
                continue;
            }
            Either4::Third(e) => {
                // Never let a host that does not read the interface hold up the answers.
                let _ = with_timeout(Duration::from_millis(20), writer.write(&e.encode())).await;
                continue;
            }
        }
        // Protocol 6: the steno / tag-team range (`steno.rs`, `steno_hands::tagteam`). Some answers come later,
        // through the outbox; some reports get none.
        if (pk::cmd::STENO_FIRST..=pk::cmd::STENO_LAST).contains(&buf[0]) {
            if buf[0] == steno_protocol::tagteam::cmd::SETTINGS_FINGERPRINT {
                steno::set_settings(store.fingerprint());
            }
            if let Some(a) = steno::vendor_request(&buf, now_ms()) {
                let _ = writer.write(&a).await;
            }
            while let Some(r) = steno::take_report() {
                let _ = with_timeout(Duration::from_millis(20), writer.write(&r)).await;
            }
            if let Some(mode) = steno::take_save() {
                let _ = store.save_setting(mode);
            }
            continue;
        }
        // The radio and the power state (`radio_link::vendor`)
        #[cfg(feature = "wireless")]
        if (radio_link::vendor::cmd::FIRST..=radio_link::vendor::cmd::LAST).contains(&buf[0]) {
            let _ = writer.write(&wireless::vendor_request(&buf)).await;
            // the switch rule changed (one flash sector, a few hundred ms)
            if let Some(flags) = wireless::take_flags_save() {
                let _ = store.save_flags(flags);
            }
            continue;
        }
        // The knob settings (`protocol_knob`)
        if (knobp::cmd::FIRST..=knobp::cmd::LAST).contains(&buf[0]) {
            let a = knob_request(&buf, &mut store);
            let _ = writer.write(&a).await;
            continue;
        }
        // Protocol 6 addition: the LED commands (`protocol_led`)
        if (ledp::cmd::FIRST..=ledp::cmd::LAST).contains(&buf[0]) {
            let a = led_request(&buf, &mut store);
            let _ = writer.write(&a).await;
            continue;
        }
        if buf[0] == pk::cmd::HOST_HEARTBEAT {
            steno::host_seen(now_ms());
        }
        let answer = match Request::decode_checked(&buf) {
            Ok(req) => {
                // the stack's high-water mark, walked in slices that let the scan run (`diag::measure_stack`)
                if req == (Request::Diag { page: 0 }) {
                    diag::measure_stack().await;
                }
                let resp = handle(req, &mut store);
                let a = resp.encode();
                let _ = writer.write(&a).await;
                autocal::maybe_store(&mut store);
                if req == Request::Bootloader {
                    leds::alert(Alert::Dfu);
                    Timer::after_millis(50).await;
                    reboot_into_bootloader(steno_common::diag::StopReason::BOOT_COMMAND);
                }
                continue;
            }
            // Protocol 5 commands live in their own module.
            Err(Status::UnknownCommand) => match pk::Request::decode_checked(&buf) {
                Ok(req) => {
                    let now = now_ms();
                    // a request that only reads leaves the passes resting (`reads_only`)
                    if !req.reads_only() {
                        shared_touched();
                    }
                    scan_shared(|s| s.profiles.handle_keymap(&req, &s.kb, now)).encode()
                }
                Err((status, detail)) => pk::Response::Ack {
                    cmd: buf[0],
                    status,
                    detail,
                }
                .encode(),
            },
            Err(status) => ack(buf[0], status, 0).encode(),
        };
        let _ = writer.write(&answer).await;
    }
}

/// The knob commands 0xD0-0xDF: settings in RAM at once, `Save` writes the store.
fn knob_request(
    buf: &[u8; VENDOR_REPORT_LEN],
    store: &mut store::Store,
) -> [u8; VENDOR_REPORT_LEN] {
    let req = match knobp::Request::decode(buf) {
        Ok(r) => r,
        Err(answer) => return answer.encode(),
    };
    let (answer, save, settings) = with_shared(|s| {
        let Shared {
            knobs, calibrator, ..
        } = s;
        // While calibrating, what has been measured so far; otherwise what is in use
        let live = calibrator.phase() == Phase::Press;
        let stored = knobs.speeds;
        let (answer, save) = knobp::handle(req, knobs, |k| {
            if live {
                calibrator.release_speed(k)
            } else {
                stored[k]
            }
        });
        (answer, save, *knobs)
    });
    if save && !save_pages(store, |p| p.knobs = knobp::to_page(&settings)) {
        leds::alert(Alert::Error);
        return ack(buf[0], Status::FlashError, 0).encode();
    }
    answer.encode()
}

/// The LED commands 0xC0-0xCF: settings in RAM at once, `Save` writes the store.
fn led_request(buf: &[u8; VENDOR_REPORT_LEN], store: &mut store::Store) -> [u8; VENDOR_REPORT_LEN] {
    use steno_common::ledsvc::Reply;
    let cmd = buf[0];
    let req = match ledp::Request::decode(buf) {
        Ok(r) => r,
        Err((status, detail)) => return ack(cmd, status, detail).encode(),
    };
    match leds::handle(req, now_ms()) {
        Reply::Status(st) => st.encode(cmd),
        Reply::Ack(status, detail) => ack(cmd, status, detail).encode(),
        Reply::Save(cfg) => {
            if save_pages(store, |p| p.leds = cfg.to_page()) {
                leds::saved(cfg);
                ack(cmd, Status::Ok, 0).encode()
            } else {
                leds::alert(Alert::Error);
                ack(cmd, Status::FlashError, 0).encode()
            }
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
        Request::Diag { page } => {
            return match page {
                0 => Response::DiagFaults(diag::faults()),
                1 => Response::DiagBus(diag::bus()),
                #[cfg(feature = "wireless")]
                3 => Response::DiagPower(wireless::diag_power()),
                4 => Response::DiagScan(diag::scan()),
                #[cfg(feature = "tasktime")]
                6 => Response::DiagPass(diag::pass()),
                7 => Response::DiagRest(diag::rest()),
                8 => Response::DiagSampler(diag::sampler()),
                9 => Response::DiagEdge(diag::edge()),
                11 => Response::DiagWasd(wasd::diag()),
                12 => Response::DiagMeter(wasd::meter()),
                10 => Response::DiagFirst(diag::first(peek_shared(|s| {
                    (s.front.lead(), s.front.lead_visits())
                }))),
                5 => Response::DiagTasks(lykboard_board::tasktime::snapshot(
                    lykboard_board::leds::hclk_hz(),
                )),
                #[cfg(not(feature = "tasktime"))]
                5 => ack(cmd::DIAG, Status::BadArgument, 5),
                _ => Response::DiagLeds(leds::diag()),
            };
        }
        Request::SuspendPolicy { policy } => {
            if let Some(p) = policy {
                // gating needs the sensor-rail transistor, which the wireless board (rev C) has
                if cfg!(not(feature = "wireless")) && p == Policy::GateSensors {
                    return ack(cmd::SUSPEND_POLICY, Status::BadArgument, 0);
                }
                with_suspend(|s| s.set_policy(p));
                diag::SUSPEND_POLICY.store(p as u8, Ordering::Relaxed);
            }
            return ack(
                cmd::SUSPEND_POLICY,
                Status::Ok,
                u16::from(diag::SUSPEND_POLICY.load(Ordering::Relaxed)),
            );
        }
        _ => {}
    }
    // A request that is not the measurement mode's or the profiles' goes through both untouched, and one that only
    // reads changes nothing (`Request::reads_only`): the scan's passes rest on. Anything else makes the next one
    // run in full, as every `with_shared` does.
    if let Some(r) = scan_shared(|s| {
        let r = s.debug.handle(&req);
        DEBUG_ON.store(s.debug.enabled(), Ordering::Relaxed);
        r
    }) {
        shared_touched();
        return r;
    }
    let handled = scan_shared(|s| s.profiles.handle(&req));
    if !matches!(handled, Handled::NotProfile) && !req.reads_only() {
        shared_touched();
    }
    match handled {
        Handled::Reply(r) => return r,
        Handled::Save { slot } => return save_profile(slot, store),
        Handled::NotProfile => {}
    }
    match req {
        Request::Info => {
            let mut version = [0u8; 24];
            let v = VERSION.as_bytes();
            let n = v.len().min(version.len());
            version[..n].copy_from_slice(&v[..n]);
            // The per-key settings are in the profile; show key 0 of the active slot (all keys are equal unless
            // edited, and `lykboard-calib profile get` shows every key).
            let (page_error, k0) = peek_shared(|s| {
                (
                    protocol::page_error_code(s.cal.page_error),
                    s.profiles
                        .engine
                        .slot(s.profiles.engine.active_slot())
                        .map_or_else(KeyParams::typing, |p| p.keys[0]),
                )
            });
            Response::Info(Info {
                protocol: protocol::PROTOCOL_VERSION,
                num_keys: NUM_KEYS as u8,
                num_mux: NUM_MUX as u8,
                table_hash: TABLE_HASH,
                page_error,
                // the timer's scan by its own arithmetic, or the loop's
                scan_ns_calc: if sampler::running() {
                    steno_common::sampler::CHAIN_NS
                } else {
                    full_scan_ns()
                },
                scan_ns_measured: (SCAN_CYCLES.load(Ordering::Relaxed) as u64 * 1_000_000_000
                    / clocks::SYSCLK_HZ as u64) as u32,
                scan_errors: SCAN_ERRORS.load(Ordering::Relaxed),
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
            // read only: keymux asks a thousand times a second, and the passes rest through it
            peek_shared(|s| {
                for (n, k) in keys.iter_mut().take(count).enumerate() {
                    let i = first + n;
                    let mut flags = if s.pressed[i] { flag::PRESSED } else { 0 };
                    let mut flags2 = 0;
                    let (rest, bottom, noise, noise_bottom) = match s.cal.keys[i] {
                        // a fixed calibration: shown as calibrated (an older host shows its numbers), and as no switch
                        KeyCalibration::NoSwitch(c) => {
                            flags |= flag::CALIBRATED;
                            flags2 |= flag2::NO_SWITCH;
                            (c.rest, c.bottom, c.noise, c.noise_bottom)
                        }
                        KeyCalibration::Calibrated(c) => {
                            flags |= flag::CALIBRATED;
                            if c.clipping() {
                                flags |= flag::CLIPPING;
                            }
                            if c.noisy() {
                                flags |= flag::NOISY;
                            }
                            (c.rest, c.bottom, c.noise, c.noise_bottom)
                        }
                        KeyCalibration::Disabled => {
                            flags |= flag::DISABLED;
                            (0, 0, 0, 0)
                        }
                        // Learned on the fly: the learned rest and bottom, noise not measured; the learner's state in
                        // flag bits 6-7
                        KeyCalibration::Fallback { .. } => {
                            if let Some(l) = s.front.learn_info(i) {
                                flags |= flag::learn_state_bits(l.state);
                            }
                            // the measured noise is live as well
                            let (n, nb) = s.front.learn_info(i).map_or((0, 0), |l| {
                                (l.measured.rest_noise, l.measured.bottom_noise)
                            });
                            let learned = s.front.learned(i);
                            if learned.is_some() {
                                flags |= flag::LEARNED;
                            }
                            // no press learned yet: the rest level in use
                            learned.map_or_else(
                                || (s.front.rest(i), 0, n, nb),
                                |c| (c.rest, c.bottom, n, nb),
                            )
                        }
                    };
                    *k = KeyStatus {
                        raw: s.raw[i],
                        distance: s.distance[i],
                        rest,
                        bottom,
                        noise,
                        noise_bottom,
                        flags,
                        flags2,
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
        Request::CalSaveDone => autocal::save_done(store),
        Request::CalSave { partial } => {
            // keys without a switch that this run did not register are not missing and keep their entry
            let page: Result<CalPage, CalError> =
                with_shared(|s| s.calibrator.finish_keeping(&s.cal, partial));
            match page {
                Err(CalError::WrongPhase) => ack(cmd::CAL_SAVE, Status::WrongPhase, 0),
                Err(CalError::KeysMissing { first, .. }) => {
                    ack(cmd::CAL_SAVE, Status::KeysMissing, first as u16)
                }
                Ok(page) => {
                    // the rest noise has the radio's in it when the link was up (wireless, or the bench flag)
                    #[cfg(feature = "wireless")]
                    let page = CalPage {
                        radio: wireless::radio_streaming(),
                        ..page
                    };
                    let speeds = with_shared(|s| s.calibrator.release_speeds());
                    // the stored tunings stay as they are; only the measured speeds are new
                    let stored = save_pages(store, |p| {
                        p.cal = page.serialize();
                        let mut knobs = knobp::from_page(&p.knobs);
                        knobs.speeds = speeds;
                        p.knobs = knobp::to_page(&knobs);
                    });
                    with_shared(|s| {
                        if stored {
                            s.cal = Calibration::from_page(&page);
                            s.front.set_calibration(&s.cal);
                            s.knobs.speeds = speeds;
                            refresh_refs(s);
                            #[cfg(feature = "wireless")]
                            wireless::calibration_changed();
                        }
                        s.calibrator.abort();
                    });
                    let disabled = page.keys.iter().filter(|k| k.disabled()).count();
                    ack(
                        cmd::CAL_SAVE,
                        if stored {
                            Status::Ok
                        } else {
                            Status::FlashError
                        },
                        disabled as u16,
                    )
                }
            }
        }
        Request::CalAbort => {
            with_shared(|s| s.calibrator.abort());
            ack(cmd::CAL_ABORT, Status::Ok, 0)
        }
        Request::CalReset => {
            if save_pages(store, |p| {
                p.cal.fill(0xFF);
                let mut knobs = knobp::from_page(&p.knobs);
                knobs.speeds = [0; NUM_KEYS];
                p.knobs = knobp::to_page(&knobs);
            }) {
                with_shared(|s| {
                    s.knobs.speeds = [0; NUM_KEYS];
                    s.cal = Calibration::fallback(&s.boot_rest, &s.boot_noise, PageError::Erased);
                    refresh_refs(s);
                    s.front.set_calibration(&s.cal);
                    #[cfg(feature = "wireless")]
                    wireless::calibration_changed();
                    s.calibrator.abort();
                });
                ack(cmd::CAL_RESET, Status::Ok, 0)
            } else {
                ack(cmd::CAL_RESET, Status::FlashError, 0)
            }
        }
        Request::Stream { every } => {
            with_shared(|s| s.stream.set(every));
            ack(cmd::STREAM, Status::Ok, every)
        }
        Request::LearnStatus { first } => {
            let first = first as usize;
            let count = (NUM_KEYS - first).min(KEYS_PER_LEARN);
            let mut keys = [LearnEntry::default(); KEYS_PER_LEARN];
            let median = peek_shared(|s| {
                for (n, k) in keys.iter_mut().take(count).enumerate() {
                    let i = first + n;
                    if let KeyCalibration::NoSwitch(c) = s.cal.keys[i] {
                        *k = LearnEntry {
                            state: LearnEntry::STATE_NO_SWITCH,
                            way: if c.bottom >= c.rest {
                                LearnEntry::WAY_RISING
                            } else {
                                LearnEntry::WAY_FALLING
                            },
                            settled: true,
                            rest: c.rest,
                            span: c.span(),
                            estimate: c.span(),
                            ..LearnEntry::default()
                        };
                    } else if let Some(l) = s.front.learn_info(i) {
                        let sat = |v: u16| v.min(255) as u8;
                        *k = LearnEntry {
                            state: l.state as u8,
                            way: LearnEntry::way_code(l.way),
                            settled: l.settled,
                            misfit: l.misfit,
                            rest: s.front.rest(i),
                            span: l.span,
                            estimate: l.estimate,
                            presses: l.presses,
                            rest_noise: sat(l.measured.rest_noise),
                            bottom_noise: sat(l.measured.bottom_noise),
                            spring: match l.measured.spring_speed(steno_common::settings::SCAN_HZ) {
                                0 => s.knobs.speeds[i],
                                v => v,
                            },
                        };
                    }
                }
                s.front.median_span().unwrap_or(0)
            });
            Response::LearnStatus {
                first: first as u8,
                count: count as u8,
                median,
                keys,
            }
        }
        Request::CalWipe { key: Some(k) } => autocal::wipe(usize::from(k), store),
        Request::CalNoSwitch {
            clear,
            force,
            rest_mv,
            bottom_mv,
            target,
        } => autocal::no_switch(clear, force, rest_mv, bottom_mv, &target, store),
        Request::CalWipe { key: None } => match handle(Request::CalReset, store) {
            Response::Ack { status, .. } => ack(cmd::CAL_WIPE, status, 0xFF),
            other => other,
        },
        Request::Bootloader => ack(cmd::BOOTLOADER, Status::Ok, 0),
        // Answered above by `ProfileService`; kept here so the match stays exhaustive without a panic path.
        Request::ProfileInfo
        | Request::ActivateProfile { .. }
        | Request::GetProfile { .. }
        | Request::GetSocd { .. }
        | Request::SetKeyParams { .. }
        | Request::SetSocd { .. }
        | Request::SaveProfile { .. }
        | Request::SaveGamingBoot
        | Request::LoadDefaults { .. }
        | Request::GetExtras { .. }
        | Request::SetExtras { .. }
        | Request::GetBind { .. }
        | Request::SetBind { .. }
        | Request::ToggleWasd
        | Request::GetStroke { .. }
        | Request::SetStroke { .. }
        | Request::GetReach { .. }
        | Request::SetReach { .. }
        | Request::DebugConfig(_)
        | Request::DebugStatus
        | Request::DebugDrain { .. }
        | Request::Diag { .. }
        | Request::SuspendPolicy { .. } => ack(0, Status::UnknownCommand, 0),
    }
}

/// Reads the stored pages, lets `change` edit them, and saves a new store image (the old one stays until the new
/// one is verified; nothing is written if nothing changed). True when the pages are in flash.
fn save_pages(store: &mut store::Store, change: impl FnOnce(&mut store::Pages)) -> bool {
    let mut pages = store::Pages::empty();
    store.read(&mut pages);
    change(&mut pages);
    store.save(&pages).is_ok()
}

/// `SaveProfile`: the slot's profile and keymap from RAM go into the stored pages (other slots as stored, see
/// `ProfileService`), then one store image is written (the keyboard stalls for one 16 KB erase) and read back.
fn save_profile(slot: usize, store: &mut store::Store) -> Response {
    let mut pages = store::Pages::empty();
    store.read(&mut pages);
    let base = ProfileSet::deserialize(&pages.profiles).ok();
    let base_keymaps = KeymapSet::deserialize(&pages.keymaps).ok();
    let planned = with_shared(|s| {
        Ok::<_, Response>((
            s.profiles.plan_save(slot, base)?,
            s.profiles.plan_keymap_save(slot, base_keymaps)?,
        ))
    });
    let (set, keymaps) = match planned {
        Ok(p) => p,
        Err(r) => return r,
    };
    pages.profiles = set.serialize();
    pages.keymaps = keymaps.serialize();
    let t0 = cortex_m::peripheral::DWT::cycle_count();
    let saved = store.save(&pages);
    diag::record_save(cortex_m::peripheral::DWT::cycle_count().wrapping_sub(t0));
    if saved.is_err() {
        return ProfileService::flash_error();
    }
    with_shared(|s| {
        s.profiles.commit_keymap_save();
        s.profiles.commit_save(&set)
    })
}
