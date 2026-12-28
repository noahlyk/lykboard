//! Power management of the wireless revision.
//!
//! Where the power comes from, which tier the keyboard runs in, what each tier switches off, the battery level, and
//! the gain of a Hall sensor read shortly after its supply came on.
//!
//! The hardware side (clocks, the sensor rail, Stop mode, the radio) is the app's; every decision is made here.
//!
//! # Rules
//!
//! - **The cable wins** (the default). With a USB host the keyboard is a wired keyboard whatever the power switch says:
//!   full scan rate, sensors always on, radio off. The switch only decides whether the cell is connected.
//! - **Unless the switch is set to win** (`Power::set_switch_off_wired`, a stored board flag): then the switch out
//!   means off on USB too. The board cannot cut its own supply with USB present (the charger's output follows USB, and
//!   Q701 holds SYSOFF low so the cell keeps charging), so off is `Plan::shut_down`: the app disconnects from the host,
//!   powers down the sensors, LEDs, radio and brain, and keeps the chip in Stop mode until the switch is back in.
//! - On the cell with the switch out the hardware cuts the power. If the chip still runs (something holds the supply
//!   up), it shuts down the same way, whatever the setting.
//! - On a charger (5 V, no host after `ENUMERATE_MS`) it is wireless while charging, if the switch is in.
//! - On the cell, the tier follows the time since a key last moved. Every tier keeps all features; the first key
//!   after a pause is seen up to one scan period late.
//! - LEDs are off without a USB host unless the user turned them on, and then only while typing and above `LED_MIN_MV`.
//! - Below `EMPTY_MV` the keyboard stops (releases everything, drops the link) until it has recharged past
//!   `RECOVER_MV`.
//! - The switch is judged by `Switch` the same with or without a cell: out for 30 ms is off when a cell is known (no
//!   USB, or the cell voltage reads high while the sense is low), else out for 700 ms without a break (no cell: the
//!   charger's battery detection makes the sense dip for about 250 ms twice a second). A judged out counts from the
//!   first reading after power-up (no "armed" wait), so the last of a quick run of presses always wins.
//! - A shutdown waits for flash work in flight (`Drain`, `Inputs::flash_busy`): a brain flash step not yet answered,
//!   a board flags save not yet done. At most `DRAIN_MAX_MS`, nothing when nothing is in flight; meanwhile everything
//!   runs on and no new flash work starts (`Plan::closing`). The switch back in during the wait cancels it.
//! - The power-up check is `BootCheck`; the off loop judges the way back in with `Switch::out`.
//! - Switched off on USB, the charge light is dark when the cell voltage shows the charger's no-battery pattern
//!   (`CellWatch`), else red / green from the charger's CHG pin (`charge_light`).

/// Where the power and the keystrokes go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Source {
    /// A USB host (or one expected: just plugged in).
    #[default]
    Wired = 0,
    /// USB 5 V and no host.
    Charger = 1,
    Battery = 2,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Tier {
    /// Wired: 8 kHz, nothing gated.
    #[default]
    Full = 0,
    /// A key moved in the last `PAUSE_AFTER_MS`.
    Active = 1,
    Pause = 2,
    Idle = 3,
    /// Nothing for `DEEP_AFTER_MS`: the link is dropped too.
    Deep = 4,
    /// Switch out: nothing is sent. (Hardware disconnects the cell; this covers a charger, and every shut-down.)
    Off = 5,
    /// Battery empty.
    Empty = 6,
}

