//! The SPI link between the F723 ("hands", SPI master) and the ESP32-S3 ("brain", SPI slave).
//!
//! Every transfer is one fixed-size [`FRAME_LEN`] frame each way (SPI is full duplex): the F723 clocks out its
//! next request, or [`Message::Idle`], and clocks in the frame the brain had ready. The brain raises its IRQ line
//! when it has a frame waiting, so the F723 polls only when there is something to read; the F723 raises its own
//! IRQ line before a transfer so the brain can arm its DMA (ARCHITECTURE.md 5.3).
//!
//! ```text
//! [0] MAGIC  [1] LINK_VERSION  [2] kind  [3] flags  [4..6] seq  [6..8] ack  [8..10] payload length
//! [10..10+len] payload  (rest zero)  [FRAME_LEN-4..] CRC-32 of bytes 0..FRAME_LEN-4, little-endian
//! ```
//!
//! `seq` numbers the sender's frames (wrapping, 0 never used, so a zeroed frame is never a valid one);
//! `ack` is the last `seq` received intact from the other side, so a lost or corrupted frame is resent. An idle
//! bus (all 0x00 or all 0xFF, the slave not ready) fails the magic or the CRC and reads as nothing.
//!
//! Text is UTF-8 and travels in pieces of at most [`MAX_TEXT`] bytes, cut on character boundaries
//! ([`text_pieces`]); `MORE` in the flags says another piece of the same answer follows.

use crate::crc::crc32;

/// Bytes per frame, each way. 256 bytes at 13.5 MHz is about 150 us of clocking.
pub const FRAME_LEN: usize = 256;
/// First byte of every frame.
pub const MAGIC: u8 = 0xB7;
/// Version of this frame format and its messages. Both chips refuse frames of another version. 2: [`Message::Host`],
/// the name-lane flag in [`Message::SolverOffload`]. 3: the repeat kind in [`Message::Stroke`], [`Message::Keys`],
/// [`Message::KeyUp`] and [`Message::SendEarly`].
/// New kinds since 3 ([`Message::DictRequest`], [`Message::DictReply`], [`Message::RaceAnswer`]) are gated by a brain cap, not by the version: a
/// version bump would stop the link until both chips are updated, and `brain flash` runs over this link.
pub const LINK_VERSION: u8 = 3;
/// Header bytes before the payload.
pub const HEADER_LEN: usize = 10;
/// Largest payload.
pub const MAX_PAYLOAD: usize = FRAME_LEN - HEADER_LEN - 4;
/// Largest text piece in an [`Message::Output`] (its own header takes 6 bytes).
pub const MAX_TEXT: usize = MAX_PAYLOAD - 6;
/// Largest data piece in an image or partition chunk (its offset takes 4 bytes, the target 1).
pub const MAX_CHUNK: usize = MAX_PAYLOAD - 5;

/// The `repeat` of a [`Message::Stroke`].
pub mod repeat {
    /// A stroke struck by hand.
    pub const NO: u8 = 0;
    /// The first repeat of a hold (tap, then press again and hold).
    pub const FIRST: u8 = 1;
    /// A later one.
    pub const AGAIN: u8 = 2;
}

/// What the control characters of a [`Message::Keys`] mean; every other character was typed by hand.
pub mod keys {
    /// A Backspace reached the screen.
    pub const BACKSPACE: char = '\u{8}';
    /// Escape while steno runs: keymux's `{:normal}` on its steno layer.
    pub const ESCAPE: char = '\u{1b}';
    /// The caret may have moved (arrows, a shortcut, a function key): nothing before it is known.
    pub const FENCE: char = '\u{c}';
    /// What is on screen may not be what was typed (a mouse button, a key held long enough to repeat).
    pub const DISTRUST: char = '\u{e}';
    /// The steno profile was switched on again.
    pub const ENTERED: char = '\u{f}';
    /// Enter while the brain's own window takes typed text (`flags::TEXT_ENTRY`): it confirms the window. Nothing
    /// reached the screen (the board kept the key).
    pub const CONFIRM: char = '\u{10}';
}

