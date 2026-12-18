//! Updating the keyboard's radio module over the F723 link: a framed protocol, the receiving state machine (in the
//! radio module, writing the staging partition) and the sending one (in the host tool; the F723 only relays).
//!
//! ```text
//! host tool --USB vendor report 0xE7--> F723 --UART (ToRadio::Update)--> radio module (update mode)
//!   Sender                                relay                             Receiver -> Target (DFU flash)
//! ```
//!
//! Pure `no_std` logic over a `Target` (the staging flash and the bootloader's swap request), host-tested with a fake
//! flash that can lose power at any write, and a lossy, duplicating, reordering loopback.
//!
//! The protocol, one request each, every request is idempotent and answered with a `Reply` (state, result, the next
//! byte wanted):
//!
//! | op | request | does |
//! |---|---|---|
//! | `Enter` | | normal mode only: reset into update mode (no radio stack, UART and flash only); not part of the receiver |
//! | `Begin` | size, crc32, version | erase the staging area for `size` bytes (a `Begin` with the same numbers while receiving resumes: no erase, reply says where) |
//! | `Sig` | index 0/1, 32 bytes | the two halves of the Ed25519 signature |
//! | `Chunk` | offset, up to 52 bytes, crc16 | cumulative ack: the reply's `next` is the first byte not yet written |
//! | `End` | | all bytes there: check the image CRC-32 |
//! | `Activate` | | check meta (kind, rollback) and signature, ask the bootloader to swap, reset |
//! | `Abort` | | forget it, reset into normal mode |
//! | `Status` | | the current reply |
//!
//! Loss, duplication and reordering: a chunk that is not the next one expected is not written and answered with the
//! `next` still wanted (go-back-N); the sender keeps `WINDOW_BYTES` in flight and goes back to the acknowledged byte
//! after `CHUNK_TIMEOUT_MS` of no progress. Link loss with the radio still powered: the sender sends `Begin` again and
//! continues at the reply's `next`. Power loss in the radio: its RAM is gone, `Begin` erases and starts over; nothing
//! was activated, so the running image is untouched (the swap is requested only by `Activate`, after the signature).

use steno_common::crc::{Crc32, crc32};

use crate::image::{ImageMeta, Kind, META_LEN, Reject, SCAN_LEN, SIG_LEN};

/// Data bytes in one chunk: a chunk request fits a 64-byte vendor report (`vendor::cmd::UPDATE` + op + 4 + 1 + data +
/// 2) and a multiple of the 4-byte flash word.
pub const CHUNK_MAX: usize = 52;
/// The longest request body (`Chunk`).
pub const MAX_REQUEST: usize = 1 + 4 + 1 + CHUNK_MAX + 2;
pub const REPLY_LEN: usize = 8;
/// Bytes the sender keeps in flight. The radio's UART buffer must hold this (it is 512 bytes in update mode).
pub const WINDOW_BYTES: u32 = 4 * CHUNK_MAX as u32;
/// No progress for this long: send again from the acknowledged byte.
pub const CHUNK_TIMEOUT_MS: u32 = 300;
/// `Begin` erases, 85 ms a page.
pub const BEGIN_TIMEOUT_MS: u32 = 30_000;
/// `End` reads the whole image, `Activate` hashes and verifies it.
pub const VERIFY_TIMEOUT_MS: u32 = 20_000;
/// Sender: attempts at one thing before it gives up.
pub const MAX_RETRIES: u8 = 20;
/// Receiver: this long without a request, update mode ends (the module resets back to normal).
pub const IDLE_RESET_MS: u32 = 60_000;

/// CRC-16/CCITT-FALSE of a chunk's data.
pub fn crc16(data: &[u8]) -> u16 {
    let mut c = 0xFFFFu16;
    for &b in data {
        c ^= u16::from(b) << 8;
        for _ in 0..8 {
            c = if c & 0x8000 != 0 {
                (c << 1) ^ 0x1021
            } else {
                c << 1
            };
        }
    }
    c
}

pub mod op {
    pub const ENTER: u8 = 0;
    pub const BEGIN: u8 = 1;
    pub const SIG: u8 = 2;
    pub const CHUNK: u8 = 3;
    pub const END: u8 = 4;
    pub const ACTIVATE: u8 = 5;
    pub const ABORT: u8 = 6;
    pub const STATUS: u8 = 7;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Enter,
    Begin {
        size: u32,
        crc: u32,
        version: u32,
    },
    Sig {
        index: u8,
        bytes: [u8; 32],
    },
    Chunk {
        offset: u32,
        len: u8,
        data: [u8; CHUNK_MAX],
        crc: u16,
    },
    End,
    Activate,
    Abort,
    Status,
}

impl Request {
    pub fn op(&self) -> u8 {
        match self {
            Self::Enter => op::ENTER,
            Self::Begin { .. } => op::BEGIN,
            Self::Sig { .. } => op::SIG,
            Self::Chunk { .. } => op::CHUNK,
            Self::End => op::END,
            Self::Activate => op::ACTIVATE,
            Self::Abort => op::ABORT,
            Self::Status => op::STATUS,
        }
    }

    /// A chunk with its CRC; `data` is at most `CHUNK_MAX` bytes.
    pub fn chunk(offset: u32, data: &[u8]) -> Self {
        let mut d = [0; CHUNK_MAX];
        d[..data.len()].copy_from_slice(data);
        Self::Chunk {
            offset,
            len: data.len() as u8,
            data: d,
            crc: crc16(data),
        }
    }

    /// Writes `[op][fields]` into `out` (at least `MAX_REQUEST`); returns the length.
    pub fn encode(&self, out: &mut [u8]) -> usize {
        out[0] = self.op();
        match *self {
            Self::Begin { size, crc, version } => {
                out[1..5].copy_from_slice(&size.to_le_bytes());
                out[5..9].copy_from_slice(&crc.to_le_bytes());
                out[9..13].copy_from_slice(&version.to_le_bytes());
                13
            }
            Self::Sig { index, bytes } => {
                out[1] = index;
                out[2..34].copy_from_slice(&bytes);
                34
            }
            Self::Chunk {
                offset,
                len,
                data,
                crc,
            } => {
                let n = len as usize;
                out[1..5].copy_from_slice(&offset.to_le_bytes());
                out[5] = len;
                out[6..6 + n].copy_from_slice(&data[..n]);
                out[6 + n..8 + n].copy_from_slice(&crc.to_le_bytes());
                8 + n
            }
            _ => 1,
        }
    }