pub const ENUMERATE_MS: u32 = 3000;
pub const PAUSE_AFTER_MS: u32 = 2000;
pub const IDLE_AFTER_MS: u32 = 60_000;
pub const DEEP_AFTER_MS: u32 = 30 * 60_000;
/// Scan periods.
pub const FULL_PERIOD_US: u32 = 125;
/// 1 kHz: the analog knobs need it.
pub const ACTIVE_PERIOD_US: u32 = 1000;
pub const PAUSE_PERIOD_US: u32 = 8000;
/// As long as a quick tap holds its key.
///
/// No sensor can wake the chip (they are unpowered between scans), so a shorter tap can be missed. Estimated cost against 20 Hz / 10 Hz: Idle about 3.8 mA instead of
/// 2.2, Deep about 3.5 mA instead of 1.3 (`docs/wireless.md`).
pub const IDLE_PERIOD_US: u32 = 25_000;
pub const DEEP_PERIOD_US: u32 = 25_000;
/// Switched off or empty: only the switch, the cable and the cell are watched.
pub const HALT_PERIOD_US: u32 = 100_000;
// The power switch (`Switch`). Its sense `PWR_ON` is the cell voltage through the switch: out it is a solid 0 V
// through the pull-down (R707) whatever the cell; in it is VBAT, steady with a cell, but with no cell fitted the
// charger's battery detection pulls it to about 0 V for about 250 ms at about 2 Hz (TI SLUS810N 9.3.5.4, Figure 10-4;
// first board, 2026-12-25: VBAT 24 to 4180 mV), and at other times leaves it high for a minute. The cell voltage
// (VBAT_SENSE, the cell side of the switch, 1 M / 1 M with 100 nF: 50 ms time constant) tells the two apart.

/// Out this long, with a cell known to be there, is off: no noticeable delay.
///
/// A cell is known when the board runs without USB 5 V, or when a cell reading taken during this out reads at least
/// [`SWITCH_CELL_MV`]: the sense low while the cell is high can only be the switch.
pub const SWITCH_OFF_MS: u32 = 30;
/// Out this long without a break is off whatever the cell readings say (no cell fitted, or no reading): longer than
/// the charger's longest no-cell low.
///
/// Guess: the datasheet gives `tDET` 250 ms typical and no maximum; lows up to 600 ms are allowed for. The PoC's
/// request 0x57 reports the longest low seen, to check it on the board.
pub const SWITCH_OFF_NOCELL_MS: u32 = 700;
/// A cell reading at least this high during an out proves a cell.
///
/// Above the 2.46 V that the sense divider can still show 30 ms into a no-cell low (4.2 V decaying with up to 56 ms:
/// 50 ms nominal, 10 % capacitor and 1 % resistors), below a cell in normal use (a deeply discharged one under 3 V
/// gets the longer [`SWITCH_OFF_NOCELL_MS`], which is still correct). Margin chosen, not measured.
pub const SWITCH_CELL_MV: u16 = 3000;
/// ... and taken at least this long into the out: before that the divider's capacitor may still hold the high phase
/// of a no-cell cycle (see [`SWITCH_CELL_MV`]).
pub const SWITCH_CELL_LAG_MS: u32 = 30;
/// Out (judged), the switch reading in this long is in again; the off loop restarts the keyboard after the same time
/// (out is a solid 0 V, so any high is the switch; a no-cell high lasts about 250 ms).
pub const SWITCH_ON_MS: u32 = 50;
const _: () =
    assert!(SWITCH_CELL_LAG_MS <= SWITCH_OFF_NOCELL_MS && SWITCH_OFF_MS < SWITCH_OFF_NOCELL_MS);

/// The power switch, judged from its sense and the cell voltage, the same with or without a cell.
///
/// - Out: the sense low for [`SWITCH_OFF_MS`] when a cell is known (no USB 5 V, or a cell reading of at least
///   [`SWITCH_CELL_MV`] taken [`SWITCH_CELL_LAG_MS`] or more into the low), else for [`SWITCH_OFF_NOCELL_MS`] without a
///   break.
/// - In again: the sense high for [`SWITCH_ON_MS`].
///
/// A judged out is [`off`](Switch::off) at once, from the first reading on: there is no "armed" wait after power-up.
/// (There was one, 1 s in before an out counted: an out within the first second after a boot, the last of a quick run
/// of presses, then left the keyboard on with the switch out for good. The debounce times above already ignore every
/// glitch and every no-cell dip.)
///
/// Readings may come in any order with the sense: the divider's capacitor is slower (a no-cell high needs about 55 ms
/// or more to read 3 V) than any caller samples the sense (25 ms at most), so a high reading cannot slip into a
/// no-cell low.
#[derive(Clone, Copy, Debug, Default)]
pub struct Switch {
    /// The sense's current run: its level and since when (`None` before the first reading).
    run: Option<(bool, u32)>,
    /// A cell reading during this low proved a cell.
    cell_seen: bool,
    out: bool,
}

