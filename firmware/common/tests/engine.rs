//! The per-scan engine: profile application, rapid trigger x SOCD interaction, atomic switching and live edits.

// Same pedantic opt-outs as common/src/lib.rs.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::float_cmp,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::map_unwrap_or,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::redundant_closure_for_method_calls,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self
)]
mod util;

use steno_common::engine::{Engine, KeyTarget};
use steno_common::keytable::NUM_KEYS;
use steno_common::profile::*;
use steno_common::socd::{SocdMode, SocdPair};

const A: usize = 3;
const B: usize = 4;

/// Engine plus the current depth of every key.
struct Sim {
    e: Engine,
    depth: [u16; NUM_KEYS],
}

impl Sim {
    fn new() -> Self {
        Self::with(ProfileSet::defaults())
    }

    fn with(set: ProfileSet) -> Self {
        Self {
            e: Engine::new(set),
            depth: [0; NUM_KEYS],
        }
    }

    /// Sets depths and runs one scan; returns (A out, B out).
    fn step(&mut self, a: u16, b: u16) -> (bool, bool) {
        self.depth[A] = a;
        self.depth[B] = b;
        let d = self.depth;
        let o = self.e.process(&d);
        (o[A], o[B])
    }

    /// Moves key `k` in 1-unit steps to `to`, returning its outputs after each scan.
    fn walk(&mut self, k: usize, to: u16) -> Vec<bool> {
        let mut out = Vec::new();
        while self.depth[k] != to {
            self.depth[k] = if self.depth[k] < to {
                self.depth[k] + 1
            } else {
                self.depth[k] - 1
            };
            let d = self.depth;
            out.push(self.e.process(&d)[k]);
        }
        out
    }

    fn scan(&mut self) -> [bool; NUM_KEYS] {
        let d = self.depth;
        *self.e.process(&d)
    }
}

const fn socd(mode: SocdMode, hysteresis: u16) -> SocdPair {
    SocdPair {
        key_a: A as u8,
        key_b: B as u8,
        mode,
        hysteresis,
    }
}

/// Typing profile with a SOCD pair on keys A and B in slot 1 (active at boot).
fn typing_with(mode: SocdMode, hysteresis: u16) -> Sim {
    let mut s = Sim::new();
    s.e.set_socd(1, 0, socd(mode, hysteresis)).unwrap();
    s
}

#[test]
fn boots_into_the_boot_slot_with_its_parameters() {
    let mut set = ProfileSet::defaults();
    set.boot_slot = 2;
    let e = Engine::new(set);
    assert_eq!(e.active_slot(), 2);
    assert_eq!(*e.running_config(0).unwrap(), KeyParams::steno().to_rt());
    assert!(e.running_config(NUM_KEYS).is_none());
    assert!(e.slot(NUM_SLOTS).is_none());
}

#[test]
fn typing_default_matches_the_old_static_behaviour() {
    use steno_common::rt::KeyState;
    use steno_common::settings::RT;
    let mut s = Sim::new();
    let mut reference = KeyState::new();
    let mut rng = util::Rng::new(5);
    let mut d = 0i64;
    for _ in 0..20_000 {
        d = (d + rng.range(-40, 40)).clamp(0, 1000);
        s.depth[A] = d as u16;
        let out = s.scan()[A];
        reference.update(&RT, d as u16);
        assert_eq!(out, reference.pressed());
    }
}

#[test]
fn profiles_actuate_at_their_own_points() {
    // slot 0 gaming, 1 typing, 2 steno: the actuation point on a clean ramp (scaled by the dead zones)
    let mut press_at = Vec::new();
    for slot in 0..3 {
        let mut set = ProfileSet::defaults();
        set.boot_slot = slot;
        let mut s = Sim::with(set);
        let out = s.walk(A, 1000);
        let first = out
            .iter()
            .position(|&x| x)
            .expect("pressed on the way down") as u16
            + 1;
        press_at.push(first);
    }
    assert!(
        press_at[0] < press_at[1],
        "gaming shallower than typing: {press_at:?}"
    );
    assert!(press_at[1] < press_at[2], "steno deepest: {press_at:?}");
    assert!(press_at[2] > 850, "steno near bottom-out: {press_at:?}");
}

