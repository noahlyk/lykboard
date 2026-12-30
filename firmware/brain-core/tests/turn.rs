//! The link's turns with time: both chips' glue loops (`brain/src/main.rs`, `app/src/steno.rs` `brain_task`) modelled
//! in microseconds around the real link code of both sides (`Session`, `BrainLink`, `turn::Line`, `HandsLink`, `TagTeam`).
//!
//! The brain's SPI slave takes a frame only while it is armed: from its loop arming it (the frame before handled,
//! the next one made: [`Cfg::rearm_us`], the board's 85 to 387 us on average) until the F723 has clocked it. A frame
//! the F723 clocks outside that is lost: the F723 reads nothing back. On the board that cost 45 % of the requests
//! relayed to the brain a resend 100 ms later (30 ms when the brain was not busy), and keymux's race answer 134 ms.
//!
//! What is held here: with the brain's line as its ready line (`link::caps::READY_LINE`) no frame is clocked into a
//! slave that is not armed and every relayed request and race question is round the link in under 5 ms at the 99th
//! percentile; with a brain or an F723 from before, frames are still lost but go again within a millisecond or two,
//! never after 30 or 100 ms, and nothing hangs.

#![allow(
    clippy::cast_possible_truncation,
    clippy::too_many_lines,
    clippy::large_enum_variant,
    clippy::large_types_passed_by_value
)]

use std::collections::VecDeque;
use steno_brain_core::link::Out;
use steno_brain_core::session::{Identity, Session};
use steno_brain_core::steno::{Brain, Solver};
use steno_brain_core::turn::Line;
use steno_brain_core::update::Flash;
use steno_engine::dict::{Builder, PackedDict};
use steno_hands::link::HandsLink;
use steno_hands::tagteam::TagTeam;
use steno_protocol::dict::{Detail, detail};
use steno_protocol::link::{self, FRAME_LEN, GRANT_MS, Message, Part};
use steno_protocol::tagteam::{self, Hello, Offload, caps, cmd};

struct NoFlash;
impl Flash for NoFlash {
    const SECTOR: u32 = 4096;
    fn capacity(&self, _: Part) -> u32 {
        0
    }
    fn erase(&mut self, _: Part, _: u32) -> Result<(), ()> {
        Err(())
    }
    fn write(&mut self, _: Part, _: u32, _: &[u8]) -> Result<(), ()> {
        Err(())
    }
    fn read(&self, _: Part, _: u32, _: &mut [u8]) -> Result<(), ()> {
        Err(())
    }
    fn activate(&mut self, _: Part, _: u32) -> Result<(), ()> {
        Err(())
    }
}

/// The model's step.
const STEP_US: u64 = 10;
/// One SPI transfer of a frame each way (256 bytes at 13.5 MHz).
const TRANSFER_US: u64 = 150;
/// The brain's loop looks at its transfer and the pads this often while it waits.
const LOOK_US: u64 = 50;
/// The F723's task after a transfer: the frame read, the tag-team handler.
const F723_AFTER_US: u64 = 30;
/// The solver blob both sides read with.
const BLOB: u64 = 7;

#[derive(Clone, Copy)]
struct Cfg {
    /// The brain's line grants (this firmware). False: the brain's loop from before (its line asks for its own
    /// frames only, and it takes the F723's line for a transfer under way), and no `READY_LINE` in its hello reply
    brain_grants: bool,
    /// The F723's task asks before it clocks a frame of its own (this firmware). False: the task from before
    f723_asks: bool,
    /// From the loop seeing a transfer's end to the slave armed again: handling the frame, making the next. The
    /// board's status: 53 to 387 us on average
    rearm_us: (u64, u64),
    /// Slices of work the brain's loop does between looks, each this long, while `slicing` (a slow stroke read on)
    slice_us: u64,
}

impl Cfg {
    const NEW: Self = Self {
        brain_grants: true,
        f723_asks: true,
        rearm_us: (60, 400),
        slice_us: 4_000,
    };
}

enum F723 {
    Idle,
    /// Its line low, waiting for the brain's: since when, and whether the brain's line has been high since the last
    /// transfer
    Asking {
        since: u64,
    },
    Clocking {
        until: u64,
        tx: [u8; FRAME_LEN],
        slave: Option<[u8; FRAME_LEN]>,
    },
    After {
        until: u64,
    },
}

