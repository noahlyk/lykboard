//! Rapid trigger state machine.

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

use steno_common::rt::{Edge, KeyState, RtConfig};
use steno_common::settings::{RT, TRAVEL_FULL};

const RT_CFG: RtConfig = RtConfig {
    actuation: 400,
    release_hysteresis: 50,
    rapid_trigger: true,
    rt_press_sensitivity: 60,
    rt_release_sensitivity: 60,
    continuous: false,
    top_deadzone: 0,
    bottom_deadzone: 0,
};
const PLAIN: RtConfig = RtConfig {
    rapid_trigger: false,
    ..RT_CFG
};
/// Continuous rapid trigger with a top dead zone: distances scale as (d - 40) * 1000 / 960.
const CONT: RtConfig = RtConfig {
    continuous: true,
    top_deadzone: 40,
    ..RT_CFG
};
/// Bottom dead zone only: distances scale as d * 1000 / 960.
const BDZ: RtConfig = RtConfig {
    bottom_deadzone: 40,
    ..RT_CFG
};

fn run(cfg: &RtConfig, path: &[u16]) -> Vec<(usize, Edge)> {
    let mut k = KeyState::new();
    path.iter()
        .enumerate()
        .filter_map(|(i, &d)| k.update(cfg, d).map(|e| (i, e)))
        .collect()
}

/// Linear ramp from a to b inclusive in steps of 1.
fn ramp(a: u16, b: u16) -> Vec<u16> {
    if a <= b {
        (a..=b).collect()
    } else {
        (b..=a).rev().collect()
    }
}

#[test]
fn shipped_settings_are_valid() {
    assert_eq!(RT.validate(), Ok(()));
}

#[test]
fn validate_rejects_nonsense() {
    assert!(
        RtConfig {
            rt_press_sensitivity: 0,
            ..RT_CFG
        }
        .validate()
        .is_err()
    );
    assert!(
        RtConfig {
            actuation: 980,
            bottom_deadzone: 40,
            ..RT_CFG
        }
        .validate()
        .is_err()
    );
    assert!(
        RtConfig {
            release_hysteresis: 400,
            ..RT_CFG
        }
        .validate()
        .is_err()
    );
    assert!(
        RtConfig {
            top_deadzone: 360,
            ..RT_CFG
        }
        .validate()
        .is_err()
    );
    assert!(
        RtConfig {
            top_deadzone: 500,
            bottom_deadzone: 500,
            ..RT_CFG
        }
        .validate()
        .is_err()
    );
}

#[test]
fn plain_press_release_thresholds() {
    let mut k = KeyState::new();
    assert_eq!(k.update(&PLAIN, 399), None);
    assert_eq!(k.update(&PLAIN, 400), Some(Edge::Press));
    assert_eq!(k.update(&PLAIN, 360), None, "inside the hysteresis band");
    assert_eq!(k.update(&PLAIN, 351), None);
    assert_eq!(k.update(&PLAIN, 350), Some(Edge::Release));
    assert_eq!(k.update(&PLAIN, 399), None);
    assert_eq!(k.update(&PLAIN, 400), Some(Edge::Press));
}

#[test]
fn rt_press_partial_release_repress() {
    let mut path = ramp(0, 700); // press at 400
    path.extend(ramp(699, 600)); // up 100 from the deepest point: release at 640
    path.extend(ramp(601, 700)); // down again: re-press at 600 + 60
    path.extend(ramp(699, 0)); // all the way up
    let edges = run(&RT_CFG, &path);
    let kinds: Vec<Edge> = edges.iter().map(|e| e.1).collect();
    assert_eq!(
        kinds,
        [Edge::Press, Edge::Release, Edge::Press, Edge::Release]
    );
    assert_eq!(path[edges[0].0], 400);
    assert_eq!(path[edges[1].0], 640);
    assert_eq!(path[edges[2].0], 660);
    assert_eq!(path[edges[3].0], 640);
}

#[test]
fn rt_zone_ends_at_reset_point_then_needs_actuation_again() {
    let mut k = KeyState::new();
    assert_eq!(k.update(&RT_CFG, 450), Some(Edge::Press));
    assert_eq!(
        k.update(&RT_CFG, 380),
        Some(Edge::Release),
        "70 up from 450"
    );
    assert_eq!(
        k.update(&RT_CFG, 345),
        None,
        "left the zone (below 350), already released"
    );
    assert_eq!(
        k.update(&RT_CFG, 380),
        None,
        "a 35 dip below actuation is not a press outside the zone"
    );
    assert_eq!(k.update(&RT_CFG, 399), None);
    assert_eq!(k.update(&RT_CFG, 400), Some(Edge::Press));
}