/// Header flags.
pub mod flags {
    /// Another piece of the same answer follows (text longer than one frame).
    pub const MORE: u8 = 1 << 0;
    /// The sender has more frames queued: poll again without waiting for the IRQ line.
    pub const PENDING: u8 = 1 << 1;
    /// (brain) It is reading a stroke that takes long (the solver's second reading) and answers nothing until it is
    /// done: the F723 waits with its patient timeouts (`PATIENT_RESEND_MS`) instead of calling it lost. An older F723
    /// ignores it.
    pub const BUSY: u8 = 1 << 2;
    /// (brain) Its own add or lookup window (no keymux) takes typed text now: the F723 makes the steno keys plain
    /// QWERTY keys until a frame comes without it, keeps Esc and Enter (`keys::ESCAPE`, `keys::CONFIRM`) and tells
    /// the brain. An older F723 ignores it.
    pub const TEXT_ENTRY: u8 = 1 << 3;
    /// (brain) Its own add or lookup window is up, whatever it waits for: the F723 tells the brain when a profile comes
    /// on that the window must not reach (`keys::FENCE`). An older F723 ignores it.
    pub const WINDOW: u8 = 1 << 4;
}

/// Capability bits of the brain, sent in [`Message::HelloReply`].
pub mod caps {
    /// Dictionaries loaded and the steno engine running.
    pub const ENGINE: u32 = 1 << 0;
    /// The lyk solver's lexicon is mapped and the solver answers misses.
    pub const SOLVER: u32 = 1 << 1;
    /// A/B images and over-the-link updates.
    pub const IMAGE_UPDATE: u32 = 1 << 2;
    /// Dictionary and lexicon partitions writable over the link.
    pub const PART_UPDATE: u32 = 1 << 3;
    /// The brain asks keymux (through the F723) to race the solver on a miss.
    pub const SOLVER_OFFLOAD: u32 = 1 << 4;
    /// The lexicon partition (above 16 MB of flash) can be written over the link: set only when the brain's flash
    /// driver uses 4-byte commands there. Without it `lexicon push` is refused before anything is sent.
    pub const LEXICON_UPDATE: u32 = 1 << 5;
    /// The brain has a dictionary overlay and answers [`super::Message::DictRequest`] (`docs/board-sync.md`). The F723
    /// sends that kind only to a brain with this bit.
    pub const DICT_OVERLAY: u32 = 1 << 6;
    /// The brain races keymux on solver questions ([`crate::tagteam::caps::SOLVER_RACE`]): its questions are
    /// [`Message::SolverOffload`] with a question id, keymux's answers come as [`Message::RaceAnswer`]. The F723
    /// sends that kind only to a brain with this bit.
    pub const SOLVER_RACE: u32 = 1 << 7;
    /// The brain's IRQ line is also its ready line: when the F723 pulls its own line low without clocking (a
    /// request), the brain pulls its line low as soon as its SPI slave is armed (the grant), and it never holds it low
    /// while the slave is not armed. The F723 clocks a frame of its own only on that line, to a brain with this bit
    /// (and after [`super::GRANT_MS`] anyway: a brain that never grants is still served); to a brain without it, it
    /// clocks when it has something, as before.
    pub const READY_LINE: u32 = 1 << 8;
}

/// How long the F723 waits for the brain's grant ([`caps::READY_LINE`]) before it clocks anyway: longer than the
/// brain's loop is away from its link in ordinary work (a stroke's first go, a slice: 15 ms and a beam step).
pub const GRANT_MS: u32 = 50;
/// A frame the F723 clocked into a slave that was not armed (nothing came back: no frame, or a broken one) is sent
/// again after this long, then after twice that each time, up to the ordinary resend time.
pub const LOST_RESEND_MS: u32 = 1;

/// Bits of the F723's [`Message::Hello`] `caps`.
pub mod hello {
    /// This Hello is not the F723's first since it started: it lost the brain (a restart, frames lost in a row) and
    /// typed what the brain sent before. A brain that has nothing left undelivered keeps its text and modes; one that
    /// restarted has none anyway. Without it (the F723's first Hello, an older F723) the brain starts fresh.
    pub const RESUME: u32 = 1 << 31;
    /// The F723 reads the entry's rule in a [`super::Message::SendEarly`] ([`super::FirstUp`]); to an F723 without
    /// it (an older one, which takes no longer message) the brain sends the answer alone.
    pub const FIRST_UP_RULE: u32 = 1 << 30;
}

