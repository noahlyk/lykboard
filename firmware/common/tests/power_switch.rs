//! The power switch (the latching button SW700) over the keyboard's whole life, a millisecond at a time: the
//! power-up check, the running judge with its wait for flash work, the off loop and the restart after it. Against
//! single presses, contact bounce, spam at 20 to 100 presses a second, presses during the boot and during a shutdown's
//! wait, on the cell, on USB with and without a cell, with flash work in flight at random. Whatever the presses, the
//! keyboard must end in the state the last one asked for, and stay there.
//!
//! The model follows the code:
//! - power-up check: app `wireless::off_at_boot` (`BootCheck`, a reading every 5 ms, a cell reading every 10 ms);
//! - running: `Rig::update` (`Power::update` every millisecond, a cell reading every 10 ms);
//! - off loop: `board::wireless::power_off` (woken by every switch edge: `stop_unless` cannot sleep through one;
//!   while the switch reads in, `Switch::out` fed every millisecond; in for `SWITCH_ON_MS`: a reset);
//! - hardware: on the cell the switch is the supply (out cuts it at once); on USB the board always has power, the
//!   sense is VBAT through the switch, and with no cell VBAT is the charger's detection cycle.

#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use steno_common::power::*;

/// The charger's BAT pin with no cell: 4.2 V for `high` ms, about 0 V for `low` ms (SLUS810N Figure 10-4).
const fn detect_mv(t: u32, high: u32, low: u32) -> u16 {
    if t % (high + low) < high { 4200 } else { 20 }
}

/// The sense reads in above this (the F723's VIH).
const VIH_MV: u16 = 1800;
/// The sense divider's time constant (1 M / 1 M with 100 nF).
const TAU_MS: f64 = 50.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Supply {
    /// No USB: the switch is the supply.
    Cell,
    /// A USB host, the switch set to win (`switch-off-usb on`), a cell fitted.
    UsbCell,
    /// The same with no cell fitted (the first board): BAT runs the charger's detection cycle.
    UsbNoCell { high: u32, low: u32 },
    /// A USB host with the default rule: the cable wins, the switch never turns the keyboard off.
    UsbDefault,
}

#[derive(Clone, Copy, Debug)]
enum Phase {
    Unpowered,
    /// From a reset to the power-up check.
    Booting {
        at: u32,
    },
    Check(BootCheck),
    /// From the check to the scan loop's first `Power::update` (rest levels, USB, tasks).
    Starting {
        at: u32,
    },
    Running(Power),
    /// The off loop; `Some` while the switch reads in (the hold before the reset).
    Off(Option<Switch>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Unpowered,
    Booting,
    Running,
    Off,
}

struct Board {
    supply: Supply,
    boot_ms: u32,
    start_ms: u32,
    phase: Phase,
    sense_mv: f64,
    /// The running judge has waited for flash work since (the first plan with `closing`).
    closing_since: Option<u32>,
    shutdowns: u32,
    restarts: u32,
}

impl Board {
    fn new(supply: Supply, boot_ms: u32, start_ms: u32, switch_in: bool) -> Self {
        let phase = if supply == Supply::Cell && !switch_in {
            Phase::Unpowered
        } else {
            Phase::Booting { at: 0 }
        };
        Self {
            supply,
            boot_ms,
            start_ms,
            phase,
            sense_mv: 3900.0,
            closing_since: None,
            shutdowns: 0,
            restarts: 0,
        }
    }

    const fn usb(&self) -> bool {
        !matches!(self.supply, Supply::Cell)
    }

    const fn bat_mv(&self, t: u32) -> u16 {
        match self.supply {
            Supply::UsbNoCell { high, low } => detect_mv(t, high, low),
            _ => 3900,
        }
    }

    const fn state(&self) -> State {
        match self.phase {
            Phase::Unpowered => State::Unpowered,
            Phase::Booting { .. } | Phase::Check(_) | Phase::Starting { .. } => State::Booting,
            Phase::Running(_) => State::Running,
            Phase::Off(_) => State::Off,
        }
    }

    /// What the board ends in once the presses stop, the switch `switch_in`.
    const fn expected(&self, switch_in: bool) -> State {
        match (self.supply, switch_in) {
            (_, true) | (Supply::UsbDefault, false) => State::Running,
            (Supply::Cell, false) => State::Unpowered,
            _ => State::Off,
        }
    }

