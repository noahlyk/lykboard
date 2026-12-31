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

use core::cell::{Cell, RefCell};
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, Ordering};

use embassy_futures::select::select;
use embassy_stm32::usart::{BufferedUart, Config};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::channel::Channel;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer, with_deadline, with_timeout};
use embedded_io_async::{Read, Write};
use lykboard_board::swd as hw_swd;
use lykboard_board::wireless as hw;
use radio_link::gesture::Confirm;
use radio_link::hostkeys::{Action, HostKeys, Snapshot};
use radio_link::hosts::{self, Host, HostsView, Indication};
use radio_link::report::{Held, Report};
use radio_link::settings::SLOTS;
use radio_link::swd_service::{self, Hooks, Service};
use radio_link::uart::{
    self, Decoder, LinkState, Mode, Outgoing, Power as LinkPower, Status, ToHost, ToRadio,
};
use radio_link::update;
use radio_link::vendor::{DeviceStatus, HostsAnswer, Request, UpdateAnswer, bench, result};
use steno_common::blanking::Blanking;
use steno_common::clocks;
use steno_common::diag::{DiagPower, power_flags};
use steno_common::hid::{NkroReport, VENDOR_REPORT_LEN};
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::knob::Knobs;
use steno_common::noisefloor::NoiseFloor;
use steno_common::power::{
    self, Boot, Drain, FULL_PERIOD_US, GateGain, Go, Inputs, Plan, Power, RAIL_RAMP_US,
    SENSOR_SETTLE_US, Source, Tier, WAKE_DEPTH,
};
use steno_common::settings::TRAVEL_FULL;
use steno_common::usbpower::{Budget, Grant, Low, Phase, Sag, Session, Stages};
use steno_common::vbus::Cable;
use steno_leds::engine::{Alert, HostState};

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
/// The cell conversions while the switch reads out on USB: a reading every 10 ms (or every second scan, if slower).
const SWITCH_ANALOG_MS: u32 = 5;
/// The WAKE line goes up this long before the first byte, and stays this long after the last.
const WAKE_LEAD_US: u64 = 100;
const WAKE_HOLD_MS: u32 = 5;
const STATUS_EVERY_MS: u32 = 1000;
/// BLE hosts give a keyboard 7.5 to 15 ms intervals.
const BLE_PULSE_MS: u32 = 15;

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
static STAGES: Mutex<ThreadModeRawMutex, Cell<Stages>> = Mutex::new(Cell::new(Stages {
    phase: Phase::Cell,
    low_clock: false,
    sensors: true,
    brain: true,
    leds: true,
}));
/// The last configuration granted (`usbpower::Grant`), for the diagnostics.
static GRANTED: AtomicU8 = AtomicU8::new(0);
/// This plug-in session's power profile (`usbpower::Session::word`), for the diagnostics.
static SESSION: AtomicU32 = AtomicU32::new(0);
/// The latest VDD reading (VREFINT), mV; 0 before the first.
static VDD_MV: AtomicU16 = AtomicU16::new(0);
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
/// Bench flags (`vendor::bench`), set by the `BENCH` vendor command. RAM only: every power-up starts with none.
static BENCH: AtomicU32 = AtomicU32::new(0);
/// The board flag `store::flag::SWITCH_OFF_WIRED`: the switch out turns the keyboard off on USB too.
static SWITCH_OFF_WIRED: AtomicBool = AtomicBool::new(false);
/// The vendor command changed the board flags: the vendor task stores them (`take_flags_save`).
static FLAGS_SAVE: AtomicU32 = AtomicU32::new(NO_SAVE);
const NO_SAVE: u32 = u32::MAX;
/// The calibration in use changed (saved, locked in, wiped): the noise floor is worked out again. True at power-up,
/// so the floor is set wired too.
static CAL_CHANGED: AtomicBool = AtomicBool::new(true);
static PASSKEY_WANTED: AtomicBool = AtomicBool::new(false);
/// The radio's slot table, as of its last answer (`None`: a radio from before the slots, or no answer yet).
static HOSTS: Mutex<ThreadModeRawMutex, Cell<Option<HostsView>>> = Mutex::new(Cell::new(None));
/// The host indication on the LEDs lasts until this time (ms); 0: none.
static INDICATE_UNTIL: AtomicU32 = AtomicU32::new(0);
/// `Fn+Space` held: fed by the scan task, used up by a vendor command.
static CONFIRM: Mutex<ThreadModeRawMutex, Cell<Confirm>> = Mutex::new(Cell::new(Confirm::new()));
/// The SWD service owns the radio module's pins and UART lines (`swd_service`): `radio_task` keeps off them.
static SWD_ACTIVE: AtomicBool = AtomicBool::new(false);
/// The SWD service and its pins. Both are touched only from the vendor task and (for the idle timeout) the radio task.
static SWD: Mutex<ThreadModeRawMutex, RefCell<SwdRig>> = Mutex::new(RefCell::new(SwdRig {
    service: Service::new(),
    port: hw_swd::F723Swd::new(clocks::SYSCLK_HZ),
}));
/// The scan task has been round: look at the signals.
static WORK: Signal<ThreadModeRawMutex, ()> = Signal::new();
static COMMANDS: Channel<ThreadModeRawMutex, ToRadio, 4> = Channel::new();
/// The radio module's newest answer to an update request, handed to the host tool by its next `UPDATE` report.
static UPDATE_REPLY: Mutex<ThreadModeRawMutex, Cell<Option<update::Reply>>> =
    Mutex::new(Cell::new(None));
