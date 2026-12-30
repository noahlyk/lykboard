//! The dictionary overlay (`docs/board-sync.md`, "Dictionary sync"): a small persistent log of put / delete /
//! revert records over the packed main dictionary, so an edited outline is typed on the next stroke without
//! re-pushing the 9.6 MB image.
//!
//! - [`Overlay`]: the live entries in RAM (outline -> put or delete), rebuilt at boot by replaying the log of the
//!   live bank, and the log's write position. Changes come as batches ([`Overlay::apply`]), written to flash first
//!   and then made live, all or nothing.
//! - Flash: two banks of [`BANK`] bytes in the overlay region ([`Region`]); records appended to the live bank; a
//!   batch that does not fit is written with every live entry into the other bank (compaction), whose header goes
//!   last, so a power cut leaves either bank whole. A batch counts only once its last record is read.
//! - [`Layered`]: the engine's dictionary on the brain: the overlay's entry first (a delete hides the main
//!   dictionary's), then the main dictionary; the longest key is the longer of the two.
//! - [`Overlay::request`]: the tag-team requests 0x88-0x8C (`steno_protocol::dict`) the F723 relays.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use steno_engine::dict::PackedDict;
use steno_engine::notation::Spellings;
use steno_engine::orthography::Orthography;
use steno_engine::translate::Dictionary;
use steno_pages::Txt;
use steno_protocol::crc::crc32;
use steno_protocol::dict::{
    self as wire, Item, ListEntry, Outline, Request, code, filter, op, origin, place, write_flags,
};
use steno_protocol::tagteam::{REPORT_LEN, cmd, status};

/// Flash erase granularity.
pub const SECTOR: u32 = 4096;
/// One bank: 7 sectors.
pub const BANK: u32 = 7 * SECTOR;
/// The region: two banks and a reserved sector (flash 0x11000-0x20000, `partitions::OVERLAY`).
pub const REGION_LEN: u32 = 15 * SECTOR;
/// The bank header's length; records start after it.
pub const HEADER: u32 = 32;
pub const MAGIC: &[u8; 4] = b"LYOV";
/// A record's first byte.
pub const MARKER: u8 = 0xA5;
/// A record's fixed head.
const HEAD: usize = 16;
/// Record flag bits.
const FLAG_BOARD: u8 = 1 << 0;
const FLAG_LAST: u8 = 1 << 1;

/// The overlay region's flash, offsets within the region.
pub trait Region {
    /// The region's length (0: there is none).
    fn len(&self) -> u32;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn read(&self, offset: u32, out: &mut [u8]) -> Result<(), ()>;
    /// Program `data` (a multiple of 4 bytes at a 4-aligned offset) into erased flash.
    fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), ()>;
    /// Erase the [`SECTOR`] at `offset`.
    fn erase(&mut self, offset: u32) -> Result<(), ()>;
}

/// No region: every write is refused.
pub struct NoRegion;

impl Region for NoRegion {
    fn len(&self) -> u32 {
        0
    }
    fn read(&self, _: u32, _: &mut [u8]) -> Result<(), ()> {
        Err(())
    }
    fn write(&mut self, _: u32, _: &[u8]) -> Result<(), ()> {
        Err(())
    }
    fn erase(&mut self, _: u32) -> Result<(), ()> {
        Err(())
    }
}

/// The region through the brain's flash (`update::Flash`'s overlay methods).
pub struct Via<'f, F: crate::update::Flash>(pub &'f mut F);

impl<F: crate::update::Flash> Region for Via<'_, F> {
    fn len(&self) -> u32 {
        self.0.overlay_len()
    }
    fn read(&self, offset: u32, out: &mut [u8]) -> Result<(), ()> {
        self.0.overlay_read(offset, out)
    }
    fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), ()> {
        self.0.overlay_write(offset, data)
    }
    fn erase(&mut self, offset: u32) -> Result<(), ()> {
        self.0.overlay_erase(offset)
    }
}

/// A live overlay entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// `op::PUT` or `op::DELETE`
    pub op: u8,
    pub origin: u8,
    pub seq: u32,
    pub time: u32,
    pub text: String,
}

/// What a lookup in the overlay says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit<'a> {
    Put(&'a str),
    Deleted,
}