    /// How long the request that starts `b` is (they are not length-prefixed; a vendor report is zero padded).
    pub fn wire_len(b: &[u8]) -> Option<usize> {
        Some(match *b.first()? {
            op::ENTER | op::END | op::ACTIVATE | op::ABORT | op::STATUS => 1,
            op::BEGIN => 13,
            op::SIG => 34,
            op::CHUNK => 8 + usize::from(*b.get(5)?),
            _ => return None,
        })
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        let u32_at = |i: usize| Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
        Some(match (*b.first()?, b.len()) {
            (op::ENTER, 1) => Self::Enter,
            (op::BEGIN, 13) => Self::Begin {
                size: u32_at(1)?,
                crc: u32_at(5)?,
                version: u32_at(9)?,
            },
            (op::SIG, 34) => Self::Sig {
                index: b[1],
                bytes: b[2..34].try_into().ok()?,
            },
            (op::CHUNK, n) if n >= 8 => {
                let len = b[5] as usize;
                if len > CHUNK_MAX || n != 8 + len {
                    return None;
                }
                let mut data = [0; CHUNK_MAX];
                data[..len].copy_from_slice(&b[6..6 + len]);
                Self::Chunk {
                    offset: u32_at(1)?,
                    len: len as u8,
                    data,
                    crc: u16::from_le_bytes([b[6 + len], b[7 + len]]),
                }
            }
            (op::END, 1) => Self::End,
            (op::ACTIVATE, 1) => Self::Activate,
            (op::ABORT, 1) => Self::Abort,
            (op::STATUS, 1) => Self::Status,
            _ => return None,
        })
    }
}

/// What the receiver is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum RxState {
    /// Waiting for `Begin`.
    #[default]
    Idle = 0,
    Receiving = 1,
    /// Every byte arrived and the CRC-32 matched.
    Complete = 2,
    /// Signature good, swap requested; the module resets.
    Activated = 3,
}

impl RxState {
    pub const fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::Idle,
            1 => Self::Receiving,
            2 => Self::Complete,
            3 => Self::Activated,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Code {
    Ok = 0,
    BadArg = 1,
    BadState = 2,
    ChunkCrc = 3,
    ImageCrc = 4,
    BadSignature = 5,
    Rollback = 6,
    WrongKind = 7,
    NoMeta = 8,
    TooBig = 9,
    Flash = 10,
    /// The radio module is not in update mode (it answers only `Enter`).
    NotInUpdateMode = 11,
}

impl Code {
    pub const fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::Ok,
            1 => Self::BadArg,
            2 => Self::BadState,
            3 => Self::ChunkCrc,
            4 => Self::ImageCrc,
            5 => Self::BadSignature,
            6 => Self::Rollback,
            7 => Self::WrongKind,
            8 => Self::NoMeta,
            9 => Self::TooBig,
            10 => Self::Flash,
            11 => Self::NotInUpdateMode,
            _ => return None,
        })
    }

    pub const fn text(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::BadArg => "bad argument",
            Self::BadState => "not expected now",
            Self::ChunkCrc => "chunk CRC mismatch",
            Self::ImageCrc => "image CRC mismatch",
            Self::BadSignature => "signature does not verify",
            Self::Rollback => "image is older than the running firmware",
            Self::WrongKind => "image is for the other device",
            Self::NoMeta => "image carries no version header",
            Self::TooBig => "image does not fit",
            Self::Flash => "flash write failed",
            Self::NotInUpdateMode => "radio module is not in update mode",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply {
    /// The op this answers.
    pub op: u8,
    pub state: RxState,
    pub code: Code,
    /// The first byte not yet written.
    pub next: u32,
}

impl Reply {
    pub fn encode(&self) -> [u8; REPLY_LEN] {
        let n = self.next.to_le_bytes();
        [
            self.op,
            self.state as u8,
            self.code as u8,
            n[0],
            n[1],
            n[2],
            n[3],
            0,
        ]
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        let b: &[u8; REPLY_LEN] = b.get(..REPLY_LEN)?.try_into().ok()?;
        Some(Self {
            op: b[0],
            state: RxState::from_u8(b[1])?,
            code: Code::from_u8(b[2])?,
            next: u32::from_le_bytes([b[3], b[4], b[5], b[6]]),
        })
    }
}

// ---- receiver ------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivateError {
    BadSignature,
    Fault,
}

/// The staging flash and the bootloader's swap request, behind the firmware's flash driver (or a fake).
pub trait Target {
    /// Erases the staging area for `len` bytes (rounded up to pages).
    fn erase(&mut self, len: u32) -> Result<(), Fault>;
    /// `offset` and `data.len()` are multiples of 4.
    fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), Fault>;
    fn read(&mut self, offset: u32, out: &mut [u8]) -> Result<(), Fault>;
    /// Verifies the signature over the first `len` bytes (Ed25519 over their SHA-512) and, only if it holds, asks the
    /// bootloader to swap at the next reset. The one flash write that decides.
    fn activate(&mut self, len: u32, sig: &[u8; SIG_LEN]) -> Result<(), ActivateError>;
}

/// What the firmware does after sending the reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    /// Reset the module (into the bootloader's swap after `Activate`, into normal mode after `Abort` or a timeout).
    Reset,
}

#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// What this device is.
    pub kind: Kind,
    /// The running image's meta (its release counter).
    pub current: Option<ImageMeta>,
    /// Staging capacity in bytes.
    pub capacity: u32,
}

pub struct Receiver<T: Target> {
    target: T,
    cfg: Config,
    state: RxState,
    size: u32,
    crc: u32,
    version: u32,
    next: u32,
    sig: [u8; SIG_LEN],
    sig_have: u8,
    last_ms: u32,
}

impl<T: Target> Receiver<T> {
    pub fn new(target: T, cfg: Config, now_ms: u32) -> Self {
        Self {
            target,
            cfg,
            state: RxState::Idle,
            size: 0,
            crc: 0,
            version: 0,
            next: 0,
            sig: [0; SIG_LEN],
            sig_have: 0,
            last_ms: now_ms,
        }
    }

    pub fn state(&self) -> RxState {
        self.state
    }

    pub fn target(&mut self) -> &mut T {
        &mut self.target
    }

    fn reply(&self, op: u8, code: Code) -> Reply {
        Reply {
            op,
            state: self.state,
            code,
            next: if self.state == RxState::Idle {
                0
            } else {
                self.next
            },
        }
    }