/// What the dictionary says of a stroke's `{:firstup}` marker, with the answer to a first-up question
/// ([`Message::SendEarly`]): the F723 then knows for every other key of that chord whether its coming up sends it,
/// and asks once a chord, not once a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirstUp {
    /// Not said (a brain from before, or one whose dictionary is being rewritten): every key is asked about.
    Unknown,
    /// The stroke's entry has no marker (or there is no entry): no key coming up sends it.
    No,
    /// It has: any key outside these stroke bits sends it when it comes up (0: any key, plain `{:firstup}`).
    Except(u32),
}

/// The partitions a [`Message::PartBegin`] can write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Part {
    /// The other application image slot (A/B): the one not running.
    Image = 0,
    /// The packed dictionary (`steno-engine`'s format).
    Dict = 1,
    /// The solver's lexicon (`steno-solver`'s flat image).
    Lexicon = 2,
}

impl Part {
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Image),
            1 => Some(Self::Dict),
            2 => Some(Self::Lexicon),
            _ => None,
        }
    }
}

/// What a [`Message::Command`] carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CommandKind {
    /// An engine command (`toggle`, `lookup`, `set_config:...`): the F723 acts on what it can, the rest goes to
    /// keymux as a command id or is dropped.
    Engine = 0,
    /// A key combination in Plover's language (`Control_L(BackSpace)`): the F723 presses it.
    KeyCombo = 1,
}

impl CommandKind {
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Engine),
            1 => Some(Self::KeyCombo),
            _ => None,
        }
    }
}

/// Brain states in [`Message::Status`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum BrainState {
    /// Starting: mapping partitions, checking images.
    Booting = 0,
    /// Answering strokes.
    Ready = 1,
    /// Running without a dictionary (partition empty or bad): strokes come back as raw steno.
    NoDictionary = 2,
    /// Writing an image or partition: strokes still answered from the old data.
    Updating = 3,
    /// Something failed; `detail` in the status says what.
    Fault = 4,
}

impl BrainState {
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Booting),
            1 => Some(Self::Ready),
            2 => Some(Self::NoDictionary),
            3 => Some(Self::Updating),
            4 => Some(Self::Fault),
            _ => None,
        }
    }
}

/// Status codes of [`Message::Ack`].
pub mod ack {
    pub const OK: u8 = 0;
    /// Unknown kind or a payload of the wrong shape.
    pub const BAD_MESSAGE: u8 = 1;
    /// A chunk out of order, past the announced size, or before a begin.
    pub const OUT_OF_ORDER: u8 = 2;
    /// The image or partition's CRC did not match at commit.
    pub const BAD_CRC: u8 = 3;
    /// Erase or write failed.
    pub const FLASH_ERROR: u8 = 4;
    /// The announced size does not fit the partition.
    pub const TOO_BIG: u8 = 5;
    /// The committed image or partition did not pass its own checks (magic, version).
    pub const REJECTED: u8 = 6;
    /// This brain firmware cannot write that partition (the lexicon lies above 16 MB, which needs 4-byte flash
    /// commands: [`super::caps::LEXICON_UPDATE`]).
    pub const UNSUPPORTED: u8 = 7;
}

