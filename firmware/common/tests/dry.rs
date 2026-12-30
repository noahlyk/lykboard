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

use steno_common::dry::{Dry, ESC_KEY, GESTURE_MS, LOCKOUT_MS, TIMEOUT_MS, detail, mode};
use steno_common::hid::key;
use steno_common::keymap::{Action, BoardEvent, Keyboard, Reports};
use steno_common::keymaps::Keymap;
use steno_common::protocol::Status;
use steno_common::protocol_keymap::{self as pk, SwitchState};
use steno_common::service::ProfileService;

const KA: usize = 0;
const KB: usize = 1;
const KC: usize = 2;
const KP: usize = 3;
const KE: usize = 4;
const KF: usize = 5;
const KT: usize = 6;

fn keymap() -> Keymap {
    let mut m = Keymap::plain();
    m.layers[0][KA] = Action::Mo(1);
    m.layers[0][KB] = Action::Key(key::A);
    m.layers[1][KB] = Action::Key(key::B);
    m.layers[0][KC] = Action::ModTap(key::C, key::LSHIFT);
    m.layers[0][KP] = Action::Profile(2, 0);
    m.layers[0][KE] = Action::Key(key::ESC);
    m.layers[0][KF] = Action::Fn;
    m.layers[0][KT] = Action::ModTap(key::ESC, key::LCTRL);
    // the Esc key itself does nothing in this map (as in the steno profile)
    m.layers[0][ESC_KEY] = Action::NoOp;
    m
}

/// The scan's output stage as `app/src/main.rs` runs it: the pipeline always, the host output through the gate.
struct Rig {
    svc: ProfileService,
    kb: Keyboard,
    map: Keymap,
    down: [bool; steno_common::keytable::NUM_KEYS],
    ms: u32,
    sent: Vec<Reports>,
    last: Reports,
}

impl Rig {
    fn new() -> Self {
        let map = keymap();
        let mut kb = Keyboard::new();
        kb.switch_to(&map);
        Self {
            svc: ProfileService::from_pages(&[0xFF; 64], &[0xFF; 64]),
            kb,
            map,
            down: [false; steno_common::keytable::NUM_KEYS],
            ms: 1000,
            sent: Vec::new(),
            last: Reports::default(),
        }
    }

    fn dry(&mut self, mode: u8) -> pk::Response {
        let r = pk::Request::decode_checked(&pk::Request::Dry { mode }.encode()).unwrap();
        self.svc.handle_keymap(&r, &self.kb, self.ms)
    }

    fn hold(&mut self, k: usize, d: bool) {
        self.down[k] = d;
    }

    /// One scan of 1 ms: press and release edges into the keyboard, the output only when the gate lets it.
    fn scan(&mut self) -> Reports {
        self.ms += 1;
        for k in 0..self.down.len() {
            if self.down[k] != self.kb.is_pressed(k) {
                if self.down[k] {
                    self.kb.press_in(&self.map, k);
                } else {
                    self.kb.release_in(&self.map, k);
                }
            }
        }
        self.kb.tick(&self.map, self.ms);
        while let Some(e) = self.kb.take_event() {
            if let BoardEvent::Profile(..) = e {
                self.svc.board_event(e);
            }
        }
        let fingers = self.down.iter().any(|&d| d);
        let kb = self.kb.reports().keyboard;
        self.svc
            .dry
            .watch(self.down[ESC_KEY], self.kb.fn_held(), &kb, self.ms);
        // a queued tap counts as unsettled, as in the scan task
        let unsettled = fingers || self.kb.pending();
        let out = if self.svc.dry.suppress(self.ms, unsettled) {
            Reports::default()
        } else {
            self.kb.reports()
        };
        if out != self.last {
            self.sent.push(out);
            self.last = out;
        }
        out
    }

    fn run(&mut self, ms: u32) {
        for _ in 0..ms {
            self.scan();
        }
    }
}

fn is_on(r: &pk::Response) -> bool {
    matches!(
        r,
        pk::Response::Ack {
            status: Status::Ok,
            detail: 1,
            ..
        }
    )
}