/// While the radio module is being updated WAKE stays up (it speaks only while WAKE is up): until this time (ms).
static UPDATING_UNTIL: AtomicU32 = AtomicU32::new(0);
/// Each update request keeps WAKE up this long.
const UPDATE_HOLD_MS: u32 = 2000;
/// Keyboard and consumer states in order, so that a tap made while the UART is busy is not overwritten by its release.
static KEYS: Channel<ThreadModeRawMutex, Report, 8> = Channel::new();

/// The stored board flags, at boot.
pub fn load_flags(flags: u8) {
    SWITCH_OFF_WIRED.store(
        flags & steno_common::store::flag::SWITCH_OFF_WIRED != 0,
        Ordering::Relaxed,
    );
}

/// The board flags to store, once, after the vendor command changed them.
pub fn take_flags_save() -> Option<u8> {
    let f = FLAGS_SAVE.swap(NO_SAVE, Ordering::Relaxed);
    (f != NO_SAVE).then_some(f as u8)
}

fn flags() -> u8 {
    use steno_common::store::flag;
    let on = |set: bool, bit: u8| if set { bit } else { 0 };
    // `flag::RETIRED_HUB_MODE` is never set again: the next save clears it
    on(
        SWITCH_OFF_WIRED.load(Ordering::Relaxed),
        flag::SWITCH_OFF_WIRED,
    )
}

/// Powered up with the switch out (the rules of `power::Power::update`: on USB only when the switch is set to win;
/// on the cell always, since the hardware should have cut the power): off at once, before USB starts, so the host
/// never sees the keyboard. Never returns then.
///
/// Judged by `power::BootCheck`: out for `SWITCH_OFF_MS` with a cell known (no USB, or the cell voltage high during
/// the out), else for `SWITCH_OFF_NOCELL_MS` without a break (a no-cell sense dips for about 250 ms). Returns at the
/// first reading in, so at most about 0.7 s. After `Scanner::new` (ADC1 on) and `wireless::init` (the battery sense
/// set up). A press out after it returned is the running judge's (`Power`), which counts it from its first reading.
pub fn off_at_boot(usb_boot: bool) {
    if usb_boot && !SWITCH_OFF_WIRED.load(Ordering::Relaxed) {
        return;
    }
    let mut check = power::BootCheck::new();
    let mut analog = hw::Analog::new();
    loop {
        let on = hw::switch_on();
        // one conversion a step: a cell reading every second step
        let mv = if on {
            None
        } else {
            analog.step().map(|r| r.battery_mv)
        };
        match check.update(super::now_ms(), on, mv, !usb_boot) {
            Boot::On => return,
            Boot::Off => hw::power_off(),
            Boot::Undecided => {}
        }
        embassy_time::block_for(Duration::from_millis(BOOT_STEP_MS));
        lykboard_board::watchdog::pet();
    }
}

/// How often `off_at_boot` reads the switch (and takes one of the two conversions of a cell reading).
const BOOT_STEP_MS: u64 = 5;

/// The keyboard or consumer report changed.
pub fn report(mut r: Report) {
    // full: the radio has been gone for a while, the newest states matter
    while let Err(embassy_sync::channel::TrySendError::Full(back)) = KEYS.try_send(r) {
        let _ = KEYS.try_receive();
        r = back;
    }
    WORK.signal(());
}

/// A new calibration is in use.
pub fn calibration_changed() {
    CAL_CHANGED.store(true, Ordering::Relaxed);
}

/// The bench flag `LOOP_SCAN`: the scan task's loop takes the samples, not the timer (`crate::sampler`).
pub fn loop_scan() -> bool {
    BENCH.load(Ordering::Relaxed) & u32::from(bench::LOOP_SCAN) != 0
}

/// The bench flag `WALK_FIRST`: no key edge's report goes first (`steno_common::early`).
pub fn walk_first() -> bool {
    BENCH.load(Ordering::Relaxed) & u32::from(bench::WALK_FIRST) != 0
}

/// The bench flag `SOF_FOLLOW`: the timer's scan follows the host's start of frame (`crate::sof::follow`).
#[cfg(feature = "sof_follow")]
pub fn sof_follow() -> bool {
    BENCH.load(Ordering::Relaxed) & u32::from(bench::SOF_FOLLOW) != 0
}

/// The bench flag `LEAD`: a moving key's newest reading decides (`Frontend::set_lead`). Off unless set.
pub fn lead() -> bool {
    BENCH.load(Ordering::Relaxed) & u32::from(bench::LEAD) != 0
}

/// The bench flag `FULL_PASSES`: the scan runs every pass in full (`steno_common::rest`).
pub fn full_passes() -> bool {
    BENCH.load(Ordering::Relaxed) & u32::from(bench::FULL_PASSES) != 0
}