/// One message, borrowing its text and data from the frame it was decoded from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message<'a> {
    // --- Both ways ---
    /// Nothing to say; the transfer only collects the other side's frame.
    Idle,
    /// Liveness, about every 100 ms while nothing else flows. `uptime_ms` of the sender.
    Heartbeat { uptime_ms: u32 },
    /// Receipt of an update step or a command, with an [`ack`] code.
    Ack { of_seq: u16, code: u8 },

    // --- F723 to brain ---
    /// First frame after either side starts. `fw` is the F723's firmware version.
    Hello { caps: u32, fw: &'a [u8] },
    /// A finished stroke: keymux's stroke bits (`S-` bit 0 ... `-Z` bit 21, `#` bit 22, extra keys after),
    /// `repeat` says whether it is a hold-to-repeat ([`repeat`]), `time_ms` the F723's clock when it was made.
    Stroke { bits: u32, repeat: u8, time_ms: u32 },
    /// What reached the PC outside steno, in order with the strokes around it ([`keys`]).
    Keys { text: &'a [u8] },
    /// A steno key came up with others still down: `stroke` is every key of the chord so far, `released` the ones
    /// that have come up. The brain answers with [`Message::SendEarly`] (the entry's `{:firstup}`).
    KeyUp { stroke: u32, released: u32 },
    /// Forget what was typed (focus moved, profile switched, a key that moves the caret): the next word starts fresh.
    ResetContext,
    /// What keymux agreed to (`tagteam::caps`, 0 when keymux is not there): the brain offloads solver misses only
    /// while [`crate::tagteam::caps::SOLVER_OFFLOAD`] is set. Sent after the hello and on every change.
    Host { caps: u32 },
    /// Formatter options: spaces after words, start attached, start capitalized.
    Options {
        spaces_after: bool,
        start_attached: bool,
        start_capitalized: bool,
    },
    /// Start writing a partition: its total size, the CRC-32 of all of it, a version number.
    PartBegin {
        part: Part,
        size: u32,
        crc: u32,
        version: u32,
    },
    /// One piece of the partition at `offset` (pieces in order, no gaps).
    PartChunk {
        part: Part,
        offset: u32,
        data: &'a [u8],
    },
    /// All pieces sent: check the CRC and, for an image, make it the next boot slot.
    PartCommit { part: Part },
    /// Drop a partition write in progress.
    PartAbort { part: Part },
    /// keymux's answer to a [`Message::SolverOffload`], relayed: the text, or empty for none.
    OffloadAnswer { for_seq: u16, text: &'a [u8] },
    /// keymux's verified answer to a race question ([`Message::SolverOffload`] `stroke_seq` is the question's id),
    /// relayed: the id of the solver blob keymux read with (0: keymux did not answer, the F723 declines for it), and
    /// its reading (`None`: the solver has none).
    RaceAnswer {
        id: u16,
        blob_id: u64,
        reading: Option<&'a [u8]>,
    },
    /// A dictionary overlay request from the host (`crate::dict`, tag-team 0x88-0x8C), the whole 64-byte report.
    DictRequest { report: &'a [u8] },

    // --- Brain to F723 ---
    /// The brain's answer to a [`Message::DictRequest`]: the whole 64-byte report for the host.
    DictReply { report: &'a [u8] },
    /// The answer to [`Message::KeyUp`]: `send` the stroke now, with keys still down.
    SendEarly {
        stroke: u32,
        send: bool,
        rule: FirstUp,
    },
    /// Answer to [`Message::Hello`]: capabilities, the brain's firmware version, the running slot, the solver blob
    /// id and the dictionary version.
    HelloReply {
        caps: u32,
        slot: u8,
        blob_id: u64,
        dict_version: u32,
        fw: &'a [u8],
    },
    /// What a stroke does to the text: delete `backspaces` characters (Unicode scalar values), then type `text`.
    /// A long text comes in pieces, each but the last with `MORE`; only the first carries the backspaces.
    /// `stroke_seq` is the `seq` of the stroke frame it answers.
    Output {
        stroke_seq: u16,
        backspaces: u16,
        text: &'a [u8],
    },
    /// An engine command or key combination the stroke made, in order with the output around it.
    Command {
        stroke_seq: u16,
        kind: CommandKind,
        text: &'a [u8],
    },
    /// The brain's state.
    Status {
        state: BrainState,
        slot: u8,
        detail: u16,
        uptime_ms: u32,
    },
    /// Ask keymux to read a solver miss too (`outline` in lyk's notation, `context` the text before, `lane` the
    /// name lane open: the stroke before the run was `#` alone): the F723 passes it on when keymux is there and
    /// answers with [`Message::OffloadAnswer`] (empty when keymux is not there or has no reading).
    SolverOffload {
        stroke_seq: u16,
        lane: bool,
        outline: &'a [u8],
        context: &'a [u8],
    },
}

mod kind {
    pub const IDLE: u8 = 0x00;
    pub const HEARTBEAT: u8 = 0x01;
    pub const ACK: u8 = 0x02;
    pub const HELLO: u8 = 0x10;
    pub const STROKE: u8 = 0x11;
    pub const RESET_CONTEXT: u8 = 0x12;
    pub const OPTIONS: u8 = 0x13;
    pub const HOST: u8 = 0x14;
    pub const KEYS: u8 = 0x15;
    pub const KEY_UP: u8 = 0x16;
    pub const SEND_EARLY: u8 = 0x95;
    pub const PART_BEGIN: u8 = 0x20;
    pub const PART_CHUNK: u8 = 0x21;
    pub const PART_COMMIT: u8 = 0x22;
    pub const PART_ABORT: u8 = 0x23;
    pub const OFFLOAD_ANSWER: u8 = 0x24;
    pub const DICT_REQUEST: u8 = 0x25;
    pub const RACE_ANSWER: u8 = 0x26;
    pub const DICT_REPLY: u8 = 0x96;
    pub const HELLO_REPLY: u8 = 0x90;
    pub const OUTPUT: u8 = 0x91;
    pub const COMMAND: u8 = 0x92;
    pub const STATUS: u8 = 0x93;
    pub const SOLVER_OFFLOAD: u8 = 0x94;
}

/// A decoded frame's header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub seq: u16,
    pub ack: u16,
    pub flags: u8,
}

/// Why a frame was not accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Not a frame: wrong magic (an idle bus, or the slave was not ready).
    NoFrame,
    /// A frame of another link version.
    Version(u8),
    /// The CRC does not match.
    Crc,
    /// The length field is past the payload area.
    Length,
    /// Unknown kind, or a payload of the wrong shape for its kind.
    Malformed,
    /// Encoding: the payload does not fit one frame.
    TooLong,
}

struct W<'b> {
    buf: &'b mut [u8],
    at: usize,
}

impl W<'_> {
    fn put(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let end = self.at + bytes.len();
        if end > HEADER_LEN + MAX_PAYLOAD {
            return Err(Error::TooLong);
        }
        self.buf[self.at..end].copy_from_slice(bytes);
        self.at = end;
        Ok(())
    }
    fn u8(&mut self, v: u8) -> Result<(), Error> {
        self.put(&[v])
    }
    fn u16(&mut self, v: u16) -> Result<(), Error> {
        self.put(&v.to_le_bytes())
    }
    fn u32(&mut self, v: u32) -> Result<(), Error> {
        self.put(&v.to_le_bytes())
    }
    fn u64(&mut self, v: u64) -> Result<(), Error> {
        self.put(&v.to_le_bytes())
    }
    /// A byte string with a one-byte length before it.
    fn short(&mut self, s: &[u8]) -> Result<(), Error> {
        let n = u8::try_from(s.len()).map_err(|_| Error::TooLong)?;
        self.u8(n)?;
        self.put(s)
    }
}

