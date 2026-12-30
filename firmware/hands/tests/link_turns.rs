//! The F723's side of the link's turns: a frame the brain's slave did not take goes again at once, an ack is taken
//! from whatever frame carries it, and the brain's line is asked only when the brain said it grants. The two chips'
//! loops together, with time, are `steno-brain-core`'s `tests/turn.rs`.

use steno_hands::link::{Event, Extra, HandsLink, PATIENT_RESEND_MS, RESEND_MS};
use steno_protocol::link::{self, FRAME_LEN, Header, LOST_RESEND_MS, Message, decode, flags};

fn frame(seq: u16, ack: u16, fl: u8, m: &Message<'_>) -> [u8; FRAME_LEN] {
    let mut f = [0u8; FRAME_LEN];
    m.encode(
        Header {
            seq,
            ack,
            flags: fl,
        },
        &mut f,
    )
    .unwrap();
    f
}

/// A link with the brain up (its hello reply had `caps`), at 10 ms.
fn up(caps: u32) -> HandsLink {
    let mut l = HandsLink::new(b"test", 0);
    let mut out = [0u8; FRAME_LEN];
    l.next_frame(0, &mut out);
    let hello = decode(&out).unwrap().0.seq;
    let r = frame(
        1,
        hello,
        0,
        &Message::HelloReply {
            caps,
            slot: 0,
            blob_id: 7,
            dict_version: 1,
            fw: b"brain",
        },
    );
    assert!(matches!(l.on_frame(10, &r), Event::Up { .. }));
    l
}

/// The slave was not armed: nothing on MISO.
const NOTHING: [u8; FRAME_LEN] = [0; FRAME_LEN];

#[test]
fn a_frame_clocked_into_no_slave_goes_again_at_once() {
    let mut l = up(0);
    let mut out = [0u8; FRAME_LEN];
    assert!(l.stroke(0x42, 0, 10));
    l.next_frame(10, &mut out);
    let seq = decode(&out).unwrap().0.seq;
    // Nothing came back: the brain has not got it. Again after LOST_RESEND_MS, the same number
    assert_eq!(l.on_frame(10, &NOTHING), Event::None);
    assert!(!l.wants_transfer(10));
    assert!(l.wants_transfer(10 + LOST_RESEND_MS));
    l.next_frame(10 + LOST_RESEND_MS, &mut out);
    let (h, m) = decode(&out).unwrap();
    assert!(matches!(m, Message::Stroke { bits: 0x42, .. }));
    assert_eq!(h.seq, seq);
    // Lost again and again: twice as long each time, never longer than the ordinary resend
    let mut at = 10 + LOST_RESEND_MS;
    let mut waits = Vec::new();
    for _ in 0..8 {
        assert_eq!(l.on_frame(at, &NOTHING), Event::None);
        let mut wait = 0;
        while !l.wants_transfer(at + wait) {
            wait += 1;
        }
        waits.push(wait);
        at += wait;
        l.next_frame(at, &mut out);
        assert_eq!(decode(&out).unwrap().0.seq, seq);
    }
    assert_eq!(
        waits,
        [2, 4, 8, 16, RESEND_MS, RESEND_MS, RESEND_MS, RESEND_MS]
    );
    assert_eq!(l.turns.lost, 9);
    assert_eq!(l.turns.resent_slow, 0);
    // A broken frame back is the same: sent again at once
    let mut broken = frame(2, 0, 0, &Message::Heartbeat { uptime_ms: 5 });
    broken[20] ^= 0x10;
    assert_eq!(l.on_frame(at, &broken), Event::None);
    assert_eq!(l.errors, 1);
    assert!(l.wants_transfer(at + RESEND_MS));
    // Taken at last: acknowledged, nothing more to send
    l.next_frame(at + RESEND_MS, &mut out);
    let r = frame(1, seq, 0, &Message::Heartbeat { uptime_ms: 6 });
    assert_eq!(l.on_frame(at + RESEND_MS, &r), Event::None);
    assert_eq!(l.pending(), 0);
    assert!(!l.wants_transfer(at + RESEND_MS + 1));
    assert_eq!(l.turns.acked, 1);
}

