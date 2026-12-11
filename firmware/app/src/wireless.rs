//! The wireless revision (feature `wireless`, rev C): the power tiers around the scan, and the radio module's link.
//!
//! Decisions are `steno_common::power` and `radio_link`; here they meet the hardware (`lykboard_board::wireless`).
//!
//! - `Rig` belongs to the scan task: it times each scan (sensor rail on ahead of it, off after; Stop mode in the
//!   quiet tiers), corrects the gated readings, takes the Fn + thumb radio keys, and applies each power plan.
//! - `radio_task` owns the UART to the nRF52840: the same reports the USB tasks send go over it whenever the
//!   keyboard is not wired.
//!
//! **Plugging or unplugging the cable restarts the chip** (keys released, the active profile kept): booted on the
//! cell it never powers the USB peripheral and PHY and runs at half the clock, booted with USB 5 V it is the wired
//! firmware, so neither path has to bring the other's hardware up or down.
//!
//! Nothing here has run on hardware.

use core::cell::Cell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use embassy_futures::select::select;
use embassy_stm32::usart::{BufferedUart, Config};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::channel::Channel;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use embedded_io_async::{Read, Write};
use lykboard_board::wireless as hw;
use radio_link::report::{Held, Report};
use radio_link::uart::{
    self, Decoder, LinkState, Mode, Power as LinkPower, Status, ToHost, ToRadio,
};
use radio_link::vendor::{DeviceStatus, Request, result};
use steno_common::hid::{NkroReport, VENDOR_REPORT_LEN};
use steno_common::keymaps::LAYER_FN;
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::knob::Knobs;
use steno_common::power::{
    self, FULL_PERIOD_US, GateGain, Inputs, Plan, Power, RAIL_RAMP_US, SENSOR_SETTLE_US, Source,
    Tier, WAKE_DEPTH,
};
use steno_common::settings::TRAVEL_FULL;

use crate::scan::Scanner;

/// The sensor rail goes on this long before the scan.
const LEAD_US: u64 = (RAIL_RAMP_US + SENSOR_SETTLE_US) as u64;
/// The last part of the wait is spun, so that the scan starts a fixed time after the rail (the gain depends on it).
const SPIN_US: u64 = 30;
/// Waking from Stop: crystal and PLL.
const STOP_OVERHEAD_US: u64 = 3000;
const GAIN_EVERY_MS: u32 = 10_000;
/// One analog conversion this often (four make a reading of cell and CC pins).
const ANALOG_EVERY_MS: u32 = 250;
const PLUG_DEBOUNCE_MS: u32 = 100;
/// The WAKE line goes up this long before the first byte, and stays this long after the last.
const WAKE_LEAD_US: u64 = 100;
const WAKE_HOLD_MS: u32 = 5;
const STATUS_EVERY_MS: u32 = 1000;
/// BLE hosts give a keyboard 7.5 to 15 ms intervals.
const BLE_PULSE_MS: u32 = 15;
/// A destructive radio key must be held this long.
const HOLD_MS: u32 = 2000;

/// Time spent in Stop mode, when the embassy clock stands still.
static SLEPT_MS: AtomicU32 = AtomicU32::new(0);
/// The radio link is in use for keystrokes.
static RADIO_ON: AtomicBool = AtomicBool::new(false);
static LINK_POWER: Mutex<ThreadModeRawMutex, Cell<LinkPower>> =
    Mutex::new(Cell::new(LinkPower::Off));
/// The UART is mid-exchange: no Stop mode now.
static UART_BUSY: AtomicBool = AtomicBool::new(false);
static PLAN_SOURCE: AtomicU32 = AtomicU32::new(0);
static LEDS_ALLOWED: AtomicBool = AtomicBool::new(false);
/// The steno brain may run (the wired board: always).
pub static BRAIN_WANTED: AtomicBool = AtomicBool::new(true);
static STATUS: Mutex<ThreadModeRawMutex, Cell<DeviceStatus>> =
    Mutex::new(Cell::new(DeviceStatus {
        mode: Mode::Ble,
        link: None,
        fingerprint: [0; 4],
        bonded: false,
        battery_leds: false,
        source: 0,
        tier: 0,
        battery_mv: 0,
        battery_percent: 0,
        charging: false,
        switch_on: false,
    }));