#[test]
fn rt_release_on_leaving_zone_even_without_sensitivity() {
    let mut k = KeyState::new();
    assert_eq!(k.update(&RT_CFG, 400), Some(Edge::Press));
    // a fast lift that jumps straight below the reset point releases
    assert_eq!(k.update(&RT_CFG, 300), Some(Edge::Release));
    assert!(!k.pressed());
}

#[test]
fn dead_zones_stretch_without_jumps() {
    assert_eq!(CONT.scale(40), 0);
    assert_eq!(CONT.scale(41), 1);
    assert_eq!(CONT.scale(1000), 1000);
    assert_eq!(BDZ.scale(959), 998);
    assert_eq!(BDZ.scale(960), 1000);
    for cfg in [CONT, BDZ, RT] {
        let mut last = 0;
        for d in 0..=TRAVEL_FULL {
            let s = cfg.scale(d);
            assert!(s >= last && s - last <= 2, "jump of {} at {d}", s - last);
            last = s;
        }
    }
}

#[test]
fn continuous_rt_stays_in_zone_until_fully_up() {
    let mut k = KeyState::new();
    assert_eq!(k.update(&CONT, 500), Some(Edge::Press)); // scaled 479
    assert_eq!(k.update(&CONT, 300), Some(Edge::Release)); // 270: 209 up
    assert_eq!(k.update(&CONT, 200), None); // 166, lowest point
    assert_eq!(k.update(&CONT, 256), None); // 225: 59 down
    assert_eq!(
        k.update(&CONT, 257),
        Some(Edge::Press),
        "226: 60 down, far above the non-continuous reset point"
    );
    assert_eq!(
        k.update(&CONT, 30),
        Some(Edge::Release),
        "top dead zone ends the zone"
    );
    assert_eq!(
        k.update(&CONT, 100),
        None,
        "out of the zone: needs actuation again"
    );
    assert_eq!(k.update(&CONT, 400), None); // 375
    assert_eq!(k.update(&CONT, 425), Some(Edge::Press)); // 401
}

#[test]
fn bottom_deadzone_absorbs_bottom_out_noise() {
    let mut k = KeyState::new();
    assert_eq!(k.update(&BDZ, TRAVEL_FULL), Some(Edge::Press));
    for d in [960, 1000, 965, 990, 961] {
        assert_eq!(k.update(&BDZ, d), None, "{d} reads as bottomed out");
    }
    // release at scaled 940 = raw 903
    assert_eq!(k.update(&BDZ, 941), None);
    assert_eq!(k.update(&BDZ, 904), None);
    assert_eq!(k.update(&BDZ, 903), Some(Edge::Release));
}

#[test]
fn edges_alternate_and_match_pressed_state() {
    let mut rng = util::Rng::new(1);
    for cfg in [RT_CFG, PLAIN, CONT, BDZ, RT] {
        let mut k = KeyState::new();
        let mut last = None;
        for _ in 0..20000 {
            let d = rng.range(0, TRAVEL_FULL as i64) as u16;
            if let Some(e) = k.update(&cfg, d) {
                assert_ne!(Some(e), last, "two presses or two releases in a row");
                assert_eq!(k.pressed(), e == Edge::Press);
                last = Some(e);
            }
        }
    }
}

#[test]
fn no_chatter_from_noise_below_the_sensitivity() {
    // Any level, noise with peak-to-peak below min(sensitivities, hysteresis) x usable travel: at most one edge.
    let mut rng = util::Rng::new(77);
    for cfg in [RT_CFG, PLAIN, CONT, BDZ, RT] {
        let min = cfg
            .rt_press_sensitivity
            .min(cfg.rt_release_sensitivity)
            .min(cfg.release_hysteresis) as i64;
        let usable = (TRAVEL_FULL - cfg.top_deadzone - cfg.bottom_deadzone) as i64;
        let p2p = min * usable / TRAVEL_FULL as i64 - 1;
        for level in (0..=TRAVEL_FULL as i64).step_by(7) {
            let mut k = KeyState::new();
            let mut edges = 0;
            for _ in 0..400 {
                let d = (level + rng.range(0, p2p) - p2p / 2).clamp(0, TRAVEL_FULL as i64) as u16;
                if k.update(&cfg, d).is_some() {
                    edges += 1;
                }
            }
            assert!(
                edges <= 1,
                "{edges} edges at level {level} with {p2p} p2p noise"
            );
        }
    }
}

#[test]
fn noisy_slow_press_gives_one_press_and_one_release() {
    let mut rng = util::Rng::new(5);
    for cfg in [RT_CFG, PLAIN] {
        let mut path: Vec<u16> = ramp(0, 1000).into_iter().chain(ramp(1000, 0)).collect();
        for d in &mut path {
            *d = (*d as i64 + rng.range(-20, 20)).clamp(0, 1000) as u16;
        }
        let edges: Vec<Edge> = run(&cfg, &path).into_iter().map(|e| e.1).collect();
        assert_eq!(edges, [Edge::Press, Edge::Release]);
    }
}