/// A batch's change before it is made.
struct Change {
    op: u8,
    origin: u8,
    strokes: Vec<u32>,
    text: String,
    time: u32,
}

/// The overlay: live entries and the log.
#[derive(Default)]
pub struct Overlay {
    present: bool,
    /// The live bank (0 or 1), its generation and base seq
    bank: u8,
    generation: u32,
    base_seq: u32,
    /// Where the next record goes in the live bank
    write_at: u32,
    seq: u32,
    entries: BTreeMap<Vec<u32>, Entry>,
    max_len: usize,
    /// A torn tail was found at boot and compacted away
    repaired: bool,
    /// The write batch being gathered (its pieces), if one is open
    staging: Option<Vec<u8>>,
    /// The host's clock: unix seconds at the brain's `ms`
    clock: Option<(u32, u32)>,
    /// Sectors of the bank that is not live still to erase, counted from its last: the others are erased already
    /// ([`Self::tidy`], one sector a call, the bank's header first). A compaction then only writes. Erasing the
    /// bank's seven sectors when the compaction came held the brain's loop for all seven on end (some 50 ms each,
    /// 195 ms seen on the board when keymux brought its entries after a restart): nothing can serve the link
    /// while the flash erases.
    spare_dirty: u8,
}

/// Sectors of a bank.
const SECTORS: u8 = (BANK / SECTOR) as u8;

fn record(c: &Change, seq: u32, last: bool) -> Vec<u8> {
    let n = c.strokes.len();
    let body = HEAD + 4 * n + c.text.len();
    let padded = body.div_ceil(4) * 4;
    let mut r = Vec::with_capacity(padded + 4);
    r.push(MARKER);
    r.push(c.op);
    r.push((u8::from(c.origin == origin::BOARD) * FLAG_BOARD) | (u8::from(last) * FLAG_LAST));
    r.push(n as u8);
    r.extend_from_slice(&(c.text.len() as u16).to_le_bytes());
    r.extend_from_slice(&[0, 0]);
    r.extend_from_slice(&seq.to_le_bytes());
    r.extend_from_slice(&c.time.to_le_bytes());
    for s in &c.strokes {
        r.extend_from_slice(&s.to_le_bytes());
    }
    r.extend_from_slice(c.text.as_bytes());
    r.resize(padded, 0);
    let crc = crc32(&r);
    r.extend_from_slice(&crc.to_le_bytes());
    r
}

/// One record from the front of `b`: its change, seq, last flag and length. `None`: not a whole valid record.
#[allow(clippy::many_single_char_names)] // the record's fields, as the format names them
fn parse_record(b: &[u8]) -> Option<(Change, u32, bool, usize)> {
    if b.len() < HEAD || b[0] != MARKER {
        return None;
    }
    let (o, flags, n) = (b[1], b[2], b[3] as usize);
    let t = u16::from_le_bytes([b[4], b[5]]) as usize;
    if !matches!(o, op::PUT | op::DELETE | op::REVERT)
        || n == 0
        || n > wire::MAX_STROKES
        || t > wire::MAX_TEXT
    {
        return None;
    }
    let body = HEAD + 4 * n + t;
    let len = body.div_ceil(4) * 4 + 4;
    let r = b.get(..len)?;
    let crc = u32::from_le_bytes([r[len - 4], r[len - 3], r[len - 2], r[len - 1]]);
    if crc32(&r[..len - 4]) != crc {
        return None;
    }
    let u32_at = |at: usize| u32::from_le_bytes([r[at], r[at + 1], r[at + 2], r[at + 3]]);
    let strokes = (0..n).map(|i| u32_at(HEAD + 4 * i)).collect();
    let text = core::str::from_utf8(&r[HEAD + 4 * n..body]).ok()?;
    Some((
        Change {
            op: o,
            origin: if flags & FLAG_BOARD != 0 {
                origin::BOARD
            } else {
                origin::HOST
            },
            strokes,
            text: String::from(text),
            time: u32_at(12),
        },
        u32_at(8),
        flags & FLAG_LAST != 0,
        len,
    ))
}