#[test]
fn steno_profile_chord_release_does_not_flutter() {
    let mut set = ProfileSet::defaults();
    set.boot_slot = 2;
    let mut s = Sim::with(set);
    let mut rng = util::Rng::new(11);
    // Press three keys to the bottom, then release them slowly with finger jitter of +-12 per scan.
    for k in [10, 11, 12] {
        s.depth[k] = 1000;
    }
    s.scan();
    assert!(s.e.outputs()[10] && s.e.outputs()[11] && s.e.outputs()[12]);
    for k in [10, 11, 12] {
        let mut edges = 0;
        let mut prev = true;
        let mut level = 1000i64;
        while level > 0 {
            level -= rng.range(0, 6);
            s.depth[k] = (level + rng.range(-12, 12)).clamp(0, 1000) as u16;
            let now = s.scan()[k];
            edges += usize::from(now != prev);
            prev = now;
        }
        assert_eq!(edges, 1, "key {k}: exactly one release, no flutter");
    }
}

#[test]
fn rapid_trigger_per_key_in_gaming() {
    let mut set = ProfileSet::defaults();
    set.boot_slot = 0;
    let mut s = Sim::with(set);
    s.walk(A, 600);
    assert!(s.scan()[A]);
    // lift by more than the release sensitivity (4 % of the usable travel): released while still deep
    s.walk(A, 540);
    assert!(
        !s.scan()[A],
        "rapid trigger released far above the reset point"
    );
    s.walk(A, 600);
    assert!(s.scan()[A], "pressed again without leaving the zone");
}

#[test]
fn last_input_wins_with_rapid_trigger_timing() {
    let mut s = typing_with(SocdMode::LastInputWins, 0);
    // A down deep, then B actuates: B wins, A cancelled although far past actuation.
    s.walk(A, 800);
    assert!(s.scan()[A]);
    s.walk(B, 500);
    assert_eq!(s.step(800, 500), (false, true));
    // B lifts by the rapid trigger release sensitivity: B turns OFF (rapid trigger decides when) and the still-held,
    // still-down A comes back (order decides which).
    s.walk(B, 420);
    assert_eq!(s.step(800, 420), (true, false));
    // B pressed again by rapid trigger (a new input): B wins again.
    s.walk(B, 500);
    assert_eq!(s.step(800, 500), (false, true));
}

#[test]
fn a_cancelled_key_that_rapid_trigger_released_does_not_come_back() {
    let mut s = typing_with(SocdMode::LastInputWins, 0);
    s.walk(A, 800);
    s.walk(B, 700);
    assert_eq!(s.step(800, 700), (false, true));
    // while suppressed, A rises 100 units: its own rapid trigger releases it (the suppressed key keeps tracking)
    s.walk(A, 700);
    assert_eq!(s.step(700, 700), (false, true));
    // now B goes up fully: A is up in the rapid trigger sense, so nothing is active
    s.walk(B, 0);
    assert_eq!(s.step(700, 0), (false, false));
    // A moves down again by the press sensitivity: A comes on
    s.walk(A, 800);
    assert_eq!(s.step(800, 0), (true, false));
}

#[test]
fn depth_wins_follows_depth_while_both_are_down() {
    let mut s = typing_with(SocdMode::DepthWins, 40);
    s.walk(A, 600);
    assert!(s.scan()[A]);
    s.walk(B, 450);
    assert_eq!(s.step(600, 450), (true, false));
    // B passes A but within the band: A stays
    s.walk(B, 630);
    assert_eq!(s.step(600, 630), (true, false));
    // beyond the band: B takes over
    s.walk(B, 700);
    assert_eq!(s.step(600, 700), (false, true));
    // A deeper again, inside the band (30 raw = 32 scaled): B stays; beyond it (60 raw = 65 scaled): A
    s.walk(A, 730);
    assert_eq!(s.step(730, 700), (false, true));
    s.walk(A, 760);
    assert_eq!(s.step(760, 700), (true, false));
}

