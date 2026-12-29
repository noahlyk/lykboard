//! The brain-update indicator's start and stop (`TagTeam::flashing`): begin, abort, a failed step, a session nobody
//! drives any more, and the ROM loader's enter and exit.

use steno_hands::link::{Event, HandsLink};
use steno_hands::tagteam::{FLASH_QUIET_MS, TagTeam};
use steno_protocol::link::{self as sl, FRAME_LEN, Header, Message, Part, ack};
use steno_protocol::tagteam::{BrainUpdate, REPORT_LEN, RomLoader, RomOp, UpdateOp};

/// A link with a live brain, and a board that knows it.
fn up() -> (TagTeam, HandsLink) {
    let mut link = HandsLink::new(b"test", 0);
    let mut team = TagTeam::new(true);
    let mut frame = [0u8; FRAME_LEN];
    link.next_frame(0, &mut frame);
    Message::HelloReply {
        caps: sl::caps::ENGINE,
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
    let ev = link.on_frame(0, &frame);
    team.on_event(&mut link, &ev, 0);
    assert!(link.alive(1));
    (team, link)
}

/// The step waiting goes out (after what was queued before it, each acknowledged by the brain): its frame number.
fn sent(link: &mut HandsLink, now: u32) -> u16 {
    let mut frame = [0u8; FRAME_LEN];
    for _ in 0..8 {
        link.next_frame(now, &mut frame);
        if let Some(seq) = link.step_seq() {
            return seq;
        }
        let (header, _) = sl::decode(&frame).unwrap();
        Message::Heartbeat { uptime_ms: now }
            .encode(
                Header {
                    seq: 1,
                    ack: header.seq,
                    flags: 0,
                },
                &mut frame,
            )
            .unwrap();
        let _ = link.on_frame(now, &frame);
    }
    panic!("the step never went out");
}

/// The step waiting goes out and the brain answers it with `code`.
fn answered(team: &mut TagTeam, link: &mut HandsLink, now: u32, code: u8) {
    let mut frame = [0u8; FRAME_LEN];
    let of_seq = sent(link, now);
    Message::Ack { of_seq, code }
        .encode(
            Header {
                seq: 100 + u16::try_from(now).unwrap(),
                ack: of_seq,
                flags: 0,
            },
            &mut frame,
        )
        .unwrap();
    let ev = link.on_frame(now, &frame);
    assert_eq!(ev, Event::Ack { of_seq, code });
    team.on_event(link, &ev, now);
}

/// The brain acknowledges the step in flight.
fn acked(team: &mut TagTeam, link: &mut HandsLink, now: u32) {
    answered(team, link, now, ack::OK);
}

fn ask(team: &mut TagTeam, link: &mut HandsLink, r: [u8; REPORT_LEN], now: u32) {
    team.request(link, &r, b"test", 0, now);
}

fn update(op: UpdateOp, offset: u32, data: &[u8]) -> [u8; REPORT_LEN] {
    BrainUpdate {
        target: Part::Image,
        op,
        offset,
        data,
    }
    .encode()
    .unwrap()
}

fn rom(op: RomOp) -> [u8; REPORT_LEN] {
    RomLoader {
        op,
        baud: 115_200,
        data: &[],
    }
    .encode()
    .unwrap()
}

#[test]
fn an_update_shows_from_begin_to_abort() {
    let (mut team, mut link) = up();
    assert!(!team.flashing(5));
    ask(
        &mut team,
        &mut link,
        update(UpdateOp::Begin, 100, &[0; 8]),
        10,
    );
    assert!(team.flashing(11));
    acked(&mut team, &mut link, 15);
    assert!(team.flashing(16), "between two steps");
    ask(&mut team, &mut link, update(UpdateOp::Abort, 0, &[]), 20);
    assert!(!team.busy() && !team.flashing(21));
}

/// A whole update: begin, commit, the brain's answers.
#[test]
fn an_update_shows_until_its_commit_is_answered() {
    let (mut team, mut link) = up();
    ask(
        &mut team,
        &mut link,
        update(UpdateOp::Begin, 0, &[0; 8]),
        10,
    );
    acked(&mut team, &mut link, 15);
    ask(&mut team, &mut link, update(UpdateOp::Commit, 0, &[]), 20);
    assert!(team.flashing(21));
    acked(&mut team, &mut link, 30);
    assert!(!team.flashing(31));
}

/// A step the brain refuses ends it at once.
#[test]
fn a_failed_step_ends_the_indicator() {
    let (mut team, mut link) = up();
    ask(
        &mut team,
        &mut link,
        update(UpdateOp::Begin, 100, &[0; 8]),
        10,
    );
    answered(&mut team, &mut link, 15, ack::UNSUPPORTED);
    assert!(!team.flashing(16));
}

#[test]
fn a_step_the_brain_never_answers_ends_the_indicator() {
    let (mut team, mut link) = up();
    ask(
        &mut team,
        &mut link,
        update(UpdateOp::Begin, 100, &[0; 8]),
        10,
    );
    team.poll(&mut link, 60_000);
    assert!(!team.busy() && !team.flashing(60_001));
}

#[test]
fn the_rom_loader_shows_from_enter_to_exit_and_not_once_abandoned() {
    let (mut team, mut link) = up();
    ask(&mut team, &mut link, rom(RomOp::Enter), 10);
    assert!(team.flashing(11));
    ask(&mut team, &mut link, rom(RomOp::Read), 9_000);
    assert!(team.flashing(9_000 + FLASH_QUIET_MS - 1), "still driven");
    assert!(!team.flashing(9_000 + FLASH_QUIET_MS), "the tool is gone");
    ask(&mut team, &mut link, rom(RomOp::Read), 40_000);
    assert!(team.flashing(40_001));
    ask(&mut team, &mut link, rom(RomOp::Exit), 40_010);
    assert!(!team.flashing(40_011));
}

/// The link task read its clock, began to clock a frame, and the vendor task took the step meanwhile, a millisecond
/// later by its own reading: the step has waited no time at all, whichever clock the link task then judges it by.
#[test]
fn a_step_taken_while_a_frame_is_clocked_does_not_time_out_at_once() {
    for op in [UpdateOp::Begin, UpdateOp::Chunk] {
        let (mut team, mut link) = up();
        ask(
            &mut team,
            &mut link,
            update(UpdateOp::Begin, 1000, &[0; 8]),
            10,
        );
        if op == UpdateOp::Chunk {
            acked(&mut team, &mut link, 12);
            while team.take_report().is_some() {}
            // Enough 56-byte pieces to fill a link chunk: the last of them goes to the brain
            let mut at = 0;
            let mut frame = [0u8; FRAME_LEN];
            link.next_frame(19, &mut frame);
            for _ in 0..5 {
                ask(
                    &mut team,
                    &mut link,
                    update(UpdateOp::Chunk, at, &[7; 56]),
                    21,
                );
                at += 56;
            }
        } else {
            let mut frame = [0u8; FRAME_LEN];
            link.next_frame(9, &mut frame);
        }
        while team.take_report().is_some() {}
        // The frame clocked from before the step was taken: nothing in it, handled with the earlier reading
        let stale = if op == UpdateOp::Chunk { 20 } else { 9 };
        team.on_event(&mut link, &Event::None, stale);
        team.poll(&mut link, stale);
        assert!(team.busy(), "{op:?}: the update is still on");
        assert!(team.take_report().is_none(), "{op:?}: no time-out reported");
    }
}

/// The link task got no turn for a while (a store erase), a step was taken during that gap: its wait starts when it
/// was taken, not a gap later (in the future), and it still times out in the end.
#[test]
fn a_step_taken_during_a_stall_of_this_side_waits_its_full_time() {
    use steno_hands::tagteam::STEP_MS;
    let (mut team, mut link) = up();
    ask(
        &mut team,
        &mut link,
        update(UpdateOp::Begin, 1000, &[0; 8]),
        400,
    );
    team.on_event(&mut link, &Event::None, 401);
    team.poll(&mut link, 401);
    assert!(team.busy() && team.take_report().is_none());
    team.poll(&mut link, 400 + STEP_MS - 1);
    assert!(team.busy());
    team.poll(&mut link, 402 + STEP_MS);
    assert!(!team.busy(), "never answered: given up");
}

/// An answer that is not the step's own (an abort's ack, a late one to a step given up) does not move the update on.
#[test]
fn only_the_answer_to_the_step_in_flight_counts() {
    let (mut team, mut link) = up();
    ask(
        &mut team,
        &mut link,
        update(UpdateOp::Begin, 1000, &[0; 8]),
        10,
    );
    // Before the begin has even gone out
    team.on_event(
        &mut link,
        &Event::Ack {
            of_seq: 77,
            code: ack::OK,
        },
        11,
    );
    assert!(team.take_report().is_none(), "not the begin's answer");
    let seq = sent(&mut link, 12);
    team.on_event(
        &mut link,
        &Event::Ack {
            of_seq: seq.wrapping_add(5),
            code: ack::OK,
        },
        13,
    );
    assert!(team.take_report().is_none(), "another frame's answer");
    team.on_event(
        &mut link,
        &Event::Ack {
            of_seq: seq,
            code: ack::OK,
        },
        14,
    );
    assert!(team.take_report().is_some(), "the begin's answer");
}

/// keymux's window is open (it takes the strokes) and its next request comes while a frame is clocked: judged by the
/// link task's earlier clock keymux is not gone, and its window not closed.
#[test]
fn keymux_is_not_gone_for_a_request_taken_while_a_frame_is_clocked() {
    use steno_protocol::tagteam::{self as tt, caps, cmd};
    let (mut team, mut link) = up();
    team.host_seen(100);
    let hello = tt::Hello {
        version: tt::TAGTEAM_VERSION,
        caps: caps::STENO_ON_BOARD | caps::STROKE_HANDOFF | caps::STROKE_CAPTURE,
        blob_id: 0,
        dict_version: 0,
        board_fw: b"keymux",
        brain_fw: &[],
    }
    .encode();
    ask(&mut team, &mut link, hello, 100);
    let mut capture = [0u8; REPORT_LEN];
    capture[0] = cmd::CAPTURE;
    capture[1] = 1;
    ask(&mut team, &mut link, capture, 100);
    assert!(team.handing_off(true, 100));
    team.host_seen(101);
    team.poll(&mut link, 100);
    assert!(team.handing_off(true, 101), "the window is still open");
}