struct R<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> R<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let end = self.at.checked_add(n).ok_or(Error::Malformed)?;
        let s = self.b.get(self.at..end).ok_or(Error::Malformed)?;
        self.at = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, Error> {
        let s = self.take(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }
    fn u32(&mut self) -> Result<u32, Error> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn u64(&mut self) -> Result<u64, Error> {
        let s = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(s);
        Ok(u64::from_le_bytes(a))
    }
    fn short(&mut self) -> Result<&'a [u8], Error> {
        let n = self.u8()? as usize;
        self.take(n)
    }
    fn rest(&mut self) -> &'a [u8] {
        let s = &self.b[self.at..];
        self.at = self.b.len();
        s
    }
    fn part(&mut self) -> Result<Part, Error> {
        Part::from_u8(self.u8()?).ok_or(Error::Malformed)
    }
    const fn end(&self) -> Result<(), Error> {
        if self.at == self.b.len() {
            Ok(())
        } else {
            Err(Error::Malformed)
        }
    }
}

impl Message<'_> {
    const fn kind(&self) -> u8 {
        match self {
            Self::Idle => kind::IDLE,
            Self::Heartbeat { .. } => kind::HEARTBEAT,
            Self::Ack { .. } => kind::ACK,
            Self::Hello { .. } => kind::HELLO,
            Self::Stroke { .. } => kind::STROKE,
            Self::Keys { .. } => kind::KEYS,
            Self::KeyUp { .. } => kind::KEY_UP,
            Self::SendEarly { .. } => kind::SEND_EARLY,
            Self::ResetContext => kind::RESET_CONTEXT,
            Self::Options { .. } => kind::OPTIONS,
            Self::Host { .. } => kind::HOST,
            Self::PartBegin { .. } => kind::PART_BEGIN,
            Self::PartChunk { .. } => kind::PART_CHUNK,
            Self::PartCommit { .. } => kind::PART_COMMIT,
            Self::PartAbort { .. } => kind::PART_ABORT,
            Self::OffloadAnswer { .. } => kind::OFFLOAD_ANSWER,
            Self::RaceAnswer { .. } => kind::RACE_ANSWER,
            Self::DictRequest { .. } => kind::DICT_REQUEST,
            Self::DictReply { .. } => kind::DICT_REPLY,
            Self::HelloReply { .. } => kind::HELLO_REPLY,
            Self::Output { .. } => kind::OUTPUT,
            Self::Command { .. } => kind::COMMAND,
            Self::Status { .. } => kind::STATUS,
            Self::SolverOffload { .. } => kind::SOLVER_OFFLOAD,
        }
    }

    /// Write this message into `frame` with the given header fields. `frame` is filled completely (unused payload
    /// bytes zeroed, CRC last).
    pub fn encode(&self, header: Header, frame: &mut [u8; FRAME_LEN]) -> Result<(), Error> {
        frame.fill(0);
        let mut w = W {
            buf: frame,
            at: HEADER_LEN,
        };
        match *self {
            Self::Idle | Self::ResetContext => {}
            Self::Heartbeat { uptime_ms } => w.u32(uptime_ms)?,
            Self::Host { caps } => w.u32(caps)?,
            Self::Ack { of_seq, code } => {
                w.u16(of_seq)?;
                w.u8(code)?;
            }
            Self::Hello { caps, fw } => {
                w.u32(caps)?;
                w.short(fw)?;
            }
            Self::Stroke {
                bits,
                repeat,
                time_ms,
            } => {
                w.u32(bits)?;
                w.u8(repeat)?;
                w.u32(time_ms)?;
            }
            Self::Keys { text } => w.put(text)?,
            Self::KeyUp { stroke, released } => {
                w.u32(stroke)?;
                w.u32(released)?;
            }
            Self::SendEarly { stroke, send, rule } => {
                w.u32(stroke)?;
                w.u8(u8::from(send))?;
                match rule {
                    FirstUp::Unknown => {}
                    FirstUp::No => w.u8(0)?,
                    FirstUp::Except(keys) => {
                        w.u8(1)?;
                        w.u32(keys)?;
                    }
                }
            }
            Self::Options {
                spaces_after,
                start_attached,
                start_capitalized,
            } => {
                w.u8(u8::from(spaces_after)
                    | u8::from(start_attached) << 1
                    | u8::from(start_capitalized) << 2)?;
            }
            Self::PartBegin {
                part,
                size,
                crc,
                version,
            } => {
                w.u8(part as u8)?;
                w.u32(size)?;
                w.u32(crc)?;
                w.u32(version)?;
            }
            Self::PartChunk { part, offset, data } => {
                w.u8(part as u8)?;
                w.u32(offset)?;
                w.put(data)?;
            }
            Self::PartCommit { part } | Self::PartAbort { part } => w.u8(part as u8)?,
            Self::OffloadAnswer { for_seq, text } => {
                w.u16(for_seq)?;
                w.put(text)?;
            }
            Self::RaceAnswer {
                id,
                blob_id,
                reading,
            } => {
                w.u16(id)?;
                w.u64(blob_id)?;
                w.u8(u8::from(reading.is_some()))?;
                w.put(reading.unwrap_or(&[]))?;
            }
            Self::DictRequest { report } | Self::DictReply { report } => {
                if report.len() != crate::tagteam::REPORT_LEN {
                    return Err(Error::TooLong);
                }
                w.put(report)?;
            }
            Self::HelloReply {
                caps,
                slot,
                blob_id,
                dict_version,
                fw,
            } => {
                w.u32(caps)?;
                w.u8(slot)?;
                w.u64(blob_id)?;
                w.u32(dict_version)?;
                w.short(fw)?;
            }
            Self::Output {
                stroke_seq,
                backspaces,
                text,
            } => {
                w.u16(stroke_seq)?;
                w.u16(backspaces)?;
                w.u16(u16::try_from(text.len()).map_err(|_| Error::TooLong)?)?;
                w.put(text)?;
            }
            Self::Command {
                stroke_seq,
                kind,
                text,
            } => {
                w.u16(stroke_seq)?;
                w.u8(kind as u8)?;
                w.put(text)?;
            }
            Self::Status {
                state,
                slot,
                detail,
                uptime_ms,
            } => {
                w.u8(state as u8)?;
                w.u8(slot)?;
                w.u16(detail)?;
                w.u32(uptime_ms)?;
            }
            Self::SolverOffload {
                stroke_seq,
                lane,
                outline,
                context,
            } => {
                w.u16(stroke_seq)?;
                w.u8(u8::from(lane))?;
                w.short(outline)?;
                w.put(context)?;
            }
        }
        let len = (w.at - HEADER_LEN) as u16;
        frame[0] = MAGIC;
        frame[1] = LINK_VERSION;
        frame[2] = self.kind();
        frame[3] = header.flags;
        frame[4..6].copy_from_slice(&header.seq.to_le_bytes());
        frame[6..8].copy_from_slice(&header.ack.to_le_bytes());
        frame[8..10].copy_from_slice(&len.to_le_bytes());
        let crc = crc32(&frame[..FRAME_LEN - 4]);
        frame[FRAME_LEN - 4..].copy_from_slice(&crc.to_le_bytes());
        Ok(())
    }
}

