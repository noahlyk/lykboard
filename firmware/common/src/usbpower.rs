//! USB power budget: what may draw current when, and the low-power profile after a brown-out.
//!
//! A device may draw 100 mA until the host configures it (USB 2.0 7.2.1). Until the host sets a configuration, the
//! core runs at half clock, the sensor rail and the LED supply are off and the brain is held in reset. Then the stages
//! come up one after the other, so that the port sees steps and not one jump.
//!
//! **One configuration, 100 mA** ([`DECLARED_MA`]). A bus-powered hub budgets one unit load, 100 mA, per downstream
//! port, and both hosts refuse a configuration that asks more there: Linux sets `mA_per_port = unit_load` for a hub
//! that is not self-powered and `usb_choose_configuration` skips every configuration whose bMaxPower is over the
//! port's `bus_mA` ("rejected N configuration due to insufficient available bus power"); Windows enumerates the
//! device and does not start it (`DeviceNotEnoughPower`, code 28). A 500 mA board stayed dark there. At 100 mA every
//! host and hub configures it, as with most keyboards. Windows also needs the single configuration to take the board
//! as a composite device (`USB\COMPOSITE`: bDeviceClass 0, several interfaces, one configuration; Microsoft,
//! "Enumeration of USB composite devices").
//!
//! **The board draws more than it declares**: about 440 mA with the LEDs at their cap, 320 mA without (estimates,
//! [`Stages::estimate_ma`], not measured), plus the charger's current for a cell that wants charge. A hub does not
//! limit a port to its budget (the limit is the hub's upstream port and the voltage it loses on the way), so this works
//! while the hub's own supply has the room; when it does not, the supply sags. Hence the low-power profile.
//!
//! **Low-power profile** ([`Session`]): after a trip of the brown-out guard (`pvd`, VDD under about 2.9 V), a
//! brown-out reset (BOR without power-on), or VDD read under [`SAG_MV`] while running ([`Sag`]), the board keeps the
//! LEDs off (their supply too: 76 chips idle at about 1 mA each) for the rest of the plug-in session. Sensors, scan rate,
//! clock and brain stay as they are, so typing is unchanged. The session is kept across the board's own resets in a
//! backup register (`lykboard_board::wireless::keep_session`) and ends with the cable: a board on a cell restarts when the
//! cable goes (and its first boot on the cell clears it), one without a cell loses every supply. Plugged in again, it
//! tries the normal profile.
//!
//! Host-tested here; the clock, the pins, the register and the current are the app's.

use crate::diag::{ResetCause, StopReason};
use crate::power::{ENUMERATE_MS, Plan, Source};
use crate::suspend::POLL_US;

/// After the release, when each stage comes on (the clock at once).
pub const SENSORS_AT_MS: u32 = 20;
pub const BRAIN_AT_MS: u32 = 200;
pub const LEDS_AT_MS: u32 = 600;

/// bMaxPower of the app's one configuration, mA: one unit load, what a bus-powered hub's port is budgeted (USB 2.0
/// 7.2.1), so every host configures the board behind any hub.
pub const DECLARED_MA: u16 = 100;
/// One unit load of USB 2.0 (7.2.1), mA: what a bus-powered hub's port is budgeted and what an unconfigured device may
/// draw.
pub const UNIT_LOAD_MA: u16 = 100;
const _: () = assert!(DECLARED_MA <= UNIT_LOAD_MA);

/// Current estimates, mA, typical, **not measured**. STM32F723: DS11853 tables 24, 29 (core) and 36 (OTG HS and its
/// PHY, 50 mA); sensors and brain: `docs/wireless.md` 3.1.
pub mod estimate {
    /// F723 at HCLK 108 MHz, asleep most of the time, ADCs off.
    pub const MCU_LOW_MA: u16 = 25;
    /// F723 at 216 MHz, scanning.
    pub const MCU_FULL_MA: u16 = 110;
    pub const USB_PHY_MA: u16 = 50;
    /// Radio idle, regulators, the rest.
    pub const REST_MA: u16 = 10;
    /// 76 Hall sensors, and between gated scans.
    pub const SENSORS_MA: u16 = 53;
    pub const SENSORS_GATED_MA: u16 = 2;
    /// The ESP32-S3 (`pcb/README.md` 5.4).
    pub const BRAIN_MA: u16 = 100;
}

/// The configuration the host set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Grant {
    #[default]
    None = 0,
    /// Configuration 1, the only one.
    Configured = 1,
}

impl Grant {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Configured,
            _ => Self::None,
        }
    }

    /// The grant a SETUP packet asks for: `Some` for SET_CONFIGURATION of 0 or 1 only (the stack refuses any other
    /// value, and the grant stays as it was).
    pub const fn from_setup(s: [u8; 8]) -> Option<Self> {
        match (s[0], s[1], s[2]) {
            (0x00, 9, 0) => Some(Self::None),
            (0x00, 9, 1) => Some(Self::Configured),
            _ => None,
        }
    }
}

