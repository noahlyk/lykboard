//! The Bluetooth mode: a HID keyboard (HOGP) with `SLOTS` bonded hosts, one live at a time, on Nordic's SoftDevice
//! Controller and the TrouBLE host. **Compiled and linted only; never run.**
//!
//! What to advertise, when to give up, what to do with a connection and with held keys is decided by
//! `radio_link::hosts` (host-tested); this file does it with the real API.
//!
//! - **Slots.** The stack holds only the live slot's bond (`Hosts::stack_bond`): the other hosts cannot reconnect
//!   while another is live, and a slot being paired holds none, so the same host can pair again and the old one
//!   cannot walk in. A switch disconnects, then advertises directed to the new slot's host (`Advertise::Directed`),
//!   later undirected under the slot's name (`lykboard N`) for a host with a private address, and checks who
//!   connected against the bond.
//! - **Pairing** is LE Secure Connections only (TrouBLE without its `legacy-pairing` feature), open only for
//!   `PAIR_WINDOW_MS` after the F723 asked, in the slot it asked for. The keyboard declares "keyboard only", so a
//!   host with a screen shows six digits to be typed on the keyboard (protected against a man in the middle); a host
//!   without one pairs "just works". The slot's old bond stays in flash until a new one is complete.
//! - **Who gets keys**: only an encrypted, bonded peer that is the live slot's host (`Hosts::accepts_hid`).
//! - One report ID per kind (`radio_link::ble::REPORT_MAP`).

use embassy_executor::Spawner;
use embassy_futures::join::join;
use embassy_futures::select::{Either, Either4, select, select4};
use embassy_nrf::mode::Async;
use embassy_nrf::peripherals::{
    NVMC, PPI_CH17, PPI_CH18, PPI_CH19, PPI_CH20, PPI_CH21, PPI_CH22, PPI_CH23, PPI_CH24, PPI_CH25,
    PPI_CH26, PPI_CH27, PPI_CH28, PPI_CH29, PPI_CH30, PPI_CH31, RNG, RTC0, TEMP, TIMER0,
};
use embassy_nrf::{Peri, bind_interrupts, rng};
use embassy_time::{Duration, Instant, Timer};
use embedded_storage_async::nor_flash::NorFlash;
use lykboard_nrf::store::{PAGE, PAGES};
use nrf_sdc::mpsl::{Flash, MultiprotocolServiceLayer};
use nrf_sdc::{self as sdc, mpsl};
use radio_link::ble::{KEYBOARD_LEN, REPORT_MAP, REPORT_MAP_LEN};
use radio_link::hosts::{self, Advertise, PeerCheck, Router, Verdict};
use radio_link::report::Report;
use radio_link::settings::Bond;
use radio_link::uart::{LinkState, Power};
use static_cell::StaticCell;
use trouble_host::prelude::*;

use crate::{CHANGED, COMMANDS, Command, REPORTS, publish, state};

bind_interrupts!(struct Irqs {
    RNG => rng::InterruptHandler<RNG>;
    EGU0_SWI0 => nrf_sdc::mpsl::LowPrioInterruptHandler;
    CLOCK_POWER => nrf_sdc::mpsl::ClockInterruptHandler;
    RADIO => nrf_sdc::mpsl::HighPrioInterruptHandler;
    TIMER0 => nrf_sdc::mpsl::HighPrioInterruptHandler;
    RTC0 => nrf_sdc::mpsl::HighPrioInterruptHandler;
});

/// The name the GATT server reports (the advertisement carries the slot's name, `hosts::slot_name`).
const NAME: &str = "lykboard";
/// Sent keystrokes faster than this would pile up in the controller.
const REPORT_GAP: Duration = Duration::from_millis(7);

type Ppi<T> = Peri<'static, T>;
/// The PPI channels the SoftDevice Controller owns.
pub type SdcPpi = (
    Ppi<PPI_CH17>,
    Ppi<PPI_CH18>,
    Ppi<PPI_CH20>,
    Ppi<PPI_CH21>,
    Ppi<PPI_CH22>,
    Ppi<PPI_CH23>,
    Ppi<PPI_CH24>,
    Ppi<PPI_CH25>,
    Ppi<PPI_CH26>,
    Ppi<PPI_CH27>,
    Ppi<PPI_CH28>,
    Ppi<PPI_CH29>,
);