static PASSKEY_WANTED: AtomicBool = AtomicBool::new(false);
/// The scan task has been round: look at the signals.
static WORK: Signal<ThreadModeRawMutex, ()> = Signal::new();
static COMMANDS: Channel<ThreadModeRawMutex, ToRadio, 4> = Channel::new();

pub fn slept_ms() -> u32 {
    SLEPT_MS.load(Ordering::Relaxed)
}

fn link_mode() -> Mode {
    STATUS.lock(Cell::get).mode
}

fn update_status(f: impl FnOnce(&mut DeviceStatus)) {
    STATUS.lock(|s| {
        let mut v = s.get();
        f(&mut v);
        s.set(v);
    });
}

fn command(m: ToRadio) {
    // a full queue means the radio is not listening; the user presses again
    let _ = COMMANDS.try_send(m);
    WORK.signal(());
}

/// LEDs may light with no USB host: the tier allows it and the user asked for it.
pub fn battery_leds() -> bool {
    LEDS_ALLOWED.load(Ordering::Relaxed) && STATUS.lock(Cell::get).battery_leds
}

/// The keyboard is wired: the USB state decides the LEDs and the typing, as on the wired board.
pub fn wired() -> bool {
    PLAN_SOURCE.load(Ordering::Relaxed) == Source::Wired as u32
}

// ---------------------------------------------------------------------------------------------------------------
// The scan task's side

/// Fn + the thumb keys, and the BLE passkey. Keys taken stay taken until they are let go.
struct RadioKeys {
    taken: [bool; NUM_KEYS],
    held_since: Option<u32>,
    passkey: u32,
    digits: u8,
}

impl RadioKeys {
    const NONE: Self = Self {
        taken: [false; NUM_KEYS],
        held_since: None,
        passkey: 0,
        digits: 0,
    };
}

fn idx(id: &str) -> usize {
    key_index(id).unwrap_or(0)
}

impl RadioKeys {
    /// Removes the keys it takes from `down`.
    fn filter(&mut self, down: &mut [bool; NUM_KEYS], fn_held: bool, ms: u32) {
        let [two_four, ble, pair, leds] = [idx("T1"), idx("T2"), idx("T3"), idx("T4")];
        let passkey = PASSKEY_WANTED.load(Ordering::Relaxed);
        let mut fresh = [None; 2];
        let mut n = 0;
        for (i, &d) in down.iter().enumerate() {
            if !d {
                self.taken[i] = false;
            } else if !self.taken[i] {
                let radio = fn_held && [two_four, ble, pair, leds].contains(&i);
                let typed = passkey && Self::passkey_key(i).is_some();
                if radio || typed {
                    self.taken[i] = true;
                    if n < fresh.len() {
                        fresh[n] = Some((i, radio));
                        n += 1;
                    }
                }
            }
        }
        for (i, radio) in fresh.into_iter().flatten() {
            if !radio {
                if let Some(k) = Self::passkey_key(i) {
                    self.enter(k);
                }
            } else if i == two_four {
                command(ToRadio::SetMode(Mode::Dongle));
            } else if i == ble {
                command(ToRadio::SetMode(Mode::Ble));
            } else if i == leds {
                command(ToRadio::SetBatteryLeds(
                    !STATUS.lock(Cell::get).battery_leds,
                ));
            }
        }
        // pairing forgets the old host: only after a hold
        if self.taken[pair] && down[pair] && fn_held {
            let since = *self.held_since.get_or_insert(ms);
            if since != u32::MAX && ms.wrapping_sub(since) >= HOLD_MS {
                command(ToRadio::PairBle);
                self.held_since = Some(u32::MAX);
            }
        } else {
            self.held_since = None;
        }
        for (d, &t) in down.iter_mut().zip(&self.taken) {
            *d &= !t;
        }
        if !passkey {
            (self.passkey, self.digits) = (0, 0);
        }
    }

