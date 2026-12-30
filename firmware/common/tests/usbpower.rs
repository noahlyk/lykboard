//! The USB power budget: what comes on when (`usbpower`).

use steno_common::power::{ENUMERATE_MS, FULL_PERIOD_US, Plan, Source, Tier};
use steno_common::store::{Board, flag};
use steno_common::suspend::POLL_US;
use steno_common::usbpower::{
    BRAIN_AT_MS, Budget, Grant, LEDS_AT_MS, LOW_MA, Phase, SENSORS_AT_MS, Stages, hub_mode,
};

const fn wired() -> Plan {
    Plan {
        source: Source::Wired,
        tier: Tier::Full,
        period_us: FULL_PERIOD_US,
        gate_sensors: false,
        radio: false,
        link: false,
        stop: false,
        brain: true,
        leds: true,
        shut_down: false,
        closing: false,
    }
}

const fn on(s: Stages) -> (bool, bool, bool, bool) {
    (!s.low_clock, s.sensors, s.brain, s.leds)
}

/// Hub mode (the second configuration) is the board flag alone: off in a store that never set it, off with the other
/// flags, on with its own.
#[test]
fn hub_mode_is_off_unless_its_flag_is_set() {
    assert!(!hub_mode(Board::default().flags));
    assert!(!hub_mode(0));
    assert!(!hub_mode(flag::SWITCH_OFF_WIRED));
    assert!(hub_mode(flag::HUB_MODE));
    assert!(hub_mode(flag::HUB_MODE | flag::SWITCH_OFF_WIRED));
    assert_eq!(
        flag::HUB_MODE & flag::SWITCH_OFF_WIRED,
        0,
        "bits of their own"
    );
}

#[test]
fn unconfigured_stays_low_however_long_while_a_host_talks() {
    let mut b = Budget::new();
    for now in [0, 100, ENUMERATE_MS, ENUMERATE_MS * 100] {
        let s = b.step(now, true, Grant::None, true);
        assert_eq!(s, Stages::WAITING, "at {now}");
    }
    let p = Stages::WAITING.apply(wired());
    assert!(p.gate_sensors && !p.brain && !p.leds);
    assert_eq!(p.period_us, POLL_US);
}

#[test]
fn configured_comes_up_one_stage_at_a_time() {
    let mut b = Budget::new();
    b.step(0, true, Grant::None, true);
    let t = 500;
    let at = |b: &mut Budget, ms| on(b.step(t + ms, true, Grant::Full, true));
    assert_eq!(at(&mut b, 0), (true, false, false, false));
    assert_eq!(at(&mut b, SENSORS_AT_MS), (true, true, false, false));
    assert_eq!(at(&mut b, BRAIN_AT_MS), (true, true, true, false));
    assert_eq!(at(&mut b, LEDS_AT_MS - 1), (true, true, true, false));
    assert_eq!(at(&mut b, LEDS_AT_MS), (true, true, true, true));
    let s = b.step(t + LEDS_AT_MS, true, Grant::Full, true);
    assert_eq!(s.phase, Phase::Up);
    assert_eq!(s.apply(wired()), wired(), "then the plan is left alone");
}

#[test]
fn the_hundred_milliamp_configuration_keeps_the_leds_off() {
    let mut b = Budget::new();
    b.step(0, true, Grant::Low, true);
    let s = b.step(10_000, true, Grant::Low, true);
    assert_eq!(on(s), (true, true, true, false));
    let p = s.apply(wired());
    assert_eq!((p.gate_sensors, p.period_us), (false, FULL_PERIOD_US));
    assert!(p.brain && !p.leds);
    assert_eq!(b.grant().budget_ma(), LOW_MA);
}

#[test]
fn a_bus_reset_keeps_what_is_on_and_the_grant() {
    let mut b = Budget::new();
    b.step(0, true, Grant::Low, true);
    b.step(LEDS_AT_MS, true, Grant::Low, true);
    let s = b.step(LEDS_AT_MS + 1, true, Grant::None, true);
    assert_eq!(on(s), (true, true, true, false));
    assert_eq!(b.grant(), Grant::Low);
    // another host, or the same after a reboot, may grant more
    let s = b.step(LEDS_AT_MS + 2, true, Grant::Full, true);
    assert!(s.leds);
}

#[test]
fn a_charger_brings_everything_up_after_the_wait() {
    let mut b = Budget::new();
    assert_eq!(b.step(50, true, Grant::None, false), Stages::WAITING);
    assert_eq!(
        b.step(50 + ENUMERATE_MS - 1, true, Grant::None, false),
        Stages::WAITING
    );
    let t = 50 + ENUMERATE_MS;
    assert_eq!(b.step(t, true, Grant::None, false).phase, Phase::Ramping);
    assert_eq!(
        on(b.step(t + LEDS_AT_MS, true, Grant::None, false)),
        (true, true, true, true)
    );
}

#[test]
fn on_the_cell_nothing_is_taken_away() {
    let mut b = Budget::new();
    let s = b.step(0, false, Grant::None, false);
    assert_eq!(s.phase, Phase::Cell);
    let mut p = wired();
    p.source = Source::Battery;
    p.gate_sensors = true;
    p.period_us = 8000;
    assert_eq!(s.apply(p), p);
}

#[test]
fn the_clock_may_wrap() {
    let mut b = Budget::new();
    let t = u32::MAX - 5;
    b.step(t, true, Grant::Full, true);
    let s = b.step(t.wrapping_add(LEDS_AT_MS), true, Grant::Full, true);
    assert_eq!(s.phase, Phase::Up);
    // up stays up when the time since the release wraps to a small number
    assert_eq!(b.step(t, true, Grant::Full, true).phase, Phase::Up);
}

#[test]
fn estimates() {
    let waiting = Stages::WAITING.estimate_ma();
    assert!(waiting < LOW_MA, "{waiting} mA before configuration");
    let mut b = Budget::new();
    b.step(0, true, Grant::Full, true);
    let full = b.step(LEDS_AT_MS, true, Grant::Full, true).estimate_ma();
    let low = b.step(LEDS_AT_MS, true, Grant::Low, true).estimate_ma();
    assert_eq!((waiting, low, full), (87, 323, 443));
}

#[test]
fn set_configuration_packets() {
    let set = |v| [0x00, 9, v, 0, 0, 0, 0, 0];
    assert_eq!(Grant::from_setup(set(1)), Some(Grant::Full));
    assert_eq!(Grant::from_setup(set(2)), Some(Grant::Low));
    assert_eq!(Grant::from_setup(set(0)), Some(Grant::None));
    assert_eq!(Grant::from_setup([0x80, 8, 0, 0, 0, 0, 1, 0]), None);
}