pub struct Peripherals {
    pub rtc0: Peri<'static, RTC0>,
    pub timer0: Peri<'static, TIMER0>,
    pub temp: Peri<'static, TEMP>,
    pub rng: Peri<'static, RNG>,
    pub nvmc: Peri<'static, NVMC>,
    pub ppi: (
        Peri<'static, PPI_CH19>,
        Peri<'static, PPI_CH30>,
        Peri<'static, PPI_CH31>,
    ),
    pub sdc: SdcPpi,
}

#[gatt_server]
struct Server {
    hid: HidService,
    battery: BatteryService,
    info: DeviceInformation,
}

#[gatt_service(uuid = service::HUMAN_INTERFACE_DEVICE)]
struct HidService {
    /// HID 1.11, no country, normally connectable.
    #[characteristic(uuid = "2a4a", read, value = [0x11, 0x01, 0x00, 0x02], permissions(encrypted))]
    information: [u8; 4],
    #[characteristic(uuid = "2a4b", read, value = REPORT_MAP, permissions(encrypted))]
    report_map: [u8; REPORT_MAP_LEN],
    #[characteristic(uuid = "2a4c", write_without_response, permissions(encrypted))]
    control_point: u8,
    #[characteristic(
        uuid = "2a4e",
        read,
        write_without_response,
        value = 1,
        permissions(encrypted)
    )]
    protocol_mode: u8,
    // the reference descriptors: report ID, 1 = input, 2 = output
    #[descriptor(uuid = "2908", read = encrypted, value = [1u8, 1u8])]
    #[characteristic(uuid = "2a4d", read, notify, permissions(encrypted))]
    keyboard: [u8; KEYBOARD_LEN],
    #[descriptor(uuid = "2908", read = encrypted, value = [1u8, 2u8])]
    #[characteristic(
        uuid = "2a4d",
        read,
        write,
        write_without_response,
        permissions(encrypted)
    )]
    leds: [u8; 1],
    #[descriptor(uuid = "2908", read = encrypted, value = [2u8, 1u8])]
    #[characteristic(uuid = "2a4d", read, notify, permissions(encrypted))]
    consumer: [u8; 2],
    #[descriptor(uuid = "2908", read = encrypted, value = [3u8, 1u8])]
    #[characteristic(uuid = "2a4d", read, notify, permissions(encrypted))]
    mouse: [u8; 7],
    #[descriptor(uuid = "2908", read = encrypted, value = [4u8, 1u8])]
    #[characteristic(uuid = "2a4d", read, notify, permissions(encrypted))]
    gamepad: [u8; 14],
}

// the gamepad characteristic is one report long (14 bytes since the triggers)
const _: () = assert!(steno_common::gamepad::GAMEPAD_REPORT_LEN == 14);

#[gatt_service(uuid = service::BATTERY)]
struct BatteryService {
    #[characteristic(uuid = characteristic::BATTERY_LEVEL, read, notify, value = 100, permissions(encrypted))]
    level: u8,
}

#[gatt_service(uuid = service::DEVICE_INFORMATION)]
struct DeviceInformation {
    /// Vendor ID source 2 (USB), 1209:0001, version 1.
    #[characteristic(uuid = "2a50", read, value = [2, 0x09, 0x12, 0x01, 0x00, 0x00, 0x01])]
    pnp_id: [u8; 7],
}

#[embassy_executor::task]
async fn mpsl_task(mpsl: &'static MultiprotocolServiceLayer<'static>) -> ! {
    mpsl.run().await
}

