//! USB suspend: what the keyboard does while the bus is suspended, and what it tells the host about it.
//!
//! # What is and is not possible
//!
//! The USB 2.0 suspend limit for a device that is not configured for remote-wakeup power is 2.5 mA (500 uA for a
//! low-power device); this board cannot meet it. The 76 Hall sensors draw about 53 mA when powered, the STM32F723
//! about 90 mA running at 216 MHz, and the F723 has no firmware here that sleeps in USB suspend: a suspended bus
//! changes nothing about the CPU (no Stop mode: waking from Stop on the OTG HS resume needs the PHY clock and EXTI
//! line 20 set up, untested and not written). So **no setting here makes the board suspend-compliant**; the policies
//! only decide what the sensors do:
//!
//! - [`Policy::KeepSensors`] (default, as before): sensors stay powered and scanned at the normal rate. A key press
//!   asks the host to wake up (remote wakeup, if the host enabled it) within one scan, about 125 us.
//! - [`Policy::GateSensors`]: the sensor rail (`SENS_OFF`, Q703 in `pcb/kicad/netlist.md`: AO3401A after `+3V3A`;
//!   `docs/wireless.md`) is switched off between polls; every [`POLL_US`] it comes on, one scan runs, and a key
//!   pressed then asks for the wakeup. The sensors average about 53 mA x 0.4 ms / 16 ms = 1.3 mA; the CPU still
//!   runs, so the total stays near 90 mA: it saves the sensors' share only, and a press can take up to
//!   [`POLL_US`] to be seen. Needs the gate transistor (the `wireless` board); on a board without it the pin
//!   drives nothing and the policy is refused (`app`).
//!
//! The host sees the real behaviour through `Diag` (suspend / resume / wakeup counts, the policy): a host or hub
//! that enforces the suspend limit may still cut the port, which `docs/bringup.md` B13 tests.
//!
//! Host-tested here; the pin and the clock are the app's.

use crate::power::Plan;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Policy {
    #[default]
    KeepSensors = 0,
    GateSensors = 1,
}

impl Policy {
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::KeepSensors),
            1 => Some(Self::GateSensors),
            _ => None,
        }
    }
}

/// Scan period while suspended with the sensors gated: 128 normal periods (16 ms), a power of two of them as the
/// front end's filter rate needs (`power::Plan::period_us`).
pub const POLL_US: u32 = 125 * 128;
/// The USB spec lets a device request a remote wakeup only after the bus was idle for 5 ms.
pub const WAKE_AFTER_MS: u32 = 5;
/// Pause before a second wakeup request (the host may take a while to resume the bus).
pub const WAKE_RETRY_MS: u32 = 200;

/// `DiagBus::suspend_flags` bits.
pub mod flags {
    /// The bus is suspended now.
    pub const SUSPENDED: u8 = 1 << 0;
    /// The sensors are off between polls now.
    pub const GATED: u8 = 1 << 1;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Suspend {
    policy: Policy,
    suspended: bool,
    since_ms: u32,
    last_wake_ms: Option<u32>,
    pub suspends: u16,
    pub resumes: u16,
    pub wakeups: u16,
}

impl Suspend {
    pub const fn new(policy: Policy) -> Self {
        Self {
            policy,
            suspended: false,
            since_ms: 0,
            last_wake_ms: None,
            suspends: 0,
            resumes: 0,
            wakeups: 0,
        }
    }

    pub const fn policy(&self) -> Policy {
        self.policy
    }

    /// Takes effect at the next `plan` (a change while suspended is applied at once).
    pub const fn set_policy(&mut self, p: Policy) {
        self.policy = p;
    }

    pub const fn suspended(&self) -> bool {
        self.suspended
    }

    /// The bus state, from the USB task's suspend / resume / reset events (`now` in ms).
    pub const fn bus(&mut self, suspended: bool, now: u32) {
        if suspended && !self.suspended {
            self.suspends = self.suspends.saturating_add(1);
            self.since_ms = now;
            self.last_wake_ms = None;
        } else if !suspended && self.suspended {
            self.resumes = self.resumes.saturating_add(1);
        }
        self.suspended = suspended;
    }

