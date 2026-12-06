//! The F723's side of the SPI link to the brain, without the hardware: what to send next, what a received frame
//! means, whether the brain is alive.
//!
//! - Until the brain answers a [`Message::Hello`] the F723 sends nothing else; a [`Message::HelloReply`] makes the
//!   brain *up*. Any valid frame from it keeps it up; nothing valid for [`LOST_MS`] makes it *lost*, and the next
//!   frame sent is a Hello again.
//! - Strokes queue ([`STROKES`] at most) and go one at a time: the next only once the brain's `ack` covers the last
//!   (it acks a stroke when it has read it, before its answer), else it is sent again after [`RESEND_MS`], up to
//!   [`TRIES`] times, then the brain counts as lost.
//! - With nothing to send, a heartbeat every [`HEARTBEAT_MS`]; [`HandsLink::wants_transfer`] says when a transfer
//!   is due (the brain's IRQ line asks for one too).
//! - `ack` (both ways) is the `seq` of the last frame *that needs one* received intact: everything but `Idle` and
//!   `Heartbeat`. Each side sends such frames one at a time and sends the same frame (same `seq`) again until the
//!   other's `ack` covers it, and drops a frame whose `seq` it already acknowledged, so a stroke or a piece of text
//!   is never lost to a bad CRC and never taken twice.
//!
//! Times are the caller's milliseconds (wrapping `u32`).

use steno_protocol::link::{self, FRAME_LEN, Header, Message, Seq};

/// Heartbeat period while nothing else flows.
pub const HEARTBEAT_MS: u32 = 100;
/// Nothing valid from the brain for this long: it is lost (5 heartbeats).
pub const LOST_MS: u32 = 500;
/// A stroke not acknowledged after this long is sent again.
pub const RESEND_MS: u32 = 30;
/// Sends of one stroke before the brain counts as lost.
pub const TRIES: u8 = 4;
/// Strokes queued while one is in flight.
pub const STROKES: usize = 16;
/// Hello again after this long without a reply.
pub const HELLO_MS: u32 = 200;

