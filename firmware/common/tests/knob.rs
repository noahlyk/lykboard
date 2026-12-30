//! Analog knobs: each rule of `knob`, run through the whole chain from depth to consumer presses.

// as in the crate: casts of depths, and asserts that print what was sent
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::assert_is_empty
)]

use steno_common::crc::Crc32;
use steno_common::engine::Engine;
use steno_common::hid::consumer::{
    BRIGHTNESS_DOWN, BRIGHTNESS_UP, VOLUME_DOWN as DOWN, VOLUME_UP as UP,
};
use steno_common::hid::key;
use steno_common::keymap::{Action, Keyboard};
use steno_common::keymaps::Keymap;
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::knob::{
    KNOBS, KnobInput, KnobOut, KnobSettings, Knobs, NUM_KNOBS, NUM_TUNES, Output, Socd, TUNES,
    Tune, codes, keep_down, tune,
};
use steno_common::profile::ProfileSet;
use steno_common::protocol_knob::{
    PAGE_LEN, Request, TUNE_LEN, TUNE_LEN_V1, from_page, settings_part, to_page,
};
use steno_common::settings::{KNOB_PULSE_MS, KNOB_ZERO_DEPTH};

const U: usize = 0;
const D: usize = 1;
/// Brightness up and down, and the left Shift.
const BU: usize = 2;
const BD: usize = 3;
const SHIFT: usize = 4;
/// Scroll up and down, arrow right and left.
const SU: usize = 5;
const SD: usize = 6;
const AR: usize = 7;
const AL: usize = 8;
/// Calibrated depths (before the dead zones of 40 at each end): scaled `s` is `40 + s * 0.92`.
const fn at(scaled: u32) -> u16 {
    (40 + (scaled * 920).div_ceil(1000)) as u16
}

/// A board with the volume pair, the brightness pair and a Shift key, run a millisecond at a time as the app's scan does.
struct Board {
    engine: Engine,
    kb: Keyboard,
    map: Keymap,
    knobs: Knobs,
    depths: [u16; NUM_KEYS],
    keys: [usize; 9],
    now: u32,
    /// (time, usage) of every consumer report that differs from the one before.
    reports: Vec<(u32, u16)>,
    /// The keyboard report's modifiers at each of those.
    modifiers: Vec<u8>,
    settings: KnobSettings,
    /// (time, notches) of the wheel and the pan, and (time, usage) of the knobs' key.
    wheel: Vec<(u32, i8)>,
    pan: Vec<(u32, i8)>,
    arrows: Vec<(u32, u8)>,
    /// (time, steps) of the LED brightness, and the last `led_held`.
    led: Vec<(u32, i8)>,
    led_held: [u16; 2],
    /// Steps that could have been `Knobs::rest` (checked against it in `run`).
    rests: u32,
}

impl Board {
    fn new() -> Self {
        let keys = [
            "R1C4", "R1C3", "R1C9", "R1C8", "R5C1", "R3C9", "R3C8", "R4C10", "R4C7",
        ]
        .map(|id| key_index(id).unwrap());
        let mut map = Keymap::plain();
        map.layers[0][keys[U]] = Action::Knob(codes::VOL_UP);
        map.layers[0][keys[D]] = Action::Knob(codes::VOL_DOWN);
        map.layers[0][keys[BU]] = Action::Knob(codes::BRI_UP);
        map.layers[0][keys[BD]] = Action::Knob(codes::BRI_DOWN);
        map.layers[0][keys[SU]] = Action::Knob(codes::SCROLL_UP);
        map.layers[0][keys[SD]] = Action::Knob(codes::SCROLL_DOWN);
        map.layers[0][keys[AR]] = Action::Knob(codes::ARROW_RIGHT);
        map.layers[0][keys[AL]] = Action::Knob(codes::ARROW_LEFT);
        let mut b = Self {
            engine: Engine::new(ProfileSet::defaults()),
            kb: Keyboard::new(),
            map,
            knobs: Knobs::new(),
            depths: [0; NUM_KEYS],
            keys,
            // across the wrap of the millisecond counter
            now: u32::MAX - 700,
            reports: Vec::new(),
            modifiers: Vec::new(),
            settings: KnobSettings::DEFAULT,
            wheel: Vec::new(),
            pan: Vec::new(),
            arrows: Vec::new(),
            led: Vec::new(),
            led_held: [0; 2],
            rests: 0,
        };
        b.run(20);
        b
    }