    /// One millisecond. `busy`: flash work in flight (`Inputs::flash_busy`).
    fn step(&mut self, t: u32, switch_in: bool, busy: bool) {
        let bat = self.bat_mv(t);
        self.sense_mv += (f64::from(bat) - self.sense_mv) / TAU_MS;
        let on = switch_in && bat >= VIH_MV;
        let usb = self.usb();
        if !usb {
            // on the cell the switch is the supply
            if !switch_in {
                self.phase = Phase::Unpowered;
                return;
            }
            if matches!(self.phase, Phase::Unpowered) {
                self.phase = Phase::Booting { at: t };
            }
        }
        let reading = t.is_multiple_of(10).then_some(self.sense_mv as u16);
        match &mut self.phase {
            Phase::Unpowered => {}
            Phase::Booting { at } => {
                if t - *at >= self.boot_ms {
                    // with the cable winning the check returns at once
                    self.phase = if self.supply == Supply::UsbDefault {
                        Phase::Starting { at: t }
                    } else {
                        Phase::Check(BootCheck::new())
                    };
                }
            }
            Phase::Check(c) => {
                if t.is_multiple_of(5) {
                    match c.update(t, on, if on { None } else { reading }, !usb) {
                        Boot::On => self.phase = Phase::Starting { at: t },
                        Boot::Off => {
                            self.shutdowns += 1;
                            self.phase = Phase::Off(None);
                        }
                        Boot::Undecided => {}
                    }
                }
            }
            Phase::Starting { at } => {
                if t - *at >= self.start_ms {
                    let mut p = Power::new();
                    p.set_switch_off_wired(self.supply != Supply::UsbDefault);
                    self.phase = Phase::Running(p);
                    self.closing_since = None;
                }
            }
            Phase::Running(p) => {
                let plan = p.update(&Inputs {
                    now: t,
                    vbus: usb,
                    configured: usb,
                    switch_on: on,
                    battery_mv: reading,
                    activity: false,
                    flash_busy: busy,
                });
                if plan.shut_down {
                    // never cut while flash work is in flight, unless it has had the whole wait
                    if busy {
                        let waited = self.closing_since.map(|s| t - s);
                        assert!(
                            waited.is_some_and(|w| w >= DRAIN_MAX_MS),
                            "cut at {t} with flash work in flight after {waited:?} ms"
                        );
                    }
                    self.shutdowns += 1;
                    self.phase = Phase::Off(None);
                } else if plan.closing {
                    self.closing_since.get_or_insert(t);
                    assert!(
                        plan.brain || !usb,
                        "the brain must stay up to finish its flash work"
                    );
                } else {
                    self.closing_since = None;
                }
            }
            Phase::Off(hold) => {
                if on {
                    let s = hold.get_or_insert(Switch::out());
                    s.update(t, true, None, true);
                    if s.is_in() {
                        self.restarts += 1;
                        self.phase = Phase::Booting { at: t };
                    }
                } else {
                    *hold = None;
                }
            }
        }
    }
}

/// xorshift32.
const fn next(x: &mut u32) -> u32 {
    *x ^= *x << 13;
    *x ^= *x >> 17;
    *x ^= *x << 5;
    *x
}

/// The switch over time: starts `start_in`, toggles at each press; each toggle chatters for `bounce` ms (the level
/// flips every millisecond) before it settles.
struct Presses {
    start_in: bool,
    at: Vec<u32>,
    bounce: u32,
}

impl Presses {
    fn level(&self, t: u32) -> bool {
        let mut level = self.start_in;
        for &p in &self.at {
            if t < p {
                break;
            }
            level = !level;
            if t < p + self.bounce && (t - p) % 2 == 1 {
                // chatter: back to the old level for this millisecond
                return !level;
            }
        }
        level
    }

    fn last(&self) -> u32 {
        self.at.last().copied().unwrap_or(0) + self.bounce
    }

