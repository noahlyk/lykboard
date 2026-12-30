//! Fn+G as the board runs it (`app`'s keymap pass, then `Keyboard::take_toggle` into `Engine::cycle_wasd`): every
//! press steps the gaming slot's WASD at once (digital, analog, Rocket League, digital ...), from whichever profile is
//! active (only gaming's runs), nothing is counted or
//! waited for, other Fn keys between the presses change nothing, and the Fn keys the old Rocket League chord (Fn +
//! ROBGT) held back (F Shift, K Up, L Right, P Insert, the inner left thumb Enter) are in the report on the very scan
//! they go down.
#![allow(clippy::missing_panics_doc)]

use steno_common::engine::Engine;
use steno_common::extras::WasdState;
use steno_common::hid::key;
use steno_common::keymap::{DEFAULT_KEYMAP, Keyboard};
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::profile::ProfileSet;

const fn k(id: &str) -> usize {
    key_index(id).unwrap()
}

const FN: &str = "R6C11";
const G: &str = "R4C6";

/// The keymap side of a full pass and the engine, with slot 0 (gaming) active.
struct Sim {
    kb: Keyboard,
    e: Engine,
    phys: [bool; NUM_KEYS],
    now: u32,
}

impl Sim {
    fn new() -> Self {
        Self::in_slot(0)
    }

    /// The same with `slot` active.
    fn in_slot(slot: u8) -> Self {
        let mut set = ProfileSet::defaults();
        set.boot_slot = slot;
        Self {
            kb: Keyboard::new(),
            e: Engine::new(set),
            phys: [false; NUM_KEYS],
            now: 1000,
        }
    }

    /// One scan `dt` ms after the last: the keymap's presses and releases, then Fn+G's step, as `full_stages` runs
    /// them. The usages the host sees after it.
    fn scan(&mut self, dt: u32) -> Vec<u8> {
        self.now += dt;
        self.kb.tick(&DEFAULT_KEYMAP, self.now);
        for i in 0..NUM_KEYS {
            if self.phys[i] != self.kb.is_pressed(i) {
                if self.phys[i] {
                    self.kb.press_in(&DEFAULT_KEYMAP, i);
                } else {
                    self.kb.release_in(&DEFAULT_KEYMAP, i);
                }
            }
        }
        if self.kb.take_toggle() {
            self.e.cycle_wasd();
        }
        self.kb.reports().keyboard.usages().collect()
    }

    fn key(&mut self, id: &str, down: bool, dt: u32) -> Vec<u8> {
        self.phys[k(id)] = down;
        self.scan(dt)
    }

    fn state(&self) -> WasdState {
        WasdState::of(&self.e.slot(0).unwrap().extras)
    }

    /// G down (Fn held): the state right after that scan; then G up.
    fn tap_g(&mut self, gap: u32) -> WasdState {
        self.key(G, true, gap);
        let s = self.state();
        self.key(G, false, 1);
        s
    }
}

#[test]
fn every_fn_g_press_steps_at_once_off_analog_rocket_off() {
    use WasdState::{Analog, Digital, Rocket};
    for gap in [1, 50, 300, 800, 5000] {
        let mut s = Sim::new();
        assert_eq!(s.state(), Digital);
        s.key(FN, true, 1);
        let seen: Vec<_> = (0..7).map(|_| s.tap_g(gap)).collect();
        assert_eq!(
            seen,
            [Analog, Rocket, Digital, Analog, Rocket, Digital, Analog],
            "{gap} ms apart: the step is on the scan G goes down"
        );
    }
}

#[test]
fn every_fn_g_press_in_typing_or_steno_steps_the_gaming_slot_and_no_other() {
    use WasdState::{Analog, Digital, Rocket};
    for slot in [1u8, 2] {
        let mut s = Sim::in_slot(slot);
        s.key(FN, true, 1);
        let seen: Vec<_> = (0..4).map(|_| s.tap_g(50)).collect();
        assert_eq!(seen, [Analog, Rocket, Digital, Analog], "slot {slot}");
        assert_eq!(s.e.active_slot(), slot as usize, "no profile switch");
        for n in 1..4 {
            assert_eq!(
                WasdState::of(&s.e.slot(n).unwrap().extras),
                Digital,
                "slot {slot}: slot {n} untouched"
            );
        }
        // the keys of the active slot still type W (the engine compiles digital outside gaming)
        let mut depth = [0u16; NUM_KEYS];
        depth[k("R3C3")] = 1000;
        assert!(s.e.process(&depth)[k("R3C3")], "slot {slot}: W is a key");
        assert!(s.e.gamepad().is_neutral());
    }
}

#[test]
fn g_held_steps_once_and_fn_let_go_in_between_changes_nothing() {
    let mut s = Sim::new();
    s.key(FN, true, 1);
    s.key(G, true, 1);
    for _ in 0..200 {
        s.scan(1);
    }
    assert_eq!(s.state(), WasdState::Analog, "a held G is one press");
    s.key(G, false, 1);
    s.key(FN, false, 1);
    s.key(FN, true, 1);
    assert_eq!(s.tap_g(1), WasdState::Rocket);
    // G without Fn is the letter and no step
    s.key(FN, false, 1);
    assert_eq!(s.key(G, true, 1), [key::G]);
    s.key(G, false, 1);
    assert_eq!(s.state(), WasdState::Rocket);
}

#[test]
fn other_fn_keys_between_the_presses_neither_count_nor_reset() {
    let mut s = Sim::new();
    s.key(FN, true, 1);
    assert_eq!(s.tap_g(1), WasdState::Analog);
    // Fn+K (Up) between: the next G is still the next step
    assert_eq!(s.key("R4C9", true, 1), [key::UP]);
    s.key("R4C9", false, 1);
    assert_eq!(s.state(), WasdState::Analog);
    assert_eq!(s.tap_g(1), WasdState::Rocket);
    assert_eq!(s.key("R4C10", true, 1), [key::RIGHT]);
    s.key("R4C10", false, 1);
    assert_eq!(s.tap_g(1), WasdState::Digital);
}

#[test]
fn fn_keys_of_the_old_chord_go_on_the_scan_they_go_down() {
    // (key, its Fn usage): F Shift, K Up, L Right, P Insert; the inner left thumb is transparent under Fn (Enter)
    for (id, usage) in [
        ("R4C5", key::LSHIFT),
        ("R4C9", key::UP),
        ("R4C10", key::RIGHT),
        ("R3C11", key::INSERT),
        ("T2", key::ENTER),
    ] {
        let mut s = Sim::new();
        s.key(FN, true, 1);
        let mut on = s.key(id, true, 1);
        on.sort_unstable();
        assert_eq!(on, [usage], "{id}: in the report on its own press scan");
        assert!(
            s.key(id, false, 1).is_empty(),
            "{id}: and gone on its release scan"
        );
    }
    // the five together, one per scan: each is down from its own scan, none is held back
    let mut s = Sim::new();
    s.key(FN, true, 1);
    let mut want = Vec::new();
    for (id, usage) in [
        ("R4C5", key::LSHIFT),
        ("T2", key::ENTER),
        ("R4C9", key::UP),
        ("R4C10", key::RIGHT),
        ("R3C11", key::INSERT),
    ] {
        want.push(usage);
        want.sort_unstable();
        let mut got = s.key(id, true, 1);
        got.sort_unstable();
        assert_eq!(got, want, "after {id}");
    }
    assert_eq!(
        s.state(),
        WasdState::Digital,
        "and they change no WASD mode"
    );
}