    fn run(&mut self, ms: u32) {
        for _ in 0..ms {
            self.kb.tick(&self.map, self.now);
            let mut down = *self.engine.process(&self.depths);
            keep_down(&mut down, &self.kb, &self.engine);
            for (i, &d) in down.iter().enumerate() {
                if d != self.kb.is_pressed(i) {
                    if d {
                        self.kb.press_in(&self.map, i);
                    } else {
                        self.kb.release_in(&self.map, i);
                    }
                }
            }
            let input = self.kb.take_knobs(self.engine.scaled());
            let shift = self.kb.reports().keyboard.modifiers() & 0x22 != 0;
            // what a rest pass of the scan does instead of the step, when it may (`steno_common::rest`)
            let rested = (self.knobs.idle() && input == KnobInput::IDLE).then(|| {
                let mut k = self.knobs;
                k.rest(&self.engine, self.now);
                k
            });
            // the step with its short cut for a scan with nothing to do, against the whole step
            let mut short = self.knobs;
            let short_out = short.step(&input, &self.engine, &self.settings, shift, self.now);
            let out: KnobOut =
                self.knobs
                    .step_whole(&input, &self.engine, &self.settings, shift, self.now);
            assert!(
                short == self.knobs && short_out == out,
                "the step's short cut differs from the whole step at {}",
                self.now
            );
            if let Some(k) = rested {
                self.rests += 1;
                assert!(
                    k == self.knobs,
                    "an idle step did more than take the depths in"
                );
                assert_eq!(out, KnobOut::default());
            }
            self.led_held = out.led_held;
            if out.led != 0 {
                self.led.push((self.now, out.led));
            }
            if out.wheel != 0 {
                self.wheel.push((self.now, out.wheel));
            }
            if out.pan != 0 {
                self.pan.push((self.now, out.pan));
            }
            if out.key != self.arrows.last().map_or(0, |r| r.1) {
                self.arrows.push((self.now, out.key));
            }
            let usage = out.consumer;
            if usage != self.reports.last().map_or(0, |r| r.1) {
                self.reports.push((self.now, usage));
                self.modifiers.push(self.kb.reports().keyboard.modifiers());
            }
            self.now = self.now.wrapping_add(1);
        }
    }

    /// Moves a key to scaled depth `to` in `ms` milliseconds, evenly.
    fn move_to(&mut self, key: usize, to: u32, ms: u32) {
        let k = self.keys[key];
        let from = i64::from(self.depths[k]);
        let to = if to == 0 { 0 } else { i64::from(at(to)) };
        for t in 1..=i64::from(ms) {
            self.depths[k] = (from + (to - from) * t / i64::from(ms)) as u16;
            self.run(1);
        }
    }

    /// Down gently.
    fn press(&mut self, key: usize, to: u32) {
        self.move_to(key, to, 40);
    }

    const fn set(&mut self, key: usize, to: u32) {
        self.depths[self.keys[key]] = if to == 0 { 0 } else { at(to) };
    }

    /// Steps sent while `f` runs: (milliseconds into it, usage).
    fn during(&mut self, f: impl FnOnce(&mut Self)) -> Vec<(u32, u16)> {
        let (from, n) = (self.now, self.reports.len());
        f(self);
        self.reports[n..]
            .iter()
            .filter(|r| r.1 != 0)
            .map(|r| (r.0.wrapping_sub(from), r.1))
            .collect()
    }

    fn quiet(&mut self, ms: u32) -> Vec<(u32, u16)> {
        self.during(|b| b.run(ms))
    }

    /// Every step came up again after `KNOB_PULSE_MS`.
    fn all_released(&self) {
        assert_eq!(self.reports.len() % 2, 0, "{:?}", self.reports);
        for p in self.reports.chunks(2) {
            assert_ne!(p[0].1, 0);
            assert_eq!(p[1].1, 0);
            assert_eq!(p[1].0.wrapping_sub(p[0].0), KNOB_PULSE_MS);
        }
    }
}

fn usages(steps: &[(u32, u16)]) -> Vec<u16> {
    steps.iter().map(|s| s.1).collect()
}

/// The gaps between steps, which all go one way.
fn gaps(steps: &[(u32, u16)], usage: u16) -> Vec<u32> {
    assert!(steps.iter().all(|s| s.1 == usage), "{steps:?}");
    steps.windows(2).map(|w| w[1].0 - w[0].0).collect()
}

/// Gaps of repeats: all `every` milliseconds, a millisecond either way.
fn assert_every(steps: &[(u32, u16)], usage: u16, every: u32) {
    let g = gaps(steps, usage);
    assert!(
        !g.is_empty() && g.iter().all(|&g| g.abs_diff(every) <= 1),
        "{every}: {g:?}"
    );
}

#[test]
fn the_rate_starts_at_zero_and_is_continuous() {
    let c = Tune::DEFAULT;
    assert!((0..=KNOB_ZERO_DEPTH).all(|d| c.curve(d) == 0));
    // no jump at the boundary, none anywhere
    assert!(c.curve(KNOB_ZERO_DEPTH + 1) <= 1);
    assert!((0..1000).all(|d| c.curve(d + 1) >= c.curve(d) && c.curve(d + 1) - c.curve(d) <= 80));
    // steps per 1000 s: a quarter of the maximum half way, the maximum from 900
    assert_eq!(
        (c.curve(700), c.curve(900), c.curve(1000)),
        (3750, 15000, 15000)
    );
    // every default tuning is usable, and arrows start far down
    assert!(TUNES.iter().all(|t| t.validate().is_ok()));
    assert_eq!(TUNES[tune::ARROWS].curve(750), 0);
    assert!(Tune { rate: 126, ..c }.validate().is_err());
    assert!(Tune { hold: 11, ..c }.validate().is_err());
    assert!(Tune { zero: 900, ..c }.validate().is_err());
}

