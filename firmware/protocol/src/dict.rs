//! Board sync reports of tag-team version 3 (`docs/board-sync.md`): the brain's dictionary overlay (0x88-0x8C),
//! the board's settings fingerprint (0x8D) and strokes handed to keymux during a full dictionary push (0x8E).
//!
//! Every answer is `[0] cmd [1] status (tagteam::status) [2] brain code ([`code`]) [3] the request's id [4..]
//! fields`. The F723 relays 0x88-0x8C to the brain unchanged (link `DictRequest` / `DictReply`); the brain makes
//! the answers. 0x8D the F723 answers itself; 0x8E it sends unasked.

use crate::tagteam::{REPORT_LEN, cmd};

/// The overlay's on-flash and wire format.
pub const FORMAT: u8 = 1;
/// Strokes in an overlay outline.
pub const MAX_STROKES: usize = 10;
/// Text bytes of one overlay entry.
pub const MAX_TEXT: usize = 1024;
/// Bytes of one write batch (time and items), over all its pieces.
pub const MAX_BATCH: usize = 2048;
/// Batch bytes in one write report.
pub const WRITE_PIECE: usize = REPORT_LEN - 4;
/// Text bytes in one get answer.
pub const GET_PIECE: usize = REPORT_LEN - 15;
/// Strokes at or above this are the packed dictionary's metadata keys (`steno_engine::dict::META`): refused.
pub const META: u32 = 0xFFFF_FF00;

/// The brain's codes (`[2]` of an answer; with tag-team status `BRAIN` when not OK).
pub mod code {
    pub const OK: u8 = 0;
    /// Malformed, bad UTF-8, a stroke 0 or a metadata key.
    pub const BAD_REQUEST: u8 = 1;
    /// Does not fit even after compaction.
    pub const FULL: u8 = 2;
    pub const FLASH: u8 = 3;
    /// A clear's seq did not match.
    pub const CONFLICT: u8 = 4;
    /// No overlay region on this brain's flash.
    pub const NO_REGION: u8 = 5;
    /// A write piece without a first piece before it.
    pub const BATCH: u8 = 6;
    /// Over [`super::MAX_STROKES`], [`super::MAX_TEXT`] or [`super::MAX_BATCH`].
    pub const TOO_LONG: u8 = 7;
}

/// What an item does.
pub mod op {
    /// Outline -> text.
    pub const PUT: u8 = 1;
    /// A tombstone: the main dictionary's entry is hidden.
    pub const DELETE: u8 = 2;
    /// Drop the overlay's entry: the main dictionary's shows again.
    pub const REVERT: u8 = 3;
}

/// Who made a change.
pub mod origin {
    pub const HOST: u8 = 0;
    pub const BOARD: u8 = 1;
}

/// `[2]` of a write request.
pub mod write_flags {
    pub const FIRST: u8 = 1 << 0;
    pub const LAST: u8 = 1 << 1;
}

/// `[6]` of a list request.
pub mod filter {
    pub const ALL: u8 = 0;
    pub const HOST: u8 = 1;
    pub const BOARD: u8 = 2;
}

/// `[4]` of a get answer.
pub mod place {
    pub const NOWHERE: u8 = 0;
    pub const OVERLAY_PUT: u8 = 1;
    /// An overlay delete hides it.
    pub const OVERLAY_DELETE: u8 = 2;
    pub const MAIN: u8 = 3;
}

/// `[5]` of a status answer.
pub mod status_flags {
    pub const REGION: u8 = 1 << 0;
    pub const MAIN_LOADED: u8 = 1 << 1;
    pub const REPAIRED: u8 = 1 << 2;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    WrongCommand,
    Malformed,
    TooLong,
}

const fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

const fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// An outline: up to [`MAX_STROKES`] strokes, no allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Outline {
    strokes: [u32; MAX_STROKES],
    len: u8,
}

impl Outline {
    pub fn new(strokes: &[u32]) -> Result<Self, Error> {
        if strokes.is_empty() {
            return Err(Error::Malformed);
        }
        if strokes.len() > MAX_STROKES {
            return Err(Error::TooLong);
        }
        let mut o = Self::default();
        o.strokes[..strokes.len()].copy_from_slice(strokes);
        o.len = strokes.len() as u8;
        Ok(o)
    }

    pub fn strokes(&self) -> &[u32] {
        &self.strokes[..self.len as usize]
    }

    /// Every stroke is one a keyboard can make (not 0, not a metadata key).
    pub fn valid(&self) -> bool {
        self.strokes().iter().all(|&s| s != 0 && s < META)
    }

    fn read(b: &[u8], n: usize) -> Result<Self, Error> {
        if n == 0 {
            return Err(Error::Malformed);
        }
        if n > MAX_STROKES {
            return Err(Error::TooLong);
        }
        if b.len() < 4 * n {
            return Err(Error::Malformed);
        }
        let mut o = Self {
            len: n as u8,
            ..Self::default()
        };
        for (i, s) in o.strokes[..n].iter_mut().enumerate() {
            *s = u32_at(b, 4 * i);
        }
        Ok(o)
    }

    fn write(&self, out: &mut [u8]) {
        for (i, s) in self.strokes().iter().enumerate() {
            out[4 * i..4 * i + 4].copy_from_slice(&s.to_le_bytes());
        }
    }
}

/// One change of a write batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item<'a> {
    pub op: u8,
    pub origin: u8,
    pub outline: Outline,
    pub text: &'a [u8],
}

impl<'a> Item<'a> {
    /// Bytes it takes in a batch.
    pub const fn len(&self) -> usize {
        5 + 4 * self.outline.len as usize + self.text.len()
    }

    pub const fn is_empty(&self) -> bool {
        false
    }

    /// Append to `out`, `Err` when it does not fit.
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, Error> {
        let n = self.len();
        if n > out.len() || self.text.len() > MAX_TEXT {
            return Err(Error::TooLong);
        }
        out[0] = self.op;
        out[1] = self.origin;
        out[2] = self.outline.len;
        out[3..5].copy_from_slice(&(self.text.len() as u16).to_le_bytes());
        let s = 5 + 4 * self.outline.len as usize;
        self.outline.write(&mut out[5..s]);
        out[s..n].copy_from_slice(self.text);
        Ok(n)
    }

    /// One item from the front of `b`, checked (op, origin, lengths, UTF-8, strokes), and the bytes it took.
    #[allow(clippy::many_single_char_names)] // the record's fields, as the format names them
    pub fn decode(b: &'a [u8]) -> Result<(Self, usize), Error> {
        if b.len() < 5 {
            return Err(Error::Malformed);
        }
        let (o, origin, n, t) = (b[0], b[1], b[2] as usize, u16_at(b, 3) as usize);
        if !matches!(o, op::PUT | op::DELETE | op::REVERT) || origin > origin::BOARD {
            return Err(Error::Malformed);
        }
        if t > MAX_TEXT {
            return Err(Error::TooLong);
        }
        let outline = Outline::read(&b[5..], n)?;
        let s = 5 + 4 * n;
        let text = b.get(s..s + t).ok_or(Error::Malformed)?;
        if (o != op::PUT && t != 0) || core::str::from_utf8(text).is_err() || !outline.valid() {
            return Err(Error::Malformed);
        }
        Ok((
            Self {
                op: o,
                origin,
                outline,
                text,
            },
            s + t,
        ))
    }
}

/// A whole batch: its time and its items, each checked. `Err` on the first bad item.
pub fn batch_items(batch: &[u8]) -> Result<(u32, BatchItems<'_>), Error> {
    if batch.len() < 4 {
        return Err(Error::Malformed);
    }
    if batch.len() > MAX_BATCH {
        return Err(Error::TooLong);
    }
    let mut it = BatchItems { rest: &batch[4..] };
    // Check every item before any is used
    let mut probe = it.clone();
    for r in &mut probe {
        r?;
    }
    it.rest = &batch[4..];
    Ok((u32_at(batch, 0), it))
}