fn to_stack(b: &Bond) -> BondInformation {
    let kind = if b.address_random {
        AddrKind::RANDOM
    } else {
        AddrKind::PUBLIC
    };
    let identity = Identity {
        addr: Address {
            kind,
            addr: BdAddr::new(b.address),
        },
        irk: b.irk.and_then(IdentityResolvingKey::from_le_bytes),
    };
    let level = if b.authenticated {
        SecurityLevel::EncryptedAuthenticated
    } else {
        SecurityLevel::Encrypted
    };
    BondInformation::new(identity, LongTermKey::from_le_bytes(b.ltk), level, true)
}

fn from_stack(b: &BondInformation) -> Bond {
    let mut address = [0; 6];
    address.copy_from_slice(b.identity.addr.addr.raw());
    Bond {
        ltk: b.ltk.to_le_bytes(),
        address,
        address_random: b.identity.addr.kind != AddrKind::PUBLIC,
        irk: b.identity.irk.map(IdentityResolvingKey::to_le_bytes),
        authenticated: b.security_level == SecurityLevel::EncryptedAuthenticated,
    }
}

/// Writes both copies of the settings and resets if asked.
/// The running image is good: the bootloader keeps it (the trial boot ends). Through MPSL's flash API, like every write
/// while the controller runs.
async fn booted(flash: &mut Flash<'_>) {
    if lykboard_nrf::boot::mark_booted_async(flash).await.is_ok() {
        crate::BOOTED.store(true, core::sync::atomic::Ordering::Relaxed);
    }
}

async fn save(flash: &mut Flash<'_>, reset: bool) {
    #[repr(align(4))]
    struct Aligned([u8; radio_link::settings::LEN]);
    // the bonds and the active slot live in the slot machine; the rest of the settings are the state's own
    state(|s| s.hosts.export(&mut s.settings));
    // the page that does not hold the newest good record: that one stays readable until the new one is complete
    let to = lykboard_nrf::store::slot().next();
    let b = Aligned(state(|s| s.settings.serialize_seq(to.seq)));
    let at = PAGES[usize::from(to.page)];
    if NorFlash::erase(flash, at, at + PAGE).await.is_ok()
        && NorFlash::write(flash, at, &b.0).await.is_ok()
    {
        lykboard_nrf::store::set_slot(to);
    }
    if reset {
        cortex_m::peripheral::SCB::sys_reset();
    }
}

/// A random static address made from the chip's own.
fn address() -> Address {
    let ficr = embassy_nrf::pac::FICR;
    let (lo, hi) = (ficr.deviceaddr(0).read(), ficr.deviceaddr(1).read());
    let [a, b, c, d] = lo.to_le_bytes();
    let [e, f, ..] = hi.to_le_bytes();
    Address::random([a, b, c, d, e, f | 0xC0])
}

fn ms() -> u32 {
    Instant::now().as_millis() as u32
}

fn peer_address(b: &Bond) -> Address {
    to_stack(b).identity.addr
}

/// Whether the connecting host is the bonded one: its address is the bond's, or resolves with its IRK.
fn check_peer<P: PacketPool>(bond: &Bond, conn: &Connection<'_, P>) -> PeerCheck {
    let id = to_stack(bond).identity;
    let peer = conn.peer_address();
    if id.match_address(&peer) || id.match_identity(&conn.peer_identity()) {
        PeerCheck::Match
    } else if peer.kind == AddrKind::PUBLIC || peer.kind == AddrKind::RANDOM {
        PeerCheck::Mismatch
    } else {
        // an address type the controller resolved or invented: decided by encryption
        PeerCheck::Unknown
    }
}

/// Makes the stack's bond table hold exactly what the slot machine wants (none, or the live slot's bond).
///
/// Called with no advertisement and no connection: TrouBLE brings the controller's resolving list in line the next time
/// all three are idle.
fn sync_bond<C: Controller, P: PacketPool>(stack: &Stack<'_, C, P>, want: Option<Bond>) {
    let mut have: [Option<Identity>; 4] = [None; 4];
    stack.with_bond_information(|bonds| {
        for (slot, b) in have.iter_mut().zip(bonds) {
            *slot = Some(b.identity);
        }
    });
    let want = want.map(|b| to_stack(&b));
    for id in have.iter().flatten() {
        if want.as_ref().is_none_or(|w| w.identity != *id) {
            let _ = stack.remove_bond_information(*id);
        }
    }
    if let Some(w) = want
        && !have.iter().flatten().any(|id| *id == w.identity)
    {
        let _ = stack.add_bond_information(w);
    }
}