#[test]
fn a_press_is_one_step_however_slow_and_however_long() {
    for (ms, depth) in [(1, 450), (50, 450), (20_000, 500)] {
        let mut b = Board::new();
        let steps = b.during(|b| {
            b.move_to(U, depth, ms);
            b.run(30_000);
            b.move_to(U, 0, ms);
            b.run(1000);
        });
        assert_eq!(usages(&steps), [UP], "{ms} ms to {depth}: {steps:?}");
        b.all_released();
    }
    // an ordinary tap to the bottom, 25 ms down and up, gone again before the rate has summed a step
    let mut b = Board::new();
    let steps = b.during(|b| {
        b.move_to(U, 1000, 25);
        b.run(40);
        b.move_to(U, 0, 25);
        b.run(1000);
    });
    assert_eq!(usages(&steps), [UP], "{steps:?}");
}

#[test]
fn noise_adds_nothing() {
    // around the actuation point (scaled 400, release 350)
    let mut b = Board::new();
    let steps = b.during(|b| {
        b.press(U, 405);
        for t in 0..5000 {
            b.set(U, if t % 2 == 0 { 360 } else { 430 });
            b.run(1);
        }
    });
    assert_eq!(usages(&steps), [UP], "{steps:?}");
    // around the edge of the zero zone, fast and slow jitter
    for period in [1, 3, 20] {
        let mut b = Board::new();
        let steps = b.during(|b| {
            b.press(U, 480);
            for t in 0..20_000 {
                b.set(U, if (t / period) % 2 == 0 { 480 } else { 525 });
                b.run(1);
            }
        });
        assert_eq!(usages(&steps), [UP], "{period}: {steps:?}");
    }
}

#[test]
fn depth_sets_the_rate() {
    for (depth, every) in [(700, 267), (900, 67), (1000, 67)] {
        let mut b = Board::new();
        b.press(D, depth);
        b.run(600);
        let steps = b.quiet(2000);
        assert_every(&steps, DOWN, every);
        b.move_to(D, 0, 8);
        b.run(100);
        b.all_released();
    }
}

/// A key let go: it leaves slowly and speeds up, `1000 - 28 t^2`, home in 6 ms.
const SPRING: [u32; 6] = [972, 889, 750, 556, 306, 0];

impl Board {
    fn spring(&mut self, key: usize) {
        for d in SPRING {
            self.set(key, d);
            self.run(1);
        }
    }
}

/// The times `usage` of the arrow keys went down after `n` reports.
fn presses_since(b: &Board, n: usize) -> usize {
    b.arrows[n..].iter().filter(|a| a.1 != 0).count()
}

#[test]
fn a_spring_release_emits_nothing() {
    // from every phase of the repeat: nothing starts once the key has moved
    for phase in 0..200 {
        let mut b = Board::new();
        b.press(U, 1000);
        b.press(SD, 1000);
        b.press(AR, 1000);
        b.run(600 + phase);
        let (n, w, a) = (b.reports.len(), b.wheel.len(), b.arrows.len());
        for d in SPRING {
            for key in [U, SD, AR] {
                b.set(key, d);
            }
            b.run(1);
        }
        b.run(1000);
        assert!(b.reports[n..].iter().all(|r| r.1 == 0), "{phase}");
        assert_eq!(b.wheel.len(), w, "{phase}");
        assert_eq!(presses_since(&b, a), 0, "{phase}");
    }
}

#[test]
fn arrows_at_full_speed_stop_dead() {
    let mut b = Board::new();
    b.press(AR, 1000);
    b.run(600);
    for phase in 0..100 {
        b.set(AR, 1000);
        b.run(600 + phase % 17);
        let a = b.arrows.len();
        b.spring(AR);
        b.run(50);
        assert_eq!(presses_since(&b, a), 0, "{phase}");
    }
}

#[test]
fn the_hold_does_not_eat_steps_while_the_finger_is_in_control() {
    // easing 100 units in 200 ms, and a trembling hold: the arrows keep coming at their rate
    let mut b = Board::new();
    b.press(AR, 1000);
    b.run(600);
    let a = b.arrows.len();
    b.move_to(AR, 950, 500);
    assert!(
        (58..=61).contains(&presses_since(&b, a)),
        "{}",
        presses_since(&b, a)
    );
    let a = b.arrows.len();
    for t in 0..1000 {
        b.set(AR, if t % 2 == 0 { 1000 } else { 985 });
        b.run(1);
    }
    assert!(
        (114..=121).contains(&presses_since(&b, a)),
        "{}",
        presses_since(&b, a)
    );
}

#[test]
fn the_lift_factor_is_flat_then_steep() {
    let t = Tune::DEFAULT;
    // spring 100 units/ms, knee 70 %: let go from 70 units/ms, 140 over the 2 ms
    let f = |fall| t.lift_factor(fall, 100);
    assert_eq!(f(0), 1024);
    assert!(f(20) >= 1020, "10 units/ms: {}", f(20));
    assert!(f(70) >= 955, "half the cut: {}", f(70));
    assert!((600..750).contains(&f(105)), "three quarters: {}", f(105));
    assert_eq!(f(140), 0);
    assert!((0..200).all(|d| f(d + 1) <= f(d) && f(d) - f(d + 1) <= 40));
    // a faster spring and a higher knee leave more
    assert!(t.lift_factor(140, 200) > 700);
    assert!(Tune { knee: 100, ..t }.lift_factor(140, 100) > 700);
    // not measured: the default speed
    assert_eq!(t.lift_factor(105, 0), f(105));
}