struct Model {
    cfg: Cfg,
    us: u64,
    rng: u64,
    // The brain
    session: Session,
    brain: Brain<'static>,
    id: Identity<'static>,
    line: Line,
    /// The frame the slave is armed with, and whether the F723 is clocking it now
    armed: Option<[u8; FRAME_LEN]>,
    clocked: bool,
    /// A transfer into the armed slave ended: what came in, for the loop's next look
    came: Option<[u8; FRAME_LEN]>,
    /// The loop is away until then (a frame handled, a slice): no looks
    away_until: u64,
    next_look: u64,
    /// The brain's line, as its loop drives it
    line_low: bool,
    /// The loop from before: the F723 was seen clocking the armed frame
    old_clocking: bool,
    slicing: bool,
    frozen: bool,
    // The F723
    hands: HandsLink,
    tt: TagTeam,
    f723: F723,
    host_low: bool,
    select_low: bool,
    released: bool,
    clocked_ms: u32,
    tick_at: u64,
    signal: bool,
    line_was: bool,
    // What happened
    transfers: u64,
    /// Transfers clocked while the slave was not armed, and those of them that carried a frame that needs an ack
    unarmed: u64,
    frames_lost: u64,
    /// Race answers that reached the brain: id, when
    race_in: Vec<(u16, u64)>,
    /// Reports for the host
    reports: VecDeque<[u8; tagteam::REPORT_LEN]>,
}

fn image() -> &'static [u8] {
    Box::leak(Builder::new().finish(1).into_boxed_slice())
}

impl Model {
    fn new(cfg: Cfg) -> Self {
        let dict = PackedDict::open(image(), true).unwrap();
        let mut brain = Brain::new(dict, Solver::new(None));
        brain.blob_id = BLOB;
        let mut brain_caps = link::caps::ENGINE
            | link::caps::SOLVER
            | link::caps::SOLVER_RACE
            | link::caps::DICT_OVERLAY;
        if cfg.brain_grants {
            brain_caps |= link::caps::READY_LINE;
        }
        let mut m = Self {
            cfg,
            us: 0,
            rng: 0x9E37_79B9_7F4A_7C15,
            session: Session::new(),
            brain,
            id: Identity {
                caps: brain_caps,
                slot: 0,
                blob_id: BLOB,
                dict_version: 1,
                fw: "brain",
                have_dict: true,
            },
            line: Line::new(),
            armed: None,
            clocked: false,
            came: None,
            away_until: 0,
            next_look: 0,
            line_low: false,
            old_clocking: false,
            slicing: false,
            frozen: false,
            hands: HandsLink::new(b"f723", 0),
            tt: TagTeam::new(true),
            f723: F723::Idle,
            host_low: false,
            select_low: false,
            released: true,
            clocked_ms: 0,
            tick_at: 0,
            signal: false,
            line_was: false,
            transfers: 0,
            unarmed: 0,
            frames_lost: 0,
            race_in: Vec::new(),
            reports: VecDeque::new(),
        };
        // The brain comes up, keymux says hello and agrees to the race
        m.run_until(|m| m.hands.alive(m.ms()), 2_000_000);
        m.keymux_hello();
        m.run_for(50_000);
        assert!(m.hands.alive(m.ms()), "the brain is up");
        assert_eq!(m.hands.handshake(), cfg.brain_grants);
        m
    }

    const fn ms(&self) -> u32 {
        (self.us / 1000) as u32
    }

