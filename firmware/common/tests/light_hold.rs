//! A key held lightly, just past where it presses, stays down: the front end follows a reading that holds still a little
//! past rest as a rest that moved (`KeyFront::moved_rest`), but not from under a finger that has the key down. And a rest
//! that did move does not hold a key for ever, with rapid trigger or without.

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
use steno_common::gametune::unscaled;
use steno_common::keytable::NUM_KEYS;
use steno_common::noisefloor::NoiseFloor;
use steno_common::profile::{
    GAMING_SLOT, KeyParams, ProfileSet, RtMode, SLOT_NAMES, STENO_SLOT, field,
};

const K: usize = 20;
/// The deepest reading, thousandths of the range, that is ever followed as rest: the drift limit (1/8) and the
/// window (1/32).
const BAND: u16 = 157;

fn calibration() -> Calibration {
    Calibration::from_page(&CalPage {
        keys: [KeyCal {
            rest: 2100,
            bottom: 600,
            noise: 20,
            noise_bottom: 25,
        }; NUM_KEYS],
        radio: false,
    })
}

/// The front end and the engine as the firmware runs them, every key at the same depth.
struct Board {
    front: Frontend,
    e: Engine,
    /// The front end is not told which keys are down: the rule from before.
    untold: bool,
    depths: [u16; NUM_KEYS],
    /// Scans a second.
    hz: f64,
}

impl Board {
    fn new(slot: usize) -> Self {
        let mut set = ProfileSet::defaults();
        set.boot_slot = slot as u8;
        let cal = calibration();
        let mut e = Engine::new(set);
        e.set_noise_floor(Some(NoiseFloor::from_calibration(&cal)));
        let mut b = Self {
            front: Frontend::new(&cal, None),
            e,
            untold: false,
            depths: [0; NUM_KEYS],
            hz: 8000.0,
        };
        b.stay(0, 0.1);
        b
    }

    /// Every key of the slot with these parameters.
    fn with(slot: usize, mask: u8, p: KeyParams) -> Self {
        let mut b = Self::new(slot);
        b.e.set_key_params(slot, mask, KeyTarget::All, &p).unwrap();
        b.stay(0, 0.1);
        b
    }

    fn scan(&mut self, raw: &[u16; NUM_KEYS]) {
        self.front.process(raw, &mut self.depths);
        self.e.process(&self.depths);
        let (e, told) = (&self.e, !self.untold);
        if e.moved() {
            self.front.note_down(
                &core::array::from_fn(|i| told && e.actuated(i)),
                &core::array::from_fn(|i| e.actuation(i)),
            );
        } else {
            self.front
                .note_visited(|i| (told && e.actuated(i), e.actuation(i)));
        }
    }

    /// `depth` thousandths past the calibrated rest for `seconds`; whether the key is down then.
    fn stay(&mut self, depth: u16, seconds: f64) -> bool {
        let raw = [2100 - depth * 3 / 2; NUM_KEYS];
        for _ in 0..(seconds * self.hz) as u32 {
            self.scan(&raw);
        }
        self.e.outputs()[K]
    }

    /// From one depth to another in `ms`.
    fn go(&mut self, from: u16, to: u16, ms: u16) -> bool {
        for i in 1..=i32::from(ms) {
            let d = i32::from(from) + (i32::from(to) - i32::from(from)) * i / i32::from(ms);
            self.stay(d as u16, 0.001);
        }
        self.e.outputs()[K]
    }

    #[track_caller]
    fn holds(&mut self, depth: u16, what: &str) {
        for s in 0..50 {
            assert!(self.stay(depth, 1.0), "{what}: {depth} let go after {s} s");
        }
        assert_eq!(self.front.drift(K), 0);
        assert!(!self.stay(0, 0.1), "{what}: up with the finger");
    }
}

/// A press point inside the band, in any profile, with rapid trigger and without.
const LIGHT: KeyParams = KeyParams {
    actuation: 120,
    release_point: 80,
    ..KeyParams::gaming()
};

