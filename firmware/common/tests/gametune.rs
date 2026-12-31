//! Game keys tuned to their own noise (`gametune`): what the thresholds are, when the present ones stay, that the mark
//! is the gaming slot's alone and survives the page, and that changing it never presses a key. Long runs on simulated
//! noise: `common/examples/gametune_sim.rs`.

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
    clippy::unused_self,
    clippy::suboptimal_flops,
    clippy::missing_const_for_fn
)]

#[path = "util/gauss.rs"]
mod gauss;

use steno_common::calib::{CalPage, Calibration, KeyCal};
use steno_common::engine::{Engine, KeyTarget};
use steno_common::frontend::Frontend;
use steno_common::gametune::{
    ACT_FLOOR, HYST_MULT, MAX_REST_NOISE, STEP_MULT, Verdict, magnet_mm100, tune, unscaled,
    unscaled_step,
};
use steno_common::keytable::NUM_KEYS;
use steno_common::noisefloor::NoiseFloor;
use steno_common::profile::{
    GAMING_SLOT, HEADER_LEN, KEY_PARAMS_LEN, KeyParams, NUM_SLOTS, PAGE_BYTES, PAGE_LEN,
    ProfileSet, SLOT_LEN, TYPING_SLOT, field,
};
use steno_common::rt::RtConfig;

const K: usize = 20;
const MARKED: KeyParams = KeyParams {
    tune: true,
    ..KeyParams::gaming()
};

fn calibration(noise: u16, held: u16) -> Calibration {
    Calibration::from_page(&CalPage {
        keys: [KeyCal {
            rest: 2100,
            bottom: 600,
            noise,
            noise_bottom: held,
        }; NUM_KEYS],
        radio: false,
    })
}

fn gaming(noise: u16, held: u16) -> Engine {
    let mut set = ProfileSet::defaults();
    set.boot_slot = GAMING_SLOT as u8;
    let mut e = Engine::new(set);
    e.set_noise_floor(Some(NoiseFloor::from_calibration(&calibration(
        noise, held,
    ))));
    e.process(&[0; NUM_KEYS]);
    e
}

fn mark(e: &mut Engine, on: bool) {
    let p = KeyParams { tune: on, ..MARKED };
    e.set_key_params(GAMING_SLOT, field::TUNE, KeyTarget::All, &p)
        .unwrap();
}

fn at(depth: u16) -> [u16; NUM_KEYS] {
    let mut d = [0; NUM_KEYS];
    d[K] = depth;
    d
}

fn present(noise: u16) -> RtConfig {
    NoiseFloor::raise(noise, KeyParams::gaming().to_rt())
}

#[test]
fn only_ever_lower_and_never_inside_the_noise() {
    for rest in 0..=80u16 {
        for held in 0..=80u16 {
            let p = present(rest);
            let (c, verdict) = tune(rest, held, &p);
            assert_eq!(verdict == Verdict::Lowered, c.actuation < p.actuation);
            assert!(c.actuation <= p.actuation);
            assert!(c.rt_press_sensitivity <= p.rt_press_sensitivity);
            assert!(c.rt_release_sensitivity <= p.rt_release_sensitivity);
            assert_eq!(
                (c.top_deadzone, c.bottom_deadzone),
                (p.top_deadzone, p.bottom_deadzone)
            );
            if rest == 0 || rest > MAX_REST_NOISE {
                assert_eq!(c, p);
                continue;
            }
            if verdict == Verdict::Lowered {
                let act = u32::from(unscaled(&c, c.actuation));
                assert!(act >= ACT_FLOOR && act > 3 * u32::from(rest));
                let zone_end = c.actuation - c.release_hysteresis;
                assert!(zone_end >= 1, "a key that is up leaves the zone");
                let hyst = u32::from(unscaled_step(&c, c.release_hysteresis));
                assert!(hyst >= HYST_MULT * u32::from(rest));
            }
            if held == 0 {
                assert_eq!(c.rt_release_sensitivity, p.rt_release_sensitivity);
            } else if c.rt_release_sensitivity < p.rt_release_sensitivity {
                let step = u32::from(unscaled_step(&c, c.rt_release_sensitivity));
                assert!(step >= STEP_MULT * u32::from(rest.max(held)));
            }
        }
    }
}

