//! The Rocket League chord (`rocket`): Fn held + ROBGT, the keys held back while it may come, and everything that is
//! not the chord behaving as without it.
#![allow(clippy::missing_panics_doc, clippy::similar_names)]

use steno_common::hid::key;
use steno_common::keymap::{DEFAULT_KEYMAP, Keyboard};
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::plover;
use steno_common::rocket::{CHORD_IDS, CHORD_KEYS, CHORD_WINDOW_MS, REPLAY_SCANS, RocketChord};

const fn k(id: &str) -> usize {
    key_index(id).unwrap()
}

/// The keymap side of a full pass, as `app` runs it, with or without the gate.
struct Sim {
    kb: Keyboard,
    gate: Option<RocketChord>,
    phys: [bool; NUM_KEYS],
    now: u32,
    chords: usize,
}

impl Sim {
    fn new(gate: bool) -> Self {
        Self {
            kb: Keyboard::new(),
            gate: gate.then(RocketChord::new),
            phys: [false; NUM_KEYS],
            now: 1000,
            chords: 0,
        }
    }

    /// One scan `dt` ms after the last; the usages the host sees after it.
    fn scan(&mut self, dt: u32) -> Vec<u8> {
        self.now += dt;
        let Self {
            kb,
            gate,
            phys,
            now,
            ..
        } = self;
        kb.tick(&DEFAULT_KEYMAP, *now);
        let mut down = *phys;
        if let Some(g) = gate.as_mut() {
            let fn_on = kb.fn_held();
            let flush = g.scan(phys, &mut down, |i| kb.is_pressed(i), fn_on, *now);
            for &k in flush.keys() {
                kb.press_in(&DEFAULT_KEYMAP, usize::from(k));
            }
        }
        for (i, &d) in down.iter().enumerate() {
            if d != kb.is_pressed(i) {
                if d {
                    kb.press_in(&DEFAULT_KEYMAP, i);
                } else {
                    kb.release_in(&DEFAULT_KEYMAP, i);
                }
            }
        }
        if gate.as_mut().is_some_and(RocketChord::take_chord) {
            self.chords += 1;
        }
        self.usages()
    }

    fn usages(&self) -> Vec<u8> {
        self.kb.reports().keyboard.usages().collect()
    }

    const fn set(&mut self, id: &str, down: bool) {
        self.phys[k(id)] = down;
    }

    /// Key `id` down (or up), then one scan `dt` ms later.
    fn key(&mut self, id: &str, down: bool, dt: u32) -> Vec<u8> {
        self.set(id, down);
        self.scan(dt)
    }

    fn calm(&self) -> bool {
        self.gate.as_ref().is_none_or(RocketChord::calm)
    }
}

const FN: &str = "R6C11";
/// Nothing down in a report.
const NONE: [u8; 0] = [];

/// Fn down and the five chord keys one per scan, `gap` ms apart; every report seen on the way.
fn strike(s: &mut Sim, gap: u32) -> Vec<Vec<u8>> {
    let mut seen = vec![s.key(FN, true, 1)];
    for id in CHORD_IDS {
        seen.push(s.key(id, true, gap));
    }
    seen
}

#[test]
fn the_chord_is_rbgt_and_the_inner_left_thumb_in_plovers_map() {
    let steno: Vec<&str> = CHORD_IDS
        .iter()
        .map(|id| {
            plover::MAP
                .iter()
                .find(|(k, _)| k == id)
                .map(|(_, n)| *n)
                .unwrap()
        })
        .collect();
    assert_eq!(steno, ["R-", "O-", "-B", "-G", "-T"]);
    for (id, &i) in CHORD_IDS.iter().zip(&CHORD_KEYS) {
        assert_eq!(k(id), usize::from(i));
    }
}

#[test]
fn the_chord_with_fn_fires_once_and_types_nothing() {
    let mut s = Sim::new(true);
    for seen in strike(&mut s, 5) {
        assert_eq!(
            seen, NONE,
            "nothing of the chord reaches the host: {seen:?}"
        );
    }
    assert_eq!(s.chords, 1);
    // held on, let go one by one, Fn last: still nothing, no second chord
    for _ in 0..20 {
        assert_eq!(s.scan(5), NONE);
    }
    for id in CHORD_IDS {
        assert_eq!(s.key(id, false, 3), NONE);
    }
    assert_eq!(s.key(FN, false, 3), NONE);
    assert_eq!(s.chords, 1);
    assert!(s.calm());
    // the keys work again: Fn+K is Up (after the window), K alone a k at once
    s.key(FN, true, 1);
    s.key("R4C9", true, 1);
    assert!(s.scan(CHORD_WINDOW_MS).contains(&key::UP));
    s.key("R4C9", false, 1);
    s.key(FN, false, 1);
    assert_eq!(s.key("R4C9", true, 1), [key::K]);
}