#[derive(Clone)]
pub struct BatchItems<'a> {
    rest: &'a [u8],
}

impl<'a> Iterator for BatchItems<'a> {
    type Item = Result<Item<'a>, Error>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.is_empty() {
            return None;
        }
        match Item::decode(self.rest) {
            Ok((item, n)) => {
                self.rest = &self.rest[n..];
                Some(Ok(item))
            }
            Err(e) => {
                self.rest = &[];
                Some(Err(e))
            }
        }
    }
}

/// A request from the host, decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request<'a> {
    Status {
        id: u8,
        time: u32,
    },
    Write {
        id: u8,
        flags: u8,
        piece: &'a [u8],
    },
    Get {
        id: u8,
        offset: u16,
        outline: Outline,
    },
    List {
        id: u8,
        after: u32,
        filter: u8,
    },
    Clear {
        id: u8,
        if_seq: u32,
    },
}

impl<'a> Request<'a> {
    pub const fn command(&self) -> u8 {
        match self {
            Self::Status { .. } => cmd::DICT_STATUS,
            Self::Write { .. } => cmd::DICT_WRITE,
            Self::Get { .. } => cmd::DICT_GET,
            Self::List { .. } => cmd::DICT_LIST,
            Self::Clear { .. } => cmd::DICT_CLEAR,
        }
    }

    pub const fn id(&self) -> u8 {
        match *self {
            Self::Status { id, .. }
            | Self::Write { id, .. }
            | Self::Get { id, .. }
            | Self::List { id, .. }
            | Self::Clear { id, .. } => id,
        }
    }

    pub fn encode(&self) -> Result<[u8; REPORT_LEN], Error> {
        let mut r = [0u8; REPORT_LEN];
        r[0] = self.command();
        r[1] = self.id();
        match *self {
            Self::Status { time, .. } => r[2..6].copy_from_slice(&time.to_le_bytes()),
            Self::Write { flags, piece, .. } => {
                if piece.len() > WRITE_PIECE {
                    return Err(Error::TooLong);
                }
                r[2] = flags;
                r[3] = piece.len() as u8;
                r[4..4 + piece.len()].copy_from_slice(piece);
            }
            Self::Get {
                offset, outline, ..
            } => {
                r[2..4].copy_from_slice(&offset.to_le_bytes());
                r[4] = outline.len;
                outline.write(&mut r[5..5 + 4 * outline.len as usize]);
            }
            Self::List { after, filter, .. } => {
                r[2..6].copy_from_slice(&after.to_le_bytes());
                r[6] = filter;
            }
            Self::Clear { if_seq, .. } => r[2..6].copy_from_slice(&if_seq.to_le_bytes()),
        }
        Ok(r)
    }

    pub fn decode(r: &'a [u8; REPORT_LEN]) -> Result<Self, Error> {
        let id = r[1];
        Ok(match r[0] {
            cmd::DICT_STATUS => Self::Status {
                id,
                time: u32_at(r, 2),
            },
            cmd::DICT_WRITE => {
                let n = r[3] as usize;
                if n > WRITE_PIECE || r[2] & !(write_flags::FIRST | write_flags::LAST) != 0 {
                    return Err(Error::Malformed);
                }
                Self::Write {
                    id,
                    flags: r[2],
                    piece: &r[4..4 + n],
                }
            }
            cmd::DICT_GET => {
                let n = r[4] as usize;
                // 5 + 4n must fit the report
                if n > (REPORT_LEN - 5) / 4 {
                    return Err(Error::TooLong);
                }
                Self::Get {
                    id,
                    offset: u16_at(r, 2),
                    outline: Outline::read(&r[5..], n)?,
                }
            }
            cmd::DICT_LIST => {
                if r[6] > filter::BOARD {
                    return Err(Error::Malformed);
                }
                Self::List {
                    id,
                    after: u32_at(r, 2),
                    filter: r[6],
                }
            }
            cmd::DICT_CLEAR => Self::Clear {
                id,
                if_seq: u32_at(r, 2),
            },
            _ => return Err(Error::WrongCommand),
        })
    }
}

/// The common head of an answer: `[0] cmd [1] status [2] code [3] id`. A code other than OK makes the status
/// `BRAIN` when `status` is OK.
pub const fn answer(command: u8, status: u8, code: u8, id: u8) -> [u8; REPORT_LEN] {
    let mut r = [0u8; REPORT_LEN];
    r[0] = command;
    r[1] = if status == crate::tagteam::status::OK && code != code::OK {
        crate::tagteam::status::BRAIN
    } else {
        status
    };
    r[2] = code;
    r[3] = id;
    r
}

/// The answer's head: status, code, id.
pub const fn head(r: &[u8; REPORT_LEN]) -> (u8, u8, u8) {
    (r[1], r[2], r[3])
}

/// The solver's timing on the brain since it started, in the bytes of a DictStatus answer the overlay's own fields
/// leave free (46 to 63): the F723 relays that answer whole, so the numbers reach the host without a new message.
/// A brain that does not send them leaves the bytes 0 ([`SolverStats::read`] is then `None`).
///
/// `[46]` 1 (this layout) `[47..49]` strokes the solver read `[49..51]` `[51..53]` `[53..55]` their time from the
/// stroke's frame to its answer queued, ms, at the median, 95 % and 99 % (the upper edge of the time's bucket)
/// `[55..57]` the longest `[57..59]` strokes read in more than one go ([`solver_flags`] has the rest) `[59..61]`
/// `[61..63]` a cache line fetched from the mapped lexicon in flash, and from the trie where the solver reads it,
/// in units of 10 ns (measured once at start; 0: not measured) `[63]` [`solver_flags`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct SolverStats {
    pub strokes: u16,
    pub p50_ms: u16,
    pub p95_ms: u16,
    pub p99_ms: u16,
    pub max_ms: u16,
    pub sliced: u16,
    pub flash_fetch: u16,
    pub trie_fetch: u16,
    pub flags: u8,
}

/// Bits of [`SolverStats::flags`].
pub mod solver_flags {
    /// The trie is read from RAM (a copy made at start), not from mapped flash.
    pub const TRIE_IN_RAM: u8 = 1 << 0;
    /// The solver has a lexicon.
    pub const LEXICON: u8 = 1 << 1;
    /// No lexicon, and the partition holds the start of one without its magic: a push that did not finish.
    pub const LEXICON_CUT: u8 = 1 << 2;
    /// A complete lexicon is there and this firmware cannot read it (another format).
    pub const LEXICON_UNREADABLE: u8 = 1 << 3;
    /// The lexicon in use is the older one: the newer one, in the other bank, is one this firmware cannot read.
    pub const LEXICON_OLDER: u8 = 1 << 4;
    /// The other bank holds a complete lexicon too (the one before: a push writes over it, never over the one in use).
    pub const LEXICON_SPARE: u8 = 1 << 5;
    /// The lexicon in use is in the second bank.
    pub const LEXICON_BANK1: u8 = 1 << 6;
}

impl SolverStats {
    const AT: usize = 46;
    const LAYOUT: u8 = 1;

    /// Put the numbers in a DictStatus answer's free bytes.
    pub fn write(&self, r: &mut [u8; REPORT_LEN]) {
        r[Self::AT] = Self::LAYOUT;
        for (i, v) in [
            self.strokes,
            self.p50_ms,
            self.p95_ms,
            self.p99_ms,
            self.max_ms,
            self.sliced,
            self.flash_fetch,
            self.trie_fetch,
        ]
        .into_iter()
        .enumerate()
        {
            r[Self::AT + 1 + 2 * i..Self::AT + 3 + 2 * i].copy_from_slice(&v.to_le_bytes());
        }
        r[Self::AT + 17] = self.flags;
    }