    const fn rand(&mut self, lo: u64, hi: u64) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        lo + self.rng % (hi - lo + 1)
    }

    fn keymux_hello(&mut self) {
        let hello = Hello {
            version: tagteam::TAGTEAM_VERSION,
            caps: caps::UNICODE | caps::SOLVER_RACE | caps::STENO_ON_BOARD | caps::CMD_KEYS,
            blob_id: 0,
            dict_version: 0,
            board_fw: b"keymux",
            brain_fw: &[],
        };
        let now = self.ms();
        assert!(
            self.tt
                .request(&mut self.hands, &hello.encode(), b"board", 0, now)
                .is_some()
        );
        self.signal = true;
    }

    /// A request from the host for the vendor task (`app/src/steno.rs` `vendor_request`): it wakes the brain's task.
    fn host_request(&mut self, r: &[u8; tagteam::REPORT_LEN]) -> Option<[u8; tagteam::REPORT_LEN]> {
        let now = self.ms();
        let answer = self.tt.request(&mut self.hands, r, b"board", 0, now);
        self.tt.poll(&mut self.hands, now);
        if self.hands.wants_transfer(now) {
            self.signal = true;
        }
        answer
    }

    /// The brain's loop, as `brain/src/main.rs`.
    fn brain_step(&mut self) {
        if self.frozen || self.us < self.away_until {
            return;
        }
        let now = self.ms();
        if self.armed.is_none() && self.came.is_none() {
            // Arm the next frame, once a transfer under way is over (this loop: the select; the one before: the
            // F723's line)
            let under_way = if self.cfg.brain_grants {
                self.select_low
            } else {
                self.host_low
            };
            if under_way {
                return;
            }
            let mut frame = [0u8; FRAME_LEN];
            self.session.link.next_frame(now, &mut frame);
            self.armed = Some(frame);
            self.line.armed();
            self.old_clocking = false;
            self.look();
            self.next_look = self.us + LOOK_US;
            return;
        }
        if self.us < self.next_look {
            return;
        }
        self.next_look = self.us + LOOK_US;
        if let Some(rx) = self.came.take() {
            // The transfer is done: the line high, the frame handled, then the next one made and armed
            self.line_low = false;
            self.line.done();
            if let Ok((_, Message::RaceAnswer { id, .. })) = link::decode(&rx) {
                self.race_in.push((id, self.us));
            }
            let id = self.id;
            self.session
                .on_frame(&mut self.brain, &mut NoFlash, &id, now, &rx);
            let (lo, hi) = self.cfg.rearm_us;
            self.away_until = self.us + self.rand(lo, hi);
            return;
        }
        self.look();
        // A slice of a slow stroke between looks, the slave armed
        if self.slicing && self.armed.is_some() && !self.clocked {
            let may = if self.cfg.brain_grants {
                let may = self.line.may_work(self.us);
                if may {
                    self.line_low = false;
                }
                may
            } else {
                true
            };
            if may {
                self.away_until = self.us + self.cfg.slice_us;
            }
        }
    }

    /// One look at the pads: the brain's line follows.
    fn look(&mut self) {
        let wants = self.session.link.wants_irq();
        if self.cfg.brain_grants {
            self.line_low = self
                .line
                .look(self.us, wants, self.host_low, self.select_low);
        } else {
            // The loop from before: pulled for its own frame, let go when the F723's line falls
            if self.host_low {
                self.old_clocking = true;
            }
            if self.old_clocking {
                self.line_low = false;
            } else if wants {
                self.line_low = true;
            }
        }
    }

    /// The F723's brain task, as `app/src/steno.rs`.
    fn f723_step(&mut self) {
        let now = self.ms();
        let edge = self.line_low != self.line_was;
        self.line_was = self.line_low;
        match self.f723 {
            F723::After { until } => {
                if self.us < until {
                    return;
                }
                self.f723 = F723::Idle;
            }
            F723::Clocking { until, tx, slave } => {
                if self.us < until {
                    return;
                }
                self.finish(&tx, slave);
                return;
            }
            F723::Asking { since } => {
                // An old request first lets go, then the grant
                if !self.line_low {
                    self.released = true;
                }
                let granted = self.released && self.line_low;
                if granted || self.us - since >= u64::from(GRANT_MS) * 1000 {
                    self.hands.granted(granted, (self.us - since) as u32);
                    self.clock();
                }
                return;
            }
            F723::Idle => {}
        }
        // Idle: woken by the brain's line, the scan's or the vendor task's signal, or a millisecond's tick
        if !(edge || self.signal || self.us >= self.tick_at) {
            return;
        }
        self.signal = false;
        self.tick_at = self.us + 1000;
        self.tt.poll(&mut self.hands, now);
        let due = self.hands.wants_transfer(now);
        let asked = self.line_low && (self.released || now.wrapping_sub(self.clocked_ms) >= 3);
        if !due && !asked {
            if !self.line_low {
                self.released = true;
            }
            return;
        }
        if !asked && self.cfg.f723_asks && self.hands.handshake() {
            self.host_low = true;
            self.f723 = F723::Asking { since: self.us };
            return;
        }
        self.clock();
    }

    /// The F723 clocks a frame: what the slave is armed with goes the other way, if it is armed now.
    fn clock(&mut self) {
        let now = self.ms();
        let mut tx = [0u8; FRAME_LEN];
        self.hands.next_frame(now, &mut tx);
        self.host_low = true;
        self.select_low = true;
        self.clocked = self.armed.is_some();
        self.f723 = F723::Clocking {
            until: self.us + TRANSFER_US,
            tx,
            slave: self.armed,
        };
    }

    fn finish(&mut self, tx: &[u8; FRAME_LEN], slave: Option<[u8; FRAME_LEN]>) {
        let now = self.ms();
        self.transfers += 1;
        // The line as the last bit is clocked
        let stale = self.line_low;
        self.select_low = false;
        self.host_low = false;
        let rx = slave.unwrap_or([0u8; FRAME_LEN]);
        if slave.is_some() {
            self.armed = None;
            self.clocked = false;
            self.came = Some(*tx);
        } else {
            self.unarmed += 1;
            if !matches!(
                link::decode(tx),
                Ok((
                    _,
                    Message::Idle | Message::Heartbeat { .. } | Message::Hello { .. }
                ))
            ) {
                self.frames_lost += 1;
            }
        }
        let ev = self.hands.on_frame(now, &rx);
        self.tt.on_event(&mut self.hands, &ev, now);
        self.tt.poll(&mut self.hands, now);
        while let Some(r) = self.tt.take_report() {
            self.reports.push_back(r);
        }
        self.released = !stale;
        self.clocked_ms = now;
        self.f723 = F723::After {
            until: self.us + F723_AFTER_US,
        };
    }

    fn step(&mut self) {
        self.us += STEP_US;
        self.brain_step();
        self.f723_step();
    }

    fn run_for(&mut self, us: u64) {
        let end = self.us + us;
        while self.us < end {
            self.step();
        }
    }

    fn run_until(&mut self, mut done: impl FnMut(&mut Self) -> bool, max_us: u64) -> bool {
        let end = self.us + max_us;
        while self.us < end {
            if done(self) {
                return true;
            }
            self.step();
        }
        done(self)
    }

    /// A status page asked by the host and relayed to the brain: how long until its answer is in the outbox, us.
    fn relay(&mut self, id: u8) -> u64 {
        let began = self.us;
        let request = Detail::request(id, detail::turn::PAGE);
        assert_eq!(self.host_request(&request), None, "relayed, answered later");
        let ok = self.run_until(
            |m| {
                m.reports
                    .iter()
                    .any(|r| r[0] == cmd::DICT_STATUS && r[3] == id)
            },
            1_000_000,
        );
        assert!(ok, "request {id} was answered");
        let at = self
            .reports
            .iter()
            .position(|r| r[0] == cmd::DICT_STATUS && r[3] == id)
            .unwrap();
        let answer = self.reports.remove(at).unwrap();
        assert_eq!(answer[1], tagteam::status::OK, "request {id}");
        self.us - began
    }

    /// A race question from the brain, answered by keymux `keymux_us` after the F723 has it (USB there and back and the
    /// plugin's reading): from the question queued to the answer in the brain, us.
    fn race(&mut self, id: u16, keymux_us: u64) -> u64 {
        let began = self.us;
        self.session.link.send(Out::SolverOffload {
            stroke_seq: id,
            lane: false,
            outline: "KAT".into(),
            context: "the ".into(),
        });
        let mut answer_at = None;
        let ok = self.run_until(
            |m| {
                while let Some(r) = m.reports.pop_front() {
                    if r[0] == cmd::SOLVER_OFFLOAD {
                        let Ok(Offload::Question { id: asked, .. }) = Offload::decode(&r) else {
                            panic!("a question");
                        };
                        assert_eq!(asked, id);
                        answer_at = Some(m.us + keymux_us);
                    }
                }
                if answer_at.is_some_and(|at| m.us >= at) {
                    answer_at = None;
                    let answer = Offload::Verified {
                        id,
                        blob_id: BLOB,
                        reading: Some(b"cat"),
                    }
                    .encode()
                    .unwrap();
                    assert_eq!(m.host_request(&answer), None);
                }
                m.race_in.iter().any(|&(got, _)| got == id)
            },
            1_000_000,
        );
        assert!(ok, "question {id} was answered");
        self.us - began
    }
}

