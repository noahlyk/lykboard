//! Analog knobs: each rule of `knob`, run through the whole chain from depth to consumer presses.

// as in the crate: casts of depths, and asserts that print what was sent
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::assert_is_empty
)]

use steno_common::engine::Engine;
use steno_common::hid::consumer::{
    BRIGHTNESS_DOWN, BRIGHTNESS_UP, VOLUME_DOWN as DOWN, VOLUME_UP as UP,
};
use steno_common::hid::key;
use steno_common::keymap::{Action, Keyboard};
use steno_common::keymaps::Keymap;
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::knob::{KnobInput, KnobOut, Knobs, TUNES, Tune, codes, keep_down, tune};
use steno_common::profile::ProfileSet;
use steno_common::settings::{KNOB_NOISE, KNOB_PULSE_MS, KNOB_ZERO_DEPTH};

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
    tunes: [Tune; 6],
    /// (time, notches) of the wheel and the pan, and (time, usage) of the knobs' key.
    wheel: Vec<(u32, i8)>,
    pan: Vec<(u32, i8)>,
    arrows: Vec<(u32, u8)>,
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
            tunes: TUNES,
            wheel: Vec::new(),
            pan: Vec::new(),
            arrows: Vec::new(),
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
            let out: KnobOut = self
                .knobs
                .step(&input, &self.engine, &self.tunes, shift, self.now);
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
    assert!(Tune { rate: 63, ..c }.validate().is_err());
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
        b.run(100);
        let steps = b.quiet(2000);
        assert_every(&steps, DOWN, every);
        b.move_to(D, 0, 8);
        b.run(100);
        b.all_released();
    }
}

#[test]
fn a_full_release_emits_nothing() {
    // from every phase of the repeat; the lift in this many milliseconds, up to 40 s
    for lift in [1, 8, 60, 400, 2000, 40_000] {
        // a step due while the key is still within the noise margin of its peak goes out
        let margin = lift * u32::from(KNOB_NOISE) / 1000 + 1;
        for phase in (0..70).step_by(if lift > 100 { 7 } else { 1 }) {
            let mut b = Board::new();
            b.press(U, 1000);
            b.run(200 + phase);
            let steps = b.during(|b| {
                b.move_to(U, 0, lift);
                b.run(1000);
            });
            assert!(
                steps.iter().all(|s| s.0 <= margin),
                "lift {lift} phase {phase}: {steps:?}"
            );
        }
    }
}

#[test]
fn a_trembling_hold_keeps_repeating() {
    // 800: 15 * (3 / 4)^2 = 8.4 steps/s
    for (amplitude, period) in [(6, 1), (10, 7), (10, 60), (20, 200)] {
        let mut b = Board::new();
        b.press(U, 800);
        b.run(200);
        let steps = b.during(|b| {
            for t in 0..4000 {
                b.set(
                    U,
                    if (t / period) % 2 == 0 {
                        800
                    } else {
                        800 - amplitude
                    },
                );
                b.run(1);
            }
        });
        assert!(
            (31..=35).contains(&steps.len()),
            "{amplitude}/{period}: {}",
            steps.len()
        );
    }
}

#[test]
fn easing_off_is_silent_then_resumes_slower() {
    let mut b = Board::new();
    assert!(b.engine.running_config(b.keys[U]).unwrap().rapid_trigger);
    b.press(U, 1000);
    b.run(500);
    // rapid trigger alone lets go here
    let easing = b.during(|b| b.move_to(U, 700, 300));
    // (a step due within the first noise margin, 25 ms of this lift, may still go out)
    assert!(easing.iter().all(|s| s.0 <= 26), "{easing:?}");
    assert!(!b.engine.outputs()[b.keys[U]]);
    assert!(b.kb.is_pressed(b.keys[U]));
    let held = b.quiet(2000);
    assert!(held[0].0 >= 100, "settle first: {held:?}");
    assert_every(&held[1..], UP, 267);
    // down again: at once back at the deeper rate
    b.move_to(U, 1000, 30);
    b.run(100);
    assert_every(&b.quiet(1000), UP, 67);
    // into the zero zone: nothing, and no step for coming back to it
    b.move_to(U, 450, 30);
    assert!(b.quiet(3000).is_empty());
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
    b.run(100);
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
    b.run(100);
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
                b.move_to(goes, 0, 8);
                // the fastest the key left could repeat from nothing
                b.run(55);
            });
            assert!(steps.is_empty(), "{up}/{down} phase {phase}: {steps:?}");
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
    b.run(100);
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
        b.run(500);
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
        b.run(100);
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
    assert!((39..=43).contains(&b.wheel.len()), "{}", b.wheel.len());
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
    assert!((19..=22).contains(&downs(&b)), "{}", downs(&b));
}

#[test]
fn reset_forgets_everything() {
    let mut r = Knobs::new();
    let engine = Engine::new(ProfileSet::defaults());
    let mut input = KnobInput::default();
    input.0[0].pressed[0] = Some(0);
    input.hold(codes::VOL_UP, 0, 500);
    assert_eq!(r.step(&input, &engine, &TUNES, false, 0).consumer, UP);
    r.reset();
    assert_eq!(
        r.step(&KnobInput::default(), &engine, &TUNES, false, 1),
        KnobOut::default()
    );
}

#[test]
fn every_end_survives_the_wire() {
    for code in 0..12 {
        let a = Action::Knob(code);
        assert!(a.validate().is_ok());
        assert_eq!(Action::decode(a.encode().unwrap()), Some(a));
    }
    assert!(Action::Knob(12).validate().is_err());
}