#[test]
fn a_controlled_ease_follows_the_depth() {
    let mut b = Board::new();
    b.press(U, 1000);
    b.run(500);
    // 400 units in 2 s: the finger has it, and the rate comes down smoothly with the depth
    let steps = b.during(|b| b.move_to(U, 600, 2000));
    let g = gaps(&steps, UP);
    assert!(g.windows(2).all(|w| w[1] + 2 >= w[0]), "{g:?}");
    assert!(*g.last().unwrap() > 350 && g[0] < 75, "{g:?}");
    // resting there: that depth's rate at once, 15 / 16 steps/s
    assert_every(&b.quiet(4000), UP, 1067);
    // a faster lift, still the finger's: nearly the same output as at rest
    let mut b = Board::new();
    b.press(U, 1000);
    b.run(500);
    let steps = b.during(|b| b.move_to(U, 950, 5));
    assert!(steps.len() <= 1);
}

#[test]
fn letting_go_stops_every_output() {
    let mut b = Board::new();
    b.press(AL, 1000);
    b.run(1000);
    b.spring(AL);
    let (a, w, n) = (b.arrows.len(), b.wheel.len(), b.reports.len());
    b.run(2000);
    // at most the release of a step already down
    assert!(b.arrows[a..].iter().all(|r| r.1 == 0));
    assert_eq!((b.wheel.len(), b.reports.len()), (w, n));
}

#[test]
fn the_same_trace_gives_the_same_output() {
    let trace = |start: u32| {
        let mut b = Board::new();
        b.now = start;
        b.run(10);
        let from = b.now;
        b.move_to(AR, 800, 25);
        b.move_to(AR, 960, 300);
        b.move_to(AR, 780, 200);
        b.move_to(SU, 900, 40);
        b.run(150);
        b.spring(AR);
        b.move_to(SU, 600, 500);
        b.spring(SU);
        b.run(200);
        let rel = |t: u32| t.wrapping_sub(from);
        (
            b.arrows.iter().map(|r| (rel(r.0), r.1)).collect::<Vec<_>>(),
            b.wheel.iter().map(|r| (rel(r.0), r.1)).collect::<Vec<_>>(),
        )
    };
    let one = trace(0);
    assert!(one.0.len() > 6 && one.1.len() > 5, "{one:?}");
    assert_eq!(trace(0), one);
    assert_eq!(trace(5_000_000), one);
    assert_eq!(trace(u32::MAX - 300), one);
}

#[test]
fn both_keys_are_one_rocker() {
    let mut b = Board::new();
    // each press is its step
    let steps = b.during(|b| {
        b.press(U, 900);
        b.press(D, 700);
    });
    assert_eq!(usages(&steps)[..2], [UP, DOWN], "{steps:?}");
    b.run(600);
    // 15 - 3.75 = 11.25 steps/s, up
    assert_every(&b.quiet(2000), UP, 89);
    // equal depths: still, whatever the noise
    b.move_to(D, 900, 50);
    b.run(100);
    let still = b.during(|b| {
        for t in 0..5000_u32 {
            b.set(U, 700 + (t * 7) % 18);
            b.set(D, 700 + (t * 11) % 18);
            b.run(1);
        }
    });
    assert!(still.is_empty(), "{still:?}");
    // the other way round, at the net rate
    b.move_to(U, 450, 20);
    b.run(600);
    b.move_to(D, 700, 20);
    b.run(500);
    assert_every(&b.quiet(2000), DOWN, 267);
}

#[test]
fn letting_one_of_two_go_never_emits() {
    for phase in 0..70 {
        for (up, down, goes) in [(700, 1000, D), (1000, 700, D), (800, 800, U)] {
            let mut b = Board::new();
            b.press(U, up);
            b.press(D, down);
            b.run(200 + phase);
            let steps = b.during(|b| {
                b.spring(goes);
                // the fastest the key left could repeat from nothing
                b.run(55);
            });
            assert!(
                steps.iter().all(|s| s.0 <= 2),
                "{up}/{down} phase {phase}: {steps:?}"
            );
        }
    }
}

#[test]
fn a_hard_stab_is_one_extra_step() {
    // full travel in this many milliseconds -> steps
    let n = |ms| {
        let mut b = Board::new();
        let steps = b.during(|b| {
            b.move_to(D, 1000, ms);
            b.move_to(D, 0, 3);
            b.run(1000);
        });
        assert!(steps.iter().all(|s| s.1 == DOWN));
        b.all_released();
        steps.len()
    };
    assert_eq!(n(2), 2);
    assert_eq!(n(8), 2);
    // typing speeds
    for ms in [15, 20, 30, 50] {
        assert_eq!(n(ms), 1, "{ms} ms");
    }
}

#[test]
fn the_gaming_slot_actuates_shallower() {
    let mut b = Board::new();
    b.engine.activate(0).unwrap();
    b.run(5);
    let steps = b.during(|b| {
        b.press(U, 200);
        b.run(3000);
        b.move_to(U, 0, 5);
        b.run(100);
    });
    assert_eq!(usages(&steps), [UP], "{steps:?}");
}