fn percentile(sorted: &[u64], p: usize) -> u64 {
    sorted[(sorted.len() * p / 100).min(sorted.len() - 1)]
}

/// Requests one after another, the next 0 to 2 ms after the answer of the one before (so some come in the 0.3 ms
/// after a transfer in which the slave is not armed yet): their round trips sorted, us.
fn relays(m: &mut Model, n: usize) -> Vec<u64> {
    let mut took = Vec::new();
    for i in 0..n {
        took.push(m.relay((i % 200) as u8 + 1));
        let gap = m.rand(0, 2_000);
        m.run_for(gap);
    }
    took.sort_unstable();
    took
}

#[test]
fn a_relayed_request_is_never_clocked_into_a_slave_that_is_not_armed() {
    let mut m = Model::new(Cfg::NEW);
    let took = relays(&mut m, 3_000);
    let (p50, p99, max) = (
        percentile(&took, 50),
        percentile(&took, 99),
        took[took.len() - 1],
    );
    println!(
        "relayed requests, both chips new: p50 {p50} us, p99 {p99} us, max {max} us; {} transfers, {} into an unarmed \
         slave; turns {:?}",
        m.transfers, m.unarmed, m.hands.turns
    );
    assert_eq!(m.unarmed, 0, "no transfer while the slave was not armed");
    assert_eq!(m.frames_lost, 0);
    assert_eq!((m.hands.turns.lost, m.hands.turns.resent_slow), (0, 0));
    assert_eq!(m.hands.turns.ungranted, 0);
    assert_eq!((m.hands.errors, m.session.link.errors), (0, 0));
    assert!(p99 < 5_000 && max < 5_000, "p99 {p99} us, max {max} us");
    assert!(m.line.grants > 2_000, "{} grants", m.line.grants);
    assert_eq!(m.hands.turns.ack_slow, 0, "{:?}", m.hands.turns);
}

