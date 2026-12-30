//! The brain's per-frame logic (`steno_brain_core::session`) without the chip: strokes while an update runs, what
//! ends an update, the commit's CRC pass in pieces, and the restart after the commit's ack.

#![allow(clippy::cast_possible_truncation)]

use steno_brain_core::phases::Holds;
use steno_brain_core::session::{Identity, LINK_SILENT_MS, REBOOT_GRACE_MS, Session, VERIFY_BYTES};
use steno_brain_core::steno::{Brain, Solver};
use steno_brain_core::update::Flash;
use steno_engine::dict::{Builder, PackedDict};
use steno_engine::layout::Layout;
use steno_protocol::link::{BrainState, FRAME_LEN, Header, Message, Part, ack, decode, repeat};

struct Mem {
    parts: [Vec<u8>; 3],
    live: [Option<u32>; 3],
    fail_write: bool,
}

impl Flash for Mem {
    const SECTOR: u32 = 4096;
    fn capacity(&self, part: Part) -> u32 {
        self.parts[part as usize].len() as u32
    }
    fn erase(&mut self, part: Part, offset: u32) -> Result<(), ()> {
        let p = &mut self.parts[part as usize];
        let end = (offset as usize + 4096).min(p.len());
        p[offset as usize..end].fill(0xFF);
        Ok(())
    }
    fn write(&mut self, part: Part, offset: u32, data: &[u8]) -> Result<(), ()> {
        if self.fail_write {
            return Err(());
        }
        self.parts[part as usize][offset as usize..offset as usize + data.len()]
            .copy_from_slice(data);
        Ok(())
    }
    fn read(&self, _: Part, _: u32, out: &mut [u8]) -> Result<(), ()> {
        out.fill(0);
        Ok(())
    }
    fn activate(&mut self, part: Part, version: u32) -> Result<(), ()> {
        self.live[part as usize] = Some(version);
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Got {
    Ack(u16, u8),
    Status(BrainState),
    Output(String),
    /// A command or key combination for the host
    Command,
}

struct Rig {
    session: Session,
    brain: Brain<'static>,
    flash: Mem,
    now: u32,
    /// The F723's own numbers
    seq: u16,
    /// Seq of the brain's last frame, to acknowledge
    brain_seq: u16,
    got: Vec<Got>,
    /// Each status's detail, in order
    details: Vec<u16>,
}

const ID: Identity<'static> = Identity {
    caps: 0,
    slot: 0,
    blob_id: 0,
    dict_version: 1,
    fw: "t",
    have_dict: true,
};

fn dict() -> PackedDict<'static> {
    let (entries, bad) = steno_engine::dict::json::read(
        r#"{"KAT": "cat", "TKOG": "dog", "SKHR*EUPB": "{:run:something}"}"#,
        &Layout::lyk(),
    )
    .unwrap();
    assert_eq!(bad, 0);
    let mut b = Builder::new();
    b.add_table(entries);
    PackedDict::open(Box::leak(b.finish(1).into_boxed_slice()), true).unwrap()
}

impl Rig {
    fn new() -> Self {
        let mut r = Self {
            session: Session::new(),
            brain: Brain::new(dict(), Solver::new(None)),
            flash: Mem {
                parts: [vec![0; 1 << 20], vec![0; 1 << 20], vec![0; 1 << 20]],
                live: [None; 3],
                fail_write: false,
            },
            now: 1000,
            seq: 0,
            brain_seq: 0,
            got: Vec::new(),
            details: Vec::new(),
        };
        r.send(&Message::Hello { caps: 0, fw: b"f" });
        r
    }

    /// Take the brain's next frame (noting it), then give it the F723's `msg`.
    fn send(&mut self, msg: &Message<'_>) {
        self.now += 1;
        let mut out = [0u8; FRAME_LEN];
        self.session.link.next_frame(self.now, &mut out);
        let (h, m) = decode(&out).unwrap();
        match m {
            Message::Ack { of_seq, code } => self.got.push(Got::Ack(of_seq, code)),
            Message::Status { state, detail, .. } => {
                self.got.push(Got::Status(state));
                self.details.push(detail);
            }
            Message::Command { .. } => self.got.push(Got::Command),
            Message::Output { text, .. } => {
                self.got
                    .push(Got::Output(String::from_utf8(text.to_vec()).unwrap()));
            }
            _ => {}
        }
        if !matches!(m, Message::Idle | Message::Heartbeat { .. }) {
            self.brain_seq = h.seq;
        }
        self.seq += 1;
        let mut frame = [0u8; FRAME_LEN];
        msg.encode(
            Header {
                seq: self.seq,
                ack: self.brain_seq,
                flags: 0,
            },
            &mut frame,
        )
        .unwrap();
        self.session
            .on_frame(&mut self.brain, &mut self.flash, &ID, self.now, &frame);
    }

