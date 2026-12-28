//! The F723's half of an update (`steno_hands::tagteam`), against a brain whose answers the test decides: a step the
//! brain refuses is passed on to it as an abort, an abort and a commit are never lost to a full link queue, and a
//! commit whose ack never came is a success when the brain restarts into the new version.

use steno_brain_core::link::{BrainLink, In, Out};
use steno_hands::link::{Event, Extra, HandsLink};
use steno_hands::tagteam::TagTeam;
use steno_protocol::link::{FRAME_LEN, Part, ack};
use steno_protocol::tagteam::{BrainUpdate, UpdateOp, UpdateReply, cmd, status};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seen {
    Begin(Part),
    Chunk(Part, u32),
    Commit(Part),
    Abort(Part),
}

struct Rig {
    hands: HandsLink,
    tt: TagTeam,
    brain: BrainLink,
    now: u32,
    boot_at: u32,
    /// What the brain reports in its hello reply
    dict_version: u32,
    /// Capabilities the brain reports besides its usual ones
    extra_caps: u32,
    /// Answer every update step OK as it comes (else the test answers)
    auto: bool,
    /// The last frame the brain took, for answering it: its link `seq`
    last: Option<(Seen, u16)>,
    seen: Vec<Seen>,
    replies: Vec<UpdateReply>,
}

impl Rig {
    fn new() -> Self {
        Self::with_caps(0)
    }

    fn with_caps(extra_caps: u32) -> Self {
        let mut r = Self {
            hands: HandsLink::new(b"test", 0),
            tt: TagTeam::new(true),
            brain: BrainLink::new(),
            now: 1,
            boot_at: 0,
            dict_version: 3,
            extra_caps,
            auto: true,
            last: None,
            seen: Vec::new(),
            replies: Vec::new(),
        };
        for _ in 0..50 {
            r.step();
            if r.hands.alive(r.now) {
                return r;
            }
        }
        panic!("the brain never came up");
    }

    fn step(&mut self) {
        self.now += 1;
        let (mut btx, mut htx) = ([0u8; FRAME_LEN], [0u8; FRAME_LEN]);
        let up = self.now - self.boot_at;
        self.brain.next_frame(up, &mut btx);
        self.hands.next_frame(self.now, &mut htx);
        let (code, note) = match self.brain.on_frame(up, &htx) {
            In::Hello { .. } => {
                self.brain.send(Out::HelloReply {
                    caps: steno_brain_core::caps(true, false)
                        | steno_protocol::link::caps::LEXICON_UPDATE
                        | self.extra_caps,
                    slot: 0,
                    blob_id: 7,
                    dict_version: self.dict_version,
                    fw: "brain".into(),
                });
                (None, None)
            }
            In::PartBegin { seq, part, .. } => (Some(seq), Some(Seen::Begin(part))),
            In::PartChunk {
                seq, part, offset, ..
            } => (Some(seq), Some(Seen::Chunk(part, offset))),
            In::PartCommit { seq, part } => (Some(seq), Some(Seen::Commit(part))),
            In::PartAbort { seq, part } => (Some(seq), Some(Seen::Abort(part))),
            _ => (None, None),
        };
        if let (Some(seq), Some(note)) = (code, note) {
            self.seen.push(note);
            self.last = Some((note, seq));
            if self.auto {
                self.brain.send(Out::Ack {
                    of_seq: seq,
                    code: ack::OK,
                });
            }
        }
        let ev = self.hands.on_frame(self.now, &btx);
        self.tt.on_event(&mut self.hands, &ev, self.now);
        self.tt.poll(&mut self.hands, self.now);
        while let Some(r) = self.tt.take_report() {
            if r[0] == cmd::BRAIN_UPDATE {
                self.replies.push(UpdateReply::decode(&r).unwrap());
            }
        }
        let _: &Event<'_> = &ev;
    }

    fn run(&mut self, ms: u32) {
        for _ in 0..ms {
            self.step();
        }
    }