    /// No request for `IDLE_RESET_MS`: reset back to normal mode.
    pub fn tick(&mut self, now_ms: u32) -> Action {
        if self.state != RxState::Activated && now_ms.wrapping_sub(self.last_ms) >= IDLE_RESET_MS {
            Action::Reset
        } else {
            Action::None
        }
    }

    pub fn handle(&mut self, now_ms: u32, req: &Request) -> (Reply, Action) {
        self.last_ms = now_ms;
        let op = req.op();
        let (code, action) = match *req {
            Request::Enter | Request::Status => (Code::Ok, Action::None),
            Request::Abort => {
                self.state = RxState::Idle;
                (Code::Ok, Action::Reset)
            }
            Request::Begin { size, crc, version } => (self.begin(size, crc, version), Action::None),
            Request::Sig { index, bytes } => (self.sig(index, &bytes), Action::None),
            Request::Chunk {
                offset,
                len,
                data,
                crc,
            } => (self.chunk(offset, &data[..len as usize], crc), Action::None),
            Request::End => (self.end(), Action::None),
            Request::Activate => {
                let c = self.activate();
                (
                    c,
                    if c == Code::Ok {
                        Action::Reset
                    } else {
                        Action::None
                    },
                )
            }
        };
        (self.reply(op, code), action)
    }

    fn begin(&mut self, size: u32, crc: u32, version: u32) -> Code {
        if self.state == RxState::Activated {
            return Code::BadState;
        }
        if size == 0 || size % 4 != 0 {
            return Code::BadArg;
        }
        if size > self.cfg.capacity {
            return Code::TooBig;
        }
        if self.cfg.current.is_some_and(|c| version < c.version) {
            return Code::Rollback;
        }
        let same = (size, crc, version) == (self.size, self.crc, self.version);
        if same && matches!(self.state, RxState::Receiving | RxState::Complete) {
            return Code::Ok; // resume: where it stands is in the reply
        }
        // a new image: forget everything, then erase
        self.state = RxState::Idle;
        self.sig_have = 0;
        self.next = 0;
        if self.target.erase(size).is_err() {
            return Code::Flash;
        }
        (self.size, self.crc, self.version) = (size, crc, version);
        self.state = RxState::Receiving;
        Code::Ok
    }

    fn sig(&mut self, index: u8, bytes: &[u8; 32]) -> Code {
        if !matches!(self.state, RxState::Receiving | RxState::Complete) {
            return Code::BadState;
        }
        if index > 1 {
            return Code::BadArg;
        }
        let at = index as usize * 32;
        self.sig[at..at + 32].copy_from_slice(bytes);
        self.sig_have |= 1 << index;
        Code::Ok
    }

    fn chunk(&mut self, offset: u32, data: &[u8], crc: u16) -> Code {
        if !matches!(self.state, RxState::Receiving | RxState::Complete) {
            return Code::BadState;
        }
        let len = data.len() as u32;
        if data.is_empty()
            || offset % 4 != 0
            || len % 4 != 0
            || offset.checked_add(len).is_none_or(|e| e > self.size)
        {
            return Code::BadArg;
        }
        if crc16(data) != crc {
            return Code::ChunkCrc;
        }
        // duplicate (already written) or ahead of what is wanted (a gap): not written, the reply says what is next
        if offset != self.next {
            return Code::Ok;
        }
        if self.target.write(offset, data).is_err() {
            return Code::Flash;
        }
        self.next += len;
        Code::Ok
    }

    fn end(&mut self) -> Code {
        match self.state {
            RxState::Complete => return Code::Ok,
            RxState::Receiving if self.next == self.size => {}
            _ => return Code::BadState,
        }
        let mut crc = Crc32::new();
        let mut buf = [0u8; 128];
        let mut at = 0;
        while at < self.size {
            let n = (self.size - at).min(buf.len() as u32) as usize;
            if self.target.read(at, &mut buf[..n]).is_err() {
                return Code::Flash;
            }
            crc.update(&buf[..n]);
            at += n as u32;
        }
        if crc.finish() != self.crc {
            // what is in the staging area is not what was announced: start over with `Begin`
            self.state = RxState::Idle;
            return Code::ImageCrc;
        }
        self.state = RxState::Complete;
        Code::Ok
    }

    fn activate(&mut self) -> Code {
        if self.state != RxState::Complete || self.sig_have != 0b11 {
            return Code::BadState;
        }
        let mut head = [0u8; SCAN_LEN + META_LEN];
        let n = (self.size as usize).min(head.len());
        if self.target.read(0, &mut head[..n]).is_err() {
            return Code::Flash;
        }
        let Some(meta) = ImageMeta::find(&head[..n]) else {
            return Code::NoMeta;
        };
        if let Err(r) = meta.accept(self.cfg.current, self.cfg.kind) {
            return match r {
                Reject::NoMeta => Code::NoMeta,
                Reject::WrongKind => Code::WrongKind,
                Reject::Rollback => Code::Rollback,
            };
        }
        // the announced version is what `Begin` was checked with; the signed one must agree
        if meta.version != self.version {
            return Code::BadArg;
        }
        match self.target.activate(self.size, &self.sig) {
            Ok(()) => {
                self.state = RxState::Activated;
                Code::Ok
            }
            Err(ActivateError::BadSignature) => {
                self.state = RxState::Idle;
                Code::BadSignature
            }
            Err(ActivateError::Fault) => Code::Flash,
        }
    }
}

// ---- sender --------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    /// The receiver refused with this code.
    Rejected(Code),
    /// No answer, `MAX_RETRIES` times.
    Timeout,
    /// The image has no version header, or is not a whole number of words.
    BadImage(Reject),
    NotWholeWords,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Send this now; its reply goes to `on_reply`.
    Send(Request),
    /// Nothing to send until a reply or `ms` more milliseconds.
    Wait,
    Done,
    Failed(Fail),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Begin,
    SigA,
    SigB,
    Data,
    End,
    Activate,
    Done,
}

/// Sends an image (`fw`: the padded firmware bytes, `sig`: its signature) to a `Receiver`.
pub struct Sender<'a> {
    fw: &'a [u8],
    sig: [u8; SIG_LEN],
    crc: u32,
    version: u32,
    phase: Phase,
    /// The receiver has everything below this.
    acked: u32,
    /// Chunks have been sent up to here.
    sent: u32,
    awaiting: bool,
    last_ms: u32,
    retries: u8,
    failed: Option<Fail>,
}

