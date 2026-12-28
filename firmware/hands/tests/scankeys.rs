//! A scan's keys on their way to the keymap: steno takes its keys, calibration takes all of them, and "all keys up"
//! means the fingers, not what is left for the keymap.

use steno_common::keytable::{NUM_KEYS, key_index};
use steno_hands::link::HandsLink;
use steno_hands::scankeys::ScanKeys;
use steno_protocol::link::{FRAME_LEN, Header, Message};

/// A link whose brain has just answered at time 0.
fn live_link() -> HandsLink {
    let mut link = HandsLink::new(b"test", 0);
    let mut frame = [0u8; FRAME_LEN];
    link.next_frame(0, &mut frame);
    let reply = Message::HelloReply {
        caps: 0,
        slot: 0,
        blob_id: 0,
        dict_version: 0,
        fw: b"brain",
    };
    reply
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
    link
}

fn down(ids: &[&str]) -> [bool; NUM_KEYS] {
    let mut d = [false; NUM_KEYS];
    for id in ids {
        d[key_index(id).unwrap()] = true;
    }
    d
}

const NONE: [bool; NUM_KEYS] = [false; NUM_KEYS];

#[test]
fn a_captured_chord_still_counts_as_keys_down() {
    let (mut link, mut keys) = (live_link(), ScanKeys::new());
    keys.scan(&mut link, true, false, NONE, 1);
    let s = keys.scan(&mut link, true, false, down(&["R4C2", "T1"]), 2);
    assert_eq!(s.keys, NONE, "steno took them");
    assert!(s.any_down, "so a profile switch must wait");
    let s = keys.scan(&mut link, true, false, NONE, 3);
    assert!(!s.any_down);
    assert_eq!(link.pending(), 1, "one stroke");
}

#[test]
fn nothing_is_typed_or_stroked_while_calibrating() {
    let (mut link, mut keys) = (live_link(), ScanKeys::new());
    keys.scan(&mut link, true, false, NONE, 1);
    for (ms, d) in [(2, down(&["R4C2", "R3C13"])), (3, NONE)] {
        let s = keys.scan(&mut link, true, true, d, ms);
        assert_eq!(s.keys, NONE);
    }
    assert_eq!(link.pending(), 0, "no stroke");
}

#[test]
fn keys_still_held_when_calibration_ends_stay_silent_until_let_go() {
    let (mut link, mut keys) = (live_link(), ScanKeys::new());
    keys.scan(&mut link, false, true, down(&["R3C2"]), 1);
    let s = keys.scan(&mut link, false, false, down(&["R3C2"]), 2);
    assert_eq!(s.keys, NONE);
    assert!(s.any_down);
    keys.scan(&mut link, false, false, NONE, 3);
    let s = keys.scan(&mut link, false, false, down(&["R3C2"]), 4);
    assert_eq!(s.keys, down(&["R3C2"]));
}

#[test]
fn a_key_stuck_down_after_calibration_does_not_mute_the_others() {
    let (mut link, mut keys) = (live_link(), ScanKeys::new());
    keys.scan(&mut link, false, true, down(&["R3C2"]), 1);
    let s = keys.scan(&mut link, false, false, down(&["R3C2", "R3C3"]), 2);
    assert_eq!(s.keys, down(&["R3C3"]));
}

// ---- keymux's overlay: the steno keys mirrored on Plover HID while the brain types as ever

use steno_common::plover;
use steno_hands::tagteam::TagTeam;
use steno_protocol::tagteam::{self as tt, caps};

/// One scan in the steno profile; the Plover HID bitmap it reported, if any.
fn step(keys: &mut ScanKeys, link: &mut HandsLink, held: &[&str], ms: u32) -> Option<u64> {
    let s = keys.scan(link, true, false, down(held), ms);
    assert_eq!(
        s.keys, NONE,
        "the steno keys are the capture's, mirror or not"
    );
    keys.take_plover().and_then(|r| plover::decode(&r))
}

#[test]
fn mirrored_keys_go_out_as_they_change_and_the_brain_still_gets_the_stroke() {
    let (mut link, mut keys) = (live_link(), ScanKeys::new());
    keys.set_keys_mirror(true);
    step(&mut keys, &mut link, &[], 1);
    let a = step(&mut keys, &mut link, &["R4C2"], 2).expect("a report as the key goes down");
    assert_ne!(a, 0);
    assert_eq!(
        step(&mut keys, &mut link, &["R4C2"], 3),
        None,
        "no change, no report"
    );
    let both = step(&mut keys, &mut link, &["R4C2", "R3C12"], 4).unwrap();
    assert_ne!(both, a);
    let one = step(&mut keys, &mut link, &["R3C12"], 5).unwrap();
    assert_eq!(one, both & !a, "as each comes up");
    assert_eq!(step(&mut keys, &mut link, &[], 6), Some(0));
    assert_eq!(link.pending(), 1, "and the brain translates the stroke");
}

#[test]
fn without_keymux_asking_nothing_is_mirrored() {
    let (mut link, mut keys) = (live_link(), ScanKeys::new());
    step(&mut keys, &mut link, &[], 1);
    assert_eq!(step(&mut keys, &mut link, &["R4C2"], 2), None);
    assert_eq!(step(&mut keys, &mut link, &[], 3), None);
    assert_eq!(link.pending(), 1);
}

