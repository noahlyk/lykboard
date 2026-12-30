//! Stick SOCD on the engine (`stick`): in analog WASD mode each stick axis points the way its SOCD rule says while
//! both of its keys are down, and goes as far as the deeper key, so a switch is instant (no dip through the middle).

// Same pedantic opt-outs as common/src/lib.rs.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args
)]

use steno_common::engine::Engine;
use steno_common::extras::{A, D, DEFAULT_WASD_KEYS, Extras, S, W, WasdMap, WasdMode};
use steno_common::gamepad::{TRIGGER_MAX, stick_from_axes, trigger};
use steno_common::keytable::NUM_KEYS;
use steno_common::profile::{ProfileSet, RtMode};
use steno_common::socd::{SocdMode, SocdPair};
use steno_common::stick::{AxisRule, STICK_BAND, StickSocd};

const W_: usize = DEFAULT_WASD_KEYS[W] as usize;
const A_: usize = DEFAULT_WASD_KEYS[A] as usize;
const S_: usize = DEFAULT_WASD_KEYS[S] as usize;
const D_: usize = DEFAULT_WASD_KEYS[D] as usize;

/// Calibrated depths (before the dead zones): touched (past the 3 % top dead zone, short of the 12 % actuation of the
/// gaming slot) and well past actuation.
const TOUCH: u16 = 60;

struct Sim {
    e: Engine,
    depth: [u16; NUM_KEYS],
}

impl Sim {
    /// The gaming slot (rapid trigger on, 12 % actuation, 4 % press and release distances), analog, `stick` and `map`.
    fn new(stick: StickSocd, map: WasdMap) -> Self {
        Self::with(stick, map, |_| {})
    }

    fn with(stick: StickSocd, map: WasdMap, f: impl FnOnce(&mut ProfileSet)) -> Self {
        let mut set = ProfileSet::defaults();
        set.boot_slot = 0;
        set.slots[0].extras = Extras {
            mode: WasdMode::Analog,
            map,
            stick,
            ..Extras::new()
        };
        f(&mut set);
        Self {
            e: Engine::new(set),
            depth: [0; NUM_KEYS],
        }
    }

    fn scan(&mut self, keys: &[(usize, u16)]) {
        for &(k, d) in keys {
            self.depth[k] = d;
        }
        let d = self.depth;
        self.e.process(&d);
    }

    const fn x(&self) -> i16 {
        self.e.gamepad().x
    }

    const fn y(&self) -> i16 {
        self.e.gamepad().y
    }

    /// The stick for one key alone at its scaled depth now, signed.
    fn alone(&self, key: usize, sign: i32) -> i16 {
        stick_from_axes(sign * i32::from(self.e.scaled()[key]), 0).0
    }

    /// `max(scaled A, scaled D)` on the stick: what the magnitude must be while both are past 0.
    fn deeper(&self, a: usize, b: usize) -> i16 {
        let s = self.e.scaled();
        stick_from_axes(i32::from(s[a].max(s[b])), 0).0
    }
}

#[test]
fn the_default_is_last_and_a_slot_saved_before_it_reads_as_auto() {
    assert_eq!(Extras::new().stick, StickSocd::Auto);
    let s = Sim::new(StickSocd::Auto, WasdMap::STICK);
    assert_eq!(s.e.stick_rules(), [AxisRule::LAST; 2]);
}

#[test]
fn a_roll_from_d_to_a_never_dips_at_any_speed() {
    for steps in [1u32, 2, 3, 5, 10, 25, 50, 100, 400] {
        let part = |i: u32| (1000 * i / steps) as u16;
        let mut s = Sim::new(StickSocd::Last, WasdMap::STICK);
        s.scan(&[(D_, 1000)]);
        assert_eq!(s.x(), 32767);
        // A comes down while D goes up, overlapping, in `steps` scans each way
        let mut took = false;
        for i in 0..=steps {
            let a = part(i);
            let d = 1000 - part(i);
            s.scan(&[(A_, a), (D_, d)]);
            let both = s.e.scaled()[A_] > 0 && s.e.scaled()[D_] > 0;
            if both || s.e.scaled()[A_] > 0 {
                assert_eq!(
                    s.x().unsigned_abs(),
                    s.deeper(A_, D_).unsigned_abs(),
                    "steps {steps}, scan {i}: the deeper key's magnitude"
                );
            }
            took |= s.x() < 0;
            if s.x() < 0 {
                assert!(took);
            }
            assert!(
                s.x().unsigned_abs() >= 32767 / 2 || !both,
                "steps {steps}, scan {i}: no dip while both are down ({})",
                s.x()
            );
        }
        assert!(took, "steps {steps}: A took the stick");
        assert_eq!(s.x(), -32767);
        // and back the other way, D taking it from A
        for i in 0..=steps {
            s.scan(&[(D_, part(i)), (A_, 1000 - part(i))]);
            if s.e.scaled()[A_] > 0 && s.e.scaled()[D_] > 0 {
                assert!(
                    s.x().unsigned_abs() >= 32767 / 2,
                    "steps {steps}: {}",
                    s.x()
                );
            }
        }
        assert_eq!(s.x(), 32767);
    }
}