/// Read a frame. The message borrows from `frame`.
pub fn decode(frame: &[u8; FRAME_LEN]) -> Result<(Header, Message<'_>), Error> {
    if frame[0] != MAGIC {
        return Err(Error::NoFrame);
    }
    if frame[1] != LINK_VERSION {
        return Err(Error::Version(frame[1]));
    }
    let crc = u32::from_le_bytes([
        frame[FRAME_LEN - 4],
        frame[FRAME_LEN - 3],
        frame[FRAME_LEN - 2],
        frame[FRAME_LEN - 1],
    ]);
    if crc32(&frame[..FRAME_LEN - 4]) != crc {
        return Err(Error::Crc);
    }
    let len = u16::from_le_bytes([frame[8], frame[9]]) as usize;
    if len > MAX_PAYLOAD {
        return Err(Error::Length);
    }
    let header = Header {
        flags: frame[3],
        seq: u16::from_le_bytes([frame[4], frame[5]]),
        ack: u16::from_le_bytes([frame[6], frame[7]]),
    };
    let mut r = R {
        b: &frame[HEADER_LEN..HEADER_LEN + len],
        at: 0,
    };
    let message = match frame[2] {
        kind::IDLE => Message::Idle,
        kind::RESET_CONTEXT => Message::ResetContext,
        kind::HEARTBEAT => Message::Heartbeat {
            uptime_ms: r.u32()?,
        },
        kind::ACK => Message::Ack {
            of_seq: r.u16()?,
            code: r.u8()?,
        },
        kind::HOST => Message::Host { caps: r.u32()? },
        kind::HELLO => Message::Hello {
            caps: r.u32()?,
            fw: r.short()?,
        },
        kind::STROKE => {
            let bits = r.u32()?;
            let repeat = r.u8()?;
            if repeat > self::repeat::AGAIN {
                return Err(Error::Malformed);
            }
            Message::Stroke {
                bits,
                repeat,
                time_ms: r.u32()?,
            }
        }
        kind::KEYS => Message::Keys { text: r.rest() },
        kind::KEY_UP => Message::KeyUp {
            stroke: r.u32()?,
            released: r.u32()?,
        },
        kind::SEND_EARLY => Message::SendEarly {
            stroke: r.u32()?,
            send: r.u8()? != 0,
            rule: if r.end().is_ok() {
                FirstUp::Unknown
            } else {
                match r.u8()? {
                    0 => FirstUp::No,
                    1 => FirstUp::Except(r.u32()?),
                    _ => return Err(Error::Malformed),
                }
            },
        },
        kind::OPTIONS => {
            let f = r.u8()?;
            if f & !0b111 != 0 {
                return Err(Error::Malformed);
            }
            Message::Options {
                spaces_after: f & 1 != 0,
                start_attached: f & 2 != 0,
                start_capitalized: f & 4 != 0,
            }
        }
        kind::PART_BEGIN => Message::PartBegin {
            part: r.part()?,
            size: r.u32()?,
            crc: r.u32()?,
            version: r.u32()?,
        },
        kind::PART_CHUNK => Message::PartChunk {
            part: r.part()?,
            offset: r.u32()?,
            data: r.rest(),
        },
        kind::PART_COMMIT => Message::PartCommit { part: r.part()? },
        kind::PART_ABORT => Message::PartAbort { part: r.part()? },
        kind::OFFLOAD_ANSWER => Message::OffloadAnswer {
            for_seq: r.u16()?,
            text: r.rest(),
        },
        kind::RACE_ANSWER => {
            let id = r.u16()?;
            let blob_id = r.u64()?;
            let has = r.u8()?;
            let text = r.rest();
            if has > 1 || (has == 0 && !text.is_empty()) {
                return Err(Error::Malformed);
            }
            Message::RaceAnswer {
                id,
                blob_id,
                reading: (has == 1).then_some(text),
            }
        }
        kind::DICT_REQUEST | kind::DICT_REPLY => {
            let report = r.rest();
            if report.len() != crate::tagteam::REPORT_LEN {
                return Err(Error::Malformed);
            }
            if frame[2] == kind::DICT_REQUEST {
                Message::DictRequest { report }
            } else {
                Message::DictReply { report }
            }
        }
        kind::HELLO_REPLY => Message::HelloReply {
            caps: r.u32()?,
            slot: r.u8()?,
            blob_id: r.u64()?,
            dict_version: r.u32()?,
            fw: r.short()?,
        },
        kind::OUTPUT => {
            let stroke_seq = r.u16()?;
            let backspaces = r.u16()?;
            let n = r.u16()? as usize;
            Message::Output {
                stroke_seq,
                backspaces,
                text: r.take(n)?,
            }
        }
        kind::COMMAND => Message::Command {
            stroke_seq: r.u16()?,
            kind: CommandKind::from_u8(r.u8()?).ok_or(Error::Malformed)?,
            text: r.rest(),
        },
        kind::STATUS => Message::Status {
            state: BrainState::from_u8(r.u8()?).ok_or(Error::Malformed)?,
            slot: r.u8()?,
            detail: r.u16()?,
            uptime_ms: r.u32()?,
        },
        kind::SOLVER_OFFLOAD => Message::SolverOffload {
            stroke_seq: r.u16()?,
            lane: match r.u8()? {
                0 => false,
                1 => true,
                _ => return Err(Error::Malformed),
            },
            outline: r.short()?,
            context: r.rest(),
        },
        _ => return Err(Error::Malformed),
    };
    r.end()?;
    // Text must be UTF-8 where it is text
    let text_ok = match message {
        Message::Output { text, .. }
        | Message::Command { text, .. }
        | Message::OffloadAnswer { text, .. }
        | Message::RaceAnswer {
            reading: Some(text),
            ..
        }
        | Message::Hello { fw: text, .. }
        | Message::HelloReply { fw: text, .. } => core::str::from_utf8(text).is_ok(),
        Message::SolverOffload {
            outline, context, ..
        } => core::str::from_utf8(outline).is_ok() && core::str::from_utf8(context).is_ok(),
        _ => true,
    };
    if !text_ok {
        return Err(Error::Malformed);
    }
    Ok((header, message))
}

/// `text` in pieces of at most `max` bytes, each cut on a character boundary (`max` at least 4).
pub fn text_pieces(text: &str, max: usize) -> impl Iterator<Item = &str> {
    let max = max.max(4);
    let mut rest = text;
    core::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let mut cut = rest.len().min(max);
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        let (piece, after) = rest.split_at(cut);
        rest = after;
        Some(piece)
    })
}

/// Sequence numbers: wrapping, skipping 0 (never a valid frame's).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Seq(u16);

impl Seq {
    pub const fn new() -> Self {
        Self(0)
    }
    /// The next number to send.
    pub const fn next(&mut self) -> u16 {
        self.0 = self.0.wrapping_add(1);
        if self.0 == 0 {
            self.0 = 1;
        }
        self.0
    }
    pub const fn last(&self) -> u16 {
        self.0
    }
}