/// The radio link is connected and running next to the sensors now (wireless, or the bench flag): a calibration
/// taken now has the radio's noise in it.
pub fn radio_streaming() -> bool {
    LINK_POWER.lock(Cell::get) != LinkPower::Off
        && STATUS.lock(Cell::get).link == Some(LinkState::Connected)
}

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

/// A host change is being shown on the LEDs (`hosts::Indication`): they may light for it with no cable and with the
/// battery LEDs off, as far as the power tier allows LEDs at all. The held rescue light (`leds::rescue`) and a
/// brightness edit (`leds::editing`) count too.
pub fn indicating() -> bool {
    let until = INDICATE_UNTIL.load(Ordering::Relaxed);
    let host = until != 0 && (until.wrapping_sub(super::now_ms()) as i32) > 0;
    LEDS_ALLOWED.load(Ordering::Relaxed)
        && (host || super::leds::rescue() || super::leds::editing())
}

/// The keyboard is wired: the USB state decides the LEDs and the typing, as on the wired board.
pub fn staged() -> Stages {
    STAGES.lock(Cell::get)
}

/// The USB power page of the diagnostics.
pub fn diag_power() -> DiagPower {
    let s = staged();
    let flag = |on: bool, bit: u8| if on { bit } else { 0 };
    let grant = Grant::from_u8(GRANTED.load(Ordering::Relaxed));
    let session = Session::from_word(SESSION.load(Ordering::Relaxed));
    DiagPower {
        phase: s.phase as u8,
        grant: grant as u8,
        host: u8::from(super::USB_HOST.load(Ordering::Relaxed)),
        flags: flag(s.low_clock, power_flags::LOW_CLOCK)
            | flag(s.sensors, power_flags::SENSORS)
            | flag(s.brain, power_flags::BRAIN)
            | flag(s.leds, power_flags::LEDS),
        budget_ma: steno_common::usbpower::DECLARED_MA,
        estimate_ma: s.estimate_ma(),
        session: session.low as u8,
        brown_outs: session.brown_outs,
        vdd_mv: VDD_MV.load(Ordering::Relaxed),
    }
}

pub fn wired() -> bool {
    PLAN_SOURCE.load(Ordering::Relaxed) == Source::Wired as u32
}

// ---------------------------------------------------------------------------------------------------------------
// The scan task's side

/// Fn + the thumb keys, and the BLE passkey. Keys taken stay taken until they are let go. Fn is the physical key,
/// whatever the keymap says. `Fn+Space` acts in `Confirm` (on release, or as the gesture).
struct RadioKeys {
    taken: [bool; NUM_KEYS],
    /// Some key is taken (kept by `filter`, for `Rig::radio_calm`).
    any_taken: bool,
    host: HostKeys,
    passkey: u32,
    digits: u8,
}

impl RadioKeys {
    const NONE: Self = Self {
        taken: [false; NUM_KEYS],
        any_taken: false,
        host: HostKeys::new(),
        passkey: 0,
        digits: 0,
    };
}

/// The number row keys 1.. that choose a Bluetooth slot while Fn + Enter or Fn + Del is held (`hostkeys`).
const SLOT_KEYS: [&str; 4] = ["R2C2", "R2C3", "R2C4", "R2C5"];

fn idx(id: &str) -> usize {
    key_index(id).unwrap_or(0)
}

