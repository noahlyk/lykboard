//! The default profile keys, end to end as the scan task runs them: rapid-trigger engine, steno filter, the active
//! slot's keymap, the switcher.

// Same pedantic opt-outs as the other host tests.
#![allow(
    clippy::cast_possible_truncation,
    clippy::missing_const_for_fn,
    clippy::needless_range_loop
)]

use steno_common::hid::key;
use steno_common::keymap::{Action, BASE, BoardEvent, FN_LAYER, Keyboard, MOUSE_LAYER};
use steno_common::keymaps::{Keymap, KeymapSet, NUM_LAYERS};
use steno_common::keytable::{KEY_IDS, NUM_KEYS, key_index};
use steno_common::profile::{NUM_SLOTS, ProfileSet, SLOT_NAMES};
use steno_common::protocol::{Request, Response, Status};
use steno_common::service::{Handled, ProfileService};
use steno_hands::capture::{StenoMap, bit};
use steno_hands::link::HandsLink;
use steno_hands::scankeys::ScanKeys;
use steno_protocol::link::{FRAME_LEN, Header, Message};

const GAMING: usize = 0;
const TYPING: usize = 1;
const STENO: usize = 2;
const PRACTICE: usize = 3;

const F1: &str = "R1C2";
const F8: &str = "R1C9";
const F10: &str = "R1C11";
const ESC: &str = "R4C1";
const FN: &str = "R6C11";
const THUMBS: [&str; 4] = ["T1", "T2", "T3", "T4"];

fn idx(id: &str) -> usize {
    key_index(id).unwrap()
}

fn link(brain: bool) -> HandsLink {
    let mut link = HandsLink::new(b"test", 0);
    if brain {
        let mut frame = [0u8; FRAME_LEN];
        link.next_frame(0, &mut frame);
        Message::HelloReply {
            caps: 0,
            slot: 0,
            blob_id: 0,
            dict_version: 0,
            fw: b"brain",
        }
        .encode(
            Header {
                seq: 1,
                ack: 1,
                flags: 0,
            },
            &mut frame,
        )
        .unwrap();
        link.on_frame(0, &frame);
        assert!(link.alive(1));
    }
    link
}

struct Board {
    svc: ProfileService,
    kb: Keyboard,
    keys: ScanKeys,
    link: HandsLink,
    held: [bool; NUM_KEYS],
    keymap_gen: u32,
    ms: u32,
    /// Every keyboard usage seen in any report since `clear`.
    seen: Vec<u8>,
}

impl Board {
    fn new(brain: bool) -> Self {
        Self::with(ProfileService::from_pages(&[0xFF; 64], &[0xFF; 64]), brain)
    }

    fn with(svc: ProfileService, brain: bool) -> Self {
        let mut kb = Keyboard::new();
        kb.switch_to(svc.active_keymap());
        let mut b = Self {
            svc,
            kb,
            keys: ScanKeys::new(),
            link: link(brain),
            held: [false; NUM_KEYS],
            keymap_gen: 0,
            ms: 1,
            seen: Vec::new(),
        };
        b.scan();
        b
    }

    fn slot(&self) -> usize {
        self.svc.engine.active_slot()
    }

    fn scan(&mut self) {
        self.ms += 1;
        let slot = self.slot();
        let depths = self.held.map(|d| if d { 1000 } else { 0 });
        let scanned = *self.svc.engine.process(&depths);
        let s = self
            .keys
            .scan(&mut self.link, slot == STENO, false, scanned, self.ms);
        if self.svc.keymap_gen() != self.keymap_gen {
            self.keymap_gen = self.svc.keymap_gen();
            self.kb.switch_to(self.svc.active_keymap());
        }
        self.kb.tick(self.svc.active_keymap(), self.ms);
        for (i, &d) in s.keys.iter().enumerate() {
            if d != self.kb.is_pressed(i) {
                if d {
                    self.kb.press_in(self.svc.active_keymap(), i);
                } else {
                    self.kb.release_in(self.svc.active_keymap(), i);
                }
            }
        }
        while let Some(BoardEvent::Profile(p)) = self.kb.take_event() {
            self.svc.board_toggle(p);
        }
        self.svc.on_scan(!s.any_down && self.kb.all_up());
        self.seen.extend(self.kb.reports().keyboard.usages());
    }

    fn set(&mut self, id: &str, down: bool) {
        self.held[idx(id)] = down;
        self.scan();
    }

    /// Press in order, release in reverse, then two idle scans (the switch, and the new steno mode).
    fn chord(&mut self, ids: &[&str]) {
        for id in ids {
            self.set(id, true);
        }
        for id in ids.iter().rev() {
            self.set(id, false);
        }
        self.scan();
        self.scan();
    }

    fn tap(&mut self, id: &str) {
        self.chord(&[id]);
    }

    fn fn_esc(&mut self) {
        self.chord(&[FN, ESC]);
    }

