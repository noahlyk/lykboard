//! The wireless power rules, and the features that must keep working at battery scan rates.

#![allow(clippy::cast_possible_truncation)]

use steno_common::engine::Engine;
use steno_common::hid::key;
use steno_common::keymap::{Action, DEFAULT_KEYMAP, Keyboard};
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::knob::{KnobInput, KnobSettings, Knobs, codes};
use steno_common::mouse::{MouseInput, MouseKeys};
use steno_common::power::*;
use steno_common::profile::ProfileSet;

const fn inputs(now: u32) -> Inputs {
    Inputs {
        now,
        vbus: false,
        configured: false,
        switch_on: true,
        battery_mv: Some(3900),
        activity: false,
    }
}

#[test]
fn the_cable_wins_whatever_the_switch_says() {
    let mut p = Power::new();
    for switch_on in [false, true] {
        for battery_mv in [Some(3000), Some(4200), None] {
            let plan = p.update(&Inputs {
                vbus: true,
                configured: true,
                switch_on,
                battery_mv,
                ..inputs(10_000_000)
            });
            assert_eq!((plan.source, plan.tier), (Source::Wired, Tier::Full));
            assert_eq!(plan.period_us, FULL_PERIOD_US);
            assert!(!plan.gate_sensors && !plan.radio && !plan.stop && plan.brain);
        }
    }
}

/// The board flag: off (the default) the cable wins; on, the switch out shuts the keyboard down on USB too. The switch
/// counts once it has read in for `SWITCH_ARM_MS` without a break (a cell-less sense dips at power-up), then out for
/// `SWITCH_OFF_MS`. On the cell a switch that reads out always shuts down (the hardware should already have cut it).
#[test]
fn the_switch_can_win_over_the_cable() {
    const { assert!(SWITCH_OFF_MS <= 50, "off must feel instant") }
    let host = |now, switch_on| Inputs {
        vbus: true,
        configured: true,
        switch_on,
        ..inputs(now)
    };
    let mut p = Power::new();
    assert!(!p.switch_off_wired() && !Power::default().switch_off_wired());
    // default: switched off on a host, still the wired keyboard
    p.update(&host(0, true));
    for now in [SWITCH_ARM_MS, SWITCH_ARM_MS + 1, 60_000] {
        let plan = p.update(&host(now, false));
        assert_eq!((plan.tier, plan.shut_down), (Tier::Full, false));
    }
    let mut p = Power::new();
    p.set_switch_off_wired(true);
    // not armed yet: in, a dip, in again, then out before a full second in: nothing
    assert!(!p.update(&host(0, true)).shut_down);
    assert!(!p.update(&host(500, false)).shut_down);
    assert!(!p.update(&host(500 + SWITCH_OFF_MS, false)).shut_down);
    assert!(!p.update(&host(600, true)).shut_down);
    assert!(!p.update(&host(600 + SWITCH_ARM_MS - 1, true)).shut_down);
    // armed now; out: not before SWITCH_OFF_MS, then off
    let t = 600 + SWITCH_ARM_MS;
    assert!(!p.update(&host(t, true)).shut_down);
    assert!(!p.update(&host(t + 100, false)).shut_down);
    assert!(
        !p.update(&host(t + 100 + SWITCH_OFF_MS - 1, false))
            .shut_down
    );
    let off = p.update(&host(t + 100 + SWITCH_OFF_MS, false));
    assert!(off.shut_down);
    assert_eq!(off.tier, Tier::Off);
    assert!(!off.radio && !off.link && !off.brain && !off.leds && !off.stop);
    // a dip shorter than SWITCH_OFF_MS while armed does nothing
    let t = t + 1000;
    assert!(!p.update(&host(t, true)).shut_down);
    assert!(!p.update(&host(t + 1, false)).shut_down);
    assert!(!p.update(&host(t + 1 + SWITCH_OFF_MS - 1, false)).shut_down);
    assert!(!p.update(&host(t + 1 + SWITCH_OFF_MS, true)).shut_down);
    // a charger with the flag: off too; without it: charging only, as before
    for flag in [true, false] {
        let mut p = Power::new();
        p.set_switch_off_wired(flag);
        let charger = |now, switch_on| Inputs {
            vbus: true,
            switch_on,
            ..inputs(now)
        };
        p.update(&charger(0, true));
        p.update(&charger(ENUMERATE_MS + SWITCH_ARM_MS, true));
        let at = ENUMERATE_MS + SWITCH_ARM_MS + 10;
        p.update(&charger(at, false));
        let plan = p.update(&charger(at + SWITCH_OFF_MS, false));
        assert_eq!(
            (plan.source, plan.tier, plan.shut_down),
            (Source::Charger, Tier::Off, flag)
        );
    }
    // the cell with the switch out (after it was in): shut down with the flag or without
    for flag in [false, true] {
        let mut p = Power::new();
        p.set_switch_off_wired(flag);
        let cell = |now, switch_on| Inputs {
            switch_on,
            ..inputs(now)
        };
        p.update(&cell(0, true));
        p.update(&cell(SWITCH_ARM_MS, true));
        assert!(!p.update(&cell(SWITCH_ARM_MS + 5, false)).shut_down);
        assert!(
            p.update(&cell(SWITCH_ARM_MS + 5 + SWITCH_OFF_MS, false))
                .shut_down,
            "{flag}"
        );
    }
}