impl<'a> Sender<'a> {
    pub fn new(fw: &'a [u8], sig: [u8; SIG_LEN]) -> Result<Self, Fail> {
        if fw.is_empty() || fw.len() % 4 != 0 {
            return Err(Fail::NotWholeWords);
        }
        let meta = ImageMeta::find(fw).ok_or(Fail::BadImage(Reject::NoMeta))?;
        Ok(Self {
            fw,
            sig,
            crc: crc32(fw),
            version: meta.version,
            phase: Phase::Begin,
            acked: 0,
            sent: 0,
            awaiting: false,
            last_ms: 0,
            retries: 0,
            failed: None,
        })
    }

    /// Bytes the receiver has confirmed.
    pub fn acked(&self) -> u32 {
        self.acked
    }

    pub fn total(&self) -> u32 {
        self.fw.len() as u32
    }

    fn timeout(&self) -> u32 {
        match self.phase {
            Phase::Begin => BEGIN_TIMEOUT_MS,
            Phase::End | Phase::Activate => VERIFY_TIMEOUT_MS,
            _ => CHUNK_TIMEOUT_MS,
        }
    }

    fn handshake(&self) -> Request {
        match self.phase {
            Phase::Begin => Request::Begin {
                size: self.total(),
                crc: self.crc,
                version: self.version,
            },
            Phase::SigA => Request::Sig {
                index: 0,
                bytes: self.sig[..32].try_into().unwrap(),
            },
            Phase::SigB => Request::Sig {
                index: 1,
                bytes: self.sig[32..].try_into().unwrap(),
            },
            Phase::End => Request::End,
            _ => Request::Activate,
        }
    }

    /// What to do now. Call it again after every reply and at least every few milliseconds.
    pub fn poll(&mut self, now_ms: u32) -> Step {
        if let Some(f) = self.failed {
            return Step::Failed(f);
        }
        if self.phase == Phase::Done {
            return Step::Done;
        }
        let timed_out = now_ms.wrapping_sub(self.last_ms) >= self.timeout();
        if self.phase == Phase::Data {
            if timed_out && self.sent > self.acked {
                // go back to what the receiver has
                self.sent = self.acked;
                self.retries += 1;
                self.last_ms = now_ms;
            }
            if self.retries > MAX_RETRIES {
                return self.fail(Fail::Timeout);
            }
            if self.sent < self.total() && self.sent - self.acked < WINDOW_BYTES {
                let end = (self.sent + CHUNK_MAX as u32).min(self.total());
                let req = Request::chunk(self.sent, &self.fw[self.sent as usize..end as usize]);
                if self.sent == self.acked {
                    self.last_ms = now_ms;
                }
                self.sent = end;
                return Step::Send(req);
            }
            return Step::Wait;
        }
        if self.awaiting && !timed_out {
            return Step::Wait;
        }
        if self.awaiting {
            self.retries += 1;
            if self.retries > MAX_RETRIES {
                return self.fail(Fail::Timeout);
            }
        }
        self.awaiting = true;
        self.last_ms = now_ms;
        Step::Send(self.handshake())
    }

    fn fail(&mut self, f: Fail) -> Step {
        self.failed = Some(f);
        Step::Failed(f)
    }

    fn advance(&mut self, to: Phase, now_ms: u32) {
        self.phase = to;
        self.awaiting = false;
        self.retries = 0;
        self.last_ms = now_ms;
    }

    pub fn on_reply(&mut self, now_ms: u32, r: &Reply) {
        if self.failed.is_some() || self.phase == Phase::Done {
            return;
        }
        match r.code {
            Code::Ok => {}
            // a damaged chunk or a chunk the receiver was not ready for: the timeout sends it again
            Code::ChunkCrc => return,
            Code::BadState
                if matches!(self.phase, Phase::Data | Phase::End) && r.state == RxState::Idle =>
            {
                // the receiver restarted (power loss): begin again
                self.advance(Phase::Begin, now_ms);
                self.acked = 0;
                self.sent = 0;
                return;
            }
            Code::BadState if self.phase == Phase::End => {
                // not all bytes there yet: carry on from what it has
                self.acked = r.next.min(self.total());
                self.sent = self.acked;
                self.advance(Phase::Data, now_ms);
                return;
            }
            Code::ImageCrc => {
                // the staging area does not hold what was sent: from the top
                self.advance(Phase::Begin, now_ms);
                self.acked = 0;
                self.sent = 0;
                self.retries = 1;
                return;
            }
            code => {
                self.failed = Some(Fail::Rejected(code));
                return;
            }
        }
        match (self.phase, r.op) {
            (Phase::Begin, op::BEGIN) => {
                // resume: the receiver says where it is
                self.acked = r.next.min(self.total());
                self.sent = self.acked;
                self.advance(Phase::SigA, now_ms);
            }
            (Phase::SigA, op::SIG) => self.advance(Phase::SigB, now_ms),
            (Phase::SigB, op::SIG) => {
                // a receiver that already has everything (resume after the last chunk) goes straight to `End`
                self.advance(
                    if self.acked == self.total() {
                        Phase::End
                    } else {
                        Phase::Data
                    },
                    now_ms,
                );
            }
            (Phase::Data, op::CHUNK) => {
                if r.next > self.acked {
                    self.acked = r.next.min(self.total());
                    self.retries = 0;
                    self.last_ms = now_ms;
                    if self.sent < self.acked {
                        self.sent = self.acked;
                    }
                }
                if self.acked == self.total() {
                    self.advance(Phase::End, now_ms);
                }
            }
            (Phase::End, op::END) => self.advance(Phase::Activate, now_ms),
            (Phase::Activate, op::ACTIVATE) => self.advance(Phase::Done, now_ms),
            _ => {} // a late answer to something earlier
        }
    }
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
    use sha2::{Digest, Sha512};

    use super::*;
    use crate::image::RELEASE;

