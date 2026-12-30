//! Only the gaming profile's WASD mode runs, on the board's whole pass (`util::Board`): Fn+G (and `wasd toggle`)
//! steps the gaming profile's mode from any profile; analog and Rocket League take effect only while the gaming
//! profile's keymap is what the keys use (the game mode key, keymux's game window or game mode flag); in typing, in
//! steno (with or without the game mode in the background) and in raw, W A S D type. keymux's host WASD runs only
//! with the gaming profile too, and a stored analog mode of another profile is kept but never runs.

#![allow(clippy::cast_possible_truncation)]

mod util;

use steno_common::engine::HostWasd;
use steno_common::extras::{DEFAULT_WASD_KEYS, WasdMap, WasdMode, WasdState};
use steno_common::hid::key as k;
use steno_common::keymap::Keyboard;
use steno_common::profile::ProfileSet;
use steno_common::protocol::{Request, Response};
use steno_common::protocol_keymap::{self as pk, HostWasdOp};
use steno_common::service::{Handled, ProfileService};
use util::*;

const W: &str = "R3C3";
const A: &str = "R4C2";
const D: &str = "R4C4";
const G: &str = "R4C6";

/// The gaming profile's WASD state (its own, or keymux's while it has one on it).
fn gaming(b: &Board) -> WasdState {
    WasdState::of(&b.svc.engine.gaming_wasd())
}

/// Every slot's own stored state.
fn stored(b: &Board) -> [WasdState; 4] {
    core::array::from_fn(|n| WasdState::of(&b.svc.engine.slot(n).unwrap().extras))
}

/// Fn+G pressed once on the keys.
fn fn_g(b: &mut Board) {
    b.chord(&[FN, G]);
}

/// The game mode key (Fn + top-left).
fn game_key(b: &mut Board) {
    b.chord(&[FN, TOP_LEFT]);
}

/// `id` pressed and let go with nothing else down: whether the host saw its letter, and the stick (x, y) while it
/// was down.
fn press(b: &mut Board, id: &str, usage: u8) -> (bool, (i16, i16)) {
    b.clear();
    b.set(id, true);
    b.wait(3);
    let g = b.svc.engine.gamepad();
    b.set(id, false);
    b.wait(3);
    (b.seen.contains(&usage), (g.x, g.y))
}

/// A keymap (protocol 5) request as the vendor task runs it, then two scans.
fn call(b: &mut Board, req: pk::Request) -> pk::Response {
    let r = b.svc.handle_keymap(&req, &Keyboard::new(), b.ms);
    b.scan();
    b.scan();
    r
}

#[test]
fn the_wasd_keys_are_the_qwerty_ones() {
    assert_eq!(idx(W), DEFAULT_WASD_KEYS[steno_common::extras::W] as usize);
    assert_eq!(idx(A), DEFAULT_WASD_KEYS[steno_common::extras::A] as usize);
    assert_eq!(idx(D), DEFAULT_WASD_KEYS[steno_common::extras::D] as usize);
}

#[test]
fn fn_g_in_typing_or_steno_steps_only_the_gaming_profile() {
    use WasdState::{Analog, Digital, Rocket};
    for slot in [TYPING, STENO, GAMING] {
        let mut b = Board::in_slot(slot, true);
        assert_eq!(gaming(&b), Digital);
        for want in [Analog, Rocket, Digital, Analog] {
            fn_g(&mut b);
            assert_eq!(gaming(&b), want, "slot {slot}");
            assert_eq!(b.slot(), slot, "Fn+G switches no profile");
            assert_eq!(
                stored(&b)[1..],
                [Digital; 3],
                "slot {slot}: typing, steno and raw are never touched"
            );
        }
    }
}

#[test]
fn typing_wasd_types_while_the_gaming_profile_is_analog_or_rocket() {
    let mut b = Board::in_slot(TYPING, true);
    for (presses, mode) in [(1, WasdState::Analog), (1, WasdState::Rocket)] {
        for _ in 0..presses {
            fn_g(&mut b);
        }
        assert_eq!(gaming(&b), mode);
        assert_eq!(b.svc.engine.wasd_mode(), WasdMode::Digital, "{mode:?}");
        for (id, usage) in [(W, k::W), (A, k::A), (D, k::D)] {
            let (typed, stick) = press(&mut b, id, usage);
            assert!(typed, "{id} types in typing with gaming {mode:?}");
            assert_eq!(stick, (0, 0), "{id}: the stick stays put");
        }
    }
}

#[test]
fn the_game_mode_key_turns_the_gamepad_on_and_off() {
    // analog: gaming steers with all four; typing types
    let mut b = Board::in_slot(TYPING, true);
    fn_g(&mut b);
    game_key(&mut b);
    assert_eq!(b.slot(), GAMING);
    let (typed, (_, y)) = press(&mut b, W, k::W);
    assert!(!typed && y != 0, "W is the stick's up in gaming");
    game_key(&mut b);
    assert_eq!(b.slot(), TYPING);
    let (typed, stick) = press(&mut b, W, k::W);
    assert!(
        typed && stick == (0, 0),
        "W types again once the game mode is off"
    );
    // Rocket League: in gaming A steers and W types; in typing both type
    fn_g(&mut b);
    assert_eq!(gaming(&b), WasdState::Rocket);
    game_key(&mut b);
    let (typed, (x, _)) = press(&mut b, A, k::A);
    assert!(!typed && x < 0, "A steers left");
    assert!(press(&mut b, W, k::W).0, "W drives as a key");
    game_key(&mut b);
    let (typed, stick) = press(&mut b, A, k::A);
    assert!(typed && stick == (0, 0));
}