#[test]
fn dry_runs_layers_and_mod_taps_but_sends_no_report() {
    let mut r = Rig::new();
    r.run(5);
    assert!(is_on(&r.dry(1)));
    r.run(5);
    // Fn-like layer key held: the layer comes on, nothing is sent
    r.hold(KA, true);
    r.run(20);
    assert_eq!(r.kb.layers(), &[0, 1], "the layer switched");
    r.hold(KB, true);
    r.run(20);
    assert!(r.kb.is_pressed(KB));
    // a mod-tap held past its term decides to hold; tapped decides tap: either way the state moves
    r.hold(KC, true);
    r.run(400);
    r.hold(KC, false);
    r.hold(KB, false);
    r.hold(KA, false);
    r.run(50);
    assert_eq!(r.kb.layers(), &[0]);
    // a profile key
    r.hold(KP, true);
    r.run(20);
    r.hold(KP, false);
    r.run(20);
    assert_eq!(r.svc.engine.active_slot(), 2, "the profile switched");
    assert!(
        r.sent.is_empty(),
        "no report, not even an empty one: {:?}",
        r.sent
    );
}

#[test]
fn entering_sends_one_clean_release_and_leaving_holds_keys_back_until_repressed() {
    let mut r = Rig::new();
    r.hold(KB, true);
    r.run(10);
    assert_eq!(r.sent.len(), 1);
    assert!(r.last.keyboard.contains(key::A));
    r.dry(1);
    r.run(10);
    assert_eq!(r.sent.len(), 2, "one release on entering");
    assert_eq!(r.last, Reports::default());
    // dry ends (command off) with the key still held: nothing sticks, nothing types
    r.dry(0);
    r.run(30);
    assert_eq!(r.last, Reports::default(), "held key is not a phantom key");
    assert_eq!(r.sent.len(), 2);
    // let go, press again: typing is back
    r.hold(KB, false);
    r.run(5);
    r.hold(KB, true);
    r.run(5);
    assert!(r.last.keyboard.contains(key::A));
}

#[test]
fn the_heartbeat_keeps_dry_on_and_its_absence_restores_typing() {
    let mut r = Rig::new();
    assert!(is_on(&r.dry(1)));
    for _ in 0..4 {
        r.run(TIMEOUT_MS / 2);
        assert!(is_on(&r.dry(1)));
    }
    assert!(is_on(&r.dry(2)), "query only");
    r.run(TIMEOUT_MS + 5);
    assert!(!is_on(&r.dry(2)), "expired without a beat");
    r.hold(KB, true);
    r.run(5);
    assert!(r.last.keyboard.contains(key::A), "typing again");
}

#[test]
fn a_usb_reset_clears_dry() {
    let mut r = Rig::new();
    r.dry(1);
    assert!(is_on(&r.dry(2)));
    r.svc.dry.reset();
    assert!(!is_on(&r.dry(2)));
    r.hold(KB, true);
    r.run(5);
    assert!(r.last.keyboard.contains(key::A));
}

#[test]
fn the_switch_state_reports_dry() {
    let mut r = Rig::new();
    assert!(!r.svc.switch_state(r.ms).dry_on);
    r.dry(1);
    let s: SwitchState = r.svc.switch_state(r.ms);
    assert!(s.dry_on);
    let wire = pk::Response::Switch(s).encode();
    assert_eq!(wire[3] & 8, 8);
    assert_eq!(
        pk::Response::decode(pk::cmd::HOST_HEARTBEAT, &wire),
        Some(pk::Response::Switch(s))
    );
    assert!(pk::Request::decode_checked(&[pk::cmd::DRY, 5]).is_err());
}

#[test]
fn the_clock_wraps() {
    let mut d = Dry::new();
    d.set(true, u32::MAX - 100);
    assert!(d.is_on(u32::MAX));
    assert!(d.is_on(500));
    assert!(!d.is_on(TIMEOUT_MS));
}

// ---- the escape gesture: Esc x3 or Fn x5 within GESTURE_MS leaves dry on the board itself

/// `n` taps of `k`, one every `every` ms, with the page's beat going.
fn taps(r: &mut Rig, k: usize, n: usize, every: u32) {
    for _ in 0..n {
        r.hold(k, true);
        r.run(30);
        r.hold(k, false);
        r.run(every - 30);
        r.dry(mode::BEAT);
    }
}

fn answer(r: &mut Rig, m: u8) -> u16 {
    match r.dry(m) {
        pk::Response::Ack { detail, .. } => detail,
        a => panic!("{a:?}"),
    }
}

fn dry_rig() -> Rig {
    let mut r = Rig::new();
    r.run(5);
    r.dry(mode::ON_TYPED);
    r.run(5);
    r
}

