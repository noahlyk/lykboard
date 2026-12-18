//! A minimal packet radio on the RADIO peripheral.
//!
//! 2 Mbit/s, an 8-bit length, a 5-byte address, CRC-16, whitening. The keyboard transmits and waits for the answer; the dongle listens and answers. Sessions, retries and
//! encryption are `radio_link::air`.
//!
//! One buffer for both directions, so there is no moment where the DMA pointer must be switched in time. The high
//! frequency crystal must be running. Direct register access (nrf-pac); UNVERIFIED on hardware, including the
//! turnaround times.

use core::future::poll_fn;
use core::task::Poll;

use embassy_nrf::interrupt::InterruptExt;
use embassy_nrf::pac::RADIO;
use embassy_nrf::pac::radio::vals;
use embassy_sync::waitqueue::AtomicWaker;
use embassy_time::{Duration, Instant};
use radio_link::air::{MAX_PACKET, Packet};
use radio_link::channels::Reading;

/// The answer must have arrived this long after our packet left.
const ANSWER_TIMEOUT: Duration = Duration::from_micros(1500);
const TX_TIMEOUT: Duration = Duration::from_millis(2);

static WAKER: AtomicWaker = AtomicWaker::new();

/// Call from the RADIO interrupt (the dongle; the keyboard polls).
pub fn on_interrupt() {
    RADIO.intenclr().write(|w| w.set_disabled(true));
    WAKER.wake();
}

pub type Buffer = [u8; 1 + MAX_PACKET];

pub struct Phy {
    buf: &'static mut Buffer,
}

fn wait_disabled(timeout: Duration) -> bool {
    let start = Instant::now();
    while RADIO.events_disabled().read() == 0 {
        if start.elapsed() > timeout {
            return false;
        }
    }
    true
}

fn stop() {
    RADIO.shorts().write(|_| {});
    RADIO.events_disabled().write_value(0);
    RADIO.tasks_disable().write_value(1);
    wait_disabled(TX_TIMEOUT);
    RADIO.events_disabled().write_value(0);
}

impl Phy {
    pub const fn new(buf: &'static mut Buffer) -> Self {
        Self { buf }
    }

    /// Sets the radio up for `address` (`air::radio_address`).
    pub fn configure(&mut self, address: [u8; 5]) {
        stop();
        RADIO.mode().write(|w| w.set_mode(vals::Mode::Nrf2mbit));
        RADIO
            .txpower()
            .write(|w| w.set_txpower(vals::Txpower::Pos8dBm));
        RADIO.modecnf0().modify(|w| w.set_ru(vals::Ru::Fast));
        RADIO.pcnf0().write(|w| w.set_lflen(8));
        RADIO.pcnf1().write(|w| {
            w.set_maxlen(MAX_PACKET as u8);
            w.set_balen(4);
            w.set_endian(vals::Endian::Little);
            w.set_whiteen(true);
        });
        RADIO.base0().write_value(u32::from_le_bytes([
            address[0], address[1], address[2], address[3],
        ]));
        RADIO.prefix0().write(|w| w.set_ap0(address[4]));
        RADIO.txaddress().write(|w| w.set_txaddress(0));
        RADIO.rxaddresses().write(|w| w.set_addr0(true));
        RADIO.crccnf().write(|w| w.set_len(vals::Len::Two));
        RADIO.crcinit().write(|w| w.set_crcinit(0xFFFF));
        RADIO.crcpoly().write(|w| w.set_crcpoly(0x1_1021));
        RADIO.packetptr().write_value(self.buf.as_mut_ptr() as u32);
    }

    /// Output power in dBm (the nRF52840 steps: -8, -4, 0, +4, +8). Takes effect with the next packet. The register
    /// holds the dBm as a two's complement byte.
    pub fn set_tx_power(&mut self, dbm: i8) {
        RADIO
            .txpower()
            .write(|w| w.set_txpower(vals::Txpower::from_bits(dbm as u8)));
    }

    fn set_channel(channel: u8) {
        RADIO.frequency().write(|w| w.set_frequency(channel));
        RADIO.datawhiteiv().write(|w| w.set_datawhiteiv(channel));
    }

    fn load(&mut self, packet: &[u8]) {
        let n = packet.len().min(MAX_PACKET);
        self.buf[0] = n as u8;
        self.buf[1..1 + n].copy_from_slice(&packet[..n]);
        cortex_m::asm::dsb();
    }

