//! The UART to the F723. The F723 raises WAKE before it sends and holds it a few milliseconds after; the receiver
//! (and with it the high-speed clock requests) runs only then. IRQ is raised when there is news and lowered when the
//! F723 has asked.

use embassy_executor::Spawner;
use embassy_futures::select::{Either3, select3};
use embassy_nrf::buffered_uarte::{self, BufferedUarte};
use embassy_nrf::gpio::{AnyPin, Input, Level, Output, OutputDrive, Pull};
use embassy_nrf::interrupt::{InterruptExt, Priority};
use embassy_nrf::peripherals::{PPI_CH0, PPI_CH1, PPI_GROUP0, TIMER1, UARTE0};
use embassy_nrf::{Peri, bind_interrupts, uarte};
use embassy_time::{Duration, Instant, with_timeout};
use embedded_io_async::Write;
use radio_link::hosts::Host;
use radio_link::report::{Held, Report};
use radio_link::uart::{
    self, Decoder, HOST_SILENT_MS, Inbox, Mode, Numbered, Power, ToHost, ToRadio,
};

use crate::{
    CHANGED, COMMANDS, Command, NOTIFY, PAIR_AFTER_RESET, REPORTS, hosts_view, publish, state,
    status,
};

bind_interrupts!(struct Irqs {
    UARTE0 => buffered_uarte::InterruptHandler<UARTE0>;
});

pub struct Pins {
    pub uarte: Peri<'static, UARTE0>,
    pub timer: Peri<'static, TIMER1>,
    pub ppi_a: Peri<'static, PPI_CH0>,
    pub ppi_b: Peri<'static, PPI_CH1>,
    pub group: Peri<'static, PPI_GROUP0>,
    pub rxd: Peri<'static, AnyPin>,
    pub txd: Peri<'static, AnyPin>,
    pub wake: Peri<'static, AnyPin>,
    pub irq: Peri<'static, AnyPin>,
}

pub fn start(spawner: Spawner, pins: Pins) {
    embassy_nrf::interrupt::UARTE0.set_priority(Priority::P2);
    spawner.spawn(task(pins).unwrap());
}

/// Queues a report for the link; a full queue (link stalled) drops the oldest, the newest state matters.
fn forward(r: Report) {
    while REPORTS.try_send(r).is_err() {
        let _ = REPORTS.try_receive();
    }
}

fn command(c: Command) {
    let _ = COMMANDS.try_send(c);
}

fn handle_mode(mode: Mode) {
    if state(|s| core::mem::replace(&mut s.settings.mode, mode)) != mode {
        command(Command::Save { reset: true });
    }
}

/// Opens pairing in `slot`. From another mode the module resets into Bluetooth with the window open (the old bond of
/// the slot stays in flash until a new one is complete).
fn pair(slot: u8) {
    if state(|s| s.settings.mode) == Mode::Ble {
        command(Command::PairSlot(slot));
    } else {
        state(|s| {
            s.settings.mode = Mode::Ble;
            s.settings.active = slot;
        });
        embassy_nrf::pac::POWER
            .gpregret()
            .write(|w| w.set_gpregret(PAIR_AFTER_RESET));
        command(Command::Save { reset: true });
    }
}

fn handle(m: ToRadio, held: &mut Held) -> bool {
    match m {
        ToRadio::Report(r) => {
            held.note(&r);
            forward(r);
        }
        ToRadio::Power(p) => {
            if state(|s| core::mem::replace(&mut s.power, p)) != p {
                CHANGED.signal(());
            }
        }
        ToRadio::SetMode(mode) => handle_mode(mode),
        ToRadio::SetKey(k) => command(Command::SetKey(k)),
        ToRadio::PairBle => pair(state(|s| s.hosts.active())),
        ToRadio::PairSlot(k) => pair(k),
        ToRadio::SelectHost(Host::Dongle) => handle_mode(Mode::Dongle),
        ToRadio::SelectHost(Host::Ble(k)) => {
            if state(|s| s.settings.mode) == Mode::Ble {
                command(Command::Select(k));
            } else {
                // another mode: the module resets into Bluetooth on that slot, which searches for its host
                state(|s| {
                    s.settings.mode = Mode::Ble;
                    s.settings.active = k;
                });
                command(Command::Save { reset: true });
            }
        }
        ToRadio::ForgetSlot(k) => {
            if state(|s| s.settings.mode) == Mode::Ble {
                command(Command::ForgetSlot(k));
            } else {
                // no Bluetooth stack runs: the table is edited and written
                publish(|s| {
                    let _ = s.hosts.forget(k, 0);
                    let _ = s.hosts.take_save(0);
                    s.hosts.export(&mut s.settings);
                });
                command(Command::Save { reset: false });
            }
        }
        ToRadio::SetBatteryLeds(on) => {
            publish(|s| s.settings.battery_leds = on);
            command(Command::Save { reset: false });
        }
        ToRadio::SetTxPower(t) => {
            // 2.4 GHz: applied at once by the link task. BLE: read when the controller is built, at the next reset.
            publish(|s| s.settings.tx_power = t);
            command(Command::Save { reset: false });
        }
        ToRadio::Passkey(n) => command(Command::Passkey(n)),
        ToRadio::Battery(percent, charging) => {
            if state(|s| core::mem::replace(&mut s.battery, (percent, charging)))
                != (percent, charging)
            {
                CHANGED.signal(());
            }
        }
        ToRadio::GetStatus => return true,
        // answered before this is reached (the task's loop)
        ToRadio::Update(_) => {}
    }
    false
}