#[test]
fn three_esc_or_five_fn_leave_dry_and_the_last_press_is_not_sent() {
    // the Esc key (even unbound), an Esc usage, a tap-Esc on a mod-tap, Fn
    for (k, n) in [(ESC_KEY, 3), (KE, 3), (KT, 3), (KF, 5)] {
        let mut r = dry_rig();
        taps(&mut r, k, n - 1, 200);
        assert_eq!(answer(&mut r, mode::ASK), detail::ON, "key {k}: one short");
        r.hold(k, true);
        r.run(30);
        r.hold(k, false);
        r.run(100);
        assert_eq!(answer(&mut r, mode::ASK), detail::ESCAPED, "key {k}: {n}");
        assert!(r.sent.is_empty(), "key {k}: {:?}", r.sent);
        // and the keyboard types again
        r.hold(KB, true);
        r.run(5);
        assert!(r.last.keyboard.contains(key::A));
    }
}

#[test]
fn the_third_esc_counts_only_within_the_window() {
    let mut r = dry_rig();
    // any three of these span more than the window
    taps(&mut r, KE, 8, GESTURE_MS / 2 + 50);
    assert_eq!(answer(&mut r, mode::ASK), detail::ON, "too slow");
    // quick ones after that: the window slides
    taps(&mut r, KE, 3, 100);
    assert_eq!(answer(&mut r, mode::ASK), detail::ESCAPED);
}

#[test]
fn the_fifth_fn_counts_only_within_the_window() {
    let mut r = dry_rig();
    taps(&mut r, KF, 8, GESTURE_MS / 4 + 50);
    assert_eq!(answer(&mut r, mode::ASK), detail::ON, "too slow");
    taps(&mut r, KF, 5, 100);
    assert_eq!(answer(&mut r, mode::ASK), detail::ESCAPED);
}

#[test]
fn another_key_in_between_starts_again() {
    let mut r = dry_rig();
    for (k, short) in [(KE, 2), (KF, 4)] {
        for _ in 0..3 {
            taps(&mut r, k, short, 100);
            taps(&mut r, KB, 1, 60);
        }
    }
    // Esc and Fn do not add up
    for _ in 0..5 {
        taps(&mut r, KE, 1, 100);
        taps(&mut r, KF, 1, 100);
    }
    assert_eq!(answer(&mut r, mode::ASK), detail::ON);
}

#[test]
fn outside_dry_the_keys_count_for_nothing() {
    let mut r = Rig::new();
    taps(&mut r, KE, 12, 100);
    taps(&mut r, KF, 12, 100);
    assert_eq!(answer(&mut r, mode::ASK), 0);
    assert!(!r.sent.is_empty(), "typed as ever");
    // nor do they carry into the next dry
    taps(&mut r, KE, 2, 100);
    r.dry(mode::ON_TYPED);
    taps(&mut r, KE, 1, 100);
    assert_eq!(answer(&mut r, mode::ASK), detail::ON);
}

#[test]
fn after_the_gesture_on_is_refused_until_a_typed_key_or_the_lock_out() {
    let mut r = dry_rig();
    taps(&mut r, KE, 3, 100);
    assert_eq!(answer(&mut r, mode::ON), detail::ESCAPED, "refused");
    assert_eq!(answer(&mut r, mode::BEAT), detail::ESCAPED);
    assert_eq!(
        answer(&mut r, mode::ON_TYPED),
        detail::ON,
        "typed into the page"
    );

    taps(&mut r, KF, 5, 100);
    r.run(LOCKOUT_MS);
    // a beat from a page that never noticed still turns nothing on
    assert_eq!(answer(&mut r, mode::BEAT), detail::ESCAPED);
    assert_eq!(answer(&mut r, mode::ON), detail::ON);
}

#[test]
fn a_usb_reset_ends_the_lock_out() {
    let mut r = dry_rig();
    taps(&mut r, KE, 3, 100);
    r.svc.dry.reset();
    assert_eq!(answer(&mut r, mode::ON), detail::ON);
}

#[test]
fn a_beat_never_turns_dry_on() {
    let mut r = Rig::new();
    assert_eq!(answer(&mut r, mode::BEAT), 0);
    r.dry(mode::ON_TYPED);
    r.run(TIMEOUT_MS + 5);
    assert_eq!(answer(&mut r, mode::BEAT), 0, "expired stays expired");
}