    fn host(&mut self, slot: usize) -> Status {
        let r = self
            .svc
            .handle(&Request::ActivateProfile { slot: slot as u8 });
        self.scan();
        self.scan();
        match r {
            Handled::Reply(Response::Ack { status, .. }) => status,
            h => panic!("{h:?}"),
        }
    }

    /// A board in `slot`, put there by the host (no override).
    fn in_slot(slot: usize, brain: bool) -> Self {
        let mut b = Self::new(brain);
        assert_eq!(b.host(slot), Status::Ok);
        assert_eq!(b.slot(), slot);
        b.seen.clear();
        b
    }
}

/// Every default action that differs from the common tables (`keymap::BASE`, `FN_LAYER`, `MOUSE_LAYER`).
fn expected_overrides(slot: usize) -> Vec<(usize, &'static str, Action)> {
    let mut v = vec![(1, ESC, Action::Profile(if slot == TYPING { 2 } else { 1 }))];
    if slot != GAMING {
        v.push((0, F1, Action::Profile(1)));
        v.push((0, F10, Action::Profile(2)));
        v.push((0, F8, Action::Profile(3)));
    }
    if slot == STENO || slot == PRACTICE {
        v.push((0, ESC, Action::Profile(1)));
    }
    if slot == PRACTICE {
        for (id, usage) in THUMBS.into_iter().zip([key::C, key::V, key::N, key::M]) {
            v.push((0, id, Action::Key(usage)));
        }
    }
    v
}

#[test]
fn each_slots_default_keymap_is_the_common_tables_plus_its_profile_keys() {
    for slot in 0..NUM_SLOTS {
        let map = Keymap::default_for_slot(slot);
        let over = expected_overrides(slot);
        for layer in 0..NUM_LAYERS {
            for i in 0..NUM_KEYS {
                let common = match layer {
                    0 => BASE[i],
                    1 => FN_LAYER[i].unwrap_or(Action::Transparent),
                    2 => MOUSE_LAYER[i].unwrap_or(Action::Transparent),
                    _ => Action::Transparent,
                };
                let want = over
                    .iter()
                    .find(|&&(l, id, _)| l == layer && idx(id) == i)
                    .map_or(common, |&(_, _, a)| a);
                assert_eq!(
                    map.layers[layer][i], want,
                    "slot {slot} layer {layer} {}",
                    KEY_IDS[i]
                );
            }
        }
        assert_eq!(map.validate(), Ok(()));
    }
    assert_eq!(SLOT_NAMES, ["gaming", "typing", "steno", "practice"]);
}

#[test]
fn the_practice_thumbs_are_the_steno_vowel_keys() {
    for (id, vowel) in THUMBS.into_iter().zip([bit::A, bit::O, bit::E, bit::U]) {
        assert_eq!(StenoMap::LYK.bits(idx(id)), vowel, "{id}");
    }
    for id in [F1, F8, F10, ESC, FN] {
        assert!(
            !StenoMap::LYK.is_steno(idx(id)),
            "{id} must not be captured"
        );
        assert!(!StenoMap::PLOVER.is_steno(idx(id)), "{id}");
    }
}

#[test]
fn f1_f10_f8_switch_in_typing_steno_and_practice_with_and_without_a_brain() {
    for brain in [false, true] {
        for from in [TYPING, STENO, PRACTICE] {
            for (id, to) in [(F1, TYPING), (F10, STENO), (F8, PRACTICE)] {
                let mut b = Board::in_slot(from, brain);
                b.tap(id);
                assert_eq!(b.slot(), to, "{id} from {from}, brain {brain}");
                assert_eq!(b.seen, [], "no F key reaches the host");
                assert_eq!(b.link.pending(), 0, "no stroke");
            }
        }
    }
}

#[test]
fn gaming_keeps_its_f_keys() {
    for (id, usage) in [(F1, key::F1), (F8, key::F8), (F10, key::F10)] {
        let mut b = Board::in_slot(GAMING, false);
        b.tap(id);
        assert_eq!(b.slot(), GAMING);
        assert!(b.seen.contains(&usage), "{id}");
    }
}

#[test]
fn fn_esc_goes_to_steno_from_typing_and_to_typing_from_everywhere_else() {
    for brain in [false, true] {
        for (from, to) in [
            (GAMING, TYPING),
            (TYPING, STENO),
            (STENO, TYPING),
            (PRACTICE, TYPING),
        ] {
            let mut b = Board::in_slot(from, brain);
            b.fn_esc();
            assert_eq!(b.slot(), to, "from {from}, brain {brain}");
            assert!(!b.seen.contains(&key::ESC));
        }
    }
    // Esc without Fn is Esc in gaming and typing
    for slot in [GAMING, TYPING] {
        let mut b = Board::in_slot(slot, false);
        b.tap(ESC);
        assert_eq!(b.slot(), slot);
        assert!(b.seen.contains(&key::ESC));
    }
}