#[test]
fn a_race_question_is_round_the_link_in_under_five_milliseconds() {
    // keymux answers 0.2 ms after the question; USB to it and back is modelled as 0.25 ms each way. And a slow
    // keymux (3 ms): its answer comes while the brain's line is idle
    for keymux_us in [700, 3_000] {
        let mut m = Model::new(Cfg::NEW);
        let mut took = Vec::new();
        for id in 1..=2_000u16 {
            took.push(m.race(id, keymux_us));
            let gap = m.rand(0, 3_000);
            m.run_for(gap);
        }
        took.sort_unstable();
        let (p50, p99, max) = (
            percentile(&took, 50),
            percentile(&took, 99),
            took[took.len() - 1],
        );
        println!(
            "race questions, keymux {keymux_us} us: p50 {p50} us, p99 {p99} us, max {max} us; {} into an unarmed slave; \
             turns {:?}",
            m.unarmed, m.hands.turns
        );
        assert_eq!((m.unarmed, m.frames_lost), (0, 0));
        assert_eq!((m.hands.turns.lost, m.hands.turns.resent_slow), (0, 0));
        assert_eq!((m.hands.errors, m.session.link.errors), (0, 0));
        assert!(max < keymux_us + 2_500, "max {max} us");
        assert!(p99 < 5_000, "p99 {p99} us");
    }
}

#[test]
fn a_brain_reading_in_slices_loses_no_frame_and_answers_at_the_slices_end() {
    // The brain reads a slow stroke in 4 ms slices (the race's) the whole time: a request waits for the slice under
    // way and the one frame each way after it, never for a resend
    let mut m = Model::new(Cfg::NEW);
    m.slicing = true;
    let took = relays(&mut m, 1_000);
    let (p50, max) = (percentile(&took, 50), took[took.len() - 1]);
    println!(
        "relayed requests, the brain in 4 ms slices: p50 {p50} us, max {max} us; put off {}; turns {:?}",
        m.line.put_off, m.hands.turns
    );
    assert_eq!((m.unarmed, m.frames_lost), (0, 0));
    assert_eq!((m.hands.turns.lost, m.hands.turns.resent_slow), (0, 0));
    assert_eq!(m.hands.turns.ungranted, 0);
    // The request and its answer are a frame each: at most three slices and the looks between
    assert!(max < 3 * m.cfg.slice_us + 3_000, "max {max} us");
    assert!(m.line.put_off > 0, "a slice waited for a frame asked for");
    // The slices still get most of the time (the line does not starve them)
    assert!(m.hands.alive(m.ms()));
}