#[test]
fn two_pairs_run_independently() {
    // each at its own rate, as if alone
    let mut b = Board::new();
    b.press(U, 900);
    b.press(BD, 700);
    b.run(600);
    let steps = b.quiet(4000);
    let of = |u| -> Vec<(u32, u16)> { steps.iter().filter(|s| s.1 == u).copied().collect() };
    assert_eq!(
        steps.len(),
        of(UP).len() + of(BRIGHTNESS_DOWN).len(),
        "{steps:?}"
    );
    // they share the report, so a step may wait for the other's down and up
    for (u, every) in [(UP, 67), (BRIGHTNESS_DOWN, 400)] {
        let g = gaps(&of(u), u);
        assert!(
            g.iter().all(|&g| g.abs_diff(every) <= 2 * KNOB_PULSE_MS),
            "{u}: {g:?}"
        );
    }
    assert!((58..=61).contains(&of(UP).len()), "{}", of(UP).len());
    assert!((9..=11).contains(&of(BRIGHTNESS_DOWN).len()));
    // letting one pair go leaves the other alone, and the two pairs are no rocker: up against up
    b.move_to(BD, 0, 8);
    b.move_to(BU, 900, 40);
    b.run(100);
    let steps = b.quiet(1000);
    assert!(steps.iter().any(|s| s.1 == UP) && steps.iter().any(|s| s.1 == BRIGHTNESS_UP));
    b.move_to(U, 0, 8);
    b.move_to(BU, 0, 8);
    b.run(100);
    b.all_released();
}

#[test]
fn shift_stays_in_the_keyboard_report() {
    // Shift first, then the volume pair: every step arrives with Shift held, up and down alike (Shift+VolumeUp is
    // the OS's to bind, to the microphone for instance)
    let shift = 1 << (key::LSHIFT - key::LCTRL);
    for end in [U, D] {
        let mut b = Board::new();
        b.move_to(SHIFT, 1000, 20);
        b.press(end, 900);
        b.run(900);
        b.move_to(end, 0, 8);
        b.run(100);
        assert!(b.reports.len() > 10);
        assert!(b.modifiers.iter().all(|&m| m == shift), "{:?}", b.modifiers);
        assert!(b.reports.iter().all(|r| r.1 == 0 || r.1 == [UP, DOWN][end]));
        b.all_released();
    }
    // without it there is no modifier
    let mut b = Board::new();
    b.press(U, 450);
    b.run(20);
    assert_eq!(b.modifiers, [0, 0]);
}

#[test]
fn shift_selects_the_mic_tuning() {
    for (shift, every) in [(false, 67), (true, 100)] {
        let mut b = Board::new();
        if shift {
            b.move_to(SHIFT, 1000, 20);
        }
        b.press(U, 1000);
        b.run(600);
        assert_every(&b.quiet(1000), UP, every);
    }
}

#[test]
fn scroll_is_notches() {
    let mut b = Board::new();
    // a press is one notch, no press and release, and a shallow rest adds none
    b.press(SU, 450);
    b.run(3000);
    b.move_to(SU, 0, 5);
    b.run(100);
    assert_eq!(b.wheel.len(), 1);
    assert_eq!(b.wheel[0].1, 1);
    // down the other way, at the tuning's rate: 40 notches/s at the bottom
    b.wheel.clear();
    b.press(SD, 1000);
    b.run(1000);
    assert!((33..=37).contains(&b.wheel.len()), "{}", b.wheel.len());
    assert!(b.wheel.iter().all(|n| n.1 == -1));
    assert!(b.pan.is_empty() && b.reports.is_empty() && b.arrows.is_empty());
}

#[test]
fn an_arrow_is_one_per_press_until_far_down() {
    let mut b = Board::new();
    b.press(AR, 700);
    b.run(3000);
    b.move_to(AR, 0, 5);
    b.run(100);
    let downs = |b: &Board| b.arrows.iter().filter(|a| a.1 != 0).count();
    assert_eq!(downs(&b), 1);
    assert_eq!(b.arrows[0].1, key::RIGHT);
    assert_eq!(b.arrows[1].1, 0, "released at once: no host auto-repeat");
    // a hard, bottomed-out tap is still one arrow
    b.arrows.clear();
    b.move_to(AL, 1000, 2);
    b.run(30);
    b.move_to(AL, 0, 3);
    b.run(100);
    assert_eq!(downs(&b), 1);
    // far down it repeats
    b.arrows.clear();
    b.press(AL, 1000);
    b.run(1000);
    assert!((95..=100).contains(&downs(&b)), "{}", downs(&b));
}

#[test]
fn the_repeat_spins_up_at_the_stated_times() {
    // 30/s after 400 ms linear: step n is due at sqrt(2 n 0.4 / 30) s
    let board = |onset, shape: u8| {
        let mut b = Board::new();
        b.settings.tunes[tune::VOLUME] = Tune {
            rate: 30,
            onset,
            shape_halves: 2 * shape,
            hold: 0,
            stab: false,
            ..Tune::DEFAULT
        };
        b
    };
    let times = |b: &mut Board, ms| -> Vec<u32> {
        b.during(|b| {
            b.set(U, 1000);
            b.run(ms);
        })
        .iter()
        .map(|s| s.0)
        .collect()
    };
    let near = |got: &[u32], want: &[u32]| {
        assert_eq!(got.len(), want.len(), "{got:?}");
        assert!(
            got.iter().zip(want).all(|(g, w)| g.abs_diff(*w) <= 3),
            "{got:?} {want:?}"
        );
    };
    near(&times(&mut board(400, 1), 300), &[0, 163, 231, 283]);
    // off: the full rate from the start, every 33 ms
    near(&times(&mut board(0, 1), 110), &[0, 33, 66, 100]);
    // square: later at first, 400 (3 n / (30 * 0.4))^(1/3) ms
    near(&times(&mut board(400, 2), 320), &[0, 252, 317]);
}

