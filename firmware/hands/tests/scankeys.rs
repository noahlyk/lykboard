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