impl Switch {
    /// Judged in until the readings say otherwise.
    pub const fn new() -> Self {
        Self {
            run: None,
            cell_seen: false,
            out: false,
        }
    }

    /// Judged out until the sense has read in for [`SWITCH_ON_MS`]: the off loop's judge.
    pub const fn out() -> Self {
        Self {
            out: true,
            ..Self::new()
        }
    }

    /// One reading of the sense (`on`: it reads in) at `now` ms. `cell_mv`: a cell voltage reading taken since the
    /// last call, if any (a reading from before must not be passed again). `on_cell`: no USB 5 V, so the board runs
    /// from a cell and one is fitted.
    pub const fn update(&mut self, now: u32, on: bool, cell_mv: Option<u16>, on_cell: bool) {
        let since = match self.run {
            Some((level, t)) if level == on => t,
            _ => {
                self.run = Some((on, now));
                self.cell_seen = false;
                now
            }
        };
        let held = now.wrapping_sub(since);
        if on {
            if self.out && held >= SWITCH_ON_MS {
                self.out = false;
            }
        } else if !self.out {
            if let Some(mv) = cell_mv
                && held >= SWITCH_CELL_LAG_MS
                && mv >= SWITCH_CELL_MV
            {
                self.cell_seen = true;
            }
            let delay = if on_cell || self.cell_seen {
                SWITCH_OFF_MS
            } else {
                SWITCH_OFF_NOCELL_MS
            };
            if held >= delay {
                self.out = true;
            }
        }
    }

    /// Judged in (also while a no-cell low has not lasted long enough to count).
    pub const fn is_in(&self) -> bool {
        !self.out
    }

    /// Judged out: shut the keyboard down.
    pub const fn off(&self) -> bool {
        self.out
    }
}

/// What the power-up check says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Boot {
    /// Not yet: read again.
    Undecided,
    /// The switch reads in: boot.
    On,
    /// The switch is out: off at once, before USB starts.
    Off,
}

/// The power-up check (the app's and the one-key image's): the switch's first reading in boots at once; an out is
/// judged by [`Switch`] (so at most [`SWITCH_OFF_NOCELL_MS`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct BootCheck {
    switch: Switch,
}

impl BootCheck {
    pub const fn new() -> Self {
        Self {
            switch: Switch::new(),
        }
    }

    /// One reading, as [`Switch::update`].
    pub const fn update(
        &mut self,
        now: u32,
        on: bool,
        cell_mv: Option<u16>,
        on_cell: bool,
    ) -> Boot {
        if on {
            return Boot::On;
        }
        self.switch.update(now, false, cell_mv, on_cell);
        if self.switch.off() {
            Boot::Off
        } else {
            Boot::Undecided
        }
    }
}

/// The longest a shutdown (or the restart that follows a plug or unplug) waits for flash work in flight.
///
/// The work: a step of a brain update (begin, chunk, commit) or a dictionary overlay write or clear the brain has
/// not answered yet, or a save of the board flags not yet done. A step normally ends within milliseconds (a block
/// erase within 2 s at the flash's worst); the F723 waits up to 10 s for a stalled one (`steno_hands::tagteam::STEP_MS`)
/// and 3 s for an overlay request (`DICT_MS`), but a shutdown does not wait that long: past 3 s the step is torn
/// (an image lands in the slot not running, a dictionary push opens as none: nothing half-written is ever used).
/// Nothing in flight: no wait at all.
pub const DRAIN_MAX_MS: u32 = 3000;