fn header(generation: u32, base_seq: u32) -> [u8; HEADER as usize] {
    let mut h = [0u8; HEADER as usize];
    h[..4].copy_from_slice(MAGIC);
    h[4..6].copy_from_slice(&u16::from(wire::FORMAT).to_le_bytes());
    h[8..12].copy_from_slice(&generation.to_le_bytes());
    h[12..16].copy_from_slice(&base_seq.to_le_bytes());
    let crc = crc32(&h[..28]);
    h[28..32].copy_from_slice(&crc.to_le_bytes());
    h
}

/// A bank header's generation and base seq, if it is valid.
fn read_header(h: &[u8]) -> Option<(u32, u32)> {
    let u32_at = |at: usize| u32::from_le_bytes([h[at], h[at + 1], h[at + 2], h[at + 3]]);
    (&h[..4] == MAGIC
        && u16::from_le_bytes([h[4], h[5]]) == u16::from(wire::FORMAT)
        && crc32(&h[..28]) == u32_at(28))
    .then(|| (u32_at(8), u32_at(12)))
}

fn apply_change(entries: &mut BTreeMap<Vec<u32>, Entry>, c: Change, seq: u32) {
    if c.op == op::REVERT {
        entries.remove(&c.strokes);
    } else {
        entries.insert(
            c.strokes,
            Entry {
                op: c.op,
                origin: c.origin,
                seq,
                time: c.time,
                text: c.text,
            },
        );
    }
}

fn longest(entries: &BTreeMap<Vec<u32>, Entry>) -> usize {
    entries.keys().map(Vec::len).max().unwrap_or(0)
}

impl Overlay {
    /// An overlay without a region: empty, every write refused.
    pub fn none() -> Self {
        Self::default()
    }

    /// Open the region: replay the live bank; a region never used is initialised; a torn tail is compacted away.
    pub fn open<R: Region>(region: &mut R) -> Self {
        let mut o = Self::default();
        if region.len() < REGION_LEN {
            return o;
        }
        o.present = true;
        let mut heads = [[0u8; HEADER as usize]; 2];
        let mut valid = [None, None];
        for b in 0..2 {
            if region.read(b * BANK, &mut heads[b as usize]).is_ok() {
                valid[b as usize] = read_header(&heads[b as usize]);
            }
        }
        let live = match valid {
            [Some(a), Some(b)] => u8::from(b.0 > a.0),
            [Some(_), None] => 0,
            [None, Some(_)] => 1,
            [None, None] => {
                // Never used (or both banks bad): bank 0 starts empty, generation 1
                if o.format_bank(region, 0, 1, 0).is_err() {
                    o.present = false;
                }
                o.spare_dirty = Self::dirty(region, 1);
                return o;
            }
        };
        let (generation, base) = valid[live as usize].unwrap_or((0, 0));
        o.bank = live;
        o.generation = generation;
        o.base_seq = base;
        o.seq = base;
        let mut bytes = alloc::vec![0u8; BANK as usize];
        if region.read(u32::from(live) * BANK, &mut bytes).is_err() {
            o.present = false;
            return o;
        }
        let mut at = HEADER as usize;
        let mut pending: Vec<(Change, u32)> = Vec::new();
        while let Some((change, seq, last, len)) = parse_record(&bytes[at..]) {
            at += len;
            pending.push((change, seq));
            if last {
                for (c, s) in core::mem::take(&mut pending) {
                    o.seq = o.seq.max(s);
                    apply_change(&mut o.entries, c, s);
                }
            }
        }
        o.write_at = at as u32;
        o.max_len = longest(&o.entries);
        o.spare_dirty = Self::dirty(region, 1 - live);
        // After the last good record only erased flash may follow; else (a torn write, a batch without its last
        // record) the live entries go to the other bank, so nothing is ever programmed over half-written bytes
        if !pending.is_empty() || bytes[at..].iter().any(|&b| b != 0xFF) {
            o.repaired = true;
            let entries = core::mem::take(&mut o.entries);
            if o.compact(region, &entries, o.seq).is_err() {
                // Keep what was read; writes will try to compact again
                o.write_at = BANK;
            }
            o.entries = entries;
        }
        o
    }

    /// How many sectors of bank `b` are still to erase: none when every byte of it reads erased, else all.
    fn dirty<R: Region>(region: &R, b: u8) -> u8 {
        let mut bytes = alloc::vec![0u8; BANK as usize];
        if region.read(u32::from(b) * BANK, &mut bytes).is_ok() && bytes.iter().all(|&x| x == 0xFF)
        {
            0
        } else {
            SECTORS
        }
    }