    /// The numbers of a DictStatus answer, `None` when the brain sent none.
    pub const fn read(r: &[u8; REPORT_LEN]) -> Option<Self> {
        if r[0] != cmd::DICT_STATUS || r[Self::AT] != Self::LAYOUT {
            return None;
        }
        let at = Self::AT + 1;
        Some(Self {
            strokes: u16_at(r, at),
            p50_ms: u16_at(r, at + 2),
            p95_ms: u16_at(r, at + 4),
            p99_ms: u16_at(r, at + 6),
            max_ms: u16_at(r, at + 8),
            sliced: u16_at(r, at + 10),
            flash_fetch: u16_at(r, at + 12),
            trie_fetch: u16_at(r, at + 14),
            flags: r[Self::AT + 17],
        })
    }
}

/// A page of the brain's own measurements, asked for with a DictStatus request whose byte 6 is the page's number
/// ([`Detail::request`]; 0, as every request before had it, is the overlay's status) and answered in a DictStatus
/// answer the F723 relays whole like any other: `[4]` [`Detail::MARK`] | page, `[5]` the layout (1), `[6..64]`
/// 29 values of 16 bits, each saturating. A brain from before answers the overlay's status instead ([`Detail::read`]
/// is then `None`). Which value is what: [`detail`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Detail {
    pub page: u8,
    pub values: [u16; Self::VALUES],
}

impl Detail {
    pub const VALUES: usize = 29;
    /// The high half of an answer's byte 4 (the overlay's status has its format there, a small number).
    pub const MARK: u8 = 0xD0;
    const LAYOUT: u8 = 1;

    pub const fn new(page: u8) -> Self {
        Self {
            page,
            values: [0; Self::VALUES],
        }
    }

    /// The request for `page` (1 to 15). It carries no time, so it sets nothing on the brain.
    pub const fn request(id: u8, page: u8) -> [u8; REPORT_LEN] {
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::DICT_STATUS;
        r[1] = id;
        r[6] = page;
        r
    }

    /// The page a DictStatus request asks for (0: the overlay's status).
    pub const fn asked(request: &[u8; REPORT_LEN]) -> u8 {
        if request[0] == cmd::DICT_STATUS {
            request[6] & 0x0F
        } else {
            0
        }
    }

    /// Put `value` at `at`, saturating.
    pub fn set(&mut self, at: usize, value: u64) {
        if let Some(v) = self.values.get_mut(at) {
            *v = u16::try_from(value).unwrap_or(u16::MAX);
        }
    }

    pub const fn get(&self, at: usize) -> u16 {
        self.values[at]
    }

    pub fn encode(&self, id: u8) -> [u8; REPORT_LEN] {
        let mut r = answer(cmd::DICT_STATUS, 0, code::OK, id);
        r[4] = Self::MARK | (self.page & 0x0F);
        r[5] = Self::LAYOUT;
        for (i, v) in self.values.iter().enumerate() {
            r[6 + 2 * i..8 + 2 * i].copy_from_slice(&v.to_le_bytes());
        }
        r
    }

    /// Write the values from `from` on into the answer `r` this page was read from (the F723's half of a page it
    /// relays, `detail::turn`); the rest of the answer stays as the brain made it.
    pub fn write_from(&self, from: usize, r: &mut [u8; REPORT_LEN]) {
        for (i, v) in self.values.iter().enumerate().skip(from) {
            r[6 + 2 * i..8 + 2 * i].copy_from_slice(&v.to_le_bytes());
        }
    }

    /// The page of an answer, `None` when it is not one (an older brain's overlay status, an error).
    pub fn read(r: &[u8; REPORT_LEN]) -> Option<Self> {
        if r[0] != cmd::DICT_STATUS
            || r[1] != crate::tagteam::status::OK
            || r[4] & 0xF0 != Self::MARK
            || r[5] != Self::LAYOUT
        {
            return None;
        }
        let mut d = Self::new(r[4] & 0x0F);
        for (i, v) in d.values.iter_mut().enumerate() {
            *v = u16_at(r, 6 + 2 * i);
        }
        Some(d)
    }
}

/// What the values of a [`Detail`] page are. Times of [`solver`] are means over the strokes the solver read since the
/// brain started, in tenths of a millisecond, unless they say otherwise.
pub mod detail {
    /// Page 1: where a solver stroke's time goes.
    pub mod solver {
        pub const PAGE: u8 = 1;
        /// Strokes the solver read, and of those the ones read in more than one go
        pub const STROKES: usize = 0;
        pub const MORE_GOES: usize = 1;
        /// Strokes by goes: 1, 2, 3 or 4, 5 to 8, 9 and more; and the most goes one took
        pub const GOES_1: usize = 2;
        pub const GOES_2: usize = 3;
        pub const GOES_4: usize = 4;
        pub const GOES_8: usize = 5;
        pub const GOES_MORE: usize = 6;
        pub const MAX_GOES: usize = 7;
        /// Why a first go ran out: its one question took the whole budget, or it had several
        pub const OUT_ONE_QUESTION: usize = 8;
        pub const OUT_SEVERAL: usize = 9;
        /// Strokes typed cut short (out of every go)
        pub const CUT_SHORT: usize = 10;
        /// Questions asked of the solver, and how many of them remembered readings answered
        pub const QUESTIONS: usize = 11;
        pub const REMEMBERED: usize = 12;
        /// From the stroke's frame to its answer queued; of that inside the solver; the rest of its goes (the
        /// dictionary, the engine); waiting between goes (the link served, strokes before it)
        pub const TOTAL: usize = 13;
        pub const SOLVING: usize = 14;
        pub const TRANSLATING: usize = 15;
        pub const BETWEEN: usize = 16;
        /// Strokes that waited behind another, their mean wait (tenths of a ms) and the longest (ms)
        pub const WAITED: usize = 17;
        pub const WAIT: usize = 18;
        pub const WAIT_MAX_MS: usize = 19;
        /// Per stroke: the beam's steps (looks at the clock), reads through the lexicon's page window and remaps of
        /// it in tenths, the same of the dictionary's
        pub const STEPS: usize = 20;
        pub const LEXICON_READS: usize = 21;
        pub const LEXICON_REMAPS_X10: usize = 22;
        pub const DICT_READS: usize = 23;
        pub const DICT_REMAPS_X10: usize = 24;
        /// The longest single go at a solver stroke, and the longest the brain's loop was held up for anything, ms
        pub const LONGEST_GO_MS: usize = 25;
        pub const LONGEST_LOOP_MS: usize = 26;
        /// Strokes of any kind that had been read ahead when they came (their chord's keys coming up), and of those
        /// the ones read to the end by then
        pub const READ_AHEAD: usize = 27;
        pub const READ_AHEAD_DONE: usize = 28;
    }

    /// Page 2: the link as the brain sees it, and its memory.
    pub mod link {
        pub const PAGE: u8 = 2;
        /// Transfers the F723 clocked, in thousands, and those with a frame of its in them, in thousands
        pub const DONE_K: usize = 0;
        pub const FRAMED_K: usize = 1;
        /// From a transfer's end to the slave armed again (the time the F723 clocks into nothing): mean and longest,
        /// microseconds
        pub const REARM_US: usize = 2;
        pub const REARM_MAX_US: usize = 3;
        /// From the brain's line asking (a frame waits, the slave armed) to the F723's transfer done: how many, mean
        /// and longest, microseconds
        pub const ASKED: usize = 4;
        pub const ANSWER_US: usize = 5;
        pub const ANSWER_MAX_US: usize = 6;
        /// Transfers that came while the F723's line was low at arming time (it was waited out)
        pub const WAITED_OUT: usize = 7;
        /// The solver's lists in internal RAM, and how many there are
        pub const LISTS_INTERNAL: usize = 8;
        pub const LISTS: usize = 9;
        /// Free heap once the brain had started, KB: internal RAM, PSRAM
        pub const FREE_INTERNAL_KB: usize = 10;
        pub const FREE_PSRAM_KB: usize = 11;
        /// 1: the heap is TLSF, 0: first fit
        pub const HEAP_TLSF: usize = 12;
        /// The lexicon in RAM, KB
        pub const LEXICON_RAM_KB: usize = 13;
        /// Frames the brain made again (the F723's ack did not cover them yet: every frame once at least, its ack
        /// comes with the F723's next frame)
        pub const RESENT: usize = 14;
        /// The heap's PSRAM free at the last look and the least at any look since the start, KB (a look every five
        /// minutes: a stroke's own peak between two looks is not in it). An allocation that finds no room is a panic
        pub const PSRAM_FREE_KB: usize = 15;
        pub const PSRAM_LEAST_KB: usize = 16;
    }

