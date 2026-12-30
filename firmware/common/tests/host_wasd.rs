//! The host's WASD (`HostWasd`, 0x6F): keymux's mode and map for one slot, for the game in front. It runs in place of
//! the slot's own while that slot is active, is never saved, and ends when cleared, when the host's heartbeat stops,
//! with Fn + G, or with the recovery combo.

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
    clippy::large_types_passed_by_value,
    clippy::missing_const_for_fn
)]

use steno_common::engine::{Engine, HostWasd};
use steno_common::extras::{D, DEFAULT_WASD_KEYS, S, W, WasdMap, WasdMode, WasdState, WasdTarget};
use steno_common::keymap::Keyboard;
use steno_common::keytable::NUM_KEYS;
use steno_common::modes::HEARTBEAT_TIMEOUT_MS;
use steno_common::profile::{PAGE_BYTES, ProfileError, ProfileSet};
use steno_common::protocol::{Request, Response, Status};
use steno_common::protocol_keymap::{self as pk, HostWasdOp};
use steno_common::service::{Handled, ProfileService};

const W_: usize = DEFAULT_WASD_KEYS[W] as usize;
const S_: usize = DEFAULT_WASD_KEYS[S] as usize;
const D_: usize = DEFAULT_WASD_KEYS[D] as usize;

const fn racing(slot: u8) -> HostWasd {
    HostWasd {
        slot,
        mode: WasdMode::Analog,
        map: WasdMap::RACING,
    }
}

struct Sim {
    e: Engine,
    depth: [u16; NUM_KEYS],
}

impl Sim {
    /// Booted in `slot`, every slot's WASD the defaults (digital).
    fn new(slot: u8) -> Self {
        let mut set = ProfileSet::defaults();
        set.boot_slot = slot;
        Self {
            e: Engine::new(set),
            depth: [0; NUM_KEYS],
        }
    }

    fn scan(&mut self, keys: &[(usize, u16)]) -> [bool; NUM_KEYS] {
        for &(k, d) in keys {
            self.depth[k] = d;
        }
        let d = self.depth;
        *self.e.process(&d)
    }
}

#[test]
fn the_hosts_wasd_runs_in_place_of_the_slots_own_and_hands_the_keys_back() {
    let mut s = Sim::new(0);
    let out = s.scan(&[(W_, 1000)]);
    assert!(out[W_], "the slot's own: plain keys");
    s.e.set_host_wasd(Some(racing(0))).unwrap();
    let out = s.scan(&[]);
    assert_eq!(s.e.wasd_mode(), WasdMode::Analog);
    assert!(!out[W_], "the key goes to the gamepad at once");
    let g = s.e.gamepad();
    assert!(g.rt > 0 && g.lt == 0, "W is the right trigger: {g:?}");
    s.scan(&[(W_, 0), (D_, 1000), (S_, 1000)]);
    let g = s.e.gamepad();
    assert_eq!(g.x, 32767, "D steers right");
    assert!(g.lt > 0, "S is the left trigger");
    // Cleared while D is held: no stray press, the stick is released
    s.e.set_host_wasd(None).unwrap();
    let out = s.scan(&[]);
    assert_eq!(s.e.wasd_mode(), WasdMode::Digital);
    assert!(!out[D_], "still held: silent until it is let go");
    assert!(s.e.gamepad().is_neutral());
    s.scan(&[(D_, 0), (S_, 0)]);
    let out = s.scan(&[(D_, 1000)]);
    assert!(out[D_], "a fresh press is a press");
    // The slot's own setting never changed; what is in force is the host's while it is set
    assert_eq!(s.e.slot(0).unwrap().extras.mode, WasdMode::Digital);
    s.e.set_host_wasd(Some(racing(0))).unwrap();
    let e = s.e.extras_in_force(0).unwrap();
    assert_eq!((e.mode, e.map), (WasdMode::Analog, WasdMap::RACING));
    assert_eq!(s.e.extras_in_force(1).unwrap().mode, WasdMode::Digital);
    assert_eq!(s.e.slot(0).unwrap().extras.mode, WasdMode::Digital);
    assert_eq!(s.e.slot(0).unwrap().extras.map, WasdMap::STICK);
}

#[test]
fn the_hosts_wasd_holds_only_in_its_slot() {
    let mut s = Sim::new(1);
    s.e.set_host_wasd(Some(racing(0))).unwrap();
    s.scan(&[]);
    assert_eq!(
        s.e.wasd_mode(),
        WasdMode::Digital,
        "typing is not the game's slot"
    );
    for (slot, mode) in [
        (0, WasdMode::Analog),
        (2, WasdMode::Digital),
        (0, WasdMode::Analog),
        (1, WasdMode::Digital),
    ] {
        s.e.activate(slot).unwrap();
        s.scan(&[]);
        assert_eq!(s.e.wasd_mode(), mode, "slot {slot}");
    }
    assert_eq!(s.e.host_wasd(), Some(racing(0)), "kept over the switches");
    assert_eq!(
        s.e.set_host_wasd(Some(racing(4))),
        Err(ProfileError::BadSlot)
    );
    assert_eq!(
        s.e.host_wasd(),
        Some(racing(0)),
        "a refused set changes nothing"
    );
}

