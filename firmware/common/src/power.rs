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
/// The switch must read in this long, without a break, before an out can shut the keyboard down.
///
/// Its sense is `PWR_ON`, which the switch takes from the cell. With no cell fitted the charger drives it, with short
/// dips (first board, 2026-12-25: one 2 ms dip at power-up, then steady for a minute; the 50 ms rule before this one
/// boot-looped there). Out is a steady 0 V through the pull-down.
pub const SWITCH_ARM_MS: u32 = 1000;
/// Once armed, the switch reading out this long shuts the keyboard down: no noticeable delay, 15 times the longest
/// dip measured with no cell.
pub const SWITCH_OFF_MS: u32 = 30;
/// Powered up with the switch reading out this long without a break (before USB starts): straight to off. Out is a
/// solid 0 V; a cell-less sense dips for about 2 ms at most.
pub const SWITCH_BOOT_OFF_MS: u32 = 200;
/// Off, the switch reading in this long restarts the keyboard (out is a solid 0 V, so any high is the switch).
pub const SWITCH_ON_MS: u32 = 50;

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
    pub switch_on: bool,
    /// The cell's voltage, if measured.
    pub battery_mv: Option<u16>,
    /// A key is down or deeper than `WAKE_DEPTH`.
    pub activity: bool,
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
    /// Since when the switch has read the way it does now, and which way.
    switch_since: Option<(bool, u32)>,
    /// The switch has read in for `SWITCH_ARM_MS`.
    switch_armed: bool,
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
            switch_since: None,
            switch_armed: false,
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

    /// The switch has read in for `SWITCH_ARM_MS` at some point, and has now read out for `SWITCH_OFF_MS`.
    const fn switched_off(&mut self, i: &Inputs) -> bool {
        let since = match self.switch_since {
            Some((on, t)) if on == i.switch_on => t,
            _ => {
                self.switch_since = Some((i.switch_on, i.now));
                i.now
            }
        };
        let held = i.now.wrapping_sub(since);
        if i.switch_on {
            if held >= SWITCH_ARM_MS {
                self.switch_armed = true;
            }
            return false;
        }
        self.switch_armed && held >= SWITCH_OFF_MS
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
        if self.switched_off(i) && (self.switch_off_wired || source == Source::Battery) {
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
            };
        }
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
            };
        }
        let tier = if !i.switch_on {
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
        }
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