    /// Whether [`Self::tidy`] has a sector to erase.
    pub const fn untidy(&self) -> bool {
        self.present && self.spare_dirty > 0
    }

    /// Erase one more sector of the bank that is not live, its first (the old header) first: for the glue's loop,
    /// between two transfers of its link and not while a stroke is owed, a sector a call, so the next compaction
    /// finds the bank erased. False with nothing to erase, or a flash error (tried again by the next call).
    pub fn tidy<R: Region>(&mut self, region: &mut R) -> bool {
        if !self.untidy() {
            return false;
        }
        let sector = u32::from(SECTORS - self.spare_dirty);
        let start = u32::from(1 - self.bank) * BANK;
        if region.erase(start + sector * SECTOR).is_err() {
            return false;
        }
        self.spare_dirty -= 1;
        true
    }

    /// Erase bank `b` and write its header.
    fn format_bank<R: Region>(
        &mut self,
        region: &mut R,
        b: u8,
        generation: u32,
        base_seq: u32,
    ) -> Result<(), ()> {
        let start = u32::from(b) * BANK;
        for s in 0..BANK / SECTOR {
            region.erase(start + s * SECTOR)?;
        }
        region.write(start, &header(generation, base_seq))?;
        self.bank = b;
        self.generation = generation;
        self.base_seq = base_seq;
        self.write_at = HEADER;
        Ok(())
    }

    /// Every entry of `entries` into the other bank, one batch, then its header (last): the other bank becomes
    /// live. `Err(FULL)` when they do not fit (nothing changed), `Err(FLASH)` on a flash error (the old bank stays
    /// live).
    fn compact<R: Region>(
        &mut self,
        region: &mut R,
        entries: &BTreeMap<Vec<u32>, Entry>,
        base_seq: u32,
    ) -> Result<(), u8> {
        let mut live: Vec<(&Vec<u32>, &Entry)> = entries.iter().collect();
        live.sort_by_key(|(_, e)| e.seq);
        let mut bytes = Vec::new();
        for (i, (strokes, e)) in live.iter().enumerate() {
            let c = Change {
                op: e.op,
                origin: e.origin,
                strokes: (*strokes).clone(),
                text: e.text.clone(),
                time: e.time,
            };
            bytes.extend_from_slice(&record(&c, e.seq, i + 1 == live.len()));
        }
        if HEADER as usize + bytes.len() > BANK as usize {
            return Err(code::FULL);
        }
        let target = 1 - self.bank;
        let start = u32::from(target) * BANK;
        // Only the sectors [`Self::tidy`] has not erased yet. Whatever happens from here on, the bank is no
        // longer known to be erased
        let erased = u32::from(SECTORS - self.spare_dirty.min(SECTORS));
        self.spare_dirty = SECTORS;
        for s in erased..BANK / SECTOR {
            region.erase(start + s * SECTOR).map_err(|()| code::FLASH)?;
        }
        if !bytes.is_empty() {
            region
                .write(start + HEADER, &bytes)
                .map_err(|()| code::FLASH)?;
        }
        let generation = self.generation.wrapping_add(1);
        region
            .write(start, &header(generation, base_seq))
            .map_err(|()| code::FLASH)?;
        self.bank = target;
        self.generation = generation;
        self.base_seq = base_seq;
        self.write_at = HEADER + bytes.len() as u32;
        Ok(())
    }

    pub const fn present(&self) -> bool {
        self.present
    }

    /// The sequence number: rises with every change and clear.
    pub const fn seq(&self) -> u32 {
        self.seq
    }

    pub const fn generation(&self) -> u32 {
        self.generation
    }

    pub const fn repaired(&self) -> bool {
        self.repaired
    }

    /// The longest outline in the overlay.
    pub const fn longest(&self) -> usize {
        self.max_len
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The live entry for `strokes`.
    pub fn entry(&self, strokes: &[u32]) -> Option<&Entry> {
        self.entries.get(strokes)
    }

    pub fn get(&self, strokes: &[u32]) -> Option<Hit<'_>> {
        self.entries.get(strokes).map(|e| {
            if e.op == op::PUT {
                Hit::Put(&e.text)
            } else {
                Hit::Deleted
            }
        })
    }

