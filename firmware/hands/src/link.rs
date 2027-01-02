//! The F723's side of the SPI link to the brain, without the hardware: what to send next, what a received frame
//! means, whether the brain is alive.
//!
//! - Until the brain answers a [`Message::Hello`] the F723 sends nothing else; a [`Message::HelloReply`] makes the
//!   brain *up*. Any valid frame from it keeps it up; nothing valid for [`LOST_MS`] makes it *lost*, and the next
//!   frame sent is a Hello again.
//! - Strokes, what was typed by hand and first-up questions share one queue, so the brain reads them in the order
//!   they happened.
//! - Strokes queue ([`STROKES`] at most) and go one at a time: the next only once the brain's `ack` covers the last
//!   (it acks a stroke when it has read it, before its answer), else it is sent again after [`RESEND_MS`], up to
//!   [`TRIES`] times, then the brain counts as lost.
//! - Extras ([`Extra`]: options, host caps, update steps, offload answers) go the same way, before strokes: one
//!   frame that needs an ack in flight at a time, whichever it carries.
//! - With nothing to send, a heartbeat every [`HEARTBEAT_MS`]; [`HandsLink::wants_transfer`] says when a transfer
//!   is due (the brain's IRQ line asks for one too).
//! - `ack` (both ways) is the `seq` of the last frame *that needs one* received intact: everything but `Idle` and
//!   `Heartbeat`. Each side sends such frames one at a time and sends the same frame (same `seq`) again until the
//!   other's `ack` is exactly its `seq`, and drops a frame whose `seq` it already acknowledged, so a stroke or a
//!   piece of text is never lost to a bad CRC and never taken twice. Only those frames use up sequence numbers
//!   (`Idle` and `Heartbeat` carry the last one used and are never looked at): the numbers advance one by one, so
//!   an old ack can never equal a new frame's `seq` and a new frame never carries the last one's number, however
//!   long the link sat idle.
//!
//! - While an update runs the caller sets the link *patient* ([`HandsLink::set_patient`]): the brain erases and
//!   writes flash for up to a few hundred milliseconds at a time without answering, which is not a lost brain. The
//!   same timeouts hold while the brain's last frame said it is busy (`flags::BUSY`: its solver reads a slow stroke
//!   again, up to 1.5 s, after acknowledging it).
//!
//! Times are the caller's milliseconds (wrapping `u32`).

use steno_protocol::link::{self, FRAME_LEN, Header, Message, Seq};

/// Heartbeat period while nothing else flows.
pub const HEARTBEAT_MS: u32 = 100;
/// Nothing valid from the brain for this long: it is lost (5 heartbeats).
pub const LOST_MS: u32 = 500;
/// This side clocked no frame for this long (it sends one at least every [`HEARTBEAT_MS`]): it was stalled, and the
/// time does not count as the brain's silence.
pub const STALL_MS: u32 = 250;
/// A stroke not acknowledged after this long is sent again.
pub const RESEND_MS: u32 = 30;
/// Sends of one stroke before the brain counts as lost.
pub const TRIES: u8 = 4;
/// Strokes (and keys typed by hand) queued while one is in flight.
pub const STROKES: usize = 32;
/// Hello again after this long without a reply.
pub const HELLO_MS: u32 = 200;
/// A stroke struck while the brain is lost is kept this long for it to come back ([`HandsLink::take_stale`]): a
/// restart takes a second or two, a link that lost a few frames in a row less.
pub const HOLD_FOR_BRAIN_MS: u32 = 3_000;
/// A stroke that went out unacknowledged before the brain was lost waits this long before it goes to keymux.
///
/// See [`HandsLink::take_unsent`]: longer than the brain's longest stall (a slow solver reading has 1.5 s), so
/// a brain that comes back from one answers it once, and one that restarted (and lost it) has it typed by keymux.
pub const MAYBE_READ_MS: u32 = 2_000;
/// While an update runs ([`HandsLink::set_patient`]) the brain may be busy erasing a flash sector (up to 400 ms) or
/// writing, and answers nothing meanwhile: a frame is sent again after this long ...
pub const PATIENT_RESEND_MS: u32 = 100;
/// ... up to this many sends (2 s) ...
pub const PATIENT_TRIES: u8 = 20;
/// ... and the brain is lost after this long without a valid frame.
pub const PATIENT_LOST_MS: u32 = 3_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    Stroke {
        bits: u32,
        repeat: u8,
        time_ms: u32,
        /// It went out at least once and was never acknowledged: the brain may have read it (its ack lost, or the
        /// brain stalled before it could answer). Only the brain may have it again (it drops a stroke it already read,
        /// `Session::on_frame`); handed to keymux it could be typed twice ([`HandsLink::take_unsent`]).
        sent: bool,
        /// Esc was pressed since ([`HandsLink::escape`])
        before_esc: bool,
    },
    /// Typed by hand (`link::keys`), as UTF-8
    Key {
        len: u8,
        text: [u8; 4],
    },
    KeyUp {
        stroke: u32,
        released: u32,
    },
}

impl Item {
    const fn is_stroke(&self) -> bool {
        matches!(self, Self::Stroke { .. })
    }
}

/// What a frame in flight carries. (One of it, in the link's static state: the size of an extra is fine.)
#[derive(Clone, Copy, Debug)]
#[allow(clippy::large_enum_variant)]
enum Carried {
    Item(Item),
    Extra(Extra),
}

#[derive(Clone, Copy, Debug)]
struct InFlight {
    what: Carried,
    seq: u16,
    /// When it last went out: a send the brain answered after, without taking it, is a try used
    sent_ms: u32,
    tries: u8,
    /// When it first went out (for the time to its ack)
    first_ms: u32,
    /// Sends in a row that got nothing back (no frame, a broken one): the brain's slave was not armed, the frame
    /// is lost and goes again at once ([`link::LOST_RESEND_MS`], doubling). 0: the last send was answered
    lost: u8,
}