fn light_boards() -> Vec<(String, Board)> {
    let mut all = vec![("gaming".to_owned(), Board::new(GAMING_SLOT))];
    for (slot, name) in SLOT_NAMES.iter().enumerate() {
        for mode in [RtMode::On, RtMode::Off] {
            all.push((
                format!("{name}, press point 12 %, rapid trigger {}", mode.name()),
                Board::with(slot, field::ALL, LIGHT.with_mode(mode)),
            ));
        }
    }
    all
}

#[test]
fn a_key_held_lightly_stays_down() {
    for (name, mut b) in light_boards() {
        for depth in [146, 150, 154] {
            b.go(0, depth, 20);
            b.holds(depth, &name);
        }
        // pressed a little further, then eased, without letting go
        b.go(0, 154, 20);
        b.go(154, 120, 50);
        b.holds(120, &name);
    }
}

/// Rapid trigger lets go of a key that comes up fast; pressed again from there by a light finger it stays down.
#[test]
fn pressed_again_lightly_after_a_full_press_it_stays_down() {
    let mut b = Board::new(GAMING_SLOT);
    b.go(0, 1000, 15);
    assert!(!b.go(1000, 108, 9));
    b.go(108, 154, 30);
    b.holds(154, "again");
}

/// Without rapid trigger a finger can ease a key off to a light hold: that takes longer than a spring's return.
#[test]
fn eased_off_from_the_bottom_it_stays_down_without_rapid_trigger() {
    let off = KeyParams::gaming().with_mode(RtMode::Off);
    let mut b = Board::with(GAMING_SLOT, field::RAPID_TRIGGER, off);
    b.go(0, 1000, 15);
    b.go(1000, 150, 150);
    b.holds(150, "eased");
}

/// The rest moved to where the key reads pressed. A tap ends it: at once with rapid trigger, when the reading has held
/// still for the 10 s it always took without; with no tap, after a minute.
#[test]
fn a_rest_that_moved_does_not_hold_a_key_for_ever() {
    for (name, mut b) in light_boards() {
        let rapid = b.e.rt_active(K);
        assert!(b.stay(150, 30.0), "{name}: reads pressed");
        b.go(150, 1000, 15);
        b.stay(1000, 0.05);
        assert_eq!(b.go(1000, 150, 10), !rapid, "{name}: let go by the tap");
        assert!(!b.stay(150, 15.0), "{name}: after the tap");
        b.stay(150, 30.0);
        assert!(b.front.drift(K).unsigned_abs() > 180, "{name}: followed");
    }
    for (name, mut b) in light_boards() {
        assert!(b.stay(150, 50.0), "{name}");
        assert!(!b.stay(150, 25.0), "{name}: a minute");
    }
}

/// A Shift that a moved rest holds down: an ordinary full press frees it too, however slowly the finger lifts. A press
/// that is not a full one does not: a finger that holds the key lightly may do that.
#[test]
fn an_ordinary_full_press_frees_a_key_without_rapid_trigger() {
    let off = KeyParams::gaming().with_mode(RtMode::Off);
    for lift_ms in [10, 40, 100, 200, 400] {
        let mut b = Board::with(GAMING_SLOT, field::RAPID_TRIGGER, off);
        assert!(b.stay(150, 5.0));
        b.go(150, 1000, 60);
        b.stay(1000, 0.2);
        assert!(b.go(1000, 150, lift_ms));
        assert!(!b.stay(150, 15.0), "lifted in {lift_ms} ms");
    }
    let mut b = Board::with(GAMING_SLOT, field::RAPID_TRIGGER, off);
    assert!(b.stay(150, 5.0));
    b.go(150, 400, 60);
    b.go(400, 150, 100);
    assert!(b.stay(150, 50.0));
    assert!(!b.stay(150, 25.0));
}