#[test]
fn depth_wins_flip_point() {
    let mut s = typing_with(SocdMode::DepthWins, 40);
    s.depth[A] = 600;
    s.depth[B] = 600;
    // both down in the same scan, equal depth: A (tie)
    assert!(s.scan()[A]);
    // B a bit deeper (scaled depths differ a little from raw ones: dead zones stretch the travel the same way
    // for both keys, so compare through the scaled values)
    let scaled = |d: u16| s.e.running_config(A).unwrap().scale(d);
    let (a, b) = (600u16, 600 + 41 * 1000 / 920 + 1);
    assert!(scaled(b) - scaled(a) > 40);
    assert_eq!(s.step(a, b), (false, true));
    assert_eq!(
        s.step(a, 600 + 30),
        (false, true),
        "back inside the band: B stays"
    );
}

#[test]
fn neutral_and_first_input_wins() {
    let mut s = typing_with(SocdMode::Neutral, 0);
    s.walk(A, 700);
    s.walk(B, 700);
    assert_eq!(s.step(700, 700), (false, false));
    s.walk(B, 0);
    assert_eq!(s.step(700, 0), (true, false));

    let mut s = typing_with(SocdMode::FirstInputWins, 0);
    s.walk(A, 600);
    s.walk(B, 900);
    assert_eq!(
        s.step(600, 900),
        (true, false),
        "A first, B deeper and later: A"
    );
    s.walk(A, 0);
    assert_eq!(s.step(0, 900), (false, true));
}

#[test]
fn only_listed_pairs_are_touched_and_off_is_the_default() {
    let mut s = Sim::new();
    // everything down at once with no SOCD configured: all outputs follow rapid trigger
    s.depth.fill(800);
    assert!(s.scan().iter().all(|&x| x));
    s.e.set_socd(1, 0, socd(SocdMode::Neutral, 0)).unwrap();
    let out = s.scan();
    assert!(!out[A] && !out[B], "the pair is cancelled");
    assert!(
        out.iter().enumerate().all(|(k, &x)| x || k == A || k == B),
        "every other key unaffected"
    );
}

#[test]
fn actuated_is_each_key_by_its_own_thresholds_before_socd() {
    let mut s = Sim::new();
    s.e.set_socd(1, 0, socd(SocdMode::Neutral, 0)).unwrap();
    s.scan();
    s.depth.fill(800);
    let out = s.scan();
    assert!(!out[A] && !out[B], "the pair is cancelled");
    // the range learner hears that both keys actuated (SOCD only picked what goes out)
    assert!(s.e.actuated(A) && s.e.actuated(B));
    assert_eq!(s.e.actuation(A), KeyParams::typing().to_rt().actuation);
    s.depth.fill(0);
    s.scan();
    assert!(!s.e.actuated(A));
}

#[test]
fn activation_is_deferred_to_the_next_scan_and_ram_only() {
    let mut s = Sim::new();
    s.walk(A, 500);
    assert!(s.scan()[A]);
    assert_eq!(s.e.activate(2), Ok(()));
    assert_eq!(s.e.active_slot(), 2, "reported at once");
    assert_eq!(
        *s.e.running_config(A).unwrap(),
        KeyParams::typing().to_rt(),
        "the running configuration has not changed yet"
    );
    s.scan();
    assert_eq!(*s.e.running_config(B).unwrap(), KeyParams::steno().to_rt());
    assert_eq!(
        *s.e.running_config(A).unwrap(),
        KeyParams::typing().to_rt(),
        "a key held through the switch keeps what it went down with"
    );
    assert!(s.e.held_over(A) && !s.e.held_over(B));
    s.walk(A, 0);
    s.scan();
    assert_eq!(
        *s.e.running_config(A).unwrap(),
        KeyParams::steno().to_rt(),
        "up: the new slot's"
    );
    assert!(!s.e.held_over(A));
    assert_eq!(s.e.activate(NUM_SLOTS), Err(ProfileError::BadSlot));
    assert_eq!(s.e.active_slot(), 2, "a refused activation changes nothing");
}

