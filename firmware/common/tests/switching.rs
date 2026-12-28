//! Protocol 5 on the device side: profile switches at once (held keys keep what they latched), the on-board override, events, recovery,
//! keymap commands over the wire, key modes and the host heartbeat, the stream's activity filter.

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

use steno_common::hid::key;
use steno_common::keymap::{Action, Keyboard};
use steno_common::keymaps::{KeyMode, Keymap, KeymapSet, MtSettings, NUM_LAYERS};
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::modes::{Change, HEARTBEAT_TIMEOUT_MS, Modes};
use steno_common::profile::{NUM_SLOTS, ProfileSet};
use steno_common::protocol::{Request, Response, Status, Target, cmd};
use steno_common::protocol_keymap::{self as pk, ACTIONS_PER_REPORT, Event};
use steno_common::recovery::{COMBO, Detector};
use steno_common::service::{Handled, ProfileService};
use steno_common::stream::{Filter, why};
use steno_common::switch::Source;

fn svc() -> ProfileService {
    ProfileService::from_pages(&[0xFF; 64], &[0xFF; 64])
}

fn activate(s: &mut ProfileService, slot: u8) -> Response {
    match s.handle(&Request::ActivateProfile { slot, focus: false }) {
        Handled::Reply(r) => r,
        h => panic!("{h:?}"),
    }
}

/// A keymap request through the wire both ways, as the vendor task does it.
fn call(s: &mut ProfileService, kb: &Keyboard, req: pk::Request, now: u32) -> pk::Response {
    let raw = req.encode();
    let req = match pk::Request::decode_checked(&raw) {
        Ok(r) => r,
        Err((status, detail)) => {
            return pk::Response::Ack {
                cmd: raw[0],
                status,
                detail,
            };
        }
    };
    let resp = s.handle_keymap(&req, kb, now);
    pk::Response::decode(raw[0], &resp.encode()).expect("answer decodes")
}

const fn ok(c: u8, detail: u16) -> pk::Response {
    pk::Response::Ack {
        cmd: c,
        status: Status::Ok,
        detail,
    }
}

#[test]
fn a_host_switch_happens_at_once_and_is_reported_once() {
    let mut s = svc();
    assert_eq!(
        activate(&mut s, 0),
        Response::Ack {
            cmd: cmd::ACTIVATE_PROFILE,
            status: Status::Ok,
            detail: 0
        }
    );
    assert_eq!(s.engine.active_slot(), 0, "no waiting for keys");
    assert_eq!(s.switch_state(0).pending, None);
    let e = s.take_profile_event().unwrap();
    assert_eq!((e.slot, e.source, e.override_on), (0, Source::Host, false));
    assert_eq!(s.take_profile_event(), None, "once");
    s.on_scan();
    assert_eq!(s.take_profile_event(), None, "and a scan adds nothing");
}

#[test]
fn an_on_board_toggle_overrides_the_host_until_the_next_on_board_toggle() {
    let mut s = svc();
    s.on_scan();
    s.board_toggle(2);
    assert_eq!(s.engine.active_slot(), 2);
    let e = s.take_profile_event().unwrap();
    assert_eq!((e.slot, e.source, e.override_on), (2, Source::Board, true));
    // keymux following the focused window is refused now
    assert_eq!(
        activate(&mut s, 0),
        Response::Ack {
            cmd: cmd::ACTIVATE_PROFILE,
            status: Status::Overridden,
            detail: 2
        }
    );
    assert_eq!(s.engine.active_slot(), 2);
    // another on-board slot: switches, override stays
    s.board_toggle(3);
    assert_eq!(s.engine.active_slot(), 3);
    assert!(s.switch_state(0).override_on);
    // the overriding slot's key again: hands control back, no switch
    s.board_toggle(3);
    assert_eq!(s.engine.active_slot(), 3);
    assert!(!s.switch_state(0).override_on);
    activate(&mut s, 0);
    assert_eq!(s.engine.active_slot(), 0);
}