pub async fn run(spawner: Spawner, p: Peripherals) -> ! {
    let mpsl_p = mpsl::Peripherals::new(p.rtc0, p.timer0, p.temp, p.ppi.0, p.ppi.1, p.ppi.2);
    let lfclk = mpsl::raw::mpsl_clock_lfclk_cfg_t {
        source: mpsl::raw::MPSL_CLOCK_LF_SRC_XTAL as u8,
        rc_ctiv: 0,
        rc_temp_ctiv: 0,
        accuracy_ppm: 50,
        skip_wait_lfclk_started: mpsl::raw::MPSL_DEFAULT_SKIP_WAIT_LFCLK_STARTED != 0,
    };
    static MPSL: StaticCell<MultiprotocolServiceLayer<'static>> = StaticCell::new();
    static SESSION: StaticCell<mpsl::SessionMem<1>> = StaticCell::new();
    let mpsl = MPSL.init(
        MultiprotocolServiceLayer::with_timeslots(
            mpsl_p,
            Irqs,
            lfclk,
            SESSION.init(mpsl::SessionMem::new()),
        )
        .expect("MPSL"),
    );
    spawner.spawn(mpsl_task(mpsl).unwrap());

    let s = p.sdc;
    let sdc_p = sdc::Peripherals::new(s.0, s.1, s.2, s.3, s.4, s.5, s.6, s.7, s.8, s.9, s.10, s.11);
    static RANDOM: StaticCell<rng::Rng<'static, Async>> = StaticCell::new();
    let random = RANDOM.init(rng::Rng::new(p.rng, Irqs));
    static MEM: StaticCell<sdc::Mem<5000>> = StaticCell::new();
    let tx_dbm = state(|s| s.settings.tx_power).dbm();
    // one link at a time, however many hosts are bonded: peripheral_count stays 1
    let controller = sdc::Builder::new()
        .and_then(|b| {
            b.default_tx_power(tx_dbm)?
                .support_adv()
                .support_peripheral()
                .peripheral_count(1)?
                .buffer_cfg(72, 72, 3, 3)?
                .build(sdc_p, random, mpsl, MEM.init(sdc::Mem::new()))
        })
        .expect("SoftDevice Controller");
    let mut flash = Flash::take(mpsl, p.nvmc);

    // 1 connection, 4 channels, 1 advertising set, and room for 10 bonds (the stack holds one at a time)
    let mut resources: HostResources<DefaultPacketPool, 1, 4> = HostResources::new();
    let stack = trouble_host::new(controller, &mut resources)
        .set_random_address(address())
        .set_io_capabilities(IoCapabilities::KeyboardOnly)
        .build();
    let mut runner = stack.runner();
    let mut peripheral = stack.peripheral();
    let server = Server::new_with_config(GapConfig::Peripheral(PeripheralConfig {
        name: NAME,
        appearance: &appearance::human_interface_device::KEYBOARD,
    }))
    .expect("GATT table");
    // only the host reads the device information
    let _ = &server.info;

    let mut router = Router::new();
    let app = async {
        let mut seen_active = state(|s| s.hosts.active());
        let mut seen_pairing = false;
        loop {
            let now = ms();
            let on = state(|s| s.power) != Power::Off;
            // timers, the F723's power level, and what must be written or restarted
            let adv = state(|s| {
                s.hosts.set_power(on, now);
                s.hosts.tick(now);
                s.hosts.advertise(now)
            });
            if state(|s| s.hosts.take_reset()) {
                cortex_m::peripheral::SCB::sys_reset();
            }
            if state(|s| s.hosts.take_save(now)) {
                save(&mut flash, false).await;
            }
            // nothing is connected or advertised here: the bond table may change
            sync_bond(&stack, state(|s| s.hosts.stack_bond()));
            // a new host (or a new pairing) starts clean: nothing typed for the old one reaches it
            let (active, pairing) = state(|s| (s.hosts.active(), s.hosts.bondable()));
            if active != seen_active || (pairing && !seen_pairing) {
                for _ in router.leave() {}
            }
            (seen_active, seen_pairing) = (active, pairing);
            publish(|s| s.link = s.hosts.link_state(now));
            // when the advertisement must change by itself, or a save falls due
            let wake = state(
                |s| match (s.hosts.deadline(now), s.hosts.save_deadline(now)) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                },
            );
            if adv == Advertise::Quiet {
                idle_once(&mut router, &mut flash, wake).await;
                continue;
            }
            let slot = state(|s| s.hosts.active());
            let mut buf = [0; 31];
            let name = hosts::slot_name(slot);
            let len = AdStructure::encode_slice(
                &[
                    AdStructure::Flags(LE_GENERAL_DISCOVERABLE | BR_EDR_NOT_SUPPORTED),
                    AdStructure::IncompleteServiceUuids16(&[
                        service::HUMAN_INTERFACE_DEVICE.to_le_bytes()
                    ]),
                    AdStructure::CompleteLocalName(name.as_bytes()),
                ],
                &mut buf,
            )
            .expect("advertising data fits");
            let (interval, ad) = match adv {
                Advertise::Directed { slot, fast } => {
                    let peer = state(|s| s.hosts.bonds()[usize::from(slot)])
                        .map_or_else(Address::default, |b| peer_address(&b));
                    (
                        interval(fast),
                        Advertisement::ConnectableNonscannableDirected { peer },
                    )
                }
                Advertise::Open { fast, .. } => (
                    interval(fast),
                    Advertisement::ConnectableScannableUndirected {
                        adv_data: &buf[..len],
                        scan_data: &[],
                    },
                ),
                _ => (
                    interval(true),
                    Advertisement::ConnectableScannableUndirected {
                        adv_data: &buf[..len],
                        scan_data: &[],
                    },
                ),
            };
            let params = AdvertisementParameters {
                interval_min: interval,
                interval_max: interval,
                ..AdvertisementParameters::default()
            };
            let advertise = async {
                let advertiser = peripheral.advertise(&params, ad).await?;
                Ok::<_, BleHostError<sdc::Error>>(advertiser.accept().await?)
            };
            // a command, a report or a power change drops the advertisement and starts the loop again
            let other = idle_once(&mut router, &mut flash, wake);
            let connection = match select(advertise, other).await {
                Either::First(Ok(c)) => c,
                Either::First(Err(_)) => {
                    state(|s| s.hosts.adv_failed());
                    Timer::after_secs(1).await;
                    continue;
                }
                Either::Second(()) => continue,
            };
            // who is it? A stranger of a bonded slot goes at once (pairing accepts anyone, it is bonded only if asked)
            let now = ms();
            let check = state(|s| s.hosts.stack_bond())
                .map_or(PeerCheck::Unknown, |b| check_peer(&b, &connection));
            if state(|s| s.hosts.connected(check, now)) == Verdict::Drop {
                connection.disconnect();
                continue;
            }
            let Ok(connection) = connection.with_attribute_server(&server) else {
                state(|s| s.hosts.disconnected(ms()));
                continue;
            };
            connected(&server, &connection, &stack, &mut router, &mut flash).await;
            state(|s| s.hosts.disconnected(ms()));
            router.link_lost();
            publish(|s| {
                s.passkey_wanted = false;
                s.leds = 0;
            });
        }
    };
    let host = async {
        loop {
            if runner.run().await.is_err() {
                cortex_m::peripheral::SCB::sys_reset();
            }
        }
    };
    join(host, app).await;
    unreachable!("both loop for ever")
}