#[test]
fn the_spin_up_runs_on_in_the_zone_and_starts_over_outside_it() {
    let mut b = Board::new();
    b.press(U, 1000);
    b.run(600);
    // a change of depth in the zone acts at once, no new spin-up: 700 is 15 / 4 steps/s
    b.move_to(U, 700, 400);
    b.run(50);
    assert_every(&b.quiet(2000), UP, 267);
    b.move_to(U, 1000, 30);
    b.run(80);
    assert_every(&b.quiet(1000), UP, 67);
    // back to the shallow part and down again: it spins up again
    b.move_to(U, 450, 30);
    b.run(100);
    b.set(U, 1000);
    let again = b.quiet(1000);
    assert!(again[0].0 >= 200, "{again:?}");
    let g = gaps(&again, UP);
    assert!(g[0] > g[1] && g[1] > g[2], "{g:?}");
}

#[test]
fn a_quick_bottomed_out_tap_is_exactly_one_step() {
    for key in [U, D, BU, SU, SD, AR, AL] {
        let mut b = Board::new();
        b.move_to(key, 1000, 20);
        b.run(60);
        b.move_to(key, 0, 20);
        b.run(1000);
        let downs = b.reports.iter().filter(|r| r.1 != 0).count()
            + b.arrows.iter().filter(|r| r.1 != 0).count()
            + b.wheel.len();
        assert_eq!(downs, 1, "key {key}");
    }
}

#[test]
fn the_default_arrows_reach_120_taps_a_second() {
    // 120/s after 300 ms, square: step n is due at (3 n 0.3^2 / 120)^(1/3) s
    let mut b = Board::new();
    b.set(AR, 1000);
    b.run(1300);
    let downs: Vec<u32> = b.arrows.iter().filter(|a| a.1 != 0).map(|a| a.0).collect();
    // every repeat goes out its `hold` after it is due
    let hold = u32::from(TUNES[tune::ARROWS].hold);
    let at: Vec<u32> = downs
        .iter()
        .enumerate()
        .map(|(n, t)| t.wrapping_sub(downs[0]) - if n == 0 { 0 } else { hold })
        .collect();
    for (got, want) in at.iter().zip([0, 131, 165, 189]) {
        assert!(got.abs_diff(want) <= 4, "{at:?}");
    }
    // the press and 12 repeats by 300 ms
    assert_eq!(at.iter().filter(|&&t| t <= 302).count(), 13, "{at:?}");
    // then 120 a second, each its own press and release in the report
    let steady = at.iter().filter(|&&t| (300..1300).contains(&t)).count();
    assert!((119..=121).contains(&steady), "{steady}");
    for pair in b.arrows.chunks(2) {
        assert_eq!(pair[0].1, key::RIGHT);
        if let Some(up) = pair.get(1) {
            assert_eq!(up.1, 0);
            assert_eq!(up.0.wrapping_sub(pair[0].0), KNOB_PULSE_MS);
        }
    }
}

#[test]
fn led_brightness_is_a_knob_that_stays_on_the_board() {
    let engine_at = |b: &mut Board| {
        b.set(U, 1000);
        b.engine.process(&b.depths);
    };
    let mut b = Board::new();
    engine_at(&mut b);
    let key = b.keys[U] as u8;
    let mut r = Knobs::new();
    let mut input = KnobInput::default();
    input.0[6].pressed[0] = Some(key);
    input.hold(codes::LED_UP, key, 1000);
    // the press is a step at once; resting at the bottom, 28 a second after the spin-up
    let mut steps = 0;
    for t in 0..2000 {
        let out = r.step(&input, &b.engine, &b.settings, false, t);
        input.0[6].pressed[0] = None;
        assert_eq!((out.consumer, out.key, out.wheel, out.pan), (0, 0, 0, 0));
        assert!(t > 0 || out.led == 1);
        steps += i32::from(out.led);
    }
    // 1 + 28 * (0.4 / 2 + 1.6): the 48 fine steps from dark to the top in under two seconds
    assert!((49..=53).contains(&steps), "{steps}");
    // let go: nothing is left over
    let rest: i32 = (2000..3000)
        .map(|t| {
            let out = r.step(&KnobInput::default(), &b.engine, &b.settings, false, t);
            i32::from(out.led)
        })
        .sum();
    assert_eq!(rest, 0);
}