    /// The live entries in seq order.
    pub fn iter(&self) -> impl Iterator<Item = (&Vec<u32>, &Entry)> {
        let mut v: Vec<(&Vec<u32>, &Entry)> = self.entries.iter().collect();
        v.sort_by_key(|(_, e)| e.seq);
        v.into_iter()
    }

    /// Bytes of records in the live bank, and the room left.
    pub const fn used(&self) -> u32 {
        self.write_at.saturating_sub(HEADER)
    }

    pub const fn free(&self) -> u32 {
        if self.present {
            BANK.saturating_sub(self.write_at)
        } else {
            0
        }
    }

    /// The newest board-origin entry's seq (0: none).
    pub fn board_high(&self) -> u32 {
        self.entries
            .values()
            .filter(|e| e.origin == origin::BOARD)
            .map(|e| e.seq)
            .max()
            .unwrap_or(0)
    }

    /// Learn the host's clock (unix seconds, at the brain's `now_ms`).
    pub const fn set_clock(&mut self, unix: u32, now_ms: u32) {
        if unix != 0 {
            self.clock = Some((unix, now_ms));
        }
    }

    /// The brain's estimate of the time now (0: unknown).
    pub const fn now(&self, now_ms: u32) -> u32 {
        match self.clock {
            Some((unix, at)) => unix.wrapping_add(now_ms.wrapping_sub(at) / 1000),
            None => 0,
        }
    }