#[test]
fn keymux_game_mode_and_its_game_window_turn_the_gamepad_on_and_off() {
    let mut b = Board::in_slot(TYPING, true);
    fn_g(&mut b);
    // keymux's game mode flag
    call(&mut b, pk::Request::GameMode { mode: 1 });
    assert_eq!(b.slot(), GAMING);
    assert!(!press(&mut b, W, k::W).0, "on the pad");
    call(&mut b, pk::Request::GameMode { mode: 0 });
    assert_eq!(b.slot(), TYPING);
    assert!(press(&mut b, W, k::W).0);
    // keymux's automatic game mode: a game window in front, then a browser
    b.focus(GAMING);
    assert!(!press(&mut b, W, k::W).0);
    b.focus(TYPING);
    assert!(press(&mut b, W, k::W).0);
}

#[test]
fn steno_with_the_game_mode_in_the_background_keeps_wasd_out_of_the_gamepad() {
    let mut b = Board::in_slot(STENO, true);
    fn_g(&mut b);
    assert_eq!(gaming(&b), WasdState::Analog);
    game_key(&mut b);
    assert!(b.svc.game_mode(), "the game mode is on");
    assert_eq!(b.slot(), STENO, "steno stays on top");
    assert_eq!(b.svc.engine.wasd_mode(), WasdMode::Digital);
    b.set(W, true);
    b.wait(3);
    assert!(
        b.svc.engine.outputs()[idx(W)],
        "W is a steno key, not the stick"
    );
    assert!(b.svc.engine.gamepad().is_neutral());
    b.set(W, false);
    b.wait(3);
    // leaving steno goes to the base, gaming with the game mode on: now W is the stick
    b.tap(TOP_LEFT);
    assert_eq!(b.slot(), GAMING);
    let (typed, (_, y)) = press(&mut b, W, k::W);
    assert!(!typed && y != 0);
}

#[test]
fn raw_types_wasd_while_gaming_is_analog() {
    let mut b = Board::in_slot(TYPING, true);
    fn_g(&mut b);
    // Fn + Space three times: raw
    for _ in 0..3 {
        b.chord(&[FN, SPACE]);
    }
    assert_eq!(b.slot(), RAW);
    assert_eq!(b.svc.engine.wasd_mode(), WasdMode::Digital);
    let (typed, stick) = press(&mut b, W, k::W);
    assert!(typed && stick == (0, 0));
}

#[test]
fn keymuxs_host_wasd_runs_only_with_the_gaming_profile() {
    let rocket = |slot| {
        pk::Request::HostWasd(HostWasdOp::Set(HostWasd {
            slot,
            mode: WasdMode::Analog,
            map: WasdMap::ROCKET,
        }))
    };
    let mut b = Board::in_slot(TYPING, true);
    call(&mut b, rocket(0));
    assert_eq!(
        gaming(&b),
        WasdState::Rocket,
        "the gaming profile's, from keymux"
    );
    assert!(press(&mut b, A, k::A).0, "typing still types A");
    b.focus(GAMING);
    let (typed, (x, _)) = press(&mut b, A, k::A);
    assert!(!typed && x < 0, "A steers in gaming");
    assert!(press(&mut b, W, k::W).0);
    b.focus(TYPING);
    assert!(press(&mut b, A, k::A).0);
    // one on typing itself is kept and answered, and changes nothing
    let r = call(&mut b, rocket(1));
    assert!(matches!(r, pk::Response::HostWasd(Some(h)) if h.slot == 1));
    assert_eq!(b.svc.engine.wasd_mode(), WasdMode::Digital);
    let (typed, stick) = press(&mut b, A, k::A);
    assert!(typed && stick == (0, 0));
    // Fn+G from typing ends keymux's on gaming only (it steps the gaming profile)
    call(&mut b, rocket(0));
    fn_g(&mut b);
    assert_eq!(gaming(&b), WasdState::Digital, "from keymux's Rocket: off");
    assert_eq!(b.svc.engine.host_wasd(), None);
}

#[test]
fn a_stored_analog_mode_outside_gaming_is_kept_and_ignored() {
    // a page from before (typing analog, steno Rocket League): it loads, the modes stay stored, the keys type
    let mut set = ProfileSet::defaults();
    set.slots[1].extras.mode = WasdMode::Analog;
    set.slots[2].extras.mode = WasdMode::Analog;
    set.slots[2].extras.map = WasdMap::ROCKET;
    let page = set.serialize();
    let svc = ProfileService::from_pages(&page, &[0xFF; 64]);
    let mut b = Board::with(svc, true);
    assert_eq!(b.slot(), TYPING);
    let (typed, stick) = press(&mut b, W, k::W);
    assert!(
        typed && stick == (0, 0),
        "typing's stored analog does not run"
    );
    let Handled::Reply(Response::Extras { mode, .. }) =
        b.svc.handle(&Request::GetExtras { slot: 1 })
    else {
        panic!()
    };
    assert_eq!(
        mode,
        WasdMode::Analog,
        "still stored, for the host and the page"
    );
    assert_eq!(stored(&b)[2], WasdState::Rocket);
    assert_eq!(gaming(&b), WasdState::Digital);
}