    /// 0-9: that digit; 10: Enter; 11: Backspace.
    fn passkey_key(key: usize) -> Option<u8> {
        const KEYS: [&str; 12] = [
            "R2C11", "R2C2", "R2C3", "R2C4", "R2C5", "R2C6", "R2C7", "R2C8", "R2C9", "R2C10", "T2",
            "T4",
        ];
        KEYS.iter().position(|id| idx(id) == key).map(|n| n as u8)
    }

    fn enter(&mut self, k: u8) {
        match k {
            0..=9 if self.digits < 6 => {
                self.passkey = self.passkey * 10 + u32::from(k);
                self.digits += 1;
            }
            11 if self.digits > 0 => {
                self.passkey /= 10;
                self.digits -= 1;
            }
            _ => {}
        }
        if self.digits == 6 || (k == 10 && self.digits > 0) {
            command(ToRadio::Passkey(self.passkey));
            (self.passkey, self.digits) = (0, 0);
        }
    }
}

/// The scan task's power state.
pub struct Rig {
    power: Power,
    plan: Plan,
    gain: GateGain<NUM_KEYS>,
    /// The chip was started with USB 5 V present (and so with USB up and the full clock).
    usb_boot: bool,
    changed_since: Option<u32>,
    gain_at: u32,
    analog_at: u32,
    battery_mv: Option<u16>,
    analog: hw::Analog,
    keys: RadioKeys,
    /// Nothing is moving: the readings may be used to measure the gain.
    idle: bool,
    /// The ADCs and the sensor rail are off (between gated scans).
    asleep: bool,
}

impl Rig {
    pub fn new(usb_boot: bool) -> Self {
        if !usb_boot {
            hw::stop_init();
        }
        let now = super::now_ms();
        Self {
            power: Power::new(),
            plan: Plan {
                source: if usb_boot {
                    Source::Wired
                } else {
                    Source::Battery
                },
                tier: Tier::Full,
                period_us: FULL_PERIOD_US,
                gate_sensors: false,
                radio: false,
                link: false,
                stop: false,
                brain: true,
                leds: false,
            },
            gain: GateGain::new(),
            usb_boot,
            changed_since: None,
            gain_at: now,
            analog_at: now.wrapping_sub(ANALOG_EVERY_MS),
            battery_mv: None,
            analog: hw::Analog::new(),
            keys: RadioKeys::NONE,
            idle: false,
            asleep: false,
        }
    }

    pub const fn period_us(&self) -> u64 {
        self.plan.period_us as u64
    }

    /// How many full-rate scans one scan now stands for.
    pub const fn scan_div(&self) -> u8 {
        let d = self.plan.period_us / FULL_PERIOD_US;
        if d > 255 { 255 } else { d as u8 }
    }