    /// The plan to run: the power module's, with the sensors gated and the scan slowed while the bus is suspended
    /// under [`Policy::GateSensors`]. Unchanged otherwise (and always on the cell: that plan is the battery's own).
    pub const fn plan(&self, mut p: Plan) -> Plan {
        if self.suspended
            && matches!(self.policy, Policy::GateSensors)
            && matches!(p.source, crate::power::Source::Wired)
        {
            p.gate_sensors = true;
            p.period_us = POLL_US;
        }
        p
    }

    /// Whether a key seen now may ask the host to wake up: suspended for at least 5 ms, and not just asked.
    pub const fn may_wake(&self, now: u32) -> bool {
        if !self.suspended || now.wrapping_sub(self.since_ms) < WAKE_AFTER_MS {
            return false;
        }
        match self.last_wake_ms {
            Some(t) => now.wrapping_sub(t) >= WAKE_RETRY_MS,
            None => true,
        }
    }

    /// A wakeup request was sent (counted) at `now`.
    pub const fn woke(&mut self, now: u32) {
        self.wakeups = self.wakeups.saturating_add(1);
        self.last_wake_ms = Some(now);
    }

    /// `flags` for the status; `gated` is whether the rail is off right now.
    pub const fn flags(&self, gated: bool) -> u8 {
        (if self.suspended { flags::SUSPENDED } else { 0 }) | (if gated { flags::GATED } else { 0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power::{Plan, Source, Tier};

    fn wired() -> Plan {
        Plan {
            source: Source::Wired,
            tier: Tier::Full,
            period_us: 125,
            gate_sensors: false,
            radio: false,
            link: false,
            stop: false,
            brain: false,
            leds: false,
            shut_down: false,
            closing: false,
        }
    }

    #[test]
    fn default_keeps_everything_as_it_was() {
        let mut s = Suspend::new(Policy::KeepSensors);
        s.bus(true, 100);
        assert_eq!(s.plan(wired()), wired());
        s.bus(false, 900);
        assert_eq!((s.suspends, s.resumes), (1, 1));
    }

    #[test]
    fn gated_suspend_slows_and_gates_then_resume_restores() {
        let mut s = Suspend::new(Policy::GateSensors);
        assert_eq!(s.plan(wired()), wired());
        s.bus(true, 10);
        let p = s.plan(wired());
        assert!(p.gate_sensors);
        assert_eq!(p.period_us, 16_000);
        assert!((p.period_us / 125).is_power_of_two());
        s.bus(false, 5000);
        assert_eq!(s.plan(wired()), wired());
    }

    #[test]
    fn the_cell_plan_is_left_alone() {
        let mut s = Suspend::new(Policy::GateSensors);
        s.bus(true, 0);
        let mut p = wired();
        p.source = Source::Battery;
        p.period_us = 8000;
        assert_eq!(s.plan(p), p);
    }

    #[test]
    fn wakeups_wait_five_ms_and_are_rate_limited() {
        let mut s = Suspend::new(Policy::GateSensors);
        assert!(!s.may_wake(0), "not suspended");
        s.bus(true, 1000);
        assert!(!s.may_wake(1004));
        assert!(s.may_wake(1005));
        s.woke(1005);
        assert!(!s.may_wake(1100));
        assert!(s.may_wake(1205));
        assert_eq!(s.wakeups, 1);
        // a new suspend starts clean
        s.bus(false, 1300);
        s.bus(true, 2000);
        assert!(!s.may_wake(2001));
        assert!(s.may_wake(2005));
    }

    #[test]
    fn counters_count_edges_only() {
        let mut s = Suspend::new(Policy::KeepSensors);
        s.bus(true, 0);
        s.bus(true, 5);
        s.bus(false, 9);
        s.bus(false, 10);
        assert_eq!((s.suspends, s.resumes), (1, 1));
        assert_eq!(s.flags(true), flags::GATED);
    }

    #[test]
    fn clock_wrap() {
        let mut s = Suspend::new(Policy::KeepSensors);
        s.bus(true, u32::MAX - 2);
        assert!(!s.may_wake(u32::MAX));
        assert!(s.may_wake(3));
    }

    #[test]
    fn policy_numbers() {
        assert_eq!(Policy::from_u8(1), Some(Policy::GateSensors));
        assert_eq!(Policy::from_u8(2), None);
    }
}