/// What to do about a shutdown (or a restart) the power rules ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Go {
    /// Nothing asked: run on.
    Run,
    /// Asked, flash work in flight: run on, start no new flash work, ask again.
    Wait,
    /// Go now.
    Now,
}

/// Holds a shutdown back while flash work is in flight, at most [`DRAIN_MAX_MS`].
///
/// Asked again after it stopped being asked (the switch back in, then out again), the wait starts over: it never
/// carries over a press.
#[derive(Clone, Copy, Debug, Default)]
pub struct Drain {
    since: Option<u32>,
}

impl Drain {
    pub const fn new() -> Self {
        Self { since: None }
    }

    /// `want`: the rules ask to go; `busy`: flash work is in flight that a cut would interrupt.
    pub const fn step(&mut self, now: u32, want: bool, busy: bool) -> Go {
        if !want {
            self.since = None;
            return Go::Run;
        }
        let since = if let Some(t) = self.since {
            t
        } else {
            self.since = Some(now);
            now
        };
        if !busy || now.wrapping_sub(since) >= DRAIN_MAX_MS {
            Go::Now
        } else {
            Go::Wait
        }
    }

    /// Asked and waiting: no new flash work may start.
    pub const fn waiting(&self) -> bool {
        self.since.is_some()
    }
}

pub const EMPTY_MV: u16 = 3500;
pub const RECOVER_MV: u16 = 3650;
/// The cell must read low (or recovered) this long: a radio burst or an LED frame sags it for milliseconds.
pub const BATTERY_HOLD_MS: u32 = 3000;
/// The LEDs need 3.7 V.
pub const LED_MIN_MV: u16 = 3700;
const LED_HYSTERESIS_MV: u16 = 50;

/// After the sensor rail is switched on it needs this long to come up ...
pub const RAIL_RAMP_US: u32 = 100;
/// ... and each sensor's RC output (48 us time constant) this long to be within half a percent.
pub const SENSOR_SETTLE_US: u32 = 250;
/// A key this deep (thousandths of travel) counts as moving, whatever the actuation point.
pub const WAKE_DEPTH: u16 = 80;

#[derive(Clone, Copy, Debug, Default)]
pub struct Inputs {
    /// Milliseconds, including time spent in Stop mode.
    pub now: u32,
    /// USB 5 V present.
    pub vbus: bool,
    /// A host configured the device.
    pub configured: bool,
    /// The switch's sense reads in (judged by [`Switch`]).
    pub switch_on: bool,
    /// A reading of the cell's voltage taken since the last call, if any (each reading is passed once: the switch
    /// rule needs to know when it was taken).
    pub battery_mv: Option<u16>,
    /// A key is down or deeper than `WAKE_DEPTH`.
    pub activity: bool,
    /// Flash work is in flight that a cut would interrupt (a brain flash step not yet answered, a board flags save
    /// not yet done): a shutdown waits for it, at most [`DRAIN_MAX_MS`] ([`Drain`]).
    pub flash_busy: bool,
}

/// What to do until the next call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub source: Source,
    pub tier: Tier,
    pub period_us: u32,
    /// Sensors powered only around each scan.
    pub gate_sensors: bool,
    /// Keystrokes go over the radio.
    pub radio: bool,
    /// The radio's link is kept up (relaxed outside `Active`).
    pub link: bool,
    /// Stop mode between scans (the cable is out and nothing needs the clocks).
    pub stop: bool,
    /// The steno brain may run (if the steno profile wants it).
    pub brain: bool,
    /// LEDs may light without a host (the user's setting is applied by the caller).
    pub leds: bool,
    /// Switched off while the chip still has power: shut everything down and wait in Stop mode for the switch.
    pub shut_down: bool,
    /// A shutdown waits for flash work in flight: start no new flash work (brain updates, dictionary writes).
    pub closing: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Power {
    plugged_at: Option<u32>,
    last_activity: Option<u32>,
    low_since: Option<u32>,
    recovered_since: Option<u32>,
    empty: bool,
    led_ok: bool,
    /// Bench only: keep the radio link up while wired. RAM only, off at every power-up.
    bench_radio: bool,
    /// The switch out means off on USB too (the stored board flag; off: the cable wins).
    switch_off_wired: bool,
    switch: Switch,
    drain: Drain,
}

