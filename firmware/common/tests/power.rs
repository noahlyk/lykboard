//! The wireless power rules, and the features that must keep working at battery scan rates.

#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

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
        flash_busy: false,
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

/// The board flag: off (the default) the cable wins; on, the switch out shuts the keyboard down on USB too, out for
/// `SWITCH_OFF_MS` (the cell reading 3.9 V proves a cell). On the cell a switch that reads out always shuts down (the
/// hardware should already have cut it).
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
    for now in [1000, 1001, 60_000] {
        let plan = p.update(&host(now, false));
        assert_eq!((plan.tier, plan.shut_down), (Tier::Full, false));
    }
    let mut p = Power::new();
    p.set_switch_off_wired(true);
    // in, then out: not before SWITCH_OFF_MS, then off
    let t = 600;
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
    // a dip shorter than SWITCH_OFF_MS does nothing
    let mut p = Power::new();
    p.set_switch_off_wired(true);
    p.update(&host(0, true));
    let t = 1000;
    assert!(!p.update(&host(t, true)).shut_down);
    assert!(!p.update(&host(t + 1, false)).shut_down);
    assert!(!p.update(&host(t + 1 + SWITCH_OFF_MS - 1, false)).shut_down);
    assert!(!p.update(&host(t + 1 + SWITCH_OFF_MS, true)).shut_down);
    assert!(p.switch_in());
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
        p.update(&charger(ENUMERATE_MS + 1000, true));
        let at = ENUMERATE_MS + 1000 + 10;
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
        p.update(&cell(1000, true));
        assert!(!p.update(&cell(1005, false)).shut_down);
        assert!(
            p.update(&cell(1005 + SWITCH_OFF_MS, false)).shut_down,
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
    // switch out (for SWITCH_OFF_MS, the cell reading high): charging only
    let out = |now| Inputs {
        switch_on: false,
        ..at(now)
    };
    assert!(p.update(&out(9000)).radio);
    let plan = p.update(&out(9000 + SWITCH_OFF_MS));
    assert!(!plan.radio && !p.switch_in());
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
            closing: false,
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

// ---------------------------------------------------------------------------------------------------------------
// Is a cell fitted? (the charge light while switched off on USB)

fn watch(readings: &[u16]) -> CellWatch {
    let mut w = CellWatch::new();
    for &mv in readings {
        w.push(mv);
    }
    w
}

/// The BQ24075's battery detection with nothing on BAT (SLUS810N Figure 10-4): about 0 V and 4.2 V in turns, each
/// about 250 ms (the 50 ms RC of the sense divider left out: it only adds readings in between).
const fn no_cell_mv(t_ms: u32) -> u16 {
    if (t_ms / 250).is_multiple_of(2) {
        4200
    } else {
        150
    }
}

#[test]
fn a_steady_cell_is_present_charging_or_full() {
    for base in [3000u16, 3400, 3700, 3900, 4100, 4200] {
        // charging: creeping up a few mV a reading, with ADC noise of +-15 mV
        let r: Vec<u16> = (0..CELL_WINDOW as u16)
            .map(|k| base + k * 3 + [0, 15, 7, 0, 12][k as usize % 5] - 7)
            .collect();
        assert_eq!(watch(&r).verdict(), Cell::Present, "cell at {base} mV");
    }
    // full and resting: flat
    assert_eq!(watch(&[4180; CELL_WINDOW]).verdict(), Cell::Present);
}

#[test]
fn charging_starting_or_stopping_does_not_hide_a_cell() {
    // the cell's internal resistance: a step of a couple of hundred mV when the charge current comes or goes
    let mut r = vec![3800u16; 8];
    r.extend([4050u16; 8]);
    assert_ne!(watch(&r).verdict(), Cell::Absent);
    let mut r = vec![4200u16; 8];
    r.extend([3950u16; 8]);
    assert_ne!(watch(&r).verdict(), Cell::Absent);
}

#[test]
fn the_detection_cycle_of_a_missing_cell_is_absent() {
    // the start-up burst alone settles it, whatever the phase of the cycle
    for phase in (0..500).step_by(10) {
        let mut w = CellWatch::new();
        let mut t = phase;
        while !w.ready() {
            w.push(no_cell_mv(t));
            t += w.wake_ms();
        }
        assert_eq!(w.verdict(), Cell::Absent, "phase {phase} ms");
        // and the readings a second or so apart keep it absent
        for _ in 0..200 {
            w.push(no_cell_mv(t));
            t += w.wake_ms();
            assert_eq!(w.verdict(), Cell::Absent, "phase {phase} ms, t {t} ms");
        }
    }
}

#[test]
fn a_swing_that_stops_short_of_zero_is_absent_too() {
    // if the sink stops at VLOWV (3.0 V) rather than at 0 V, the swing is still over 1 V
    let r: Vec<u16> = (0..12)
        .map(|k| if k % 2 == 0 { 4200 } else { 2900 })
        .collect();
    assert_eq!(watch(&r).verdict(), Cell::Absent);
}

#[test]
fn nothing_on_bat_is_absent() {
    assert_eq!(watch(&[40, 0, 120, 60, 30, 10]).verdict(), Cell::Absent);
    // one stray high reading does not change it
    assert_eq!(watch(&[40, 0, 4100, 60, 30, 10]).verdict(), Cell::Absent);
}

#[test]
fn one_stray_reading_decides_nothing() {
    let mut r = [3900u16; CELL_WINDOW];
    r[5] = 0;
    assert_eq!(watch(&r).verdict(), Cell::Present);
    r[5] = 4095 * 2;
    assert_eq!(watch(&r).verdict(), Cell::Present);
    let mut r = [3900u16; CELL_WINDOW];
    r[3] = 100;
    r[9] = 8000;
    assert_eq!(watch(&r).verdict(), Cell::Present);
}

#[test]
fn too_few_or_unclear_readings_are_unknown() {
    assert_eq!(CellWatch::new().verdict(), Cell::Unknown);
    assert!(CellWatch::new().is_empty());
    assert_eq!(watch(&[0, 4200, 0]).verdict(), Cell::Unknown);
    // a spread between "a cell moving" and "the detection cycle"
    assert_eq!(
        watch(&[3600, 4100, 3600, 4100, 3600, 4100]).verdict(),
        Cell::Unknown
    );
    // steady but too low for a cell the charger would take (1.5 V): not called absent either
    assert_eq!(watch(&[1500; 8]).verdict(), Cell::Unknown);
}

#[test]
fn old_readings_leave_the_window() {
    // a missing cell's cycle, then a cell (refitted while off): present once the cycle is out of the window
    let mut w = watch(&[4200, 100, 4200, 100, 4200, 100]);
    assert_eq!(w.verdict(), Cell::Absent);
    for _ in 0..CELL_WINDOW - 4 {
        w.push(3900);
    }
    assert_eq!(
        w.verdict(),
        Cell::Absent,
        "still two lows and two highs in the window"
    );
    w.push(3900);
    w.push(3900);
    assert_eq!(w.len(), CELL_WINDOW);
    assert_eq!(w.verdict(), Cell::Present);
}

#[test]
fn the_reading_times_burst_then_wander() {
    let mut w = CellWatch::new();
    for k in 0..CELL_BURST {
        assert!(!w.ready());
        assert_eq!(w.wake_ms(), CELL_BURST_MS, "burst reading {k}");
        w.push(3900);
    }
    assert!(w.ready());
    // the burst covers more than one 500 ms detection cycle
    const { assert!((CELL_BURST as u32 - 1) * CELL_BURST_MS > 500) }
    let waits: Vec<u32> = (0..1000).map(|_| w.wake_ms()).collect();
    assert!(
        waits
            .iter()
            .all(|&ms| (CELL_WAKE_MIN_MS..=CELL_WAKE_MAX_MS).contains(&ms))
    );
    // spread over the range, not stuck
    let (min, max) = (waits.iter().min().unwrap(), waits.iter().max().unwrap());
    assert!(*min < CELL_WAKE_MIN_MS + 30 && *max > CELL_WAKE_MAX_MS - 30);
    // the watchdog (4 s) is fed at every wake
    const { assert!(CELL_WAKE_MAX_MS < 2000) }
}

#[test]
fn failed_readings_still_end_the_burst() {
    let mut w = CellWatch::new();
    for _ in 0..CELL_BURST {
        w.missed();
    }
    assert!(w.ready() && w.is_empty());
    assert_eq!(w.verdict(), Cell::Unknown, "the light shows as before");
    assert!(w.wake_ms() >= CELL_WAKE_MIN_MS);
}

#[test]
fn the_charge_light() {
    use ChargeLight::{Charged, Charging, Dark};
    for cell in [Cell::Unknown, Cell::Present, Cell::Absent] {
        assert_eq!(charge_light(false, true, cell), Dark);
        assert_eq!(charge_light(false, false, cell), Dark);
    }
    // as before unless the cell is clearly missing
    for cell in [Cell::Unknown, Cell::Present] {
        assert_eq!(charge_light(true, true, cell), Charging);
        assert_eq!(charge_light(true, false, cell), Charged);
    }
    assert_eq!(charge_light(true, false, Cell::Absent), Dark);
    assert_eq!(charge_light(true, true, Cell::Absent), Dark);
}

// ---------------------------------------------------------------------------------------------------------------
// The power switch with and without a cell

/// The charger's BAT pin with no cell (SLUS810N Figure 10-4): 4.2 V for `high` ms, then about 0 V for `low` ms, over
/// and over, with instant edges (the worst case for the sense divider's lag).
const fn detect_mv(t: u32, high: u32, low: u32) -> u16 {
    if t % (high + low) < high { 4200 } else { 20 }
}

/// The switch sense reads in above this (the F723's VIH, about 0.45 VDD + 0.3 V).
const VIH_MV: u16 = 1800;

/// A bench: the BAT pin, the switch, the 1 M / 1 M + 100 nF divider (time constant `tau_ms`) and a reading of it every
/// `every_ms`, fed with the sense every millisecond to a `Switch`.
struct Bench {
    switch: Switch,
    /// The divider's output, times two (as the firmware reports it).
    sense_mv: f64,
    tau_ms: f64,
    every_ms: u32,
    on_cell: bool,
}

impl Bench {
    fn new(switch: Switch, start_mv: u16, tau_ms: f64, every_ms: u32, on_cell: bool) -> Self {
        Self {
            switch,
            sense_mv: f64::from(start_mv),
            tau_ms,
            every_ms,
            on_cell,
        }
    }

    /// One millisecond: `bat_mv` on the BAT pin, the switch in or out.
    fn step(&mut self, t: u32, bat_mv: u16, switch_in: bool) {
        self.sense_mv += (f64::from(bat_mv) - self.sense_mv) / self.tau_ms;
        let on = switch_in && bat_mv >= VIH_MV;
        let reading = t
            .is_multiple_of(self.every_ms)
            .then_some(self.sense_mv as u16);
        self.switch.update(t, on, reading, self.on_cell);
    }
}

/// The time constants: nominal, and the 10 % capacitor and 1 % resistors either way.
const TAUS: [f64; 3] = [45.0, 50.0, 56.0];
/// How often the firmware reads the cell while the switch reads out: the `PoC` every 20 ms, the app every 10 ms (2
/// scans at the most, 50 ms in the Idle tier), the power-up checks every 10 ms; and every millisecond.
const READ_EVERY: [u32; 4] = [10, 20, 50, 1];

#[test]
fn with_a_cell_off_is_instant() {
    const { assert!(SWITCH_OFF_MS <= 50, "off must feel instant") }
    for every in READ_EVERY {
        for (usb, mv) in [
            (true, 3900),
            (true, 4200),
            (true, 3050),
            (false, 3900),
            (false, 3400),
        ] {
            let mut b = Bench::new(Switch::new(), mv, 50.0, every, !usb);
            let out_at = 5000;
            let mut off = None;
            for t in 0..out_at + 1000 {
                b.step(t, mv, t < out_at);
                if t < out_at {
                    assert!(b.switch.is_in() && !b.switch.off(), "{t}");
                }
                if b.switch.off() && off.is_none() {
                    off = Some(t - out_at);
                }
            }
            let off = off.expect("off");
            // off the cable a cell is certain: exactly SWITCH_OFF_MS; on it, at the first reading after that
            let latest = if usb {
                SWITCH_OFF_MS + every
            } else {
                SWITCH_OFF_MS
            };
            assert!(
                (SWITCH_OFF_MS..=latest).contains(&off),
                "usb {usb} {mv} mV every {every}: {off} ms"
            );
        }
    }
}

#[test]
fn with_no_cell_the_detection_dips_never_switch_off() {
    for (high, low) in [(250, 250), (250, 500), (500, 250), (250, 600), (100, 600)] {
        for tau in TAUS {
            for every in READ_EVERY {
                let mut b = Bench::new(Switch::new(), 0, tau, every, false);
                for t in 0..60_000 {
                    b.step(t, detect_mv(t, high, low), true);
                    assert!(
                        b.switch.is_in(),
                        "{high}/{low} tau {tau} every {every}: out at {t}"
                    );
                }
            }
        }
    }
}

/// The first board held `PWR_ON` high for a minute with no cell, then (another day) ran the detection cycle: steady
/// for long, then dips, must not look like the switch going out either.
#[test]
fn with_no_cell_dips_after_a_long_steady_spell_never_switch_off() {
    for tau in TAUS {
        for every in READ_EVERY {
            let mut b = Bench::new(Switch::new(), 4200, tau, every, false);
            for t in 0..120_000 {
                let mv = if t < 60_000 {
                    4200
                } else {
                    detect_mv(t - 60_000, 250, 600)
                };
                b.step(t, mv, true);
                assert!(b.switch.is_in(), "tau {tau} every {every}: out at {t}");
            }
        }
    }
}

#[test]
fn with_no_cell_the_switch_out_is_off_within_the_longer_delay() {
    for (high, low) in [(250, 250), (250, 500), (250, 600)] {
        for tau in TAUS {
            for every in READ_EVERY {
                // out at every phase of the cycle
                for phase in (0..high + low).step_by(37) {
                    let mut b = Bench::new(Switch::new(), 0, tau, every, false);
                    let out_at = 3000 + phase;
                    let mut off = None;
                    for t in 0..out_at + 2000 {
                        b.step(t, detect_mv(t, high, low), t < out_at);
                        if t < out_at {
                            assert!(!b.switch.off(), "{t}");
                        } else if b.switch.off() && off.is_none() {
                            off = Some(t - out_at);
                        }
                    }
                    let off = off.expect("off");
                    assert!(
                        (SWITCH_OFF_MS..=SWITCH_OFF_NOCELL_MS).contains(&off),
                        "{high}/{low} tau {tau} every {every} phase {phase}: {off} ms"
                    );
                }
            }
        }
    }
}

#[test]
fn without_cell_readings_off_takes_the_longer_delay() {
    let mut s = Switch::new();
    s.update(0, true, None, false);
    s.update(1000, true, None, false);
    let t = 1010;
    s.update(t, false, None, false);
    s.update(t + SWITCH_OFF_NOCELL_MS - 1, false, None, false);
    assert!(s.is_in());
    s.update(t + SWITCH_OFF_NOCELL_MS, false, None, false);
    assert!(s.off());
    // a flat cell (under SWITCH_CELL_MV) proves nothing: the longer delay too
    let mut s = Switch::new();
    s.update(0, false, Some(2900), false);
    s.update(SWITCH_OFF_MS, false, Some(2900), false);
    s.update(SWITCH_OFF_NOCELL_MS - 1, false, Some(2900), false);
    assert!(!s.off());
    s.update(SWITCH_OFF_NOCELL_MS, false, Some(2900), false);
    assert!(s.off());
}

/// A high reading early in a low may still be the divider holding the last no-cell high: it proves nothing.
#[test]
fn an_early_high_reading_proves_no_cell() {
    let mut s = Switch::new();
    s.update(0, false, None, false);
    s.update(SWITCH_CELL_LAG_MS - 1, false, Some(4200), false);
    s.update(SWITCH_OFF_MS + 100, false, None, false);
    assert!(!s.off());
    // a high reading taken after the lag does
    s.update(SWITCH_OFF_MS + 101, false, Some(4200), false);
    assert!(s.off());
}

/// Regression: the judge used to need 1 s in after power-up ("armed") before an out counted, so an out that came
/// sooner (the last press of a quick run, made while the keyboard was booting) left it on with the switch out.
#[test]
fn an_out_soon_after_power_up_switches_off() {
    for in_for in [0, 1, SWITCH_ON_MS, 200, 999] {
        let mut s = Switch::new();
        s.update(0, true, None, true);
        s.update(in_for, false, None, true);
        s.update(in_for + SWITCH_OFF_MS - 1, false, None, true);
        assert!(s.is_in() && !s.off(), "{in_for}");
        s.update(in_for + SWITCH_OFF_MS, false, None, true);
        assert!(!s.is_in() && s.off(), "{in_for}");
        // in again after SWITCH_ON_MS
        let t = in_for + 100;
        s.update(t, true, None, true);
        s.update(t + SWITCH_ON_MS - 1, true, None, true);
        assert!(s.off());
        s.update(t + SWITCH_ON_MS, true, None, true);
        assert!(s.is_in() && !s.off());
    }
    // the same through `Power`, on USB with the switch set to win
    let mut p = Power::new();
    p.set_switch_off_wired(true);
    let host = |now, switch_on| Inputs {
        vbus: true,
        configured: true,
        switch_on,
        ..inputs(now)
    };
    assert!(!p.update(&host(0, true)).shut_down);
    assert!(!p.update(&host(100, false)).shut_down);
    assert!(p.update(&host(100 + SWITCH_OFF_MS, false)).shut_down);
}

#[test]
fn powered_up_with_the_switch_out_goes_straight_to_off() {
    for every in READ_EVERY {
        // a cell: as fast as running
        for usb in [true, false] {
            let mut b = Bench::new(Switch::new(), 3900, 50.0, every, !usb);
            let off = (0..2000).find(|&t| {
                b.step(t, 3900, false);
                b.switch.off()
            });
            let latest = if usb {
                SWITCH_OFF_MS + every
            } else {
                SWITCH_OFF_MS
            };
            assert!(
                off.is_some_and(|t| (SWITCH_OFF_MS..=latest).contains(&t)),
                "{off:?}"
            );
        }
        // no cell: the BAT pin cycling, the divider starting empty
        for tau in TAUS {
            for phase in [0, 100, 250, 400] {
                let mut b = Bench::new(Switch::new(), 0, tau, every, false);
                let off = (0..2000).find(|&t| {
                    b.step(t, detect_mv(t + phase, 250, 600), false);
                    b.switch.off()
                });
                assert!(off.is_some_and(|t| t <= SWITCH_OFF_NOCELL_MS), "{off:?}");
            }
        }
    }
}

/// The power-up checks return "not off" at the first reading in; until then (a no-cell low at power-up, up to
/// 600 ms) the judge must not say off.
#[test]
fn powered_up_with_the_switch_in_and_no_cell_stays_on() {
    for tau in TAUS {
        for every in READ_EVERY {
            for phase in [0, 250, 300, 500, 800] {
                for start_mv in [0, 4200] {
                    let mut b = Bench::new(Switch::new(), start_mv, tau, every, false);
                    for t in 0..5000 {
                        let mv = detect_mv(t + phase, 250, 600);
                        b.step(t, mv, true);
                        assert!(
                            !b.switch.off(),
                            "tau {tau} every {every} phase {phase} start {start_mv}: {t}"
                        );
                        if mv >= VIH_MV {
                            break;
                        }
                    }
                }
            }
        }
    }
}

/// Off, a reading in for `SWITCH_ON_MS` is in again (the off loop restarts on the same rule): the no-cell highs are
/// long enough, the switch out (a solid 0 V) never is.
#[test]
fn back_in_after_switch_on_ms() {
    let mut s = Switch::new();
    s.update(0, false, Some(3900), false);
    s.update(SWITCH_OFF_MS, false, Some(3900), false);
    assert!(s.off());
    s.update(100, true, None, false);
    s.update(100 + SWITCH_ON_MS - 1, true, None, false);
    assert!(s.off());
    s.update(100 + SWITCH_ON_MS, true, None, false);
    assert!(s.is_in() && !s.off());
    // no cell, switched back in: in within the first high
    let mut b = Bench::new(Switch::new(), 0, 50.0, 10, false);
    for t in 0..800 {
        b.step(t, detect_mv(t, 250, 250), false);
    }
    assert!(b.switch.off());
    let back = (800..3000).find(|&t| {
        b.step(t, detect_mv(t, 250, 250), true);
        b.switch.is_in()
    });
    assert!(
        back.is_some_and(|t| t < 800 + 250 + 250 + SWITCH_ON_MS),
        "{back:?}"
    );
    // the switch out stays out for good, whatever the charger does
    let mut b = Bench::new(Switch::new(), 0, 50.0, 10, false);
    for t in 0..60_000 {
        b.step(t, detect_mv(t, 250, 250), false);
        if t > SWITCH_OFF_NOCELL_MS {
            assert!(b.switch.off(), "{t}");
        }
    }
}

/// On a charger with no cell the radio stays up through the detection dips (the tier follows the judged switch).
#[test]
fn no_cell_on_a_charger_keeps_the_radio_through_the_dips() {
    let mut p = Power::new();
    let mut sense = 0.0f64;
    for t in 0..60_000u32 {
        let bat = detect_mv(t, 250, 500);
        sense += (f64::from(bat) - sense) / 50.0;
        let plan = p.update(&Inputs {
            now: t,
            vbus: true,
            configured: false,
            switch_on: bat >= VIH_MV,
            battery_mv: t.is_multiple_of(20).then_some(sense as u16),
            activity: false,
            flash_busy: false,
        });
        if t >= ENUMERATE_MS {
            assert_eq!(plan.source, Source::Charger);
            assert!(
                plan.radio && !plan.shut_down && plan.tier != Tier::Off,
                "{t}"
            );
        }
    }
}