#[test]
fn a_charger_is_told_from_a_host_by_waiting() {
    let mut p = Power::new();
    let at = |now| Inputs {
        vbus: true,
        ..inputs(now)
    };
    assert_eq!(p.update(&at(5000)).source, Source::Wired);
    assert_eq!(p.update(&at(5000 + ENUMERATE_MS - 1)).source, Source::Wired);
    let plan = p.update(&at(5000 + ENUMERATE_MS));
    assert_eq!(plan.source, Source::Charger);
    assert!(plan.radio && !plan.stop);
    // switch out: charging only
    let plan = p.update(&Inputs {
        switch_on: false,
        ..at(9000)
    });
    assert!(!plan.radio);
    // a host appears
    let plan = p.update(&Inputs {
        configured: true,
        ..at(20_000)
    });
    assert_eq!(plan.source, Source::Wired);
    // a bus reset: not configured for a moment, still wired; a charger only after the whole wait again
    assert_eq!(p.update(&at(20_001)).source, Source::Wired);
    assert_eq!(p.update(&at(20_000 + ENUMERATE_MS)).source, Source::Charger);
    // unplugged and plugged again: the wait starts over
    p.update(&inputs(30_000));
    assert_eq!(p.update(&at(40_000)).source, Source::Wired);
}

#[test]
fn tiers_follow_the_last_key() {
    let mut p = Power::new();
    let t0 = 1_000_000;
    let typed = Inputs {
        activity: true,
        ..inputs(t0)
    };
    let tier = |p: &mut Power, now| p.update(&inputs(now)).tier;
    assert_eq!(p.update(&typed).tier, Tier::Active);
    assert_eq!(tier(&mut p, t0 + PAUSE_AFTER_MS - 1), Tier::Active);
    assert_eq!(tier(&mut p, t0 + PAUSE_AFTER_MS), Tier::Pause);
    assert_eq!(tier(&mut p, t0 + IDLE_AFTER_MS), Tier::Idle);
    assert_eq!(tier(&mut p, t0 + DEEP_AFTER_MS), Tier::Deep);
    let deep = p.update(&inputs(t0 + DEEP_AFTER_MS + 10));
    assert!(!deep.link && deep.radio && deep.stop && !deep.brain);
    // weeks later it is still deep, across a timer wrap
    for k in 1..40u32 {
        let now = t0.wrapping_add(k.wrapping_mul(u32::MAX / 7));
        assert_eq!(tier(&mut p, now), Tier::Deep, "{k}");
    }
    let woken = p.update(&Inputs {
        activity: true,
        ..inputs(t0)
    });
    assert_eq!(woken.tier, Tier::Active);
    assert!(woken.link && !woken.stop);
    const { assert!(ACTIVE_PERIOD_US <= 1000, "the knobs need 1 kHz") }
}

