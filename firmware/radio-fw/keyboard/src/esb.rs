//! The 2.4 GHz mode: `radio_link::air::Keyboard` on the RADIO peripheral. Blocking exchanges of about a millisecond
//! at most, a yield after each, so the UART is served in between.

use embassy_futures::select::{Either3, select3};
use embassy_futures::yield_now;
use embassy_nrf::nvmc::Nvmc;
use embassy_nrf::peripherals::{NVMC, RNG};
use embassy_nrf::rng::Rng;
use embassy_nrf::{Peri, pac};
use embassy_time::{Instant, Timer};
use lykboard_nrf::phy::Phy;
use radio_link::air::{
    ACTIVE_KEEPALIVE_MS, IDLE_KEEPALIVE_MS, Keyboard, MAX_PACKET, NONCE_LEN, radio_address,
};
use radio_link::txauto::TxAuto;
use radio_link::uart::{LinkState, Power};
use static_cell::StaticCell;

use crate::{CHANGED, COMMANDS, Command, REPORTS, publish, state};

fn now_ms() -> u32 {
    Instant::now().as_millis() as u32
}

/// Writes both copies of the settings and resets if asked (a new mode).
fn save(nvmc: &mut Nvmc<'_>, reset: bool) {
    let s = state(|s| s.settings);
    lykboard_nrf::store::save_blocking(nvmc, &s);
    if reset {
        cortex_m::peripheral::SCB::sys_reset();
    }
}

/// The running image is good: the bootloader keeps it (the trial boot ends).
fn booted(nvmc: &mut Nvmc<'_>) {
    if lykboard_nrf::boot::mark_booted(nvmc).is_ok() {
        crate::BOOTED.store(true, core::sync::atomic::Ordering::Relaxed);
    }
}

/// Cable only: no radio, the settings still work.
pub async fn idle(nvmc: Peri<'static, NVMC>) -> ! {
    let mut nvmc = Nvmc::new(nvmc);
    publish(|s| s.link = LinkState::Off);
    loop {
        match select3(COMMANDS.receive(), REPORTS.receive(), CHANGED.wait()).await {
            Either3::First(Command::Save { reset }) => save(&mut nvmc, reset),
            Either3::First(Command::SetKey(k)) => {
                publish(|s| s.settings.key = Some(k));
                save(&mut nvmc, false);
            }
            Either3::First(Command::MarkBooted) => booted(&mut nvmc),
            _ => {}
        }
    }
}

fn hf_clock(on: bool) {
    let clock = pac::CLOCK;
    if on {
        clock.events_hfclkstarted().write_value(0);
        clock.tasks_hfclkstart().write_value(1);
        while clock.events_hfclkstarted().read() == 0 {}
    } else {
        clock.tasks_hfclkstop().write_value(1);
    }
}

pub async fn run(rng: Peri<'static, RNG>, nvmc: Peri<'static, NVMC>) -> ! {
    static BUF: StaticCell<[u8; 1 + MAX_PACKET]> = StaticCell::new();
    let mut phy = Phy::new(BUF.init([0; 1 + MAX_PACKET]));
    let mut rng = Rng::new_blocking(rng);
    let mut nvmc = Nvmc::new(nvmc);
    let mut link: Option<Keyboard> = None;
    let mut clock = true;
    let mut last_expire = 0;
    let mut tx_applied = None;
    // more power while the link loses packets, back to the configured power when it is clean (`radio_link::txauto`)
    let mut auto = TxAuto::new();
    /// Off: the simulation (`range-edge-auto`, `hand-shadow-auto`) shows a gain only for a link at the edge of its margin
    /// (p99 7.0 to 5.8 ms) and a cost where the loss is not about margin (a fade: keys down at the host for longer);
    /// nothing here has been measured on a chip. Flip to try it.
    const TX_AUTO: bool = false;
    loop {
        let (power, key, tx) = state(|s| (s.power, s.settings.key, s.settings.tx_power));
        if link.is_none()
            && let Some(key) = key
        {
            phy.configure(radio_address(&key));
            tx_applied = None;
            link = Some(Keyboard::new(key));
        }
        // the configured power (default 0 dBm), also when it changes while the link runs
        let tx = if TX_AUTO { auto.power(tx) } else { tx };
        if link.is_some() && tx_applied != Some(tx) {
            phy.set_tx_power(tx.dbm());
            tx_applied = Some(tx);
        }
        let on = power != Power::Off;
        // the 32 MHz crystal costs a few hundred microamps: off with the link
        let busy = link.as_ref().is_some_and(|l| !l.queue.is_empty());
        if (on || busy) != clock {
            clock = on || busy;
            hf_clock(clock);
        }

        if let (Some(link), true) = (link.as_mut(), clock) {
            let keepalive = match power {
                Power::Active => ACTIVE_KEEPALIVE_MS,
                Power::Idle => IDLE_KEEPALIVE_MS,
                Power::Off => 0,
            };
            // a few packets, then give the UART a turn
            for _ in 0..4 {
                let now = now_ms();
                let nonce = || {
                    let mut n = [0; NONCE_LEN];
                    rng.blocking_fill_bytes(&mut n);
                    n
                };
                let Some(packet) = link.poll(now, keepalive, nonce) else {
                    break;
                };
                let answer = phy.exchange(link.channel(), packet.bytes());
                let answered = answer.is_some();
                if let Some(answer) = answer {
                    link.on_answer(answer.bytes(), now_ms());
                } else {
                    link.on_no_answer();
                }
                auto.note(answered, link.connected());
                yield_now().await;
            }
            let now = now_ms();
            if now.wrapping_sub(last_expire) >= 100 {
                last_expire = now;
                link.expire(now);
            }
        }
        let leds = link.as_ref().map_or(0, Keyboard::leds);
        let connected = link.as_ref().is_some_and(Keyboard::connected);
        publish(|s| {
            s.leds = leds;
            s.link = if s.settings.key.is_none() {
                LinkState::NoKey
            } else if !on {
                LinkState::Off
            } else if connected {
                LinkState::Connected
            } else {
                LinkState::Searching
            };
        });

        // with the link up: every millisecond (retries, keepalives); without: only on news
        let tick = Timer::after_millis(if on || busy { 1 } else { 60_000 });
        match select3(REPORTS.receive(), COMMANDS.receive(), select_tick(tick)).await {
            Either3::First(r) => {
                if let Some(l) = link.as_mut() {
                    l.push(r, now_ms());
                    while let Ok(r) = REPORTS.try_receive() {
                        l.push(r, now_ms());
                    }
                }
            }
            Either3::Second(Command::Save { reset }) => save(&mut nvmc, reset),
            Either3::Second(Command::MarkBooted) => booted(&mut nvmc),
            Either3::Second(Command::SetKey(k)) => {
                publish(|s| s.settings.key = Some(k));
                save(&mut nvmc, false);
                link = None;
            }
            Either3::Second(
                Command::PairBle
                | Command::PairSlot(_)
                | Command::ForgetSlot(_)
                | Command::Select(_)
                | Command::Passkey(_),
            )
            | Either3::Third(()) => {}
        }
    }
}

/// The tick, or a change of power level.
async fn select_tick(tick: Timer) {
    embassy_futures::select::select(tick, CHANGED.wait()).await;
}
