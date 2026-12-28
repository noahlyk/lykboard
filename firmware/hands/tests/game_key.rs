//! Fn + the top-left key (the game mode key) as the fingers press it: through the depths, in every profile. One
//! press is one game mode change; Fn's layer stays on while Fn is held, through the profile switch the key makes;
//! a key held through the switch keeps what it went down as and never fires again (keymux's layer rules,
//! `docs/USAGE.md`).

#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

mod util;

use steno_common::engine::KeyTarget;
use steno_common::hid::key as k;
use steno_common::keymaps::LAYER_FN;
use steno_common::profile::{KeyParams, RtMode, field};
use util::*;

/// Arrow left on Fn + H.
const H: &str = "R4C7";

/// What changed while a script ran: every game mode and slot seen, in order; how often the keymap saw Fn and the
/// top-left key go down; the scans Fn's layer was off while the keymap had Fn down.
#[derive(Debug, Default)]
struct Seen {
    games: Vec<bool>,
    slots: Vec<usize>,
    /// Fn, top-left: key-downs the keymap got
    presses: [u32; 2],
    down: [bool; 2],
    fn_lost: u32,
}

impl Seen {
    fn start(b: &Board) -> Self {
        Self {
            games: vec![b.svc.game_mode()],
            slots: vec![b.slot()],
            ..Self::default()
        }
    }

    fn note(&mut self, b: &Board) {
        let (g, s) = (b.svc.game_mode(), b.slot());
        if self.games.last() != Some(&g) {
            self.games.push(g);
        }
        if self.slots.last() != Some(&s) {
            self.slots.push(s);
        }
        for (n, id) in [FN, TOP_LEFT].into_iter().enumerate() {
            let d = b.kb.is_pressed(idx(id));
            if d && !self.down[n] {
                self.presses[n] += 1;
            }
            self.down[n] = d;
        }
        if b.kb.is_pressed(idx(FN)) && !b.kb.layers().contains(&LAYER_FN) {
            self.fn_lost += 1;
        }
    }
}

/// Key `id` at depth `d` (thousandths; 0 lets it go), one scan, noted.
fn at(b: &mut Board, seen: &mut Seen, id: &str, d: u16) {
    if d == 0 {
        b.set(id, false);
    } else {
        b.set_depth(id, d);
    }
    seen.note(b);
}

/// The same key through these depths, a scan each, then `hold` scans at the last one.
fn ramp(b: &mut Board, seen: &mut Seen, id: &str, depths: &[u16], hold: u32) {
    for &d in depths {
        at(b, seen, id, d);
    }
    for _ in 0..hold {
        b.scan();
        seen.note(b);
    }
}

/// Down to the bottom (steno actuates at 90 %) and back up, through every profile's thresholds.
const DOWN: [u16; 9] = [100, 150, 200, 250, 300, 400, 550, 700, 960];
const UP: [u16; 9] = [700, 550, 400, 300, 250, 200, 150, 100, 0];

/// Fn down, the top-left key down, both let go in `order` (Fn last if `fn_last`), every key through its depths.
fn fn_game(b: &mut Board, fn_last: bool) -> Seen {
    let mut seen = Seen::start(b);
    ramp(b, &mut seen, FN, &DOWN, 5);
    ramp(b, &mut seen, TOP_LEFT, &DOWN, 20);
    let (first, second) = if fn_last {
        (TOP_LEFT, FN)
    } else {
        (FN, TOP_LEFT)
    };
    ramp(b, &mut seen, first, &UP, 5);
    ramp(b, &mut seen, second, &UP, 30);
    seen
}

#[test]
fn fn_top_left_changes_the_game_mode_once_from_typing_and_from_gaming() {
    for (start, after) in [(TYPING, GAMING), (GAMING, TYPING)] {
        for fn_last in [true, false] {
            let mut b = Board::in_slot(start, false);
            b.clear();
            let seen = fn_game(&mut b, fn_last);
            let was = start == GAMING;
            assert_eq!(
                seen.games,
                [was, !was],
                "from {start}, Fn last {fn_last}: one change"
            );
            assert_eq!(
                seen.slots,
                [start, after],
                "from {start}, Fn last {fn_last}: one switch"
            );
            assert_eq!(
                seen.fn_lost, 0,
                "from {start}, Fn last {fn_last}: Fn's layer stays on"
            );
            assert_eq!(
                seen.presses,
                [1, 1],
                "from {start}, Fn last {fn_last}: each key went down once"
            );
            assert!(
                b.reports.is_empty(),
                "from {start}: nothing typed, {:?}",
                b.reports
            );
            assert_eq!(b.kb.layers(), [0], "every layer off once Fn is up");
        }
    }
}

#[test]
fn fn_top_left_in_steno_changes_only_the_game_mode_once() {
    for fn_last in [true, false] {
        let mut b = Board::in_slot(STENO, true);
        b.clear();
        let seen = fn_game(&mut b, fn_last);
        assert_eq!(seen.games, [false, true], "Fn last {fn_last}");
        assert_eq!(seen.slots, [STENO], "steno stays");
        assert_eq!(seen.fn_lost, 0);
        assert_eq!(seen.presses, [1, 1], "Fn last {fn_last}");
        // the base profile is gaming now
        b.tap(TOP_LEFT);
        assert_eq!(b.slot(), GAMING);
    }
}