#[test]
fn the_mirror_starting_or_stopping_mid_chord_splits_nothing() {
    let (mut link, mut keys) = (live_link(), ScanKeys::new());
    step(&mut keys, &mut link, &[], 1);
    assert_eq!(step(&mut keys, &mut link, &["R4C2"], 2), None);
    // On mid-chord: the key already down stays out, the next one shows
    keys.set_keys_mirror(true);
    let late = step(&mut keys, &mut link, &["R4C2", "R3C12"], 3).unwrap();
    assert_ne!(late, 0);
    assert_eq!(
        step(&mut keys, &mut link, &["R3C12"], 4),
        None,
        "A was never shown"
    );
    assert_eq!(step(&mut keys, &mut link, &[], 5), Some(0));
    assert_eq!(link.pending(), 1, "one stroke, whole, to the brain");
    // Off mid-chord: one all-up report, the brain's stroke as ever
    assert!(step(&mut keys, &mut link, &["R4C3"], 6).is_some());
    keys.set_keys_mirror(false);
    assert_eq!(step(&mut keys, &mut link, &["R4C3"], 7), Some(0));
    assert_eq!(step(&mut keys, &mut link, &[], 8), None);
    assert_eq!(link.pending(), 2);
}

#[test]
fn a_plover_machine_set_on_the_board_stays_a_machine_with_the_mirror_asked() {
    let (mut link, mut keys) = (live_link(), ScanKeys::new());
    keys.set_keys_mirror(true);
    keys.scan_plover(&mut link, true, false, NONE, None, plover::Mode::Machine, 1);
    keys.scan_plover(
        &mut link,
        true,
        false,
        down(&["R4C2"]),
        None,
        plover::Mode::Machine,
        2,
    );
    assert!(keys.take_plover().is_some());
    keys.scan_plover(&mut link, true, false, NONE, None, plover::Mode::Machine, 3);
    assert_eq!(
        link.pending(),
        0,
        "the brain is bypassed, as the owner set it"
    );
}

fn hello(team: &mut TagTeam, link: &mut HandsLink, host_caps: u32, ms: u32) -> u32 {
    let h = tt::Hello {
        version: tt::TAGTEAM_VERSION,
        caps: host_caps,
        blob_id: 0,
        dict_version: 0,
        board_fw: b"keymux",
        brain_fw: &[],
    };
    let answer = team.request(link, &h.encode(), b"board", 0, ms).unwrap();
    tt::Hello::decode(&answer).unwrap().caps
}

#[test]
fn the_mirror_is_on_while_keymux_asks_for_it_and_is_there() {
    let mut link = live_link();
    let mut team = TagTeam::new(true);
    assert!(!team.keys_mirror(1), "no keymux");
    let offered = hello(&mut team, &mut link, caps::STROKE_ECHO, 2);
    assert_ne!(
        offered & caps::KEYS_MIRROR,
        0,
        "a board with a brain offers it"
    );
    assert!(!team.keys_mirror(3), "a keymux that did not ask");
    hello(
        &mut team,
        &mut link,
        caps::STROKE_ECHO | caps::KEYS_MIRROR,
        4,
    );
    assert!(team.keys_mirror(5));
    assert!(
        !team.keys_mirror(4 + steno_hands::tagteam::HOST_LOST_MS),
        "keymux gone"
    );
    hello(&mut team, &mut link, caps::KEYS_MIRROR, 5000);
    assert!(team.keys_mirror(5001));
    // keymux stopping says hello without the bit
    hello(&mut team, &mut link, 0, 5002);
    assert!(!team.keys_mirror(5003));
    // A board without a brain has no brain to mirror beside
    let mut plain = TagTeam::new(false);
    assert_eq!(
        hello(&mut plain, &mut link, caps::KEYS_MIRROR, 6000) & caps::KEYS_MIRROR,
        0
    );
}

/// What keymux's lyk layer makes of a Plover HID key the board mirrors (keymux's default with its
/// lykboard keys: both S keys `S-`, every `*` and `#` the one key, `X1` / `X2` the join key,
/// `X3` the vowel key).
fn lyk_bit_of(name: &str) -> u32 {
    use steno_hands::capture::bit;
    match name {
        "S1-" | "S2-" => bit::S,
        "X1" | "X2" => bit::JOIN,
        "X3" => bit::SCHWA,
        _ if name.starts_with('*') => bit::STAR,
        _ if name.starts_with('#') => bit::NUM,
        _ => steno_hands::capture::StenoMap::PLOVER.bits(
            plover::MAP
                .iter()
                .find(|(_, n)| *n == name)
                .and_then(|(id, _)| key_index(id))
                .unwrap(),
        ),
    }
}

#[test]
fn the_mirror_carries_the_lyk_keys_the_board_strokes_so_the_overlay_draws_the_lyk_outline() {
    use steno_hands::capture::StenoMap;
    for &(id, name) in plover::MAP {
        let k = key_index(id).unwrap();
        assert_eq!(
            lyk_bit_of(name),
            StenoMap::LYK.bits(k),
            "{id}: mirrored as {name}, a different key than the board strokes"
        );
    }
    for k in 0..NUM_KEYS {
        if StenoMap::LYK.is_steno(k) {
            assert!(
                plover::is_key(k),
                "a lyk steno key the mirror leaves out: {k}"
            );
        }
    }
}