#[test]
fn the_numbers_for_a_key_like_the_boards() {
    // 20 LSB of 1,500: 14 thousandths
    let p = present(14);
    let (c, _) = tune(14, 17, &p);
    assert_eq!(unscaled(&p, p.actuation), 143, "0.50 mm");
    assert_eq!(unscaled(&c, c.actuation), 63, "0.22 mm");
    assert_eq!(c.rt_release_sensitivity, p.rt_release_sensitivity);
    // a quiet key gets shorter steps too, once its held-down noise is known
    let (quiet, _) = tune(4, 5, &present(4));
    assert!(quiet.rt_release_sensitivity < present(4).rt_release_sensitivity);
}

#[test]
fn a_key_without_rapid_trigger_keeps_its_thresholds() {
    let p = RtConfig {
        rapid_trigger: false,
        ..present(14)
    };
    assert_eq!(tune(14, 17, &p), (p, Verdict::NoRapidTrigger));
}

#[test]
fn off_by_default_and_back_to_exactly_the_present_values() {
    let mut e = gaming(20, 25);
    let before = *e.running_config(K).unwrap();
    assert_eq!(before.actuation, 120);
    mark(&mut e, true);
    e.process(&at(0));
    assert!(e.running_config(K).unwrap().actuation < 60);
    assert_eq!(e.slot(GAMING_SLOT).unwrap().keys[K].actuation, 120);
    mark(&mut e, false);
    e.process(&at(0));
    assert_eq!(*e.running_config(K).unwrap(), before);
}

#[test]
fn the_other_slots_are_not_tuned() {
    let mut e = gaming(20, 25);
    let refused = e.set_key_params(TYPING_SLOT, field::TUNE, KeyTarget::All, &MARKED);
    assert!(refused.is_err());
    mark(&mut e, true);
    e.activate(TYPING_SLOT).unwrap();
    e.process(&at(0));
    assert_eq!(e.running_config(K).unwrap().actuation, 400);
}

#[test]
fn an_unmeasured_noise_or_the_radio_keeps_the_present_values() {
    for (noise, tuning) in [(0, true), (20, false)] {
        let mut e = gaming(noise, 0);
        let before = *e.running_config(K).unwrap();
        let floor = NoiseFloor::from_calibration(&calibration(noise, 0)).with_tuning(tuning);
        e.set_noise_floor(Some(floor));
        mark(&mut e, true);
        e.process(&at(0));
        assert_eq!(*e.running_config(K).unwrap(), before);
    }
}

/// A finger rests on the key between the tuned actuation point and the present one while the mark goes on, while the
/// slot is entered, and while the calibration changes: nothing is typed until the key has been up.
#[test]
fn a_change_never_presses_a_key_a_finger_rests_on() {
    let mut e = gaming(20, 25);
    let rested = at(100);
    assert!(!e.process(&rested)[K]);
    mark(&mut e, true);
    for _ in 0..10 {
        assert!(!e.process(&rested)[K], "the mark went on");
    }
    e.process(&at(0));
    assert!(e.process(&rested)[K], "tuned once it has been up");
    e.process(&at(0));

    e.activate(TYPING_SLOT).unwrap();
    e.process(&rested);
    e.activate(GAMING_SLOT).unwrap();
    for _ in 0..10 {
        assert!(!e.process(&rested)[K], "the slot was entered");
    }
    e.process(&at(0));

    e.set_noise_floor(None);
    e.process(&at(0));
    assert!(!e.process(&rested)[K]);
    e.set_noise_floor(Some(NoiseFloor::from_calibration(&calibration(20, 25))));
    for _ in 0..10 {
        assert!(!e.process(&rested)[K], "a calibration was stored");
    }
}

/// The key's binding stops and starts wanting rapid trigger (a layer): its thresholds follow, at rest only.
#[test]
fn rapid_trigger_auto_takes_the_tuning_with_it() {
    let mut e = gaming(20, 25);
    mark(&mut e, true);
    e.process(&at(0));
    e.set_rt_allow(&[false; NUM_KEYS]);
    e.process(&at(0));
    assert_eq!(e.running_config(K).unwrap().actuation, 120);
    assert!(!e.rt_active(K));
    e.process(&at(100));
    e.set_rt_allow(&[true; NUM_KEYS]);
    assert!(!e.process(&at(100))[K]);
    e.process(&at(0));
    assert!(e.rt_active(K) && e.running_config(K).unwrap().actuation < 60);
}