    /// Waits for the next scan's time, with the sensors off meanwhile. Returns the deadline used.
    pub async fn wait(&mut self, scanner: &mut Scanner, mut deadline: u64) -> u64 {
        if !self.plan.gate_sensors {
            // the cable came while the sensors were off between two scans
            if core::mem::take(&mut self.asleep) {
                hw::sensors(true);
                Timer::after_micros(LEAD_US).await;
                scanner.wake();
            }
            Timer::at(Instant::from_micros(deadline)).await;
            return deadline;
        }
        let period = self.period_us();
        let brain_up = BRAIN_WANTED.load(Ordering::Relaxed);
        if self.plan.stop
            && !brain_up
            && !UART_BUSY.load(Ordering::Relaxed)
            && !hw::radio_irq()
            && period > LEAD_US + STOP_OVERHEAD_US + 1000
        {
            let ms = ((period - LEAD_US - STOP_OVERHEAD_US) / 1000) as u32;
            // A wake pin can end it early; counting the full time then only hurries the tier timers by one period
            hw::stop(ms);
            SLEPT_MS.fetch_add(ms, Ordering::Relaxed);
            deadline = Instant::now().as_micros() + LEAD_US;
        }
        Timer::at(Instant::from_micros(deadline.saturating_sub(LEAD_US))).await;
        hw::sensors(true);
        Timer::at(Instant::from_micros(deadline.saturating_sub(SPIN_US))).await;
        scanner.wake();
        self.asleep = false;
        while Instant::now().as_micros() < deadline {}
        deadline
    }

    /// After a good scan: the gain (measured when due, applied always), the analog readings, the sensors off.
    pub async fn after_scan(&mut self, scanner: &mut Scanner, keys: &mut [u16; NUM_KEYS]) {
        let now = super::now_ms();
        let gated = self.plan.gate_sensors;
        if gated
            && self.idle
            && (!self.gain.measured() || now.wrapping_sub(self.gain_at) >= GAIN_EVERY_MS)
        {
            let mut settled = [0u16; NUM_KEYS];
            Timer::after_millis(2).await;
            if scanner.scan_keys(&mut settled).is_ok() {
                self.gain.observe(keys, &settled);
                self.gain_at = now;
            }
        }
        if gated {
            self.gain.apply(keys);
        }
        // the ADCs are on here
        if now.wrapping_sub(self.analog_at) >= ANALOG_EVERY_MS {
            self.analog_at = now;
            if let Some(a) = self.analog.step() {
                self.battery_mv = Some(a.battery_mv);
                hw::high_input_current(
                    hw::usb_power() && power::high_input_current(a.cc1_mv, a.cc2_mv),
                );
                let percent = power::percent(a.battery_mv);
                let charging = hw::charging();
                update_status(|s| {
                    s.battery_mv = a.battery_mv;
                    s.battery_percent = percent;
                    s.charging = charging;
                });
                command(ToRadio::Battery(percent, charging));
            }
        }
        if gated {
            scanner.sleep();
            hw::sensors(false);
            self.asleep = true;
        }
    }

    /// Fn + thumb radio keys and the passkey: taken out of `down`.
    pub fn radio_keys(&mut self, down: &mut [bool; NUM_KEYS], layers: &[u8], ms: u32) {
        self.keys.filter(down, layers.contains(&LAYER_FN), ms);
    }