    /// Page 3: every go at every stroke (the solver's or not), what the engine does around the solver, and what
    /// held the brain's loop. Times in ms unless they say otherwise; counts since the brain started.
    pub mod engine {
        pub const PAGE: u8 = 3;
        /// Goes at strokes of any kind (a stroke's first, each slice of one read on), in tens, and their mean
        /// length in tenths of a millisecond
        pub const GOES_10: usize = 0;
        pub const GO: usize = 1;
        /// The longest go at any stroke and what it was made of: the solver's readings, the key groups of a
        /// reading (the outline commands), copies of the history (a mode on, a held repeat); and its kind
        /// ([`KIND_FIRST`] ...)
        pub const LONGEST: usize = 2;
        pub const LONGEST_SOLVING: usize = 3;
        pub const LONGEST_GROUPING: usize = 4;
        pub const LONGEST_COPYING: usize = 5;
        pub const LONGEST_KIND: usize = 6;
        /// The most one go spent on none of those: the dictionary, the translator, the formatter
        pub const REST_MAX: usize = 7;
        /// Key-group questions: asked, cut short by the go's budget, their time in all, the longest
        pub const GROUPS: usize = 8;
        pub const GROUPS_CUT: usize = 9;
        pub const GROUPING: usize = 10;
        pub const GROUPING_MAX: usize = 11;
        /// Copies of the history (made, put back or dropped): how many, their time in all, the longest
        pub const COPIES: usize = 12;
        pub const COPYING: usize = 13;
        pub const COPY_MAX: usize = 14;
        /// Strokes struck with a mode on (an outline or wrap mode, something armed)
        pub const MODE_STROKES: usize = 15;
        /// The longest go at a stroke read ahead
        pub const AHEAD_MAX: usize = 16;
        /// The lookup window's searches of the dictionary: how many, their goes, the longest go
        pub const SEARCHES: usize = 17;
        pub const SEARCH_GOES: usize = 18;
        pub const SEARCH_MAX: usize = 19;
        /// Goes at a command whose key groups were cut short (`{:outline:last}`)
        pub const RESUMED: usize = 20;
        /// The longest the loop was held up, by what held it: a frame that brought a stroke; work between
        /// transfers (a slice, a go ahead, a search); a dictionary overlay request or an entry saved (flash); an
        /// update's frame or its CRC pass (flash); anything else
        pub const HOLD_STROKE: usize = 21;
        pub const HOLD_WORK: usize = 22;
        pub const HOLD_OVERLAY: usize = 23;
        pub const HOLD_UPDATE: usize = 24;
        pub const HOLD_OTHER: usize = 25;
        /// Hold-ups of [`HOLD_LIMIT_MS`] and more, and which of the five was the longest (0 to 4, in that order)
        pub const HOLDS_OVER: usize = 26;
        pub const HOLD_CAUSE: usize = 27;
        /// The overlay's flash: the longest single write or erase of it
        pub const OVERLAY_FLASH_MAX: usize = 28;

        /// What counts as a hold-up worth counting, ms: the target is to stay under it.
        pub const HOLD_LIMIT_MS: u32 = 50;
        /// [`LONGEST_KIND`]: a stroke's first go, a slice of one read on, a go at a command cut short.
        pub const KIND_FIRST: u16 = 0;
        pub const KIND_SLICE: u16 = 1;
        pub const KIND_COMMAND: u16 = 2;
        /// The causes of a hold-up, as [`HOLD_CAUSE`] numbers them.
        pub const CAUSES: [&str; 5] = [
            "a frame with a stroke",
            "work between transfers",
            "the dictionary overlay",
            "an update",
            "something else",
        ];
    }

    /// Page 4: why the brain last started, and its last panic (kept across the restart, `steno_brain_core::crash`).
    pub mod start {
        pub const PAGE: u8 = 4;
        /// The chip's reset reason (ESP32-S3 `SocResetReason`; 0: not known)
        pub const RESET_REASON: usize = 0;
        /// Panics since the power came up (0: none kept), the uptime of the last in seconds, and whether this start
        /// is the one that followed it
        pub const PANICS: usize = 1;
        pub const PANIC_UPTIME_S: usize = 2;
        pub const FOLLOWED: usize = 3;
        /// The first two program counters of its backtrace, low half then high half each
        pub const PANIC_PC: usize = 4;
        /// `file.rs:line message`, two bytes a value, cut
        pub const TEXT: usize = 8;
        pub const TEXT_VALUES: usize = 21;
    }

    /// Page 6: the link's turns (who clocks when) from both chips, and what held the brain's loop by its finer
    /// causes. The brain fills values 0 to 15; the F723 writes its own into 16 to 28 as it relays the answer
    /// ([`F723_FROM`]), so one page shows a turn from both ends.
    pub mod turn {
        pub const PAGE: u8 = 6;
        /// Requests of the F723's (its line low, no clock yet) the brain's line granted
        pub const GRANTS: usize = 0;
        /// Transfers the F723 began while the slave was not armed, as far as the brain saw (its select was low
        /// when the slave was to be armed)
        pub const UNARMED: usize = 1;
        /// Times the brain put a slice of work off because its line was asking and the F723 had not clocked yet
        pub const PUT_OFF: usize = 2;
        /// The longest the loop was held up, ms, by what the engine page calls "anything else": a hello (the session
        /// starts again), keys typed by hand, a new context or keymux's settings, a frame with nothing in it, a line
        /// of the UART log, the status page and the heap's look, arming the slave (the F723 waited out)
        pub const HOLD_HELLO: usize = 3;
        pub const HOLD_KEYS: usize = 4;
        pub const HOLD_SETUP: usize = 5;
        pub const HOLD_IDLE: usize = 6;
        pub const HOLD_LOG: usize = 7;
        pub const HOLD_PAGE: usize = 8;
        pub const HOLD_ARM: usize = 9;
        /// Which cause the longest hold-up of all had ([`CAUSES`]), and the brain's uptime then, seconds
        pub const HOLD_CAUSE: usize = 10;
        pub const HOLD_AT_S: usize = 11;
        /// 1: this brain's line grants ([`crate::link::caps::READY_LINE`])
        pub const READY_LINE: usize = 12;

        /// The first value the F723 writes
        pub const F723_FROM: usize = 16;
        /// 1: the F723 clocks its own frames only on the brain's grant
        pub const F_HANDSHAKE: usize = 16;
        /// Frames of its own the F723 asked to send, the wait for the grant (mean and longest, microseconds), and
        /// those it clocked without one after [`crate::link::GRANT_MS`]
        pub const F_REQUESTS: usize = 17;
        pub const F_GRANT_US: usize = 18;
        pub const F_GRANT_MAX_US: usize = 19;
        pub const F_UNGRANTED: usize = 20;
        /// Frames clocked into a slave that was not armed and sent again at once ([`crate::link::LOST_RESEND_MS`]),
        /// and frames sent again only after the ordinary resend time (30 ms, 100 ms while the brain is busy)
        pub const F_LOST: usize = 21;
        pub const F_RESENT_SLOW: usize = 22;
        /// Frames that need an ack: how many were acknowledged, of those the ones that took [`SLOW_MS`] or more,
        /// and the longest, ms
        pub const F_ACKED: usize = 23;
        pub const F_ACK_SLOW: usize = 24;
        pub const F_ACK_MAX_MS: usize = 25;
        /// Requests relayed to the brain and answered (the status pages, the dictionary overlay): how many, those
        /// that took [`SLOW_MS`] or more, and the longest, ms
        pub const F_RELAYS: usize = 26;
        pub const F_RELAY_SLOW: usize = 27;
        pub const F_RELAY_MAX_MS: usize = 28;