/// The link's turns as the F723 sees them, for the status (`steno_protocol::dict::detail::turn`). Saturating.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Turns {
    /// Frames of its own the F723 asked the brain's line for, the wait for the grant (sum and longest,
    /// microseconds), and those clocked without one
    pub requests: u32,
    pub grant_us: u64,
    pub grant_max_us: u32,
    pub ungranted: u32,
    /// Frames clocked into a slave that was not armed and sent again at once; frames sent again after the resend
    /// time
    pub lost: u32,
    pub resent_slow: u32,
    /// Frames acknowledged, those that took `detail::turn::SLOW_MS` or more, the longest (ms)
    pub acked: u32,
    pub ack_slow: u32,
    pub ack_max_ms: u32,
}

impl Turns {
    pub const fn new() -> Self {
        Self {
            requests: 0,
            grant_us: 0,
            grant_max_us: 0,
            ungranted: 0,
            lost: 0,
            resent_slow: 0,
            acked: 0,
            ack_slow: 0,
            ack_max_ms: 0,
        }
    }

    /// The F723's half of the turn page.
    pub fn write(&self, handshake: bool, d: &mut steno_protocol::dict::Detail) {
        use steno_protocol::dict::detail::turn as at;
        d.set(at::F_HANDSHAKE, u64::from(handshake));
        d.set(at::F_REQUESTS, u64::from(self.requests));
        d.set(
            at::F_GRANT_US,
            self.grant_us / u64::from(self.requests.max(1)),
        );
        d.set(at::F_GRANT_MAX_US, u64::from(self.grant_max_us));
        d.set(at::F_UNGRANTED, u64::from(self.ungranted));
        d.set(at::F_LOST, u64::from(self.lost));
        d.set(at::F_RESENT_SLOW, u64::from(self.resent_slow));
        d.set(at::F_ACKED, u64::from(self.acked));
        d.set(at::F_ACK_SLOW, u64::from(self.ack_slow));
        d.set(at::F_ACK_MAX_MS, u64::from(self.ack_max_ms));
    }
}

/// What a received frame meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event<'a> {
    /// Nothing for the caller (idle, heartbeat, an ack, a bad frame).
    None,
    /// The brain came up: its capabilities, running slot, solver blob id, dictionary version, firmware version.
    Up {
        caps: u32,
        slot: u8,
        blob_id: u64,
        dict_version: u32,
        fw: &'a str,
    },
    /// The answer to a first-up question ([`HandsLink::key_up`]).
    SendEarly {
        stroke: u32,
        send: bool,
        rule: link::FirstUp,
    },
    /// Delete `backspaces` characters, then type `text`; `more` when another piece of the same answer follows.
    Output {
        backspaces: u16,
        text: &'a str,
        more: bool,
    },
    /// A key combination to press or an engine command; `more` when another frame of the same stroke's answer follows.
    Command {
        kind: link::CommandKind,
        text: &'a str,
        more: bool,
    },
    /// The brain's state.
    Status {
        state: link::BrainState,
        slot: u8,
        detail: u16,
    },
    /// Pass this solver miss to keymux when it is there (answer with [`Extra::OffloadAnswer`] either way).
    Offload {
        stroke_seq: u16,
        lane: bool,
        outline: &'a str,
        context: &'a str,
    },
    /// Answer to an update step.
    Ack { of_seq: u16, code: u8 },
    /// The brain's answer to a dictionary overlay request: the report for the host.
    DictReply {
        report: &'a [u8; steno_protocol::tagteam::REPORT_LEN],
    },
}

/// Extras queued at most (update steps, offload answers, options, host caps).
pub const EXTRAS: usize = 4;

/// The link's state.
pub struct HandsLink {
    seq: Seq,
    /// The last `seq` that needed an ack received intact from the brain (sent back as `ack`), if any yet
    heard_seq: Option<u16>,
    up: bool,
    last_heard_ms: Option<u32>,
    last_sent_ms: u32,
    hello_sent_ms: Option<u32>,
    queue: [Item; STROKES],
    queue_head: usize,
    queue_len: usize,
    /// The one frame that needs an ack and has not had it: a stroke or an extra. One at a time, so the brain's
    /// "already heard" check (the last `seq`) is enough to drop a resent frame.
    in_flight: Option<InFlight>,
    /// Frames lost or bad, for the status
    pub errors: u32,
    /// Transfers with no frame in them (first byte not the magic), saturating, and how the last one began: the
    /// first thing to look at when the brain never answers (`errors` stays 0 then)
    pub no_frames: u16,
    pub no_frame_head: [u8; 4],
    fw: &'static [u8],
    caps: u32,
    /// The less frequent messages the caller asked to send (options, reset, update steps), before strokes
    extras: [Option<Extra>; EXTRAS],
    extras_head: usize,
    extras_len: usize,
    /// An update runs: longer timeouts
    patient: bool,
    /// The brain's last frame said it is busy reading a slow stroke (`flags::BUSY`): longer timeouts too
    brain_busy: bool,
    /// The brain's last frame said its own window takes typed text (`flags::TEXT_ENTRY`)
    brain_text: bool,
    /// It said that window is up at all (`flags::WINDOW`)
    brain_window: bool,
    /// Characters typed by hand into that window since it began to ([`Self::window_typed`])
    window_typed: u16,
    /// The brain's uptime in its last heartbeat: a smaller one means it restarted
    last_uptime: Option<u32>,
    /// Strokes go to keymux instead of the brain (stroke handoff during a dictionary push, `tagteam`)
    divert: bool,
    /// Strokes handed off and not yet taken: bits, repeat, time
    handed: [(u32, u8, u32); HANDOFF],
    handed_len: usize,
    /// The strokes last sent, by frame `seq`: which stroke an answer is for
    sent: [(u16, u32); SENT],
    /// Which of `sent` were struck before the last Esc, a bit each
    sent_before_esc: u8,
    sent_at: usize,
    /// The stroke the last [`Event::Output`] or command was for (0: not known)
    answered: u32,
    /// ... and whether Esc was pressed since that stroke
    answered_before_esc: bool,
    /// An Esc the brain was told of, for keymux ([`HandsLink::take_escape`])
    escaped: bool,
    /// The brain has been up before: a Hello now says so (`link::hello::RESUME`)
    resumed: bool,
    /// When the brain was last lost, until it is up again ([`HandsLink::takes_strokes`])
    lost_at: Option<u32>,
    /// Strokes stay queued, not sent ([`HandsLink::set_hold_strokes`]): the typer has a backlog
    hold: bool,
    /// The first-up question to ask ([`HandsLink::key_up`]): it goes before everything that waits
    question: Option<(u32, u32)>,
    /// The brain has a dictionary to answer it from (`link::caps::ENGINE` in its hello reply)
    engine: bool,
    /// The frame number the update step last queued went out with ([`HandsLink::step_seq`]), once it has
    step_seq: Option<u16>,
    /// The brain's line grants (`link::caps::READY_LINE` in its hello reply)
    ready_line: bool,
    /// The frame clocked last carried the one in flight (not a heartbeat beside it)
    carried: bool,
    /// The link's turns, for the status
    pub turns: Turns,
}