impl Power {
    pub const fn new() -> Self {
        Self {
            plugged_at: None,
            last_activity: None,
            low_since: None,
            recovered_since: None,
            empty: false,
            led_ok: false,
            bench_radio: false,
            switch_off_wired: false,
            switch: Switch::new(),
            drain: Drain::new(),
        }
    }

    /// The board flag `store::flag::SWITCH_OFF_WIRED`: the power switch out turns the keyboard off with USB present
    /// too (it keeps charging). Off, the cable wins.
    pub const fn set_switch_off_wired(&mut self, on: bool) {
        self.switch_off_wired = on;
    }

    pub const fn switch_off_wired(&self) -> bool {
        self.switch_off_wired
    }

    /// The power switch as judged (in, also during a no-cell low too short to count as out).
    pub const fn switch_in(&self) -> bool {
        self.switch.is_in()
    }

    /// Bench switch (vendor command `BENCH`): the radio link stays up while a USB host is present, so that the noise
    /// bench can run with the radio on while the tools talk over USB. Off by default and never stored: the cable wins
    /// again at the next power-up. It changes only `Plan::link` of the wired plan; keystrokes still go over USB only
    /// (`Plan::radio` stays false), the sensors are not gated and the scan stays at full rate.
    pub const fn set_bench_radio(&mut self, on: bool) {
        self.bench_radio = on;
    }

    pub const fn bench_radio(&self) -> bool {
        self.bench_radio
    }

    fn source(&mut self, i: &Inputs) -> Source {
        if !i.vbus {
            self.plugged_at = None;
            return Source::Battery;
        }
        // the wait starts over whenever the host has us configured: a bus reset (a host booting, or handing over from
        // its firmware) must not make the keyboard jump to the radio
        if i.configured {
            self.plugged_at = Some(i.now);
        }
        let since = *self.plugged_at.get_or_insert(i.now);
        if i.now.wrapping_sub(since) < ENUMERATE_MS {
            Source::Wired
        } else {
            // so that the grace period does not come round again when the timer wraps
            self.plugged_at = Some(i.now.wrapping_sub(ENUMERATE_MS));
            Source::Charger
        }
    }

    fn battery(&mut self, i: &Inputs, source: Source) {
        if source != Source::Battery {
            // charging: whatever it read before no longer holds
            self.empty = false;
            self.low_since = None;
        }
        let Some(mv) = i.battery_mv else { return };
        let held = |since: &mut Option<u32>, condition: bool| {
            if condition {
                i.now.wrapping_sub(*since.get_or_insert(i.now)) >= BATTERY_HOLD_MS
            } else {
                *since = None;
                false
            }
        };
        if held(
            &mut self.low_since,
            source == Source::Battery && mv < EMPTY_MV,
        ) {
            self.empty = true;
        }
        if held(&mut self.recovered_since, self.empty && mv >= RECOVER_MV) {
            self.empty = false;
        }
        if mv >= LED_MIN_MV + LED_HYSTERESIS_MV {
            self.led_ok = true;
        } else if mv < LED_MIN_MV {
            self.led_ok = false;
        }
    }