#[test]
fn recovery_resets_profiles_and_keymaps_and_ends_the_override() {
    let mut s = svc();
    let kb = Keyboard::new();
    let mut a = [Action::Transparent; ACTIONS_PER_REPORT];
    a[0] = Action::NoOp;
    call(
        &mut s,
        &kb,
        pk::Request::SetKeymap {
            slot: 1,
            layer: 0,
            first: 0,
            count: 1,
            actions: a,
        },
        0,
    );
    s.board_toggle(0);
    s.recover();
    assert_eq!(*s.keymap(1).unwrap(), Keymap::default_for_slot(1));
    assert!(!s.switch_state(0).override_on);
    assert_eq!(s.engine.active_slot(), 1);
    assert_eq!(s.boot_slot(), 1);
    let e = s.take_profile_event().unwrap();
    assert_eq!(e.source, Source::Recovery);
    assert_eq!(*s.engine.slot(0).unwrap(), ProfileSet::defaults().slots[0]);
}

#[test]
fn recovery_combo_detection() {
    use steno_common::calib::{CalPage, KeyCal};
    // No calibration: the combo keys' rest levels are unknown, so nothing counts as held (as for the boot key).
    let erased = [0xFFu8; 16];
    let mut raw = [2048u16; NUM_KEYS];
    raw[COMBO[0]] = 3500;
    raw[COMBO[1]] = 500;
    let mut d = Detector::new();
    for _ in 0..10 {
        d.sample(&raw, &erased);
    }
    assert!(!d.requested(), "uncalibrated keys never count as held");

    // Calibrated: past half the travel counts, in either direction.
    let mut keys = [KeyCal {
        rest: 2048,
        bottom: 3500,
        noise: 4,
        noise_bottom: 0,
    }; NUM_KEYS];
    keys[COMBO[1]].bottom = 500;
    let cal = CalPage { keys, radio: false }.serialize();
    let mut d = Detector::new();
    for _ in 0..10 {
        d.sample(&[2048u16; NUM_KEYS], &cal);
    }
    assert!(!d.requested());
    let mut d = Detector::new();
    for i in 0..10 {
        // one hand slipping off once in a while still counts
        let mut r = raw;
        if i == 3 {
            r[COMBO[1]] = 2048;
        }
        d.sample(&r, &cal);
    }
    assert!(d.requested());
    let mut only_one = [2048u16; NUM_KEYS];
    only_one[COMBO[0]] = 3500;
    let mut d = Detector::new();
    d.sample(&only_one, &cal);
    assert!(!d.requested(), "both keys");
    assert_ne!(COMBO[0], key_index("R1C1").unwrap());
}