#[test]
fn all_five_in_one_scan_is_the_chord_too() {
    let mut s = Sim::new(true);
    s.key(FN, true, 1);
    for id in CHORD_IDS {
        s.set(id, true);
    }
    assert_eq!(s.scan(1), NONE);
    assert_eq!(s.chords, 1);
}

#[test]
fn the_order_of_the_five_does_not_matter() {
    let mut s = Sim::new(true);
    s.key(FN, true, 1);
    for id in ["R3C11", "R4C10", "T2", "R4C5", "R4C9"] {
        assert_eq!(s.key(id, true, 10), NONE);
    }
    assert_eq!(s.chords, 1);
}

#[test]
fn without_fn_the_five_type_at_once_exactly_as_without_the_gate() {
    let (mut a, mut b) = (Sim::new(true), Sim::new(false));
    // the five as a roll, held together, let go: scan by scan the same reports
    let steps: Vec<(&str, bool)> = CHORD_IDS
        .iter()
        .map(|&id| (id, true))
        .chain(CHORD_IDS.iter().map(|&id| (id, false)))
        .collect();
    for (id, d) in steps {
        assert_eq!(a.key(id, d, 2), b.key(id, d, 2), "{id} {d}");
        assert_eq!(a.scan(1), b.scan(1));
    }
    assert_eq!(a.chords, 0);
    assert!(a.calm());
    // the first press is a letter in the same scan
    assert_eq!(a.key("R4C5", true, 1), [key::F]);
}

#[test]
fn slow_keys_are_not_the_chord_and_each_acts_as_on_the_fn_layer() {
    let (mut a, mut b) = (Sim::new(true), Sim::new(false));
    let gap = CHORD_WINDOW_MS / 4 + 5; // first to last: more than the window
    strike(&mut a, gap);
    strike(&mut b, gap);
    assert_eq!(a.chords, 0);
    for _ in 0..3 {
        a.scan(gap);
        b.scan(gap);
    }
    let mut ua = a.usages();
    let mut ub = b.usages();
    ua.sort_unstable();
    ub.sort_unstable();
    assert_eq!(ua, ub, "the same keys held as without the gate");
    for u in [key::LSHIFT, key::UP, key::RIGHT, key::INSERT] {
        assert!(ua.contains(&u), "{u:#x} in {ua:?}");
    }
}

#[test]
fn a_wrong_fifth_key_lets_the_four_go_at_once_in_order() {
    let mut s = Sim::new(true);
    s.key(FN, true, 1);
    for id in ["R4C5", "T2", "R4C9", "R4C10"] {
        assert!(
            s.key(id, true, 2).is_empty(),
            "held back while the chord may come"
        );
    }
    // J (Fn: Down) instead of P: the four go first, then J, in this scan
    let u = s.key("R4C8", true, 2);
    assert_eq!(s.chords, 0);
    for x in [key::LSHIFT, key::ENTER, key::UP, key::RIGHT, key::DOWN] {
        assert!(u.contains(&x), "{x:#x} in {u:?}");
    }
    // P now is just Insert, at once
    assert!(s.key("R3C11", true, 1).contains(&key::INSERT));
}

#[test]
fn shift_and_an_arrow_with_fn_keep_working() {
    // Fn+F (Shift) then H (Left, not a chord key): Shift goes the moment H does, before it
    let mut s = Sim::new(true);
    s.key(FN, true, 1);
    assert_eq!(s.key("R4C5", true, 5), NONE);
    let u = s.key("R4C7", true, 5);
    assert!(u.contains(&key::LSHIFT) && u.contains(&key::LEFT), "{u:?}");
    // Fn+F then K (Up, a chord key): both wait for the window, then Shift+Up
    let mut s = Sim::new(true);
    s.key(FN, true, 1);
    s.key("R4C5", true, 5);
    assert_eq!(s.key("R4C9", true, 5), NONE);
    let mut got = Vec::new();
    for _ in 0..CHORD_WINDOW_MS {
        got = s.scan(1);
        if !got.is_empty() {
            break;
        }
    }
    assert!(
        got.contains(&key::LSHIFT) && got.contains(&key::UP),
        "{got:?}"
    );
    assert!(
        s.now - 1000 <= 1 + 10 + CHORD_WINDOW_MS,
        "no later than the window after the first key"
    );
    assert!(s.calm());
}

