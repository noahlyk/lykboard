//! The brain's side of the SPI link (`steno_protocol::link`), without the hardware.
//!
//! The brain is the SPI slave: it must have its next frame ready before the F723 clocks. [`BrainLink::next_frame`]
//! fills it, [`BrainLink::on_frame`] reads what came in. Frames that need an ack (everything but `Idle` and
//! `Heartbeat`) go one at a time and are sent again until the F723's `ack` is their `seq`; frames from the F723 whose
//! `seq` was already acknowledged are dropped, so a stroke is never read twice. Heartbeats carry the last `seq`
//! used and use none up (the F723's side does the same), so the numbers of the frames that need an ack run one by
//! one. [`BrainLink::wants_irq`] is the
//! IRQ line to the F723: high while something waits to go out.

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use steno_protocol::link::{
    self, BrainState, CommandKind, FRAME_LEN, Header, Message, Part, Seq, flags,
};

/// A message waiting to go out, owned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Out {
    HelloReply {
        caps: u32,
        slot: u8,
        blob_id: u64,
        dict_version: u32,
        fw: String,
    },
    Output {
        stroke_seq: u16,
        backspaces: u16,
        text: String,
        more: bool,
    },
    /// `more`: another frame of the same stroke's answer follows (`flags::MORE`, as for [`Out::Output`])
    Command {
        stroke_seq: u16,
        kind: CommandKind,
        text: String,
        more: bool,
    },
    Status {
        state: BrainState,
        slot: u8,
        detail: u16,
        uptime_ms: u32,
    },
    Ack {
        of_seq: u16,
        code: u8,
    },
    SolverOffload {
        stroke_seq: u16,
        lane: bool,
        outline: String,
        context: String,
    },
    SendEarly {
        stroke: u32,
        send: bool,
        rule: steno_protocol::link::FirstUp,
    },
    /// The answer to a dictionary overlay request, for the host.
    DictReply {
        report: [u8; steno_protocol::tagteam::REPORT_LEN],
    },
}

/// What an incoming frame asks of the brain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum In<'a> {
    None,
    /// The F723 (re)started, or lost the brain (`link::hello::RESUME` in `caps`): answer with a hello reply.
    Hello {
        caps: u32,
        fw: &'a [u8],
    },
    /// `time_ms`: the F723's clock when the stroke was made (the same stroke sent again after a Hello has the same)
    Stroke {
        seq: u16,
        bits: u32,
        repeat: u8,
        time_ms: u32,
    },
    /// Typed by hand (`link::keys`).
    Keys {
        text: &'a [u8],
    },
    KeyUp {
        stroke: u32,
        released: u32,
    },
    ResetContext,
    /// What keymux agreed to (`tagteam::caps`), 0 without keymux.
    Host {
        caps: u32,
    },
    Options {
        spaces_after: bool,
        start_attached: bool,
        start_capitalized: bool,
    },
    PartBegin {
        seq: u16,
        part: Part,
        size: u32,
        crc: u32,
        version: u32,
    },
    PartChunk {
        seq: u16,
        part: Part,
        offset: u32,
        data: &'a [u8],
    },
    PartCommit {
        seq: u16,
        part: Part,
    },
    PartAbort {
        seq: u16,
        part: Part,
    },
    OffloadAnswer {
        for_seq: u16,
        text: &'a [u8],
    },
    /// keymux's verified answer to race question `id` (`steno_protocol::link::Message::RaceAnswer`)
    RaceAnswer {
        id: u16,
        blob_id: u64,
        reading: Option<&'a [u8]>,
    },
    /// A dictionary overlay request from the host (tag-team 0x88-0x8C).
    DictRequest {
        report: &'a [u8; steno_protocol::tagteam::REPORT_LEN],
    },
}