        /// A round trip this long is slow: the target is to stay under it, ms.
        pub const SLOW_MS: u32 = 5;
        /// The causes of a hold-up, as [`HOLD_CAUSE`] numbers them: the engine page's first four, then the finer
        /// ones of its fifth.
        pub const CAUSES: [&str; 12] = [
            "a frame with a stroke",
            "work between transfers",
            "the dictionary overlay",
            "an update",
            "something not accounted for",
            "a hello (the session started again)",
            "keys typed by hand",
            "a new context or keymux's settings",
            "a frame with nothing in it",
            "a line of the UART log",
            "the status page and the heap's look",
            "arming the slave",
        ];
    }

    /// Page 5: the solver race with keymux (`tagteam::caps::SOLVER_RACE`).
    pub mod offload {
        pub const PAGE: u8 = 5;
        /// Questions sent to keymux
        pub const OFFLOADED: usize = 0;
        /// Of those, answered by keymux first (its reading typed) and by the brain first (its own typed)
        pub const KEYMUX_FIRST: usize = 1;
        pub const BRAIN_FIRST: usize = 2;
        /// keymux readings the brain read again in its idle time and found different: must be 0 (the first turns the
        /// race off until the brain restarts)
        pub const MISMATCHES: usize = 3;
        /// Questions keymux had not answered after `OFFLOAD_WAIT_MS`
        pub const TIMEOUTS: usize = 4;
        /// Answers from another solver blob than the brain's (not used), and questions keymux declined
        pub const REFUSED: usize = 5;
        pub const DECLINED: usize = 6;
        /// keymux readings the brain read again and found the same
        pub const VERIFIED: usize = 7;
        /// From a question queued to keymux's answer in: mean (tenths of a ms) and longest (ms)
        pub const RTT: usize = 8;
        pub const RTT_MAX_MS: usize = 9;
        /// Questions not sent: the context cut to fit reads differently, or the outline does not fit
        pub const UNSENT: usize = 10;
        /// 0 off, 1 racing, 2 racing with the short budgets (keymux answering)
        pub const RACING: usize = 11;
        /// 1: a mismatch turned the race off
        pub const DISTRUSTED: usize = 12;
        /// keymux readings used again for the same question later (a word struck again)
        pub const REUSED: usize = 13;
    }

    use super::Detail;

    /// A start page as text for a person.
    pub fn write_start(d: &Detail, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        use start as at;
        let v = |i: usize| d.get(i);
        let reason = match v(at::RESET_REASON) {
            0 => "not known",
            0x01 => "power-on, or the F723 pulled its reset line (EN)",
            0x03 | 0x0C => "a software reset: the restart after a panic or after an update",
            0x07 | 0x08 | 0x09 | 0x0B | 0x0D | 0x10 | 0x11 | 0x12 => "a watchdog",
            0x0F => "a brown-out (the supply sagged)",
            _ => "another reason",
        };
        write!(
            out,
            "the brain's last start: {reason} (reset reason {:#04x}); ",
            v(at::RESET_REASON)
        )?;
        if v(at::PANICS) == 0 {
            return out.write_str("no panic kept since the power came up\n");
        }
        let pc =
            |i: usize| u32::from(v(at::PANIC_PC + i)) | (u32::from(v(at::PANIC_PC + i + 1)) << 16);
        write!(
            out,
            "{} panic{} since the power came up, the last {} s after its start{}: ",
            v(at::PANICS),
            if v(at::PANICS) == 1 { "" } else { "s" },
            v(at::PANIC_UPTIME_S),
            if v(at::FOLLOWED) == 1 {
                " (this start followed it)"
            } else {
                " (not this start's cause)"
            }
        )?;
        for i in 0..at::TEXT_VALUES {
            for b in v(at::TEXT + i).to_le_bytes() {
                if b != 0 {
                    out.write_char(if b.is_ascii_graphic() || b == b' ' {
                        char::from(b)
                    } else {
                        '?'
                    })?;
                }
            }
        }
        writeln!(out, "; backtrace {:#010x} {:#010x}", pc(0), pc(2))
    }

    /// A turn page as text for a person.
    pub fn write_turn(d: &Detail, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        use turn as at;
        let v = |i: usize| d.get(i);
        let plus = |i: usize| if d.get(i) == u16::MAX { "+" } else { "" };
        writeln!(
            out,
            "link turns, the brain: its line {}; {}{} requests of the F723's granted, {}{} transfers begun while the \
             slave was not armed, {}{} slices of work put off for a frame that was asked for\n\
             the loop held up by what was \"anything else\", at most: {} ms by a hello, {} ms by keys typed by hand, {} ms \
             by a new context or keymux's settings, {} ms by a frame with nothing in it, {} ms by a line of the UART \
             log, {} ms by the status page and the heap's look, {} ms arming the slave; the longest hold-up of all was \
             {}, {} s after the brain started",
            if v(at::READY_LINE) == 1 {
                "grants (the F723 clocks its frames only into an armed slave)"
            } else {
                "does not grant"
            },
            v(at::GRANTS),
            plus(at::GRANTS),
            v(at::UNARMED),
            plus(at::UNARMED),
            v(at::PUT_OFF),
            plus(at::PUT_OFF),
            v(at::HOLD_HELLO),
            v(at::HOLD_KEYS),
            v(at::HOLD_SETUP),
            v(at::HOLD_IDLE),
            v(at::HOLD_LOG),
            v(at::HOLD_PAGE),
            v(at::HOLD_ARM),
            at::CAUSES
                .get(usize::from(v(at::HOLD_CAUSE)))
                .copied()
                .unwrap_or("unknown"),
            v(at::HOLD_AT_S),
        )?;
        writeln!(
            out,
            "link turns, the F723: {}; {}{} frames of its own asked for, granted {} us later on average, {}{} us at \
             most, {}{} clocked without a grant; {}{} frames lost to a slave that was not armed and sent again at \
             once, {}{} sent again only after the resend time (30 or 100 ms); {}{} frames acknowledged, {}{} of them in \
             {} ms or more, the longest {} ms; {}{} requests relayed to the brain and answered, {}{} of them in {} ms \
             or more, the longest {} ms",
            if v(at::F_HANDSHAKE) == 1 {
                "it waits for the brain's grant"
            } else {
                "it clocks when it has something (no grant agreed)"
            },
            v(at::F_REQUESTS),
            plus(at::F_REQUESTS),
            v(at::F_GRANT_US),
            v(at::F_GRANT_MAX_US),
            plus(at::F_GRANT_MAX_US),
            v(at::F_UNGRANTED),
            plus(at::F_UNGRANTED),
            v(at::F_LOST),
            plus(at::F_LOST),
            v(at::F_RESENT_SLOW),
            plus(at::F_RESENT_SLOW),
            v(at::F_ACKED),
            plus(at::F_ACKED),
            v(at::F_ACK_SLOW),
            plus(at::F_ACK_SLOW),
            at::SLOW_MS,
            v(at::F_ACK_MAX_MS),
            v(at::F_RELAYS),
            plus(at::F_RELAYS),
            v(at::F_RELAY_SLOW),
            plus(at::F_RELAY_SLOW),
            at::SLOW_MS,
            v(at::F_RELAY_MAX_MS),
        )
    }