#[test]
fn an_empty_cell_stops_and_comes_back_after_charging() {
    let mut p = Power::new();
    let at = |now, mv| Inputs {
        battery_mv: Some(mv),
        activity: true,
        ..inputs(now)
    };
    p.update(&at(0, 3900));
    // a short sag is ignored
    assert_eq!(p.update(&at(100, 3300)).tier, Tier::Active);
    assert_eq!(p.update(&at(200, 3700)).tier, Tier::Active);
    p.update(&at(1000, 3450));
    let plan = p.update(&at(1000 + BATTERY_HOLD_MS, 3450));
    assert_eq!(plan.tier, Tier::Empty);
    assert!(!plan.radio && !plan.brain && !plan.leds);
    // bouncing back without the load is not enough
    assert_eq!(p.update(&at(10_000, 3600)).tier, Tier::Empty);
    // on the cable it works at once
    let plan = p.update(&Inputs {
        vbus: true,
        configured: true,
        ..at(20_000, 3450)
    });
    assert_eq!(plan.tier, Tier::Full);
    assert_eq!(p.update(&at(30_000, 3900)).tier, Tier::Active);
}

#[test]
fn leds_need_voltage() {
    let mut p = Power::new();
    let mut leds = |now, mv| {
        p.update(&Inputs {
            battery_mv: Some(mv),
            activity: true,
            ..inputs(now)
        })
        .leds
    };
    assert!(leds(0, 4000));
    assert!(leds(1, 3720));
    assert!(!leds(2, 3699));
    assert!(!leds(3, 3720));
    assert!(leds(4, 3760));
}

#[test]
fn battery_curve_is_monotonic() {
    assert_eq!((percent(3000), percent(4300)), (0, 100));
    let mut last = 0;
    for mv in 3400..4300 {
        let p = percent(mv);
        assert!(p >= last && p <= 100);
        last = p;
    }
    assert_eq!(percent(3820), 50);
}

#[test]
fn gate_gain_undoes_the_missing_fraction() {
    let mut g = GateGain::<4>::new();
    let settled = [2000u16, 3000, 1000, 2500];
    // 1 % short, each a little differently
    let gated = [1980u16, 2955, 995, 2450];
    let mut raw = gated;
    g.apply(&mut raw);
    assert_eq!(raw, gated, "no correction before a measurement");
    g.observe(&gated, &settled);
    g.apply(&mut raw);
    for (r, s) in raw.iter().zip(settled) {
        assert!(r.abs_diff(s) <= 1, "{r} {s}");
    }
    // a key pressed between the two reads cannot wreck its gain
    g.observe(&gated, &[4000, 3000, 1000, 2500]);
    let mut raw = [1980, 0, 0, 0];
    g.apply(&mut raw);
    assert!(raw[0] < 2100);
}

#[test]
fn mouse_keys_move_as_far_at_a_slower_scan() {
    let input = MouseInput {
        x: 1000,
        wheel: -20,
        ..MouseInput::default()
    };
    let (mut fast, mut slow) = (MouseKeys::new(), MouseKeys::new());
    let sum =
        |it: &mut dyn Iterator<Item = (i32, i32)>| it.fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    let a = sum(&mut (0..8000).map(|_| {
        let r = fast.step(&input);
        (i32::from(r.dx), i32::from(r.wheel))
    }));
    let b = sum(&mut (0..1000).map(|_| {
        let r = slow.step_for(&input, 8);
        (i32::from(r.dx), i32::from(r.wheel))
    }));
    assert_eq!(a, b);
}

/// Presses a volume knob at 1 kHz scans and counts the consumer presses sent.
fn volume_steps(pulse_ms: u32, depth: u16, hold_ms: u32) -> (u32, u32) {
    let mut knobs = Knobs::new();
    knobs.set_pulse_ms(pulse_ms);
    let key = key_index("R1C4").expect("a key");
    let mut engine = Engine::new(ProfileSet::defaults());
    let settings = KnobSettings::DEFAULT;
    let (mut steps, mut last, mut shortest, mut since) = (0, 0u16, u32::MAX, 0);
    for now in 0..hold_ms + 500 {
        let held = now >= 10 && now < 10 + hold_ms;
        let mut depths = [0u16; NUM_KEYS];
        depths[key] = if held { depth } else { 0 };
        engine.process(&depths);
        let mut input = KnobInput::IDLE;
        if held {
            input.hold(codes::VOL_UP, key as u8, engine.scaled()[key]);
            if now == 10 {
                input.0[0].pressed[0] = Some(key as u8);
            }
        }
        let out = knobs.step(&input, &engine, &settings, false, now);
        if out.consumer != last {
            if out.consumer == 0 {
                shortest = shortest.min(now - since);
            } else {
                steps += 1;
                since = now;
            }
            last = out.consumer;
        }
    }
    assert_eq!(last, 0, "left down");
    (steps, shortest)
}