#[test]
fn a_press_switches_at_once_to_full_the_other_way_and_a_touch_does_not() {
    let mut s = Sim::new(StickSocd::Last, WasdMap::STICK);
    s.scan(&[(D_, 1000)]);
    s.scan(&[(A_, TOUCH)]);
    assert!(s.e.scaled()[A_] > 0, "touched A is past the dead zone");
    assert_eq!(
        s.x(),
        32767,
        "brushing A while D is held does not flip the stick"
    );
    s.scan(&[(A_, 300)]);
    assert_eq!(
        s.x(),
        -32767,
        "A pressed: all the way left at once (D's depth)"
    );
    // A's own depth does not matter while D is the deeper one
    s.scan(&[(A_, 500)]);
    assert_eq!(s.x(), -32767);
    // D at 600 now: A at 500 still has the stick, at D's 600
    s.scan(&[(D_, 600)]);
    assert_eq!(s.x(), -s.deeper(A_, D_));
}

#[test]
fn letting_go_of_the_winner_hands_the_stick_back_at_the_other_keys_depth() {
    let mut s = Sim::new(StickSocd::Last, WasdMap::STICK);
    s.scan(&[(D_, 500)]);
    s.scan(&[(A_, 800)]);
    assert_eq!(s.x(), -s.deeper(A_, D_));
    s.scan(&[(A_, 0)]);
    assert_eq!(s.x(), s.alone(D_, 1), "D's own depth in the same scan");
    // the rapid-trigger hand-back: A lifted by its release distance (4 %), still deep, gives D the stick
    s.scan(&[(A_, 900)]);
    assert!(s.x() < 0);
    s.scan(&[(A_, 840)]);
    assert!(s.e.scaled()[A_] > s.e.scaled()[D_]);
    assert_eq!(
        s.x(),
        s.deeper(A_, D_),
        "D has the stick, at the deeper A's depth"
    );
}

#[test]
fn a_rapid_trigger_re_press_takes_the_stick_back() {
    let mut s = Sim::new(StickSocd::Last, WasdMap::STICK);
    s.scan(&[(D_, 1000)]);
    s.scan(&[(A_, 1000)]);
    assert_eq!(s.x(), -32767);
    // D (not the winner) wobbles a little: no new press, nothing changes
    s.scan(&[(D_, 990)]);
    s.scan(&[(D_, 1000)]);
    assert_eq!(s.x(), -32767);
    // D lifted by its release distance and pushed again: a new press, D has it
    s.scan(&[(D_, 900)]);
    assert_eq!(
        s.x(),
        -32767,
        "D let go by rapid trigger is not down: A keeps it"
    );
    s.scan(&[(D_, 1000)]);
    assert_eq!(s.x(), 32767, "re-pressed D takes it");
    // and A the same way
    s.scan(&[(A_, 900)]);
    s.scan(&[(A_, 1000)]);
    assert_eq!(s.x(), -32767);
}