    fn received(&self) -> Option<Packet> {
        cortex_m::asm::dsb();
        if RADIO.crcstatus().read().crcstatus() != vals::Crcstatus::CrcOk {
            return None;
        }
        let n = usize::from(self.buf[0]).min(MAX_PACKET);
        Packet::from_slice(&self.buf[1..1 + n])
    }

    /// Sends `packet` on `channel` and returns the answer, if one comes in time. Busy for about a millisecond at most.
    pub fn exchange(&mut self, channel: u8, packet: &[u8]) -> Option<Packet> {
        stop();
        Self::set_channel(channel);
        self.load(packet);
        RADIO.shorts().write(|w| {
            w.set_ready_start(true);
            w.set_end_disable(true);
            // straight to listening once the packet is out
            w.set_disabled_rxen(true);
        });
        RADIO.tasks_txen().write_value(1);
        if !wait_disabled(TX_TIMEOUT) {
            stop();
            return None;
        }
        // the receiver is ramping up: this must be the last turn-around
        RADIO.shorts().write(|w| {
            w.set_ready_start(true);
            w.set_end_disable(true);
        });
        RADIO.events_disabled().write_value(0);
        if !wait_disabled(ANSWER_TIMEOUT) {
            stop();
            return None;
        }
        self.received()
    }

    /// Listens on `channel` until a good packet arrives or `deadline` passes.
    pub async fn receive(&mut self, channel: u8, deadline: Instant) -> Option<Packet> {
        stop();
        Self::set_channel(channel);
        RADIO.shorts().write(|w| {
            w.set_ready_start(true);
            w.set_end_disable(true);
        });
        RADIO.tasks_rxen().write_value(1);
        // SAFETY: the handler is bound by the binary and only wakes this future.
        unsafe { embassy_nrf::interrupt::RADIO.enable() };
        let done = poll_fn(|cx| {
            WAKER.register(cx.waker());
            if RADIO.events_disabled().read() != 0 {
                Poll::Ready(())
            } else {
                RADIO.intenset().write(|w| w.set_disabled(true));
                Poll::Pending
            }
        });
        if embassy_time::with_deadline(deadline, done).await.is_err() {
            stop();
            return None;
        }
        self.received()
    }

    /// How busy `channel` is over `dwell_us`: the receiver listens and the RSSI is sampled 40 times (`channels::Reading`:
    /// the share of samples at -75 dBm or stronger, and the strongest). Ends with the radio disabled. UNVERIFIED on
    /// hardware: the RSSI sampling time, and whether -75 dBm is the right threshold for "would damage our packet"
    /// (`channels::Reading` documents the assumption).
    pub fn energy(&mut self, channel: u8, dwell_us: u32) -> Reading {
        const SAMPLES: u32 = 40;
        /// RSSISAMPLE reads dBm below zero: 75 is -75 dBm.
        const BUSY_NEG_DBM: u8 = 75;
        stop();
        Self::set_channel(channel);
        RADIO.shorts().write(|w| w.set_ready_start(true));
        RADIO.events_ready().write_value(0);
        RADIO.tasks_rxen().write_value(1);
        let start = Instant::now();
        while RADIO.events_ready().read() == 0 {
            if start.elapsed() > TX_TIMEOUT {
                stop();
                return Reading::QUIET;
            }
        }
        let (mut busy, mut peak) = (0u32, 127u8);
        for _ in 0..SAMPLES {
            RADIO.events_rssiend().write_value(0);
            RADIO.tasks_rssistart().write_value(1);
            let mut spins = 0u32;
            while RADIO.events_rssiend().read() == 0 && spins < 2000 {
                spins += 1;
            }
            let v = RADIO.rssisample().read().rssisample();
            if v <= BUSY_NEG_DBM {
                busy += 1;
            }
            peak = peak.min(v);
            // the core runs at 64 MHz
            cortex_m::asm::delay(dwell_us * 64 / SAMPLES);
        }
        stop();
        Reading::from_counts(busy, SAMPLES, peak)
    }

    /// The dongle's answer, right after `receive`.
    pub fn answer(&mut self, packet: &[u8]) {
        self.load(packet);
        RADIO.events_disabled().write_value(0);
        RADIO.shorts().write(|w| {
            w.set_ready_start(true);
            w.set_end_disable(true);
        });
        RADIO.tasks_txen().write_value(1);
        wait_disabled(TX_TIMEOUT);
    }
}