    const fn final_in(&self) -> bool {
        self.start_in ^ (self.at.len() % 2 == 1)
    }
}

/// Flash work in flight: a pattern of windows (`Never`, `Always`, or busy for `on` of every `period` ms).
#[derive(Clone, Copy, Debug)]
enum Busy {
    Never,
    Always,
    Windows { on: u32, period: u32, phase: u32 },
}

impl Busy {
    const fn at(self, t: u32) -> bool {
        match self {
            Self::Never => false,
            Self::Always => true,
            Self::Windows { on, period, phase } => (t + phase) % period < on,
        }
    }
}

const SUPPLIES: [Supply; 5] = [
    Supply::Cell,
    Supply::UsbCell,
    Supply::UsbNoCell {
        high: 250,
        low: 250,
    },
    Supply::UsbNoCell {
        high: 250,
        low: 600,
    },
    Supply::UsbDefault,
];

/// Runs the presses (switch in at the start, the board booting from t = 0, given 3 s to settle first) and checks the
/// end state: reached within the longest the rules allow after the last press, then held for 5 s.
fn run(supply: Supply, boot_ms: u32, start_ms: u32, presses: &Presses, busy: Busy) -> Board {
    let mut b = Board::new(supply, boot_ms, start_ms, presses.start_in);
    let cycle = match supply {
        Supply::UsbNoCell { high, low } => high + low,
        _ => 0,
    };
    // the judge's longest, the wait for flash work, a restart, a no-cell low to sit out
    let settle =
        SWITCH_OFF_NOCELL_MS + DRAIN_MAX_MS + boot_ms + start_ms + 5 * cycle + SWITCH_ON_MS + 100;
    let end = presses.last() + settle;
    let want = b.expected(presses.final_in());
    for t in 0..end + 5000 {
        b.step(t, presses.level(t), busy.at(t));
        if t >= end {
            assert_eq!(
                b.state(),
                want,
                "{supply:?} boot {boot_ms} start {start_ms} {busy:?} presses {:?} bounce {}: at {t} (last press {})",
                presses.at,
                presses.bounce,
                presses.last()
            );
        }
    }
    b
}

#[test]
fn spam_always_ends_in_the_state_of_the_last_press() {
    let mut seed = 0x1234_5678;
    let mut runs = 0;
    for supply in SUPPLIES {
        for (boot_ms, start_ms) in [(0, 0), (30, 150), (200, 900)] {
            for case in 0..24u32 {
                // gaps: 20 / s, 33 / s, 100 / s, then at random from 5 ms to 400 ms
                let gap = |s: &mut u32| match case % 4 {
                    0 => 50,
                    1 => 30,
                    2 => 10,
                    _ => 5 + next(s) % 400,
                };
                let n = 1 + next(&mut seed) % 40;
                let first = 3000 + next(&mut seed) % 500;
                let mut at = vec![first];
                for _ in 1..n {
                    let g = gap(&mut seed);
                    at.push(at.last().unwrap() + g);
                }
                let presses = Presses {
                    start_in: case % 3 != 0,
                    at,
                    bounce: [0, 3, 8][(case % 3) as usize],
                };
                let busy = match case % 6 {
                    0 | 1 => Busy::Never,
                    2 => Busy::Always,
                    _ => Busy::Windows {
                        on: 200 + next(&mut seed) % 2800,
                        period: 4000,
                        phase: next(&mut seed) % 4000,
                    },
                };
                run(supply, boot_ms, start_ms, &presses, busy);
                runs += 1;
            }
        }
    }
    assert_eq!(runs, 5 * 3 * 24);
}

/// The old failure: on, then out again within a second of the boot (the last press of a quick run, landing while the
/// keyboard started). The judge needed 1 s in before an out counted, so it stayed on with the switch out.
#[test]
fn a_press_out_right_after_the_boot_ends_off() {
    for supply in [
        Supply::UsbCell,
        Supply::UsbNoCell {
            high: 250,
            low: 250,
        },
    ] {
        for start_ms in [0, 100, 400] {
            for gap in [1, 20, 100, 300, 600, 999] {
                // off, pressed in (it boots), pressed out `gap` ms after the scan loop started
                let first = 3000;
                let boot = 20;
                let presses = Presses {
                    start_in: false,
                    at: vec![first, first + SWITCH_ON_MS + boot + start_ms + gap],
                    bounce: 0,
                };
                let b = run(supply, boot, start_ms, &presses, Busy::Never);
                assert!(b.restarts >= 1, "{supply:?} {start_ms} {gap}");
            }
        }
    }
}

/// From running, one press out: off `SWITCH_OFF_MS` after it with a cell (plus the 10 ms between cell readings on
/// USB), nothing more; from off, one press in: the restart `SWITCH_ON_MS` after it.
#[test]
fn a_single_press_acts_after_the_debounce_and_nothing_more() {
    for supply in [Supply::Cell, Supply::UsbCell] {
        let mut b = Board::new(supply, 10, 10, true);
        let out_at = 3000;
        let mut off_at = None;
        for t in 0..out_at + 500 {
            b.step(t, t < out_at, false);
            if off_at.is_none() && b.state() != State::Running && t >= out_at {
                off_at = Some(t - out_at);
            }
        }
        let off = off_at.expect("off");
        let latest = if supply == Supply::Cell {
            // the hardware cuts it at once
            0
        } else {
            SWITCH_OFF_MS + 10
        };
        assert!(off <= latest, "{supply:?}: off {off} ms after the press");
        if supply == Supply::Cell {
            continue;
        }
        assert!(off >= SWITCH_OFF_MS, "{off}");
        // back in: the off loop wakes on the edge, holds SWITCH_ON_MS, resets
        let in_at = out_at + 1000;
        let mut restart = None;
        for t in out_at + 500..in_at + 500 {
            b.step(t, t >= in_at, false);
            if restart.is_none() && b.restarts == 1 {
                restart = Some(t - in_at);
            }
        }
        assert_eq!(restart, Some(SWITCH_ON_MS), "{supply:?}");
        // and it runs again after the boot
        assert_eq!(b.state(), State::Running);
    }
}

/// Bounce and glitches shorter than the debounce never switch anything: lows under `SWITCH_OFF_MS` while running
/// (a cell known), highs under `SWITCH_ON_MS` while off.
#[test]
fn glitches_shorter_than_the_debounce_are_ignored() {
    let mut b = Board::new(Supply::UsbCell, 10, 10, true);
    for t in 0..3000 {
        b.step(t, true, false);
    }
    // a low of 1 to SWITCH_OFF_MS - 1 ms every 100 ms for 20 s
    let mut seed = 7;
    for t in 3000..23_000 {
        let len = 1 + (t / 100) % (SWITCH_OFF_MS - 1);
        let glitch = t % 100 < len;
        b.step(t, !glitch, false);
        assert_eq!(b.state(), State::Running, "{t}");
        let _ = next(&mut seed);
    }
    // off, then highs of 1 to SWITCH_ON_MS - 1 ms
    for t in 23_000..24_000 {
        b.step(t, false, false);
    }
    assert_eq!(b.state(), State::Off);
    for t in 24_000..44_000 {
        let len = 1 + (t / 100) % (SWITCH_ON_MS - 1);
        b.step(t, t % 100 < len, false);
        assert_eq!(b.state(), State::Off, "{t}");
    }
    assert_eq!(b.restarts, 0);
}

/// Pressed out while the brain writes flash: the keyboard runs on (brain up, no new flash work) until the step is
/// answered, then goes off at once; pressed back in meanwhile, the wait ends and it simply runs on.
#[test]
fn a_shutdown_waits_for_flash_work_then_goes_and_a_press_in_cancels_it() {
    let busy_until = 3000 + SWITCH_OFF_MS + 1200;
    let mut b = Board::new(Supply::UsbCell, 10, 10, true);
    let mut off_at = None;
    for t in 0..8000 {
        let busy = (2000..busy_until).contains(&t);
        b.step(t, t < 3000, busy);
        if off_at.is_none() && b.state() == State::Off {
            off_at = Some(t);
        }
    }
    assert_eq!(
        off_at,
        Some(busy_until),
        "off as soon as the flash work ended"
    );
    // busy for good: off DRAIN_MAX_MS after the judge said out
    let mut b = Board::new(Supply::UsbCell, 10, 10, true);
    let mut off_at = None;
    for t in 0..10_000 {
        b.step(t, t < 3000, t >= 2000);
        if off_at.is_none() && b.state() == State::Off {
            off_at = Some(t);
        }
    }
    let off = off_at.expect("off") - 3000;
    assert!(
        (SWITCH_OFF_MS + DRAIN_MAX_MS..=SWITCH_OFF_MS + 10 + DRAIN_MAX_MS).contains(&off),
        "{off}"
    );
    // pressed back in during the wait: no shutdown, no restart, it runs on
    let mut b = Board::new(Supply::UsbCell, 10, 10, true);
    for t in 0..10_000 {
        b.step(t, !(3000..4000).contains(&t), (2000..6000).contains(&t));
        if t >= 1000 {
            assert_eq!(b.state(), State::Running, "{t}");
        }
    }
    assert_eq!((b.shutdowns, b.restarts), (0, 0));
}

#[test]
fn the_drain_waits_only_while_busy_and_never_past_its_bound() {
    let mut d = Drain::new();
    assert_eq!(d.step(0, false, true), Go::Run);
    assert!(!d.waiting());
    // nothing in flight: at once
    assert_eq!(d.step(5, true, false), Go::Now);
    let mut d = Drain::new();
    assert_eq!(d.step(100, true, true), Go::Wait);
    assert!(d.waiting());
    assert_eq!(d.step(100 + DRAIN_MAX_MS - 1, true, true), Go::Wait);
    assert_eq!(d.step(100 + DRAIN_MAX_MS, true, true), Go::Now);
    // the work ends: at once
    let mut d = Drain::new();
    d.step(0, true, true);
    assert_eq!(d.step(700, true, false), Go::Now);
    // no longer asked: the wait is forgotten, a new ask starts its own
    let mut d = Drain::new();
    d.step(0, true, true);
    assert_eq!(d.step(2900, false, true), Go::Run);
    assert!(!d.waiting());
    assert_eq!(d.step(2901, true, true), Go::Wait);
    assert_eq!(d.step(2901 + DRAIN_MAX_MS - 1, true, true), Go::Wait);
    // across the timer's wrap
    let mut d = Drain::new();
    d.step(u32::MAX - 10, true, true);
    assert_eq!(d.step(DRAIN_MAX_MS - 20, true, true), Go::Wait);
    assert_eq!(d.step(DRAIN_MAX_MS - 11, true, true), Go::Now);
}

/// While a shutdown waits, the plan is the running one (on a charger too, where the switch out alone would be the
/// Off tier and the brain held in reset), with `closing` set.
#[test]
fn while_waiting_everything_runs_on_with_closing_set() {
    for configured in [true, false] {
        let mut p = Power::new();
        p.set_switch_off_wired(true);
        let at = |now, switch_on, busy| Inputs {
            now,
            vbus: true,
            configured,
            switch_on,
            battery_mv: Some(3900),
            activity: false,
            flash_busy: busy,
        };
        p.update(&at(0, true, false));
        // a host, or (not configured, after ENUMERATE_MS) a charger
        let running = p.update(&at(ENUMERATE_MS + 100, true, false));
        assert_eq!(
            running.source,
            if configured {
                Source::Wired
            } else {
                Source::Charger
            }
        );
        assert!(!running.closing && running.brain);
        p.update(&at(ENUMERATE_MS + 200, false, true));
        let waiting = p.update(&at(ENUMERATE_MS + 200 + SWITCH_OFF_MS, false, true));
        assert_eq!(
            waiting,
            Plan {
                closing: true,
                ..running
            },
            "configured {configured}"
        );
        let off = p.update(&at(ENUMERATE_MS + 300 + SWITCH_OFF_MS, false, false));
        assert!(off.shut_down && off.tier == Tier::Off && !off.brain);
    }
}

#[test]
fn the_power_up_check_boots_at_the_first_reading_in_and_judges_an_out() {
    let mut c = BootCheck::new();
    assert_eq!(c.update(0, true, None, true), Boot::On);
    // a cell known: off after SWITCH_OFF_MS
    let mut c = BootCheck::new();
    for t in (0..SWITCH_OFF_MS).step_by(5) {
        assert_eq!(c.update(t, false, None, true), Boot::Undecided);
    }
    assert_eq!(c.update(SWITCH_OFF_MS, false, None, true), Boot::Off);
    // no cell known: SWITCH_OFF_NOCELL_MS, and a reading in on the way is a boot
    let mut c = BootCheck::new();
    assert_eq!(c.update(0, false, None, false), Boot::Undecided);
    assert_eq!(
        c.update(SWITCH_OFF_NOCELL_MS - 1, false, None, false),
        Boot::Undecided
    );
    assert_eq!(
        c.update(SWITCH_OFF_NOCELL_MS, false, None, false),
        Boot::Off
    );
    let mut c = BootCheck::new();
    c.update(0, false, None, false);
    assert_eq!(c.update(400, true, None, false), Boot::On);
}