    /// Run until the brain has taken a step like `want` (and say its ack when `auto` is off: the caller does).
    fn until(&mut self, want: Seen) {
        for _ in 0..2000 {
            if self.seen.contains(&want) {
                return;
            }
            self.step();
        }
        panic!("the brain never saw {want:?}; saw {:?}", self.seen);
    }

    fn ack_last(&mut self, code: u8) {
        let (_, seq) = self.last.take().expect("a step to answer");
        self.brain.send(Out::Ack { of_seq: seq, code });
    }

    fn request(
        &mut self,
        part: Part,
        op: UpdateOp,
        offset: u32,
        data: &[u8],
    ) -> Option<UpdateReply> {
        let r = BrainUpdate {
            target: part,
            op,
            offset,
            data,
        }
        .encode()
        .unwrap();
        let a = self
            .tt
            .request(&mut self.hands, &r, b"board", 0, self.now)?;
        Some(UpdateReply::decode(&a).unwrap())
    }

    fn begin(&mut self, part: Part, size: u32, version: u32) {
        let mut head = [0u8; 8];
        head[4..].copy_from_slice(&version.to_le_bytes());
        assert!(self.request(part, UpdateOp::Begin, size, &head).is_none());
    }

    /// The reply of an update step, waiting for it (running the rig).
    fn reply(&mut self) -> UpdateReply {
        for _ in 0..30_000 {
            if !self.replies.is_empty() {
                return self.replies.remove(0);
            }
            self.step();
        }
        panic!("no reply");
    }
}

#[test]
fn a_step_the_brain_refuses_is_passed_on_as_an_abort() {
    let mut r = Rig::new();
    r.auto = false;
    r.begin(Part::Dict, 100, 7);
    r.until(Seen::Begin(Part::Dict));
    r.ack_last(ack::FLASH_ERROR);
    let reply = r.reply();
    assert_eq!(
        (reply.status, reply.code),
        (status::BRAIN, ack::FLASH_ERROR)
    );
    // The F723 has forgotten the update, so the host's own abort would go nowhere: the brain is told now
    r.run(300);
    assert!(r.seen.contains(&Seen::Abort(Part::Dict)), "{:?}", r.seen);
}

#[test]
fn an_abort_is_never_lost_to_a_full_link_queue() {
    let mut r = Rig::new();
    while r.hands.extras_free() > 0 {
        assert!(r.hands.send(Extra::Options {
            spaces_after: true,
            start_attached: false,
            start_capitalized: false
        }));
    }
    assert_eq!(r.hands.extras_free(), 0);
    let reply = r.request(Part::Image, UpdateOp::Abort, 0, &[]).unwrap();
    assert_eq!(reply.status, status::OK);
    r.run(500);
    assert!(r.seen.contains(&Seen::Abort(Part::Image)), "{:?}", r.seen);
}

#[test]
fn a_commit_the_link_had_no_room_for_is_not_reported_done() {
    let mut r = Rig::new();
    r.auto = false;
    let data = [9u8; 40];
    r.begin(Part::Dict, 40, 7);
    r.until(Seen::Begin(Part::Dict));
    r.ack_last(ack::OK);
    assert_eq!(r.reply().status, status::OK);
    assert_eq!(
        r.request(Part::Dict, UpdateOp::Chunk, 0, &data)
            .unwrap()
            .status,
        status::OK
    );
    // Commit: the gathered bytes go first, as one link frame
    assert!(r.request(Part::Dict, UpdateOp::Commit, 40, &[]).is_none());
    r.until(Seen::Chunk(Part::Dict, 0));
    // The link's queue fills up while the chunk is being acknowledged
    while r.hands.extras_free() > 0 {
        assert!(r.hands.send(Extra::Options {
            spaces_after: true,
            start_attached: false,
            start_capitalized: false
        }));
    }
    r.ack_last(ack::OK);
    r.run(300);
    // The commit reached the brain in the end, and nothing said "done" before the brain did
    assert!(r.seen.contains(&Seen::Commit(Part::Dict)), "{:?}", r.seen);
    assert!(r.replies.is_empty(), "{:?}", r.replies.len());
    r.ack_last(ack::OK);
    let reply = r.reply();
    assert_eq!((reply.status, reply.op), (status::OK, UpdateOp::Commit));
}