#[test]
fn a_key_rising_past_the_other_takes_the_stick() {
    // rapid trigger off: a key stays down above its 8 % release point, so only depth can move the stick here
    let mut s = Sim::with(StickSocd::Last, WasdMap::STICK, |set| {
        for k in [A_, D_] {
            set.slots[0].keys[k] = set.slots[0].keys[k].with_mode(RtMode::Off);
        }
    });
    s.scan(&[(D_, 300)]);
    s.scan(&[(A_, 600)]);
    assert!(s.x() < 0, "A pressed last");
    // D comes up to A's depth and within the band: no cross yet
    s.scan(&[(D_, 600)]);
    s.scan(&[(D_, 620)]);
    assert!(s.x() < 0, "within the band");
    s.scan(&[(D_, 700)]);
    assert!(s.x() > 0, "D rose past A by more than the band");
    assert_eq!(s.x(), s.deeper(A_, D_));
    // A lifting (still down) is no cross for D, and A being deeper after D lifts is none for A
    s.scan(&[(A_, 500)]);
    assert!(s.x() > 0);
    s.scan(&[(D_, 400)]);
    assert!(s.x() > 0, "D lifted under A: A did not move, D keeps it");
    // A dips back within the band of D and rises past it again: a cross
    s.scan(&[(A_, 410)]);
    s.scan(&[(A_, 600)]);
    assert!(s.x() < 0, "A rose past D");
    // near-equal depths do not flicker
    let mut flips = 0;
    let mut last = s.x() < 0;
    for i in 0..200u16 {
        s.scan(&[(A_, 600 + i % 3), (D_, 600 + (i + 1) % 3 * 5)]);
        if (s.x() < 0) != last {
            flips += 1;
            last = s.x() < 0;
        }
    }
    assert_eq!(flips, 0);
}

#[test]
fn neutral_centres_while_both_are_down() {
    let mut s = Sim::new(StickSocd::Neutral, WasdMap::STICK);
    s.scan(&[(D_, 1000)]);
    s.scan(&[(A_, TOUCH)]);
    assert_eq!(s.x(), 32767, "a touch is not down");
    s.scan(&[(A_, 400)]);
    assert_eq!(s.x(), 0);
    s.scan(&[(A_, 0)]);
    assert_eq!(s.x(), 32767);
    s.scan(&[(A_, 1000), (D_, 0)]);
    assert_eq!(s.x(), -32767);
}

#[test]
fn first_keeps_the_stick_with_the_key_held_first() {
    let mut s = Sim::new(StickSocd::First, WasdMap::STICK);
    s.scan(&[(D_, 800)]);
    s.scan(&[(A_, 1000)]);
    assert_eq!(s.x(), s.deeper(A_, D_), "D was first; magnitude A's 1000");
    assert_eq!(s.x(), 32767);
    // D let go by rapid trigger (lifted 4 %): A has it; D pressed again does not take it back
    s.scan(&[(D_, 700)]);
    assert_eq!(s.x(), -32767);
    s.scan(&[(D_, 1000)]);
    assert_eq!(s.x(), -32767);
    s.scan(&[(A_, 0)]);
    assert_eq!(s.x(), 32767);
}

#[test]
fn depth_gives_the_deeper_key_with_a_band() {
    let mut s = Sim::new(StickSocd::Depth, WasdMap::STICK);
    s.scan(&[(D_, 600)]);
    s.scan(&[(A_, 500)]);
    assert!(s.x() > 0);
    // within the band of D: still D
    s.scan(&[(A_, 615)]);
    assert!(s.e.scaled()[A_] > s.e.scaled()[D_]);
    assert!(u32::from(s.e.scaled()[A_]) <= u32::from(s.e.scaled()[D_]) + u32::from(STICK_BAND));
    assert!(s.x() > 0);
    s.scan(&[(A_, 700)]);
    assert_eq!(s.x(), -s.deeper(A_, D_));
}

#[test]
fn classic_is_the_old_difference() {
    let mut s = Sim::new(StickSocd::Classic, WasdMap::STICK);
    s.scan(&[(D_, 1000), (A_, 1000)]);
    assert_eq!(s.x(), 0, "the sag a roll used to have");
    s.scan(&[(A_, 500)]);
    let sc = s.e.scaled();
    assert_eq!(
        s.x(),
        stick_from_axes(i32::from(sc[D_]) - i32::from(sc[A_]), 0).0
    );
}