    /// An engine page as text for a person.
    pub fn write_engine(d: &Detail, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        use engine as at;
        let v = |i: usize| d.get(i);
        let ms = |i: usize| Tenths(d.get(i));
        let plus = |i: usize| if d.get(i) == u16::MAX { "+" } else { "" };
        if v(at::GOES_10) == 0 && v(at::LONGEST) == 0 && v(at::HOLD_OTHER) == 0 {
            return out.write_str("engine: no stroke yet\n");
        }
        write!(
            out,
            "engine, every go at every stroke: about {}0{} goes of {} on average; the longest {} ms ({}) = {} ms the \
             solver's readings + {} ms key groups + {} ms copies of the history + the rest; the most one go spent on \
             that rest (dictionary, translator, formatter) {} ms\n\
             key groups of a reading (outline commands): asked {} times, {} cut short and gone on with, {} ms in all, \
             {} ms the longest; {} goes at a command cut short. Copies of the history (a mode on, a held repeat): {}{}, \
             {}{} ms in all, {} ms the longest; {}{} strokes struck with a mode on\n\
             the longest go at a stroke read ahead {} ms; the lookup window searched the dictionary {} times in {} goes, \
             the longest {} ms\n\
             the loop held up, at most: {} ms by a frame with a stroke, {} ms by work between transfers, {} ms by the \
             dictionary overlay (its longest flash write or erase {} ms), {} ms by an update, {} ms by anything else; \
             {}{} hold-ups of {} ms or more; the longest was {}\n",
            v(at::GOES_10),
            plus(at::GOES_10),
            ms(at::GO),
            v(at::LONGEST),
            match v(at::LONGEST_KIND) {
                at::KIND_FIRST => "a stroke's first go",
                at::KIND_SLICE => "a slice of a stroke read on",
                _ => "a command gone on with",
            },
            v(at::LONGEST_SOLVING),
            v(at::LONGEST_GROUPING),
            v(at::LONGEST_COPYING),
            v(at::REST_MAX),
            v(at::GROUPS),
            v(at::GROUPS_CUT),
            v(at::GROUPING),
            v(at::GROUPING_MAX),
            v(at::RESUMED),
            v(at::COPIES),
            plus(at::COPIES),
            v(at::COPYING),
            plus(at::COPYING),
            v(at::COPY_MAX),
            v(at::MODE_STROKES),
            plus(at::MODE_STROKES),
            v(at::AHEAD_MAX),
            v(at::SEARCHES),
            v(at::SEARCH_GOES),
            v(at::SEARCH_MAX),
            v(at::HOLD_STROKE),
            v(at::HOLD_WORK),
            v(at::HOLD_OVERLAY),
            v(at::OVERLAY_FLASH_MAX),
            v(at::HOLD_UPDATE),
            v(at::HOLD_OTHER),
            v(at::HOLDS_OVER),
            plus(at::HOLDS_OVER),
            at::HOLD_LIMIT_MS,
            at::CAUSES
                .get(usize::from(v(at::HOLD_CAUSE)))
                .copied()
                .unwrap_or("unknown"),
        )
    }

    /// A mean time in tenths of a millisecond, written as milliseconds.
    struct Tenths(u16);

    impl core::fmt::Display for Tenths {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            write!(f, "{}.{} ms", self.0 / 10, self.0 % 10)
        }
    }

    /// A solver page as text for a person (the host's tools print it; the brain itself never calls this).
    pub fn write_solver(d: &Detail, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        use solver as at;
        let v = |i: usize| d.get(i);
        let ms = |i: usize| Tenths(d.get(i));
        let plus = |i: usize| if d.get(i) == u16::MAX { "+" } else { "" };
        if v(at::STROKES) == 0 {
            return out.write_str("solver phases: no stroke read by the solver yet\n");
        }
        write!(
            out,
            "solver phases, mean per stroke over {}{} strokes: {} from first go to answer = {} in the solver + {} around \
             it (dictionary, engine) + {} between goes (link served)\n\
             goes at a stroke: 1 go {}, 2 goes {}, 3-4 {}, 5-8 {}, more {} (most {}); a first go ran out {} times on one \
             question, {} times with several sharing it; typed cut short {}\n\
             questions {}{} ({} from remembered readings); per stroke {} beam steps, {} reads and {}.{} remaps of the \
             lexicon's page window, {} reads and {}.{} remaps of the dictionary's\n\
             {} strokes waited behind another: {} on average, {} ms at most; the longest single go {} ms, the longest \
             the brain's loop was held up {} ms\n\
             read ahead while their keys came up: {}{} strokes (of every kind), {} of them to the end before they came\n",
            v(at::STROKES),
            plus(at::STROKES),
            ms(at::TOTAL),
            ms(at::SOLVING),
            ms(at::TRANSLATING),
            ms(at::BETWEEN),
            v(at::GOES_1),
            v(at::GOES_2),
            v(at::GOES_4),
            v(at::GOES_8),
            v(at::GOES_MORE),
            v(at::MAX_GOES),
            v(at::OUT_ONE_QUESTION),
            v(at::OUT_SEVERAL),
            v(at::CUT_SHORT),
            v(at::QUESTIONS),
            plus(at::QUESTIONS),
            v(at::REMEMBERED),
            v(at::STEPS),
            v(at::LEXICON_READS),
            v(at::LEXICON_REMAPS_X10) / 10,
            v(at::LEXICON_REMAPS_X10) % 10,
            v(at::DICT_READS),
            v(at::DICT_REMAPS_X10) / 10,
            v(at::DICT_REMAPS_X10) % 10,
            v(at::WAITED),
            ms(at::WAIT),
            v(at::WAIT_MAX_MS),
            v(at::LONGEST_GO_MS),
            v(at::LONGEST_LOOP_MS),
            v(at::READ_AHEAD),
            plus(at::READ_AHEAD),
            v(at::READ_AHEAD_DONE),
        )
    }

    /// An offload page as text for a person.
    pub fn write_offload(d: &Detail, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        use offload as at;
        let v = |i: usize| d.get(i);
        let racing = match v(at::RACING) {
            0 => "off",
            1 => "on",
            _ => "on, keymux answering (short budgets)",
        };
        writeln!(
            out,
            "solver race with keymux: {racing}{}; {} questions sent, {} answered by keymux first, {} by the brain first,              {} timeouts (no answer in time), {} declined, {} refused (another solver blob), {} not sent (context or              outline does not fit); round trip {} on average, {} ms at most; keymux readings checked again by the              brain: {} the same, {} MISMATCHES; {} used again
",
            if v(at::DISTRUSTED) == 1 {
                " (TURNED OFF BY A MISMATCH)"
            } else {
                ""
            },
            v(at::OFFLOADED),
            v(at::KEYMUX_FIRST),
            v(at::BRAIN_FIRST),
            v(at::TIMEOUTS),
            v(at::DECLINED),
            v(at::REFUSED),
            v(at::UNSENT),
            Tenths(v(at::RTT)),
            v(at::RTT_MAX_MS),
            v(at::VERIFIED),
            v(at::MISMATCHES),
            v(at::REUSED),
        )
    }

    /// A link page as text for a person.
    pub fn write_link(d: &Detail, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        use link as link_at;
        let v = |i: usize| d.get(i);
        let plus = |i: usize| if d.get(i) == u16::MAX { "+" } else { "" };
        write!(
            out,
            "link, as the brain sees it: {}{} thousand transfers clocked, {}{} thousand with a frame of the F723's; the \
             slave armed again {} us after a transfer's end on average, {}{} us at most (a transfer the F723 clocks in \
             that time gets nothing); the brain asked for a transfer {}{} times and had it done {} us later on average, \
             {}{} us at most; {} frames made again (each goes twice at least: the F723's ack comes with its next frame); {} times the F723 was clocking when the slave was to be armed\n\
             memory: {} of the solver's {} lists in internal RAM (the rest behind the data cache, in the PSRAM), {} KB of \
             the lexicon in RAM, heap {} with {} KB of internal RAM and {} KB of PSRAM free after the start; of the \
             PSRAM {} KB free at the last look, {} KB at the least (a look every five minutes)\n",
            v(link_at::DONE_K),
            plus(link_at::DONE_K),
            v(link_at::FRAMED_K),
            plus(link_at::FRAMED_K),
            v(link_at::REARM_US),
            v(link_at::REARM_MAX_US),
            plus(link_at::REARM_MAX_US),
            v(link_at::ASKED),
            plus(link_at::ASKED),
            v(link_at::ANSWER_US),
            v(link_at::ANSWER_MAX_US),
            plus(link_at::ANSWER_MAX_US),
            v(link_at::RESENT),
            v(link_at::WAITED_OUT),
            v(link_at::LISTS_INTERNAL),
            v(link_at::LISTS),
            v(link_at::LEXICON_RAM_KB),
            if v(link_at::HEAP_TLSF) == 1 {
                "TLSF"
            } else {
                "first fit"
            },
            v(link_at::FREE_INTERNAL_KB),
            v(link_at::FREE_PSRAM_KB),
            v(link_at::PSRAM_FREE_KB),
            v(link_at::PSRAM_LEAST_KB),
        )
    }
}