/// The gaming profile is entered from typing with a finger resting on a tuned key: until it is up the key runs on
/// gaming's plain thresholds, not on typing's (40 % down).
#[test]
fn a_finger_resting_on_entry_gets_the_plain_gaming_thresholds() {
    for rested in [50, 80, 100, 130] {
        let (mut e, mut plain) = (gaming(20, 25), gaming(20, 25));
        mark(&mut e, true);
        for e in [&mut e, &mut plain] {
            e.activate(TYPING_SLOT).unwrap();
            e.process(&at(0));
            e.process(&at(rested));
            e.activate(GAMING_SLOT).unwrap();
        }
        for d in [rested, rested + 5, 140, 200, 150, 160, 220, 130] {
            assert_eq!(
                e.process(&at(d))[K],
                plain.process(&at(d))[K],
                "{rested}: {d}"
            );
            assert_eq!(e.running_config(K), plain.running_config(K));
        }
        e.process(&at(0));
        e.process(&at(0));
        assert!(e.running_config(K).unwrap().actuation < 60, "up: tuned");
    }
    // held down in typing when gaming comes: typing's until it is up, then plain while the finger still rests on it
    let mut e = gaming(20, 25);
    mark(&mut e, true);
    e.activate(TYPING_SLOT).unwrap();
    e.process(&at(0));
    assert!(e.process(&at(900))[K]);
    e.activate(GAMING_SLOT).unwrap();
    assert!(e.process(&at(900))[K]);
    assert!(!e.process(&at(70))[K]);
    e.process(&at(70));
    assert_eq!(e.running_config(K).unwrap().actuation, 120);
}

/// Gaming presses earlier than typing: a key that is up in typing but already past gaming's own press point goes down
/// with the switch, tuned or not.
#[test]
fn entering_gaming_past_its_plain_press_point_presses_tuned_or_not() {
    for tuned in [false, true] {
        let mut e = gaming(20, 25);
        mark(&mut e, tuned);
        e.activate(TYPING_SLOT).unwrap();
        assert!(!e.process(&at(200))[K]);
        e.activate(GAMING_SLOT).unwrap();
        assert!(e.process(&at(200))[K]);
    }
}

/// The tuning taken off (by the mark, by the profile's defaults) with a tuned key held lightly: it stays down until
/// the finger lifts, and nothing presses a key that is up.
#[test]
fn off_with_a_key_held_neither_releases_nor_presses_it() {
    for depth in [70u16, 90, 110, 125, 600] {
        for defaults in [false, true] {
            let mut e = gaming(20, 25);
            mark(&mut e, true);
            e.process(&at(0));
            assert!(e.process(&at(depth))[K]);
            if defaults {
                e.load_defaults(GAMING_SLOT).unwrap();
            } else {
                mark(&mut e, false);
            }
            for _ in 0..10 {
                assert!(e.process(&at(depth))[K], "{depth} let go");
            }
            assert!(!e.process(&at(20))[K]);
            e.process(&at(20));
            assert_eq!(e.running_config(K).unwrap().actuation, 120);
        }
    }
    // up, but resting past the plain actuation point after rapid trigger let go of it: not pressed again
    let mut e = gaming(20, 25);
    mark(&mut e, true);
    e.process(&at(0));
    e.process(&at(250));
    assert!(!e.process(&at(160))[K]);
    mark(&mut e, false);
    for _ in 0..10 {
        assert!(!e.process(&at(160))[K]);
    }
}

/// A calibration that changes only the held-down noise compiles nothing while no key is marked.
#[test]
fn a_held_down_noise_alone_is_no_recompile_without_a_mark() {
    let mut e = gaming(20, 25);
    e.process(&at(0));
    let new = NoiseFloor::from_calibration(&calibration(20, 40));
    e.set_noise_floor(Some(new.clone()));
    assert!(e.settled());
    assert_eq!(
        e.noise_floor(),
        Some(&new),
        "but it is kept for a mark to come"
    );
    e.set_noise_floor(Some(NoiseFloor::from_calibration(&calibration(24, 40))));
    assert!(!e.settled());
    e.process(&at(0));
    mark(&mut e, true);
    e.process(&at(0));
    e.set_noise_floor(Some(NoiseFloor::from_calibration(&calibration(24, 25))));
    assert!(!e.settled());
}

/// The front end and the engine as the firmware runs them, every key at `depth` thousandths past the calibrated rest.
struct Board {
    front: Frontend,
    e: Engine,
}

impl Board {
    fn new() -> Self {
        let mut e = gaming(20, 25);
        mark(&mut e, true);
        let mut b = Self {
            front: Frontend::new(&calibration(20, 25), None),
            e,
        };
        b.run(0, 0.1);
        b
    }