#[test]
fn reset_forgets_everything() {
    let mut r = Knobs::new();
    let engine = Engine::new(ProfileSet::defaults());
    let mut input = KnobInput::default();
    input.0[0].pressed[0] = Some(0);
    input.hold(codes::VOL_UP, 0, 500);
    assert_eq!(
        r.step(&input, &engine, &KnobSettings::DEFAULT, false, 0)
            .consumer,
        UP
    );
    r.reset();
    assert_eq!(
        r.step(
            &KnobInput::default(),
            &engine,
            &KnobSettings::DEFAULT,
            false,
            1
        ),
        KnobOut::default()
    );
}

#[test]
fn every_end_survives_the_wire() {
    for code in 0..14 {
        let a = Action::Knob(code);
        assert!(a.validate().is_ok());
        assert_eq!(Action::decode(a.encode().unwrap()), Some(a));
    }
    assert!(Action::Knob(14).validate().is_err());
}

// ---- the two keys of a pair together (`Tune::socd`)

/// A board with `U` and `D` on the ends of pair `k`, every tuning in mode `socd`.
fn pair_board(k: usize, socd: Socd) -> Board {
    let mut b = Board::new();
    b.map.layers[0][b.keys[U]] = Action::Knob(2 * k as u8);
    b.map.layers[0][b.keys[D]] = Action::Knob(2 * k as u8 + 1);
    for t in &mut b.settings.tunes {
        t.socd = socd;
    }
    b
}

/// The steps sent so far by each end of pair `k`.
fn steps_of(b: &Board, k: usize) -> [usize; 2] {
    [0, 1].map(|end| match KNOBS[k].out[end] {
        Output::Consumer(u) => b.reports.iter().filter(|r| r.1 == u).count(),
        Output::Key(u) => b.arrows.iter().filter(|r| r.1 == u).count(),
        Output::Wheel(n) => b.wheel.iter().filter(|r| r.1.signum() == n).count(),
        Output::Pan(n) => b.pan.iter().filter(|r| r.1.signum() == n).count(),
        Output::Led(n) => b.led.iter().filter(|r| r.1.signum() == n).count(),
    })
}

/// The steps of each end over the next `ms`.
fn steps_in(b: &mut Board, k: usize, ms: u32) -> [usize; 2] {
    let before = steps_of(b, k);
    b.run(ms);
    let after = steps_of(b, k);
    [after[0] - before[0], after[1] - before[1]]
}

#[test]
fn every_pair_nets_its_two_keys() {
    for k in 0..NUM_KNOBS {
        for socd in [Socd::Depth, Socd::DepthVelocity] {
            // one tap of each key is one step, its own way
            let mut b = pair_board(k, socd);
            for (key, want) in [(U, [1, 0]), (D, [1, 1])] {
                b.move_to(key, 1000, 25);
                b.move_to(key, 0, 25);
                b.run(500);
                assert_eq!(steps_of(&b, k), want, "pair {k} {socd:?}");
            }
            // the up key alone, deep
            let mut b = pair_board(k, socd);
            b.press(U, 1000);
            b.run(1000);
            let alone = steps_in(&mut b, k, 3000)[0];
            // a lighter press of the other one, inside the repeat zone, trims it
            b.press(D, 850);
            b.run(1000);
            let [up, down] = steps_in(&mut b, k, 3000);
            assert!(
                up > 0 && up < alone && down == 0,
                "pair {k}: {up} of {alone}, {down}"
            );
            // equal depths: nothing either way
            b.press(D, 1000);
            b.run(500);
            assert_eq!(steps_in(&mut b, k, 3000), [0, 0], "pair {k}");
            // the other key let go: the first is back at once, spin-up and all
            b.move_to(D, 0, 8);
            let [up, down] = steps_in(&mut b, k, 1000);
            assert!(
                up * 3 + 2 >= alone && down == 0,
                "pair {k}: {up} of {alone}"
            );
        }
        // off: each key runs on its own
        let mut b = pair_board(k, Socd::Off);
        b.press(U, 1000);
        b.press(D, 1000);
        b.run(1000);
        let [up, down] = steps_in(&mut b, k, 2000);
        assert!(up > 2 && up.abs_diff(down) <= 1, "pair {k}: {up} {down}");
    }
}

/// The up key deep and repeating, the down key brought to 850 in `ms`: the steps of each end in the 150 ms after.
fn nudge(k: usize, socd: Socd, ms: u32) -> [usize; 2] {
    let mut b = pair_board(k, socd);
    b.press(U, 1000);
    b.run(1000);
    b.move_to(D, 850, ms);
    steps_in(&mut b, k, 150)
}

#[test]
fn a_fast_opposite_stroke_counts_for_more_and_fades() {
    // the wheel: 40 steps a second, so the short window shows it
    let k = 2;
    let plain = nudge(k, Socd::Depth, 10);
    let fast = nudge(k, Socd::DepthVelocity, 10);
    assert!(
        fast[0] < plain[0] || fast[1] > plain[1],
        "{fast:?} {plain:?}"
    );
    // eased down, there is next to nothing extra
    let slow = nudge(k, Socd::DepthVelocity, 400);
    let slow_plain = nudge(k, Socd::Depth, 400);
    assert!(
        slow[0].abs_diff(slow_plain[0]) <= 1,
        "{slow:?} {slow_plain:?}"
    );
    // once faded it is the depths alone
    let [mut depth, mut both] = [Socd::Depth, Socd::DepthVelocity].map(|socd| {
        let mut b = pair_board(k, socd);
        b.press(U, 1000);
        b.run(1000);
        b.move_to(D, 850, 10);
        b.run(400);
        b
    });
    let (x, y) = (steps_in(&mut depth, k, 3000), steps_in(&mut both, k, 3000));
    assert!(x[0].abs_diff(y[0]) <= 1 && x[1] == y[1], "{x:?} {y:?}");
    // a key alone has no extra weight: a fast press gives what it gave before
    let [x, y] = [Socd::Depth, Socd::DepthVelocity].map(|socd| {
        let mut b = pair_board(k, socd);
        b.move_to(U, 1000, 10);
        steps_in(&mut b, k, 300)
    });
    assert_eq!(x, y);
}

