//! Crack assist on synthetic depth traces: two keys of one finger pressed on the crack between them.
//!
//! Host-tested only: the traces are made up (8 ms down, a hold, 8 ms up), nothing here ran on a board.

#![allow(clippy::pedantic, clippy::nursery)]

mod util;
use steno_common::crack::{KEYS, Levels, OFF, PAIRS};
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::plover::Mode;
use steno_hands::capture::{Capture, StenoMap, bit};
use steno_hands::crack::Crack;
use util::*;

const ACT: u16 = 600;
const REL: u16 = 400;
const ALL: Levels = [60; PAIRS];

/// (key, start ms, ms held, deepest)
type Press = (&'static str, u32, u32, u16);

fn depth_at(presses: &[Press], ms: u32) -> [u16; NUM_KEYS] {
    let mut d = [0u16; NUM_KEYS];
    for &(key, start, hold, peak) in presses {
        let k = key_index(key).unwrap();
        let t = i64::from(ms) - i64::from(start);
        let h = i64::from(hold);
        let part = if t < 0 || t >= 16 + h {
            0
        } else if t < 8 {
            t
        } else if t < 8 + h {
            8
        } else {
            16 + h - t
        };
        d[k] = d[k].max((i64::from(peak) * part / 8) as u16);
    }
    d
}

/// The strokes a trace makes with fixed thresholds (600 / 400) and these levels.
fn strokes(levels: &Levels, presses: &[Press]) -> Vec<u32> {
    let (mut crack, mut cap) = (Crack::new(), Capture::new(StenoMap::LYK));
    let (mut real, mut was) = ([false; NUM_KEYS], [false; NUM_KEYS]);
    let mut out = Vec::new();
    for ms in 0..2000 {
        let depth = depth_at(presses, ms);
        for k in 0..NUM_KEYS {
            real[k] = if real[k] {
                depth[k] > REL
            } else {
                depth[k] >= ACT
            };
        }
        let down = crack.step(levels, &real, &depth, &[ACT; NUM_KEYS], ms);
        for k in 0..NUM_KEYS {
            if down[k] != was[k] {
                was[k] = down[k];
                if down[k] {
                    cap.press_at(k, ms);
                } else if let Some(s) = cap.release_at(k, ms) {
                    out.push(s);
                }
            }
        }
    }
    assert!(!crack.busy(), "nothing stays held");
    out
}

#[test]
fn every_pair_is_two_keys_of_one_finger() {
    for &(pair, a, b) in KEYS {
        assert!(pair < PAIRS);
        match (a.split_once('C'), b.split_once('C')) {
            (Some((_, ca)), Some((_, cb))) => assert_eq!(ca, cb, "{a} {b}: one column"),
            _ => assert!([("T1", "T2"), ("T3", "T4")].contains(&(a, b)), "{a} {b}"),
        }
        let map = StenoMap::LYK;
        let (ka, kb) = (key_index(a).unwrap(), key_index(b).unwrap());
        assert!(map.is_steno(ka) && map.is_steno(kb));
        assert_ne!(map.bits(ka), map.bits(kb), "{a} {b}: else one is enough");
    }
}

#[test]
fn a_short_key_on_the_crack_counts() {
    // the other key 40 to 59 % of the travel, the pressed one from just past its actuation to the bottom
    for strong in [620, 700, 1000] {
        for weak in [400, 500, 590] {
            for (a, b) in [(strong, weak), (weak, strong)] {
                let p = [("R3C4", 100, 60, a), ("R4C4", 100, 60, b)];
                assert_eq!(strokes(&ALL, &p), [bit::P | bit::W], "{a} {b}");
                assert_eq!(strokes(&OFF, &p).len(), 1);
                assert_ne!(strokes(&OFF, &p), [bit::P | bit::W]);
            }
        }
    }
    // the number bar over the top row, a thumb on two keys
    let p = [("R2C3", 100, 60, 500), ("R3C3", 100, 60, 900)];
    assert_eq!(strokes(&ALL, &p), [bit::NUM | bit::T]);
    let p = [("T1", 100, 60, 900), ("T2", 100, 60, 450)];
    assert_eq!(strokes(&ALL, &p), [bit::A | bit::O]);
}

#[test]
fn staggered_landing_either_way_round() {
    for lag in [0, 5, 15, 25, 40] {
        for (first, second) in [(900, 450), (450, 900)] {
            let p = [
                ("R3C11", 100, 80, first),
                ("R4C11", 100 + lag, 80 - lag, second),
            ];
            assert_eq!(strokes(&ALL, &p), [bit::RT | bit::RS], "{lag} {first}");
        }
    }
}

#[test]
fn not_every_depth_counts() {
    // below the level: a brush of the other row
    for brush in [100, 250, 340] {
        let p = [("R4C3", 100, 60, 950), ("R3C3", 100, 60, brush)];
        assert_eq!(strokes(&ALL, &p), [bit::K], "{brush}");
    }
    // neither key clearly pressed: nothing
    let p = [("R3C4", 100, 60, 550), ("R4C4", 100, 60, 550)];
    assert!(strokes(&ALL, &p).is_empty());
    // alone, full and light
    for peak in [650, 1000] {
        assert_eq!(strokes(&ALL, &[("R3C4", 100, 60, peak)]), [bit::P]);
    }
}

#[test]
fn another_fingers_key_is_never_counted() {
    // beside it in the row, and across the diagonal: other fingers
    for other in ["R3C5", "R4C4", "R4C6", "R3C3"] {
        let p = [("R3C4", 100, 60, 950), (other, 100, 60, 550)];
        if other == "R4C4" {
            // its own partner
            assert_eq!(strokes(&ALL, &p), [bit::P | bit::W]);
        } else {
            assert_eq!(strokes(&ALL, &p), [bit::P], "{other}");
        }
    }
}

#[test]
fn a_resting_finger_and_a_key_coming_back_up_are_not_pressed() {
    // resting at 45 % long before the partner goes down
    let p = [("R4C4", 100, 500, 450), ("R3C4", 300, 60, 950)];
    assert_eq!(strokes(&ALL, &p), [bit::P]);
    // W's own stroke, then P while W is on its way up past the level: two strokes as without assist
    for gap in [66, 70, 72, 74, 80, 100] {
        let p = [("R4C4", 100, 60, 950), ("R3C4", 100 + gap, 60, 950)];
        assert_eq!(strokes(&ALL, &p), strokes(&OFF, &p), "{gap}");
    }
}

#[test]
fn each_pair_has_its_own_level() {
    let p = [("R3C4", 100, 60, 950), ("R4C4", 100, 60, 450)];
    let mut only = OFF;
    only[1] = 60;
    assert_eq!(strokes(&only, &p), [bit::P | bit::W]);
    only[1] = 80;
    assert_eq!(strokes(&only, &p), [bit::P]);
    let mut other = ALL;
    other[1] = 0;
    assert_eq!(strokes(&other, &p), [bit::P]);
}

/// Through the board's engine and scan: the steno slot's level adds the short key, the mirrored keys show it.
#[test]
fn the_board_counts_it_when_the_steno_slot_says_so() {
    for on in [false, true] {
        let mut b = Board::in_slot(STENO, true);
        let mut cfg = b.svc.engine.slot(STENO).unwrap().stroke;
        cfg.plover = Mode::Mirror;
        cfg.crack = if on { ALL } else { OFF };
        b.svc.engine.set_stroke(STENO, cfg, false).unwrap();
        b.wait(5);
        b.plover.clear();
        b.partial[key_index("R4C4").unwrap()] = Some(700);
        b.held[key_index("R4C4").unwrap()] = true;
        b.held[key_index("R3C4").unwrap()] = true;
        b.wait(20);
        let seen = steno_common::plover::decode(b.plover.last().unwrap()).unwrap();
        // two keys on Plover HID when the short one counts, else one
        assert_eq!(seen.count_ones(), if on { 2 } else { 1 }, "on {on}");
        b.held = [false; NUM_KEYS];
        b.partial = [None; NUM_KEYS];
        b.wait(20);
        assert_eq!(
            steno_common::plover::decode(b.plover.last().unwrap()),
            Some(0),
            "all up"
        );
    }
}