fn interval(fast: bool) -> Duration {
    Duration::from_millis(u64::from(if fast {
        hosts::FAST_INTERVAL_MS
    } else {
        hosts::SLOW_INTERVAL_MS
    }))
}

/// Commands that mean the same connected or not.
async fn common(c: Command, flash: &mut Flash<'_>) {
    let now = ms();
    match c {
        Command::Save { reset } => save(flash, reset).await,
        Command::SetKey(k) => {
            publish(|s| s.settings.key = Some(k));
            save(flash, false).await;
        }
        Command::MarkBooted => booted(flash).await,
        Command::Select(k) => publish(|s| {
            let _ = s.hosts.select(k, now);
        }),
        Command::PairBle => publish(|s| {
            let live = s.hosts.active();
            let _ = s.hosts.pair(live, now);
        }),
        Command::PairSlot(k) => publish(|s| {
            let _ = s.hosts.pair(k, now);
        }),
        Command::ForgetSlot(k) => publish(|s| {
            let _ = s.hosts.forget(k, now);
        }),
        Command::Passkey(_) => {}
    }
}

/// One thing to do while no host is connected: a report to keep, a command, a change, or `wake_in` milliseconds.
async fn idle_once(router: &mut Router, flash: &mut Flash<'_>, wake_in: Option<u32>) {
    let timer = async {
        match wake_in {
            Some(ms) => Timer::after_millis(u64::from(ms)).await,
            None => core::future::pending().await,
        }
    };
    match select4(REPORTS.receive(), COMMANDS.receive(), CHANGED.wait(), timer).await {
        Either4::First(r) => {
            let now = ms();
            router.push(r, now);
            // someone is typing: a search that had gone quiet or slow starts again
            state(|s| s.hosts.activity(now));
        }
        Either4::Second(c) => common(c, flash).await,
        _ => {}
    }
}