/// The fields of a DictStatus answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Status {
    pub format: u8,
    pub flags: u8,
    pub seq: u32,
    pub puts: u16,
    pub deletes: u16,
    pub used: u32,
    pub free: u32,
    pub main_version: u32,
    pub main_crc: u32,
    pub main_len: u32,
    pub main_entries: u32,
    pub generation: u32,
    pub board_high: u32,
}

impl Status {
    pub fn encode(&self, id: u8) -> [u8; REPORT_LEN] {
        let mut r = answer(cmd::DICT_STATUS, 0, code::OK, id);
        r[4] = self.format;
        r[5] = self.flags;
        r[6..10].copy_from_slice(&self.seq.to_le_bytes());
        r[10..12].copy_from_slice(&self.puts.to_le_bytes());
        r[12..14].copy_from_slice(&self.deletes.to_le_bytes());
        for (at, v) in [
            (14, self.used),
            (18, self.free),
            (22, self.main_version),
            (26, self.main_crc),
            (30, self.main_len),
            (34, self.main_entries),
            (38, self.generation),
            (42, self.board_high),
        ] {
            r[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        r
    }

    pub const fn decode(r: &[u8; REPORT_LEN]) -> Result<Self, Error> {
        if r[0] != cmd::DICT_STATUS {
            return Err(Error::WrongCommand);
        }
        Ok(Self {
            format: r[4],
            flags: r[5],
            seq: u32_at(r, 6),
            puts: u16_at(r, 10),
            deletes: u16_at(r, 12),
            used: u32_at(r, 14),
            free: u32_at(r, 18),
            main_version: u32_at(r, 22),
            main_crc: u32_at(r, 26),
            main_len: u32_at(r, 30),
            main_entries: u32_at(r, 34),
            generation: u32_at(r, 38),
            board_high: u32_at(r, 42),
        })
    }
}

/// The fields of a DictWrite answer (`seq`, `applied`, `free` only for the last piece).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct WriteReply {
    pub taken: u16,
    pub seq: u32,
    pub applied: u16,
    pub free: u32,
}

impl WriteReply {
    pub fn encode(&self, code: u8, id: u8) -> [u8; REPORT_LEN] {
        let mut r = answer(cmd::DICT_WRITE, 0, code, id);
        r[4..6].copy_from_slice(&self.taken.to_le_bytes());
        r[6..10].copy_from_slice(&self.seq.to_le_bytes());
        r[10..12].copy_from_slice(&self.applied.to_le_bytes());
        r[12..16].copy_from_slice(&self.free.to_le_bytes());
        r
    }

    pub const fn decode(r: &[u8; REPORT_LEN]) -> Result<Self, Error> {
        if r[0] != cmd::DICT_WRITE {
            return Err(Error::WrongCommand);
        }
        Ok(Self {
            taken: u16_at(r, 4),
            seq: u32_at(r, 6),
            applied: u16_at(r, 10),
            free: u32_at(r, 12),
        })
    }
}

/// The fields of a DictGet answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GetReply<'a> {
    pub place: u8,
    pub origin: u8,
    pub seq: u32,
    pub total: u16,
    pub offset: u16,
    pub piece: &'a [u8],
}

impl<'a> GetReply<'a> {
    pub fn encode(&self, id: u8) -> Result<[u8; REPORT_LEN], Error> {
        if self.piece.len() > GET_PIECE {
            return Err(Error::TooLong);
        }
        let mut r = answer(cmd::DICT_GET, 0, code::OK, id);
        r[4] = self.place;
        r[5] = self.origin;
        r[6..10].copy_from_slice(&self.seq.to_le_bytes());
        r[10..12].copy_from_slice(&self.total.to_le_bytes());
        r[12..14].copy_from_slice(&self.offset.to_le_bytes());
        r[14] = self.piece.len() as u8;
        r[15..15 + self.piece.len()].copy_from_slice(self.piece);
        Ok(r)
    }

    pub fn decode(r: &'a [u8; REPORT_LEN]) -> Result<Self, Error> {
        if r[0] != cmd::DICT_GET {
            return Err(Error::WrongCommand);
        }
        let n = r[14] as usize;
        if n > GET_PIECE {
            return Err(Error::Malformed);
        }
        Ok(Self {
            place: r[4],
            origin: r[5],
            seq: u32_at(r, 6),
            total: u16_at(r, 10),
            offset: u16_at(r, 12),
            piece: &r[15..15 + n],
        })
    }
}

/// The fields of a DictList answer (`None`: no entry left).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListEntry<'a> {
    pub op: u8,
    pub origin: u8,
    pub seq: u32,
    pub time: u32,
    pub outline: Outline,
    /// The whole text's length
    pub total: u16,
    /// Its start, as much as fits
    pub text: &'a [u8],
}

/// Room for the text in a list answer after `n` strokes.
pub const fn list_text_room(n: usize) -> usize {
    REPORT_LEN - 19 - 4 * n
}

impl<'a> ListEntry<'a> {
    pub fn encode(entry: Option<&Self>, id: u8) -> [u8; REPORT_LEN] {
        let mut r = answer(cmd::DICT_LIST, 0, code::OK, id);
        let Some(e) = entry else { return r };
        let n = e.outline.len as usize;
        let room = list_text_room(n).min(e.text.len());
        r[4] = 1;
        r[5] = e.op;
        r[6] = e.origin;
        r[7..11].copy_from_slice(&e.seq.to_le_bytes());
        r[11..15].copy_from_slice(&e.time.to_le_bytes());
        r[15] = e.outline.len;
        r[16..18].copy_from_slice(&e.total.to_le_bytes());
        r[18] = room as u8;
        e.outline.write(&mut r[19..19 + 4 * n]);
        r[19 + 4 * n..19 + 4 * n + room].copy_from_slice(&e.text[..room]);
        r
    }

    pub fn decode(r: &'a [u8; REPORT_LEN]) -> Result<Option<Self>, Error> {
        if r[0] != cmd::DICT_LIST {
            return Err(Error::WrongCommand);
        }
        if r[4] == 0 {
            return Ok(None);
        }
        let n = r[15] as usize;
        if n == 0 || n > MAX_STROKES || r[18] as usize > list_text_room(n) {
            return Err(Error::Malformed);
        }
        let at = 19 + 4 * n;
        Ok(Some(Self {
            op: r[5],
            origin: r[6],
            seq: u32_at(r, 7),
            time: u32_at(r, 11),
            outline: Outline::read(&r[19..], n)?,
            total: u16_at(r, 16),
            text: &r[at..at + r[18] as usize],
        }))
    }
}

/// A DictClear answer: the new seq.
pub fn clear_reply(code: u8, id: u8, seq: u32) -> [u8; REPORT_LEN] {
    let mut r = answer(cmd::DICT_CLEAR, 0, code, id);
    r[4..8].copy_from_slice(&seq.to_le_bytes());
    r
}

/// The seq of a DictClear answer.
pub const fn clear_seq(r: &[u8; REPORT_LEN]) -> u32 {
    u32_at(r, 4)
}