#[derive(Default)]
pub struct BrainLink {
    seq: Seq,
    /// The last `seq` that needed an ack received from the F723
    heard: Option<u16>,
    /// The frame sent and not yet acknowledged: its seq and message
    unacked: Option<(u16, Out)>,
    queue: VecDeque<Out>,
    pub errors: u32,
    pub last_heard_ms: u32,
    /// A stroke is being read slowly (`Session::work`): every frame says so (`flags::BUSY`)
    busy: bool,
    /// The frame last made said so, and the F723 has clocked one that did since the brain became busy: its line need
    /// not ask again for that alone
    sent_busy: bool,
    busy_told: bool,
    /// The board's own add or lookup window takes typed text: every frame says so (`flags::TEXT_ENTRY`)
    text_entry: bool,
    /// That window is up at all (`flags::WINDOW`)
    window: bool,
    /// Frames made again because the F723's ack had not covered them yet
    pub resent: u32,
    /// The ack in the frame made last (armed), and the one the F723 has (the frame it clocked last carried it)
    armed_ack: Option<u16>,
    acked: Option<u16>,
}

impl BrainLink {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue a message.
    pub fn send(&mut self, out: Out) {
        self.queue.push_back(out);
    }

    /// Queue the text an answer types: `backspaces` then `text`, in pieces that fit a frame.
    pub fn send_output(&mut self, stroke_seq: u16, backspaces: u16, text: &str) {
        for out in output_frames(stroke_seq, backspaces, text) {
            self.send(out);
        }
    }

    /// Something waits to go out: the IRQ line to the F723. A brain that has become busy asks too, once, so the F723
    /// soon has the frame that acknowledges the stroke and says the brain is busy. Once it has that frame the line is
    /// let go until there is something to send: held low for as long as the brain was busy, it had the F723 clock
    /// transfer after transfer into a slave that was reading and not armed (thousands a second, none with a frame).
    ///
    /// An ack the F723 does not have yet asks too: until it has it, the F723 sends nothing else (its frames go one at
    /// a time), and a brain with nothing to send (busy with a slow stroke, or the frame was keys or options) left it
    /// waiting for its resend (30 ms, 100 ms while the brain is busy) or heartbeat. keymux's race answer waited behind
    /// a stroke's ack so. Only while armed (the glue pulls the line in its wait loop), at most two transfers an ack.
    pub fn wants_irq(&self) -> bool {
        let waiting = self.unacked.is_some() || !self.queue.is_empty();
        let untold = self.busy && !self.busy_told;
        let ack_owed = self.heard.is_some() && self.heard != self.acked;
        waiting || untold || ack_owed
    }

    /// The brain is reading a stroke that takes long (or is done): the frames say so (`flags::BUSY`), and the F723 waits
    /// patiently for the answer instead of calling the brain lost.
    pub const fn set_busy(&mut self, on: bool) {
        if !on {
            self.busy_told = false;
        }
        self.busy = on;
    }

    pub const fn busy(&self) -> bool {
        self.busy
    }

    /// The board's own window takes typed text (or no longer does): the frames say so (`flags::TEXT_ENTRY`), and the
    /// F723 makes the steno keys plain keys meanwhile.
    pub const fn set_text_entry(&mut self, on: bool) {
        self.text_entry = on;
    }

    /// The board's own window is up, or no longer: the frames say so (`flags::WINDOW`).
    pub const fn set_window(&mut self, on: bool) {
        self.window = on;
    }

    /// Messages waiting (the one unacknowledged included).
    pub fn pending(&self) -> usize {
        self.queue.len() + usize::from(self.unacked.is_some())
    }

    /// Send `out` (a hello reply) before everything waiting, which follows it in order: the frame the F723 never got
    /// goes again, with a new number.
    pub fn reply_first(&mut self, out: Out) {
        if let Some((_, unacked)) = self.unacked.take() {
            self.queue.push_front(unacked);
        }
        self.queue.push_front(out);
    }