#[test]
fn keymap_commands_round_trip_over_the_wire() {
    let mut s = svc();
    let kb = Keyboard::new();
    let f = key_index("R4C5").unwrap() as u8;
    let mut a = [Action::Transparent; ACTIONS_PER_REPORT];
    a[0] = Action::ModTap(key::F, key::LSHIFT);
    a[1] = Action::Cmd(9);
    let generation = s.keymap_gen();
    assert_eq!(
        call(
            &mut s,
            &kb,
            pk::Request::SetKeymap {
                slot: 1,
                layer: 0,
                first: f,
                count: 2,
                actions: a
            },
            0
        ),
        ok(pk::cmd::SET_KEYMAP, 2)
    );
    assert_ne!(
        s.keymap_gen(),
        generation,
        "the active slot's keymap changed"
    );
    match call(
        &mut s,
        &kb,
        pk::Request::GetKeymap {
            slot: 1,
            layer: 0,
            first: f,
        },
        0,
    ) {
        pk::Response::Keymap { count, actions, .. } => {
            assert_eq!(count as usize, ACTIONS_PER_REPORT);
            assert_eq!(&actions[..2], &a[..2]);
        }
        r => panic!("{r:?}"),
    }
    // the last report of a layer is short
    match call(
        &mut s,
        &kb,
        pk::Request::GetKeymap {
            slot: 0,
            layer: 2,
            first: (NUM_KEYS - 3) as u8,
        },
        0,
    ) {
        pk::Response::Keymap { count, .. } => assert_eq!(count, 3),
        r => panic!("{r:?}"),
    }
    // refused: bad action (index 1), out-of-range layer, key range past the end
    let mut bad = a;
    bad[1] = Action::Mo(NUM_LAYERS as u8);
    assert_eq!(
        call(
            &mut s,
            &kb,
            pk::Request::SetKeymap {
                slot: 1,
                layer: 0,
                first: 0,
                count: 2,
                actions: bad
            },
            0
        ),
        pk::Response::Ack {
            cmd: pk::cmd::SET_KEYMAP,
            status: Status::BadAction,
            detail: 1
        }
    );
    assert!(matches!(
        call(
            &mut s,
            &kb,
            pk::Request::GetKeymap {
                slot: 1,
                layer: NUM_LAYERS as u8,
                first: 0
            },
            0
        ),
        pk::Response::Ack {
            status: Status::BadLayer,
            ..
        }
    ));
    assert!(matches!(
        call(
            &mut s,
            &kb,
            pk::Request::SetKeymap {
                slot: 1,
                layer: 0,
                first: 70,
                count: 10,
                actions: a
            },
            0
        ),
        pk::Response::Ack {
            status: Status::BadArgument,
            ..
        }
    ));
    // layers, mod-tap settings, key modes
    assert_eq!(
        call(
            &mut s,
            &kb,
            pk::Request::SetLayer {
                slot: 2,
                layer: 4,
                priority: 7
            },
            0
        ),
        ok(pk::cmd::SET_LAYER, 0)
    );
    assert!(matches!(
        call(
            &mut s,
            &kb,
            pk::Request::SetLayer {
                slot: 2,
                layer: 0,
                priority: 7
            },
            0
        ),
        pk::Response::Ack {
            status: Status::BadLayer,
            ..
        }
    ));
    match call(&mut s, &kb, pk::Request::GetLayers { slot: 1 }, 0) {
        pk::Response::Layers { priority, on, .. } => {
            assert_eq!(priority, Keymap::default_for_slot(1).priority);
            assert_eq!(on, 1, "only base is on");
        }
        r => panic!("{r:?}"),
    }
    let mut mt = MtSettings::DEFAULT;
    mt.mt.adaptive_timing = true;
    assert_eq!(
        call(
            &mut s,
            &kb,
            pk::Request::SetModTap {
                slot: 3,
                settings: mt
            },
            0
        ),
        ok(pk::cmd::SET_MOD_TAP, 0)
    );
    assert_eq!(
        call(&mut s, &kb, pk::Request::GetModTap { slot: 3 }, 0),
        pk::Response::ModTap {
            slot: 3,
            settings: mt
        }
    );
    let keys = Target::keys(&[3, 4, 75]);
    assert_eq!(
        call(
            &mut s,
            &kb,
            pk::Request::SetKeyModes {
                slot: 0,
                mode: KeyMode::Raw,
                target: keys
            },
            0
        ),
        ok(pk::cmd::SET_KEY_MODES, 3)
    );
    match call(&mut s, &kb, pk::Request::GetKeyModes { slot: 0 }, 0) {
        pk::Response::KeyModes { modes, .. } => {
            assert_eq!(modes.iter().filter(|&&m| m == KeyMode::Raw).count(), 3);
            assert_eq!(modes[75], KeyMode::Raw);
        }
        r => panic!("{r:?}"),
    }
    assert_eq!(
        call(&mut s, &kb, pk::Request::KeymapDefaults { slot: 1 }, 0),
        ok(pk::cmd::KEYMAP_DEFAULTS, 0)
    );
    assert_eq!(*s.keymap(1).unwrap(), Keymap::default_for_slot(1));
}

#[test]
fn saving_a_slot_takes_its_keymap_and_keeps_the_others_as_stored() {
    let mut s = svc();
    let kb = Keyboard::new();
    let mut a = [Action::Transparent; ACTIONS_PER_REPORT];
    a[0] = Action::Key(key::Z);
    call(
        &mut s,
        &kb,
        pk::Request::SetKeymap {
            slot: 2,
            layer: 3,
            first: 0,
            count: 1,
            actions: a,
        },
        0,
    );
    call(
        &mut s,
        &kb,
        pk::Request::SetKeymap {
            slot: 3,
            layer: 3,
            first: 0,
            count: 1,
            actions: a,
        },
        0,
    );
    let stored = KeymapSet::defaults();
    let page = s.plan_keymap_save(2, Some(stored.clone())).unwrap();
    assert_eq!(page.slots[2].layers[3][0], Action::Key(key::Z));
    assert_eq!(
        page.slots[3], stored.slots[3],
        "unsaved edits of other slots are not written"
    );
    s.commit_keymap_save();
    assert_eq!(s.keymap_page(), 0);
}