async fn write(port: &mut BufferedUarte<'_>, m: &ToHost) {
    let mut f = [0; uart::MAX_FRAME];
    let len = uart::encode(m, &mut f);
    let _ = port.write_all(&f[..len]).await;
    let _ = port.flush().await;
}

#[embassy_executor::task]
async fn task(mut pins: Pins) -> ! {
    let mut wake = Input::new(pins.wake, Pull::Down);
    let mut irq = Output::new(pins.irq, Level::Low, OutputDrive::Standard);
    let mut decoder = Decoder::new();
    let mut held = Held::default();
    let mut heard = Instant::now();
    loop {
        // asleep until the F723 speaks, there is news, or the F723 has gone quiet with something held
        let silence = async {
            if held.any() {
                embassy_time::Timer::at(heard + Duration::from_millis(u64::from(HOST_SILENT_MS)))
                    .await;
            } else {
                core::future::pending::<()>().await;
            }
        };
        match select3(wake.wait_for_high(), NOTIFY.wait(), silence).await {
            Either3::First(()) => {}
            Either3::Second(()) => {
                irq.set_high();
                continue;
            }
            Either3::Third(()) => {
                held.release().for_each(forward);
                continue;
            }
        }
        let mut rx = [0u8; uart::KB_RX_RING];
        let mut tx = [0u8; uart::KB_TX_RING];
        let mut config = uarte::Config::default();
        config.baudrate = uarte::Baudrate::Baud1m;
        let mut port = BufferedUarte::new(
            pins.uarte.reborrow(),
            pins.timer.reborrow(),
            pins.ppi_a.reborrow(),
            pins.ppi_b.reborrow(),
            pins.group.reborrow(),
            pins.rxd.reborrow(),
            pins.txd.reborrow(),
            Irqs,
            config,
            &mut rx,
            &mut tx,
        );
        // one WAKE period: a number seen again is the same message sent again
        let mut inbox = Inbox::default();
        loop {
            let mut buf = [0u8; 32];
            // a few milliseconds past WAKE low there is nothing more to come
            let wait = if wake.is_high() { 20 } else { 1 };
            let Ok(Ok(n)) = with_timeout(Duration::from_millis(wait), port.read(&mut buf)).await
            else {
                if wake.is_low() {
                    break;
                }
                continue;
            };
            for &b in &buf[..n] {
                let Some(Numbered(seq, m)) = decoder.push::<Numbered>(b) else {
                    continue;
                };
                if let ToRadio::Update(req) = m {
                    // answered after the ack; a repeated number (its ack was lost) is not applied twice
                    write(&mut port, &ToHost::Ack(seq)).await;
                    if inbox.accept(seq) {
                        let (reply, action) = crate::update::handle(&req);
                        write(&mut port, &ToHost::Update(reply)).await;
                        if action == radio_link::update::Action::Reset {
                            embassy_time::Timer::after_millis(5).await;
                            cortex_m::peripheral::SCB::sys_reset();
                        }
                    }
                    continue;
                }
                // acknowledged before it is applied: applying may reset the chip
                write(&mut port, &ToHost::Ack(seq)).await;
                // only reports count: they are what keeps a key down (a freshly restarted F723 asking for the
                // status must not keep the old keys held)
                if matches!(m, ToRadio::Report(_)) {
                    heard = Instant::now();
                }
                // a status asked for again is said again
                if !inbox.accept(seq) && !matches!(m, ToRadio::GetStatus) {
                    continue;
                }
                if handle(m, &mut held) {
                    write(&mut port, &ToHost::Status(status())).await;
                    write(&mut port, &ToHost::Hosts(hosts_view())).await;
                    NOTIFY.reset();
                    irq.set_low();
                }
                if matches!(m, ToRadio::Power(Power::Off)) {
                    held = Held::default();
                }
            }
        }
    }
}