    fn run(&mut self, depth: u16, seconds: f64) -> bool {
        let raw = [2100 - depth * 3 / 2; NUM_KEYS];
        let mut depths = [0; NUM_KEYS];
        for _ in 0..(seconds * 8000.0) as u32 {
            self.front.process(&raw, &mut depths);
            self.e.process(&depths);
            let e = &self.e;
            if e.moved() {
                self.front.note_down(
                    &core::array::from_fn(|i| e.actuated(i)),
                    &core::array::from_fn(|i| e.actuation(i)),
                );
            } else {
                self.front.note_visited(|i| (e.actuated(i), e.actuation(i)));
            }
        }
        self.e.outputs()[K]
    }
}

#[test]
fn a_light_hold_is_not_taken_for_a_rest_that_moved() {
    for depth in [66, 80, 110, 150] {
        let mut b = Board::new();
        for s in 0..50 {
            assert!(b.run(depth, 1.0), "{depth} let go after {s} s");
        }
        assert_eq!(b.front.drift(K), 0);
        assert!(!b.run(0, 0.1));
    }
}

/// A rest that really moved past the tuned point holds the key down: a tap lets go of it at once and the new rest is
/// then followed; without a tap it is after a minute.
#[test]
fn a_moved_rest_does_not_hold_a_key_for_ever() {
    let mut b = Board::new();
    assert!(b.run(90, 30.0));
    b.run(900, 0.05);
    assert!(!b.run(90, 0.05), "a tap lets go");
    assert!(!b.run(90, 40.0));
    assert!(
        b.front.drift(K).unsigned_abs() > 125,
        "and the rest follows"
    );
    assert!(b.run(180, 0.1), "it presses from there");

    let mut b = Board::new();
    assert!(b.run(90, 50.0));
    assert!(!b.run(90, 25.0));
}

/// A firmware from before the marks reads the page up to its CRC only (`b[..page_len]` of its `deserialize`) and
/// refuses a key flag beyond bits 0 and 1: with marks that part is byte for byte the page without them.
#[test]
fn a_page_with_marks_is_the_same_page_to_an_older_firmware() {
    let plain = ProfileSet::defaults();
    let page = plain.serialize();
    assert!(
        page[PAGE_LEN..].iter().all(|&b| b == 0xFF),
        "no marks: as before"
    );
    let mut marked = plain.clone();
    for k in [0, K, NUM_KEYS - 1] {
        marked.slots[GAMING_SLOT].keys[k].tune = true;
        let bytes = marked.serialize();
        assert_eq!(bytes[..PAGE_LEN], page[..PAGE_LEN]);
        for s in 0..NUM_SLOTS {
            for k in 0..NUM_KEYS {
                let flags = bytes[HEADER_LEN + s * SLOT_LEN + k * KEY_PARAMS_LEN + 12];
                assert_eq!(flags & !3, 0);
            }
        }
        assert_eq!(ProfileSet::deserialize(&bytes), Ok(marked.clone()));
        // cut at the CRC, or its padding damaged: the same profiles without marks
        assert_eq!(
            ProfileSet::deserialize(&bytes[..PAGE_LEN]),
            Ok(plain.clone())
        );
        for at in PAGE_LEN..PAGE_BYTES {
            for bit in 0..8 {
                let mut b = bytes;
                b[at] ^= 1 << bit;
                let back = ProfileSet::deserialize(&b).unwrap();
                assert_eq!(back, plain, "byte {at} bit {bit}");
            }
        }
    }
    let mut all = plain;
    all.slots[GAMING_SLOT]
        .keys
        .iter_mut()
        .for_each(|k| k.tune = true);
    assert_eq!(ProfileSet::deserialize(&all.serialize()), Ok(all));
}

#[test]
fn the_mark_is_stored_and_a_write_of_the_numbers_leaves_it() {
    let mut set = ProfileSet::defaults();
    assert!(set.slots.iter().all(|s| s.keys.iter().all(|k| !k.tune)));
    set.slots[GAMING_SLOT].keys[K].tune = true;
    assert_eq!(ProfileSet::deserialize(&set.serialize()), Ok(set.clone()));
    let k = set.slots[GAMING_SLOT].keys[K].merge(field::ALL, &KeyParams::raw());
    assert_eq!((k.tune, k.actuation), (true, 500));
}