/// keymux's rule for a key held through a layer change (it keeps the action it latched, until it is let go), for
/// the thresholds: a key down when the slot changes is judged by the slot it went down in until it is up again, so
/// a switch never releases a held key or presses it a second time.
#[test]
fn a_key_held_through_a_switch_keeps_its_thresholds_until_it_is_up() {
    let mut s = Sim::new();
    // typing: key A at 500 is pressed. Gaming has a lower release point (80): held, on typing's 350
    s.walk(A, 500);
    assert!(s.scan()[A]);
    s.e.activate(0).unwrap();
    assert!(
        s.scan()[A],
        "held through the switch, no release/press glitch"
    );
    // steno: actuation 900, a key at 500 would not be pressed there: still held, it went down in typing
    s.e.activate(2).unwrap();
    assert!(s.scan()[A]);
    assert!(s.e.held_over(A));
    // let go at typing's release point (35 %, 350 after the dead zones), not before
    let out = s.walk(A, 300);
    let up = out
        .iter()
        .position(|&o| !o)
        .expect("released on the way up");
    assert!(out[up..].iter().all(|&o| !o), "released once: {out:?}");
    // typing's rapid trigger (6 % up from the deepest point), not steno's 85 % release point
    let released_at = 499 - up as u16;
    assert!(
        (430..=460).contains(&released_at),
        "typing's rapid trigger: {released_at}"
    );
    // up again and below steno's release point: steno's thresholds from now on
    s.walk(A, 0);
    assert!(!s.e.held_over(A));
    assert_eq!(*s.e.running_config(A).unwrap(), KeyParams::steno().to_rt());
    // a key pressed in steno is read by steno's thresholds
    assert!(!s.walk(B, 850).contains(&true), "steno's 90 %");
    assert!(s.walk(B, 1000).contains(&true));
    s.e.activate(1).unwrap();
    assert!(s.scan()[B], "typing: still held");
}

/// A light press in gaming (12 %) through a switch to typing (40 % actuation, 35 % release): neither let go at the
/// switch nor pressed again when it goes on past 40 %, and nothing on the way up.
#[test]
fn a_light_press_held_into_a_deeper_profile_is_one_press() {
    let mut s = Sim::new();
    s.e.activate(0).unwrap();
    s.scan();
    let mut out = s.walk(A, 250);
    s.e.activate(1).unwrap();
    out.extend(s.walk(A, 700));
    out.extend(s.walk(A, 0));
    let edges = out.windows(2).filter(|w| w[0] != w[1]).count();
    assert_eq!(edges, 2, "one press, one release");
    assert!(!s.e.held_over(A));
    assert_eq!(
        s.e.running_config(A).unwrap().actuation,
        400,
        "typing's now"
    );
}

/// A key that was released under the old slot's thresholds and sits between the new slot's release and actuation
/// points (gaming's 8 % and 12 %) keeps waiting: the new thresholds would press it on its way up.
#[test]
fn a_held_over_key_on_its_way_up_is_not_pressed_by_the_new_thresholds() {
    let mut s = Sim::new();
    s.walk(A, 600);
    s.e.activate(0).unwrap();
    s.scan();
    let out = s.walk(A, 110);
    assert_eq!(
        out.windows(2).filter(|w| w[0] != w[1]).count(),
        1,
        "released once"
    );
    for _ in 0..5 {
        assert!(!s.scan()[A]);
    }
    assert!(s.e.held_over(A), "not above gaming's release point yet");
    assert!(!s.walk(A, 0).contains(&true));
    assert!(!s.e.held_over(A));
    assert!(s.walk(A, 200).contains(&true), "gaming's 12 % now");
}

#[test]
fn no_stale_rapid_trigger_extreme_survives_a_switch() {
    let mut s = Sim::new();
    s.walk(A, 900); // typing: deepest point 900
    s.e.activate(0).unwrap();
    // gaming: the zone starts at the switch, from the current depth. A 20-unit lift must not release (4 %) ...
    s.walk(A, 880);
    assert!(s.scan()[A]);
    // ... and a lift by more than the sensitivity does
    s.walk(A, 800);
    assert!(!s.scan()[A]);
}

#[test]
fn live_edits_to_the_active_slot_apply_at_the_next_scan() {
    let mut s = Sim::new();
    s.walk(A, 300);
    assert!(!s.scan()[A], "below typing actuation (40 %)");
    let n =
        s.e.set_key_params(
            1,
            field::ACTUATION | field::RELEASE_POINT,
            KeyTarget::List(&[A, B]),
            &KeyParams {
                actuation: 200,
                release_point: 150,
                ..KeyParams::typing()
            },
        )
        .unwrap();
    assert_eq!(n, 2);
    assert_eq!(
        s.e.running_config(A).unwrap().actuation,
        400,
        "still the old configuration before the next scan"
    );
    assert!(s.scan()[A], "pressed with the new, lower actuation point");
    // an edit to another slot does not touch the running configuration
    s.e.set_key_params(2, field::ALL, KeyTarget::All, &KeyParams::gaming())
        .unwrap();
    assert_eq!(s.e.running_config(A).unwrap().actuation, 200);
}