#[test]
fn fast_tapping_in_rt_zone() {
    // oscillate between 500 and 600: every 100-unit swing is > 60, so every swing is an edge
    let mut path = ramp(0, 600);
    for _ in 0..10 {
        path.extend(ramp(599, 500));
        path.extend(ramp(501, 600));
    }
    let edges = run(&RT_CFG, &path);
    assert_eq!(edges.len(), 1 + 20);
    // same motion without rapid trigger never leaves the pressed state
    assert_eq!(run(&PLAIN, &path).len(), 1);
}

#[test]
fn scaler_equals_division_for_every_usable_width_and_input() {
    use steno_common::rt::Scaler;
    // every usable width 1..=1000 with the dead zones split a few ways, every input 0..=1000
    for usable in 1..=1000u16 {
        let dz = TRAVEL_FULL - usable;
        for top in [0, dz / 3, dz / 2, dz] {
            let cfg = RtConfig {
                top_deadzone: top,
                bottom_deadzone: dz - top,
                ..RT_CFG
            };
            let s = Scaler::new(&cfg);
            for d in 0..=TRAVEL_FULL {
                assert_eq!(s.apply(d), cfg.scale(d), "usable {usable} top {top} d {d}");
            }
        }
    }
    // random splits
    let mut rng = util::Rng::new(3);
    for _ in 0..2000 {
        let top = rng.range(0, 900) as u16;
        let bottom = rng.range(0, 999 - i64::from(top)) as u16;
        let cfg = RtConfig {
            top_deadzone: top,
            bottom_deadzone: bottom,
            ..RT_CFG
        };
        let s = Scaler::new(&cfg);
        for d in (0..=TRAVEL_FULL).step_by(7) {
            assert_eq!(s.apply(d), cfg.scale(d));
        }
    }
}

#[test]
fn resync_keeps_a_held_key_and_drops_one_outside_the_new_band() {
    let mut k = KeyState::new();
    k.update(&RT_CFG, 500);
    assert!(k.pressed());
    k.resync(&RT_CFG, 500);
    assert!(k.pressed(), "still beyond the release point: stays down");
    let deep = RtConfig {
        actuation: 900,
        release_hysteresis: 50,
        ..RT_CFG
    };
    k.resync(&deep, 500);
    assert!(!k.pressed(), "not beyond the new actuation point");
    // inside the hysteresis band a pressed key stays pressed and a released key stays released
    let mut k = KeyState::new();
    k.resync(&PLAIN, 450);
    assert!(k.pressed());
    k.resync(&PLAIN, 380);
    assert!(k.pressed(), "380 is between release (350) and actuation");
    let mut k = KeyState::new();
    k.resync(&PLAIN, 380);
    assert!(!k.pressed());
}

/// What lets the engine skip a key whose depth stood still (`Engine::process`): a second step on the same depth
/// gives no edge and leaves the state as it is, for every valid configuration, wherever the key is in its travel.
#[test]
fn a_second_step_on_the_same_depth_changes_nothing() {
    let mut seed = 0x1234_5678_9ABC_DEF0u64;
    let mut next = |n: u32| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((seed >> 33) as u32) % n
    };
    let mut tried = 0;
    while tried < 400 {
        let cfg = RtConfig {
            actuation: next(1000) as u16,
            release_hysteresis: 1 + next(400) as u16,
            rapid_trigger: next(2) == 0,
            rt_press_sensitivity: 1 + next(300) as u16,
            rt_release_sensitivity: 1 + next(300) as u16,
            continuous: next(2) == 0,
            top_deadzone: next(200) as u16,
            bottom_deadzone: next(200) as u16,
        };
        if cfg.validate().is_err() {
            continue;
        }
        tried += 1;
        let mut k = KeyState::new();
        let mut d = 0i32;
        for _ in 0..3000 {
            // a walk over the whole travel: small steps, now and then a jump
            d = match next(12) {
                0 => next(u32::from(TRAVEL_FULL) + 1) as i32,
                1..=5 => d + next(40) as i32,
                6..=10 => d - next(40) as i32,
                _ => d,
            }
            .clamp(0, i32::from(TRAVEL_FULL));
            k.update(&cfg, d as u16);
            let after = k;
            assert_eq!(k.update(&cfg, d as u16), None, "{cfg:?} at {d}: {after:?}");
            assert_eq!(k, after, "{cfg:?} at {d}");
            // the engine's form, on the scaled depth
            let s = cfg.scale(d as u16);
            assert_eq!(k.update_scaled(&cfg, s), None);
            assert_eq!(k, after);
        }
    }
}
