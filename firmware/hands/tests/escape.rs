//! Esc in steno, as keymux hears of it: its overlay shows the board's keys and last stroke, so the board tells it of
//! the Esc its brain obeys (tag-team cap `ESC_ECHO`, a `0x8F` of its own), once a press, and marks what the brain
//! still answers to strokes from before. keymux's side of the same reports: its `daemon/boards.rs` tests.

#![allow(clippy::assert_is_empty)]

mod util;
use steno_common::keymap::Action;
use steno_common::keymaps::KeymapSet;
use steno_common::profile::ProfileSet;
use steno_common::service::ProfileService;
use steno_hands::tagteam::TagTeam;
use steno_protocol::link::{FRAME_LEN, Header, Message, decode, keys as typed};
use steno_protocol::tagteam::{self as tt, REPORT_LEN, caps, cmd};
use util::*;

const Q: &str = "R3C2";
const W: &str = "R3C3";
const ALL: u32 = caps::STROKE_ECHO | caps::ESC_ECHO | caps::STROKE_CAPTURE | caps::TEXT_ENTRY;

/// A board in steno, its brain's side of the link played by the test, and keymux.
struct Rig {
    b: Board,
    team: TagTeam,
    seq: u16,
}

impl Rig {
    fn new(host_caps: u32) -> Self {
        Self::on(Board::in_slot(STENO, true), host_caps)
    }

    fn on(b: Board, host_caps: u32) -> Self {
        let mut rig = Self {
            b,
            team: TagTeam::new(true),
            seq: 2000,
        };
        let hello = tt::Hello {
            version: tt::TAGTEAM_VERSION,
            caps: host_caps,
            blob_id: 0,
            dict_version: 0,
            board_fw: b"keymux",
            brain_fw: &[],
        };
        let ms = rig.b.ms;
        let answer = rig
            .team
            .request(&mut rig.b.link, &hello.encode(), b"t", 0, ms);
        let offered = tt::Hello::decode(&answer.unwrap()).unwrap().caps;
        assert_ne!(
            offered & caps::ESC_ECHO,
            0,
            "a board with a brain offers it"
        );
        rig.brain(None);
        rig.reports();
        rig
    }

    /// The brain takes every frame there is, and then sends `answer`: what it was told, with the frames' numbers.
    fn brain(&mut self, answer: Option<(u16, &str)>) -> Vec<(u16, String)> {
        let mut told = Vec::new();
        let mut frame = [0u8; FRAME_LEN];
        for i in 0..32 {
            self.b.link.next_frame(self.b.ms, &mut frame);
            let (header, message) = decode(&frame).unwrap();
            match message {
                Message::Keys { text } => {
                    told.push((header.seq, String::from_utf8(text.to_vec()).unwrap()));
                }
                Message::Stroke { .. } => told.push((header.seq, "stroke".into())),
                _ => {}
            }
            self.seq += 1;
            let reply = match answer {
                Some((stroke_seq, text)) if i == 31 => Message::Output {
                    stroke_seq,
                    backspaces: 0,
                    text: text.as_bytes(),
                },
                _ => Message::Heartbeat {
                    uptime_ms: self.b.ms,
                },
            };
            let header = Header {
                seq: self.seq,
                ack: header.seq,
                flags: 0,
            };
            reply.encode(header, &mut frame).unwrap();
            let event = self.b.link.on_frame(self.b.ms, &frame);
            self.team.on_event(&mut self.b.link, &event, self.b.ms);
        }
        told
    }

    fn escapes(&mut self) -> usize {
        let told = self.brain(None);
        told.iter()
            .filter(|(_, t)| *t == typed::ESCAPE.to_string())
            .count()
    }

    /// What keymux was sent since the last call.
    fn reports(&mut self) -> Vec<[u8; REPORT_LEN]> {
        self.team.poll(&mut self.b.link, self.b.ms);
        core::iter::from_fn(|| self.team.take_report()).collect()
    }
}

/// The report keymux's own test reads (`the_boards_esc_clears_the_keys_shown_and_keeps_the_tape`).
fn escape() -> [u8; REPORT_LEN] {
    let mut r = [0u8; REPORT_LEN];
    r[..2].copy_from_slice(&[0x8F, 0b100]);
    r
}

#[test]
fn esc_reaches_keymux_once_and_the_brain_as_ever() {
    let mut rig = Rig::new(ALL);
    rig.b.set(ESC, true);
    rig.b.wait(30);
    assert_eq!(rig.reports(), [escape()], "as it goes down");
    rig.b.set(ESC, false);
    rig.b.wait(5);
    assert!(rig.reports().is_empty(), "once a press");
    assert_eq!(rig.escapes(), 1, "the brain's escape");
    assert!(rig.b.seen.is_empty(), "nothing typed");
    rig.b.tap(ESC);
    assert_eq!(rig.reports(), [escape()], "the next press again");
}