    /// Everything waiting, taken out (the one unacknowledged first): for a caller that is its own F723 (the benchmark,
    /// `brain-bench`).
    pub fn take_queued(&mut self) -> Vec<Out> {
        let mut out: Vec<Out> = self.unacked.take().map(|(_, o)| o).into_iter().collect();
        out.extend(self.queue.drain(..));
        out
    }

    /// Drop everything waiting (the F723 restarted).
    pub fn clear(&mut self) {
        self.queue.clear();
        self.unacked = None;
    }

    /// The frame to have ready for the next transfer.
    #[allow(clippy::too_many_lines)] // one arm per message
    pub fn next_frame(&mut self, uptime_ms: u32, frame: &mut [u8; FRAME_LEN]) {
        if self.unacked.is_some() {
            self.resent = self.resent.saturating_add(1);
        } else if let Some(out) = self.queue.pop_front() {
            let seq = self.seq.next();
            self.unacked = Some((seq, out));
        }
        let ack = self.heard.unwrap_or(0);
        self.armed_ack = self.heard;
        let busy = if self.busy { flags::BUSY } else { 0 }
            | if self.text_entry {
                flags::TEXT_ENTRY
            } else {
                0
            }
            | if self.window { flags::WINDOW } else { 0 };
        self.sent_busy = self.busy;
        let _ = match &self.unacked {
            None => Message::Heartbeat { uptime_ms }.encode(
                Header {
                    seq: self.seq.last(),
                    ack,
                    flags: busy,
                },
                frame,
            ),
            Some((seq, out)) => {
                let mut fl = busy
                    | if self.queue.is_empty() {
                        0
                    } else {
                        flags::PENDING
                    };
                let message = match out {
                    Out::HelloReply {
                        caps,
                        slot,
                        blob_id,
                        dict_version,
                        fw,
                    } => Message::HelloReply {
                        caps: *caps,
                        slot: *slot,
                        blob_id: *blob_id,
                        dict_version: *dict_version,
                        fw: fw.as_bytes(),
                    },
                    Out::Output {
                        stroke_seq,
                        backspaces,
                        text,
                        more,
                    } => {
                        if *more {
                            fl |= flags::MORE;
                        }
                        Message::Output {
                            stroke_seq: *stroke_seq,
                            backspaces: *backspaces,
                            text: text.as_bytes(),
                        }
                    }
                    Out::Command {
                        stroke_seq,
                        kind,
                        text,
                        more,
                    } => {
                        if *more {
                            fl |= flags::MORE;
                        }
                        Message::Command {
                            stroke_seq: *stroke_seq,
                            kind: *kind,
                            text: text.as_bytes(),
                        }
                    }
                    Out::Status {
                        state,
                        slot,
                        detail,
                        uptime_ms,
                    } => Message::Status {
                        state: *state,
                        slot: *slot,
                        detail: *detail,
                        uptime_ms: *uptime_ms,
                    },
                    Out::SendEarly { stroke, send, rule } => Message::SendEarly {
                        stroke: *stroke,
                        send: *send,
                        rule: *rule,
                    },
                    Out::DictReply { report } => Message::DictReply { report },
                    Out::Ack { of_seq, code } => Message::Ack {
                        of_seq: *of_seq,
                        code: *code,
                    },
                    Out::SolverOffload {
                        stroke_seq,
                        lane,
                        outline,
                        context,
                    } => Message::SolverOffload {
                        stroke_seq: *stroke_seq,
                        lane: *lane,
                        outline: outline.as_bytes(),
                        // The context is cut to what fits beside the outline
                        context: cut(
                            context.as_bytes(),
                            link::MAX_PAYLOAD - 4 - outline.len().min(255),
                        ),
                    },
                };
                message.encode(
                    Header {
                        seq: *seq,
                        ack,
                        flags: fl,
                    },
                    frame,
                )
            }
        };
    }