/// With the sensor's noise on top (sigma 5 LSB raw, a stored 20 LSB at the most it can mean): a finger that wanders by
/// 0.03 to 0.05 mm, trembles and creeps keeps its key for two minutes and more; a rest that moved, as still as the
/// noise, does not keep it for much over one.
#[test]
fn a_living_finger_is_not_a_moved_rest() {
    for finger in [true, false] {
        // without rapid trigger, which would let go of a wandering key by itself
        let off = KeyParams::gaming().with_mode(RtMode::Off);
        let mut b = Board::with(GAMING_SLOT, field::RAPID_TRIGGER, off);
        let mut noise = gauss::Gauss::new(5);
        let mut walk = [0f32; NUM_KEYS];
        // the rest when a key last went down: it moving while the key stays down is what this is about
        let mut since = [None::<i16>; NUM_KEYS];
        let mut taken = [false; NUM_KEYS];
        for scan in 0..150 * 8000u32 {
            let t = scan as f32 / 8000.0;
            if finger && scan % 8 == 0 {
                for w in &mut walk {
                    *w += -*w / 8000.0 + 10.0 * (2.0f32 / 8000.0).sqrt() * noise.next();
                }
            }
            let shake = if finger { 3.0 * (t * 56.5).sin() } else { 0.0 };
            let depth = 130.0 + 24.0 * f32::from(u8::from(scan < 800));
            let raw = core::array::from_fn(|k| {
                let creep = if finger {
                    (k as f32 / 38.0 - 1.0) * 10.0 * t / 150.0
                } else {
                    0.0
                };
                let d = depth + walk[k] + shake + creep;
                (2100.0 - d * 1.5 + 7.0 * noise.next()) as u16
            });
            b.scan(&raw);
            for k in 0..NUM_KEYS {
                let rest = b.front.drift(k);
                if b.e.outputs()[k] {
                    taken[k] |= (*since[k].get_or_insert(rest) - rest).abs() > 3;
                } else {
                    since[k] = None;
                }
            }
        }
        let let_go = taken.iter().filter(|&&x| x).count();
        if finger {
            assert!(let_go <= 2, "{let_go} of 76 taken from under the finger");
        } else {
            assert!(let_go >= 74, "{let_go} of 76 followed");
        }
    }
}

/// On battery a scan is 1 ms and slower: the times are the same.
#[test]
fn the_times_do_not_depend_on_the_scan_rate() {
    for slower in [1u8, 3, 5] {
        let slow = |mut b: Board| {
            b.front.set_rate(slower);
            b.hz /= f64::from(1u32 << slower);
            b
        };
        let mut b = slow(Board::new(GAMING_SLOT));
        assert!(b.stay(150, 50.0), "{slower}: held");
        assert!(!b.stay(150, 30.0), "{slower}: a minute");
        // not down: ten seconds
        let mut b = slow(Board::new(GAMING_SLOT));
        b.stay(100, 7.0);
        assert_eq!(b.front.drift(K), 0, "{slower}");
        b.stay(100, 8.0);
        assert_ne!(b.front.drift(K), 0, "{slower}");
        // and a full press frees a key without rapid trigger
        let off = KeyParams::gaming().with_mode(RtMode::Off);
        let mut b = slow(Board::with(GAMING_SLOT, field::RAPID_TRIGGER, off));
        assert!(b.stay(150, 5.0));
        b.stay(1000, 0.3);
        assert!(b.stay(150, 1.0));
        assert!(!b.stay(150, 18.0), "{slower}: pressed");
    }
}

/// Shift and the like have no rapid trigger in gaming, so `gametune` leaves their thresholds alone though `--keys all`
/// marks them: marked or not, a tap frees them.
#[test]
fn a_marked_key_without_rapid_trigger_is_freed_by_a_tap() {
    let p = KeyParams {
        tune: true,
        ..KeyParams::gaming().with_mode(RtMode::Off)
    };
    let mut b = Board::with(GAMING_SLOT, field::TUNE | field::RAPID_TRIGGER, p);
    assert_eq!(b.e.running_config(K).unwrap().actuation, 120);
    assert!(b.stay(150, 5.0));
    b.go(150, 1000, 15);
    b.go(1000, 150, 10);
    assert!(!b.stay(150, 15.0));
}