#[test]
fn esc_alone_leaves_steno_and_practice() {
    for brain in [false, true] {
        for from in [STENO, PRACTICE] {
            let mut b = Board::in_slot(from, brain);
            b.tap(ESC);
            assert_eq!(b.slot(), TYPING, "from {from}, brain {brain}");
            assert!(!b.seen.contains(&key::ESC));
        }
    }
}

#[test]
fn round_trips_by_keys_alone() {
    for brain in [false, true] {
        let mut b = Board::new(brain);
        assert_eq!(b.slot(), TYPING, "boot");
        for (ids, to) in [
            (&[F10][..], STENO),
            (&[F1], TYPING),
            (&[F8], PRACTICE),
            (&[F10], STENO),
            (&[F8], PRACTICE),
            (&[F1], TYPING),
            (&[FN, ESC], STENO),
            (&[FN, ESC], TYPING),
            (&[FN, ESC], STENO),
            (&[F8], PRACTICE),
            (&[FN, ESC], TYPING),
        ] {
            b.chord(ids);
            assert_eq!(b.slot(), to, "{ids:?}, brain {brain}");
        }
    }
}

#[test]
fn steno_captures_strokes_but_never_the_way_out() {
    let mut b = Board::in_slot(STENO, true);
    b.chord(&["R4C2", "T1"]);
    assert_eq!(b.link.pending(), 1, "capture is running");
    assert_eq!(b.seen, []);
    // a profile key pressed during a chord: the switch waits for every finger, the stroke is still sent
    b.set("R4C3", true);
    b.set(F1, true);
    b.set(F1, false);
    assert_eq!(b.slot(), STENO);
    b.set("R4C3", false);
    b.scan();
    assert_eq!(b.slot(), TYPING);
    assert_eq!(b.link.pending(), 2);
    // and typing types again
    b.tap("R4C3");
    assert!(b.seen.contains(&key::S));
}

#[test]
fn practice_thumbs_type_c_v_n_m_and_nothing_is_captured() {
    for brain in [false, true] {
        let mut b = Board::in_slot(PRACTICE, brain);
        for (id, usage) in THUMBS.into_iter().zip([key::C, key::V, key::N, key::M]) {
            b.seen.clear();
            b.tap(id);
            assert_eq!(b.seen.first(), Some(&usage), "{id}");
            assert!(b.seen.iter().all(|&u| u == usage), "{id}: {:?}", b.seen);
        }
        b.seen.clear();
        b.tap("R4C2");
        assert!(b.seen.contains(&key::A));
        b.tap("R1C1");
        assert!(b.seen.contains(&key::CAPS_LOCK));
        assert_eq!(b.link.pending(), 0);
    }
}

#[test]
fn an_on_board_switch_holds_off_the_host_until_the_current_slots_key() {
    for (id, slot) in [(F1, TYPING), (F10, STENO), (F8, PRACTICE)] {
        let mut b = Board::in_slot(GAMING, false);
        b.fn_esc();
        b.tap(id);
        if slot == TYPING {
            // already there: that press itself handed control back
            assert_eq!(b.host(GAMING), Status::Ok);
            continue;
        }
        assert_eq!(b.host(GAMING), Status::Overridden);
        assert_eq!(b.host(slot), Status::Overridden);
        b.tap(id);
        assert_eq!(b.slot(), slot, "no switch");
        assert_eq!(b.host(GAMING), Status::Ok, "{id} again hands control back");
        assert_eq!(b.slot(), GAMING);
    }
    // the same key with no override takes it, although nothing switches
    let mut b = Board::new(false);
    b.tap(F1);
    assert_eq!(b.slot(), TYPING);
    assert_eq!(b.host(GAMING), Status::Overridden);
    b.tap(F1);
    assert_eq!(b.host(GAMING), Status::Ok);
}

#[test]
fn a_saved_keymap_wins_and_recovery_brings_the_defaults_back() {
    let mut saved = KeymapSet::defaults();
    saved.slots[TYPING].layers[0][idx(F1)] = Action::Key(key::F1);
    saved.slots[TYPING].layers[1][idx(ESC)] = Action::Transparent;
    let svc = ProfileService::from_pages(&ProfileSet::defaults().serialize(), &saved.serialize());
    let mut b = Board::with(svc, false);
    b.tap(F1);
    assert!(b.seen.contains(&key::F1));
    b.fn_esc();
    assert_eq!(b.slot(), TYPING);

    b.svc.recover();
    b.scan();
    b.seen.clear();
    b.tap(F1);
    assert_eq!(b.seen, []);
    // F1 in typing took the override above; Fn+Esc still switches
    b.fn_esc();
    assert_eq!(b.slot(), STENO);
    for slot in 0..NUM_SLOTS {
        assert_eq!(*b.svc.keymap(slot).unwrap(), Keymap::default_for_slot(slot));
    }
}