    /// A heartbeat: lets the brain's queue drain into `got` and acknowledges it.
    fn pump(&mut self, frames: usize) {
        for _ in 0..frames {
            self.send(&Message::Heartbeat { uptime_ms: 0 });
        }
    }

    fn stroke(&mut self, s: &str) -> String {
        let bits = Layout::lyk().parse_stroke(s).unwrap();
        let before = self.got.len();
        self.send(&Message::Stroke {
            bits,
            repeat: 0,
            time_ms: 0,
        });
        self.pump(3);
        self.got[before..]
            .iter()
            .filter_map(|g| match g {
                Got::Output(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    }

    fn begin(&mut self, part: Part, size: u32) -> u16 {
        self.send(&Message::PartBegin {
            part,
            size,
            crc: steno_protocol::crc::crc32(&vec![0u8; size as usize]),
            version: 5,
        });
        self.seq
    }

    fn acked(&self, seq: u16) -> Option<u8> {
        self.got.iter().find_map(|g| match g {
            Got::Ack(s, c) if *s == seq => Some(*c),
            _ => None,
        })
    }
}

/// keymux sends a command stroke once; holding it does not run the command again. Text repeats.
#[test]
fn a_repeated_stroke_types_again_but_runs_no_command() {
    let mut r = Rig::new();
    r.brain = Brain::new(dict(), Solver::new(None));
    let held = |r: &mut Rig, s: &str, kind: u8| {
        let bits = Layout::lyk().parse_stroke(s).unwrap();
        let before = r.got.len();
        r.send(&Message::Stroke {
            bits,
            repeat: kind,
            time_ms: 0,
        });
        r.pump(3);
        r.got[before..]
            .iter()
            // An answer that types nothing ends with an empty output frame (one echo a stroke): not typing
            .filter(|g| matches!(g, Got::Command) || matches!(g, Got::Output(t) if !t.is_empty()))
            .count()
    };
    r.stroke("KAT");
    assert_eq!(held(&mut r, "KAT", repeat::FIRST), 1);
    assert_eq!(held(&mut r, "KAT", repeat::AGAIN), 1);
    let before = r.got.len();
    r.stroke("SKHR*EUPB");
    assert!(r.got[before..].contains(&Got::Command));
    // The press that is held sends it once (its release sends nothing), the repeats after it do not
    assert_eq!(held(&mut r, "SKHR*EUPB", repeat::FIRST), 1);
    assert_eq!(held(&mut r, "SKHR*EUPB", repeat::AGAIN), 0);
}

#[test]
fn strokes_are_never_dropped_while_an_update_runs() {
    // An image: not what the engine reads
    let mut r = Rig::new();
    r.begin(Part::Image, 4096);
    assert!(r.session.updater.busy());
    assert_eq!(r.stroke("KAT"), "cat");
    // The lexicon: the solver rests, the dictionary answers
    let mut r = Rig::new();
    r.begin(Part::Lexicon, 4096);
    assert_eq!(r.stroke("TKOG"), "dog");
    // The dictionary: nothing to translate with, the stroke is typed as its keys
    let mut r = Rig::new();
    r.begin(Part::Dict, 4096);
    let typed = r.stroke("KAT");
    assert!(typed.starts_with("KA"), "{typed:?}");
    // ... and once it is over, as ever
    r.send(&Message::PartAbort { part: Part::Dict });
    assert!(!r.session.updater.busy());
    assert_eq!(r.stroke("TKOG"), "dog");
}

#[test]
fn the_brain_says_updating_while_it_is_and_ready_after() {
    let mut r = Rig::new();
    r.pump(3);
    r.got.clear();
    r.begin(Part::Dict, 100);
    r.pump(4);
    assert!(
        r.got.contains(&Got::Status(BrainState::Updating)),
        "{:?}",
        r.got
    );
    r.send(&Message::PartAbort { part: Part::Dict });
    r.pump(4);
    assert_eq!(
        r.got.iter().rev().find_map(|g| match g {
            Got::Status(s) => Some(*s),
            _ => None,
        }),
        Some(BrainState::Ready)
    );
}

#[test]
fn a_failed_chunk_a_hello_an_abort_and_a_silent_link_each_end_the_job() {
    // A chunk the flash refuses
    let mut r = Rig::new();
    r.begin(Part::Dict, 100);
    r.flash.fail_write = true;
    r.send(&Message::PartChunk {
        part: Part::Dict,
        offset: 0,
        data: &[1; 50],
    });
    assert!(!r.session.updater.busy());
    // A new hello (the F723 restarted, or the host's tool died and a new session began)
    let mut r = Rig::new();
    r.begin(Part::Lexicon, 100);
    assert!(r.session.updater.busy());
    r.send(&Message::Hello { caps: 0, fw: b"f" });
    assert!(!r.session.updater.busy());
    // An abort for another partition than the job's is not this job's end (another tool tidying up after its own
    // update, 2026-12-30: it ended the one in progress); its own partition's is
    let mut r = Rig::new();
    r.begin(Part::Lexicon, 100);
    r.send(&Message::PartAbort { part: Part::Dict });
    assert!(r.session.updater.busy());
    r.send(&Message::PartAbort {
        part: Part::Lexicon,
    });
    assert!(!r.session.updater.busy());
    // The F723 gone: nothing heard for LINK_SILENT_MS
    let mut r = Rig::new();
    r.begin(Part::Dict, 100);
    r.session
        .service(&mut r.flash, &ID, r.now + LINK_SILENT_MS - 1);
    assert!(r.session.updater.busy());
    r.session.service(&mut r.flash, &ID, r.now + LINK_SILENT_MS);
    assert!(!r.session.updater.busy());
}

/// A commit's data: `size` zero bytes, whose CRC the begin announced.
fn committed(r: &mut Rig, part: Part, size: u32) -> u16 {
    r.begin(part, size);
    for off in (0..size).step_by(200) {
        let n = 200.min(size - off) as usize;
        r.send(&Message::PartChunk {
            part,
            offset: off,
            data: &vec![0u8; n],
        });
    }
    r.send(&Message::PartCommit { part });
    r.seq
}

#[test]
fn the_crc_pass_runs_in_pieces_and_the_ack_comes_at_its_end() {
    let mut r = Rig::new();
    let size = 5 * VERIFY_BYTES + 100;
    let commit = committed(&mut r, Part::Dict, size);
    assert!(r.session.updater.verifying());
    assert_eq!(
        r.acked(commit),
        None,
        "not acknowledged before the CRC is checked"
    );
    // Between transfers, a piece at a time: the link stays served (the caller's loop goes on)
    let mut calls = 0;
    while r.session.updater.verifying() {
        r.now += 1;
        r.session.service(&mut r.flash, &ID, r.now);
        calls += 1;
        assert!(calls < 100);
    }
    assert!(calls >= 5, "the pass took {calls} pieces");
    r.pump(3);
    assert_eq!(r.acked(commit), Some(ack::OK));
    assert_eq!(r.flash.live[Part::Dict as usize], Some(5));
    assert!(!r.session.updater.busy());
}

#[test]
fn the_brain_restarts_after_the_ack_is_delivered_not_before() {
    let mut r = Rig::new();
    let commit = committed(&mut r, Part::Dict, 1000);
    while r.session.updater.verifying() {
        r.now += 1;
        r.session.service(&mut r.flash, &ID, r.now);
    }
    assert!(r.session.rebooting());
    assert!(!r.session.reboot_due(r.now), "the ack has not gone out");
    // The frames carrying it go out and the F723 acknowledges them
    for _ in 0..6 {
        r.pump(1);
    }
    assert_eq!(r.acked(commit), Some(ack::OK), "the F723 got the ack");
    assert!(r.session.reboot_due(r.now));
}

#[test]
fn the_brain_restarts_anyway_when_the_ack_cannot_be_delivered() {
    let mut r = Rig::new();
    committed(&mut r, Part::Dict, 1000);
    while r.session.updater.verifying() {
        r.now += 1;
        r.session.service(&mut r.flash, &ID, r.now);
    }
    let at = r.now;
    assert!(!r.session.reboot_due(at + REBOOT_GRACE_MS - 1));
    assert!(r.session.reboot_due(at + REBOOT_GRACE_MS));
}

#[test]
fn the_longest_hold_up_of_the_loop_is_in_the_status() {
    let mut r = Rig::new();
    r.pump(4);
    r.details.clear();
    // Short: kept, not reported on its own
    r.session.held_up(40, Holds::STROKE, &ID, r.now);
    r.pump(4);
    assert!(r.details.is_empty(), "{:?}", r.details);
    assert_eq!(r.session.longest_held_up(), 40);
    // Long: a status at once
    r.session.held_up(2500, Holds::WORK, &ID, r.now);
    r.pump(4);
    assert_eq!(r.details, [2500]);
    // Never down
    r.session.held_up(300, Holds::OVERLAY, &ID, r.now);
    r.pump(4);
    assert_eq!(r.details, [2500]);
    assert_eq!(r.session.longest_held_up(), 2500);
    // By what held it, for the status's engine page
    let holds = r.session.holds();
    assert_eq!(holds.longest_ms, [40, 2500, 300, 0, 0]);
    assert_eq!((holds.over, holds.cause), (2, Holds::WORK));
}