    /// After the engine: the new plan, applied. `activity`: a key is down. `steno`: the steno profile is active.
    /// Returns the plan when the cable has been plugged or unplugged (the caller restarts the chip).
    pub fn update(
        &mut self,
        shared: &mut super::Shared,
        knobs: &mut Knobs,
        activity: bool,
        steno: bool,
        ms: u32,
    ) -> bool {
        let moving = activity || shared.distance.iter().any(|&d| d >= WAKE_DEPTH);
        let vbus = hw::usb_power();
        let plan = self.power.update(&Inputs {
            now: ms,
            vbus,
            configured: crate::leds::USB_CONFIGURED.load(Ordering::Relaxed),
            switch_on: hw::switch_on(),
            battery_mv: self.battery_mv,
            activity: moving,
        });
        self.idle = !moving && shared.distance.iter().all(|&d| d < TRAVEL_FULL / 50);
        if vbus == self.usb_boot {
            self.changed_since = None;
        } else if ms.wrapping_sub(*self.changed_since.get_or_insert(ms)) >= PLUG_DEBOUNCE_MS {
            return true;
        }
        let old = self.plan;
        self.plan = plan;
        if plan.period_us != old.period_us {
            shared
                .front
                .set_rate((plan.period_us / FULL_PERIOD_US).ilog2() as u8);
        }
        shared.kb.set_scan_div(self.scan_div());
        knobs.set_pulse_ms(if plan.radio && link_mode() == Mode::Ble {
            BLE_PULSE_MS
        } else {
            0
        });
        let level = match (plan.link, plan.tier) {
            (false, _) => LinkPower::Off,
            (true, Tier::Active) => LinkPower::Active,
            (true, _) => LinkPower::Idle,
        };
        LINK_POWER.lock(|l| l.set(level));
        RADIO_ON.store(plan.radio, Ordering::Relaxed);
        PLAN_SOURCE.store(plan.source as u32, Ordering::Relaxed);
        LEDS_ALLOWED.store(plan.leds, Ordering::Relaxed);
        BRAIN_WANTED.store(
            plan.brain && (plan.source != Source::Battery || steno),
            Ordering::Relaxed,
        );
        // out of the tier that may light them: now, not at the LED task's next tick (which may be in Stop)
        if plan.source != Source::Wired && !battery_leds() {
            lykboard_board::leds::force_off();
        }
        update_status(|s| {
            s.source = plan.source as u8;
            s.tier = plan.tier as u8;
            s.switch_on = hw::switch_on();
        });
        WORK.signal(());
        false
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Vendor commands

/// A wireless command from the vendor interface. `fn_held`: the Fn key is down (needed to write the pair key).
pub fn vendor_request(buf: &[u8; VENDOR_REPORT_LEN], fn_held: bool) -> [u8; VENDOR_REPORT_LEN] {
    let code = match Request::decode(buf) {
        None => result::BAD_ARGUMENT,
        Some(Request::Status) => {
            command(ToRadio::GetStatus);
            result::OK
        }
        Some(Request::SetKey(_)) if !fn_held => result::NEEDS_HAND,
        Some(r) => {
            let m = match r {
                Request::SetKey(k) => ToRadio::SetKey(k),
                Request::SetMode(m) => ToRadio::SetMode(m),
                Request::Forget => ToRadio::PairBle,
                Request::BatteryLeds(on) => ToRadio::SetBatteryLeds(on),
                Request::Status => ToRadio::GetStatus,
            };
            command(m);
            result::OK
        }
    };
    let status = STATUS.lock(Cell::get);
    let code = if code == result::OK && status.link.is_none() {
        result::NO_RADIO
    } else {
        code
    };
    status.encode(buf[0], code)
}

// ---------------------------------------------------------------------------------------------------------------
// The UART

pub fn uart_config() -> Config {
    let mut c = Config::default();
    c.baudrate = uart::BAUD;
    c
}

struct Link<'d> {
    uart: BufferedUart<'d>,
    /// When the last byte went or came while WAKE was up.
    awake: Option<u32>,
}

impl Link<'_> {
    async fn send(&mut self, m: &ToRadio) {
        UART_BUSY.store(true, Ordering::Relaxed);
        if self.awake.is_none() {
            hw::radio_wake(true);
            Timer::after_micros(WAKE_LEAD_US).await;
        }
        self.awake = Some(super::now_ms());
        let mut frame = [0; uart::MAX_FRAME];
        let n = uart::encode(m, &mut frame);
        // a radio that is not there must not stall the keys
        let _ = with_timeout(Duration::from_millis(5), self.uart.write_all(&frame[..n])).await;
    }

    fn rest(&mut self, now: u32) {
        if self
            .awake
            .is_some_and(|t| now.wrapping_sub(t) >= WAKE_HOLD_MS)
        {
            self.awake = None;
            hw::radio_wake(false);
            UART_BUSY.store(false, Ordering::Relaxed);
        }
    }
}