#[test]
fn knobs_work_at_1_khz_and_stretch_to_a_slow_link() {
    // a tap is one step
    assert_eq!(volume_steps(4, 600, 40).0, 1);
    assert_eq!(volume_steps(15, 600, 40), (1, 15));
    // held at the bottom: the default 15 steps a second fit both links
    let usb = volume_steps(4, 1000, 2000);
    let ble = volume_steps(15, 1000, 2000);
    assert!(usb.0 >= 20 && usb.0.abs_diff(ble.0) <= 1, "{usb:?} {ble:?}");
    assert_eq!((usb.1, ble.1), (4, 15));
}

#[test]
fn engine_taps_last_as_long_at_1_khz() {
    // the keymap's tap length is counted in scans: at 1 kHz an eighth as many
    let mut map = DEFAULT_KEYMAP;
    let key_f = key_index("R4C5").expect("a key");
    map.layers[0][key_f] = Action::ModTap(key::F, key::LSHIFT);
    let down_scans = |div: u8| {
        let mut kb = Keyboard::new();
        kb.switch_to(&map);
        kb.set_scan_div(div);
        kb.tick(&map, 1000);
        kb.press_in(&map, key_f);
        kb.tick(&map, 1030);
        kb.release_in(&map, key_f);
        let at_once = usize::from(kb.reports().keyboard.contains(key::F));
        at_once
            + (0..64)
                .filter(|&n| {
                    kb.tick(&map, 1031 + n);
                    kb.reports().keyboard.contains(key::F)
                })
                .count()
    };
    let (full, slow) = (down_scans(1), down_scans(8));
    assert!(slow >= 1 && slow < full && full >= 7, "{full} {slow}");
}

#[test]
fn a_quick_tap_cannot_fall_between_two_scans() {
    // a deliberate quick tap holds its key past actuation about this long
    const QUICK_TAP_US: u32 = 25_000;
    const { assert!(IDLE_PERIOD_US <= QUICK_TAP_US && DEEP_PERIOD_US <= QUICK_TAP_US) }
}

/// The bench flag (radio link while wired) is off by default, changes only `link` of the wired plan, and does
/// nothing off the cable. The wired plan without it is exactly what it was.
#[test]
fn the_bench_radio_flag_defaults_off_and_changes_only_the_link_of_the_wired_plan() {
    let wired = Inputs {
        vbus: true,
        configured: true,
        ..inputs(10_000)
    };
    let mut p = Power::new();
    assert!(!p.bench_radio());
    let plain = p.update(&wired);
    // the whole wired plan, as before the flag existed
    assert_eq!(
        plain,
        Plan {
            source: Source::Wired,
            tier: Tier::Full,
            period_us: FULL_PERIOD_US,
            gate_sensors: false,
            radio: false,
            link: false,
            stop: false,
            brain: true,
            leds: false,
            shut_down: false,
        }
    );
    p.set_bench_radio(true);
    let bench = p.update(&wired);
    assert_eq!(
        bench,
        Plan {
            link: true,
            ..plain
        }
    );
    // keystrokes still go over USB only, the sensors stay on, the scan stays at full rate
    assert!(!bench.radio && !bench.gate_sensors && bench.period_us == FULL_PERIOD_US);
    p.set_bench_radio(false);
    assert_eq!(p.update(&wired), plain);
    // a fresh `Power` (a power-up) has it off whatever the last one had
    assert!(!Power::new().bench_radio());
    assert!(!Power::default().bench_radio());
    // off the cable the flag changes nothing
    let mut a = Power::new();
    let mut b = Power::new();
    b.set_bench_radio(true);
    for t in [20_000, 22_500, 90_000] {
        let i = Inputs {
            activity: t == 20_000,
            ..inputs(t)
        };
        assert_eq!(a.update(&i), b.update(&i));
    }
}