#[test]
fn auto_follows_the_slots_socd_pair_and_its_hysteresis() {
    let pair = |mode| {
        move |set: &mut ProfileSet| {
            set.slots[0].socd[0] = SocdPair {
                key_a: D_ as u8,
                key_b: A_ as u8,
                mode,
                hysteresis: 80,
            };
        }
    };
    let s = Sim::with(StickSocd::Auto, WasdMap::STICK, pair(SocdMode::DepthWins));
    assert_eq!(
        s.e.stick_rules(),
        [
            AxisRule {
                mode: StickSocd::Depth,
                band: 80
            },
            AxisRule::LAST
        ],
        "X follows the pair on A/D, Y has none"
    );
    let mut s = Sim::with(StickSocd::Auto, WasdMap::STICK, pair(SocdMode::Neutral));
    s.scan(&[(D_, 1000)]);
    s.scan(&[(A_, 500)]);
    assert_eq!(s.x(), 0, "neutral, from the pair");
    // a rule set on the slot wins over the pair's
    let mut s = Sim::with(StickSocd::Last, WasdMap::STICK, pair(SocdMode::Neutral));
    s.scan(&[(D_, 1000)]);
    s.scan(&[(A_, 500)]);
    assert_eq!(s.x(), -32767);
}

#[test]
fn the_y_axis_has_the_same_rules_and_the_axes_are_independent() {
    let mut s = Sim::new(StickSocd::Last, WasdMap::STICK);
    s.scan(&[(S_, 1000)]);
    assert_eq!(s.y(), 32767);
    s.scan(&[(W_, 400)]);
    assert_eq!(s.y(), -32767, "W pressed last: up, at S's depth");
    s.scan(&[(W_, 0)]);
    assert_eq!(s.y(), 32767);
    // a diagonal stays inside the disc: D and S both held, W pressed over S
    s.scan(&[(D_, 1000), (W_, 1000)]);
    let g = s.e.gamepad();
    assert!(g.x > 0 && g.y < 0 && g.x == -g.y, "{g:?}");
    assert!(i64::from(g.x).pow(2) + i64::from(g.y).pow(2) <= 32767i64.pow(2));
}

#[test]
fn rocket_pairs_a_and_d_only_and_w_s_type() {
    let mut s = Sim::new(StickSocd::Auto, WasdMap::ROCKET);
    s.scan(&[(D_, 1000), (W_, 1000)]);
    assert_eq!((s.x(), s.y()), (32767, 0));
    assert!(s.e.outputs()[W_], "W types");
    s.scan(&[(A_, 300), (S_, 1000)]);
    assert_eq!(
        (s.x(), s.y()),
        (-32767, 0),
        "A switched the steering at once"
    );
    assert!(s.e.outputs()[S_] && !s.e.outputs()[A_] && !s.e.outputs()[D_]);
    s.scan(&[(A_, 0)]);
    assert_eq!(s.x(), 32767);
}

#[test]
fn triggers_are_not_paired() {
    let mut s = Sim::new(StickSocd::Last, WasdMap::RACING);
    s.scan(&[(W_, 1000), (S_, 500)]);
    let g = s.e.gamepad();
    assert_eq!(g.rt, TRIGGER_MAX);
    assert_eq!(
        g.lt,
        trigger(s.e.scaled()[S_]),
        "both triggers at their own depth"
    );
    assert_eq!(g.y, 0, "W and S are not on the stick");
    // A/D are on the stick's X with the rule
    s.scan(&[(D_, 1000)]);
    s.scan(&[(A_, 300)]);
    assert_eq!(s.e.gamepad().x, -32767);
    assert_eq!(s.e.gamepad().rt, TRIGGER_MAX);
}

#[test]
fn a_new_rule_starts_the_axes_afresh_and_a_switch_of_mode_too() {
    let mut s = Sim::new(StickSocd::Last, WasdMap::STICK);
    s.scan(&[(D_, 1000)]);
    s.scan(&[(A_, 400)]);
    assert_eq!(s.x(), -32767);
    // set to depth while both are held: the deeper key (D) has it from the next scan
    s.e.set_stick_socd(0, StickSocd::Depth).unwrap();
    s.scan(&[]);
    assert_eq!(s.x(), 32767);
    assert_eq!(s.e.slot(0).unwrap().extras.stick, StickSocd::Depth);
    // Fn+G twice (Rocket League, then digital): neutral pad; once more, analog again: the keys held count afresh
    s.e.cycle_wasd();
    s.e.cycle_wasd();
    s.scan(&[]);
    assert!(s.e.gamepad().is_neutral());
    s.e.cycle_wasd();
    s.scan(&[]);
    assert_eq!(s.x(), 32767);
    assert!(s.e.set_stick_socd(9, StickSocd::Last).is_err());
}