/// A commit sent, no ack, the brain restarts and says what it runs now.
fn restart_after_commit(version_after: u32) -> UpdateReply {
    let mut r = Rig::new();
    r.auto = false;
    r.begin(Part::Dict, 40, 7);
    r.until(Seen::Begin(Part::Dict));
    r.ack_last(ack::OK);
    r.reply();
    r.request(Part::Dict, UpdateOp::Chunk, 0, &[1; 40]);
    r.request(Part::Dict, UpdateOp::Commit, 40, &[]);
    r.until(Seen::Chunk(Part::Dict, 0));
    r.ack_last(ack::OK);
    r.until(Seen::Commit(Part::Dict));
    // No ack: the brain restarts (back in 1.2 s, its clock from zero)
    r.brain = BrainLink::new();
    r.dict_version = version_after;
    let off = r.now;
    r.boot_at = off + 1200;
    for _ in 0..1200 {
        r.now += 1;
        let mut htx = [0u8; FRAME_LEN];
        r.hands.next_frame(r.now, &mut htx);
        r.tt.poll(&mut r.hands, r.now);
    }
    r.reply()
}

#[test]
fn a_commit_whose_ack_never_came_is_done_when_the_brain_comes_back_with_the_new_version() {
    let reply = restart_after_commit(7);
    assert_eq!((reply.status, reply.op), (status::OK, UpdateOp::Commit));
}

#[test]
fn but_not_when_it_comes_back_with_the_old_one() {
    let reply = restart_after_commit(3);
    assert_eq!(reply.status, status::NO_BRAIN);
}

/// A shutdown waits while a step that writes the brain's flash is in flight (`flash_busy`), and meanwhile no new
/// step is taken (`set_closing`): begin and chunk refused with `BUSY`, an abort still passed on.
#[test]
fn flash_busy_covers_each_step_in_flight_and_closing_takes_no_new_work() {
    let mut r = Rig::new();
    r.auto = false;
    assert!(!r.tt.flash_busy());
    r.begin(Part::Dict, 10_000, 7);
    assert!(r.tt.flash_busy(), "the begin is in flight");
    r.until(Seen::Begin(Part::Dict));
    r.ack_last(ack::OK);
    assert_eq!(r.reply().status, status::OK);
    assert!(!r.tt.flash_busy(), "between steps nothing is written");
    // a chunk that fills the gathered frame goes to the brain: in flight until its ack
    let data = [5u8; 56];
    let mut offset = 0;
    while !r.tt.flash_busy() {
        assert_eq!(
            r.request(Part::Dict, UpdateOp::Chunk, offset, &data)
                .map_or(status::OK, |a| a.status),
            status::OK
        );
        offset += 56;
    }
    r.until(Seen::Chunk(Part::Dict, 0));
    r.ack_last(ack::OK);
    assert_eq!(r.reply().status, status::OK);
    assert!(!r.tt.flash_busy());
    // closing: the next chunk and a new begin are refused, an abort is not
    r.tt.set_closing(true);
    let refused = r
        .request(Part::Dict, UpdateOp::Chunk, offset, &data)
        .unwrap();
    assert_eq!(refused.status, status::BUSY);
    let mut head = [0u8; 8];
    head[4..].copy_from_slice(&8u32.to_le_bytes());
    let refused = r.request(Part::Image, UpdateOp::Begin, 100, &head).unwrap();
    assert_eq!(refused.status, status::BUSY);
    assert!(!r.tt.flash_busy());
    // the wait over (the switch back in): the update goes on where it was
    r.tt.set_closing(false);
    assert_eq!(
        r.request(Part::Dict, UpdateOp::Chunk, offset, &data)
            .map_or(status::OK, |a| a.status),
        status::OK
    );
    r.tt.set_closing(true);
    let abort = r.request(Part::Dict, UpdateOp::Abort, 0, &[]).unwrap();
    assert_eq!(abort.status, status::OK);
    r.run(300);
    assert!(r.seen.contains(&Seen::Abort(Part::Dict)), "{:?}", r.seen);
    assert!(!r.tt.flash_busy());
}