#[test]
fn group_targets() {
    let mut e = Engine::new(ProfileSet::defaults());
    let p = KeyParams {
        actuation: 700,
        release_point: 600,
        ..KeyParams::typing()
    };
    let m = field::ACTUATION | field::RELEASE_POINT;
    assert_eq!(e.set_key_params(3, m, KeyTarget::One(7), &p), Ok(1));
    assert_eq!(e.slot(3).unwrap().keys[7].actuation, 700);
    assert_eq!(e.slot(3).unwrap().keys[8].actuation, 500, "the raw default");
    assert_eq!(e.set_key_params(3, m, KeyTarget::All, &p), Ok(NUM_KEYS));
    assert!(e.slot(3).unwrap().keys.iter().all(|k| k.actuation == 700));
    assert_eq!(
        e.set_key_params(3, m, KeyTarget::One(NUM_KEYS), &p),
        Err(ProfileError::BadKey(NUM_KEYS))
    );
    assert_eq!(
        e.set_key_params(NUM_SLOTS, m, KeyTarget::All, &p),
        Err(ProfileError::BadSlot)
    );
}

#[test]
fn a_refused_edit_changes_nothing() {
    let mut s = Sim::new();
    let before = *s.e.slot(1).unwrap();
    let bad = KeyParams {
        actuation: 5000,
        ..KeyParams::typing()
    };
    assert!(
        s.e.set_key_params(1, field::ACTUATION, KeyTarget::All, &bad)
            .is_err()
    );
    assert!(s.e.set_socd(1, 0, socd(SocdMode::Neutral, 5000)).is_err());
    assert!(s.e.set_socd(1, 99, socd(SocdMode::Neutral, 0)).is_err());
    assert_eq!(*s.e.slot(1).unwrap(), before);
    s.scan();
    assert_eq!(*s.e.running_config(0).unwrap(), KeyParams::typing().to_rt());
}

#[test]
fn load_defaults_resets_one_slot_including_socd() {
    let mut s = typing_with(SocdMode::Neutral, 0);
    s.e.set_key_params(
        1,
        field::ACTUATION,
        KeyTarget::All,
        &KeyParams {
            actuation: 500,
            ..KeyParams::typing()
        },
    )
    .unwrap();
    s.e.set_key_params(
        0,
        field::ACTUATION,
        KeyTarget::All,
        &KeyParams {
            actuation: 150,
            ..KeyParams::gaming()
        },
    )
    .unwrap();
    s.e.load_defaults(1).unwrap();
    assert_eq!(*s.e.slot(1).unwrap(), Profile::default_for_slot(1));
    assert_ne!(*s.e.slot(0).unwrap(), Profile::default_for_slot(0));
    s.walk(A, 700);
    s.walk(B, 700);
    assert_eq!(
        s.step(700, 700),
        (true, true),
        "SOCD gone with the defaults"
    );
    assert_eq!(s.e.load_defaults(NUM_SLOTS), Err(ProfileError::BadSlot));
}

#[test]
fn socd_change_while_both_keys_are_held_takes_over_cleanly() {
    let mut s = typing_with(SocdMode::Off, 0);
    s.walk(A, 700);
    s.walk(B, 700);
    assert_eq!(s.step(700, 700), (true, true));
    s.e.set_socd(1, 0, socd(SocdMode::LastInputWins, 0))
        .unwrap();
    let (a, b) = s.step(700, 700);
    assert!(!(a && b), "never both once SOCD is on");
    assert!(a || b);
}

