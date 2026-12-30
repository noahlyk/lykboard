//! The USB power budget: what comes on when, what the board declares, and the low-power profile (`usbpower`).

use steno_common::diag::{ResetCause, StopReason};
use steno_common::power::{ENUMERATE_MS, FULL_PERIOD_US, Plan, Source, Tier};
use steno_common::pvd;
use steno_common::suspend::POLL_US;
use steno_common::usbpower::{
    BRAIN_AT_MS, Budget, DECLARED_MA, Grant, LEDS_AT_MS, Low, Phase, SAG_MV, SAG_READINGS,
    SENSORS_AT_MS, SESSION_MAGIC, Sag, Session, Stages, UNIT_LOAD_MA,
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

/// Up with everything allowed, from a fresh budget.
const fn up(b: &mut Budget) -> Stages {
    b.step(0, true, Grant::Configured, true);
    b.step(LEDS_AT_MS, true, Grant::Configured, true)
}

/// One unit load (USB 2.0 7.2.1): what Linux gives a bus-powered hub's port (`hub.c`: `mA_per_port = unit_load`)
/// and what `usb_choose_configuration` checks bMaxPower against. The board draws more than it declares, and says so.
#[test]
fn the_board_declares_one_unit_load_and_draws_more() {
    assert_eq!(DECLARED_MA, 100);
    const { assert!(DECLARED_MA <= UNIT_LOAD_MA) }
    let mut b = Budget::new();
    let full = up(&mut b).estimate_ma();
    assert!(full > DECLARED_MA, "{full} mA: more than declared");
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
    let at = |b: &mut Budget, ms| on(b.step(t + ms, true, Grant::Configured, true));
    assert_eq!(at(&mut b, 0), (true, false, false, false));
    assert_eq!(at(&mut b, SENSORS_AT_MS), (true, true, false, false));
    assert_eq!(at(&mut b, BRAIN_AT_MS), (true, true, true, false));
    assert_eq!(at(&mut b, LEDS_AT_MS - 1), (true, true, true, false));
    assert_eq!(at(&mut b, LEDS_AT_MS), (true, true, true, true));
    let s = b.step(t + LEDS_AT_MS, true, Grant::Configured, true);
    assert_eq!(s.phase, Phase::Up);
    assert_eq!(s.apply(wired()), wired(), "then the plan is left alone");
}

#[test]
fn a_bus_reset_keeps_what_is_on_and_the_grant() {
    let mut b = Budget::new();
    up(&mut b);
    let s = b.step(LEDS_AT_MS + 1, true, Grant::None, true);
    assert_eq!(on(s), (true, true, true, true));
    assert_eq!(b.grant(), Grant::Configured);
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
    b.set_low(Low::BrownOut);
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
    b.step(t, true, Grant::Configured, true);
    let s = b.step(t.wrapping_add(LEDS_AT_MS), true, Grant::Configured, true);
    assert_eq!(s.phase, Phase::Up);
    // up stays up when the time since the release wraps to a small number
    assert_eq!(b.step(t, true, Grant::Configured, true).phase, Phase::Up);
}

/// The low-power profile keeps the LEDs off through the ramp and after it; sensors, brain and the full clock come on
/// as in the normal one, so the scan and the typing are the same.
#[test]
fn the_low_power_profile_keeps_only_the_leds_off() {
    let mut b = Budget::new();
    b.set_low(Low::BrownOut);
    b.step(0, true, Grant::Configured, true);
    for t in [SENSORS_AT_MS, BRAIN_AT_MS, LEDS_AT_MS, LEDS_AT_MS * 100] {
        let s = b.step(t, true, Grant::Configured, true);
        assert!(!s.leds, "at {t}");
    }
    let s = b.step(LEDS_AT_MS * 100, true, Grant::Configured, true);
    assert_eq!((s.phase, on(s)), (Phase::Up, (true, true, true, false)));
    let p = s.apply(wired());
    assert_eq!((p.gate_sensors, p.period_us), (false, FULL_PERIOD_US));
    assert!(p.brain && !p.leds);
}

/// A sag while up: the LEDs go at the next step, the reason stays the first one, and nothing brings them back but a
/// new chip start (the next plug-in).
#[test]
fn a_profile_once_low_stays_low() {
    let mut b = Budget::new();
    assert!(up(&mut b).leds);
    b.set_low(Low::Sag);
    assert!(!b.step(LEDS_AT_MS + 1, true, Grant::Configured, true).leds);
    b.set_low(Low::BrownOut);
    b.set_low(Low::None);
    assert_eq!(b.low(), Low::Sag);
    // a bus reset and a new SET_CONFIGURATION change nothing
    b.step(LEDS_AT_MS + 2, true, Grant::None, true);
    assert!(!b.step(LEDS_AT_MS + 3, true, Grant::Configured, true).leds);
}

#[test]
fn estimates() {
    let waiting = Stages::WAITING.estimate_ma();
    assert!(waiting < UNIT_LOAD_MA, "{waiting} mA before configuration");
    let full = up(&mut Budget::new()).estimate_ma();
    let mut b = Budget::new();
    b.set_low(Low::Sag);
    let low = up(&mut b).estimate_ma();
    assert_eq!((waiting, low, full), (87, 323, 443));
}

#[test]
fn set_configuration_packets() {
    let set = |v| [0x00, 9, v, 0, 0, 0, 0, 0];
    assert_eq!(Grant::from_setup(set(1)), Some(Grant::Configured));
    assert_eq!(Grant::from_setup(set(0)), Some(Grant::None));
    // there is no configuration 2 (the stack refuses it): the grant stays
    assert_eq!(Grant::from_setup(set(2)), None);
    assert_eq!(Grant::from_setup([0x80, 8, 0, 0, 0, 0, 1, 0]), None);
    assert_eq!(Grant::from_u8(Grant::Configured as u8), Grant::Configured);
    assert_eq!(Grant::from_u8(2), Grant::None);
}

/// The backup register's word: 0 for normal, the magic, the count and the reason otherwise; a word that is not one
/// (zero after a supply loss, the register's other users, noise) is normal.
#[test]
fn the_session_word_round_trips_and_rejects_strangers() {
    assert_eq!(Session::NORMAL.word(), 0);
    for low in [Low::BrownOut, Low::BorReset, Low::Sag] {
        for brown_outs in [0, 1, 7, 255] {
            let s = Session { low, brown_outs };
            assert_eq!(s.word() & 0xFFFF_0000, SESSION_MAGIC);
            assert_eq!(Session::from_word(s.word()), s);
        }
    }
    for w in [
        0,
        1,
        0xFFFF_FFFF,
        SESSION_MAGIC,
        SESSION_MAGIC | 4,
        0x4C59_4B01,
        0x0000_0301,
    ] {
        assert_eq!(Session::from_word(w), Session::NORMAL, "{w:#x}");
    }
    // a normal session with a count is still written as 0
    let s = Session {
        low: Low::None,
        brown_outs: 3,
    };
    assert_eq!(s.word(), 0);
}

const NONE: StopReason = StopReason(StopReason::NONE);
const TRIP: StopReason = StopReason(StopReason::BROWN_OUT);
const PLUG: ResetCause = ResetCause(ResetCause::POWER_ON | ResetCause::BROWN_OUT | ResetCause::PIN);
const SOFT: ResetCause = ResetCause(ResetCause::SOFTWARE);

/// At boot: a trip of the brown-out guard (its stop reason, a software reset) on USB makes the session low and is
/// counted; a plain plug-in (power-on, which sets BORRSTF too) is normal.
#[test]
fn a_brown_out_on_usb_starts_a_low_session() {
    let n = Session::NORMAL;
    assert_eq!(Session::at_boot(true, n, NONE, PLUG), n, "a plug-in");
    let s = Session::at_boot(true, n, TRIP, SOFT);
    assert_eq!(
        s,
        Session {
            low: Low::BrownOut,
            brown_outs: 1
        }
    );
    // another trip in the same session: counted, the first reason kept
    let s2 = Session::at_boot(true, Session::from_word(s.word()), TRIP, SOFT);
    assert_eq!(
        s2,
        Session {
            low: Low::BrownOut,
            brown_outs: 2
        }
    );
    // a brown-out reset without power-on (a BOR level in the option bytes)
    let bor = ResetCause(ResetCause::BROWN_OUT | ResetCause::PIN);
    assert_eq!(
        Session::at_boot(true, n, NONE, bor),
        Session {
            low: Low::BorReset,
            brown_outs: 1
        }
    );
    let many = Session {
        low: Low::Sag,
        brown_outs: 255,
    };
    assert_eq!(Session::at_boot(true, many, TRIP, SOFT).brown_outs, 255);
}

/// The board's own resets in a session keep it (a DFU detach, a crash, the watchdog, the switch restart); the first
/// boot on the cell ends it, as the cable went.
#[test]
fn the_session_lasts_until_the_cable_goes() {
    let low = Session {
        low: Low::Sag,
        brown_outs: 0,
    };
    for stop in [
        StopReason::DFU_DETACH,
        StopReason::BOOT_KEY,
        StopReason::PANIC,
        StopReason::FAULT,
        StopReason::SWITCH,
        StopReason::NONE,
    ] {
        let cause = ResetCause(ResetCause::SOFTWARE | ResetCause::WATCHDOG);
        assert_eq!(
            Session::at_boot(true, low, StopReason(stop), cause),
            low,
            "{stop}"
        );
    }
    for stop in [StopReason::CABLE, StopReason::BROWN_OUT] {
        assert_eq!(
            Session::at_boot(false, low, StopReason(stop), SOFT),
            Session::NORMAL,
            "on the cell"
        );
    }
}

/// VDD under `SAG_MV` for `SAG_READINGS` readings in a row is a sag; one good reading starts again; readings that
/// cannot be VDD are skipped.
#[test]
fn a_sag_takes_readings_in_a_row() {
    assert_eq!(SAG_READINGS, 2);
    let mut s = Sag::new();
    assert!(!s.step(3300));
    assert!(!s.step(SAG_MV - 1));
    assert!(!s.step(SAG_MV), "at the threshold: good");
    assert!(!s.step(SAG_MV - 1));
    assert!(s.step(3000), "two in a row");
    assert!(s.step(3000), "and stays so while it lasts");
    let mut s = Sag::new();
    assert!(!s.step(3050));
    for junk in [0, 1200, 2699, 3601, 6600, u16::MAX] {
        assert!(!s.step(junk), "{junk}");
    }
    assert!(s.step(3050), "the junk did not break the run");
}

/// The sag threshold sits between the brown-out guard's tripping level and the lowest good 3.3 V rail, with room to
/// both: a falling supply is seen as a sag before the guard trips.
#[test]
fn the_sag_threshold_fits_between_the_guard_and_a_good_rail() {
    const {
        assert!(SAG_MV + 150 <= pvd::RAIL_MIN_MV);
        assert!(SAG_MV >= pvd::LEVEL.falling_max_mv + 100);
    }
}