    /// Apply the items of a batch (all checked, `steno_protocol::dict::batch_items`) at `time` (0: the brain's
    /// estimate): written to flash, then live. Returns the new seq and how many items changed something.
    pub fn apply<'i, R: Region>(
        &mut self,
        region: &mut R,
        items: impl IntoIterator<Item = Item<'i>>,
        time: u32,
        now_ms: u32,
    ) -> Result<(u32, u16), u8> {
        if !self.present {
            return Err(code::NO_REGION);
        }
        self.set_clock(time, now_ms);
        let stamp = if time != 0 { time } else { self.now(now_ms) };
        let mut changes = Vec::new();
        let mut next = self.entries.clone();
        for item in items {
            let strokes = item.outline.strokes().to_vec();
            // Dropping what is not there changes nothing
            if item.op == op::REVERT && !next.contains_key(&strokes) {
                continue;
            }
            let c = Change {
                op: item.op,
                origin: item.origin,
                strokes,
                text: String::from(core::str::from_utf8(item.text).map_err(|_| code::BAD_REQUEST)?),
                time: stamp,
            };
            let seq = self.seq + changes.len() as u32 + 1;
            apply_change(
                &mut next,
                Change {
                    strokes: c.strokes.clone(),
                    text: c.text.clone(),
                    ..c
                },
                seq,
            );
            changes.push(c);
        }
        if changes.is_empty() {
            return Ok((self.seq, 0));
        }
        let last = changes.len() - 1;
        let mut bytes = Vec::new();
        for (i, c) in changes.iter().enumerate() {
            bytes.extend_from_slice(&record(c, self.seq + i as u32 + 1, i == last));
        }
        let new_seq = self.seq + changes.len() as u32;
        if self.write_at as usize + bytes.len() <= BANK as usize {
            region
                .write(u32::from(self.bank) * BANK + self.write_at, &bytes)
                .map_err(|()| code::FLASH)?;
            self.write_at += bytes.len() as u32;
        } else {
            self.compact(region, &next, new_seq)?;
        }
        self.seq = new_seq;
        self.entries = next;
        self.max_len = longest(&self.entries);
        Ok((new_seq, changes.len() as u16))
    }

    /// Drop every entry (the seq rises by one). `if_seq` other than 0 must be the seq now.
    pub fn clear<R: Region>(&mut self, region: &mut R, if_seq: u32) -> Result<u32, u8> {
        if !self.present {
            return Err(code::NO_REGION);
        }
        if if_seq != 0 && if_seq != self.seq {
            return Err(code::CONFLICT);
        }
        let seq = self.seq + 1;
        self.compact(region, &BTreeMap::new(), seq)?;
        self.seq = seq;
        self.entries.clear();
        self.max_len = 0;
        Ok(seq)
    }

    /// A request 0x88-0x8C from the host (relayed by the F723): the answer report. `main` is the main
    /// dictionary, for the status and for get.
    pub fn request<R: Region>(
        &mut self,
        region: &mut R,
        main: Option<&PackedDict<'_>>,
        report: &[u8; REPORT_LEN],
        now_ms: u32,
    ) -> [u8; REPORT_LEN] {
        let Ok(req) = Request::decode(report) else {
            let c = if (cmd::DICT_STATUS..=cmd::DICT_CLEAR).contains(&report[0]) {
                report[0]
            } else {
                cmd::DICT_STATUS
            };
            return wire::answer(c, status::BAD_ARGUMENT, code::BAD_REQUEST, report[1]);
        };
        let id = req.id();
        match req {
            Request::Status { time, .. } => {
                self.set_clock(time, now_ms);
                self.status(main).encode(id)
            }
            Request::Write { flags, piece, .. } => {
                self.write_piece(region, flags, piece, id, now_ms)
            }
            Request::Get {
                offset, outline, ..
            } => self.get_reply(main, &outline, offset, id),
            Request::List { after, filter, .. } => {
                let want = |e: &Entry| match filter {
                    filter::HOST => e.origin == origin::HOST,
                    filter::BOARD => e.origin == origin::BOARD,
                    _ => true,
                };
                let found = self
                    .entries
                    .iter()
                    .filter(|(_, e)| e.seq > after && want(e))
                    .min_by_key(|(_, e)| e.seq);
                match found {
                    Some((strokes, e)) => {
                        let entry = ListEntry {
                            op: e.op,
                            origin: e.origin,
                            seq: e.seq,
                            time: e.time,
                            outline: Outline::new(strokes).unwrap_or_default(),
                            total: e.text.len() as u16,
                            text: e.text.as_bytes(),
                        };
                        ListEntry::encode(Some(&entry), id)
                    }
                    None => ListEntry::encode(None, id),
                }
            }
            Request::Clear { if_seq, .. } => match self.clear(region, if_seq) {
                Ok(seq) => wire::clear_reply(code::OK, id, seq),
                Err(c) => wire::clear_reply(c, id, self.seq),
            },
        }
    }

    /// The DictStatus fields.
    pub fn status(&self, main: Option<&PackedDict<'_>>) -> wire::Status {
        let mut flags = 0;
        if self.present {
            flags |= wire::status_flags::REGION;
        }
        if main.is_some_and(|m| !m.is_empty()) {
            flags |= wire::status_flags::MAIN_LOADED;
        }
        if self.repaired {
            flags |= wire::status_flags::REPAIRED;
        }
        let deletes = self.entries.values().filter(|e| e.op == op::DELETE).count();
        wire::Status {
            format: wire::FORMAT,
            flags,
            seq: self.seq,
            puts: (self.entries.len() - deletes) as u16,
            deletes: deletes as u16,
            used: self.used(),
            free: self.free(),
            main_version: main.map_or(0, PackedDict::version),
            main_crc: main.map_or(0, PackedDict::crc),
            main_len: main.map_or(0, PackedDict::total_len),
            main_entries: main.map_or(0, |m| m.len() as u32),
            generation: self.generation,
            board_high: self.board_high(),
        }
    }

    fn write_piece<R: Region>(
        &mut self,
        region: &mut R,
        flags: u8,
        piece: &[u8],
        id: u8,
        now_ms: u32,
    ) -> [u8; REPORT_LEN] {
        let fail = |o: &mut Self, c: u8, taken: usize| {
            o.staging = None;
            wire::WriteReply {
                taken: taken as u16,
                seq: o.seq,
                applied: 0,
                free: o.free(),
            }
            .encode(c, id)
        };
        if !self.present {
            return fail(self, code::NO_REGION, 0);
        }
        if flags & write_flags::FIRST != 0 {
            self.staging = Some(Vec::new());
        }
        let Some(mut batch) = self.staging.take() else {
            return fail(self, code::BATCH, 0);
        };
        if batch.len() + piece.len() > wire::MAX_BATCH {
            return fail(self, code::TOO_LONG, batch.len());
        }
        batch.extend_from_slice(piece);
        let taken = batch.len();
        if flags & write_flags::LAST == 0 {
            self.staging = Some(batch);
            return wire::WriteReply {
                taken: taken as u16,
                seq: self.seq,
                applied: 0,
                free: self.free(),
            }
            .encode(code::OK, id);
        }
        let parsed = wire::batch_items(&batch).and_then(|(time, items)| {
            items
                .collect::<Result<Vec<Item<'_>>, _>>()
                .map(|items| (time, items))
        });
        let (time, items) = match parsed {
            Ok(x) => x,
            Err(wire::Error::TooLong) => return fail(self, code::TOO_LONG, taken),
            Err(_) => return fail(self, code::BAD_REQUEST, taken),
        };
        match self.apply(region, items, time, now_ms) {
            Ok((seq, applied)) => wire::WriteReply {
                taken: taken as u16,
                seq,
                applied,
                free: self.free(),
            }
            .encode(code::OK, id),
            Err(c) => fail(self, c, taken),
        }
    }

    fn get_reply(
        &self,
        main: Option<&PackedDict<'_>>,
        outline: &Outline,
        offset: u16,
        id: u8,
    ) -> [u8; REPORT_LEN] {
        let strokes = outline.strokes();
        let (where_, origin, seq, text): (u8, u8, u32, Option<String>) =
            match self.entries.get(strokes) {
                Some(e) if e.op == op::PUT => {
                    (place::OVERLAY_PUT, e.origin, e.seq, Some(e.text.clone()))
                }
                Some(e) => (place::OVERLAY_DELETE, e.origin, e.seq, None),
                None => main
                    .and_then(|m| m.get(strokes))
                    .map_or((place::NOWHERE, origin::HOST, 0, None), |t| {
                        (place::MAIN, origin::HOST, 0, Some(String::from(&*t)))
                    }),
            };
        let text = text.unwrap_or_default();
        let bytes = text.as_bytes();
        let start = (offset as usize).min(bytes.len());
        let mut end = (start + wire::GET_PIECE).min(bytes.len());
        while end > start && !text.is_char_boundary(end) {
            end -= 1;
        }
        wire::GetReply {
            place: where_,
            origin,
            seq,
            total: bytes.len().min(u16::MAX as usize) as u16,
            offset: start as u16,
            piece: &bytes[start..end],
        }
        .encode(id)
        .unwrap_or_else(|_| {
            wire::answer(cmd::DICT_GET, status::BAD_ARGUMENT, code::BAD_REQUEST, id)
        })
    }
}