#[test]
fn letting_go_of_both_or_the_winner_is_silent() {
    for k in 0..NUM_KNOBS {
        let mut b = pair_board(k, Socd::DepthVelocity);
        b.press(U, 1000);
        b.press(D, 800);
        b.run(1000);
        let before = steps_of(&b, k);
        // the winner lifts fast while the other stays: no more of its steps
        b.spring(U);
        assert_eq!(steps_in(&mut b, k, 30)[0], 0, "pair {k}");
        b.spring(D);
        b.run(1000);
        assert_eq!(steps_of(&b, k)[0], before[0], "pair {k}");
    }
}

#[test]
fn the_blink_sees_the_net_drive() {
    let k = codes::LED_UP as usize / 2;
    let mut b = pair_board(k, Socd::Depth);
    b.press(U, 700);
    assert_eq!(b.led_held, [700, 0]);
    b.press(D, 700);
    assert_eq!(b.led_held, [1, 1]);
    b.press(D, 900);
    let [up, down] = b.led_held;
    assert!(up == 0 && (700..900).contains(&down), "{down}");
    for t in &mut b.settings.tunes {
        t.socd = Socd::Off;
    }
    b.run(5);
    assert_eq!(b.led_held, [700, 900]);
}

/// A page as the version 1 firmware wrote it, and a tuning from a host that knows nothing of the new fields.
#[test]
fn version_1_settings_still_read() {
    let mut s = KnobSettings::DEFAULT;
    s.tunes[tune::SCROLL].rate = 22;
    s.tunes[tune::SCROLL].socd = Socd::Off;
    s.speeds[3] = 77;
    let v2 = to_page(&s);
    let mut v1 = v2[..8].to_vec();
    v1[4] = 1;
    for t in v2[8..8 + NUM_TUNES * TUNE_LEN].chunks(TUNE_LEN) {
        v1.extend_from_slice(&t[..TUNE_LEN_V1]);
    }
    v1.extend_from_slice(&s.speeds);
    let mut crc = Crc32::new();
    crc.update(&v1);
    v1.extend_from_slice(&crc.finish().to_le_bytes());
    assert_eq!(settings_part(&v1).len(), 8 + NUM_TUNES * TUNE_LEN_V1);
    // as the store reads it back, padded out
    v1.resize(PAGE_LEN, 0xFF);
    let got = from_page(&v1);
    s.tunes[tune::SCROLL].socd = Socd::DepthVelocity;
    assert_eq!(got, s);
    assert_eq!(settings_part(&v2).len(), 8 + NUM_TUNES * TUNE_LEN);

    let mut wire = Request::Set(
        0,
        Tune {
            socd: Socd::Off,
            ..Tune::DEFAULT
        },
    )
    .encode();
    wire[2 + TUNE_LEN_V1..].fill(0);
    assert_eq!(Request::decode(&wire), Ok(Request::Set(0, Tune::DEFAULT)));
}

/// `Knobs::idle` and `Knobs::rest`: with no knob key pressed or held and nothing owed, due, down or being spaced, a
/// step only takes the depths into the history (`Board::run` checks every such step, in every test here). Taps,
/// holds and stabs of every pair, with pauses of every length between them: both kinds of step come up, and a step
/// is never idle while a pulse is down or its gap runs.
#[test]
fn idle_knobs_only_take_the_depths_in() {
    let mut b = Board::new();
    let mut seed = 0xABCD_EF01_2345_6789u64;
    let mut next = |n: u32| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((seed >> 33) as u32) % n
    };
    let mut ran = 0;
    for _ in 0..1500 {
        let key = [U, D, BU, BD, SU, SD, AR, AL][next(8) as usize];
        // down in 1 to 30 ms, to any depth, held 0 to 80 ms, up in 1 to 30 ms, then a pause of 0 to 40 ms
        b.move_to(key, 100 + next(900), 1 + next(30));
        b.run(next(80));
        if next(3) == 0 {
            let other = [U, D, BU, BD, SU, SD, AR, AL][next(8) as usize];
            b.move_to(other, 100 + next(900), 1 + next(20));
            b.run(next(40));
            b.move_to(other, 0, 1 + next(20));
        }
        b.move_to(key, 0, 1 + next(30));
        let pause = next(40);
        b.run(pause);
        ran += pause;
    }
    assert!(b.rests > 3000, "{} of the steps were idle", b.rests);
    assert!(b.rests < ran + 1500 * 40, "and not all of them");
    assert!(!b.reports.is_empty() && !b.wheel.is_empty() && !b.arrows.is_empty());
}