/// A key that is not down is followed after 10 s as ever.
#[test]
fn a_moved_rest_under_a_key_that_is_up_is_followed_as_before() {
    for slot in 0..SLOT_NAMES.len() {
        let mut b = Board::new(slot);
        assert!(!b.stay(90, 40.0));
        assert!(b.front.drift(K).unsigned_abs() > 125);
    }
}

/// Which profiles this is about: as they come, only gaming has keys that are down inside the band. The others let go of
/// a key far below it, at any noise.
#[test]
fn only_gaming_is_down_inside_the_band_as_the_profiles_come() {
    let set = ProfileSet::defaults();
    for (slot, p) in set.slots.iter().enumerate() {
        for noise in 0..=100 {
            let c = NoiseFloor::raise(noise, p.keys[K].to_rt());
            let release = unscaled(&c, c.reset_point());
            if slot != GAMING_SLOT {
                assert!(release > BAND, "{} at {noise}: {release}", SLOT_NAMES[slot]);
            } else if noise <= 20 {
                assert!(release <= BAND, "gaming at {noise}: {release}");
            }
        }
    }
}

/// Five minutes of steno, 76 keys on their own: taps, strokes, light and half presses held for up to 20 s, rests that
/// move. Told which keys are down or not, the front end gives the same depths, rests and keys on every scan.
#[test]
fn steno_reads_the_same_bit_for_bit() {
    let (mut told, mut untold) = (Board::new(STENO_SLOT), Board::new(STENO_SLOT));
    untold.untold = true;
    let mut seed = 0x5EED_1234_ABCD_0001u64;
    let mut next = |n: u32| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((seed >> 33) as u32 % n) as i32
    };
    let mut at = [0i32; NUM_KEYS];
    let mut to = [0i32; NUM_KEYS];
    let mut left = [0i32; NUM_KEYS];
    let mut speed = [1i32; NUM_KEYS];
    let mut shift = [0i32; NUM_KEYS];
    let (mut presses, mut in_band) = (0u32, 0u32);
    for _ in 0..300 * 8000 {
        let raw = core::array::from_fn(|k| {
            if at[k] == to[k] {
                left[k] -= 1;
                if left[k] < 0 {
                    let up = to[k] == 0;
                    to[k] = match next(4) {
                        _ if !up => 0,
                        0 => 40 + next(130),
                        1 => 200 + next(700),
                        _ => 1000,
                    };
                    left[k] = if next(8) == 0 {
                        next(160_000)
                    } else {
                        next(8000)
                    };
                    speed[k] = 1 + next(40);
                    if next(30) == 0 {
                        shift[k] = next(260) - 60;
                    }
                }
            }
            at[k] += (to[k] - at[k]).clamp(-speed[k], speed[k]);
            (2100 - (at[k] + shift[k]) * 3 / 2 + next(9) - 4) as u16
        });
        let before = *told.e.outputs();
        told.scan(&raw);
        untold.scan(&raw);
        assert_eq!(told.depths, untold.depths);
        assert_eq!(told.e.outputs(), untold.e.outputs());
        for k in 0..NUM_KEYS {
            presses += u32::from(told.e.outputs()[k] && !before[k]);
            in_band += u32::from((60..BAND).contains(&told.depths[k]));
        }
    }
    for k in 0..NUM_KEYS {
        assert_eq!(told.front.rest(k), untold.front.rest(k));
    }
    assert!(presses > 3000 && in_band > 1_000_000, "{presses} {in_band}");
}

/// A quick lift in the middle of a long light hold starts the minute again: 50 s, up for 60 ms, 30 s more.
#[test]
fn a_quick_lift_starts_the_minute_again() {
    for (name, mut b) in light_boards() {
        let depth = 150;
        assert!(b.stay(depth, 50.0), "{name}");
        assert!(!b.stay(0, 0.06), "{name}: up");
        assert!(
            b.stay(depth, 30.0),
            "{name}: 30 s after the lift the key was let go"
        );
    }
}