/// Sent strokes remembered for [`HandsLink::answered_stroke`] (the brain holds a few behind one keymux reads).
const SENT: usize = 8;

/// Handed-off strokes held until the tag-team handler takes them.
pub const HANDOFF: usize = 8;

/// One of the less frequent messages, owned (an update chunk's data is copied in).
#[derive(Clone, Copy, Debug)]
pub enum Extra {
    ResetContext,
    Options {
        spaces_after: bool,
        start_attached: bool,
        start_capitalized: bool,
    },
    /// What keymux agreed to (`tagteam::caps`).
    Host {
        caps: u32,
    },
    PartBegin {
        part: link::Part,
        size: u32,
        crc: u32,
        version: u32,
    },
    PartChunk {
        part: link::Part,
        offset: u32,
        len: u8,
        data: [u8; link::MAX_CHUNK],
    },
    PartCommit {
        part: link::Part,
    },
    PartAbort {
        part: link::Part,
    },
    /// keymux's answer to an offload question (empty: none, or keymux is not there).
    OffloadAnswer {
        for_seq: u16,
        len: u8,
        text: [u8; steno_protocol::tagteam::OFFLOAD_TEXT],
    },
    /// keymux's verified answer to a race question (`blob_id` 0: declined, no answer is coming).
    RaceAnswer {
        id: u16,
        blob_id: u64,
        /// The solver had a reading
        has: bool,
        len: u8,
        text: [u8; steno_protocol::tagteam::OFFLOAD_VERIFIED_TEXT],
    },
    /// A dictionary overlay request from the host, as it came (`steno_protocol::dict`).
    DictRequest {
        report: [u8; steno_protocol::tagteam::REPORT_LEN],
    },
}

impl Extra {
    /// An update step the brain answers with an ack of its own (`Message::Ack`): begin, chunk, commit.
    pub const fn is_step(&self) -> bool {
        matches!(
            self,
            Self::PartBegin { .. } | Self::PartChunk { .. } | Self::PartCommit { .. }
        )
    }

    /// An offload answer, `text` cut to what a report carries (on a character boundary).
    pub fn offload_answer(for_seq: u16, text: &str) -> Self {
        let mut t = [0u8; steno_protocol::tagteam::OFFLOAD_TEXT];
        let mut n = text.len().min(t.len());
        while !text.is_char_boundary(n) {
            n -= 1;
        }
        t[..n].copy_from_slice(&text.as_bytes()[..n]);
        Self::OffloadAnswer {
            for_seq,
            len: n as u8,
            text: t,
        }
    }

    /// A race answer as keymux sent it (a reading too long for a report is never sent: `None` then).
    pub fn race_answer(id: u16, blob_id: u64, reading: Option<&[u8]>) -> Option<Self> {
        let mut t = [0u8; steno_protocol::tagteam::OFFLOAD_VERIFIED_TEXT];
        let r = reading.unwrap_or(&[]);
        t.get_mut(..r.len())?.copy_from_slice(r);
        Some(Self::RaceAnswer {
            id,
            blob_id,
            has: reading.is_some(),
            len: r.len() as u8,
            text: t,
        })
    }

    /// The F723 declines race question `id` for keymux (not there, no room): the brain stops waiting for it.
    pub const fn race_declined(id: u16) -> Self {
        Self::RaceAnswer {
            id,
            blob_id: 0,
            has: false,
            len: 0,
            text: [0; steno_protocol::tagteam::OFFLOAD_VERIFIED_TEXT],
        }
    }
}

impl HandsLink {
    /// `fw`: the F723's firmware version, `caps`: what it asks of the brain.
    pub const fn new(fw: &'static [u8], caps: u32) -> Self {
        Self {
            seq: Seq::new(),
            heard_seq: None,
            up: false,
            last_heard_ms: None,
            last_sent_ms: 0,
            hello_sent_ms: None,
            queue: [Item::KeyUp {
                stroke: 0,
                released: 0,
            }; STROKES],
            queue_head: 0,
            queue_len: 0,
            in_flight: None,
            errors: 0,
            no_frames: 0,
            no_frame_head: [0; 4],
            fw,
            caps,
            extras: [None; EXTRAS],
            extras_head: 0,
            extras_len: 0,
            patient: false,
            brain_busy: false,
            brain_text: false,
            brain_window: false,
            window_typed: 0,
            last_uptime: None,
            divert: false,
            handed: [(0, 0, 0); HANDOFF],
            handed_len: 0,
            sent: [(0, 0); SENT],
            sent_before_esc: 0,
            sent_at: 0,
            answered: 0,
            answered_before_esc: false,
            escaped: false,
            resumed: false,
            lost_at: None,
            hold: false,
            question: None,
            engine: false,
            step_seq: None,
            ready_line: false,
            carried: false,
            turns: Turns::new(),
        }
    }