#[test]
fn random_play_never_outputs_both_keys_of_an_active_pair() {
    let mut rng = util::Rng::new(0xBEEF);
    for mode in [
        SocdMode::Neutral,
        SocdMode::LastInputWins,
        SocdMode::FirstInputWins,
        SocdMode::DepthWins,
    ] {
        let mut e = Engine::new(ProfileSet::defaults());
        for slot in 0..NUM_SLOTS {
            e.set_socd(slot, 0, socd(mode, 20)).unwrap();
            e.set_socd(
                slot,
                1,
                SocdPair {
                    key_a: 30,
                    key_b: 31,
                    mode,
                    hysteresis: 0,
                },
            )
            .unwrap();
        }
        let mut depth = [0u16; NUM_KEYS];
        for i in 0..30_000 {
            for k in [A, B, 30, 31, 40] {
                let d = i64::from(depth[k]) + rng.range(-60, 60);
                depth[k] = d.clamp(0, 1000) as u16;
            }
            if rng.range(0, 499) == 0 {
                e.activate(rng.range(0, NUM_SLOTS as i64 - 1) as usize)
                    .unwrap();
            }
            if rng.range(0, 700) == 0 {
                let p = KeyParams {
                    rt_press: rng.range(1, 200) as u16,
                    ..KeyParams::typing()
                };
                e.set_key_params(
                    rng.range(0, 3) as usize,
                    field::RT_PRESS,
                    KeyTarget::All,
                    &p,
                )
                .unwrap();
            }
            let out = *e.process(&depth);
            assert!(!(out[A] && out[B]), "{mode:?} scan {i}: both of pair 0");
            assert!(!(out[30] && out[31]), "{mode:?} scan {i}: both of pair 1");
        }
    }
}

/// What a reader of the engine can see.
fn shown(e: &Engine) -> String {
    let keys: Vec<_> = (0..NUM_KEYS)
        .map(|i| {
            (
                e.outputs()[i],
                e.scaled()[i],
                e.actuated(i),
                e.actuation(i),
                e.rt_active(i),
                e.held_over(i),
                e.above_release(i),
                *e.running_config(i).unwrap(),
            )
        })
        .collect();
    format!(
        "{keys:?} {:?} {:?} {:?} {:?} {:?} {:?} {}",
        e.gamepad(),
        e.taps(),
        e.wasd_mode(),
        e.moved(),
        e.scaled_moved(),
        e.settled(),
        e.active_slot()
    )
}