#[test]
fn with_shift_already_held_on_fn_an_arrow_goes_at_once() {
    let mut s = Sim::new(true);
    s.key(FN, true, 1);
    s.key("R4C5", true, 1);
    assert_eq!(s.scan(CHORD_WINDOW_MS), [key::LSHIFT]);
    // F is down: no chord can start, K (Up) is not held back
    let u = s.key("R4C9", true, 1);
    assert!(u.contains(&key::LSHIFT) && u.contains(&key::UP), "{u:?}");
    assert!(s.calm());
}

#[test]
fn a_chord_key_held_alone_with_fn_starts_one_window_late() {
    let mut s = Sim::new(true);
    s.key(FN, true, 1);
    let t0 = s.now;
    s.key("R4C10", true, 0);
    let mut first = None;
    for _ in 0..200 {
        if s.scan(1).contains(&key::RIGHT) {
            first = Some(s.now - t0);
            break;
        }
    }
    assert_eq!(first, Some(CHORD_WINDOW_MS));
    // then it is a held Right like any other, let go with the key
    assert!(s.scan(100).contains(&key::RIGHT));
    assert!(!s.key("R4C10", false, 1).contains(&key::RIGHT));
}

#[test]
fn a_quick_tap_inside_the_window_is_replayed_as_a_tap() {
    let mut s = Sim::new(true);
    s.key(FN, true, 1);
    assert_eq!(s.key("R4C9", true, 1), NONE);
    // let go 20 ms later: Up goes down now and up again REPLAY_SCANS scans later
    assert!(s.key("R4C9", false, 20).contains(&key::UP));
    let mut down_for = 1;
    while s.scan(0).contains(&key::UP) {
        down_for += 1;
        assert!(down_for < 50);
    }
    assert!(down_for >= usize::from(REPLAY_SCANS), "{down_for}");
    assert!(s.calm());
    assert_eq!(s.chords, 0);
}

#[test]
fn letting_go_of_fn_lets_the_held_keys_go_first_on_the_fn_layer() {
    let (mut a, mut b) = (Sim::new(true), Sim::new(false));
    for s in [&mut a, &mut b] {
        s.key(FN, true, 1);
        s.key("R4C5", true, 5);
        s.key(FN, false, 5);
    }
    // F went down on the Fn layer: Shift, held after Fn is up, as without the gate
    assert_eq!(a.usages(), [key::LSHIFT]);
    assert_eq!(a.usages(), b.usages());
    assert_eq!(a.key("R4C5", false, 1), b.key("R4C5", false, 1));
    assert_eq!(a.usages(), NONE);
}

#[test]
fn a_chord_key_down_before_fn_does_not_count() {
    let mut s = Sim::new(true);
    s.key("R4C5", true, 1); // F: an f
    s.key(FN, true, 1);
    for id in &CHORD_IDS[1..] {
        s.key(id, true, 2);
    }
    for _ in 0..CHORD_WINDOW_MS {
        s.scan(1);
    }
    assert_eq!(s.chords, 0);
    let u = s.usages();
    assert!(u.contains(&key::F) && u.contains(&key::UP), "{u:?}");
}

#[test]
fn letting_go_of_one_before_the_fifth_is_not_the_chord() {
    let mut s = Sim::new(true);
    s.key(FN, true, 1);
    for id in &CHORD_IDS[..4] {
        s.key(id, true, 2);
    }
    s.key("R4C5", false, 2); // F up before P
    s.key("R3C11", true, 2);
    for _ in 0..CHORD_WINDOW_MS {
        s.scan(1);
    }
    assert_eq!(s.chords, 0);
    assert!(s.usages().contains(&key::INSERT));
}

#[test]
fn the_chord_again_while_on_fires_again_and_the_gate_rests_after() {
    let mut s = Sim::new(true);
    for _ in 0..2 {
        strike(&mut s, 3);
        for id in CHORD_IDS {
            s.key(id, false, 1);
        }
        s.key(FN, false, 1);
    }
    assert_eq!(s.chords, 2);
    assert!(s.calm());
}