    pub fn update(&mut self, i: &Inputs) -> Plan {
        let source = self.source(i);
        self.battery(i, source);
        if i.activity || self.last_activity.is_none() {
            self.last_activity = Some(i.now);
        }
        let quiet = i.now.wrapping_sub(self.last_activity.unwrap_or(i.now));
        // saturate, so that a very long sleep does not wrap round to "just typed"
        if quiet > DEEP_AFTER_MS {
            self.last_activity = Some(i.now.wrapping_sub(DEEP_AFTER_MS));
        }
        self.switch
            .update(i.now, i.switch_on, i.battery_mv, !i.vbus);
        let off = self.switch.off() && (self.switch_off_wired || source == Source::Battery);
        if self.drain.step(i.now, off, i.flash_busy) == Go::Now {
            return Plan {
                source,
                tier: Tier::Off,
                period_us: HALT_PERIOD_US,
                gate_sensors: true,
                radio: false,
                link: false,
                stop: false,
                brain: false,
                leds: false,
                shut_down: true,
                closing: true,
            };
        }
        // Waiting for flash work before a shutdown: everything runs on as if the switch were still in (the brain
        // above all, so that it can finish), only no new flash work starts.
        let closing = self.drain.waiting();
        let switch_in = self.switch.is_in() || closing;
        if source == Source::Wired {
            return Plan {
                source,
                tier: Tier::Full,
                period_us: FULL_PERIOD_US,
                gate_sensors: false,
                radio: false,
                link: self.bench_radio,
                stop: false,
                brain: true,
                leds: false,
                shut_down: false,
                closing,
            };
        }
        let tier = if !switch_in {
            Tier::Off
        } else if self.empty {
            Tier::Empty
        } else if quiet < PAUSE_AFTER_MS {
            Tier::Active
        } else if quiet < IDLE_AFTER_MS {
            Tier::Pause
        } else if quiet < DEEP_AFTER_MS {
            Tier::Idle
        } else {
            Tier::Deep
        };
        let period_us = match tier {
            Tier::Full => FULL_PERIOD_US,
            Tier::Active => ACTIVE_PERIOD_US,
            Tier::Pause => PAUSE_PERIOD_US,
            Tier::Idle => IDLE_PERIOD_US,
            Tier::Deep => DEEP_PERIOD_US,
            Tier::Off | Tier::Empty => HALT_PERIOD_US,
        };
        let on = !matches!(tier, Tier::Off | Tier::Empty);
        Plan {
            source,
            tier,
            period_us,
            gate_sensors: true,
            radio: on,
            link: on && tier != Tier::Deep,
            // with USB 5 V there is power to spare, and the USB peripheral is up
            stop: source == Source::Battery && tier != Tier::Active,
            brain: matches!(tier, Tier::Active | Tier::Pause | Tier::Idle),
            leds: tier == Tier::Active && (source == Source::Charger || self.led_ok),
            shut_down: false,
            closing,
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Is a cell fitted? (for the charge light while switched off on USB)

/// Whether a cell is fitted, as far as the voltage on the charger's BAT pin shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Cell {
    /// Too few readings, or readings that fit neither pattern.
    #[default]
    Unknown = 0,
    /// Steady, in a cell's range. A charger that held BAT steady with no cell would look the same.
    Present = 1,
    /// The charger's battery detection at work, or nothing on BAT at all.
    Absent = 2,
}

/// Readings of the cell voltage that [`CellWatch`] keeps (the newest replace the oldest).
pub const CELL_WINDOW: usize = 16;
/// Readings before any verdict: the two extremes on each side, so one stray reading cannot decide.
pub const CELL_MIN_READINGS: usize = 4;
/// Absent: the second-highest and second-lowest reading are this far apart.
///
/// The BQ24075 without a battery (datasheet SLUS810N, 9.3.5.4 and Figure 10-4) runs its detection over and over: a
/// sink pulls BAT under VLOWV (3.0 V), the pre-charge current lifts it back over VRCH (4.1 V), about 250 ms each
/// (`tDET`); the figure shows 0 V to about 4.2 V at roughly 2 Hz. A cell moves a few hundred mV at most when charging
/// starts or stops (its internal resistance), never this much in seconds. The value is a guess between the two.
pub const CELL_ABSENT_SWING_MV: u16 = 700;
/// Absent: every reading but one is below this. No cell under 1 V takes a charge; the BAT pin with nothing on it does.
pub const CELL_ABSENT_FLOOR_MV: u16 = 1000;
/// Present: the second-highest and second-lowest reading are closer than this, and the second-lowest is at least
/// [`CELL_PRESENT_MIN_MV`].
pub const CELL_PRESENT_SPREAD_MV: u16 = 300;
/// The pre-charge range starts here (a protected cell cuts off at about 2.5 V).
pub const CELL_PRESENT_MIN_MV: u16 = 2000;
/// The start-up burst: [`CELL_BURST`] readings this far apart.
///
/// 10 readings over 540 ms cover a whole cycle of the datasheet's detection pattern, so a cell-less board is known
/// before the light first shows.
pub const CELL_BURST_MS: u32 = 60;
pub const CELL_BURST: usize = 10;
/// After the burst, the wait between readings is chosen at random from here to [`CELL_WAKE_MAX_MS`].
///
/// A fixed interval could stay in step with the detection cycle and see only its high half. The longest stays well
/// inside the 4 s watchdog.
pub const CELL_WAKE_MIN_MS: u32 = 700;
pub const CELL_WAKE_MAX_MS: u32 = 1000;
const _: () = assert!(CELL_BURST <= CELL_WINDOW && CELL_BURST >= CELL_MIN_READINGS);
const _: () = assert!(CELL_WAKE_MAX_MS * 1000 * 2 < crate::crash::WATCHDOG_TIMEOUT_US);
const _: () = assert!(CELL_PRESENT_SPREAD_MV < CELL_ABSENT_SWING_MV);

/// Decides from the cell voltage whether a cell is fitted.
///
/// Used while switched off on USB, where the charger's CHG pin cannot tell "charged" from "no cell" (it is high
/// impedance in both, SLUS810N Table 9-2). When in doubt the answer is [`Cell::Unknown`], and the light shows as
/// before (red / green): only a clear no-cell pattern turns it dark, so a fitted cell never loses its light to a
/// wrong guess.
#[derive(Clone, Debug, Default)]
pub struct CellWatch {
    mv: [u16; CELL_WINDOW],
    len: usize,
    next: usize,
    /// Readings so far, up to [`CELL_BURST`].
    taken: usize,
    rng: u32,
}

impl CellWatch {
    pub const fn new() -> Self {
        Self {
            mv: [0; CELL_WINDOW],
            len: 0,
            next: 0,
            taken: 0,
            rng: 0x2545_F491,
        }
    }

    /// One reading of the cell voltage.
    pub const fn push(&mut self, mv: u16) {
        self.mv[self.next] = mv;
        self.next = (self.next + 1) % CELL_WINDOW;
        if self.len < CELL_WINDOW {
            self.len += 1;
        }
        if self.taken < CELL_BURST {
            self.taken += 1;
        }
    }

    /// A reading that failed (the ADC did not finish): it counts towards the burst, so the light still shows.
    pub const fn missed(&mut self) {
        if self.taken < CELL_BURST {
            self.taken += 1;
        }
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The start-up burst is done: the verdict is worth showing.
    pub const fn ready(&self) -> bool {
        self.taken >= CELL_BURST
    }

    /// How long to wait before the next reading: [`CELL_BURST_MS`] during the burst, then a random time in
    /// [`CELL_WAKE_MIN_MS`]..=[`CELL_WAKE_MAX_MS`].
    pub const fn wake_ms(&mut self) -> u32 {
        if !self.ready() {
            return CELL_BURST_MS;
        }
        // xorshift32
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        CELL_WAKE_MIN_MS + x % (CELL_WAKE_MAX_MS - CELL_WAKE_MIN_MS + 1)
    }

    /// The verdict over the readings kept.
    pub fn verdict(&self) -> Cell {
        if self.len < CELL_MIN_READINGS {
            return Cell::Unknown;
        }
        let r = &self.mv[..self.len];
        // the second-lowest and second-highest: one stray reading on either side changes nothing
        let (mut lo, mut hi) = ([u16::MAX; 2], [0u16; 2]);
        for &v in r {
            if v < lo[0] {
                lo = [v, lo[0]];
            } else if v < lo[1] {
                lo[1] = v;
            }
            if v > hi[0] {
                hi = [v, hi[0]];
            } else if v > hi[1] {
                hi[1] = v;
            }
        }
        let (lo, hi) = (lo[1], hi[1]);
        if hi < CELL_ABSENT_FLOOR_MV || hi.saturating_sub(lo) >= CELL_ABSENT_SWING_MV {
            Cell::Absent
        } else if lo >= CELL_PRESENT_MIN_MV && hi - lo < CELL_PRESENT_SPREAD_MV {
            Cell::Present
        } else {
            Cell::Unknown
        }
    }
}

/// The charge light while switched off on USB (LED1, under T3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeLight {
    Dark,
    /// Dim red.
    Charging,
    /// Dim green: CHG says not charging (charged, or a charge timer fault: the pin cannot tell them apart).
    Charged,
}

/// Dark without USB or when the cell is clearly absent; otherwise the charger's CHG pin (`charging` = CHG low).
pub const fn charge_light(usb: bool, charging: bool, cell: Cell) -> ChargeLight {
    if !usb || matches!(cell, Cell::Absent) {
        ChargeLight::Dark
    } else if charging {
        ChargeLight::Charging
    } else {
        ChargeLight::Charged
    }
}

/// Cell voltage to percent: a lithium-polymer cell's resting curve at a light load, roughly.
pub fn percent(mv: u16) -> u8 {
    const CURVE: [(u16, u8); 11] = [
        (3500, 0),
        (3680, 10),
        (3730, 20),
        (3760, 30),
        (3790, 40),
        (3820, 50),
        (3870, 60),
        (3920, 70),
        (4000, 80),
        (4090, 90),
        (4180, 100),
    ];
    if mv <= CURVE[0].0 {
        return 0;
    }
    for w in CURVE.windows(2) {
        let [(a, pa), (b, pb)] = [w[0], w[1]];
        if mv < b {
            return pa + ((mv - a) as u32 * (pb - pa) as u32 / (b - a) as u32) as u8;
        }
    }
    100
}

/// Fraction bits of `GateGain`.
const Q: u32 = 14;
const ONE: u16 = 1 << Q;

/// The per-key gain of a gated sensor reading.
///
/// A sensor read `SENSOR_SETTLE_US` after power-on is short of its settled value by a fixed fraction (the RC filter,
/// and each capacitor's tolerance), so it is a gain. It is measured whenever a gated scan is followed by one
/// with the rail left on, and applied to the raw readings so that one calibration serves both.
#[derive(Clone, Debug)]
pub struct GateGain<const N: usize> {
    /// settled / gated, Q14.
    gain: [u16; N],
    measured: bool,
}

impl<const N: usize> Default for GateGain<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> GateGain<N> {
    pub const fn new() -> Self {
        Self {
            gain: [ONE; N],
            measured: false,
        }
    }

    pub const fn measured(&self) -> bool {
        self.measured
    }

    /// Both readings of the same keys, milliseconds apart.
    pub fn observe(&mut self, gated: &[u16; N], settled: &[u16; N]) {
        for ((g, &gated), &settled) in self.gain.iter_mut().zip(gated).zip(settled) {
            if gated < 64 {
                continue;
            }
            // anything past a few percent is a key that moved, or a broken sensor
            let ratio = ((u32::from(settled) << Q) / u32::from(gated))
                .clamp(u32::from(ONE) * 31 / 32, u32::from(ONE) * 9 / 8)
                as u16;
            *g = if self.measured {
                ((u32::from(*g) * 3 + u32::from(ratio) + 2) / 4) as u16
            } else {
                ratio
            };
        }
        self.measured = true;
    }

    /// Corrects gated readings in place.
    pub fn apply(&self, raw: &mut [u16; N]) {
        for (r, &g) in raw.iter_mut().zip(&self.gain) {
            *r = ((u32::from(*r) * u32::from(g) + (1 << (Q - 1))) >> Q).min(4095) as u16;
        }
    }
}