impl RadioKeys {
    /// Removes the keys it takes from `down`.
    fn filter(
        &mut self,
        down: &mut [bool; NUM_KEYS],
        stroke: &[bool; NUM_KEYS],
        fn_held: bool,
        ms: u32,
    ) {
        let [two_four, ble, pair, leds] = [idx("T1"), idx("T2"), idx("T3"), idx("T4")];
        let slot_keys: [usize; SLOTS] = core::array::from_fn(|d| idx(SLOT_KEYS[d]));
        let passkey = PASSKEY_WANTED.load(Ordering::Relaxed);
        // a slot digit counts while Fn and Enter or Del are held; never while the passkey is typed
        let chord = fn_held && !passkey && (down[ble] || down[pair]);
        let mut fresh = [None; 2];
        let mut n = 0;
        for (i, &d) in down.iter().enumerate() {
            if !d {
                self.taken[i] = false;
            } else if !self.taken[i] {
                // a key already in a steno chord stays in it
                let radio = fn_held && !stroke[i] && [two_four, ble, pair, leds].contains(&i);
                let typed = passkey && Self::passkey_key(i).is_some();
                let digit = chord && !stroke[i] && slot_keys.contains(&i);
                if radio || typed || digit {
                    self.taken[i] = true;
                    if n < fresh.len() {
                        fresh[n] = Some((i, radio || digit));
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
            } else if i == leds {
                command(ToRadio::SetBatteryLeds(
                    !STATUS.lock(Cell::get).battery_leds,
                ));
            }
        }
        // Enter (Bluetooth, or a slot with a digit) and Del (pairing, after a hold) are decided by `HostKeys`
        let held = |i: usize| self.taken[i] && down[i];
        let snap = Snapshot {
            fn_held,
            ble: held(ble),
            pair: held(pair),
            digits: core::array::from_fn(|d| held(slot_keys[d])),
            passkey,
        };
        for a in self.host.scan(&snap, ms).into_iter().flatten() {
            command(match a {
                Action::Ble => ToRadio::SetMode(Mode::Ble),
                Action::Select(d) => ToRadio::SelectHost(Host::Ble(d)),
                Action::PairActive => ToRadio::PairBle,
                Action::PairSlot(d) => ToRadio::PairSlot(d),
            });
        }
        for (d, &t) in down.iter_mut().zip(&self.taken) {
            *d &= !t;
        }
        self.any_taken = self.taken.contains(&true);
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
    /// The USB power budget: what may be on, in stages (`usbpower`).
    budget: Budget,
    /// This plug-in session's power profile, kept across the board's own resets (`usbpower::Session`).
    session: Session,
    /// VDD sagging on USB (`usbpower::Sag`).
    sag: Sag,
    stages: Stages,
    power: Power,
    plan: Plan,
    gain: GateGain<NUM_KEYS>,
    /// The chip was started with USB 5 V present (and so with USB up and the full clock).
    usb_boot: bool,
    cable: Cable,
    /// The restart for a plug or unplug waits for flash work in flight, like a shutdown.
    restart: Drain,
    gain_at: u32,
    analog_at: u32,
    /// The last cell reading reported (status and radio).
    reported_at: u32,
    /// A cell reading not yet given to `Power` (each is given once: the switch rule needs to know when it was taken).
    battery_new: Option<u16>,
    analog: hw::Analog,
    keys: RadioKeys,
    /// Nothing is moving: the readings may be used to measure the gain.
    idle: bool,
    /// The ADCs and the sensor rail are off (between gated scans).
    asleep: bool,
    /// Radio-aware scanning (bench flag `BLANKING`): off, it does nothing.
    blank: Blanking,
    /// RADIO_IRQ was high when this scan's window opened.
    busy_start: bool,
    /// The noise floor is applied to the engine (not wired).
    floor_on: bool,
}

impl Rig {
    pub fn new(usb_boot: bool) -> Self {
        if !usb_boot {
            hw::stop_init();
        }
        let now = super::now_ms();
        if usb_boot {
            STAGES.lock(|s| s.set(Stages::WAITING));
        }
        // the power profile of this plug-in session: low after a brown-out, normal on the cell (the cable went)
        let session = Session::at_boot(
            usb_boot,
            Session::from_word(hw::session_word()),
            crate::diag::boot_stop(),
            crate::diag::boot_reset(),
        );
        hw::keep_session(session.word());
        SESSION.store(session.word(), Ordering::Relaxed);
        let mut budget = Budget::new();
        budget.set_low(session.low);
        Self {
            budget,
            session,
            sag: Sag::new(),
            stages: if usb_boot {
                Stages::WAITING
            } else {
                Budget::new().step(now, false, Grant::None, false)
            },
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
                shut_down: false,
                closing: false,
            },
            gain: GateGain::new(),
            usb_boot,
            cable: Cable::new(usb_boot),
            restart: Drain::new(),
            gain_at: now,
            analog_at: now.wrapping_sub(ANALOG_EVERY_MS),
            reported_at: now.wrapping_sub(ANALOG_EVERY_MS),
            battery_new: None,
            analog: hw::Analog::new(),
            keys: RadioKeys::NONE,
            idle: false,
            asleep: false,
            blank: Blanking::new(),
            busy_start: false,
            floor_on: false,
        }
    }

    pub const fn usb_boot(&self) -> bool {
        self.usb_boot
    }

    pub const fn period_us(&self) -> u64 {
        self.plan.period_us as u64
    }

    /// The sensors are switched off between scans (the cell's slower tiers): `after_scan` corrects such a scan's
    /// readings before the filter sees them.
    pub const fn gated(&self) -> bool {
        self.plan.gate_sensors
    }

    /// How many full-rate scans one scan now stands for.
    pub const fn scan_div(&self) -> u8 {
        let d = self.plan.period_us / FULL_PERIOD_US;
        if d > 255 { 255 } else { d as u8 }
    }

    /// The sensors are on and the scan runs at the full rate with nothing to wake: the scan's timer (`sampler`), or
    /// a scan locked to the USB frame (`sof_lock`), may time it.
    pub const fn ungated(&self) -> bool {
        !self.plan.gate_sensors && !self.asleep
    }

    /// The core runs at its full clock (the scan's timer counts it).
    pub const fn full_clock(&self) -> bool {
        !self.stages.low_clock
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
        // the window of this scan opens with the sensor rail
        self.busy_start = hw::radio_irq();
        Timer::at(Instant::from_micros(deadline.saturating_sub(SPIN_US))).await;
        scanner.wake();
        self.asleep = false;
        while Instant::now().as_micros() < deadline {}
        deadline
    }

    /// How often the analog readings are taken. Faster while the switch reads out on USB: a high cell reading then
    /// tells the switch out from a no-cell dip at once (`power::Switch`).
    fn analog_every() -> u32 {
        if hw::usb_power() && !hw::switch_on() {
            SWITCH_ANALOG_MS
        } else {
            ANALOG_EVERY_MS
        }
    }

    /// [`Self::after_scan`] has something to do at `now`: the sensors are gated between scans (the gain, the rail
    /// off again), or the analog readings are due. Otherwise it does nothing at all, and at the full rate on the
    /// cable that is every pass but one in a few thousand: the scan asks here first and leaves the call out.
    pub fn after_scan_due(&self, now: u32) -> bool {
        self.plan.gate_sensors || now.wrapping_sub(self.analog_at) >= Self::analog_every()
    }

    /// After a good scan, at `now` (the board's milliseconds): the gain (measured when due, applied always), the
    /// analog readings, the sensors off.
    pub async fn after_scan(
        &mut self,
        scanner: &mut Scanner,
        keys: &mut [u16; NUM_KEYS],
        now: u32,
    ) {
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
            // radio-aware scanning: a no-op unless the bench flag is on and the link is up
            let overlapped =
                self.blank.enabled() && self.plan.link && (self.busy_start || hw::radio_irq());
            self.blank.filter(overlapped, keys);
        }
        // the ADCs are on here
        if now.wrapping_sub(self.analog_at) >= Self::analog_every() {
            self.analog_at = now;
            if let Some(a) = self.analog.step() {
                self.battery_new = Some(a.battery_mv);
                VDD_MV.store(a.vdd_mv, Ordering::Relaxed);
                // the supply giving way on USB: the LEDs off for the rest of the plug-in session
                if self.usb_boot && self.sag.step(a.vdd_mv) && self.budget.low() == Low::None {
                    self.session = self.session.sagged();
                    self.budget.set_low(self.session.low);
                    hw::keep_session(self.session.word());
                    SESSION.store(self.session.word(), Ordering::Relaxed);
                }
            }
            // reported at the usual pace however fast the readings come
            if let Some(mv) = self.battery_new
                && now.wrapping_sub(self.reported_at) >= ANALOG_EVERY_MS
            {
                self.reported_at = now;
                let percent = power::percent(mv);
                let charging = hw::charging();
                update_status(|s| {
                    s.battery_mv = mv;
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

    /// [`Self::radio_keys`] would do nothing on this scan, whatever keys are down: the physical Fn key is up
    /// (`travel`: how deep each key is), no passkey is being typed, no key is taken, and neither the dongle gesture
    /// nor the Bluetooth chords wait for a key to come up or for time to pass. One of the conditions of a rest pass
    /// (`steno_common::rest`): while Fn is held every pass runs in full.
    pub fn radio_calm(&self, travel: &[u16; NUM_KEYS]) -> bool {
        !Confirm::fn_down(travel)
            && !PASSKEY_WANTED.load(Ordering::Relaxed)
            && !self.keys.any_taken
            && self.keys.host.idle()
            && self.keys.passkey == 0
            && self.keys.digits == 0
            && CONFIRM.lock(Cell::get).idle()
    }

    /// Fn + thumb radio keys and the passkey: taken out of `down`. `travel`: how deep each physical key is.
    ///
    /// `raw_tap`: the Fn + Space press of this scan was the raw profile's gesture (enter or leave, `rawgesture`): it
    /// is used up, so letting go of it does not select the dongle.
    pub fn radio_keys(
        &mut self,
        down: &mut [bool; NUM_KEYS],
        travel: &[u16; NUM_KEYS],
        stroke: &[bool; NUM_KEYS],
        ms: u32,
        raw_tap: bool,
    ) {
        let mut confirm = CONFIRM.lock(Cell::get);
        if raw_tap {
            confirm.consume();
        }
        if confirm.scan(travel, ms) {
            command(ToRadio::SetMode(Mode::Dongle));
        }
        CONFIRM.lock(|c| c.set(confirm));
        self.keys.filter(down, stroke, Confirm::fn_down(travel), ms);
    }

    /// After the engine: the new plan, applied. `activity`: a key is down. `steno`: the steno profile is active.
    /// Returns true when the cable has been plugged or unplugged (the caller restarts the chip), after any flash work
    /// in flight (`power::Drain`, at most `power::DRAIN_MAX_MS`). Switched off, it shuts down here, after the same
    /// wait.
    pub fn update(
        &mut self,
        shared: &mut super::Shared,
        knobs: &mut Knobs,
        activity: bool,
        steno: bool,
        ms: u32,
    ) -> bool {
        // the deepest key of this scan's depths (`Frontend::deepest`: no pass over the keys here, on every scan)
        let deepest = shared.front.deepest();
        let moving = activity || deepest >= WAKE_DEPTH;
        // the cable to plan by: what the chip booted with until a change is certain (`steno_common::vbus`)
        let host = crate::leds::USB_CONFIGURED.load(Ordering::Relaxed)
            && !super::SUSPENDED.load(Ordering::Relaxed);
        let cable = self.cable.step(ms, hw::usb_power(), host);
        self.power.set_bench_radio(
            BENCH.load(Ordering::Relaxed) & u32::from(bench::RADIO_WHILE_WIRED) != 0,
        );
        self.power
            .set_switch_off_wired(SWITCH_OFF_WIRED.load(Ordering::Relaxed));
        // flash work a cut would interrupt: the brain's step in flight, the board flags not saved yet (the vendor task
        // saves them right after its answer)
        let flash_busy =
            crate::steno::brain_flash_busy() || FLAGS_SAVE.load(Ordering::Relaxed) != NO_SAVE;
        let plan = self.power.update(&Inputs {
            now: ms,
            vbus: cable.present,
            configured: crate::leds::USB_CONFIGURED.load(Ordering::Relaxed),
            switch_on: hw::switch_on(),
            battery_mv: self.battery_new.take(),
            activity: moving,
            flash_busy,
        });
        let stages = self.budget.step(
            ms,
            self.usb_boot,
            Grant::from_u8(super::USB_GRANT.load(Ordering::Relaxed)),
            super::USB_HOST.load(Ordering::Relaxed),
        );
        if stages.low_clock != self.stages.low_clock {
            lykboard_board::clocks::set_low(stages.low_clock);
        }
        self.stages = stages;
        STAGES.lock(|s| s.set(stages));
        GRANTED.store(self.budget.grant() as u8, Ordering::Relaxed);
        if plan.shut_down {
            // the off loop counts its times in core cycles at full speed
            if stages.low_clock {
                lykboard_board::clocks::set_low(false);
            }
            // the host sees the keyboard unplugged and a Bluetooth host loses the link: both release every key
            hw::power_off();
        }
        self.blank
            .set_enabled(BENCH.load(Ordering::Relaxed) & u32::from(bench::BLANKING) != 0);
        // Thresholds raised to each key's measured noise (rest and held-down, from the calibration in use: a key
        // locked in by the learner or calibrated by hand), wired and wireless alike, so noise never actuates or
        // chatters; a quiet key is not touched. Recompiled when the calibration changes. Wireless also sees a press
        // in two scans; the confirm is for the Active tier only: at the Pause and Idle rates a second scan would be 8
        // to 25 ms away and could lose a quick tap.
        let wireless = plan.source != Source::Wired;
        if wireless != self.floor_on || CAL_CHANGED.swap(false, Ordering::Relaxed) {
            self.floor_on = wireless;
            recompile_floor(shared, wireless);
        }
        shared
            .profiles
            .engine
            .set_confirm(wireless && plan.tier == Tier::Active);
        self.idle = !moving && deepest < TRAVEL_FULL / 50;
        if self.restart.step(ms, cable.restart, flash_busy) == Go::Now {
            return true;
        }
        // waiting to shut down or restart: no new brain flash work
        crate::steno::set_closing(plan.closing || self.restart.waiting());
        // USB suspend with the sensors gated (policy `GateSensors`): the power plan, slowed and gated
        let plan = super::with_suspend(|s| {
            s.bus(super::SUSPENDED.load(Ordering::Relaxed), ms);
            stages.apply(s.plan(plan))
        });
        super::diag::GATED.store(
            u8::from(plan.gate_sensors && plan.source == Source::Wired),
            Ordering::Relaxed,
        );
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
            // `Full` with a link only happens with the bench flag: the noise bench wants the busy link
            (true, Tier::Active | Tier::Full) => LinkPower::Active,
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
        if plan.source != Source::Wired && !battery_leds() && !indicating() {
            lykboard_board::leds::force_off();
        }
        update_status(|s| {
            s.source = plan.source as u8;
            s.tier = plan.tier as u8;
            s.switch_on = self.power.switch_in();
        });
        // The radio task acts on a new plan, on reports while the radio runs, and takes the reports itself without USB;
        // wired with the radio off it has nothing to do each scan (it still wakes every 20 ms on its own), and waking it
        // anyway put one more task poll in every scan period
        if plan.radio || plan != old || !super::USB_TASKS.load(Ordering::Relaxed) {
            WORK.signal(());
        }
        false
    }
}

/// The engine's thresholds from the calibration in use (`Rig::update`): when the calibration or the power source
/// changed, so in flash and not in the ITCM with the pass that asks.
#[cold]
#[inline(never)]
fn recompile_floor(shared: &mut super::Shared, wireless: bool) {
    // game keys are tuned to noise measured as they run: with the radio only if the calibration had it
    let floor =
        NoiseFloor::from_calibration(&shared.cal).with_tuning(!wireless || shared.cal.radio);
    shared.profiles.engine.set_noise_floor(Some(floor));
}

// ---------------------------------------------------------------------------------------------------------------
// Vendor commands

struct SwdRig {
    service: Service,
    port: hw_swd::F723Swd,
}

/// What the app does around an SWD session: the radio link keeps quiet (`radio_task` looks at `SWD_ACTIVE`), WAKE
/// goes low and the module's reset is released; afterwards the link starts over.
struct SwdHooks;

impl Hooks for SwdHooks {
    fn enter(&mut self) {
        SWD_ACTIVE.store(true, Ordering::Relaxed);
        hw::radio_wake(false);
        hw::radio_reset(false);
    }

    fn leave(&mut self) {
        hw::radio_reset(false);
        SWD_ACTIVE.store(false, Ordering::Relaxed);
        WORK.signal(());
    }
}

/// An SWD service report (`radio_link::swd_service`). `Enter` is asked for the hand like the pair key.
fn swd_request(
    r: &swd_service::Request,
    confirm: impl FnOnce() -> bool,
) -> [u8; VENDOR_REPORT_LEN] {
    lykboard_board::watchdog::pet();
    let now = super::now_ms();
    SWD.lock(|c| {
        let mut rig = c.borrow_mut();
        let rig = &mut *rig;
        rig.service
            .handle(&mut rig.port, &mut SwdHooks, now, r, confirm)
            .encode()
    })
}

/// Ends an idle SWD session (called by the radio task about every 20 ms).
fn swd_tick(now: u32) {
    SWD.lock(|c| {
        let mut rig = c.borrow_mut();
        let rig = &mut *rig;
        rig.service.tick(&mut rig.port, &mut SwdHooks, now);
    });
}

/// A wireless command from the vendor interface.
pub fn vendor_request(buf: &[u8; VENDOR_REPORT_LEN]) -> [u8; VENDOR_REPORT_LEN] {
    let confirm = || {
        let mut c = CONFIRM.lock(Cell::get);
        let made = c.take(super::now_ms());
        CONFIRM.lock(|s| s.set(c));
        made
    };
    let code = match Request::decode(buf) {
        None => result::BAD_ARGUMENT,
        Some(Request::Status) => {
            command(ToRadio::GetStatus);
            result::OK
        }
        Some(Request::Update(u)) => return update_request(u),
        Some(Request::Swd(r)) => return swd_request(&r, confirm),
        Some(Request::Hosts) => {
            // the answer is the table the radio last said; asking again brings a fresher one next time
            command(ToRadio::GetStatus);
            let view = HOSTS.lock(Cell::get);
            let code = if STATUS.lock(Cell::get).link.is_none() {
                result::NO_RADIO
            } else {
                result::OK
            };
            return HostsAnswer { result: code, view }.encode();
        }
        Some(Request::Bench(flags)) => {
            BENCH.store(u32::from(flags), Ordering::Relaxed);
            // (the scan's next pass runs in full and takes the switches that are read there)
            crate::shared_touched();
            WORK.signal(());
            result::OK
        }
        #[cfg(feature = "sof_follow")]
        Some(Request::Wasd(set)) => {
            if let Some((flags, margin)) = set {
                crate::wasd::set_switches(flags, margin);
                crate::shared_touched();
            }
            // answered whether a radio is there or not
            let mut answer = STATUS.lock(Cell::get).encode(buf[0], result::OK);
            answer[17] = BENCH.load(Ordering::Relaxed) as u8;
            answer[18] = flags();
            (answer[19], answer[20]) = crate::wasd::switches();
            return answer;
        }
        Some(Request::SwitchOffUsb(set)) => {
            // the keyboard's own setting: answered whether a radio is there or not
            if let Some(on) = set {
                SWITCH_OFF_WIRED.store(on, Ordering::Relaxed);
                FLAGS_SAVE.store(u32::from(flags()), Ordering::Relaxed);
                WORK.signal(());
            }
            let mut answer = STATUS.lock(Cell::get).encode(buf[0], result::OK);
            answer[17] = BENCH.load(Ordering::Relaxed) as u8;
            answer[18] = flags();
            return answer;
        }
        Some(r) => match r.for_keyboard(confirm) {
            Ok(m) => {
                command(m);
                result::OK
            }
            Err(code) => code,
        },
    };
    let status = STATUS.lock(Cell::get);
    let code = if code == result::OK && status.link.is_none() {
        result::NO_RADIO
    } else {
        code
    };
    let mut answer = status.encode(buf[0], code);
    // byte 17 of every answer: the bench flags in force; byte 18: the board flags
    answer[17] = BENCH.load(Ordering::Relaxed) as u8;
    answer[18] = flags();
    answer
}

/// An update request of the host tool (`radio_link::update`): relayed to the radio module, whose answers come back in
/// the replies to the host's next reports. A `Status` request is not relayed: it only fetches the newest answer.
fn update_request(u: update::Request) -> [u8; VENDOR_REPORT_LEN] {
    let code = if u == update::Request::Status {
        result::OK
    } else {
        UPDATING_UNTIL.store(
            super::now_ms().wrapping_add(UPDATE_HOLD_MS),
            Ordering::Relaxed,
        );
        if COMMANDS.try_send(ToRadio::Update(u)).is_ok() {
            WORK.signal(());
            result::OK
        } else {
            result::BUSY
        }
    };
    let reply = UPDATE_REPLY.lock(Cell::take);
    let code = if code == result::OK && STATUS.lock(Cell::get).link.is_none() {
        result::NO_RADIO
    } else {
        code
    };
    UpdateAnswer {
        result: code,
        reply,
    }
    .encode()
}

fn updating(now: u32) -> bool {
    let until = UPDATING_UNTIL.load(Ordering::Relaxed);
    until != 0 && (until.wrapping_sub(now) as i32) > 0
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
    decoder: Decoder,
    /// The number of the last message.
    seq: u8,
    /// When the last byte went or came while WAKE was up.
    awake: Option<u32>,
}

impl Link<'_> {
    /// Sends `m` until the radio acknowledges it; gives up after `SEND_TRIES`.
    async fn send(&mut self, m: &ToRadio) {
        UART_BUSY.store(true, Ordering::Relaxed);
        if self.awake.is_none() {
            hw::radio_wake(true);
            Timer::after_micros(WAKE_LEAD_US).await;
        }
        self.seq = self.seq.wrapping_add(1);
        let mut out = Outgoing::new(self.seq, *m);
        while let Some(frame) = out.attempt() {
            self.awake = Some(super::now_ms());
            // a radio that is not there must not stall the keys
            let _ = with_timeout(Duration::from_millis(5), self.uart.write_all(frame)).await;
            let until = Instant::now() + Duration::from_millis(u64::from(uart::ACK_WAIT_MS));
            loop {
                let mut buf = [0u8; 32];
                let Ok(Ok(n)) = with_deadline(until, self.uart.read(&mut buf)).await else {
                    break;
                };
                if self.take(&buf[..n]) == Some(self.seq) {
                    return;
                }
            }
        }
    }

    /// Received bytes. Returns the last acknowledged number in them.
    fn take(&mut self, bytes: &[u8]) -> Option<u8> {
        let mut acked = None;
        for &b in bytes {
            match self.decoder.push(b) {
                Some(ToHost::Status(s)) => on_status(s),
                Some(ToHost::Ack(n)) => acked = Some(n),
                Some(ToHost::Update(r)) => UPDATE_REPLY.lock(|c| c.set(Some(r))),
                Some(ToHost::Hosts(v)) => on_hosts(v),
                None => {}
            }
        }
        acked
    }

    fn rest(&mut self, now: u32) {
        if self
            .awake
            .is_some_and(|t| now.wrapping_sub(t) >= WAKE_HOLD_MS && !updating(now))
        {
            self.awake = None;
            hw::radio_wake(false);
            UART_BUSY.store(false, Ordering::Relaxed);
        }
    }
}

/// The radio's slot table: kept for `calib radio hosts`, and a change is shown on the LEDs.
fn on_hosts(v: HostsView) {
    let prev = HOSTS.lock(|c| c.replace(Some(v)));
    if wired() {
        return;
    }
    if let Some(i) = hosts::indication(prev.as_ref(), &v) {
        INDICATE_UNTIL.store(super::now_ms().wrapping_add(i.ms()), Ordering::Relaxed);
        match i {
            Indication::Searching(n) => {
                crate::leds::alert_host(n, HostState::Searching, i.ms());
            }
            Indication::Connected(n) => {
                crate::leds::alert_host(n, HostState::Connected, i.ms());
            }
            Indication::Pairing(n) => {
                crate::leds::alert_host(n, HostState::Pairing, i.ms());
            }
            Indication::Error => crate::leds::alert(Alert::Error),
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

async fn send(link: &mut Link<'_>, held: &mut Held, r: Report) {
    held.note(&r);
    link.send(&ToRadio::Report(r)).await;
}

#[embassy_executor::task]
pub async fn radio_task(uart: BufferedUart<'static>) -> ! {
    let mut link = Link {
        uart,
        decoder: Decoder::new(),
        seq: 0,
        awake: None,
    };
    let mut held = Held::default();
    // the newest keyboard state, and the one last sent
    let (mut newest, mut keyboard) = (NkroReport::default(), NkroReport::default());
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
            link.take(&buf[..n]);
        }
        let now = super::now_ms();
        swd_tick(now);
        if SWD_ACTIVE.load(Ordering::Relaxed) {
            // the SWD service has the module: nothing is sent, what the module says is not listened to
            link.awake = None;
            link.decoder = Decoder::new();
            UART_BUSY.store(false, Ordering::Relaxed);
            while COMMANDS.try_receive().is_ok() {}
            while KEYS.try_receive().is_ok() {}
            was_on = false;
            continue;
        }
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
        // Over the radio the scan's typer waits for this to be taken (`paced`): nothing else empties the hand-over
        // then, with a charger on the cable too (the USB tasks run, no host takes). On a cable to a host the report
        // is the USB task's alone: taken here (while that task was still sending the one before, or when this task
        // was polled first) it never reached the host (`typing::radio_takes_reports`)
        if steno_hands::typing::radio_takes_reports(on) && super::REPORTS.try_take().is_some() {
            crate::diag::REPORTS_RADIO.fetch_add(1, Ordering::Relaxed);
        }
        if on {
            if !was_on && newest != NkroReport::default() && KEYS.is_empty() {
                keyboard = newest;
                send(&mut link, &mut held, Report::Keyboard(keyboard)).await;
                repeat_at = now;
            }
            while let Ok(r) = KEYS.try_receive() {
                if let Report::Keyboard(k) = r {
                    (newest, keyboard) = (k, k);
                    repeat_at = now;
                }
                send(&mut link, &mut held, r).await;
            }
            if let Some(g) = super::GAMEPAD.try_take() {
                send(&mut link, &mut held, Report::Gamepad(g)).await;
            }
            if super::MOUSE_WAKE.try_take().is_some() {
                send(&mut link, &mut held, Report::Mouse(super::take_mouse())).await;
            }
            // what is held is said again, so that the radio knows the F723 is there
            if held.any() && now.wrapping_sub(repeat_at) >= uart::HELD_REPEAT_MS {
                repeat_at = now;
                send(&mut link, &mut held, Report::Keyboard(keyboard)).await;
            }
        } else {
            while let Ok(r) = KEYS.try_receive() {
                if let Report::Keyboard(k) = r {
                    newest = k;
                }
            }
            if was_on {
                // the cable took over, or the switch is out: nothing stays held at the other end
                for r in held.release() {
                    link.send(&ToRadio::Report(r)).await;
                }
                keyboard = NkroReport::default();
            }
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