async fn connected(
    server: &Server<'_>,
    conn: &GattConnection<'_, '_, DefaultPacketPool>,
    stack: &Stack<'_, sdc::SoftdeviceController<'_>, DefaultPacketPool>,
    router: &mut Router,
    flash: &mut Flash<'_>,
) {
    let pairing = state(|s| s.hosts.bondable());
    let _ = conn.raw().set_bondable(pairing);
    let mut ready = false;
    let mut released = false;
    let mut battery_sent = None;
    let mut next_send = Instant::now();
    let secure = |conn: &GattConnection<'_, '_, DefaultPacketPool>| {
        conn.raw()
            .security_level()
            .is_ok_and(|l| l != SecurityLevel::NoEncryption)
            && conn.raw().is_bonded_peer()
    };
    loop {
        let now_ms = ms();
        let on = state(|s| s.power) != Power::Off;
        state(|s| {
            s.hosts.set_power(on, now_ms);
            s.hosts.tick(now_ms);
        });
        if state(|s| s.hosts.take_reset()) {
            cortex_m::peripheral::SCB::sys_reset();
        }
        // asked to leave (a switch, a pairing, a forget, power off, a timeout): let go of everything first
        if state(|s| s.hosts.leaving()) {
            if !released {
                released = true;
                if ready {
                    for r in router.leave() {
                        let _ = send(server, conn, r).await;
                    }
                    // let the notifications out before the link goes
                    Timer::after_millis(30).await;
                } else {
                    for _ in router.leave() {}
                }
                conn.raw().disconnect();
            }
        } else if !ready && secure(conn) {
            state(|s| s.hosts.secured());
            if state(|s| s.hosts.accepts_hid()) {
                ready = true;
                publish(|s| s.link = LinkState::Connected);
                // fast when typing; the latency lets the radio sleep through events with nothing to say
                let params = RequestedConnParams {
                    min_connection_interval: Duration::from_micros(7500),
                    max_connection_interval: Duration::from_millis(15),
                    max_latency: 30,
                    min_event_length: Duration::from_micros(0),
                    max_event_length: Duration::from_micros(0),
                    supervision_timeout: Duration::from_secs(4),
                };
                let _ = conn.raw().update_connection_params(stack, &params).await;
                router.connect(now_ms);
            }
        }
        // everything waiting goes into `router`, where mouse motion adds up and key changes keep their order
        while let Ok(r) = REPORTS.try_receive() {
            router.push(r, now_ms);
        }
        if ready && !released {
            // one report a connection interval at most
            if Instant::now() >= next_send
                && let Some(r) = router.pop(now_ms)
            {
                if send(server, conn, r).await.is_err() {
                    break;
                }
                next_send = Instant::now() + REPORT_GAP;
            }
            let percent = state(|s| s.battery.0);
            if battery_sent != Some(percent) {
                battery_sent = Some(percent);
                let _ = server.battery.level.notify(conn, &percent, true).await;
            }
        }
        let idle_wait = if router.is_empty() || !ready {
            Instant::now() + Duration::from_secs(1)
        } else {
            next_send
        };
        // the limits of the slot machine (encrypt in time, leave in time) are timers too
        let wait = state(|s| s.hosts.tick_deadline(now_ms)).map_or(idle_wait, |ms| {
            idle_wait.min(Instant::now() + Duration::from_millis(u64::from(ms)))
        });
        match select4(
            conn.next(),
            REPORTS.receive(),
            COMMANDS.receive(),
            select(CHANGED.wait(), Timer::at(wait)),
        )
        .await
        {
            Either4::First(GattConnectionEvent::Disconnected { .. }) => break,
            Either4::First(GattConnectionEvent::PassKeyInput) => {
                publish(|s| s.passkey_wanted = true);
            }
            Either4::First(GattConnectionEvent::PairingComplete { bond, .. }) => {
                publish(|s| s.passkey_wanted = false);
                match bond {
                    Some(bond) => {
                        let new = from_stack(&bond);
                        if state(|s| s.hosts.pairing_complete(new)) == Verdict::Drop {
                            // not asked for, or this host is bonded in another slot: the stack's copy goes too
                            let _ = stack.remove_bond_information(bond.identity);
                            conn.raw().disconnect();
                        }
                    }
                    None if !conn.raw().is_bonded_peer() => conn.raw().disconnect(),
                    None => {}
                }
            }
            Either4::First(GattConnectionEvent::PairingFailed(_)) => {
                publish(|s| s.passkey_wanted = false);
                state(|s| s.hosts.pairing_failed(ms()));
            }
            Either4::First(GattConnectionEvent::Gatt { event }) => {
                if let GattEvent::Write(w) = &event
                    && w.handle() == server.hid.leds.handle
                    && ready
                {
                    w.with_data(|_, data| {
                        if let Some(&leds) = data.first() {
                            publish(|s| s.leds = leds);
                        }
                    });
                }
                // the permissions on the characteristics keep an unencrypted peer out
                if let Ok(reply) = event.accept() {
                    reply.send().await;
                }
            }
            Either4::First(_) => {}
            Either4::Second(r) => router.push(r, ms()),
            Either4::Third(Command::Passkey(n)) => {
                let _ = conn.pass_key_input(n);
            }
            Either4::Third(Command::Save { reset: true }) => {
                // a mode change resets the module: let go of the keys first
                if ready && !released {
                    for r in router.leave() {
                        let _ = send(server, conn, r).await;
                    }
                    Timer::after_millis(30).await;
                }
                save(flash, true).await;
            }
            Either4::Third(c) => common(c, flash).await,
            Either4::Fourth(_) => {}
        }
    }
}

/// Notifies one report. The value is not stored, so that reading the characteristic never gives the last keys.
async fn send(
    server: &Server<'_>,
    conn: &GattConnection<'_, '_, DefaultPacketPool>,
    r: Report,
) -> Result<(), Error> {
    match r {
        Report::Keyboard(k) => {
            let b = radio_link::ble::keyboard(&k);
            server.hid.keyboard.notify(conn, &b, false).await
        }
        Report::Consumer(c) => server.hid.consumer.notify(conn, &c.0, false).await,
        Report::Mouse(m) => server.hid.mouse.notify(conn, &m.to_bytes(), false).await,
        Report::Gamepad(g) => server.hid.gamepad.notify(conn, &g.to_bytes(), false).await,
    }
}
