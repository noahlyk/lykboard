//! The whole chain in virtual time (microseconds), around the real `radio-link` logic:
//!
//! ```text
//! workload -> F723 (numbered UART messages, resent) -> UART -> keyboard radio (host.rs + esb.rs loops)
//!   -> air -> dongle (receiver radio_task) -> USB queues -> host poll -> report stream
//! ```
//!
//! What is real: `air::Keyboard`, `air::Dongle`, `uart::{Outgoing, Decoder, Inbox}`, `report::Held`, the queue. What is a
//! model: the radio PHY (timing and loss), the UART wire, the USB host, and the loops that call the logic (copied from
//! `radio-fw/keyboard/src/{esb,host}.rs` and `radio-fw/receiver/src/main.rs`, which cannot run on the host).

use std::collections::VecDeque;

use radio_link::air::{
    ACTIVE_KEEPALIVE_MS, Dongle, Event, IDLE_KEEPALIVE_MS, Keyboard, Packet, PairKey,
};
use radio_link::channels::{PROBE_US, Scan};
use radio_link::report::{Held, Report, all_up};
use radio_link::settings::Settings;
use radio_link::txauto::TxAuto;
use radio_link::uart::{
    ACK_WAIT_MS, Decoder, HELD_REPEAT_MS, HOST_SILENT_MS, Inbox, MAX_FRAME, Numbered, Outgoing,
    Power, ToHost, ToRadio, TxPower, encode,
};

use crate::airmodel::{AirConfig, AirModel, Delivery, airtime_us};
use crate::fakeflash::FakeFlash;
use crate::rng::Rng;
use crate::usb::{Usb, UsbConfig};

/// The radio's answer window (`radio-fw/nrf/src/phy.rs` ANSWER_TIMEOUT).
pub const ANSWER_TIMEOUT_US: u64 = 1500;
/// Ramp-up of the radio, either direction (nRF52840 fast ramp-up: 40 us; the default 140 us is used here).
pub const RAMP_US: u64 = 140;
/// The dongle's turnaround from the end of the packet to the start of its answer.
pub const IFS_US: u64 = 150;
/// The dongle's receive call returns at least this often (receiver `radio_task`: 5 ms deadline).
pub const DONGLE_LOOP_US: u64 = 5000;
/// One UART byte: 10 bits at 1 Mbaud.
const BYTE_US: u64 = 10;

#[derive(Clone, Debug)]
pub struct UartConfig {
    /// Chance per byte of one flipped bit.
    pub byte_error: f64,
    /// Chance per byte of being lost (overrun, framing error).
    pub byte_drop: f64,
}

impl UartConfig {
    pub const fn clean() -> Self {
        Self {
            byte_error: 0.0,
            byte_drop: 0.0,
        }
    }
}

/// Radio currents in mA (assumptions, `docs/wireless-sim-report.md`). nRF52840 in LDO mode (DC/DC off, the board's
/// setting): the data sheet's DC/DC figures (TX 0 dBm 6.4 mA, RX 6.5 mA at 3 V, from memory, **not re-read**) about
/// doubled; the 10 mA difference between +8 and 0 dBm is the figure in `docs/wireless-noise-study.md` (mitigation 8).
#[derive(Clone, Copy, Debug)]
pub struct Currents {
    pub rx_ma: f64,
}

impl Currents {
    pub const fn tx_ma(p: TxPower) -> f64 {
        match p {
            TxPower::Dbm0 => 13.0,
            TxPower::Plus4 => 17.0,
            TxPower::Plus8 => 23.0,
            TxPower::Minus4 => 11.0,
            TxPower::Minus8 => 10.0,
        }
    }
}

pub const RX_MA: f64 = 13.0;