    /// A frame clocked in from the F723.
    pub fn on_frame<'a>(&mut self, now_ms: u32, frame: &'a [u8; FRAME_LEN]) -> In<'a> {
        let (header, message) = match link::decode(frame) {
            Ok(x) => x,
            Err(link::Error::NoFrame) => return In::None,
            Err(_) => {
                self.errors += 1;
                return In::None;
            }
        };
        self.last_heard_ms = now_ms;
        // The F723 clocked the frame made last (its own came with it): it knows the brain is busy, if that said so,
        // and has the ack it carried
        if self.sent_busy && self.busy {
            self.busy_told = true;
        }
        self.acked = self.armed_ack;
        // Acknowledged by exactly its own `seq` (frames go one at a time; a stale ack must not match a later frame)
        if let Some((seq, _)) = &self.unacked
            && header.ack == *seq
        {
            self.unacked = None;
        }
        let needs_ack = !matches!(message, Message::Idle | Message::Heartbeat { .. });
        if needs_ack {
            let hello = matches!(message, Message::Hello { .. });
            if !hello && self.heard == Some(header.seq) {
                return In::None;
            }
            self.heard = Some(header.seq);
        }
        let seq = header.seq;
        match message {
            // The caller decides what becomes of what was waiting (`Session::on_frame`): its ack above already
            // took off a frame that did arrive
            Message::Hello { caps, fw } => In::Hello { caps, fw },
            Message::Stroke {
                bits,
                repeat,
                time_ms,
            } => In::Stroke {
                seq,
                bits,
                repeat,
                time_ms,
            },
            Message::Keys { text } => In::Keys { text },
            Message::KeyUp { stroke, released } => In::KeyUp { stroke, released },
            Message::ResetContext => In::ResetContext,
            Message::Host { caps } => In::Host { caps },
            Message::Options {
                spaces_after,
                start_attached,
                start_capitalized,
            } => In::Options {
                spaces_after,
                start_attached,
                start_capitalized,
            },
            Message::PartBegin {
                part,
                size,
                crc,
                version,
            } => In::PartBegin {
                seq,
                part,
                size,
                crc,
                version,
            },
            Message::PartChunk { part, offset, data } => In::PartChunk {
                seq,
                part,
                offset,
                data,
            },
            Message::PartCommit { part } => In::PartCommit { seq, part },
            Message::PartAbort { part } => In::PartAbort { seq, part },
            Message::OffloadAnswer { for_seq, text } => In::OffloadAnswer { for_seq, text },
            Message::RaceAnswer {
                id,
                blob_id,
                reading,
            } => In::RaceAnswer {
                id,
                blob_id,
                reading,
            },
            Message::DictRequest { report } => report
                .try_into()
                .map_or(In::None, |report| In::DictRequest { report }),
            _ => In::None,
        }
    }
}

/// The frames of `backspaces` then `text`: pieces that fit a frame, each but the last marked `more`.
pub fn output_frames(stroke_seq: u16, backspaces: u16, text: &str) -> Vec<Out> {
    let pieces: Vec<&str> = link::text_pieces(text, link::MAX_TEXT).collect();
    if pieces.is_empty() {
        return alloc::vec![Out::Output {
            stroke_seq,
            backspaces,
            text: String::new(),
            more: false,
        }];
    }
    let last = pieces.len() - 1;
    pieces
        .into_iter()
        .enumerate()
        .map(|(i, piece)| Out::Output {
            stroke_seq,
            backspaces: if i == 0 { backspaces } else { 0 },
            text: String::from(piece),
            more: i < last,
        })
        .collect()
}

fn cut(s: &[u8], max: usize) -> &[u8] {
    if s.len() <= max {
        return s;
    }
    // The end of the context matters (the word before the run): keep the tail, on a character boundary
    let mut start = s.len() - max;
    while start < s.len() && (s[start] & 0xC0) == 0x80 {
        start += 1;
    }
    &s[start..]
}