/// Why this plug-in session runs in the low-power profile (`DiagPower::session`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Low {
    /// The normal profile.
    #[default]
    None = 0,
    /// The brown-out guard tripped (`pvd`: VDD under about 2.9 V) and reset the board.
    BrownOut = 1,
    /// A brown-out reset (BORRSTF without PORRSTF: a BOR level set in the option bytes).
    BorReset = 2,
    /// VDD read under [`SAG_MV`] while running ([`Sag`]).
    Sag = 3,
}

impl Low {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::BrownOut,
            2 => Self::BorReset,
            3 => Self::Sag,
            _ => Self::None,
        }
    }
}

/// The upper half of a session word: a value the backup register holds by chance (zero after the backup domain lost
/// its supply) is not a session.
pub const SESSION_MAGIC: u32 = 0x4C50_0000;

/// The profile of this plug-in session and the brown-outs counted in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Session {
    pub low: Low,
    /// Trips of the brown-out guard (and brown-out resets) in this session, at most 255.
    pub brown_outs: u8,
}

impl Session {
    pub const NORMAL: Self = Self {
        low: Low::None,
        brown_outs: 0,
    };

    /// The word kept in the backup register: 0 for the normal profile.
    pub const fn word(self) -> u32 {
        match self.low {
            Low::None => 0,
            low => SESSION_MAGIC | (self.brown_outs as u32) << 8 | low as u32,
        }
    }

    /// The session a kept word says; [`Self::NORMAL`] for anything that is not one.
    pub const fn from_word(w: u32) -> Self {
        let low = Low::from_u8(w as u8);
        if w & 0xFFFF_0000 != SESSION_MAGIC || matches!(low, Low::None) {
            return Self::NORMAL;
        }
        Self {
            low,
            brown_outs: (w >> 8) as u8,
        }
    }

    /// The session at boot. `usb_boot`: started on USB power. `kept`: the backup register's. `stop` and `cause`:
    /// why the app stopped itself last time and the reset cause (`diag`).
    ///
    /// On the cell: normal (the cable went: the next plug-in starts afresh). On USB: the kept session, made low by a
    /// trip of the brown-out guard or a brown-out reset (each one counted). A power-on alone, a crash, a DFU detach or
    /// the cable restart keep what was kept.
    pub const fn at_boot(usb_boot: bool, kept: Self, stop: StopReason, cause: ResetCause) -> Self {
        if !usb_boot {
            return Self::NORMAL;
        }
        let tripped = stop.0 == StopReason::BROWN_OUT;
        let bor = cause.has(ResetCause::BROWN_OUT) && !cause.has(ResetCause::POWER_ON);
        let mut s = kept;
        if tripped || bor {
            if matches!(s.low, Low::None) {
                s.low = if tripped {
                    Low::BrownOut
                } else {
                    Low::BorReset
                };
            }
            s.brown_outs = s.brown_outs.saturating_add(1);
        }
        s
    }

    /// VDD sagged while running: low from now on (a session already low keeps its first reason).
    #[must_use]
    pub const fn sagged(mut self) -> Self {
        if matches!(self.low, Low::None) {
            self.low = Low::Sag;
        }
        self
    }
}

/// VDD under this (VREFINT against its factory reading) is a supply giving way.
///
/// The 3.3 V regulator is out of regulation (AP2114H-3.3, 3.3 V +-1.5 %: 3.25 V at the least, `pvd::RAIL_MIN_MV`;
/// the first board read 3254 mV at boot, `diag` self-test), and the brown-out guard trips at 2.99 V at the most
/// (`pvd::LEVEL`), so a falling supply passes this first. 150 mV under the lowest good rail, so the reading's error (a
/// few ADC counts, the reference's drift) does not trip it on a good supply.
pub const SAG_MV: u16 = 3100;
/// Readings in a row under [`SAG_MV`] (one every 0.5 s on USB): one reading alone is not a sag.
pub const SAG_READINGS: u8 = 2;
/// Readings outside these are not VDD (no conversion, a reference not read): ignored. Under 2.7 V the guard has
/// tripped long before.
pub const PLAUSIBLE_MIN_MV: u16 = 2700;
pub const PLAUSIBLE_MAX_MV: u16 = 3600;
const _: () = assert!(SAG_MV + 150 <= crate::pvd::RAIL_MIN_MV);
const _: () = assert!(SAG_MV >= crate::pvd::LEVEL.falling_max_mv + 100);

/// The sag detector, fed with each VDD reading.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sag {
    below: u8,
}

impl Sag {
    pub const fn new() -> Self {
        Self { below: 0 }
    }