/// A key that waits for its tuned thresholds is only looked at when it is nearly up: against an engine that tries every
/// waiting key on every scan, the same keys, configurations and words on every scan, with fingers that rest, press and
/// lift while profiles, marks, noises and the auto rapid trigger change.
#[test]
fn waiting_keys_are_looked_at_in_time() {
    let mut seed = 0xABCD_0000_1234_5671u64;
    let mut next = |n: u32| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((seed >> 33) as u32) % n
    };
    let (mut a, mut b) = (gaming(20, 25), gaming(20, 25));
    let mut depth = [0u16; NUM_KEYS];
    let mut target = [0u16; NUM_KEYS];
    let (mut waited, mut calm) = (0u32, 0u32);
    for scan in 0..300_000u32 {
        if next(30) == 0 {
            target[[3, 9, K, 31, 60][next(5) as usize]] = match next(6) {
                0 => next(60) as u16,
                1 => 1000,
                _ => 40 + next(110) as u16,
            };
        }
        for (d, &t) in depth.iter_mut().zip(&target) {
            *d = if *d < t {
                (*d + 7).min(t)
            } else {
                d.saturating_sub(7).max(t)
            };
        }
        if next(1500) == 0 {
            let (what, n) = (next(5), next(u32::MAX));
            for e in [&mut a, &mut b] {
                match what {
                    0 | 1 => e.activate((n % 2) as usize).unwrap(),
                    2 => mark(e, n & 3 != 0),
                    3 => {
                        e.set_rt_allow(&core::array::from_fn(|i| (n >> (i % 31)) & 3 != 0));
                    }
                    _ => e.set_noise_floor(Some(NoiseFloor::from_calibration(&calibration(
                        (n % 40) as u16,
                        25,
                    )))),
                }
            }
        }
        b.forget_depths();
        assert_eq!(*a.process(&depth), *b.process(&depth), "scan {scan}");
        assert_eq!((a.moved(), a.settled()), (b.moved(), b.settled()), "{scan}");
        for i in 0..NUM_KEYS {
            assert_eq!(
                a.running_config(i),
                b.running_config(i),
                "scan {scan} key {i}"
            );
            assert_eq!(a.held_over(i), b.held_over(i));
        }
        let waits = (0..NUM_KEYS).any(|i| a.held_over(i));
        waited += u32::from(waits);
        calm += u32::from(waits && a.settled());
    }
    assert!(waited > 100_000 && calm > 5000, "{waited} {calm}");
}

/// The simulated noise is what it says: spread 1, and the tails of a normal distribution. (Its table was once all but
/// zero, and every simulation passed.)
#[test]
fn the_simulated_noise_is_gaussian() {
    let mut noise = gauss::Gauss::new(77);
    let n = 20_000_000u32;
    let (mut sum, mut square, mut beyond) = (0f64, 0f64, [0u32; 4]);
    for _ in 0..n {
        let x = f64::from(noise.next());
        sum += x;
        square += x * x;
        for (sigma, b) in beyond.iter_mut().enumerate() {
            *b += u32::from(x.abs() > sigma as f64 + 1.0);
        }
    }
    let n = f64::from(n);
    assert!((sum / n).abs() < 0.002 && (square / n - 1.0).abs() < 0.005);
    for (b, p) in beyond
        .into_iter()
        .zip([0.317_31, 0.045_500, 0.002_699_8, 6.334e-5])
    {
        let share = f64::from(b) / n;
        assert!((share / p - 1.0).abs() < 0.1, "{share} against {p}");
    }
}

/// Ten seconds a noise level, hands off: no key of 76 presses, at up to twice the stored noise, filtered or not.
#[test]
fn noise_alone_types_nothing() {
    for (scale, filter) in [(1.0f32, true), (2.0, true), (2.0, false)] {
        let mut e = gaming(25, 30);
        mark(&mut e, true);
        let mut front = Frontend::new(&calibration(25, 30), None);
        if !filter {
            front.set_rate(1);
        }
        let mut noise = gauss::Gauss::new(3);
        let sigma = 25.0 / 4.9 * 1.732 * scale;
        let mut depths = [0; NUM_KEYS];
        for _ in 0..80_000 {
            let raw = core::array::from_fn(|_| (2100.0 + noise.next() * sigma).round() as u16);
            front.process(&raw, &mut depths);
            assert!(!e.process(&depths).contains(&true), "{scale} {filter}");
        }
    }
}

#[test]
fn the_field_estimate_spans_the_travel_and_bends_the_right_way() {
    assert_eq!((magnet_mm100(0), magnet_mm100(1000)), (0, 350));
    for pm in 1..=1000 {
        assert!(magnet_mm100(pm) >= magnet_mm100(pm - 1));
        let linear = u32::from(pm) * 350 / 1000;
        assert!(u32::from(magnet_mm100(pm)) + 1 >= linear);
    }
}
