//! The keyboard's radio module (nRF52840): BLE HID or the 2.4 GHz link to the dongle, one at a time, driven by the
//! F723 over a UART.
//!
//! - `host`: the UART to the F723 (running only while it raises WAKE).
//! - `esb`: the 2.4 GHz link (`radio_link::air`).
//! - `ble`: BLE HID (Nordic's SoftDevice Controller under the TrouBLE host), `SLOTS` bonded hosts, one live.
//!
//! The mode is read at boot; changing it saves and resets, so only one radio stack is ever set up. Compiled only,
//! never run.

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

mod ble;
mod esb;
mod host;
mod update;

use core::cell::RefCell;

use embassy_executor::Spawner;
use embassy_nrf::config::{HfclkSource, LfclkSource};
use embassy_nrf::interrupt::Priority;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::channel::Channel;
use embassy_sync::signal::Signal;
use radio_link::air::{PairKey, fingerprint};
use radio_link::hosts::{Hosts, HostsView};
use radio_link::report::Report;
use radio_link::settings::Settings;
use radio_link::uart::{LinkState, Mode, Power, Status};

/// The firmware version (`tools/build_version.rs`).
pub const VERSION: &str = env!("STENO_FW_VERSION");

/// What the F723 asks of the running link.
pub enum Command {
    SetKey(PairKey),
    /// Open pairing in the live slot.
    PairBle,
    Passkey(u32),
    /// Make this Bluetooth slot the live one (0-based).
    Select(u8),
    /// Open pairing in this slot (0-based); the old bond stays until a new one is complete.
    PairSlot(u8),
    /// Delete this slot's bond.
    ForgetSlot(u8),
    /// A setting changed: write it. `reset` afterwards for a new mode.
    Save {
        reset: bool,
    },
    /// The app has run well for a while: tell the bootloader not to swap back (the trial boot).
    MarkBooted,
}

lykboard_nrf::image_meta!(radio_link::image::Kind::Keyboard);

/// The bootloader has been told this image is good.
pub static BOOTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

pub struct State {
    pub settings: Settings,
    pub link: LinkState,
    /// The host's keyboard LEDs.
    pub leds: u8,
    pub passkey_wanted: bool,
    /// The Bluetooth slots: bonds, the live one, pairing and the link's state machine (`radio_link::hosts`).
    pub hosts: Hosts,
    pub power: Power,
    /// Percent, charging.
    pub battery: (u8, bool),
}

pub static STATE: Mutex<ThreadModeRawMutex, RefCell<Option<State>>> =
    Mutex::new(RefCell::new(None));
pub static REPORTS: Channel<ThreadModeRawMutex, Report, 16> = Channel::new();
pub static COMMANDS: Channel<ThreadModeRawMutex, Command, 4> = Channel::new();
/// The power level or a battery reading changed.
pub static CHANGED: Signal<ThreadModeRawMutex, ()> = Signal::new();
/// Something the F723 should hear about: raise IRQ.
pub static NOTIFY: Signal<ThreadModeRawMutex, ()> = Signal::new();

pub fn state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.lock(|s| f(s.borrow_mut().as_mut().expect("state set in main")))
}

/// Changes what the F723 sees; it is told if anything differs.
pub fn publish(f: impl FnOnce(&mut State)) {
    let before = (status(), hosts_view());
    state(f);
    if (status(), hosts_view()) != before {
        NOTIFY.signal(());
    }
}

/// The slot table as the F723 and `calib radio hosts` see it.
pub fn hosts_view() -> HostsView {
    state(|s| s.hosts.view())
}

pub fn status() -> Status {
    state(|s| Status {
        mode: s.settings.mode,
        state: Some(s.link),
        leds: s.leds,
        fingerprint: s.settings.key.map_or([0; 4], |k| fingerprint(&k)),
        bonded: s.hosts.bonds()[usize::from(s.hosts.active())].is_some(),
        battery_leds: s.settings.battery_leds,
        passkey: s.passkey_wanted,
    })
}

/// GPREGRET holds this across the reset into Bluetooth mode when pairing was asked for in another mode.
pub const PAIR_AFTER_RESET: u8 = 0xB7;
/// GPREGRET holds this across the reset into update mode (`update`): no radio stack, the UART and the flash only.
pub const UPDATE_AFTER_RESET: u8 = 0xB8;

/// After this long without a reset the running image counts as good.
const HEALTHY_AFTER_S: u64 = 5;

#[embassy_executor::task]
async fn healthy() {
    loop {
        embassy_time::Timer::after_secs(HEALTHY_AFTER_S).await;
        if BOOTED.load(core::sync::atomic::Ordering::Relaxed) {
            return;
        }
        // a mode busy with something else drops it; asked again until it was done
        let _ = COMMANDS.try_send(Command::MarkBooted);
    }
}

/// A panic resets the module; the F723 and the host both notice the link drop and release the keys.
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
    // the module has its 32.768 kHz crystal; the radio needs the 32 MHz one
    config.hfclk_source = HfclkSource::ExternalXtal;
    config.lfclk_source = LfclkSource::ExternalXtal;
    // below MPSL's priorities
    config.gpiote_interrupt_priority = Priority::P2;
    config.time_interrupt_priority = Priority::P2;
    let p = embassy_nrf::init(config);

    let settings = lykboard_nrf::store::load();
    let gpregret = embassy_nrf::pac::POWER.gpregret().read().gpregret();
    let asked = gpregret == PAIR_AFTER_RESET;
    let updating = gpregret == UPDATE_AFTER_RESET;
    embassy_nrf::pac::POWER
        .gpregret()
        .write(|w| w.set_gpregret(0));
    let mut hosts = Hosts::new(&settings);
    if asked {
        hosts.open_pairing_at_boot(0);
    }
    STATE.lock(|s| {
        *s.borrow_mut() = Some(State {
            settings,
            link: LinkState::Off,
            leds: 0,
            passkey_wanted: false,
            hosts,
            power: Power::Off,
            battery: (100, false),
        });
    });

    host::start(
        spawner,
        host::Pins {
            uarte: p.UARTE0,
            timer: p.TIMER1,
            ppi_a: p.PPI_CH0,
            ppi_b: p.PPI_CH1,
            group: p.PPI_GROUP0,
            rxd: p.P0_13.into(),
            txd: p.P0_24.into(),
            wake: p.P1_09.into(),
            irq: p.P0_05.into(),
        },
    );

    if updating {
        // no radio stack: a flash erase would break its timing, and nothing else is wanted now
        update::run(p.NVMC).await;
    }
    spawner.spawn(healthy().unwrap());
    match settings.mode {
        Mode::Ble => {
            ble::run(
                spawner,
                ble::Peripherals {
                    rtc0: p.RTC0,
                    timer0: p.TIMER0,
                    temp: p.TEMP,
                    rng: p.RNG,
                    nvmc: p.NVMC,
                    ppi: (p.PPI_CH19, p.PPI_CH30, p.PPI_CH31),
                    sdc: (
                        p.PPI_CH17, p.PPI_CH18, p.PPI_CH20, p.PPI_CH21, p.PPI_CH22, p.PPI_CH23,
                        p.PPI_CH24, p.PPI_CH25, p.PPI_CH26, p.PPI_CH27, p.PPI_CH28, p.PPI_CH29,
                    ),
                },
            )
            .await;
        }
        Mode::Dongle => esb::run(p.RNG, p.NVMC).await,
        // cable only: just keep the settings
        Mode::Off => esb::idle(p.NVMC).await,
    }
}
