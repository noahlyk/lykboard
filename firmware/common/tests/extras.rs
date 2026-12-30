//! Analog WASD, depth binds, the Fn toggle, the wire format and the saved page of the extras.
//! Analog WASD, depth binds, the Fn toggle, the wire format and the saved page of the extras.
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

use steno_common::engine::Engine;
use steno_common::extras::*;
use steno_common::gamepad::GamepadReport;
use steno_common::hid::key;
use steno_common::keymap::{Action, Keyboard, resolve};
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::profile::*;
use steno_common::protocol::*;
use steno_common::service::{Handled, ProfileService};
use steno_common::stick::StickSocd;

const W_: usize = DEFAULT_WASD_KEYS[W] as usize;
const A_: usize = DEFAULT_WASD_KEYS[A] as usize;
const S_: usize = DEFAULT_WASD_KEYS[S] as usize;
const D_: usize = DEFAULT_WASD_KEYS[D] as usize;
const E_: usize = 5; // any key that is not WASD

struct Sim {
    e: Engine,
    depth: [u16; NUM_KEYS],
}

impl Sim {
    /// Slot 0 (gaming) active, with `extras`.
    fn new(extras: Extras) -> Self {
        let mut set = ProfileSet::defaults();
        set.boot_slot = 0;
        set.slots[0].extras = extras;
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

const fn analog() -> Extras {
    Extras {
        mode: WasdMode::Analog,
        ..Extras::new()
    }
}

#[test]
fn digital_is_the_default_and_the_stick_stays_neutral() {
    let mut s = Sim::new(Extras::new());
    let out = s.scan(&[(W_, 1000), (D_, 1000)]);
    assert!(out[W_] && out[D_], "ordinary keys");
    assert!(s.e.gamepad().is_neutral());
    assert!(s.e.taps().0.iter().all(|&b| b == 0));
}

#[test]
fn analog_mode_moves_the_stick_and_silences_the_keys() {
    let mut s = Sim::new(analog());
    let out = s.scan(&[(D_, 1000)]);
    assert!(!out[D_], "no keyboard output in analog mode");
    assert_eq!(
        s.e.gamepad(),
        GamepadReport {
            x: 32767,
            ..GamepadReport::ZERO
        }
    );
    s.scan(&[(D_, 0), (A_, 500)]);
    let g = s.e.gamepad();
    assert!(g.x < -16000 && g.x > -16500, "half a push left: {}", g.x);
    s.scan(&[(A_, 0), (W_, 1000)]);
    assert_eq!(s.e.gamepad().y, -32767, "W is up");
    s.scan(&[(W_, 0), (S_, 1000)]);
    assert_eq!(s.e.gamepad().y, 32767);
    s.scan(&[(S_, 0)]);
    assert!(s.e.gamepad().is_neutral());
}

#[test]
fn analog_depth_follows_the_scaled_depth_not_a_threshold() {
    let mut s = Sim::new(analog());
    let mut last = 0;
    for d in (0..=1000).step_by(50) {
        s.scan(&[(D_, d)]);
        let x = s.e.gamepad().x;
        assert!(x >= last, "monotonic at {d}");
        last = x;
    }
    assert_eq!(last, 32767);
}

#[test]
fn other_keys_are_not_touched_in_analog_mode() {
    let mut s = Sim::new(analog());
    let out = s.scan(&[(E_, 1000), (D_, 1000)]);
    assert!(out[E_]);
}

#[test]
fn any_four_keys_can_be_the_stick() {
    let mut e = analog();
    e.wasd = [10, 11, 12, 13];
    let mut s = Sim::new(e);
    let out = s.scan(&[(13, 1000), (D_, 1000)]);
    assert_eq!(s.e.gamepad().x, 32767);
    assert!(!out[13]);
    assert!(out[D_], "the old D is an ordinary key now");
}

#[test]
fn toggle_hands_the_keys_over_without_a_stray_press() {
    let mut s = Sim::new(Extras::new());
    s.scan(&[(D_, 1000)]);
    assert!(s.e.outputs()[D_]);
    // to analog: the key output is gone on the very next scan, the stick takes over
    assert_eq!(s.e.cycle_wasd(), WasdState::Analog);
    let out = s.scan(&[]);
    assert!(!out[D_]);
    assert_eq!(s.e.gamepad().x, 32767);
    assert_eq!(s.e.wasd_mode(), WasdMode::Analog);
    // Rocket League: D still steers
    assert_eq!(s.e.cycle_wasd(), WasdState::Rocket);
    let out = s.scan(&[]);
    assert!(!out[D_]);
    assert_eq!(s.e.gamepad().x, 32767);
    // back to digital while D is still held: it stays silent until released, then works again
    assert_eq!(s.e.cycle_wasd(), WasdState::Digital);
    let out = s.scan(&[]);
    assert!(!out[D_], "still held: no press appears out of the switch");
    assert!(s.e.gamepad().is_neutral());
    s.scan(&[(D_, 0)]);
    let out = s.scan(&[(D_, 1000)]);
    assert!(out[D_], "a fresh press is a press");
}

#[test]
fn each_slot_has_its_own_mode_and_switching_slots_switches_it() {
    let mut set = ProfileSet::defaults();
    set.boot_slot = 1;
    set.slots[0].extras = analog();
    let mut s = Sim {
        e: Engine::new(set),
        depth: [0; NUM_KEYS],
    };
    assert_eq!(s.e.wasd_mode(), WasdMode::Digital);
    s.e.activate(0).unwrap();
    s.scan(&[(D_, 1000)]);
    assert_eq!(s.e.wasd_mode(), WasdMode::Analog);
    assert_eq!(s.e.gamepad().x, 32767);
    s.e.activate(1).unwrap();
    s.scan(&[]);
    assert_eq!(s.e.wasd_mode(), WasdMode::Digital);
    assert!(
        s.e.gamepad().is_neutral(),
        "the stick is released with the profile"
    );
}

const fn racing() -> Extras {
    Extras {
        mode: WasdMode::Analog,
        map: WasdMap::RACING,
        ..Extras::new()
    }
}

#[test]
fn stick_preset_is_the_stick_as_before() {
    // the default map is the stick: the triggers never move
    assert_eq!(Extras::new().map, WasdMap::STICK);
    let mut s = Sim::new(analog());
    s.scan(&[(W_, 1000), (S_, 400), (A_, 1000)]);
    let g = s.e.gamepad();
    assert!(g.x < 0 && g.y < 0, "{g:?}");
    assert_eq!((g.lt, g.rt), (0, 0));
}

#[test]
fn racing_puts_w_on_the_right_trigger_and_s_on_the_left() {
    let mut s = Sim::new(racing());
    let out = s.scan(&[(W_, 1000)]);
    assert!(!out[W_], "no keyboard W in analog mode");
    assert_eq!(
        s.e.gamepad(),
        GamepadReport {
            rt: 32767,
            ..GamepadReport::ZERO
        },
        "W is throttle; the stick's Y (air pitch) stays 0"
    );
    // the depth is the amount, the same curve as the stick
    s.scan(&[(W_, 500)]);
    assert!((i32::from(s.e.gamepad().rt) - 16383).abs() <= 1);
    s.scan(&[(W_, 0), (S_, 1000)]);
    assert_eq!(
        s.e.gamepad(),
        GamepadReport {
            lt: 32767,
            ..GamepadReport::ZERO
        }
    );
    // A and D still steer on X, with the stick SOCD (default `last`: A pressed over D steers left at once)
    s.scan(&[(S_, 0), (D_, 1000), (W_, 1000)]);
    let g = s.e.gamepad();
    assert_eq!(
        (g.x, g.y, g.rt, g.lt),
        (32767, 0, 32767, 0),
        "a full turn at full throttle: no disc clamp with Y empty"
    );
    s.scan(&[(A_, 1000)]);
    assert_eq!(s.e.gamepad().x, -32767);
    // throttle and brake together: both triggers (the game decides)
    s.scan(&[(A_, 0), (D_, 0), (S_, 1000)]);
    let g = s.e.gamepad();
    assert_eq!((g.lt, g.rt), (32767, 32767));
    s.scan(&[(W_, 0), (S_, 0)]);
    assert!(s.e.gamepad().is_neutral());
}

#[test]
fn a_free_map_sends_each_key_where_it_says() {
    let mut e = analog();
    e.map = WasdMap::parse("W=LT,S=RT,A=none").unwrap();
    let mut s = Sim::new(e);
    let out = s.scan(&[(W_, 1000), (A_, 1000)]);
    assert!(out[A_], "a key mapped to none is not on the pad: it types");
    assert!(!out[W_], "a key on the pad sends no key");
    assert_eq!(
        s.e.gamepad(),
        GamepadReport {
            lt: 32767,
            ..GamepadReport::ZERO
        }
    );
    // two keys on one trigger: the deeper one
    let mut e = analog();
    e.map = WasdMap::parse("W=RT,S=RT").unwrap();
    let mut s = Sim::new(e);
    s.scan(&[(W_, 300), (S_, 700)]);
    let (w, sd) = (s.e.scaled()[W_], s.e.scaled()[S_]);
    assert!(sd > w);
    assert_eq!(
        s.e.gamepad().rt,
        gamepad_trigger(sd),
        "the scaled depth, after the dead zones"
    );
}

fn gamepad_trigger(d: u16) -> u16 {
    steno_common::gamepad::trigger(d)
}

#[test]
fn the_map_follows_rapid_trigger_and_socd_untouched() {
    // rapid trigger and a SOCD pair on W/S decide key output only: the triggers follow the depth
    let mut set = ProfileSet::defaults();
    set.boot_slot = 0;
    set.slots[0].extras = racing();
    for k in [W_, S_] {
        set.slots[0].keys[k] = set.slots[0].keys[k].with_mode(RtMode::On);
    }
    set.slots[0].socd[0] = steno_common::socd::SocdPair {
        key_a: W_ as u8,
        key_b: S_ as u8,
        mode: steno_common::socd::SocdMode::LastInputWins,
        hysteresis: 0,
    };
    let mut s = Sim {
        e: Engine::new(set),
        depth: [0; NUM_KEYS],
    };
    s.scan(&[(W_, 900)]);
    s.scan(&[(W_, 850), (S_, 600)]); // W lifts a little (a rapid trigger release), S goes down (SOCD: S wins)
    let g = s.e.gamepad();
    let sc = s.e.scaled();
    assert!(sc[W_] > 0 && sc[S_] > 0);
    assert_eq!(
        (g.rt, g.lt),
        (gamepad_trigger(sc[W_]), gamepad_trigger(sc[S_]))
    );
    assert!(
        !s.e.outputs()[W_] && !s.e.outputs()[S_],
        "no key output in analog mode"
    );
}

#[test]
fn a_set_extras_from_before_the_map_sets_the_stick() {
    let raw = Request::SetExtras {
        slot: 0,
        mode: WasdMode::Analog,
        wasd: [1, 2, 3, 4],
        tap_hold: 64,
        map: WasdMap::RACING,
        stick: Some(StickSocd::Depth),
    }
    .encode();
    // an old host tool sent 9 bytes (and the report's padding is 0)
    let Ok(Request::SetExtras { map, .. }) = Request::decode_checked(&raw[..9]) else {
        panic!()
    };
    assert_eq!(map, WasdMap::STICK);
    let mut padded = raw;
    padded[9] = 0;
    padded[10] = 0;
    let Ok(Request::SetExtras { map, stick, .. }) = Request::decode_checked(&padded) else {
        panic!()
    };
    assert_eq!(map, WasdMap::STICK);
    assert_eq!(
        stick, None,
        "a request from before stick SOCD keeps the slot's"
    );
    let Ok(Request::SetExtras { stick, .. }) = Request::decode_checked(&raw) else {
        panic!()
    };
    assert_eq!(stick, Some(StickSocd::Depth));
    let mut bad = raw;
    bad[10] = 7; // 1 + 6: no such rule
    assert!(Request::decode_checked(&bad).is_err());
}

const fn bind(key: usize, depth: u16, usage: u8, flags: u8) -> DepthBind {
    DepthBind {
        key: key as u8,
        depth,
        usage,
        flags,
    }
}

/// Taps seen over a sequence of scans: how many separate presses of `usage`.
fn presses(s: &mut Sim, usage: u8, depths: &[u16]) -> usize {
    let mut n = 0;
    let mut was = false;
    for &d in depths {
        s.scan(&[(E_, d)]);
        let now = s.e.taps().contains(usage);
        n += usize::from(now && !was);
        was = now;
    }
    n
}

#[test]
fn five_taps_in_one_stroke() {
    let mut x = Extras::new();
    x.tap_hold = 3;
    for (i, d) in [200, 400, 600, 800, 1000].into_iter().enumerate() {
        x.binds[i] = bind(E_, d, key::E, bind_flag::ENABLED | bind_flag::MUTE_KEY);
    }
    let mut s = Sim::new(x);
    let stroke: Vec<u16> = (0..=1000).step_by(10).collect();
    // the key's own press is muted, so everything the host sees is the five taps
    let mut seen = 0;
    let mut was = false;
    for &d in &stroke {
        let out = s.scan(&[(E_, d)]);
        assert!(!out[E_], "E is muted");
        let now = s.e.taps().contains(key::E);
        seen += usize::from(now && !was);
        was = now;
    }
    for _ in 0..40 {
        let now = {
            s.scan(&[(E_, 1000)]);
            s.e.taps().contains(key::E)
        };
        seen += usize::from(now && !was);
        was = now;
    }
    assert_eq!(seen, 5, "five thresholds, five taps");
    // let go and press again: five more
    s.scan(&[(E_, 0)]);
    for _ in 0..40 {
        s.scan(&[(E_, 0)]);
    }
    let mut again = stroke;
    again.extend([1000; 40]);
    assert_eq!(
        presses(&mut s, key::E, &again),
        5,
        "the same stroke taps five times again"
    );
}

#[test]
fn a_bind_without_mute_adds_to_the_key() {
    let mut x = Extras::new();
    x.binds[0] = bind(E_, 700, key::F, bind_flag::ENABLED);
    let mut s = Sim::new(x);
    let out = s.scan(&[(E_, 1000)]);
    assert!(out[E_], "E still works");
    assert!(s.e.taps().contains(key::F));
}

#[test]
fn disabled_binds_do_nothing_and_edits_apply_live() {
    let mut s = Sim::new(Extras::new());
    s.scan(&[(E_, 1000)]);
    assert!(s.e.taps().0.iter().all(|&b| b == 0));
    s.scan(&[(E_, 0)]);
    s.e.set_bind(0, 0, bind(E_, 500, key::F, bind_flag::ENABLED))
        .unwrap();
    s.scan(&[(E_, 1000)]);
    assert!(s.e.taps().contains(key::F));
    s.e.set_bind(0, 0, DepthBind::default()).unwrap();
    s.scan(&[]);
    assert!(
        s.e.taps().0.iter().all(|&b| b == 0),
        "removing the bind releases its tap"
    );
}

#[test]
fn bad_extras_are_refused_and_change_nothing() {
    let mut e = Engine::new(ProfileSet::defaults());
    assert!(e.set_bind(0, 0, bind(200, 500, key::E, 1)).is_err());
    assert!(e.set_bind(0, MAX_BINDS, bind(1, 500, key::E, 1)).is_err());
    assert!(e.set_bind(9, 0, bind(1, 500, key::E, 1)).is_err());
    assert!(
        e.set_extras(0, WasdMode::Analog, [1, 1, 2, 3], WasdMap::RACING, 10)
            .is_err()
    );
    assert!(
        e.set_extras(0, WasdMode::Analog, [1, 2, 3, 4], WasdMap::RACING, 0)
            .is_err()
    );
    assert_eq!(e.slot(0).unwrap().extras, Extras::new());
}

// ---- keymap ----

#[test]
fn fn_g_toggles_once_at_key_down() {
    let g = key_index("R4C6").unwrap();
    let fnk = key_index("R6C11").unwrap();
    assert_eq!(resolve(g, true), Action::ToggleWasd);
    assert_eq!(resolve(g, false), Action::Key(key::G));
    let mut kb = Keyboard::new();
    kb.press(g);
    assert!(!kb.take_toggle(), "G without Fn is a G");
    kb.release(g);
    kb.press(fnk);
    kb.press(g);
    assert!(kb.take_toggle());
    assert!(!kb.take_toggle(), "once per press");
    assert_eq!(
        kb.reports().keyboard.usages().count(),
        0,
        "the toggle key types nothing"
    );
    kb.release(fnk); // release Fn first: the release of G must not type a G
    kb.release(g);
    assert_eq!(kb.reports().keyboard.usages().count(), 0);
}

// ---- wire ----

fn round_trip(r: Request) {
    assert_eq!(Request::decode_checked(&r.encode()), Ok(r));
}

#[test]
fn requests_round_trip() {
    round_trip(Request::GetExtras { slot: 2 });
    round_trip(Request::SetExtras {
        slot: 0,
        mode: WasdMode::Analog,
        wasd: [1, 2, 3, 4],
        tap_hold: 77,
        map: WasdMap::RACING,
        stick: None,
    });
    for s in StickSocd::ALL {
        round_trip(Request::SetExtras {
            slot: 2,
            mode: WasdMode::Analog,
            wasd: [1, 2, 3, 4],
            tap_hold: 77,
            map: WasdMap::STICK,
            stick: Some(s),
        });
    }
    for m in [0, 0x5A, 0xFF] {
        round_trip(Request::SetExtras {
            slot: 1,
            mode: WasdMode::Digital,
            wasd: [1, 2, 3, 4],
            tap_hold: 64,
            map: WasdMap(m),
            stick: Some(StickSocd::Last),
        });
    }
    round_trip(Request::GetBind { slot: 3, index: 11 });
    round_trip(Request::SetBind {
        slot: 1,
        index: 4,
        bind: bind(9, 640, key::E, bind_flag::ENABLED | bind_flag::MUTE_KEY),
    });
    round_trip(Request::ToggleWasd);
    round_trip(Request::Stream { every: 8 });
    round_trip(Request::Stream { every: 0 });
}

#[test]
fn bad_requests_get_a_status() {
    let mut raw = Request::GetBind { slot: 0, index: 0 }.encode();
    raw[2] = MAX_BINDS as u8;
    assert_eq!(Request::decode_checked(&raw), Err(Status::BadArgument));
    let mut raw = Request::SetExtras {
        slot: 0,
        mode: WasdMode::Digital,
        wasd: [1, 2, 3, 4],
        tap_hold: 5,
        map: WasdMap::STICK,
        stick: None,
    }
    .encode();
    raw[3] = raw[4]; // two keys the same
    assert_eq!(Request::decode_checked(&raw), Err(Status::BadExtras));
    raw[3] = 1;
    raw[2] = 7; // mode
    assert_eq!(Request::decode_checked(&raw), Err(Status::BadArgument));
    let mut raw = Request::SetBind {
        slot: 0,
        index: 0,
        bind: bind(1, 500, key::E, 1),
    }
    .encode();
    raw[4] = 0xFF; // depth far beyond travel
    raw[5] = 0xFF;
    assert_eq!(Request::decode_checked(&raw), Err(Status::BadExtras));
}

#[test]
fn responses_round_trip() {
    for r in [
        Response::Extras {
            slot: 1,
            mode: WasdMode::Analog,
            wasd: [5, 6, 7, 8],
            tap_hold: 123,
            map: WasdMap::RACING,
            stick: Some(StickSocd::Neutral),
        },
        Response::Extras {
            slot: 1,
            mode: WasdMode::Analog,
            wasd: [5, 6, 7, 8],
            tap_hold: 123,
            map: WasdMap::RACING,
            stick: None,
        },
        Response::Bind {
            slot: 2,
            index: 3,
            bind: bind(4, 500, key::F, bind_flag::ENABLED),
        },
    ] {
        let cmd = match r {
            Response::Extras { .. } => cmd::GET_EXTRAS,
            _ => cmd::GET_BIND,
        };
        assert_eq!(Response::decode(cmd, &r.encode()), Some(r));
    }
}

#[test]
fn service_session_edits_toggles_and_saves_the_extras() {
    let mut svc = ProfileService::from_page(&[0xFF; PAGE_BYTES]);
    let reply = |h: Handled| match h {
        Handled::Reply(r) => r,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        reply(svc.handle(&Request::SetExtras {
            slot: 0,
            mode: WasdMode::Analog,
            wasd: [1, 2, 3, 4],
            tap_hold: 50,
            map: WasdMap::RACING,
            stick: Some(StickSocd::First),
        })),
        Response::Ack {
            cmd: cmd::SET_EXTRAS,
            status: Status::Ok,
            detail: 0
        }
    );
    let b = bind(7, 300, key::F, bind_flag::ENABLED);
    svc.handle(&Request::SetBind {
        slot: 0,
        index: 2,
        bind: b,
    });
    assert_eq!(
        reply(svc.handle(&Request::GetBind { slot: 0, index: 2 })),
        Response::Bind {
            slot: 0,
            index: 2,
            bind: b
        }
    );
    // active slot is 1 (typing): toggling steps the gaming slot's all the same (analog racing -> Rocket League ->
    // digital -> analog racing again), never typing's
    for detail in [2, 0, 1] {
        assert_eq!(
            reply(svc.handle(&Request::ToggleWasd)),
            Response::Ack {
                cmd: cmd::TOGGLE_WASD,
                status: Status::Ok,
                detail
            }
        );
    }
    assert_eq!(svc.engine.active_slot(), 1);
    assert_eq!(
        svc.engine.slot(1).unwrap().extras.mode,
        WasdMode::Digital,
        "typing's own mode is not touched"
    );
    // save slot 0 and read it back from the page
    let Handled::Save { slot } = svc.handle(&Request::SaveProfile { slot: 0 }) else {
        panic!()
    };
    let set = svc.plan_save(slot, None).unwrap();
    let page = set.serialize();
    let back = ProfileSet::deserialize(&page).unwrap();
    assert_eq!(back.slots[0].extras.mode, WasdMode::Analog);
    assert_eq!(back.slots[0].extras.binds[2], b);
    assert_eq!(back.slots[0].extras.tap_hold, 50);
    assert_eq!(
        back.slots[0].extras.map,
        WasdMap::RACING,
        "the map is saved with the slot"
    );
    assert_eq!(back.slots[1].extras.map, WasdMap::STICK);
    assert_eq!(
        (back.slots[0].extras.stick, back.slots[1].extras.stick),
        (StickSocd::First, StickSocd::Auto),
        "so is the stick SOCD"
    );
    assert_eq!(back, set);
    // GetExtras answers it, and a SetExtras without one (an older host) keeps it
    let Handled::Reply(Response::Extras { stick, .. }) =
        svc.handle(&Request::GetExtras { slot: 0 })
    else {
        panic!()
    };
    assert_eq!(stick, Some(StickSocd::First));
    reply(svc.handle(&Request::SetExtras {
        slot: 0,
        mode: WasdMode::Analog,
        wasd: [1, 2, 3, 4],
        tap_hold: 50,
        map: WasdMap::STICK,
        stick: None,
    }));
    assert_eq!(svc.engine.slot(0).unwrap().extras.stick, StickSocd::First);
}

#[test]
fn page_with_a_bad_extras_block_is_refused() {
    let mut set = ProfileSet::defaults();
    set.slots[2].extras.binds[0] = bind(1, 500, key::E, 1);
    let mut page = set.serialize();
    assert_eq!(ProfileSet::deserialize(&page).unwrap(), set);
    // corrupt the mode byte of slot 2's extras and fix the CRC: structurally valid page, invalid content
    let o = HEADER_LEN + 2 * SLOT_LEN + (SLOT_LEN_V2 - EXTRAS_LEN);
    page[o] = 9;
    let mut crc = steno_common::crc::Crc32::new();
    crc.update(&page[..PAGE_CRC_OFFSET]);
    page[PAGE_CRC_OFFSET..PAGE_CRC_OFFSET + 4].copy_from_slice(&crc.finish().to_le_bytes());
    assert_eq!(
        ProfileSet::deserialize(&page),
        Err(PageError::BadContent(2))
    );
}

#[test]
fn a_hold_bind_is_a_second_key_further_down_the_stroke() {
    // W walks; past 85 % it also holds Shift (sprint), and lets go of it when the key comes back up.
    let mut x = Extras::new();
    x.binds[0] = bind(E_, 850, key::LSHIFT, bind_flag::ENABLED | bind_flag::HOLD);
    let mut s = Sim::new(x);
    assert!(s.scan(&[(E_, 600)])[E_]);
    assert!(!s.e.taps().contains(key::LSHIFT));
    for _ in 0..500 {
        s.scan(&[(E_, 900)]);
        assert!(
            s.e.taps().contains(key::LSHIFT),
            "held for as long as the key is there, no tap timing"
        );
    }
    s.scan(&[(E_, 600)]);
    assert!(!s.e.taps().contains(key::LSHIFT));
}

#[test]
fn a_release_bind_taps_on_the_way_up_and_all_four_points_of_a_stroke_can_differ() {
    // one key, four things: down past 30 %, down past 90 %, up past 90 %, up past 30 %
    let mut x = Extras::new();
    x.tap_hold = 2;
    x.binds[0] = bind(E_, 300, key::N1, bind_flag::ENABLED | bind_flag::MUTE_KEY);
    x.binds[1] = bind(E_, 900, key::N2, bind_flag::ENABLED);
    x.binds[2] = bind(E_, 900, key::N3, bind_flag::ENABLED | bind_flag::ON_RELEASE);
    x.binds[3] = bind(E_, 300, key::N4, bind_flag::ENABLED | bind_flag::ON_RELEASE);
    let mut s = Sim::new(x);
    let mut seen = Vec::new();
    let mut step = |s: &mut Sim, depth: u16| {
        for _ in 0..8 {
            s.scan(&[(E_, depth)]);
            for u in [key::N1, key::N2, key::N3, key::N4] {
                if s.e.taps().contains(u) && seen.last() != Some(&u) {
                    seen.push(u);
                }
            }
        }
    };
    for d in [0, 500, 1000, 600, 0] {
        step(&mut s, d);
    }
    assert_eq!(seen, [key::N1, key::N2, key::N3, key::N4]);
}

// ---- Rocket League mode ----

const fn rocket() -> Extras {
    Extras {
        mode: WasdMode::Analog,
        map: WasdMap::ROCKET,
        ..Extras::new()
    }
}

#[test]
fn rocket_is_a_preset_a_and_d_on_the_stick_w_and_s_off_the_pad() {
    assert_eq!(WasdMap::parse("rocket"), Ok(WasdMap::ROCKET));
    assert_eq!(WasdMap::ROCKET.preset(), Some("rocket"));
    assert_eq!(WasdMap::parse("W=none,S=none"), Ok(WasdMap::ROCKET));
    assert_eq!(
        WasdMap::ROCKET.targets(),
        [
            WasdTarget::Off,
            WasdTarget::Stick,
            WasdTarget::Off,
            WasdTarget::Stick
        ]
    );
    assert!(rocket().is_rocket());
    assert_eq!(rocket().mode_name(), "rocket");
    assert_eq!(analog().mode_name(), "analog");
    assert_eq!(Extras::new().mode_name(), "digital");
    let digital_rocket_map = Extras {
        map: WasdMap::ROCKET,
        ..Extras::new()
    };
    assert!(
        !digital_rocket_map.is_rocket(),
        "rocket is analog with the map"
    );
    assert_eq!(Extras::decode(&rocket().encode()), Some(rocket()));
}

#[test]
fn rocket_steers_with_a_and_d_while_w_and_s_type_their_letters() {
    let mut s = Sim::new(rocket());
    let out = s.scan(&[(W_, 1000), (A_, 1000)]);
    assert!(out[W_], "W types");
    assert!(!out[A_], "A is on the stick");
    let pad = s.e.gamepad();
    assert!(
        pad.x < 0 && pad.y == 0,
        "A steers left, W moves nothing on the pad: {pad:?}"
    );
    assert_eq!((pad.lt, pad.rt), (0, 0));
    let out = s.scan(&[(W_, 0), (A_, 0), (S_, 1000), (D_, 600)]);
    assert!(out[S_] && !out[D_]);
    let pad = s.e.gamepad();
    assert!(pad.x > 0 && pad.y == 0, "{pad:?}");
    // analog by depth: deeper D, further right
    let x1 = pad.x;
    s.scan(&[(D_, 1000)]);
    assert!(s.e.gamepad().x > x1);
    // W and S keep rapid trigger and their keymap: through the keyboard they type w and s
    let mut kb = Keyboard::new();
    for (i, &d) in s.scan(&[(D_, 0), (W_, 1000)]).iter().enumerate() {
        if d {
            kb.press(i);
        }
    }
    let u: Vec<u8> = kb.reports().keyboard.usages().collect();
    assert_eq!(u, [key::S, key::W]);
}

/// The state after each Fn+G press from `from`, and the map the slot keeps.
fn fn_g_steps(from: Extras, n: usize) -> Vec<(WasdState, WasdMap)> {
    let mut s = Sim::new(from);
    (0..n)
        .map(|_| {
            let to = s.e.cycle_wasd();
            s.scan(&[]);
            assert_eq!(WasdState::of(&s.e.slot(0).unwrap().extras), to);
            (to, s.e.slot(0).unwrap().extras.map)
        })
        .collect()
}

#[test]
fn fn_g_cycles_digital_analog_rocket_digital_each_press_at_once() {
    use WasdState::{Analog as An, Digital as Di, Rocket as Ro};
    let st = WasdMap::STICK;
    let ro = WasdMap::ROCKET;
    // from digital: on (stick), Rocket League, off; a fourth press is on again, with the stick
    assert_eq!(
        fn_g_steps(Extras::new(), 7),
        [
            (An, st),
            (Ro, ro),
            (Di, st),
            (An, st),
            (Ro, ro),
            (Di, st),
            (An, st)
        ]
    );
    // from analog and from rocket: the same order, wherever it starts
    assert_eq!(fn_g_steps(analog(), 3), [(Ro, ro), (Di, st), (An, st)]);
    assert_eq!(fn_g_steps(rocket(), 3), [(Di, st), (An, st), (Ro, ro)]);
    // the analog step is the slot's own map: racing stays racing around the cycle
    let rc = WasdMap::RACING;
    assert_eq!(
        fn_g_steps(racing(), 4),
        [(Ro, ro), (Di, rc), (An, rc), (Ro, ro)]
    );
    let digital_racing = Extras {
        mode: WasdMode::Digital,
        ..racing()
    };
    assert_eq!(fn_g_steps(digital_racing, 2), [(An, rc), (Ro, ro)]);
    // digital with the rocket map left on the slot (`wasd set <slot> digital --map rocket`): the analog step is the
    // stick, never a skip straight to Rocket League
    let digital_rocket_map = Extras {
        mode: WasdMode::Digital,
        map: WasdMap::ROCKET,
        ..Extras::new()
    };
    assert_eq!(fn_g_steps(digital_rocket_map, 2), [(An, st), (Ro, ro)]);
    // the step is in the engine at once: `rocket()` (what the LEDs read) changes with the press, no waiting
    let mut s = Sim::new(analog());
    assert!(!s.e.rocket());
    s.e.cycle_wasd();
    assert!(s.e.rocket());
}

#[test]
fn a_map_set_by_hand_in_rocket_league_mode_forgets_the_older_one() {
    let mut s = Sim::new(racing());
    assert_eq!(s.e.cycle_wasd(), WasdState::Rocket);
    s.e.set_extras(0, WasdMode::Analog, DEFAULT_WASD_KEYS, WasdMap::ROCKET, 64)
        .unwrap();
    assert_eq!(s.e.cycle_wasd(), WasdState::Digital);
    assert_eq!(s.e.slot(0).unwrap().extras.map, WasdMap::STICK);
}

#[test]
fn rocket_is_the_gaming_slots_and_runs_only_there() {
    let mut s = Sim::new(Extras::new());
    s.e.cycle_wasd();
    s.e.cycle_wasd();
    s.scan(&[]);
    assert!(s.e.rocket());
    s.e.activate(1).unwrap();
    s.scan(&[]);
    assert!(
        s.e.rocket(),
        "the gaming slot's setting, whatever is active"
    );
    assert_eq!(s.e.wasd_mode(), WasdMode::Digital, "typing's keys type");
    let out = s.scan(&[(A_, 1000)]);
    assert!(out[A_]);
    assert!(s.e.gamepad().is_neutral());
    s.e.activate(0).unwrap();
    s.scan(&[(A_, 0)]);
    assert!(s.e.rocket());
    let out = s.scan(&[(A_, 1000)]);
    assert!(!out[A_], "back in gaming A steers");
    assert!(s.e.gamepad().x < 0);
}

#[test]
fn going_into_and_out_of_rocket_hands_held_keys_over_without_a_stray_press() {
    // analog stick, W held (on the pad, silent) when Fn+G makes it rocket: W stays silent until let go
    let mut s = Sim::new(analog());
    assert!(!s.scan(&[(W_, 1000)])[W_]);
    assert_eq!(s.e.cycle_wasd(), WasdState::Rocket);
    assert!(!s.scan(&[])[W_], "no press in the middle of a stroke");
    assert_eq!(s.e.gamepad().y, 0, "W is off the pad");
    s.scan(&[(W_, 0)]);
    assert!(s.scan(&[(W_, 1000)])[W_], "the next press types");
    // rocket, W typing and A steering, both held through Fn+G: W keeps typing, A stays silent until let go
    let mut s = Sim::new(rocket());
    let out = s.scan(&[(W_, 1000), (A_, 1000)]);
    assert!(out[W_] && !out[A_]);
    assert_eq!(s.e.cycle_wasd(), WasdState::Digital);
    let out = s.scan(&[]);
    assert!(out[W_], "a typing key is not cut");
    assert!(!out[A_], "no a in the middle of a stroke");
    assert!(s.e.gamepad().is_neutral());
    s.scan(&[(A_, 0)]);
    assert!(s.scan(&[(A_, 1000)])[A_]);
}

#[test]
fn rocket_through_the_service_is_saved_with_the_slot_and_toggle_wasd_cycles() {
    let mut svc = ProfileService::from_page(&[0xFF; PAGE_BYTES]);
    let toggle = |svc: &mut ProfileService| match svc.handle(&Request::ToggleWasd) {
        Handled::Reply(Response::Ack {
            cmd: cmd::TOGGLE_WASD,
            status: Status::Ok,
            detail,
        }) => detail,
        h => panic!("{h:?}"),
    };
    // the active slot is typing (1): `wasd toggle` (one Fn+G) twice steps the gaming slot's: analog, then Rocket
    // League; the ack says which
    assert_eq!(toggle(&mut svc), WasdState::Analog as u16);
    assert_eq!(toggle(&mut svc), WasdState::Rocket as u16);
    assert!(svc.engine.rocket());
    let extras = |svc: &mut ProfileService, slot| match svc.handle(&Request::GetExtras { slot }) {
        Handled::Reply(Response::Extras { mode, map, .. }) => (mode, map),
        h => panic!("{h:?}"),
    };
    assert_eq!(extras(&mut svc, 0), (WasdMode::Analog, WasdMap::ROCKET));
    assert_eq!(extras(&mut svc, 1), (WasdMode::Digital, WasdMap::STICK));
    let Handled::Save { slot } = svc.handle(&Request::SaveProfile { slot: 0 }) else {
        panic!()
    };
    let set = svc.plan_save(slot, None).unwrap();
    let back = ProfileSet::deserialize(&set.serialize()).unwrap();
    assert!(back.slots[0].extras.is_rocket(), "profile save keeps it");
    assert!(!back.slots[1].extras.is_rocket());
    let mut e = Engine::new(back);
    assert!(e.rocket(), "and it boots in it");
    // the third press leaves it: digital
    assert_eq!(toggle(&mut svc), WasdState::Digital as u16);
    assert!(!svc.engine.rocket());
    assert_eq!(e.cycle_wasd(), WasdState::Digital);
}

#[test]
fn wasd_state_names_and_wire_values() {
    for (s, v, name) in [
        (WasdState::Digital, 0, "digital"),
        (WasdState::Analog, 1, "analog"),
        (WasdState::Rocket, 2, "rocket"),
    ] {
        assert_eq!(s as u8, v);
        assert_eq!(WasdState::from_u8(v), Some(s));
        assert_eq!(s.name(), name);
    }
    assert_eq!(WasdState::from_u8(3), None);
    assert_eq!(WasdState::of(&rocket()).name(), rocket().mode_name());
    assert_eq!(WasdState::Rocket.next(), WasdState::Digital);
}