#[test]
fn tap_statistics_and_switch_state_over_the_wire() {
    let mut s = svc();
    let mut kb = Keyboard::new();
    let a = key_index("R4C2").unwrap();
    let map = Keymap::default_for_slot(1);
    kb.tick(&map, 1000);
    kb.press_in(&map, a);
    kb.tick(&map, 1060);
    kb.release_in(&map, a);
    match call(&mut s, &kb, pk::Request::GetTapStats { first: a as u8 }, 0) {
        pk::Response::TapStats {
            first,
            count,
            stats,
        } => {
            assert_eq!(first as usize, a);
            assert!(count >= 1);
            assert_eq!(stats[0].samples, 1);
            assert_eq!(stats[0].avg_tap_tenths, 600);
            assert_eq!(stats[0].mt_threshold_ms, 130);
        }
        r => panic!("{r:?}"),
    }
    match call(&mut s, &kb, pk::Request::HostHeartbeat, 5) {
        pk::Response::Switch(st) => {
            assert_eq!(st.active, 1);
            assert!(!st.override_on && !st.raw_on && st.pending.is_none());
            assert_eq!(st.keymap_page, 2, "nothing saved");
        }
        r => panic!("{r:?}"),
    }
}

#[test]
fn raw_keys_go_to_the_host_only_with_a_heartbeat_and_a_key_keeps_its_mode_while_it_is_down() {
    let mut modes = [KeyMode::Normal; NUM_KEYS];
    modes[7] = KeyMode::Raw;
    let none = [false; NUM_KEYS];
    let mut held_8 = none;
    held_8[8] = true;
    let mut held_7 = none;
    held_7[7] = true;
    let mut m = Modes::new();
    assert_eq!(m.update(&modes, 0, &none), Change::None, "no host yet");
    assert!(!m.raw()[7]);
    m.heartbeat(100);
    // an unrelated key is down: the keys that are up still change, there is no waiting for all to be up
    assert_eq!(m.update(&modes, 110, &held_8), Change::RawOn);
    assert!(m.raw()[7] && !m.raw()[8]);
    // heartbeat stops: the raw key stays raw while it is held, normal once it is up
    let late = 100 + HEARTBEAT_TIMEOUT_MS;
    assert_eq!(m.update(&modes, late, &held_7), Change::None);
    assert!(m.raw()[7]);
    assert_eq!(m.update(&modes, late, &none), Change::RawOff);
    assert!(!m.raw()[7]);
    // a key held with the host gone stays a normal key when the host comes back, until it is let go
    m.heartbeat(late + 10);
    assert_eq!(m.update(&modes, late + 10, &held_7), Change::None);
    assert!(!m.raw()[7], "went down as a normal key");
    assert_eq!(m.update(&modes, late + 20, &none), Change::RawOn);
    // the profile changes the key's mode while it is down: the key keeps the old one
    let normal = [KeyMode::Normal; NUM_KEYS];
    assert_eq!(m.update(&normal, late + 30, &held_7), Change::None);
    assert!(m.raw()[7], "still raw while down");
    assert_eq!(m.update(&normal, late + 40, &none), Change::RawOff);
}

#[test]
fn stream_filter_deadband_heartbeat_and_watched_keys() {
    let mut f = Filter::new();
    let mut d = [0u16; NUM_KEYS];
    let down = [false; NUM_KEYS];
    assert_eq!(
        f.check(0, &d, &down, None),
        Some(why::ACTIVITY),
        "off: every paced scan"
    );
    f.set(20, 100);
    assert!(
        f.check(0, &d, &down, None).is_some(),
        "first frame after setting it"
    );
    d[5] = 15;
    assert_eq!(f.check(125, &d, &down, None), None, "inside the deadband");
    d[5] = 25;
    assert_eq!(f.check(250, &d, &down, None), Some(why::ACTIVITY));
    assert_eq!(f.check(375, &d, &down, None), None);
    assert_eq!(
        f.check(100_250, &d, &down, None),
        Some(why::HEARTBEAT),
        "100 ms later"
    );
    // only watched keys count
    let mut w = [false; NUM_KEYS];
    w[9] = true;
    d[5] = 900;
    assert_eq!(f.check(100_400, &d, &down, Some(&w)), None);
    d[9] = 300;
    assert_eq!(f.check(100_500, &d, &down, Some(&w)), Some(why::ACTIVITY));
}