    /// Whether the F723 clocks a frame of its own only on the brain's grant: the brain is up and its line grants
    /// (`link::caps::READY_LINE`). The glue then pulls its own line, waits for the brain's (at most
    /// [`link::GRANT_MS`]) and reports the wait ([`Self::granted`]); a transfer the brain's line asked for needs
    /// none (the line is low only while the slave is armed).
    pub const fn handshake(&self) -> bool {
        self.up && self.ready_line
    }

    /// The glue asked the brain's line for a transfer and waited `us`; `ok`: the line granted it (else the wait ran
    /// out and the frame is clocked anyway).
    pub fn granted(&mut self, ok: bool, us: u32) {
        self.turns.requests = self.turns.requests.saturating_add(1);
        self.turns.grant_us += u64::from(us);
        self.turns.grant_max_us = self.turns.grant_max_us.max(us);
        if !ok {
            self.turns.ungranted = self.turns.ungranted.saturating_add(1);
        }
    }

    /// When the frame in flight goes again: at once after a send that got nothing back (the slave was not armed),
    /// twice as long each time, never later than the ordinary resend.
    fn resend_after(&self, f: &InFlight) -> u32 {
        if f.lost == 0 {
            return self.resend_ms();
        }
        link::LOST_RESEND_MS
            .checked_shl(u32::from(f.lost - 1))
            .unwrap_or(u32::MAX)
            .min(self.resend_ms())
    }

    /// Keep strokes queued instead of sending them (or stop): the typer has more to type than one more answer may
    /// add without filling its queue (`Typer::backlogged`). They go, in order, once it has typed some; a stroke is
    /// never dropped for it (only one that does not fit the queue at all, as ever). What is queued behind a held
    /// stroke waits with it.
    pub const fn set_hold_strokes(&mut self, on: bool) {
        self.hold = on;
    }

    /// The next item to send is a stroke that is held.
    const fn front_held(&self) -> bool {
        self.hold && self.queue_len > 0 && self.queue[self.queue_head].is_stroke()
    }

    /// The stroke bits the brain's last output or command answered (0: not known).
    pub const fn answered_stroke(&self) -> u32 {
        self.answered
    }

    /// Whether Esc was pressed after the stroke the brain's last output or command answered.
    pub const fn answered_before_esc(&self) -> bool {
        self.answered_before_esc
    }

    /// The Esc key in steno (or in a window's typed text): it types nothing. The brain's escape, which keymux hears
    /// of ([`Self::take_escape`]); or, while keymux has the strokes (its window is open, or the brain cannot
    /// translate), keymux's own: no stroke has no keys, so one without is it. What the brain still answers to
    /// strokes from before is marked ([`Self::answered_before_esc`]).
    #[cold]
    #[inline(never)]
    pub fn escape(&mut self, time_ms: u32) {
        self.sent_before_esc = u8::MAX;
        for item in &mut self.queue {
            if let Item::Stroke { before_esc, .. } = item {
                *before_esc = true;
            }
        }
        if let Some(InFlight {
            what: Carried::Item(Item::Stroke { before_esc, .. }),
            ..
        }) = self.in_flight.as_mut()
        {
            *before_esc = true;
        }
        if self.divert {
            let _ = self.stroke(0, link::repeat::NO, time_ms);
        } else {
            self.escaped = true;
            let _ = self.key(link::keys::ESCAPE);
        }
    }

    /// Whether an Esc went to the brain since the last call.
    pub const fn take_escape(&mut self) -> bool {
        core::mem::replace(&mut self.escaped, false)
    }

    /// Hand strokes to keymux instead of the brain (or stop): the brain's dictionary is being rewritten.
    pub const fn set_divert(&mut self, on: bool) {
        self.divert = on;
    }

    pub const fn diverting(&self) -> bool {
        self.divert
    }

    /// The oldest stroke handed off and not taken yet: bits, repeat, time.
    pub const fn take_handed(&mut self) -> Option<(u32, u8, u32)> {
        if self.handed_len == 0 {
            return None;
        }
        let first = self.handed[0];
        let mut i = 1;
        while i < self.handed_len {
            self.handed[i - 1] = self.handed[i];
            i += 1;
        }
        self.handed_len -= 1;
        Some(first)
    }

    /// Longer timeouts while the brain is writing flash (an update runs): see [`PATIENT_RESEND_MS`].
    pub const fn set_patient(&mut self, on: bool) {
        self.patient = on;
    }

    /// The patient timeouts apply: an update runs, or the brain said it is busy with a slow stroke (`flags::BUSY`; its
    /// solver's second reading takes up to 1.5 s, `steno_brain_core::steno::SOLVER_SLOW_BUDGET_US`).
    const fn patient_now(&self) -> bool {
        self.patient || self.brain_busy
    }

    /// Whether the brain's last frame said it is busy.
    pub const fn brain_busy(&self) -> bool {
        self.brain_busy
    }

    /// The brain is up and its last frame said its own add or lookup window takes typed text
    /// (`flags::TEXT_ENTRY`): the steno keys are plain keys meanwhile.
    pub fn brain_text_entry(&self, now_ms: u32) -> bool {
        self.brain_text && self.alive(now_ms)
    }

    /// The same for that window at any stage (`flags::WINDOW`).
    pub fn brain_window(&self, now_ms: u32) -> bool {
        self.brain_window && self.alive(now_ms)
    }

    const fn resend_ms(&self) -> u32 {
        if self.patient_now() {
            PATIENT_RESEND_MS
        } else {
            RESEND_MS
        }
    }

    const fn tries(&self) -> u8 {
        if self.patient_now() {
            PATIENT_TRIES
        } else {
            TRIES
        }
    }