    // ---- a signed image ---------------------------------------------------------------------------------

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    /// A firmware image of `len` bytes (a multiple of 4) with its meta after a 256-byte vector table.
    fn firmware(len: usize, version: u32, kind: Kind) -> Vec<u8> {
        let mut x = 0x1234_5678u32;
        let mut v: Vec<u8> = (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x >> 11) as u8
            })
            .collect();
        v[256..256 + META_LEN].copy_from_slice(&ImageMeta { version, kind }.encode());
        v
    }

    /// What embassy-boot verifies: plain Ed25519 over the SHA-512 of the firmware bytes.
    fn sign(sk: &SigningKey, fw: &[u8]) -> [u8; SIG_LEN] {
        sk.sign(&Sha512::digest(fw)).to_bytes()
    }

    // ---- a flash that can lose power ------------------------------------------------------------------

    struct Fake {
        mem: Vec<u8>,
        capacity: usize,
        pubkey: VerifyingKey,
        /// The write or erase (counting from 0) at which power is lost; half of a write lands.
        cut_at: Option<usize>,
        ops: usize,
        dead: bool,
        erases: usize,
        activated: u32,
    }

    impl Fake {
        fn new(capacity: usize, sk: &SigningKey) -> Self {
            Self {
                mem: vec![0x00; capacity], // not erased: a stale image
                capacity,
                pubkey: sk.verifying_key(),
                cut_at: None,
                ops: 0,
                dead: false,
                erases: 0,
                activated: 0,
            }
        }

        fn power_back(&mut self) {
            self.dead = false;
            self.cut_at = None;
        }

        /// Counts the operation; `Err` when power goes (or went).
        fn op(&mut self) -> Result<bool, Fault> {
            if self.dead {
                return Err(Fault);
            }
            let n = self.ops;
            self.ops += 1;
            Ok(self.cut_at == Some(n))
        }
    }

    impl Target for &mut Fake {
        fn erase(&mut self, len: u32) -> Result<(), Fault> {
            let cut = self.op()?;
            let pages = (len as usize).next_multiple_of(4096);
            assert!(pages <= self.capacity);
            let upto = if cut { pages / 2 } else { pages };
            self.mem[..upto].fill(0xFF);
            self.erases += 1;
            if cut {
                self.dead = true;
                return Err(Fault);
            }
            Ok(())
        }

        fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), Fault> {
            let cut = self.op()?;
            let at = offset as usize;
            assert!(at % 4 == 0 && data.len() % 4 == 0, "flash words");
            assert!(
                self.mem[at..at + data.len()].iter().all(|&b| b == 0xFF),
                "a word written twice without an erase at {at}"
            );
            let n = if cut {
                data.len() / 2 / 4 * 4
            } else {
                data.len()
            };
            self.mem[at..at + n].copy_from_slice(&data[..n]);
            if cut {
                self.dead = true;
                return Err(Fault);
            }
            Ok(())
        }

        fn read(&mut self, offset: u32, out: &mut [u8]) -> Result<(), Fault> {
            if self.dead {
                return Err(Fault);
            }
            out.copy_from_slice(&self.mem[offset as usize..offset as usize + out.len()]);
            Ok(())
        }

        fn activate(&mut self, len: u32, sig: &[u8; SIG_LEN]) -> Result<(), ActivateError> {
            let cut = self.op().map_err(|_| ActivateError::Fault)?;
            let digest = Sha512::digest(&self.mem[..len as usize]);
            let sig = Signature::from_bytes(sig);
            if self.pubkey.verify(&digest, &sig).is_err() {
                return Err(ActivateError::BadSignature);
            }
            if cut {
                self.dead = true;
                return Err(ActivateError::Fault);
            }
            self.activated += 1;
            Ok(())
        }
    }

    fn cfg(current: Option<u32>, capacity: usize) -> Config {
        Config {
            kind: Kind::Keyboard,
            current: current.map(|version| ImageMeta {
                version,
                kind: Kind::Keyboard,
            }),
            capacity: capacity as u32,
        }
    }

    // ---- a lossy network -----------------------------------------------------------------------------

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 16) as u32
        }
        fn chance(&mut self, percent: u32) -> bool {
            self.next() % 100 < percent
        }
    }

    #[derive(Clone, Copy, Default)]
    struct Net {
        loss: u32,
        dup: u32,
        /// Extra random delay up to this many ms (reordering).
        jitter: u32,
        corrupt: u32,
    }

    enum Outcome {
        Done,
        Failed(Fail),
        /// The sender gave up the simulation (the step limit).
        Stuck,
    }

    /// Runs `sender` against `rx` for at most `steps` ms.
    fn run<T: Target>(
        sender: &mut Sender<'_>,
        rx: &mut Receiver<T>,
        net: Net,
        rng: &mut Rng,
        steps: u32,
        start: u32,
    ) -> (Outcome, u32) {
        let mut to_rx: Vec<(u32, Request)> = vec![];
        let mut to_tx: Vec<(u32, Reply)> = vec![];
        let mut reset = false;
        let mut now = start;
        for _ in 0..steps {
            now += 1;
            // sender
            loop {
                match sender.poll(now) {
                    Step::Send(mut req) => {
                        if let Request::Chunk { data, len, .. } = &mut req
                            && rng.chance(net.corrupt)
                        {
                            data[(rng.next() % u32::from(*len)) as usize] ^= 0x40; // crc16 no longer matches
                        }
                        let copies = 1 + usize::from(rng.chance(net.dup));
                        for _ in 0..copies {
                            if !rng.chance(net.loss) {
                                to_rx.push((now + 1 + rng.next() % (net.jitter + 1), req));
                            }
                        }
                    }
                    Step::Wait => break,
                    Step::Done => return (Outcome::Done, now),
                    Step::Failed(f) => return (Outcome::Failed(f), now),
                }
            }
            // delivery to the receiver (in arrival order, which jitter shuffles)
            to_rx.sort_by_key(|(t, _)| *t);
            while to_rx.first().is_some_and(|(t, _)| *t <= now) {
                let (_, req) = to_rx.remove(0);
                let (reply, action) = rx.handle(now, &req);
                if action == Action::Reset {
                    reset = true;
                }
                let copies = 1 + usize::from(rng.chance(net.dup));
                for _ in 0..copies {
                    if !rng.chance(net.loss) {
                        to_tx.push((now + 1 + rng.next() % (net.jitter + 1), reply));
                    }
                }
            }
            to_tx.sort_by_key(|(t, _)| *t);
            while to_tx.first().is_some_and(|(t, _)| *t <= now) {
                let (_, reply) = to_tx.remove(0);
                sender.on_reply(now, &reply);
            }
            if reset
                && matches!(sender.poll(now), Step::Wait | Step::Done)
                && rx.state() == RxState::Activated
            {
                // the module has reset into the bootloader; the host tool sees the answer to Activate or not, and
                // the update is done either way (checked by the caller through `activated`)
                return (Outcome::Done, now);
            }
        }
        (Outcome::Stuck, now)
    }

    const FW_LEN: usize = 20 * 1024 + 8;

    fn setup() -> (SigningKey, Vec<u8>, [u8; SIG_LEN]) {
        let sk = key(7);
        let fw = firmware(FW_LEN, RELEASE + 1, Kind::Keyboard);
        let sig = sign(&sk, &fw);
        (sk, fw, sig)
    }

    // ---- tests -----------------------------------------------------------------------------------------

    #[test]
    fn happy_path_writes_the_image_once_and_activates() {
        let (sk, fw, sig) = setup();
        let mut flash = Fake::new(64 * 1024, &sk);
        let mut rx = Receiver::new(&mut flash, cfg(Some(RELEASE), 64 * 1024), 0);
        let mut tx = Sender::new(&fw, sig).unwrap();
        let (out, _) = run(&mut tx, &mut rx, Net::default(), &mut Rng(1), 30_000, 0);
        assert!(matches!(out, Outcome::Done));
        assert_eq!(rx.state(), RxState::Activated);
        drop(rx);
        assert_eq!(&flash.mem[..fw.len()], &fw[..]);
        assert_eq!(flash.activated, 1);
        assert_eq!(flash.erases, 1);
    }

    #[test]
    fn loss_duplication_reordering_and_corruption_still_deliver_the_image() {
        let (sk, fw, sig) = setup();
        for seed in 1..=12u64 {
            let net = Net {
                loss: 15,
                dup: 15,
                jitter: 6,
                corrupt: 5,
            };
            let mut flash = Fake::new(64 * 1024, &sk);
            let mut rx = Receiver::new(&mut flash, cfg(Some(RELEASE), 64 * 1024), 0);
            let mut tx = Sender::new(&fw, sig).unwrap();
            let (out, _) = run(&mut tx, &mut rx, net, &mut Rng(seed * 0x9E37), 600_000, 0);
            assert!(matches!(out, Outcome::Done), "seed {seed}");
            drop(rx);
            assert_eq!(&flash.mem[..fw.len()], &fw[..], "seed {seed}");
            assert_eq!(flash.activated, 1, "seed {seed}");
        }
    }

    #[test]
    fn a_chunk_ahead_of_the_wanted_one_is_not_written_and_a_repeat_is_not_written_twice() {
        let (sk, fw, _) = setup();
        let mut flash = Fake::new(64 * 1024, &sk);
        let mut rx = Receiver::new(&mut flash, cfg(None, 64 * 1024), 0);
        let begin = Request::Begin {
            size: fw.len() as u32,
            crc: crc32(&fw),
            version: RELEASE + 1,
        };
        assert_eq!(rx.handle(0, &begin).0.code, Code::Ok);
        let c = |i: usize| {
            Request::chunk(
                (i * CHUNK_MAX) as u32,
                &fw[i * CHUNK_MAX..(i + 1) * CHUNK_MAX],
            )
        };
        // chunk 1 before chunk 0: wanted is still 0
        let r = rx.handle(1, &c(1)).0;
        assert_eq!((r.code, r.next), (Code::Ok, 0));
        assert_eq!(rx.handle(2, &c(0)).0.next, CHUNK_MAX as u32);
        // repeat of chunk 0 (the Fake asserts a rewritten word)
        assert_eq!(rx.handle(3, &c(0)).0.next, CHUNK_MAX as u32);
        assert_eq!(rx.handle(4, &c(1)).0.next, 2 * CHUNK_MAX as u32);
    }

    #[test]
    fn a_damaged_chunk_is_refused_and_misaligned_or_oversize_ones_are_bad_arguments() {
        let (sk, fw, _) = setup();
        let mut flash = Fake::new(64 * 1024, &sk);
        let mut rx = Receiver::new(&mut flash, cfg(None, 64 * 1024), 0);
        rx.handle(
            0,
            &Request::Begin {
                size: fw.len() as u32,
                crc: crc32(&fw),
                version: RELEASE + 1,
            },
        );
        let mut bad = Request::chunk(0, &fw[..CHUNK_MAX]);
        if let Request::Chunk { data, .. } = &mut bad {
            data[3] ^= 1;
        }
        assert_eq!(rx.handle(1, &bad).0.code, Code::ChunkCrc);
        assert_eq!(
            rx.handle(2, &Request::chunk(2, &fw[..CHUNK_MAX])).0.code,
            Code::BadArg
        );
        assert_eq!(
            rx.handle(3, &Request::chunk(0, &fw[..6])).0.code,
            Code::BadArg
        );
        let last = fw.len() as u32 - 4;
        assert_eq!(
            rx.handle(4, &Request::chunk(last, &fw[..8])).0.code,
            Code::BadArg,
            "past the end"
        );
    }

    #[test]
    fn truncated_image_cannot_end_or_activate_and_a_wrong_crc_starts_over() {
        let (sk, fw, sig) = setup();
        let mut flash = Fake::new(64 * 1024, &sk);
        let mut rx = Receiver::new(&mut flash, cfg(None, 64 * 1024), 0);
        let size = fw.len() as u32;
        rx.handle(
            0,
            &Request::Begin {
                size,
                crc: crc32(&fw),
                version: RELEASE + 1,
            },
        );
        for i in 0..5 {
            rx.handle(
                1,
                &Request::chunk(
                    (i * CHUNK_MAX) as u32,
                    &fw[i * CHUNK_MAX..(i + 1) * CHUNK_MAX],
                ),
            );
        }
        let r = rx.handle(2, &Request::End).0;
        assert_eq!(
            (r.code, r.state, r.next),
            (Code::BadState, RxState::Receiving, 5 * CHUNK_MAX as u32)
        );
        for (i, half) in sig.chunks(32).enumerate() {
            rx.handle(
                3,
                &Request::Sig {
                    index: i as u8,
                    bytes: half.try_into().unwrap(),
                },
            );
        }
        assert_eq!(rx.handle(4, &Request::Activate).0.code, Code::BadState);
        drop(rx);
        assert_eq!(flash.activated, 0);

        // all bytes, but announced with the wrong CRC
        let mut flash = Fake::new(64 * 1024, &sk);
        let mut rx = Receiver::new(&mut flash, cfg(None, 64 * 1024), 0);
        rx.handle(
            0,
            &Request::Begin {
                size,
                crc: crc32(&fw) ^ 1,
                version: RELEASE + 1,
            },
        );
        for i in 0..fw.len().div_ceil(CHUNK_MAX) {
            let end = ((i + 1) * CHUNK_MAX).min(fw.len());
            rx.handle(
                1,
                &Request::chunk((i * CHUNK_MAX) as u32, &fw[i * CHUNK_MAX..end]),
            );
        }
        let r = rx.handle(2, &Request::End).0;
        assert_eq!((r.code, r.state), (Code::ImageCrc, RxState::Idle));
    }

    #[test]
    fn a_bad_signature_is_refused_and_nothing_is_activated() {
        let (sk, fw, _) = setup();
        let evil = sign(&key(99), &fw);
        let mut flash = Fake::new(64 * 1024, &sk);
        let mut rx = Receiver::new(&mut flash, cfg(None, 64 * 1024), 0);
        let mut tx = Sender::new(&fw, evil).unwrap();
        let (out, _) = run(&mut tx, &mut rx, Net::default(), &mut Rng(3), 30_000, 0);
        assert!(matches!(
            out,
            Outcome::Failed(Fail::Rejected(Code::BadSignature))
        ));
        assert_eq!(rx.state(), RxState::Idle);
        drop(rx);
        assert_eq!(flash.activated, 0);

        // one flipped bit of the image after a good signature
        let sig = sign(&sk, &fw);
        let mut tampered = fw.clone();
        tampered[1000] ^= 1;
        let mut flash = Fake::new(64 * 1024, &sk);
        let mut rx = Receiver::new(&mut flash, cfg(None, 64 * 1024), 0);
        let mut tx = Sender::new(&tampered, sig).unwrap();
        let (out, _) = run(&mut tx, &mut rx, Net::default(), &mut Rng(3), 30_000, 0);
        assert!(matches!(
            out,
            Outcome::Failed(Fail::Rejected(Code::BadSignature))
        ));
        drop(rx);
        assert_eq!(flash.activated, 0);
    }

    #[test]
    fn rollback_wrong_kind_and_too_big_are_refused() {
        let (sk, _, _) = setup();
        let newer = RELEASE + 5;
        // older than the running image: refused at Begin, before any byte moves
        let old = firmware(FW_LEN, newer - 1, Kind::Keyboard);
        let mut flash = Fake::new(64 * 1024, &sk);
        let mut rx = Receiver::new(&mut flash, cfg(Some(newer), 64 * 1024), 0);
        let mut tx = Sender::new(&old, sign(&sk, &old)).unwrap();
        let (out, _) = run(&mut tx, &mut rx, Net::default(), &mut Rng(1), 5_000, 0);
        assert!(matches!(
            out,
            Outcome::Failed(Fail::Rejected(Code::Rollback))
        ));
        drop(rx);
        assert_eq!(flash.erases, 0, "nothing was erased");

        // the same version is a re-flash
        let same = firmware(FW_LEN, newer, Kind::Keyboard);
        let mut flash = Fake::new(64 * 1024, &sk);
        let mut rx = Receiver::new(&mut flash, cfg(Some(newer), 64 * 1024), 0);
        let mut tx = Sender::new(&same, sign(&sk, &same)).unwrap();
        assert!(matches!(
            run(&mut tx, &mut rx, Net::default(), &mut Rng(1), 30_000, 0).0,
            Outcome::Done
        ));

        // an image that announces a higher version than it carries: signed meta wins, refused at Activate
        let mut flash = Fake::new(64 * 1024, &sk);
        let mut rx = Receiver::new(&mut flash, cfg(Some(newer), 64 * 1024), 0);
        let lie = firmware(FW_LEN, newer + 1, Kind::Keyboard);
        let sig = sign(&sk, &lie);
        let mut tx = Sender::new(&lie, sig).unwrap();
        tx.version = newer + 9; // what Begin says
        let (out, _) = run(&mut tx, &mut rx, Net::default(), &mut Rng(1), 30_000, 0);
        assert!(matches!(out, Outcome::Failed(Fail::Rejected(Code::BadArg))));

        // a dongle image on the keyboard
        let dongle = firmware(FW_LEN, newer, Kind::Dongle);
        let mut flash = Fake::new(64 * 1024, &sk);
        let mut rx = Receiver::new(&mut flash, cfg(Some(newer), 64 * 1024), 0);
        let mut tx = Sender::new(&dongle, sign(&sk, &dongle)).unwrap();
        let (out, _) = run(&mut tx, &mut rx, Net::default(), &mut Rng(1), 30_000, 0);
        assert!(matches!(
            out,
            Outcome::Failed(Fail::Rejected(Code::WrongKind))
        ));
        drop(rx);
        assert_eq!(flash.activated, 0);

        // does not fit
        let mut flash = Fake::new(16 * 1024, &sk);
        let mut rx = Receiver::new(&mut flash, cfg(None, 16 * 1024), 0);
        let mut tx = Sender::new(&same, sign(&sk, &same)).unwrap();
        let (out, _) = run(&mut tx, &mut rx, Net::default(), &mut Rng(1), 5_000, 0);
        assert!(matches!(out, Outcome::Failed(Fail::Rejected(Code::TooBig))));
    }

    #[test]
    fn an_image_without_a_header_is_not_sent_and_one_without_whole_words_neither() {
        let junk = vec![0x55u8; 1024];
        assert_eq!(
            Sender::new(&junk, [0; 64]).err(),
            Some(Fail::BadImage(Reject::NoMeta))
        );
        let fw = firmware(1026, 3, Kind::Keyboard);
        assert_eq!(Sender::new(&fw, [0; 64]).err(), Some(Fail::NotWholeWords));
        assert_eq!(Sender::new(&[], [0; 64]).err(), Some(Fail::NotWholeWords));
    }

    #[test]
    fn link_loss_resumes_where_the_radio_is_without_erasing_again() {
        let (sk, fw, sig) = setup();
        let mut flash = Fake::new(64 * 1024, &sk);
        let mut rx = Receiver::new(&mut flash, cfg(Some(RELEASE), 64 * 1024), 0);
        let mut tx = Sender::new(&fw, sig).unwrap();
        // run for a while, then the host tool dies mid-transfer
        let (out, now) = run(&mut tx, &mut rx, Net::default(), &mut Rng(5), 40, 0);
        assert!(matches!(out, Outcome::Stuck));
        let got = rx.target().erases;
        assert_eq!(got, 1);
        let had = tx.acked();
        assert!(had > 0 && had < tx.total());
        drop(tx);
        // a new host tool, a few seconds later
        let mut tx = Sender::new(&fw, sig).unwrap();
        let (out, _) = run(
            &mut tx,
            &mut rx,
            Net::default(),
            &mut Rng(6),
            30_000,
            now + 3_000,
        );
        assert!(matches!(out, Outcome::Done));
        drop(rx);
        assert_eq!(flash.erases, 1, "resumed, not restarted");
        assert_eq!(&flash.mem[..fw.len()], &fw[..]);
        assert_eq!(flash.activated, 1);
    }

    #[test]
    fn power_lost_in_the_radio_at_every_flash_operation_never_activates_a_bad_image_and_recovers() {
        let (sk, fw, sig) = setup();
        // how many flash operations a clean run takes
        let mut clean = Fake::new(64 * 1024, &sk);
        {
            let mut rx = Receiver::new(&mut clean, cfg(Some(RELEASE), 64 * 1024), 0);
            let mut tx = Sender::new(&fw, sig).unwrap();
            assert!(matches!(
                run(&mut tx, &mut rx, Net::default(), &mut Rng(1), 30_000, 0).0,
                Outcome::Done
            ));
        }
        let total = clean.ops;
        assert!(total > 300);
        // every operation of a run, plus a sample of the early ones twice (a second cut in the restart)
        for cut in 0..total {
            let mut flash = Fake::new(64 * 1024, &sk);
            flash.cut_at = Some(cut);
            {
                let mut rx = Receiver::new(&mut flash, cfg(Some(RELEASE), 64 * 1024), 0);
                let mut tx = Sender::new(&fw, sig).unwrap();
                run(&mut tx, &mut rx, Net::default(), &mut Rng(2), 3_000, 0);
            }
            assert!(flash.dead, "cut {cut} happened");
            assert_eq!(
                flash.activated, 0,
                "cut {cut}: nothing activated by the interrupted run"
            );
            // power back: the radio's RAM is gone, the host tool starts over
            flash.power_back();
            let ops_before = flash.ops;
            let mut rx = Receiver::new(&mut flash, cfg(Some(RELEASE), 64 * 1024), 100_000);
            let mut tx = Sender::new(&fw, sig).unwrap();
            let (out, _) = run(
                &mut tx,
                &mut rx,
                Net::default(),
                &mut Rng(3),
                30_000,
                100_000,
            );
            assert!(matches!(out, Outcome::Done), "cut {cut}: recovered");
            drop(rx);
            assert_eq!(&flash.mem[..fw.len()], &fw[..], "cut {cut}: image intact");
            assert_eq!(flash.activated, 1, "cut {cut}: activated exactly once");
            assert!(flash.ops > ops_before);
        }
    }

    #[test]
    fn a_sender_with_nobody_listening_gives_up() {
        let (_, fw, sig) = setup();
        let mut tx = Sender::new(&fw, sig).unwrap();
        let mut now = 0;
        let mut sends = 0;
        loop {
            now += 100;
            match tx.poll(now) {
                Step::Send(_) => sends += 1,
                Step::Failed(f) => {
                    assert_eq!(f, Fail::Timeout);
                    break;
                }
                _ => {}
            }
            assert!(now < 2_000_000, "never gave up");
        }
        assert!(sends > 5);
    }

    #[test]
    fn update_mode_ends_by_itself_when_the_host_goes_away() {
        let (sk, fw, _) = setup();
        let mut flash = Fake::new(64 * 1024, &sk);
        let mut rx = Receiver::new(&mut flash, cfg(None, 64 * 1024), 1_000);
        assert_eq!(rx.tick(1_000 + IDLE_RESET_MS - 1), Action::None);
        rx.handle(
            30_000,
            &Request::Begin {
                size: fw.len() as u32,
                crc: 0,
                version: 1,
            },
        );
        assert_eq!(rx.tick(30_000 + IDLE_RESET_MS - 1), Action::None);
        assert_eq!(rx.tick(30_000 + IDLE_RESET_MS), Action::Reset);
        // and Abort resets at once, forgetting the image
        let (r, a) = rx.handle(31_000, &Request::Abort);
        assert_eq!((r.state, a), (RxState::Idle, Action::Reset));
    }

    #[test]
    fn requests_and_replies_round_trip_and_garbage_is_refused() {
        let all = [
            Request::Enter,
            Request::Begin {
                size: 0x30000,
                crc: 0xDEAD_BEEF,
                version: 9,
            },
            Request::Sig {
                index: 1,
                bytes: [0xA5; 32],
            },
            Request::chunk(0x1234 * 4, &[7; CHUNK_MAX]),
            Request::chunk(8, &[1, 2, 3, 4]),
            Request::End,
            Request::Activate,
            Request::Abort,
            Request::Status,
        ];
        let mut buf = [0u8; MAX_REQUEST];
        for r in all {
            let n = r.encode(&mut buf);
            assert_eq!(Request::decode(&buf[..n]), Some(r));
            assert_eq!(Request::wire_len(&buf[..n]), Some(n), "{r:?}");
            assert!(n <= MAX_REQUEST);
            // a vendor report is zero padded: wire_len finds the end
            let mut padded = [0u8; 63];
            padded[..n].copy_from_slice(&buf[..n]);
            assert_eq!(
                Request::decode(&padded[..Request::wire_len(&padded).unwrap()]),
                Some(r)
            );
            if n > 1 {
                assert_eq!(Request::decode(&buf[..n - 1]), None, "truncated {r:?}");
            }
        }
        assert_eq!(Request::decode(&[]), None);
        assert_eq!(Request::decode(&[0xEE]), None);
        assert_eq!(
            Request::decode(&[op::CHUNK, 0, 0, 0, 0, 200, 0, 0]),
            None,
            "length over CHUNK_MAX"
        );
        let reply = Reply {
            op: op::CHUNK,
            state: RxState::Receiving,
            code: Code::ChunkCrc,
            next: 0x0003_FFFC,
        };
        assert_eq!(Reply::decode(&reply.encode()), Some(reply));
        assert_eq!(Reply::decode(&[0; 4]), None);
        assert_eq!(
            Reply::decode(&[0, 9, 0, 0, 0, 0, 0, 0]),
            None,
            "unknown state"
        );
        // a chunk request, a UART sequence number and the report command byte fit a vendor report
        assert!(1 + MAX_REQUEST <= crate::vendor::REPORT_LEN);
    }

    #[test]
    fn crc16_check_value() {
        // CRC-16/CCITT-FALSE of "123456789"
        assert_eq!(crc16(b"123456789"), 0x29B1);
    }
}