/// The finger that pressed the game key lightly in gaming (past gaming's 12 % actuation, short of typing's 35 %
/// release point) is still on the key when typing takes over: it neither lets go nor presses again there.
#[test]
fn a_light_press_in_gaming_is_not_read_again_by_typing_thresholds() {
    let mut b = Board::in_slot(GAMING, false);
    b.clear();
    let mut seen = Seen::start(&b);
    ramp(&mut b, &mut seen, FN, &[100, 200, 250], 5);
    ramp(&mut b, &mut seen, TOP_LEFT, &[100, 200, 250], 5);
    assert_eq!(seen.slots, [GAMING, TYPING]);
    // both keys held where typing would call them up; then pressed on past typing's actuation
    ramp(&mut b, &mut seen, TOP_LEFT, &[300, 450, 600, 800], 10);
    ramp(&mut b, &mut seen, FN, &[300, 450, 600], 10);
    assert_eq!(seen.games, [true, false], "one change");
    assert_eq!(seen.slots, [GAMING, TYPING], "one switch");
    assert_eq!(seen.fn_lost, 0, "Fn's layer on all along");
    assert_eq!(
        seen.presses,
        [1, 1],
        "neither key let go or pressed again by the switch"
    );
    assert!(b.kb.is_pressed(idx(FN)) && b.kb.is_pressed(idx(TOP_LEFT)));
    // let go: the release points are gaming's, where the keys went down; nothing fires on the way up
    ramp(&mut b, &mut seen, TOP_LEFT, &UP, 5);
    ramp(&mut b, &mut seen, FN, &UP, 5);
    assert_eq!(seen.games, [true, false]);
    assert_eq!(seen.presses, [1, 1]);
    assert!(b.reports.is_empty(), "{:?}", b.reports);
}

/// Fn held through the switch: the next key pressed with it is still read on Fn's layer, in the new profile.
#[test]
fn fn_held_through_the_switch_still_gives_its_layer_to_the_next_key() {
    for start in [TYPING, GAMING] {
        let mut b = Board::in_slot(start, false);
        b.clear();
        let mut seen = Seen::start(&b);
        ramp(&mut b, &mut seen, FN, &DOWN, 5);
        ramp(&mut b, &mut seen, TOP_LEFT, &DOWN, 5);
        ramp(&mut b, &mut seen, TOP_LEFT, &UP, 5);
        assert_ne!(b.slot(), start);
        b.clear();
        b.set(H, true);
        b.wait(3);
        b.set(H, false);
        b.wait(3);
        assert_eq!(
            b.reports,
            [vec![k::LEFT], vec![]],
            "from {start}: Fn + H is Left"
        );
        ramp(&mut b, &mut seen, FN, &UP, 5);
        assert_eq!(seen.games.len(), 2, "from {start}: {:?}", seen.games);
        assert_eq!(seen.fn_lost, 0, "from {start}");
    }
}

/// Rapid trigger on (not auto) for both keys in both profiles: a press that does not lift is one press.
#[test]
fn fn_top_left_with_rapid_trigger_on_changes_the_game_mode_once() {
    for start in [TYPING, GAMING] {
        let mut b = Board::in_slot(start, false);
        for slot in [GAMING, TYPING] {
            let params = KeyParams::typing().with_mode(RtMode::On);
            b.svc
                .engine
                .set_key_params(
                    slot,
                    field::RAPID_TRIGGER,
                    KeyTarget::List(&[idx(FN), idx(TOP_LEFT)]),
                    &params,
                )
                .unwrap();
        }
        b.clear();
        let seen = fn_game(&mut b, true);
        let was = start == GAMING;
        assert_eq!(seen.games, [was, !was], "from {start}");
        assert_eq!(seen.fn_lost, 0, "from {start}");
        assert_eq!(seen.presses, [1, 1], "from {start}");
    }
}

/// Noise on held keys (a finger is never still): one change, whatever the depths and the order.
#[test]
fn fn_top_left_with_noisy_fingers_changes_the_game_mode_once() {
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> i32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % 41) as i32 - 20
        }
    }
    // depth at time t of a key pressed at `down` and let go at `up`, `ramp` ms each way, held at `hold` +- noise
    let depth = |t: i32, down: i32, up: i32, hold: i32, ramp: i32, n: i32| -> u16 {
        let d = if t < down {
            0
        } else if t < down + ramp {
            hold * (t - down) / ramp
        } else if t < up {
            hold + n
        } else if t < up + ramp {
            hold * (up + ramp - t) / ramp
        } else {
            0
        };
        d.clamp(0, 1000) as u16
    };
    let (fnk, tl) = (idx(FN), idx(TOP_LEFT));
    for start in [TYPING, GAMING] {
        for seed in 1..120u64 {
            let mut r = Rng(seed * 7919);
            let mut b = Board::in_slot(start, false);
            let mut seen = Seen::start(&b);
            let s = seed as i32;
            // past the actuation of the profile the keys go down in (typing 40 %, gaming 12 %), up to the bottom
            let low = if start == TYPING { 450 } else { 150 };
            let (fn_hold, tl_hold, ramp) = (
                low + s * 37 % (980 - low),
                low + s * 53 % (980 - low),
                5 + s % 40,
            );
            let fn_up = if seed % 2 == 0 { 200 } else { 120 };
            for t in 0..400 {
                let (nf, nt) = (r.next(), r.next());
                for (key, d) in [
                    (fnk, depth(t, 10, fn_up, fn_hold, ramp, nf)),
                    (tl, depth(t, 60, 160, tl_hold, ramp, nt)),
                ] {
                    b.held[key] = d > 0;
                    b.partial[key] = Some(d.max(1));
                }
                b.scan();
                seen.note(&b);
            }
            let was = start == GAMING;
            assert_eq!(
                seen.games,
                [was, !was],
                "from {start}, seed {seed} (Fn {fn_hold}, top-left {tl_hold}, ramp {ramp})"
            );
            assert_eq!(seen.presses, [1, 1], "from {start}, seed {seed}");
            assert_eq!(seen.fn_lost, 0, "from {start}, seed {seed}");
        }
    }
}