    const fn lost_ms(&self) -> u32 {
        if self.patient_now() {
            PATIENT_LOST_MS
        } else {
            LOST_MS
        }
    }

    /// Whether the brain is up: it answered a Hello and has been heard within [`LOST_MS`] of being clocked. While this
    /// side has clocked nothing for [`STALL_MS`] or more (stalled itself), its silence counts only up to the last frame
    /// this side sent.
    pub fn alive(&self, now_ms: u32) -> bool {
        self.up && self.silence(now_ms).is_some_and(|s| s < self.lost_ms())
    }

    /// Whether strokes have the brain to go to: it is up, or it was lost less than [`HOLD_FOR_BRAIN_MS`] ago and is
    /// expected back (a restart, frames lost in a row), so they wait for it in the queue instead of the steno keys
    /// turning into plain keys for that while (`crate::mode`).
    pub fn takes_strokes(&self, now_ms: u32) -> bool {
        self.alive(now_ms)
            || self
                .lost_at
                .is_some_and(|at| now_ms.wrapping_sub(at) < HOLD_FOR_BRAIN_MS)
    }

    /// How long the brain has not been heard, as far as this side gave it the chance to be.
    fn silence(&self, now_ms: u32) -> Option<u32> {
        let heard = self.last_heard_ms?;
        let until = if now_ms.wrapping_sub(self.last_sent_ms) >= STALL_MS {
            self.last_sent_ms
        } else {
            now_ms
        };
        // Heard after the last frame sent (its answer): no silence at all
        let s = until.wrapping_sub(heard);
        Some(if s > u32::MAX / 2 { 0 } else { s })
    }

    const fn push(&mut self, item: Item) -> bool {
        if self.queue_len == STROKES {
            return false;
        }
        self.queue[(self.queue_head + self.queue_len) % STROKES] = item;
        self.queue_len += 1;
        true
    }

    const fn pop(&mut self) -> Option<Item> {
        if self.queue_len == 0 {
            return None;
        }
        let item = self.queue[self.queue_head];
        self.queue_head = (self.queue_head + 1) % STROKES;
        self.queue_len -= 1;
        Some(item)
    }

    /// Queue a finished stroke (`repeat`: `link::repeat`). False when the queue is full (the stroke is dropped).
    pub const fn stroke(&mut self, bits: u32, repeat: u8, time_ms: u32) -> bool {
        // A question not sent yet is moot once its chord is a stroke
        self.drop_question();
        if self.divert {
            if self.handed_len == HANDOFF {
                return false;
            }
            self.handed[self.handed_len] = (bits, repeat, time_ms);
            self.handed_len += 1;
            return true;
        }
        self.push(Item::Stroke {
            bits,
            repeat,
            time_ms,
            sent: false,
            before_esc: false,
        })
    }

    /// Queue something typed by hand (`link::keys`). A brain that is not up has nothing to keep it in step with.
    #[allow(clippy::missing_const_for_fn)] // `encode_utf8` is not const at the MSRV
    pub fn key(&mut self, c: char) -> bool {
        if !self.up {
            return false;
        }
        if self.brain_text {
            self.window_typed = match c {
                link::keys::BACKSPACE => self.window_typed.saturating_sub(1),
                c if c.is_control() => self.window_typed,
                _ => self.window_typed.saturating_add(1),
            };
        }
        let mut text = [0u8; 4];
        let len = c.encode_utf8(&mut text).len() as u8;
        self.push(Item::Key { len, text })
    }

    /// Characters typed by hand into the brain's own window and not taken back: what Backspace may still take. Counted
    /// here, not by the brain, whose answer is some milliseconds late.
    pub const fn window_typed(&self) -> u16 {
        self.window_typed
    }

    /// Ask whether the chord held is sent now (`{:firstup}`): `released` are the keys that just came up. False
    /// with no brain to ask, or one without a dictionary (it has no entry to go by). The question goes with the next frame, before the strokes and whatever else waits (the
    /// keys after it wait for the answer, and the answer does not depend on what the brain has read so far: it is
    /// the entry of this stroke alone). One at a time: a newer one takes the place of one not sent yet.
    pub const fn key_up(&mut self, stroke: u32, released: u32) -> bool {
        let ask = self.up && self.engine;
        if ask {
            self.question = Some((stroke, released));
        }
        ask
    }

    /// The question waiting to be sent, if one is.
    pub const fn asking(&self) -> Option<(u32, u32)> {
        self.question
    }

    /// Take back a question not sent yet.
    const fn drop_question(&mut self) {
        self.question = None;
    }

    /// Strokes waiting or in flight.
    pub fn pending(&self) -> usize {
        let queued = (0..self.queue_len)
            .filter(|i| self.queue[(self.queue_head + i) % STROKES].is_stroke())
            .count();
        queued
            + usize::from(matches!(
                self.in_flight,
                Some(InFlight {
                    what: Carried::Item(Item::Stroke { .. }),
                    ..
                })
            ))
    }

    /// Queue `extra` (sent before strokes, one frame at a time, resent until acknowledged). False when
    /// [`EXTRAS`] are already waiting.
    pub const fn send(&mut self, extra: Extra) -> bool {
        if self.extras_len == EXTRAS {
            return false;
        }
        if extra.is_step() {
            // The step before it is over: its answer, should it still come, is not this one's
            self.step_seq = None;
        }
        self.extras[(self.extras_head + self.extras_len) % EXTRAS] = Some(extra);
        self.extras_len += 1;
        true
    }

    /// The frame number of the update step (begin, chunk, commit) last queued, once it has gone out: the brain's
    /// answer to it names that number (`Message::Ack::of_seq`), and no other answer is this step's (an abort's, or
    /// one to a step that was given up).
    pub const fn step_seq(&self) -> Option<u16> {
        self.step_seq
    }

    /// Room for this many more extras.
    pub const fn extras_free(&self) -> usize {
        EXTRAS - self.extras_len
    }