#[test]
fn an_older_keymux_is_sent_what_it_was() {
    let mut rig = Rig::new(ALL & !caps::ESC_ECHO);
    rig.b.tap(Q);
    let stroke = rig.brain(None)[0].0;
    rig.b.tap(ESC);
    assert!(rig.reports().is_empty());
    rig.brain(Some((stroke, "late")));
    let late = rig.reports();
    assert_eq!(late.len(), 1);
    assert_eq!(late[0][1], 0, "no flag it does not know");
    // nor one that asks for the bit without the echoes, or that is gone
    let mut rig = Rig::new(caps::ESC_ECHO);
    rig.b.tap(ESC);
    assert!(rig.reports().is_empty());
    let mut rig = Rig::new(ALL);
    rig.b.wait(steno_hands::tagteam::HOST_LOST_MS);
    rig.b.tap(ESC);
    assert!(rig.reports().is_empty());
}

#[test]
fn while_keymux_has_the_strokes_esc_is_the_stroke_with_no_keys_and_nothing_else() {
    let mut rig = Rig::new(ALL);
    let mut capture = [0u8; REPORT_LEN];
    capture[..2].copy_from_slice(&[cmd::CAPTURE, tt::capture::STROKES]);
    let ms = rig.b.ms;
    rig.team.request(&mut rig.b.link, &capture, b"t", 0, ms);
    rig.reports();
    rig.b.tap(ESC);
    let sent = rig.reports();
    assert_eq!(sent.len(), 1, "one escape, not two");
    assert_eq!(sent[0][0], cmd::HANDOFF_STROKE);
    assert_eq!(sent[0][2..6], [0; 4]);
    assert_eq!(rig.escapes(), 0);
}

#[test]
fn esc_in_the_brains_own_window_reaches_keymux_too() {
    let mut rig = Rig::new(ALL);
    rig.b.keys.set_text_entry(false, true);
    rig.b.scan();
    rig.b.tap(ESC);
    assert_eq!(rig.reports(), [escape()]);
    assert_eq!(rig.escapes(), 1);
}

#[test]
fn a_bound_esc_and_fn_esc_are_no_escape_and_the_top_left_key_is() {
    let mut rig = Rig::new(ALL);
    rig.b.fn_esc();
    assert!(rig.reports().is_empty(), "Caps Lock");
    assert_eq!(rig.escapes(), 0);
    rig.b.tap(TOP_LEFT);
    assert_ne!(rig.b.slot(), STENO);
    assert_eq!(rig.reports(), [escape()], "steno is left, as ever");
    assert_eq!(rig.escapes(), 1);

    let a = steno_common::hid::key::A;
    let mut saved = KeymapSet::defaults();
    saved.slots[STENO].layers[0][idx(ESC)] = Action::Key(a);
    let svc = ProfileService::from_pages(&ProfileSet::defaults().serialize(), &saved.serialize());
    let mut b = Board::with(svc, true);
    b.host(STENO);
    let mut rig = Rig::on(b, ALL);
    rig.b.tap(ESC);
    assert!(rig.b.seen.contains(&a), "its own binding");
    assert!(rig.reports().is_empty());
    assert_eq!(rig.escapes(), 0);
}

#[test]
fn an_answer_that_comes_after_esc_says_its_stroke_was_before_it() {
    let mut rig = Rig::new(ALL);
    // One stroke the brain has read and not answered, one still queued for it
    rig.b.tap(Q);
    let first = rig.brain(None)[0].0;
    rig.b.tap(W);
    rig.b.tap(ESC);
    assert_eq!(rig.reports(), [escape()]);
    let told = rig.brain(Some((first, "one")));
    assert_eq!(told[0].1, "stroke", "then the Esc, in the order struck");
    assert_eq!(told[1].1, typed::ESCAPE.to_string());
    let flags = |rig: &mut Rig| rig.reports().iter().map(|r| r[1]).collect::<Vec<_>>();
    assert_eq!(flags(&mut rig), [0b1000]);
    rig.brain(Some((told[0].0, "two")));
    assert_eq!(flags(&mut rig), [0b1000]);
    // A stroke after it is an ordinary one, and the one before it still is not
    rig.b.tap(Q);
    let after = rig.brain(None)[0].0;
    rig.brain(Some((after, "three")));
    assert_eq!(flags(&mut rig), [0]);
    rig.brain(Some((told[0].0, "two")));
    assert_eq!(flags(&mut rig), [0b1000]);
}