#[test]
fn a_lost_frame_goes_with_a_transfer_the_brain_asked_for() {
    // The brain's line asks before the frame's own time: its slave is armed, so the frame goes now
    let mut l = up(0);
    let mut out = [0u8; FRAME_LEN];
    assert!(l.stroke(0x42, 0, 10));
    l.next_frame(10, &mut out);
    let seq = decode(&out).unwrap().0.seq;
    assert_eq!(l.on_frame(10, &NOTHING), Event::None);
    l.next_frame(10, &mut out);
    let (h, m) = decode(&out).unwrap();
    assert!(matches!(m, Message::Stroke { .. }));
    assert_eq!(h.seq, seq);
    // A frame that came back whole ends that: the next send waits its ordinary time
    let r = frame(1, 0, 0, &Message::Heartbeat { uptime_ms: 5 });
    assert_eq!(l.on_frame(10, &r), Event::None);
    assert!(!l.wants_transfer(11));
    l.next_frame(11, &mut out);
    assert!(matches!(decode(&out).unwrap().1, Message::Heartbeat { .. }));
    // A heartbeat that got nothing back does not make the frame in flight a lost one
    assert_eq!(l.on_frame(11, &NOTHING), Event::None);
    assert!(!l.wants_transfer(13));
    assert!(l.wants_transfer(10 + RESEND_MS));
    l.next_frame(10 + RESEND_MS, &mut out);
    assert_eq!((l.turns.lost, l.turns.resent_slow), (1, 1));
}

#[test]
fn a_busy_brain_is_still_sent_a_lost_frame_at_once() {
    let mut l = up(0);
    let mut out = [0u8; FRAME_LEN];
    // The brain says it is busy: the ordinary resend is the patient one
    let busy = frame(1, 0, flags::BUSY, &Message::Heartbeat { uptime_ms: 5 });
    assert_eq!(l.on_frame(11, &busy), Event::None);
    assert!(l.send(Extra::Host { caps: 3 }));
    l.next_frame(12, &mut out);
    assert_eq!(l.on_frame(12, &NOTHING), Event::None);
    assert!(l.wants_transfer(12 + LOST_RESEND_MS));
    l.next_frame(13, &mut out);
    assert!(matches!(decode(&out).unwrap().1, Message::Host { caps: 3 }));
    // Taken this time (a frame back), not acknowledged yet: then the patient wait
    assert_eq!(l.on_frame(13, &busy), Event::None);
    assert!(!l.wants_transfer(13 + RESEND_MS));
    assert!(l.wants_transfer(13 + PATIENT_RESEND_MS));
}

#[test]
fn an_ack_on_a_frame_sent_again_is_taken() {
    // The brain makes its frame again until it is acknowledged; the one made again carries the ack of what the
    // F723 sent meanwhile. The frame is dropped (taken already), its ack is not: it never comes again
    let mut l = up(0);
    let mut out = [0u8; FRAME_LEN];
    let status = Message::Status {
        state: link::BrainState::Ready,
        slot: 0,
        detail: 0,
        uptime_ms: 3,
    };
    assert!(matches!(
        l.on_frame(11, &frame(2, 0, 0, &status)),
        Event::Status { .. }
    ));
    assert!(l.send(Extra::Host { caps: 3 }));
    l.next_frame(12, &mut out);
    let seq = decode(&out).unwrap().0.seq;
    // The brain's status again (it had not seen the ack of it yet), now acknowledging the host caps
    assert_eq!(l.on_frame(12, &frame(2, seq, 0, &status)), Event::None);
    assert_eq!(l.extras_pending(), 0, "acknowledged");
    assert!(!l.wants_transfer(12 + RESEND_MS));
    assert_eq!(
        (l.turns.acked, l.turns.ack_slow, l.turns.resent_slow),
        (1, 0, 0)
    );
}

#[test]
fn the_brains_line_is_asked_only_of_a_brain_that_grants() {
    use steno_protocol::dict::detail::turn as at;
    let l = up(link::caps::ENGINE);
    assert!(!l.handshake());
    let mut l = up(link::caps::ENGINE | link::caps::READY_LINE);
    assert!(l.handshake());
    // The glue's waits are kept for the status
    l.granted(true, 120);
    l.granted(true, 80);
    l.granted(false, 50_000);
    assert_eq!(
        (l.turns.requests, l.turns.grant_max_us, l.turns.ungranted),
        (3, 50_000, 1)
    );
    let mut page = steno_protocol::dict::Detail::new(steno_protocol::dict::detail::turn::PAGE);
    l.turns.write(l.handshake(), &mut page);
    assert_eq!(
        [
            page.get(at::F_HANDSHAKE),
            page.get(at::F_REQUESTS),
            page.get(at::F_GRANT_US),
            page.get(at::F_GRANT_MAX_US),
            page.get(at::F_UNGRANTED)
        ],
        [1, 3, 16_733, 50_000, 1]
    );
    // A lost brain is clocked as before, until its next hello reply says otherwise
    let mut out = [0u8; FRAME_LEN];
    for now in (50..=700).step_by(50) {
        l.next_frame(now, &mut out);
        assert_eq!(l.on_frame(now, &NOTHING), Event::None);
    }
    assert!(matches!(decode(&out).unwrap().1, Message::Hello { .. }));
    assert!(!l.handshake());
}