    /// Extras waiting or in flight.
    pub const fn extras_pending(&self) -> usize {
        self.extras_len
            + if matches!(
                self.in_flight,
                Some(InFlight {
                    what: Carried::Extra(_),
                    ..
                })
            ) {
                1
            } else {
                0
            }
    }

    const fn take_extra(&mut self) -> Option<Extra> {
        if self.extras_len == 0 {
            return None;
        }
        let e = self.extras[self.extras_head].take();
        self.extras_head = (self.extras_head + 1) % EXTRAS;
        self.extras_len -= 1;
        e
    }

    fn lose(&mut self) {
        if self.up {
            self.lost_at = Some(self.last_sent_ms);
        }
        self.up = false;
        self.ready_line = false;
        self.engine = false;
        self.brain_busy = false;
        self.brain_text = false;
        self.brain_window = false;
        self.last_uptime = None;
        self.hello_sent_ms = None;
        // `heard_seq` stays: the Hello's ack tells a brain that did not restart which of its frames arrived, so it
        // sends again only what never did (`link::hello::RESUME`)
        // Keys typed and questions were for the old session; the strokes are kept
        self.question = None;
        let strokes = self.queue_len;
        for _ in 0..strokes {
            if let Some(item) = self.pop()
                && item.is_stroke()
            {
                self.push(item);
            }
        }
        if let Some(InFlight {
            what:
                Carried::Item(Item::Stroke {
                    bits,
                    repeat,
                    time_ms,
                    before_esc,
                    ..
                }),
            ..
        }) = self.in_flight.take()
        {
            let stroke = Item::Stroke {
                bits,
                repeat,
                time_ms,
                sent: true,
                before_esc,
            };
            // The stroke goes back to the front, for when the brain is back (or the caller's fallback)
            self.queue_head = (self.queue_head + STROKES - 1) % STROKES;
            self.queue[self.queue_head] = stroke;
            self.queue_len = (self.queue_len + 1).min(STROKES);
        }
        // Extras belonged to the brain's old session (an update job, an answer): the caller starts again
        self.step_seq = None;
        self.extras = [None; EXTRAS];
        self.extras_len = 0;
    }

    /// Strokes the brain never got that were struck [`HOLD_FOR_BRAIN_MS`] or more before `now_ms`, oldest first, taken
    /// out of the queue while the brain is not up: the caller drops them. Younger ones stay queued for a brain that
    /// comes back (a restart, a link that recovers), which then translates them in order instead of losing them.
    pub const fn take_stale(&mut self, now_ms: u32) -> Option<u32> {
        if self.up {
            return None;
        }
        while self.queue_len > 0 {
            match self.queue[self.queue_head] {
                Item::Stroke { bits, time_ms, .. } => {
                    if now_ms.wrapping_sub(time_ms) < HOLD_FOR_BRAIN_MS {
                        return None;
                    }
                    let _ = self.pop();
                    return Some(bits);
                }
                // Keys typed and questions belong to the old session
                _ => {
                    let _ = self.pop();
                }
            }
        }
        None
    }

    /// Strokes the brain never got, oldest first, taken out of the queue: for the caller to type another way when
    /// the brain is lost. A stroke that went out unacknowledged may have been read: a brain that only stalled (a slow
    /// solver reading, flash work) types it when it is back, so typed another way too it would come out twice. It stays
    /// queued for the brain (which drops a stroke it already read) until the brain has been lost for
    /// [`MAYBE_READ_MS`], longer than any stall: then the brain restarted and lost it, and it goes too.
    pub const fn take_unsent(&mut self, now_ms: u32) -> Option<u32> {
        if self.up {
            return None;
        }
        let waiting = match self.lost_at {
            Some(at) => now_ms.wrapping_sub(at) < MAYBE_READ_MS,
            None => false,
        };
        let mut i = 0;
        while i < self.queue_len {
            match self.queue[(self.queue_head + i) % STROKES] {
                Item::Stroke { sent: true, .. } if waiting => i += 1,
                Item::Stroke { bits, .. } => {
                    self.remove(i);
                    return Some(bits);
                }
                // Keys typed and questions belong to the old session
                _ => self.remove(i),
            }
        }
        None
    }

    /// Takes the `i`-th queued item out, the order of the others kept.
    const fn remove(&mut self, i: usize) {
        let mut j = i;
        while j + 1 < self.queue_len {
            self.queue[(self.queue_head + j) % STROKES] =
                self.queue[(self.queue_head + j + 1) % STROKES];
            j += 1;
        }
        self.queue_len -= 1;
    }

    /// Whether a transfer is due now (besides the brain's IRQ line).
    pub fn wants_transfer(&self, now_ms: u32) -> bool {
        if !self.up {
            return self
                .hello_sent_ms
                .is_none_or(|t| now_ms.wrapping_sub(t) >= HELLO_MS);
        }
        (self.in_flight.is_none()
            && (self.question.is_some()
                || self.extras_len > 0
                || (self.queue_len > 0 && !self.front_held())))
            || self
                .in_flight
                .is_some_and(|f| now_ms.wrapping_sub(f.sent_ms) >= self.resend_after(&f))
            || now_ms.wrapping_sub(self.last_sent_ms) >= HEARTBEAT_MS
    }