    /// One VDD reading, mV. True once [`SAG_READINGS`] in a row were under [`SAG_MV`]; a good reading starts the
    /// count again, an implausible one is skipped.
    pub const fn step(&mut self, vdd_mv: u16) -> bool {
        if vdd_mv < PLAUSIBLE_MIN_MV || vdd_mv > PLAUSIBLE_MAX_MV {
            return false;
        }
        if vdd_mv < SAG_MV {
            self.below = self.below.saturating_add(1);
        } else {
            self.below = 0;
        }
        self.below >= SAG_READINGS
    }
}

/// Where the power-up stands (`DiagPower::phase`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Phase {
    /// On USB, not configured yet: low power.
    #[default]
    Waiting = 0,
    /// The stages are coming on.
    Ramping = 1,
    /// All that is allowed is on.
    Up = 2,
    /// Not on USB: the battery's plan alone decides.
    Cell = 3,
}

/// What may be on now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stages {
    pub phase: Phase,
    pub low_clock: bool,
    pub sensors: bool,
    pub brain: bool,
    pub leds: bool,
}

impl Stages {
    /// What a board on USB starts with.
    pub const WAITING: Self = Self {
        phase: Phase::Waiting,
        low_clock: true,
        sensors: false,
        brain: false,
        leds: false,
    };
    const CELL: Self = Self {
        phase: Phase::Cell,
        low_clock: false,
        sensors: true,
        brain: true,
        leds: true,
    };

    /// The power module's plan within these stages. It only takes away: sensors gated and scanned at the suspend's
    /// slow rate, brain and LEDs off.
    pub const fn apply(&self, mut p: Plan) -> Plan {
        if !self.sensors && matches!(p.source, Source::Wired) {
            p.gate_sensors = true;
            p.period_us = POLL_US;
        }
        p.brain &= self.brain;
        p.leds &= self.leds;
        p
    }

    /// The board's estimated draw with these stages, mA: LEDs at their cap, without the cell's charge current.
    pub const fn estimate_ma(&self) -> u16 {
        use estimate::{
            BRAIN_MA, MCU_FULL_MA, MCU_LOW_MA, REST_MA, SENSORS_GATED_MA, SENSORS_MA, USB_PHY_MA,
        };
        let mcu = if self.low_clock {
            MCU_LOW_MA
        } else {
            MCU_FULL_MA
        };
        let sensors = if self.sensors {
            SENSORS_MA
        } else {
            SENSORS_GATED_MA
        };
        let brain = if self.brain { BRAIN_MA } else { 0 };
        let leds = if self.leds {
            steno_leds::power::MAX_TOTAL_MA as u16
        } else {
            0
        };
        mcu + USB_PHY_MA + REST_MA + sensors + brain + leds
    }
}

/// The sequencing. Once released it stays released until the chip restarts (which it does when the cable goes): a
/// bus reset does not put the brain back into reset.
#[derive(Clone, Copy, Debug, Default)]
pub struct Budget {
    since: Option<u32>,
    released: Option<u32>,
    up: bool,
    grant: Grant,
    low: Low,
}

impl Budget {
    pub const fn new() -> Self {
        Self {
            since: None,
            released: None,
            up: false,
            grant: Grant::None,
            low: Low::None,
        }
    }

    /// The last configuration the host set (kept over a bus reset).
    pub const fn grant(&self) -> Grant {
        self.grant
    }

    /// The low-power profile from now on (the session's, [`Session`]): LEDs off at the next step. A profile already
    /// low keeps its reason; [`Low::None`] changes nothing (only a new plug-in, a new chip start, goes back).
    pub const fn set_low(&mut self, low: Low) {
        if matches!(self.low, Low::None) {
            self.low = low;
        }
    }

    pub const fn low(&self) -> Low {
        self.low
    }

    /// `usb`: the board started on USB power. `grant`: the configuration set now. `host`: a host has sent a SETUP
    /// since power-up (a charger never does; after `ENUMERATE_MS` without one, everything comes on).
    pub const fn step(&mut self, now: u32, usb: bool, grant: Grant, host: bool) -> Stages {
        if !usb {
            return Stages::CELL;
        }
        if !matches!(grant, Grant::None) {
            self.grant = grant;
        }
        let since = if let Some(t) = self.since {
            t
        } else {
            self.since = Some(now);
            now
        };
        let released = if let Some(t) = self.released {
            t
        } else {
            let charger = !host && now.wrapping_sub(since) >= ENUMERATE_MS;
            if matches!(self.grant, Grant::None) && !charger {
                return Stages::WAITING;
            }
            self.released = Some(now);
            now
        };
        let t = now.wrapping_sub(released);
        self.up = self.up || t >= LEDS_AT_MS;
        Stages {
            phase: if self.up { Phase::Up } else { Phase::Ramping },
            low_clock: false,
            sensors: self.up || t >= SENSORS_AT_MS,
            brain: self.up || t >= BRAIN_AT_MS,
            leds: self.up && matches!(self.low, Low::None),
        }
    }
}