/// A commit is in flight until the brain answers or goes away to restart into it; then nothing is being written.
#[test]
fn a_commit_is_flash_work_until_the_brain_restarts() {
    let mut r = Rig::new();
    r.auto = false;
    r.begin(Part::Dict, 40, 7);
    r.until(Seen::Begin(Part::Dict));
    r.ack_last(ack::OK);
    r.reply();
    r.request(Part::Dict, UpdateOp::Chunk, 0, &[1; 40]);
    r.request(Part::Dict, UpdateOp::Commit, 40, &[]);
    r.until(Seen::Chunk(Part::Dict, 0));
    r.ack_last(ack::OK);
    r.until(Seen::Commit(Part::Dict));
    assert!(r.tt.flash_busy(), "the commit's CRC pass and activation");
    // the brain restarts: the commit is no longer in flight
    r.brain = BrainLink::new();
    r.boot_at = r.now + 100_000;
    for _ in 0..3000 {
        r.now += 1;
        let mut htx = [0u8; FRAME_LEN];
        r.hands.next_frame(r.now, &mut htx);
        r.tt.poll(&mut r.hands, r.now);
    }
    assert!(!r.tt.flash_busy());
}

/// Dictionary overlay writes and clears are flash work in flight until answered (or `DICT_MS`); reads are not; while
/// closing, writes and clears are refused and reads still go.
#[test]
fn overlay_writes_are_flash_work_and_closing_refuses_new_ones() {
    use steno_protocol::link::caps::DICT_OVERLAY;
    use steno_protocol::tagteam::REPORT_LEN;
    let mut r = Rig::with_caps(DICT_OVERLAY);
    r.run(50);
    let report = |c: u8, id: u8| {
        let mut q = [0u8; REPORT_LEN];
        q[0] = c;
        q[1] = id;
        q
    };
    // a read: relayed, not flash work
    let a = r.tt.request(
        &mut r.hands,
        &report(cmd::DICT_STATUS, 1),
        b"board",
        0,
        r.now,
    );
    assert!(a.is_none(), "relayed to the brain");
    assert!(!r.tt.flash_busy());
    // its answer never comes: it times out, and a write goes next
    for _ in 0..steno_hands::tagteam::DICT_MS + 10 {
        r.step();
    }
    let a = r.tt.request(
        &mut r.hands,
        &report(cmd::DICT_WRITE, 2),
        b"board",
        0,
        r.now,
    );
    assert!(a.is_none(), "relayed to the brain");
    assert!(r.tt.flash_busy());
    // unanswered: the F723 gives up after DICT_MS, and with it the wait
    for _ in 0..steno_hands::tagteam::DICT_MS + 10 {
        r.step();
    }
    assert!(!r.tt.flash_busy());
    r.tt.set_closing(true);
    for c in [cmd::DICT_WRITE, cmd::DICT_CLEAR] {
        let a =
            r.tt.request(&mut r.hands, &report(c, 3), b"board", 0, r.now)
                .expect("answered at once");
        assert_eq!(a[1], status::BUSY, "{c:#x}");
    }
    let a = r.tt.request(
        &mut r.hands,
        &report(cmd::DICT_STATUS, 4),
        b"board",
        0,
        r.now,
    );
    assert!(a.is_none(), "a read still goes");
    assert!(!r.tt.flash_busy());
}
