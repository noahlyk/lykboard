//! USB power budget: what may draw current when.
//!
//! A device may draw 100 mA until the host configures it (USB 2.0 7.2.1). Until the host sets a configuration, the
//! core runs at half clock, the sensor rail and the LED supply are off and the brain is held in reset. Then the stages
//! come up one after the other, so that the port sees steps and not one jump.
//!
//! **One configuration, 500 mA, by default.** Windows treats a device as composite (`USB\COMPOSITE`, the generic
//! parent driver, then HID per interface) only if bDeviceClass is 0 (or EF/02/01 with IADs), it has several
//! interfaces **and a single configuration** (Microsoft, "Enumeration of USB composite devices"). With two it loads no
//! driver, never sets a configuration, and the board stays in the waiting stage: dark and typing nothing.
//!
//! **Hub mode** ([`hub_mode`], board flag `store::flag::HUB_MODE`, off by default): on a bus-powered hub 100 mA is all
//! a port gets for good, and Linux rejects a configuration whose bMaxPower is over that (`usb_choose_configuration`),
//! so the board then offers two (`usbctl`): 500 mA first, 100 mA second. The 100 mA configuration keeps the LEDs
//! off. Linux and macOS take the first one they can power; Windows takes none.
//!
//! What this cannot do (`docs/wireless.md`, "Bus-powered hubs"): the charger takes up to 500 mA on its own for a cell that wants
//! charge (its input limit is strapped on the board: EN1 to VBUS, EN2 and CE to ground), and the board needs more
//! than 100 mA to scan and run the brain, so the second configuration declares less than it draws.
//!
//! Host-tested here; the clock, the pins and the current are the app's.

use crate::power::{ENUMERATE_MS, Plan, Source};
use crate::suspend::POLL_US;

/// After the release, when each stage comes on (the clock at once).
pub const SENSORS_AT_MS: u32 = 20;
pub const BRAIN_AT_MS: u32 = 200;
pub const LEDS_AT_MS: u32 = 600;

/// The board flags (`store::flag`) ask for the second, 100 mA configuration: hub mode. Read once at power-up (the
/// descriptors are fixed then), so a change takes effect at the next one.
pub const fn hub_mode(board_flags: u8) -> bool {
    board_flags & crate::store::flag::HUB_MODE != 0
}

/// bMaxPower of the two configurations, mA.
pub const FULL_MA: u16 = 500;
pub const LOW_MA: u16 = 100;
/// bConfigurationValue of the second, 100 mA configuration (the first is 1).
pub const LOW_CONFIGURATION: u8 = 2;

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
    /// 500 mA.
    Full = 1,
    /// 100 mA.
    Low = 2,
}

impl Grant {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Full,
            2 => Self::Low,
            _ => Self::None,
        }
    }

    /// The grant a SETUP packet asks for: `Some` for SET_CONFIGURATION only.
    pub const fn from_setup(s: [u8; 8]) -> Option<Self> {
        match (s[0], s[1]) {
            (0x00, 9) => Some(Self::from_u8(s[2])),
            _ => None,
        }
    }

    pub const fn budget_ma(self) -> u16 {
        match self {
            Self::Full => FULL_MA,
            Self::Low | Self::None => LOW_MA,
        }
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
}

impl Budget {
    pub const fn new() -> Self {
        Self {
            since: None,
            released: None,
            up: false,
            grant: Grant::None,
        }
    }

    /// The last configuration the host set (kept over a bus reset).
    pub const fn grant(&self) -> Grant {
        self.grant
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
            leds: self.up && !matches!(self.grant, Grant::Low),
        }
    }
}