fn on_status(s: Status) {
    PASSKEY_WANTED.store(s.passkey, Ordering::Relaxed);
    update_status(|d| {
        d.mode = s.mode;
        d.link = s.state;
        d.fingerprint = s.fingerprint;
        d.bonded = s.bonded;
        d.battery_leds = s.battery_leds;
    });
    if !wired() && s.state == Some(LinkState::Connected) {
        crate::steno::LEDS.store(s.leds, Ordering::Relaxed);
    }
}

/// Whether the steno typer may take its next step: over the radio, no faster than the link carries reports.
pub fn paced(ms: u32) -> bool {
    static LAST: AtomicU32 = AtomicU32::new(0);
    if !RADIO_ON.load(Ordering::Relaxed) {
        return true;
    }
    let pulse = if link_mode() == Mode::Ble {
        BLE_PULSE_MS
    } else {
        2
    };
    if ms.wrapping_sub(LAST.load(Ordering::Relaxed)) < pulse {
        return false;
    }
    LAST.store(ms, Ordering::Relaxed);
    true
}

#[embassy_executor::task]
pub async fn radio_task(uart: BufferedUart<'static>) -> ! {
    let mut link = Link { uart, awake: None };
    let mut decoder = Decoder::new();
    let mut held = Held::default();
    let mut keyboard = NkroReport::default();
    let (mut was_on, mut level) = (false, LinkPower::Off);
    let (mut status_at, mut repeat_at) = (0u32, 0u32);
    loop {
        let mut buf = [0u8; 32];
        let got = with_timeout(
            Duration::from_millis(20),
            select(WORK.wait(), link.uart.read(&mut buf)),
        )
        .await;
        if let Ok(embassy_futures::select::Either::Second(Ok(n))) = got {
            for &b in &buf[..n] {
                if let Some(ToHost::Status(s)) = decoder.push(b) {
                    on_status(s);
                }
            }
        }
        let now = super::now_ms();
        let on = RADIO_ON.load(Ordering::Relaxed);
        let want = LINK_POWER.lock(Cell::get);
        if want != level {
            level = want;
            link.send(&ToRadio::Power(level)).await;
        }
        while let Ok(m) = COMMANDS.try_receive() {
            link.send(&m).await;
            // the answer says what changed
            status_at = now.wrapping_sub(STATUS_EVERY_MS - 2);
        }
        if on {
            let mut out = [None; 4];
            if let Some(r) = super::REPORTS.try_take() {
                if !was_on || r.keyboard != keyboard {
                    keyboard = r.keyboard;
                    out[0] = Some(Report::Keyboard(keyboard));
                    repeat_at = now;
                }
            } else if !was_on && keyboard != NkroReport::default() {
                out[0] = Some(Report::Keyboard(keyboard));
            }
            out[1] = super::CONSUMER.try_take().map(Report::Consumer);
            out[2] = super::GAMEPAD.try_take().map(Report::Gamepad);
            out[3] = super::MOUSE_WAKE
                .try_take()
                .map(|()| Report::Mouse(super::take_mouse()));
            // what is held is said again, so a lost frame heals and the radio knows the F723 is there
            if out[0].is_none() && held.any() && now.wrapping_sub(repeat_at) >= uart::HELD_REPEAT_MS
            {
                out[0] = Some(Report::Keyboard(keyboard));
                repeat_at = now;
            }
            for r in out.into_iter().flatten() {
                held.note(&r);
                link.send(&ToRadio::Report(r)).await;
            }
        } else if was_on {
            // the cable took over, or the switch is out: nothing stays held at the other end
            for r in held.release() {
                link.send(&ToRadio::Report(r)).await;
            }
            keyboard = NkroReport::default();
        }
        was_on = on;
        if now.wrapping_sub(status_at) >= STATUS_EVERY_MS
            || (hw::radio_irq() && link.awake.is_none())
        {
            status_at = now;
            link.send(&ToRadio::Power(level)).await;
            link.send(&ToRadio::GetStatus).await;
        }
        link.rest(now);
    }
}