    /// The frame to clock out next.
    pub fn next_frame(&mut self, now_ms: u32, frame: &mut [u8; FRAME_LEN]) {
        // This side clocked nothing for a while (its task got no turn: a store erase stalls the whole F723, a busy
        // executor): the brain could not be heard meanwhile, so that time is not its silence
        let gap = now_ms.wrapping_sub(self.last_sent_ms);
        if self.up
            && gap >= STALL_MS
            && let Some(heard) = self.last_heard_ms.as_mut()
        {
            let behind = now_ms.wrapping_sub(*heard);
            if behind <= u32::MAX / 2 {
                *heard = heard.wrapping_add(gap.min(behind));
            }
        }
        if self.up && !self.alive(now_ms) {
            self.lose();
        }
        let seq;
        let mut what = None;
        if !self.up {
            seq = self.seq.next();
            self.hello_sent_ms = Some(now_ms);
        } else if let Some(mut f) = self.in_flight {
            // A frame that was lost goes with any transfer there is (the brain's line asked for this one: its slave
            // is armed), else when its time has come
            if f.lost > 0 || now_ms.wrapping_sub(f.sent_ms) >= self.resend_after(&f) {
                // Out of tries while the brain answers other frames: it does not take this one (a session out of
                // step), start again. A brain that answers nothing at all is not lost for want of an ack: it stalled
                // (a slow solver reading, flash work) and the silence rule (`LOST_MS`) decides; losing it sooner
                // hands its strokes to keymux while it may still answer them, and the text comes out twice
                //
                // So a send counts as a try only when the brain answered after it and did not take it. Counting every
                // send, a frame the brain missed once (not armed, a bad CRC) and then took, with a block erase at
                // the flash's worst (2 s) behind it, ran out of tries the moment the brain was back
                let answered = self
                    .last_heard_ms
                    .is_some_and(|h| h.wrapping_sub(f.sent_ms) <= u32::MAX / 2 && h != f.sent_ms);
                if f.tries >= self.tries() && answered {
                    self.errors += 1;
                    self.lose();
                    seq = self.seq.next();
                    self.hello_sent_ms = Some(now_ms);
                } else {
                    if answered {
                        f.tries = f.tries.saturating_add(1).min(self.tries());
                    }
                    if f.lost > 0 {
                        self.turns.lost = self.turns.lost.saturating_add(1);
                    } else {
                        self.turns.resent_slow = self.turns.resent_slow.saturating_add(1);
                    }
                    f.sent_ms = now_ms;
                    self.in_flight = Some(f);
                    seq = f.seq;
                    what = Some(f.what);
                }
            } else {
                // A heartbeat: the last number used, none of its own
                seq = self.seq.last();
            }
        } else {
            let question = self
                .question
                .take()
                .map(|(stroke, released)| Carried::Item(Item::KeyUp { stroke, released }));
            let next = question
                .or_else(|| self.take_extra().map(Carried::Extra))
                .or_else(|| {
                    if self.front_held() {
                        None
                    } else {
                        self.pop().map(Carried::Item)
                    }
                });
            if let Some(w) = next {
                seq = self.seq.next();
                if let Carried::Item(Item::Stroke {
                    bits, before_esc, ..
                }) = w
                {
                    self.sent[self.sent_at] = (seq, bits);
                    self.sent_before_esc = self.sent_before_esc & !(1 << self.sent_at)
                        | u8::from(before_esc) << self.sent_at;
                    self.sent_at = (self.sent_at + 1) % SENT;
                }
                if let Carried::Extra(e) = w
                    && e.is_step()
                {
                    self.step_seq = Some(seq);
                }
                self.in_flight = Some(InFlight {
                    what: w,
                    seq,
                    sent_ms: now_ms,
                    tries: 1,
                    first_ms: now_ms,
                    lost: 0,
                });
                what = Some(w);
            } else {
                seq = self.seq.last();
            }
        }
        let header = Header {
            seq,
            ack: self.heard_seq.unwrap_or(0),
            flags: 0,
        };
        let data;
        let typed;
        let message = match what {
            None if !self.up => Message::Hello {
                caps: self.caps
                    | link::hello::FIRST_UP_RULE
                    | if self.resumed { link::hello::RESUME } else { 0 },
                fw: self.fw,
            },
            None => {
                if now_ms.wrapping_sub(self.last_sent_ms) >= HEARTBEAT_MS
                    || self.in_flight.is_some()
                {
                    Message::Heartbeat { uptime_ms: now_ms }
                } else {
                    Message::Idle
                }
            }
            Some(Carried::Item(Item::Stroke {
                bits,
                repeat,
                time_ms,
                ..
            })) => Message::Stroke {
                bits,
                repeat,
                time_ms,
            },
            Some(Carried::Item(Item::KeyUp { stroke, released })) => {
                Message::KeyUp { stroke, released }
            }
            Some(Carried::Item(Item::Key { len, text })) => {
                typed = text;
                Message::Keys {
                    text: &typed[..usize::from(len)],
                }
            }
            Some(Carried::Extra(e)) => {
                data = e;
                extra_message(&data)
            }
        };
        self.last_sent_ms = now_ms;
        self.carried = what.is_some();
        // Every message here fits a frame
        let _ = message.encode(header, frame);
    }