/// The answer to 0x8D: the stored settings' fingerprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Fingerprint {
    /// FNV-1a hash of the stored settings without calibration (`steno_common::store::settings_fingerprint`), 0 none.
    pub crc: u32,
    /// The stored image's sequence number.
    pub image_seq: u32,
    /// An image is stored.
    pub stored: bool,
}

impl Fingerprint {
    pub const fn request(id: u8) -> [u8; REPORT_LEN] {
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::SETTINGS_FINGERPRINT;
        r[1] = id;
        r
    }

    pub fn encode(&self, id: u8) -> [u8; REPORT_LEN] {
        let mut r = answer(cmd::SETTINGS_FINGERPRINT, 0, code::OK, id);
        r[4..8].copy_from_slice(&self.crc.to_le_bytes());
        r[8..12].copy_from_slice(&self.image_seq.to_le_bytes());
        r[12] = u8::from(self.stored);
        r
    }

    pub const fn decode(r: &[u8; REPORT_LEN]) -> Result<Self, Error> {
        if r[0] != cmd::SETTINGS_FINGERPRINT {
            return Err(Error::WrongCommand);
        }
        Ok(Self {
            crc: u32_at(r, 4),
            image_seq: u32_at(r, 8),
            stored: r[12] & 1 != 0,
        })
    }
}

/// 0x8E, board to host: a stroke for keymux to translate while the brain's dictionary is being rewritten.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HandoffStroke {
    pub bits: u32,
    pub repeat: u8,
    pub time_ms: u32,
}

impl HandoffStroke {
    pub fn encode(&self) -> [u8; REPORT_LEN] {
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::HANDOFF_STROKE;
        r[2..6].copy_from_slice(&self.bits.to_le_bytes());
        r[6] = self.repeat;
        r[7..11].copy_from_slice(&self.time_ms.to_le_bytes());
        r
    }

    pub const fn decode(r: &[u8; REPORT_LEN]) -> Result<Self, Error> {
        if r[0] != cmd::HANDOFF_STROKE {
            return Err(Error::WrongCommand);
        }
        Ok(Self {
            bits: u32_at(r, 2),
            repeat: r[6],
            time_ms: u32_at(r, 7),
        })
    }
}

#[cfg(test)]
#[allow(clippy::many_single_char_names)]
mod tests {
    use super::*;

    #[test]
    fn a_detail_page_is_asked_for_and_read_back_and_an_old_brains_answer_is_none() {
        let request = Detail::request(9, detail::solver::PAGE);
        assert_eq!(Detail::asked(&request), 1);
        // An ordinary status request asks for no page, and still decodes as one
        let plain = Request::Status { id: 3, time: 77 }.encode().unwrap();
        assert_eq!(Detail::asked(&plain), 0);
        assert!(matches!(
            Request::decode(&request),
            Ok(Request::Status { id: 9, time: 0 })
        ));
        let mut page = Detail::new(detail::solver::PAGE);
        page.set(detail::solver::STROKES, 69);
        page.set(detail::solver::TOTAL, 1_000_000);
        let answer = page.encode(9);
        assert_eq!(head(&answer), (crate::tagteam::status::OK, code::OK, 9));
        let read = Detail::read(&answer).expect("a page");
        assert_eq!(read, page);
        assert_eq!(read.get(detail::solver::TOTAL), u16::MAX);
        // A brain from before answers the overlay's status: no page
        assert_eq!(Detail::read(&Status::default().encode(9)), None);
        // An error is no page either
        let mut refused = answer;
        refused[1] = crate::tagteam::status::BUSY;
        assert_eq!(Detail::read(&refused), None);
    }

    #[test]
    fn solver_stats_ride_in_a_status_answers_free_bytes() {
        let status = Status {
            seq: 7,
            board_high: 0xFFFF_FFFF,
            ..Status::default()
        };
        let mut r = status.encode(3);
        assert_eq!(SolverStats::read(&r), None);
        let timing = SolverStats {
            strokes: 1234,
            p50_ms: 8,
            p95_ms: 40,
            p99_ms: 100,
            max_ms: 310,
            sliced: 17,
            flash_fetch: 195,
            trie_fetch: 80,
            flags: solver_flags::TRIE_IN_RAM | solver_flags::LEXICON,
        };
        timing.write(&mut r);
        assert_eq!(SolverStats::read(&r), Some(timing));
        // The overlay's own fields are untouched
        assert_eq!(Status::decode(&r).unwrap(), status);
    }

    #[test]
    fn items_round_trip_and_are_checked() {
        let mut buf = [0u8; 200];
        buf[..4].copy_from_slice(&1234u32.to_le_bytes());
        let a = Item {
            op: op::PUT,
            origin: origin::HOST,
            outline: Outline::new(&[0x123, 0x456]).unwrap(),
            text: "café".as_bytes(),
        };
        let b = Item {
            op: op::DELETE,
            origin: origin::BOARD,
            outline: Outline::new(&[0x9]).unwrap(),
            text: b"",
        };
        let mut n = 4;
        n += a.encode(&mut buf[n..]).unwrap();
        n += b.encode(&mut buf[n..]).unwrap();
        let (time, items) = batch_items(&buf[..n]).unwrap();
        assert_eq!(time, 1234);
        let got: Vec<Item<'_>> = items.map(Result::unwrap).collect();
        assert_eq!(got, vec![a, b]);
        // Broken: a metadata key, a delete with text, bad UTF-8, a cut item
        for bad in [
            Item {
                outline: Outline::new(&[META]).unwrap(),
                ..a
            },
            Item { text: b"x", ..b },
            Item {
                text: &[0xFF, 0xFE],
                ..a
            },
        ] {
            let mut buf = [0u8; 64];
            let m = 4 + bad.encode(&mut buf[4..]).unwrap();
            assert!(batch_items(&buf[..m]).is_err());
        }
        assert!(batch_items(&buf[..n - 1]).is_err());
        assert_eq!(Outline::new(&[1; 11]), Err(Error::TooLong));
    }

    #[test]
    fn requests_and_answers_round_trip() {
        let o = Outline::new(&[1, 2, 3]).unwrap();
        for req in [
            Request::Status { id: 1, time: 99 },
            Request::Write {
                id: 2,
                flags: write_flags::FIRST | write_flags::LAST,
                piece: b"abc",
            },
            Request::Get {
                id: 3,
                offset: 49,
                outline: o,
            },
            Request::List {
                id: 4,
                after: 7,
                filter: filter::BOARD,
            },
            Request::Clear { id: 5, if_seq: 8 },
        ] {
            let r = req.encode().unwrap();
            assert_eq!(Request::decode(&r).unwrap(), req);
        }
        let s = Status {
            format: FORMAT,
            seq: 5,
            board_high: 4,
            main_crc: 0xDEAD_BEEF,
            ..Status::default()
        };
        assert_eq!(Status::decode(&s.encode(9)).unwrap(), s);
        let e = ListEntry {
            op: op::PUT,
            origin: origin::BOARD,
            seq: 3,
            time: 10,
            outline: Outline::new(&[5; MAX_STROKES]).unwrap(),
            total: 100,
            text: &[b'x'; 100],
        };
        let r = ListEntry::encode(Some(&e), 1);
        let d = ListEntry::decode(&r).unwrap().unwrap();
        assert_eq!(d.text.len(), list_text_room(MAX_STROKES));
        assert_eq!((d.seq, d.total, d.outline), (3, 100, e.outline));
        assert_eq!(
            ListEntry::decode(&ListEntry::encode(None, 1)).unwrap(),
            None
        );
        let a = answer(cmd::DICT_WRITE, 0, code::FULL, 7);
        assert_eq!(head(&a), (crate::tagteam::status::BRAIN, code::FULL, 7));
        let f = Fingerprint {
            crc: 1,
            image_seq: 2,
            stored: true,
        };
        assert_eq!(Fingerprint::decode(&f.encode(0)).unwrap(), f);
    }
}