#[test]
fn fn_g_ends_the_hosts_wasd_and_steps_from_what_the_keys_did() {
    // the host's analog (racing) in force, the slot's own digital stick: Fn+G is the step after analog, Rocket League
    let mut s = Sim::new(0);
    s.e.set_host_wasd(Some(racing(0))).unwrap();
    s.scan(&[]);
    assert_eq!(s.e.cycle_wasd(), WasdState::Rocket, "analog was in force");
    s.scan(&[]);
    assert_eq!(s.e.host_wasd(), None);
    assert!(
        s.e.slot(0).unwrap().extras.is_rocket(),
        "the slot's own now"
    );
    // and on round the cycle from there: digital with the slot's own map back (stick), then analog
    assert_eq!(s.e.cycle_wasd(), WasdState::Digital);
    assert_eq!(s.e.slot(0).unwrap().extras.map, WasdMap::STICK);
    assert_eq!(s.e.cycle_wasd(), WasdState::Analog);
    // On another slot it is not touched
    s.e.set_host_wasd(Some(racing(2))).unwrap();
    assert_eq!(s.e.cycle_wasd(), WasdState::Rocket);
    assert_eq!(s.e.host_wasd(), Some(racing(2)));
    // the host's digital in force over the slot's own Rocket League: the step after digital, analog with the stick
    s.e.set_host_wasd(Some(HostWasd {
        slot: 0,
        mode: WasdMode::Digital,
        map: WasdMap::STICK,
    }))
    .unwrap();
    assert_eq!(s.e.cycle_wasd(), WasdState::Analog);
    assert_eq!(s.e.host_wasd(), None);
    assert_eq!(s.e.slot(0).unwrap().extras.map, WasdMap::STICK);
}

fn svc() -> ProfileService {
    ProfileService::from_page(&[0xFF; PAGE_BYTES])
}

/// A keymap request through the wire both ways, as the vendor task does it.
fn call(s: &mut ProfileService, req: pk::Request, now: u32) -> pk::Response {
    let kb = Keyboard::new();
    let req = match pk::Request::decode_checked(&req.encode()) {
        Ok(r) => r,
        Err((status, detail)) => {
            return pk::Response::Ack {
                cmd: req.encode()[0],
                status,
                detail,
            };
        }
    };
    let answer = s.handle_keymap(&req, &kb, now).encode();
    pk::Response::decode(answer[0], &answer).unwrap()
}

#[test]
fn host_wasd_over_the_wire_sets_asks_and_clears() {
    let mut s = svc();
    let set = |w| pk::Request::HostWasd(HostWasdOp::Set(w));
    let ask = pk::Request::HostWasd(HostWasdOp::Ask);
    let clear = pk::Request::HostWasd(HostWasdOp::Clear);
    assert_eq!(call(&mut s, ask, 0), pk::Response::HostWasd(None));
    let rocket = HostWasd {
        slot: 0,
        mode: WasdMode::Analog,
        map: WasdMap::of([
            WasdTarget::Off,
            WasdTarget::Stick,
            WasdTarget::Off,
            WasdTarget::Stick,
        ]),
    };
    assert_eq!(
        call(&mut s, set(rocket), 0),
        pk::Response::HostWasd(Some(rocket))
    );
    assert_eq!(call(&mut s, ask, 10), pk::Response::HostWasd(Some(rocket)));
    assert_eq!(s.engine.host_wasd(), Some(rocket));
    assert_eq!(call(&mut s, clear, 20), pk::Response::HostWasd(None));
    assert_eq!(s.engine.host_wasd(), None);
    // The bytes keymux sends (its `wire::host_wasd`)
    let mut b = [0u8; 64];
    b[..5].copy_from_slice(&[pk::cmd::HOST_WASD, 1, 0, 1, 0x21]);
    assert_eq!(pk::Request::decode_checked(&b), Ok(set(racing(0))));
    let answer = pk::Response::HostWasd(Some(racing(0))).encode();
    assert_eq!(&answer[..6], &[pk::cmd::HOST_WASD, 0, 1, 0, 1, 0x21]);
    let mut alone = [0u8; 64];
    alone[0] = pk::cmd::HOST_WASD;
    assert_eq!(
        pk::Request::decode_checked(&alone),
        Ok(clear),
        "a clear is the command alone"
    );
    // Refused: no such slot, no such mode, no such op
    for (bytes, status) in [
        ([pk::cmd::HOST_WASD, 1, 4, 1, 0], Status::BadSlot),
        ([pk::cmd::HOST_WASD, 1, 0, 2, 0], Status::BadArgument),
        ([pk::cmd::HOST_WASD, 3, 0, 0, 0], Status::BadArgument),
    ] {
        assert_eq!(
            pk::Request::decode_checked(&bytes).map_err(|e| e.0),
            Err(status),
            "{bytes:?}"
        );
    }
}