    /// A frame clocked in from the brain.
    pub fn on_frame<'a>(&mut self, now_ms: u32, frame: &'a [u8; FRAME_LEN]) -> Event<'a> {
        let (header, message) = match link::decode(frame) {
            Ok(x) => x,
            Err(e) => {
                if e == link::Error::NoFrame {
                    self.no_frames = self.no_frames.saturating_add(1);
                    self.no_frame_head.copy_from_slice(&frame[..4]);
                } else {
                    self.errors += 1;
                }
                // Nothing whole came back with the frame in flight: the brain's slave was not armed (or the wires
                // lost it), so the brain has not got it either. It goes again at once, not after the resend time; a
                // brain that did get it drops the second (the same `seq`)
                if self.carried
                    && let Some(f) = self.in_flight.as_mut()
                {
                    f.lost = f.lost.saturating_add(1);
                }
                return Event::None;
            }
        };
        self.last_heard_ms = Some(now_ms);
        if self.carried
            && let Some(f) = self.in_flight.as_mut()
        {
            f.lost = 0;
        }
        let busy = header.flags & link::flags::BUSY != 0;
        // The brain is done reading a slow stroke: the sends it could not hear meanwhile do not count against it
        if self.brain_busy
            && !busy
            && let Some(f) = self.in_flight.as_mut()
        {
            f.tries = 1;
        }
        self.brain_busy = busy;
        let text = header.flags & link::flags::TEXT_ENTRY != 0;
        if text && !self.brain_text {
            self.window_typed = 0;
        }
        self.brain_text = text;
        self.brain_window = header.flags & link::flags::WINDOW != 0;
        // A heartbeat's uptime that went back: the brain restarted (a committed update, a crash) inside the time
        // it takes to be called lost, so it has not heard our Hello: say it again
        if let Message::Heartbeat { uptime_ms } = message {
            if self.up && self.last_uptime.is_some_and(|last| uptime_ms < last) {
                self.lose();
                return Event::None;
            }
            self.last_uptime = Some(uptime_ms);
        }
        // The ack first, whatever the frame is: the brain makes a frame again until it is acknowledged, and the one
        // made again carries the ack of what the F723 sent meanwhile. Dropped with the frame it came on (already
        // taken, below), that ack was lost for good: the brain had sent it and asked for nothing more, and the
        // F723's frame went again only after its resend time (30 ms, 100 ms while the brain is busy).
        // Exactly its own number: frames go one at a time, so nothing else can be acknowledged, and a stale ack
        // must never match a frame sent much later
        if let Some(f) = self.in_flight
            && header.ack == f.seq
        {
            self.in_flight = None;
            let took = now_ms.wrapping_sub(f.first_ms);
            self.turns.acked = self.turns.acked.saturating_add(1);
            self.turns.ack_max_ms = self.turns.ack_max_ms.max(took);
            if took >= steno_protocol::dict::detail::turn::SLOW_MS {
                self.turns.ack_slow = self.turns.ack_slow.saturating_add(1);
            }
        }
        let needs_ack = !matches!(message, Message::Idle | Message::Heartbeat { .. });
        // Before the brain is up only its hello reply counts: anything else is neither taken nor acknowledged (an
        // ack would tell the brain it arrived)
        if !self.up && needs_ack && !matches!(message, Message::HelloReply { .. }) {
            return Event::None;
        }
        if needs_ack {
            let fresh = matches!(message, Message::HelloReply { .. });
            if !fresh && self.heard_seq == Some(header.seq) {
                // Sent again because our ack was lost: already taken
                return Event::None;
            }
            self.heard_seq = Some(header.seq);
        }
        if let Message::Output { stroke_seq, .. } | Message::Command { stroke_seq, .. } = message {
            let at = self
                .sent
                .iter()
                .position(|(seq, bits)| *seq == stroke_seq && *bits != 0);
            self.answered = at.map_or(0, |i| self.sent[i].1);
            self.answered_before_esc = at.is_some_and(|i| self.sent_before_esc & 1 << i != 0);
        }
        let text = |b: &'a [u8]| core::str::from_utf8(b).unwrap_or("");
        match message {
            // A reply to an older hello (several went out before the first answer): the session is the same
            Message::HelloReply { .. } if self.up => Event::None,
            Message::HelloReply {
                caps,
                slot,
                blob_id,
                dict_version,
                fw,
            } => {
                self.up = true;
                self.ready_line = caps & link::caps::READY_LINE != 0;
                self.engine = caps & link::caps::ENGINE != 0;
                self.resumed = true;
                self.lost_at = None;
                Event::Up {
                    caps,
                    slot,
                    blob_id,
                    dict_version,
                    fw: text(fw),
                }
            }
            // Anything but a hello reply before the brain is up: it restarted and must hear a Hello first
            _ if !self.up => Event::None,
            Message::SendEarly { stroke, send, rule } => Event::SendEarly { stroke, send, rule },
            Message::Output {
                backspaces,
                text: t,
                ..
            } => Event::Output {
                backspaces,
                text: text(t),
                more: header.flags & link::flags::MORE != 0,
            },
            Message::Command { kind, text: t, .. } => Event::Command {
                kind,
                text: text(t),
                more: header.flags & link::flags::MORE != 0,
            },
            Message::Status {
                state,
                slot,
                detail,
                ..
            } => Event::Status {
                state,
                slot,
                detail,
            },
            Message::SolverOffload {
                stroke_seq,
                lane,
                outline,
                context,
            } => Event::Offload {
                stroke_seq,
                lane,
                outline: text(outline),
                context: text(context),
            },
            Message::Ack { of_seq, code } => Event::Ack { of_seq, code },
            Message::DictReply { report } => report
                .try_into()
                .map_or(Event::None, |report| Event::DictReply { report }),
            _ => Event::None,
        }
    }
}

fn extra_message(e: &Extra) -> Message<'_> {
    match e {
        Extra::ResetContext => Message::ResetContext,
        Extra::Options {
            spaces_after,
            start_attached,
            start_capitalized,
        } => Message::Options {
            spaces_after: *spaces_after,
            start_attached: *start_attached,
            start_capitalized: *start_capitalized,
        },
        Extra::Host { caps } => Message::Host { caps: *caps },
        Extra::PartBegin {
            part,
            size,
            crc,
            version,
        } => Message::PartBegin {
            part: *part,
            size: *size,
            crc: *crc,
            version: *version,
        },
        Extra::PartChunk {
            part,
            offset,
            len,
            data,
        } => Message::PartChunk {
            part: *part,
            offset: *offset,
            data: &data[..*len as usize],
        },
        Extra::PartCommit { part } => Message::PartCommit { part: *part },
        Extra::PartAbort { part } => Message::PartAbort { part: *part },
        Extra::OffloadAnswer { for_seq, len, text } => Message::OffloadAnswer {
            for_seq: *for_seq,
            text: &text[..*len as usize],
        },
        Extra::RaceAnswer {
            id,
            blob_id,
            has,
            len,
            text,
        } => Message::RaceAnswer {
            id: *id,
            blob_id: *blob_id,
            reading: has.then(|| &text[..*len as usize]),
        },
        Extra::DictRequest { report } => Message::DictRequest { report },
    }
}