#[test]
fn events_encode_and_are_recognised() {
    let evs = [
        Event::Profile(steno_common::switch::Event {
            slot: 2,
            source: Source::Board,
            override_on: true,
        }),
        Event::Cmd {
            id: 0x1234,
            down: true,
        },
        Event::Raw { on: false },
    ];
    for e in evs {
        let b = e.encode();
        assert!(Event::is_event(&b));
        assert_eq!(Event::decode(&b), Some(e));
    }
    assert!(!Event::is_event(&Request::ProfileInfo.encode()));
    assert!(
        !Event::is_event(&[0x80, 0]),
        "the steno range is not an event"
    );
}

#[test]
fn hostile_bytes_never_panic_the_keymap_decoder() {
    let mut x: u32 = 0x1234_5678;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x
    };
    let mut s = svc();
    let kb = Keyboard::new();
    let mut decoded = 0;
    for _ in 0..50_000 {
        let mut b = [0u8; 64];
        b[0] = 0x61 + (next() % 12) as u8;
        for v in &mut b[1..] {
            *v = (next() % 7) as u8;
        }
        if let Ok(req) = pk::Request::decode_checked(&b) {
            let _ = s.handle_keymap(&req, &kb, 0).encode();
            decoded += 1;
        }
        let _ = pk::Response::decode(b[0], &b);
        let _ = Event::decode(&b);
    }
    assert!(decoded > 5_000, "{decoded}");
    for slot in 0..NUM_SLOTS {
        assert!(
            s.keymap(slot).unwrap().validate().is_ok(),
            "only valid keymaps are ever stored"
        );
    }
}

/// keymux's game mode flag (`GameMode`): in steno and raw the profile stays, whoever holds the override, and the
/// top-left key then goes to gaming instead of typing.
#[test]
fn the_hosts_game_mode_flag_leaves_steno_and_raw_alone() {
    let kb = Keyboard::new();
    let game = |s: &mut ProfileService, mode| call(s, &kb, pk::Request::GameMode { mode }, 0);
    for board_chosen in [true, false] {
        let mut s = svc();
        s.on_scan();
        if board_chosen {
            s.board_toggle(2);
        } else {
            activate(&mut s, 2);
        }
        s.take_profile_event();
        assert_eq!(game(&mut s, 2), ok(pk::cmd::GAME_MODE, 0));
        assert_eq!(game(&mut s, 1), ok(pk::cmd::GAME_MODE, 1));
        assert_eq!(s.engine.active_slot(), 2, "steno stays");
        assert!(s.game_mode());
        assert_eq!(s.switch_state(0).override_on, board_chosen);
        assert_eq!(s.take_profile_event(), None, "nothing switched");
        assert_eq!(
            game(&mut s, 2),
            ok(pk::cmd::GAME_MODE, 1),
            "asking changes nothing"
        );
        // The top-left key: base, which is gaming while the flag is on
        s.board_toggle(1);
        assert_eq!(s.engine.active_slot(), 0);
    }
    let mut s = svc();
    s.on_scan();
    s.enter_raw();
    assert_eq!(game(&mut s, 1), ok(pk::cmd::GAME_MODE, 1));
    assert_eq!(s.engine.active_slot(), 3);
    s.leave_raw();
    assert_eq!(s.engine.active_slot(), 0, "out of raw into gaming");
    assert!(pk::Request::decode_checked(&[pk::cmd::GAME_MODE, 3]).is_err());
}

/// In typing and gaming the flag is the profile: the board moves between the two and the override stays as it was.
#[test]
fn the_hosts_game_mode_flag_moves_between_typing_and_gaming() {
    let kb = Keyboard::new();
    let game = |s: &mut ProfileService, mode| call(s, &kb, pk::Request::GameMode { mode }, 0);
    let mut s = svc();
    s.on_scan();
    // Into steno with the flag on, then the top-left key: gaming, held by the board
    s.board_toggle(2);
    game(&mut s, 1);
    s.board_toggle(1);
    assert_eq!(s.engine.active_slot(), 0);
    assert!(s.switch_state(0).override_on);
    // The game ends
    assert_eq!(game(&mut s, 0), ok(pk::cmd::GAME_MODE, 0));
    assert_eq!(s.engine.active_slot(), 1);
    assert!(
        s.switch_state(0).override_on,
        "the owner's choice still holds"
    );
    assert_eq!(game(&mut s, 1), ok(pk::cmd::GAME_MODE, 1));
    assert_eq!(s.engine.active_slot(), 0);
}