#[derive(Clone, Debug)]
pub struct Config {
    pub seed: u64,
    pub key: PairKey,
    pub tx_power: TxPower,
    pub power: Power,
    pub air: AirConfig,
    pub uart: UartConfig,
    pub usb: UsbConfig,
    /// What the radios' u32 millisecond clock reads at t = 0 (tests start near the wrap).
    pub clock_offset_ms: u32,
    pub dongle_present: bool,
    /// From WAKE rising to the radio reading its UART.
    pub wake_latency_us: u64,
    /// The dongle's output power. The firmware leaves the dongle at +8 dBm (`Phy::configure`); the standard scenarios keep
    /// 0 dBm, the cautious assumption their numbers were first produced with. `range-edge` uses the real +8.
    pub dongle_tx_dbm: f64,
    /// The keyboard's automatic transmit power (`radio_link::txauto`); off in the firmware by default.
    pub tx_auto: bool,
}

impl Config {
    pub fn new(seed: u64) -> Self {
        Self {
            seed,
            key: [7; 32],
            tx_power: TxPower::Dbm0,
            power: Power::Active,
            air: AirConfig::clean(),
            uart: UartConfig::clean(),
            usb: UsbConfig::default(),
            clock_offset_ms: 1000,
            dongle_present: true,
            wake_latency_us: 300,
            dongle_tx_dbm: 0.0,
            tx_auto: false,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Action {
    DongleUnplug,
    DonglePlug,
    /// The keyboard radio restarts (battery contact, reset): its queue and link state are gone.
    KeyboardReboot,
    /// The PC writes new keys over the wires (`None`: that end keeps its key).
    SetKeys {
        keyboard: Option<PairKey>,
        dongle: Option<PairKey>,
    },
    Suspend(bool),
    /// Bytes arrive at the dongle on its channel from nobody in particular.
    Inject(Vec<u8>),
    /// A packet the keyboard sent earlier is replayed.
    ReplayCaptured,
    /// Random bytes of a random length and a random first byte (a flood).
    InjectRandom,
    SetTxPower(TxPower),
    SetPower(Power),
    /// The interference changes: this is all there is from now on (a network starts, an oven stops).
    SetInterferers(Vec<crate::airmodel::Interferer>),
    /// The F723 sends the radio a message (a vendor command that reached it, the power tier ...).
    Send(ToRadio),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub air_tx: u64,
    pub air_answered: u64,
    pub air_unanswered: u64,
    pub hellos: u64,
    pub kb_tx_us: u64,
    pub kb_rx_us: u64,
    pub f723_reports: u64,
    pub uart_retries: u64,
    pub uart_giveups: u64,
    pub dup_delivered: u64,
    pub late_delivered: u64,
    pub injected: u64,
    /// Injected packets that made the dongle emit an event (a report or a connection): for attacks, must stay 0.
    pub injected_accepted: u64,
    pub connected_us: u64,
    pub max_f723_queue: usize,
    pub radio_iterations: u64,
    /// Full scans of the air the dongle made, and idle probes of one channel.
    pub scans: u64,
    pub probes: u64,
}

struct Cur {
    out: Outgoing,
    seq: u8,
    deadline: u64,
}

struct F723 {
    queue: VecDeque<ToRadio>,
    cur: Option<Cur>,
    seq: u8,
    /// The newest keyboard report sent and when: held keys are said again.
    last: Option<Report>,
    last_sent: u64,
    dec: Decoder,
    ack_in: VecDeque<(u64, u8)>,
    wire_free: u64,
}

pub struct World {
    pub cfg: Config,
    pub t: u64,
    pub kb: Keyboard,
    pub dongle: Option<Dongle>,
    pub air: AirModel,
    pub usb: Usb,
    pub stats: Stats,
    /// Packets the keyboard sent on each RF channel (the index).
    pub tx_by_channel: Vec<u64>,
    /// The keyboard's automatic transmit power (`radio_link::txauto`), and the power used for each packet (for energy).
    pub tx_auto: TxAuto,
    pub tx_auto_on: bool,
    pub tx_charge_mas: f64,
    /// Every report the F723 handed over: (time, report).
    pub f723_log: Vec<(u64, Report)>,
    /// Times the host lost the device (unplug): its keys are up.
    pub host_resets: Vec<u64>,
    /// (time, connected) at each change.
    pub link_log: Vec<(u64, bool)>,
    /// What the keyboard radio keeps in its flash.
    pub settings: Settings,
    pub flash: FakeFlash,
    /// Packets seen on air (keyboard to dongle), for an attacker to replay.
    pub captured: Vec<Vec<u8>>,
    work: Vec<(u64, Report)>,
    work_i: usize,
    script: Vec<(u64, Action)>,
    script_i: usize,
    f: F723,
    uart_rx: VecDeque<(u64, u8)>,
    rdec: Decoder,
    inbox: Inbox,
    rheld: Held,
    rheard: u64,
    radio_busy: u64,
    radio_wake: u64,
    last_expire: u32,
    dongle_next: u64,
    /// The dongle is deaf (measuring the air) until this time.
    dongle_ready: u64,
    late: Vec<(u64, u8, Vec<u8>)>,
    kb_rng: Rng,
    d_rng: Rng,
    u_rng: Rng,
    last_connected: bool,
    last_connected_t: u64,
    last_uart_activity: u64,
    /// The dongle's own clock never goes back (events here are handled in time order, exchanges in chunks).
    dclock: u64,
    /// Reports and connections the dongle's logic handed on from packets it received.
    pub events_to_host: u64,
}

impl World {
    pub fn new(cfg: Config, work: Vec<(u64, Report)>, mut script: Vec<(u64, Action)>) -> Self {
        let mut root = Rng::new(cfg.seed);
        let air_rng = root.fork(1);
        let kb_rng = root.fork(2);
        let d_rng = root.fork(3);
        let u_rng = root.fork(4);
        script.sort_by_key(|s| s.0);
        let mut w = Self {
            t: 0,
            kb: Keyboard::new(cfg.key),
            dongle: cfg.dongle_present.then(|| Dongle::new(cfg.key)),
            air: AirModel::new(cfg.air.clone(), air_rng, cfg.seed),
            usb: Usb::new(cfg.usb.clone()),
            stats: Stats::default(),
            tx_by_channel: vec![0; 128],
            tx_auto: TxAuto::new(),
            tx_auto_on: cfg.tx_auto,
            tx_charge_mas: 0.0,
            dongle_ready: 0,
            f723_log: Vec::new(),
            host_resets: Vec::new(),
            link_log: Vec::new(),
            captured: Vec::new(),
            settings: Settings {
                key: Some(cfg.key),
                tx_power: cfg.tx_power,
                ..Settings::default()
            },
            flash: FakeFlash::blank(cfg.seed),
            work,
            work_i: 0,
            script,
            script_i: 0,
            f: F723 {
                queue: VecDeque::new(),
                cur: None,
                seq: 0,
                last: None,
                last_sent: 0,
                dec: Decoder::new(),
                ack_in: VecDeque::new(),
                wire_free: 0,
            },
            uart_rx: VecDeque::new(),
            rdec: Decoder::new(),
            inbox: Inbox::default(),
            rheld: Held::default(),
            rheard: 0,
            radio_busy: 0,
            radio_wake: 0,
            last_expire: 0,
            dongle_next: DONGLE_LOOP_US,
            late: Vec::new(),
            kb_rng,
            d_rng,
            u_rng,
            last_connected: false,
            last_connected_t: 0,
            last_uart_activity: 0,
            dclock: 0,
            events_to_host: 0,
            cfg,
        };
        w.persist();
        if w.dongle.is_some() {
            w.dongle_scan(0, true);
        }
        w
    }

    /// The radios' millisecond clock.
    pub fn ms(&self, t: u64) -> u32 {
        (u64::from(self.cfg.clock_offset_ms) + t / 1000) as u32
    }

    fn keepalive(&self) -> u32 {
        match self.cfg.power {
            Power::Active => ACTIVE_KEEPALIVE_MS,
            Power::Idle => IDLE_KEEPALIVE_MS,
            Power::Off => 0,
        }
    }

    // ---- scheduling ------------------------------------------------------------------------------------------

    fn radio_due(&self) -> u64 {
        let mut d = self.radio_wake;
        if let Some(&(t, _)) = self.uart_rx.front() {
            d = d.min(t);
        }
        if self.rheld.any() {
            d = d.min(self.rheard + u64::from(HOST_SILENT_MS) * 1000);
        }
        d.max(self.radio_busy)
    }

    fn f723_due(&self) -> u64 {
        let mut d = u64::MAX;
        if let Some(c) = &self.f.cur {
            d = d.min(c.deadline);
        }
        if let Some(&(t, _)) = self.f.ack_in.front() {
            d = d.min(t);
        }
        if self.f.last.is_some_and(|r| held(&r)) && self.f.cur.is_none() {
            d = d.min(self.f.last_sent + u64::from(HELD_REPEAT_MS) * 1000);
        }
        d
    }

    fn next(&self) -> (u64, usize) {
        let cands = [
            self.work.get(self.work_i).map_or(u64::MAX, |w| w.0),
            self.f723_due(),
            self.radio_due(),
            self.dongle_next,
            self.usb.next_time(),
            self.script.get(self.script_i).map_or(u64::MAX, |s| s.0),
            self.late.iter().map(|l| l.0).min().unwrap_or(u64::MAX),
        ];
        let mut best = (u64::MAX, 0);
        for (i, &t) in cands.iter().enumerate() {
            if t < best.0 {
                best = (t, i);
            }
        }
        best
    }

    /// Runs until virtual time `end_us`.
    pub fn run_until(&mut self, end_us: u64) {
        loop {
            let (t, who) = self.next();
            if t > end_us || t == u64::MAX {
                break;
            }
            self.t = self.t.max(t);
            let now = self.t;
            match who {
                0 => {
                    let (_, r) = self.work[self.work_i];
                    self.work_i += 1;
                    self.f723_new(r, now);
                }
                1 => self.f723_step(now),
                2 => self.radio_run(now),
                3 => self.dongle_tick(now),
                4 => self.usb.step(now),
                5 => {
                    let (_, a) = self.script[self.script_i].clone();
                    self.script_i += 1;
                    self.act(a, now);
                }
                _ => {
                    let i = self
                        .late
                        .iter()
                        .position(|l| l.0 == t)
                        .expect("a late copy is due");
                    let (_, ch, b) = self.late.remove(i);
                    if self.listening(ch, t) {
                        self.stats.late_delivered += 1;
                        self.dongle_rx(&b, now, false);
                    }
                }
            }
        }
        self.t = self.t.max(end_us);
        self.note_link(self.t);
    }

    // ---- F723 ------------------------------------------------------------------------------------------------

    fn f723_new(&mut self, r: Report, now: u64) {
        self.f723_log.push((now, r));
        self.stats.f723_reports += 1;
        self.f.last = Some(r);
        self.f.queue.push_back(ToRadio::Report(r));
        self.stats.max_f723_queue = self.stats.max_f723_queue.max(self.f.queue.len());
        if self.f.cur.is_none() {
            self.f723_start(now);
        }
    }

    fn f723_start(&mut self, now: u64) {
        if self.f.cur.is_some() {
            return;
        }
        let Some(m) = self.f.queue.pop_front() else {
            return;
        };
        self.f.seq = self.f.seq.wrapping_add(1);
        let seq = self.f.seq;
        self.f.cur = Some(Cur {
            out: Outgoing::new(seq, m),
            seq,
            deadline: 0,
        });
        self.f723_attempt(now);
    }

    fn f723_attempt(&mut self, now: u64) {
        let Some(c) = self.f.cur.as_mut() else {
            return;
        };
        let Some(frame) = c.out.attempt().map(<[u8]>::to_vec) else {
            self.stats.uart_giveups += 1;
            self.f.cur = None;
            self.f723_start(now);
            return;
        };
        c.deadline = now + u64::from(ACK_WAIT_MS) * 1000;
        self.f.last_sent = now;
        let mut start = now.max(self.f.wire_free);
        if now.saturating_sub(self.last_uart_activity) > 5000 {
            start += self.cfg.wake_latency_us;
        }
        for (i, &b) in frame.iter().enumerate() {
            let at = start + (i as u64 + 1) * BYTE_US;
            if let Some(b) = self.wire(b) {
                self.uart_rx.push_back((at, b));
            }
        }
        self.f.wire_free = start + frame.len() as u64 * BYTE_US;
        self.last_uart_activity = self.f.wire_free;
    }

    /// One byte over the UART wire.
    fn wire(&mut self, b: u8) -> Option<u8> {
        if self.u_rng.chance(self.cfg.uart.byte_drop) {
            return None;
        }
        if self.u_rng.chance(self.cfg.uart.byte_error) {
            return Some(b ^ (1 << self.u_rng.range(0, 7)));
        }
        Some(b)
    }

    fn f723_step(&mut self, now: u64) {
        // acknowledgements arriving
        while self.f.ack_in.front().is_some_and(|a| a.0 <= now) {
            let (_, b) = self.f.ack_in.pop_front().expect("checked");
            if let Some(ToHost::Ack(seq)) = self.f.dec.push::<ToHost>(b)
                && self.f.cur.as_ref().is_some_and(|c| c.seq == seq)
            {
                self.f.cur = None;
                self.f723_start(now);
            }
        }
        if self.f.cur.as_ref().is_some_and(|c| c.deadline <= now) {
            self.stats.uart_retries += 1;
            self.f723_attempt(now);
        }
        // a held state is said again
        if self.f.cur.is_none()
            && self.f.last.is_some_and(|r| held(&r))
            && now >= self.f.last_sent + u64::from(HELD_REPEAT_MS) * 1000
        {
            let r = self.f.last.expect("checked");
            self.f.queue.push_back(ToRadio::Report(r));
            self.f723_start(now);
        }
    }

    // ---- keyboard radio --------------------------------------------------------------------------------------

    /// The UART task: whatever bytes have arrived.
    fn radio_uart(&mut self, now: u64) {
        while self.uart_rx.front().is_some_and(|b| b.0 <= now) {
            let (tb, b) = self.uart_rx.pop_front().expect("checked");
            let Some(Numbered(seq, msg)) = self.rdec.push::<Numbered>(b) else {
                continue;
            };
            // acknowledged before it is applied
            let mut frame = [0; MAX_FRAME];
            let n = encode(&ToHost::Ack(seq), &mut frame);
            for (i, &fb) in frame[..n].iter().enumerate() {
                if let Some(x) = self.wire(fb) {
                    self.f
                        .ack_in
                        .push_back((tb.max(now) + (i as u64 + 1) * BYTE_US, x));
                }
            }
            if matches!(msg, ToRadio::Report(_)) {
                self.rheard = now.max(tb);
            }
            if !self.inbox.accept(seq) {
                continue;
            }
            match msg {
                ToRadio::Report(r) => {
                    self.rheld.note(&r);
                    let ms = self.ms(now);
                    self.kb.push(r, ms);
                }
                ToRadio::Power(p) => {
                    self.cfg.power = p;
                    if p == Power::Off {
                        self.rheld = Held::default();
                    }
                }
                ToRadio::SetTxPower(p) => {
                    self.cfg.tx_power = p;
                    self.settings.tx_power = p;
                    self.persist();
                }
                ToRadio::SetKey(k) => {
                    self.settings.key = Some(k);
                    self.persist();
                    self.cfg.key = k;
                    self.kb = Keyboard::new(k);
                }
                ToRadio::SetMode(m) => {
                    self.settings.mode = m;
                    self.persist();
                }
                ToRadio::SetBatteryLeds(b) => {
                    self.settings.battery_leds = b;
                    self.persist();
                }
                _ => {}
            }
        }
    }

    fn radio_run(&mut self, now: u64) {
        self.stats.radio_iterations += 1;
        let mut t = now;
        self.radio_uart(t);
        if self.rheld.any() && t >= self.rheard + u64::from(HOST_SILENT_MS) * 1000 {
            let ms = self.ms(t);
            let rel: Vec<Report> = self.rheld.release().collect();
            for r in rel {
                self.kb.push(r, ms);
            }
        }
        if self.cfg.power != Power::Off {
            for _ in 0..4 {
                let ms = self.ms(t);
                let keep = self.keepalive();
                let rng = &mut self.kb_rng;
                let Some(p) = self.kb.poll(ms, keep, || rng.nonce()) else {
                    break;
                };
                let (end, answer) = self.exchange(p, t);
                t = end;
                let ms = self.ms(t);
                let answered = answer.is_some();
                match answer {
                    Some(a) => self.kb.on_answer(a.bytes(), ms),
                    None => self.kb.on_no_answer(),
                }
                self.tx_auto.note(answered, self.kb.connected());
                self.note_link(t);
                self.radio_uart(t);
            }
            let ms = self.ms(t);
            if ms.wrapping_sub(self.last_expire) >= 100 {
                self.last_expire = ms;
                self.kb.expire(ms);
            }
        }
        self.note_link(t);
        self.radio_busy = t;
        self.radio_wake = t + 1000;
    }

    fn note_link(&mut self, t: u64) {
        let c = self.kb.connected();
        if self.last_connected {
            self.stats.connected_us += t.saturating_sub(self.last_connected_t);
        }
        self.last_connected_t = t;
        if c != self.last_connected {
            self.last_connected = c;
            self.link_log.push((t, c));
        }
    }

    /// One packet out and its answer back: the end time and the answer.
    fn exchange(&mut self, p: Packet, t0: u64) -> (u64, Option<Packet>) {
        let ch = self.kb.channel();
        let air = airtime_us(p.bytes().len());
        let tx = if self.tx_auto_on {
            self.tx_auto.power(self.cfg.tx_power)
        } else {
            self.cfg.tx_power
        };
        let tx_dbm = f64::from(tx.dbm());
        self.stats.air_tx += 1;
        self.tx_by_channel[usize::from(ch)] += 1;
        if p.bytes()[0] == 1 {
            self.stats.hellos += 1;
        }
        let t_air = t0 + RAMP_US;
        let t_rx = t_air + air;
        self.stats.kb_tx_us += RAMP_US + air;
        self.tx_charge_mas += (RAMP_US + air) as f64 * Currents::tx_ma(tx) / 1e6;
        if self.captured.len() < 4096 {
            self.captured.push(p.bytes().to_vec());
        }
        let jitter = if self.cfg.air.jitter_us > 0 {
            self.air.rng().range(0, u64::from(self.cfg.air.jitter_us))
        } else {
            0
        };
        let mut answer = None;
        let mut end = t_rx + ANSWER_TIMEOUT_US + jitter;
        let mut rx_us = ANSWER_TIMEOUT_US + RAMP_US;
        // the dongle's own loop first catches up to this moment
        while self.dongle_next <= t_rx {
            let n = self.dongle_next;
            self.dongle_tick(n);
        }
        let heard = match self.air.pass(t_air, ch, tx_dbm, p.bytes()) {
            Delivery::Lost => None,
            Delivery::Ok(b) => Some(b),
        };
        if let Some(b) = heard {
            // duplicates and late copies of what the air delivered
            if self.air.rng().chance(self.cfg.air.dup) {
                self.stats.dup_delivered += 1;
                self.late.push((t_rx + 200, ch, b.clone()));
            }
            if self.air.rng().chance(self.cfg.air.late_copy) {
                let at = t_rx + self.air.rng().range(1000, self.cfg.air.late_max_us);
                self.late.push((at, ch, b.clone()));
            }
            if self.listening(ch, t_rx) {
                let reply = self.dongle_rx(&b, t_rx, true);
                if let Some(a) = reply {
                    let a_air = airtime_us(a.bytes().len());
                    let t_a = t_rx + IFS_US;
                    if let Delivery::Ok(ab) =
                        self.air.pass(t_a, ch, self.cfg.dongle_tx_dbm, a.bytes())
                        && let Some(pk) = Packet::from_slice(&ab)
                    {
                        answer = Some(pk);
                        end = t_a + a_air + jitter;
                        rx_us = IFS_US + a_air + RAMP_US;
                    }
                }
            }
        }
        self.stats.kb_rx_us += rx_us;
        if answer.is_some() {
            self.stats.air_answered += 1;
        } else {
            self.stats.air_unanswered += 1;
        }
        (end, answer)
    }

    // ---- dongle ----------------------------------------------------------------------------------------------

    /// The dongle is on `ch` and not busy measuring the air at `t`.
    fn listening(&self, ch: u8, t: u64) -> bool {
        t >= self.dongle_ready && self.dongle.as_ref().is_some_and(|d| d.channel() == ch)
    }

    /// The dongle measures every candidate channel (`channels::Scan`), deaf for the time it takes, then picks its map.
    fn dongle_scan(&mut self, t0: u64, before_run: bool) {
        let mut scan = Scan::new();
        let mut t = t0;
        while let Some((ch, dwell)) = scan.next() {
            scan.record(self.air.energy(t + RAMP_US, ch, dwell));
            t += RAMP_US + u64::from(dwell);
        }
        let ms = self.ms(if before_run { t0 } else { t });
        if let Some(d) = self.dongle.as_mut() {
            d.apply_scan(scan.costs(), ms);
        }
        self.stats.scans += 1;
        if before_run {
            // the dongle has been plugged in for a while before the run starts: its first scan is not part of it
            self.dongle_ready = 0;
            self.dongle_next = DONGLE_LOOP_US;
        } else {
            self.dongle_ready = t;
            self.dclock = self.dclock.max(t);
            self.dongle_next = t + DONGLE_LOOP_US;
        }
    }

    /// A packet reaches the dongle at `t`; the answer to send back, if any.
    fn dongle_rx(&mut self, b: &[u8], t: u64, live: bool) -> Option<Packet> {
        let t = t.max(self.dclock);
        self.dclock = t;
        let ms = self.ms(t);
        let rng = &mut self.d_rng;
        let reply = self.dongle.as_mut()?.on_packet(b, ms, || rng.nonce());
        // quiet and just answered: the next packet is a keepalive away, so the dongle may look at another channel
        if live && let Some(a) = reply.answer {
            let t_end = t + IFS_US + airtime_us(a.bytes().len());
            let ms_end = self.ms(t_end);
            if let Some(d) = self.dongle.as_mut()
                && let Some(ch) = d.probe_request(ms_end)
            {
                let r = self.air.energy(t_end + RAMP_US, ch, PROBE_US);
                d.probe_done(ch, r, ms_end);
                self.stats.probes += 1;
                self.dongle_ready = t_end + RAMP_US + u64::from(PROBE_US);
            }
        }
        for e in reply.events.into_iter().flatten() {
            self.events_to_host += 1;
            match e {
                Event::Connected => {
                    for r in all_up() {
                        self.usb.push(r, t + 30);
                    }
                }
                Event::Report(r) => self.usb.push(r, t + 30),
            }
        }
        // the receive call returned: the loop ticks and listens again
        self.dongle_tick(t);
        reply.answer
    }

    fn dongle_tick(&mut self, t: u64) {
        let t = t.max(self.dclock);
        self.dclock = t;
        let ms = self.ms(t);
        if self.dongle.as_ref().is_some_and(|d| d.wants_scan(ms)) {
            self.dongle_scan(t, false);
            return;
        }
        if let Some(d) = self.dongle.as_mut() {
            let rel: Vec<Report> = d.tick(ms).collect();
            for r in rel {
                self.usb.push(r, t);
            }
        }
        self.dongle_next = t + DONGLE_LOOP_US;
    }

    // ---- script ----------------------------------------------------------------------------------------------

    fn act(&mut self, a: Action, now: u64) {
        match a {
            Action::DongleUnplug => {
                self.dongle = None;
                self.usb.clear();
                self.host_resets.push(now);
                self.usb.stream.push((now, all_up()[0]));
            }
            Action::DonglePlug => {
                self.dongle = Some(Dongle::new(self.cfg.key));
                self.dongle_next = now + DONGLE_LOOP_US;
                for r in all_up() {
                    self.usb.push(r, now);
                }
            }
            Action::KeyboardReboot => {
                // what the flash holds is what comes back
                self.settings = self.flash.reboot();
                self.cfg.tx_power = self.settings.tx_power;
                if let Some(k) = self.settings.key {
                    self.cfg.key = k;
                }
                self.kb = Keyboard::new(self.cfg.key);
                self.rdec = Decoder::new();
                self.inbox = Inbox::default();
                self.rheld = Held::default();
                self.radio_wake = now;
                self.radio_busy = self.radio_busy.max(now);
            }
            Action::SetKeys { keyboard, dongle } => {
                if let Some(k) = keyboard {
                    self.kb = Keyboard::new(k);
                }
                if let Some(k) = dongle {
                    self.dongle = Some(Dongle::new(k));
                    for r in all_up() {
                        self.usb.push(r, now);
                    }
                }
            }
            Action::Suspend(on) => {
                self.usb.suspended = on;
                if !on {
                    self.usb.next_poll = now;
                    self.usb.resume_at = None;
                }
            }
            Action::Inject(b) => {
                self.stats.injected += 1;
                if self.dongle.is_some() {
                    let before = self.events_to_host;
                    self.dongle_rx(&b, now, false);
                    if self.events_to_host != before {
                        self.stats.injected_accepted += 1;
                    }
                }
            }
            Action::ReplayCaptured => {
                if !self.captured.is_empty() {
                    let i = self.u_rng.range(0, self.captured.len() as u64 - 1) as usize;
                    let b = self.captured[i].clone();
                    self.act(Action::Inject(b), now);
                }
            }
            Action::InjectRandom => {
                let lens = [0usize, 1, 2, 17, 33, 53, 54, 64, 100];
                let n = lens[self.u_rng.range(0, lens.len() as u64 - 1) as usize];
                let mut b = vec![0u8; n];
                self.u_rng.fill(&mut b);
                if let Some(f) = b.first_mut() {
                    *f = self.u_rng.range(0, 7) as u8;
                }
                self.act(Action::Inject(b), now);
            }
            Action::Send(m) => {
                self.f.queue.push_back(m);
                self.f723_start(now);
            }
            Action::SetInterferers(v) => self.air.cfg.interferers = v,
            Action::SetTxPower(p) => self.cfg.tx_power = p,
            Action::SetPower(p) => self.cfg.power = p,
        }
    }

    fn persist(&mut self) {
        self.flash.budget = None;
        let s = self.settings;
        let _ = self.flash.save(&s);
    }

    /// Hands bytes to the dongle now and returns (answer, whether it produced any host event).
    pub fn inject_now(&mut self, b: &[u8]) -> (Option<Packet>, bool) {
        let before = self.events_to_host;
        let a = self.dongle_rx(b, self.t, false);
        (a, self.events_to_host != before)
    }
}

fn held(r: &Report) -> bool {
    let mut h = Held::default();
    h.note(r);
    h.any()
}