/// Is `a` at or after `b` in wrapping sequence order?
const fn seq_covers(a: u16, b: u16) -> bool {
    a.wrapping_sub(b) < 0x8000
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stroke {
    bits: u32,
    repeat: bool,
    time_ms: u32,
}

#[derive(Clone, Copy, Debug)]
struct InFlight {
    stroke: Stroke,
    seq: u16,
    sent_ms: u32,
    tries: u8,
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
    /// Delete `backspaces` characters, then type `text`; `more` when another piece of the same answer follows.
    Output {
        backspaces: u16,
        text: &'a str,
        more: bool,
    },
    /// A key combination to press or an engine command.
    Command {
        kind: link::CommandKind,
        text: &'a str,
    },
    /// The brain's state.
    Status {
        state: link::BrainState,
        slot: u8,
        detail: u16,
    },
    /// Pass this solver miss to keymux when it is there.
    Offload {
        stroke_seq: u16,
        outline: &'a str,
        context: &'a str,
    },
    /// Answer to an update step.
    Ack { of_seq: u16, code: u8 },
}

/// The link's state.
pub struct HandsLink {
    seq: Seq,
    /// The last `seq` that needed an ack received intact from the brain (sent back as `ack`), if any yet
    heard_seq: Option<u16>,
    up: bool,
    last_heard_ms: Option<u32>,
    last_sent_ms: u32,
    hello_sent_ms: Option<u32>,
    queue: [Stroke; STROKES],
    queue_head: usize,
    queue_len: usize,
    in_flight: Option<InFlight>,
    /// Frames lost or bad, for the status
    pub errors: u32,
    fw: &'static [u8],
    caps: u32,
    /// An extra message the caller asked to send (options, reset, update steps), sent before strokes
    extra: Option<Extra>,
}

/// One of the less frequent messages, owned (the update chunk's data is copied in).
#[derive(Clone, Copy, Debug)]
pub enum Extra {
    ResetContext,
    Options {
        spaces_after: bool,
        start_attached: bool,
        start_capitalized: bool,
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
        data: [u8; 64],
    },
    PartCommit {
        part: link::Part,
    },
    PartAbort {
        part: link::Part,
    },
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
            queue: [Stroke {
                bits: 0,
                repeat: false,
                time_ms: 0,
            }; STROKES],
            queue_head: 0,
            queue_len: 0,
            in_flight: None,
            errors: 0,
            fw,
            caps,
            extra: None,
        }
    }

    /// Whether the brain is up: it answered a Hello and has been heard within [`LOST_MS`].
    pub fn alive(&self, now_ms: u32) -> bool {
        self.up
            && self
                .last_heard_ms
                .is_some_and(|t| now_ms.wrapping_sub(t) < LOST_MS)
    }

    /// Queue a finished stroke. False when the queue is full (the stroke is dropped).
    pub const fn stroke(&mut self, bits: u32, repeat: bool, time_ms: u32) -> bool {
        if self.queue_len == STROKES {
            return false;
        }
        self.queue[(self.queue_head + self.queue_len) % STROKES] = Stroke {
            bits,
            repeat,
            time_ms,
        };
        self.queue_len += 1;
        true
    }

    /// Strokes waiting or in flight.
    pub const fn pending(&self) -> usize {
        self.queue_len + if self.in_flight.is_some() { 1 } else { 0 }
    }

    /// Send `extra` with the next transfer. False when one is already waiting.
    pub const fn send(&mut self, extra: Extra) -> bool {
        if self.extra.is_some() {
            return false;
        }
        self.extra = Some(extra);
        true
    }

    fn lose(&mut self) {
        self.up = false;
        self.hello_sent_ms = None;
        self.heard_seq = None;
        if let Some(f) = self.in_flight.take() {
            // The stroke goes back to the front, for when the brain is back (or the caller's fallback)
            self.queue_head = (self.queue_head + STROKES - 1) % STROKES;
            self.queue[self.queue_head] = f.stroke;
            self.queue_len = (self.queue_len + 1).min(STROKES);
        }
    }

    /// Strokes the brain never got, oldest first, taken out of the queue: for the caller to type another way when
    /// the brain is lost.
    pub const fn take_unsent(&mut self) -> Option<u32> {
        if self.alive_flag() || self.queue_len == 0 {
            return None;
        }
        let s = self.queue[self.queue_head];
        self.queue_head = (self.queue_head + 1) % STROKES;
        self.queue_len -= 1;
        Some(s.bits)
    }

    const fn alive_flag(&self) -> bool {
        self.up
    }

    /// Whether a transfer is due now (besides the brain's IRQ line).
    pub fn wants_transfer(&self, now_ms: u32) -> bool {
        if !self.up {
            return self
                .hello_sent_ms
                .is_none_or(|t| now_ms.wrapping_sub(t) >= HELLO_MS);
        }
        self.extra.is_some()
            || (self.in_flight.is_none() && self.queue_len > 0)
            || self
                .in_flight
                .is_some_and(|f| now_ms.wrapping_sub(f.sent_ms) >= RESEND_MS)
            || now_ms.wrapping_sub(self.last_sent_ms) >= HEARTBEAT_MS
    }

    /// The frame to clock out next.
    pub fn next_frame(&mut self, now_ms: u32, frame: &mut [u8; FRAME_LEN]) {
        if self.up
            && self
                .last_heard_ms
                .is_some_and(|t| now_ms.wrapping_sub(t) >= LOST_MS)
        {
            self.lose();
        }
        let header = |seq: u16, ack: u16| Header { seq, ack, flags: 0 };
        let message: Message<'_>;
        let data;
        let seq;
        if !self.up {
            seq = self.seq.next();
            message = Message::Hello {
                caps: self.caps,
                fw: self.fw,
            };
            self.hello_sent_ms = Some(now_ms);
        } else if let Some(extra) = self.extra.take() {
            seq = self.seq.next();
            message = match extra {
                Extra::ResetContext => Message::ResetContext,
                Extra::Options {
                    spaces_after,
                    start_attached,
                    start_capitalized,
                } => Message::Options {
                    spaces_after,
                    start_attached,
                    start_capitalized,
                },
                Extra::PartBegin {
                    part,
                    size,
                    crc,
                    version,
                } => Message::PartBegin {
                    part,
                    size,
                    crc,
                    version,
                },
                Extra::PartChunk {
                    part,
                    offset,
                    len,
                    data: d,
                } => {
                    data = d;
                    Message::PartChunk {
                        part,
                        offset,
                        data: &data[..len as usize],
                    }
                }
                Extra::PartCommit { part } => Message::PartCommit { part },
                Extra::PartAbort { part } => Message::PartAbort { part },
            };
        } else if let Some(mut f) = self.in_flight {
            if now_ms.wrapping_sub(f.sent_ms) >= RESEND_MS {
                if f.tries >= TRIES {
                    self.errors += 1;
                    self.lose();
                    seq = self.seq.next();
                    message = Message::Hello {
                        caps: self.caps,
                        fw: self.fw,
                    };
                    self.hello_sent_ms = Some(now_ms);
                } else {
                    f.tries += 1;
                    f.sent_ms = now_ms;
                    self.in_flight = Some(f);
                    seq = f.seq;
                    message = Message::Stroke {
                        bits: f.stroke.bits,
                        repeat: f.stroke.repeat,
                        time_ms: f.stroke.time_ms,
                    };
                }
            } else {
                seq = self.seq.next();
                message = Message::Heartbeat { uptime_ms: now_ms };
            }
        } else if self.queue_len > 0 {
            let s = self.queue[self.queue_head];
            self.queue_head = (self.queue_head + 1) % STROKES;
            self.queue_len -= 1;
            seq = self.seq.next();
            self.in_flight = Some(InFlight {
                stroke: s,
                seq,
                sent_ms: now_ms,
                tries: 1,
            });
            message = Message::Stroke {
                bits: s.bits,
                repeat: s.repeat,
                time_ms: s.time_ms,
            };
        } else {
            seq = self.seq.next();
            message = if now_ms.wrapping_sub(self.last_sent_ms) >= HEARTBEAT_MS {
                Message::Heartbeat { uptime_ms: now_ms }
            } else {
                Message::Idle
            };
        }
        self.last_sent_ms = now_ms;
        // Every message here fits a frame
        let _ = message.encode(header(seq, self.heard_seq.unwrap_or(0)), frame);
    }

    /// A frame clocked in from the brain.
    pub fn on_frame<'a>(&mut self, now_ms: u32, frame: &'a [u8; FRAME_LEN]) -> Event<'a> {
        let (header, message) = match link::decode(frame) {
            Ok(x) => x,
            Err(link::Error::NoFrame) => return Event::None,
            Err(_) => {
                self.errors += 1;
                return Event::None;
            }
        };
        self.last_heard_ms = Some(now_ms);
        let needs_ack = !matches!(message, Message::Idle | Message::Heartbeat { .. });
        if needs_ack {
            let fresh = matches!(message, Message::HelloReply { .. });
            if !fresh && self.heard_seq == Some(header.seq) {
                // Sent again because our ack was lost: already taken
                return Event::None;
            }
            self.heard_seq = Some(header.seq);
        }
        if let Some(f) = self.in_flight
            && header.ack != 0
            && seq_covers(header.ack, f.seq)
        {
            self.in_flight = None;
        }
        let text = |b: &'a [u8]| core::str::from_utf8(b).unwrap_or("");
        match message {
            Message::HelloReply {
                caps,
                slot,
                blob_id,
                dict_version,
                fw,
            } => {
                self.up = true;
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
                outline,
                context,
            } => Event::Offload {
                stroke_seq,
                outline: text(outline),
                context: text(context),
            },
            Message::Ack { of_seq, code } => Event::Ack { of_seq, code },
            _ => Event::None,
        }
    }
}