#[test]
fn the_hosts_wasd_ends_when_its_heartbeat_stops_and_a_set_counts_as_one() {
    let mut s = svc();
    // Before any heartbeat: the set itself says the host is there
    call(
        &mut s,
        pk::Request::HostWasd(HostWasdOp::Set(racing(0))),
        100,
    );
    s.host_tick(100 + HEARTBEAT_TIMEOUT_MS - 1);
    assert_eq!(s.engine.host_wasd(), Some(racing(0)));
    // Heartbeats keep it
    let mut t = 100;
    for _ in 0..10 {
        t += 1000;
        call(&mut s, pk::Request::HostHeartbeat, t);
        s.host_tick(t + 500);
        assert_eq!(s.engine.host_wasd(), Some(racing(0)), "at {t}");
    }
    // They stop: gone after the timeout
    s.host_tick(t + HEARTBEAT_TIMEOUT_MS - 1);
    assert_eq!(s.engine.host_wasd(), Some(racing(0)));
    s.host_tick(t + HEARTBEAT_TIMEOUT_MS);
    assert_eq!(s.engine.host_wasd(), None);
}

#[test]
fn the_hosts_wasd_is_never_saved_nor_shown_as_the_slots_own() {
    let mut s = svc();
    call(&mut s, pk::Request::HostWasd(HostWasdOp::Set(racing(0))), 0);
    let reply = |h: Handled| match h {
        Handled::Reply(r) => r,
        other => panic!("{other:?}"),
    };
    let Response::Extras { mode, map, .. } = reply(s.handle(&Request::GetExtras { slot: 0 }))
    else {
        panic!()
    };
    assert_eq!((mode, map), (WasdMode::Digital, WasdMap::STICK));
    let Handled::Save { slot } = s.handle(&Request::SaveProfile { slot: 0 }) else {
        panic!()
    };
    let page = s.plan_save(slot, None).unwrap().serialize();
    let back = ProfileSet::deserialize(&page).unwrap();
    assert_eq!(back.slots[0].extras.mode, WasdMode::Digital);
    assert_eq!(back.slots[0].extras.map, WasdMap::STICK);
    assert_eq!(
        s.engine.host_wasd(),
        Some(racing(0)),
        "the save leaves it on"
    );
    // The recovery combo ends it with everything else
    s.recover();
    assert_eq!(s.engine.host_wasd(), None);
}

/// Rocket League (keymux's `board_wasd: Rocket`): A and D steer on the stick, W and S keep typing; the A/D purple and
/// Fn+G see it as Rocket League mode, and the owner's Fn+G steps on from it (to digital) and ends it.
#[test]
fn the_hosts_rocket_steers_with_a_d_and_leaves_w_s_typing() {
    let mut s = Sim::new(0);
    let rocket = HostWasd {
        slot: 0,
        mode: WasdMode::Analog,
        map: WasdMap::ROCKET,
    };
    s.e.set_host_wasd(Some(rocket)).unwrap();
    let out = s.scan(&[(W_, 1000), (D_, 1000)]);
    assert!(out[W_], "W types");
    assert!(!out[D_], "D steers");
    assert_eq!(s.e.gamepad().x, 32767);
    assert!(s.e.rocket(), "what the indicators and Fn+G see");
    assert!(s.e.extras_in_force(0).unwrap().is_rocket());
    assert!(
        !s.e.slot(0).unwrap().extras.is_rocket(),
        "the slot's own is untouched"
    );
    // Fn+G on the board: the step after Rocket League, digital, as the slot's own; the host's ends. W keeps typing,
    // D (held, on the pad until now) stays silent until let go
    assert_eq!(s.e.cycle_wasd(), WasdState::Digital);
    assert_eq!(s.e.host_wasd(), None);
    let out = s.scan(&[]);
    assert!(out[W_] && !out[D_]);
    assert!(s.e.gamepad().is_neutral());
    s.scan(&[(W_, 0), (D_, 0)]);
    assert!(!s.e.rocket());
    assert!(s.scan(&[(D_, 1000)])[D_], "D types again");
}