#[test]
fn a_brain_from_before_loses_frames_that_go_again_within_milliseconds() {
    // This F723 with a brain whose line does not grant: the F723 clocks when it has something, as before, and a
    // frame that got nothing back goes again after 1 ms (then 2, 4, ...), not after 30 or 100 ms
    let mut m = Model::new(Cfg {
        brain_grants: false,
        ..Cfg::NEW
    });
    let took = relays(&mut m, 3_000);
    let (p50, p99, max) = (
        percentile(&took, 50),
        percentile(&took, 99),
        took[took.len() - 1],
    );
    println!(
        "relayed requests, a brain without the ready line: p50 {p50} us, p99 {p99} us, max {max} us; {} of {} transfers \
         into an unarmed slave, {} frames lost; turns {:?}",
        m.unarmed, m.transfers, m.frames_lost, m.hands.turns
    );
    // The model has the board's fault: frames are lost to the slave not being armed
    assert!(m.frames_lost > 100, "{} frames lost", m.frames_lost);
    assert_eq!(u64::from(m.hands.turns.lost), m.frames_lost);
    assert_eq!(m.hands.turns.requests, 0, "no grant asked of this brain");
    // And each is sent again at once
    assert_eq!(m.hands.turns.resent_slow, 0);
    assert!(max < 10_000, "max {max} us");
    assert!(p99 < 6_000, "p99 {p99} us");
    assert!(m.hands.alive(m.ms()));
}

#[test]
fn an_f723_from_before_is_served_by_this_brain() {
    // The F723's task from before never asks: this brain's line works for it as it did
    let mut m = Model::new(Cfg {
        f723_asks: false,
        ..Cfg::NEW
    });
    let took = relays(&mut m, 1_000);
    let max = took[took.len() - 1];
    println!(
        "relayed requests, an F723 that does not ask: p50 {} us, max {max} us; {} frames lost",
        percentile(&took, 50),
        m.frames_lost
    );
    assert_eq!(m.line.grants, 0);
    assert!(max < 10_000, "max {max} us");
    assert!(m.hands.alive(m.ms()));
    let mut took = Vec::new();
    for id in 1..=200u16 {
        took.push(m.race(id, 700));
    }
    assert!(took.iter().all(|&t| t < 10_000), "{:?}", took.iter().max());
}

#[test]
fn a_brain_that_never_grants_is_clocked_anyway_and_found_lost() {
    let mut m = Model::new(Cfg::NEW);
    // The brain stops (a panic, a reset held): its line stays high for good
    m.frozen = true;
    m.armed = None;
    m.clocked = false;
    m.line_low = false;
    let before = m.transfers;
    m.run_for(2_000_000);
    // The F723 waited for the grant, clocked without it, lost the brain and says hello again
    assert!(m.hands.turns.ungranted > 0, "{:?}", m.hands.turns);
    assert!(!m.hands.alive(m.ms()));
    assert!(!m.hands.handshake(), "a lost brain is clocked as before");
    assert!(
        m.transfers - before >= 5,
        "{} transfers",
        m.transfers - before
    );
    // It comes back: the session starts again, with the grant
    m.frozen = false;
    assert!(m.run_until(|m| m.hands.alive(m.ms()), 2_000_000));
    assert!(m.hands.handshake());
    let took = m.relay(9);
    assert!(took < 5_000, "{took} us");
}

#[test]
fn the_turn_page_carries_both_chips_counts() {
    use detail::turn as at;
    let mut m = Model::new(Cfg::NEW);
    for i in 0..20 {
        let _ = m.relay(i + 1);
    }
    // The brain's half as its glue puts it together once a second
    m.brain.turn_page = m.line.page(m.session.holds(), 0).values;
    let began = m.us;
    let request = Detail::request(77, at::PAGE);
    assert_eq!(m.host_request(&request), None);
    assert!(m.run_until(|m| m.reports.iter().any(|r| r[3] == 77), 100_000));
    assert!(m.us - began < 5_000);
    let answer = m.reports.iter().find(|r| r[3] == 77).copied().unwrap();
    let page = Detail::read(&answer).expect("a page");
    assert_eq!(page.page, at::PAGE);
    assert_eq!(page.get(at::READY_LINE), 1);
    assert!(page.get(at::GRANTS) >= 20, "{}", page.get(at::GRANTS));
    assert_eq!(page.get(at::F_HANDSHAKE), 1);
    assert!(page.get(at::F_REQUESTS) >= 20);
    assert_eq!(
        [
            page.get(at::F_UNGRANTED),
            page.get(at::F_LOST),
            page.get(at::F_RESENT_SLOW),
            page.get(at::F_ACK_SLOW),
            page.get(at::F_RELAY_SLOW)
        ],
        [0; 5]
    );
    assert_eq!(page.get(at::F_RELAYS), 21, "this request counted too");
    let mut text = String::new();
    detail::write_turn(&page, &mut text).unwrap();
    assert!(text.contains("it waits for the brain's grant"), "{text}");
}