/// `process` only looks at the keys whose depth moved, when rapid trigger alone decides the outputs. An engine that
/// looks at every key every scan (`forget_depths`) shows the same at every scan: through presses and releases, keys
/// that stand still at any depth, switches with keys held, edits, SOCD pairs, analog WASD, the auto rapid trigger
/// mask, the wireless confirm scan and the noise floor coming and going.
#[test]
fn skipping_keys_whose_depth_stood_still_changes_nothing() {
    use steno_common::noisefloor::NoiseFloor;
    let mut seed = 0xFEED_F00D_1234_5678u64;
    let mut next = |n: u32| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((seed >> 33) as u32) % n
    };
    let (mut a, mut b) = (
        Engine::new(ProfileSet::defaults()),
        Engine::new(ProfileSet::defaults()),
    );
    let mut depth = [0u16; NUM_KEYS];
    // where each key is going, and how fast
    let mut target = [0u16; NUM_KEYS];
    let mut skipped_any = false;
    for scan in 0..200_000u32 {
        if next(40) == 0 {
            let k = next(NUM_KEYS as u32) as usize;
            target[k] = match next(4) {
                0 => 0,
                1 => 1000,
                _ => next(1001) as u16,
            };
        }
        for k in 0..NUM_KEYS {
            let step = 5 + (k as u16 % 7) * 9;
            depth[k] = if depth[k] < target[k] {
                (depth[k] + step).min(target[k])
            } else {
                depth[k].saturating_sub(step).max(target[k])
            };
        }
        if next(900) == 0 {
            let what = next(9);
            let n = next(u32::MAX);
            for e in [&mut a, &mut b] {
                let slot = e.active_slot();
                match what {
                    0 => e.activate((n % 4) as usize).unwrap(),
                    1 => {
                        let p = KeyParams {
                            actuation: 150 + (n % 600) as u16,
                            release_point: 60 + (n % 80) as u16,
                            ..KeyParams::typing()
                        };
                        let target = if n & 1 == 0 {
                            KeyTarget::All
                        } else {
                            KeyTarget::One((n >> 8) as usize % NUM_KEYS)
                        };
                        e.set_key_params(slot, field::ACTUATION | field::RELEASE_POINT, target, &p)
                            .unwrap();
                    }
                    2 => {
                        let pair = SocdPair {
                            key_a: A as u8,
                            key_b: B as u8,
                            mode: SocdMode::ALL[(n % 5) as usize],
                            hysteresis: 30,
                        };
                        e.set_socd(slot, 0, pair).unwrap();
                    }
                    3 => {
                        e.cycle_wasd();
                    }
                    4 => {
                        let allow: [bool; NUM_KEYS] =
                            core::array::from_fn(|i| (n >> (i % 31)) & 1 == 0);
                        e.set_rt_allow(&allow);
                    }
                    5 => e.set_confirm(n & 1 == 0),
                    6 => e.set_noise_floor((n & 1 == 0).then(|| {
                        use steno_common::calib::{CalPage, Calibration, KeyCal};
                        let keys = core::array::from_fn(|i| KeyCal {
                            rest: 2000,
                            bottom: 2900,
                            noise: (n as u16 >> (i % 5)) % 90,
                            noise_bottom: 20,
                        });
                        NoiseFloor::from_calibration(&Calibration::from_page(&CalPage {
                            keys,
                            radio: true,
                        }))
                    })),
                    7 => e.load_defaults(slot).unwrap(),
                    _ => {
                        let p = KeyParams {
                            rapid_trigger: n & 1 == 0,
                            rt_auto: n & 2 == 0,
                            tune: slot == GAMING_SLOT && n & 4 == 0,
                            ..KeyParams::gaming()
                        };
                        e.set_key_params(
                            slot,
                            field::RAPID_TRIGGER | field::TUNE,
                            KeyTarget::All,
                            &p,
                        )
                        .unwrap();
                    }
                }
            }
        }
        b.forget_depths();
        let (oa, ob) = (*a.process(&depth), *b.process(&depth));
        assert_eq!(oa, ob, "scan {scan}");
        assert_eq!(shown(&a), shown(&b), "scan {scan}");
        skipped_any |= !a.scaled_moved() && depth.iter().any(|&d| d > 0 && d < 1000);
    }
    assert!(skipped_any, "keys stood still part way down");
}

/// `moved` is about what the scan's later stages read: a key edge, a switch or an edit applied. Depths that only move
/// are `scaled_moved`, and nothing moves on a scan with the depths of the scan before.
#[test]
fn moved_says_when_the_outputs_must_be_read_again() {
    let mut s = Sim::new();
    s.step(0, 0);
    s.step(0, 0);
    assert!(!s.e.moved() && !s.e.scaled_moved());
    // on its way down, short of the actuation point: only the depth
    s.step(200, 0);
    assert!(!s.e.moved() && s.e.scaled_moved());
    s.step(200, 0);
    assert!(!s.e.moved() && !s.e.scaled_moved());
    // inside the top dead zone the scaled depth stays 0: nothing at all
    s.step(200, 10);
    s.step(200, 20);
    assert!(!s.e.moved() && !s.e.scaled_moved());
    // the press
    s.step(900, 20);
    assert!(s.e.moved());
    s.step(900, 20);
    assert!(!s.e.moved() && !s.e.scaled_moved());
    // an edit of the active slot and a switch are applied by the next scan, which says so
    let p = KeyParams::typing();
    let slot = s.e.active_slot();
    s.e.set_key_params(slot, field::ALL, KeyTarget::All, &p)
        .unwrap();
    s.step(900, 20);
    assert!(s.e.moved());
    s.step(900, 20);
    assert!(!s.e.moved());
    s.e.activate((slot + 1) % NUM_SLOTS).unwrap();
    s.step(900, 20);
    assert!(s.e.moved());
    // the key held over the switch is retried every scan and takes the new slot's thresholds once it is up: only
    // that scan moves
    s.step(900, 20);
    assert!(!s.e.moved() && !s.e.settled());
    s.step(0, 20);
    assert!(s.e.moved());
    s.step(0, 20);
    assert!(s.e.moved() || s.e.settled());
    s.step(0, 20);
    assert!(!s.e.moved() && s.e.settled());
}