/// The engine's dictionary on the brain: the overlay in front of the packed main dictionary.
pub struct Layered<'a> {
    pub main: PackedDict<'a>,
    overlay: RefCell<Overlay>,
}

impl<'a> Layered<'a> {
    pub const fn new(main: PackedDict<'a>, overlay: Overlay) -> Self {
        Self {
            main,
            overlay: RefCell::new(overlay),
        }
    }

    pub fn overlay(&self) -> core::cell::Ref<'_, Overlay> {
        self.overlay.borrow()
    }

    pub fn overlay_mut(&self) -> core::cell::RefMut<'_, Overlay> {
        self.overlay.borrow_mut()
    }
}

impl Dictionary for Layered<'_> {
    fn lookup(&self, strokes: &[u32]) -> Option<Txt<'_>> {
        match self.overlay.borrow().get(strokes) {
            Some(Hit::Put(text)) => return Some(Txt::Heap(String::from(text))),
            Some(Hit::Deleted) => return None,
            None => {}
        }
        self.main.get(strokes)
    }
    fn longest_key(&self) -> usize {
        self.main.longest_key().max(self.overlay.borrow().longest())
    }
    fn orthography(&self) -> &dyn Orthography {
        &self.main
    }
}

impl Spellings for Layered<'_> {
    fn spelled(&self, strokes: &[u32]) -> Option<String> {
        self.main.spelled(strokes)
    }
    fn vowel(&self, bits: u32, chord: u32) -> Option<String> {
        self.main.vowel(bits, chord)
    }
    fn agrees(&self, strokes: &[u32]) -> bool {
        self.main.agrees(strokes)
    }
}
