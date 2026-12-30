//! The flat image: lyk's solver blob (`05-lyk-solver.bin`, format `LYKS` v12) with everything `Model::load` works
//! out at load time already worked out, each table laid out as the decoder reads it, so the model is opened in
//! place (memory-mapped flash) instead of decoded into a heap: the trie's nodes with their lookahead, the hash
//! tables of words and known outlines, the spelling buckets, the bigram rows. The few KB of small tables (sounds,
//! chord tables, vowels, suffixes, prefixes) are kept in the blob's own encoding and decoded at open.
//!
//! ```text
//! 0   "LYKF"            8   flat version      12  LYKS version    16  blob id (u64: FNV-1a of the LYKS blob)
//! 24  stems shift      28  known shift       32  context table shift (0: none)   36 first morpheme
//! 40  max stem         44  context unseen    48  section count    52  CRC-32 of bytes 64..end
//! 56  total length     60  flags (bit 0: every text a reading is made of is plain, [`Model::plain`])
//! 64  sections: (offset u32, length u32) each, offsets 8-aligned from the image start
//! ```
//!
//! The image must start 8-aligned (flash pages are; on the host the caller copies it into `u64`s).

use super::{
    COUNT_BIG, COUNT_BLOCK, Context, Costs, Hot, Lists, MAGIC, Model, Reader, Table, Texts,
    VERSION, rel,
};
use alloc::string::String;
use alloc::vec::Vec;
use steno_pages::{Col, Column, Mapped, Paged, Pages, Pool, Store};

pub const FLAT_MAGIC: &[u8; 4] = b"LYKF";
/// 3: a trie node is one word ([`super::Hot`]) and a count byte in a block of twelve ([`Model::kids`]), 5.3 bytes
/// a node; 2 had twelve bytes a node, 1 sixteen (repack: `steno-lexicon-pack`).
pub const FLAT_VERSION: u32 = 3;
pub(crate) const HEADER: usize = 64;

/// The sections, in order.
pub(crate) mod sec {
    pub const SMALL: usize = 0;
    pub const STEM_SLOTS: usize = 1;
    pub const STEM_ITEMS: usize = 2;
    pub const STEM_ENDS: usize = 3;
    pub const STEM_TEXT: usize = 4;
    pub const STEM_TEXT_ENDS: usize = 5;
    pub const STEM_COST: usize = 6;
    pub const STEM_NODE_ITEMS: usize = 7;
    pub const STEM_NODE_ENDS: usize = 8;
    pub const WORD_TEXT: usize = 9;
    pub const WORD_TEXT_ENDS: usize = 10;
    pub const WORD_COST: usize = 11;
    pub const KNOWN_SLOTS: usize = 12;
    pub const SPELL_HASHES: usize = 13;
    pub const SPELL_RANKS: usize = 14;
    pub const SPELL_BUCKETS: usize = 15;
    pub const MORPHEME_PREFIX: usize = 16;
    /// The trie's nodes, a [`super::super::Hot`] word each
    pub const NODE_HOT: usize = 17;
    pub const END_START: usize = 18;
    pub const MASKS: usize = 19;
    pub const ENDS_WORD: usize = 20;
    pub const ENDS_EXTRA: usize = 21;
    pub const CTX_TEXT: usize = 22;
    pub const CTX_TEXT_ENDS: usize = 23;
    pub const CTX_SLOTS: usize = 24;
    pub const CTX_LEFT: usize = 25;
    pub const CTX_RIGHT: usize = 26;
    pub const CTX_ROWS: usize = 27;
    pub const CTX_NEXT: usize = 28;
    pub const CTX_PMI: usize = 29;
    pub const SHOWN: usize = 30;
    pub const NAMES: usize = 31;
    /// The trie's count blocks: four words for twelve nodes
    pub const NODE_COUNTS: usize = 32;
    /// Nodes with 255 children or more: (node, children) pairs, sorted
    pub const NODE_BIG: usize = 33;
    pub const COUNT: usize = 34;
}

/// Why an image did not open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlatError {
    Magic,
    Version(u32),
    /// Built from a LYKS blob of another version than this decoder's.
    LyksVersion(u32),
    Truncated,
    /// A section is out of the image, misaligned, or of the wrong length for its kind.
    Section(usize),
    Crc,
    /// A table's contents are inconsistent (an index past its table).
    Corrupt,
    /// The image is not 8-aligned in memory.
    Alignment,
}

/// The sections hottest first: reads per stroke asked stroke by stroke at beam 512 (`solver-bench --sections`,
/// 2026-12-05): the trie's nodes about 90,000, the edge masks 41,000, then the word texts and tables, a few hundred
/// to 3,000 each; the rest less (the context tables are read once per answer, the name lane only after `#`).
pub const HOT_SECTIONS: [usize; sec::COUNT] = [
    sec::NODE_HOT,
    sec::NODE_COUNTS,
    sec::MASKS,
    sec::WORD_TEXT_ENDS,
    sec::KNOWN_SLOTS,
    sec::WORD_TEXT,
    sec::STEM_TEXT_ENDS,
    sec::END_START,
    sec::SPELL_BUCKETS,
    sec::ENDS_WORD,
    sec::SPELL_HASHES,
    sec::STEM_TEXT,
    sec::STEM_COST,
    sec::WORD_COST,
    sec::ENDS_EXTRA,
    sec::STEM_SLOTS,
    sec::STEM_ENDS,
    sec::STEM_ITEMS,
    sec::STEM_NODE_ITEMS,
    sec::STEM_NODE_ENDS,
    sec::SPELL_RANKS,
    sec::CTX_SLOTS,
    sec::CTX_TEXT,
    sec::CTX_TEXT_ENDS,
    sec::CTX_LEFT,
    sec::CTX_RIGHT,
    sec::CTX_ROWS,
    sec::CTX_NEXT,
    sec::CTX_PMI,
    sec::MORPHEME_PREFIX,
    sec::SMALL,
    sec::SHOWN,
    sec::NODE_BIG,
    sec::NAMES,
];

/// Whether this decoder reads the flat image that begins with `head` (its first 12 bytes at least): the magic, the
/// flat format's version and the LYKS version it was built from, as [`Model::open_pages`] checks them first. For
/// choosing between two images without opening either (the brain's two lexicon banks).
pub fn header_reads(head: &[u8]) -> Result<(), FlatError> {
    if head.len() < 12 {
        return Err(FlatError::Truncated);
    }
    if &head[..4] != FLAT_MAGIC {
        return Err(FlatError::Magic);
    }
    if u32_at(head, 4) != FLAT_VERSION {
        return Err(FlatError::Version(u32_at(head, 4)));
    }
    if u32_at(head, 8) != VERSION {
        return Err(FlatError::LyksVersion(u32_at(head, 8)));
    }
    Ok(())
}

/// Which sections of the image in `pages` to map whole within `budget` bytes of address space (64 KB pages each
/// section's span takes), hottest first, as (offset, length) in the partition. A section that does not fit is
/// skipped and smaller ones after it may still fit.
pub fn pin_plan(pages: &dyn Pages, budget: u32) -> Vec<(u32, u32)> {
    let mut head = [0u8; HEADER + 8 * sec::COUNT];
    if (pages.len() as usize) < head.len() {
        return Vec::new();
    }
    pages.read(0, &mut head);
    // An image of another format has other sections (and does not open): nothing of it is mapped or copied
    if &head[..4] != FLAT_MAGIC || u32_at(&head, 4) != FLAT_VERSION {
        return Vec::new();
    }
    let mut left = budget;
    let mut plan = Vec::new();
    for i in HOT_SECTIONS {
        let (off, len) = (
            u32_at(&head, HEADER + 8 * i),
            u32_at(&head, HEADER + 8 * i + 4),
        );
        if len == 0 || off.checked_add(len).is_none_or(|e| e > pages.len()) {
            continue;
        }
        let span = (off + len).div_ceil(steno_pages::PAGE) - off / steno_pages::PAGE;
        let cost = span * steno_pages::PAGE;
        if cost <= left {
            left -= cost;
            plan.push((off, len));
        }
    }
    plan
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The image's bytes, mapped whole or through a page window (`steno_pages`).
type Bytes<'a> = Col<'a, u8>;

struct Sections<'a, 'p> {
    image: Bytes<'a>,
    /// The section table, read once
    table: [u8; 8 * sec::COUNT],
    /// Sections of a paged image mapped whole by the caller: (offset in the partition, the bytes)
    pinned: &'p [(u32, &'a [u8])],
}

impl<'a> Sections<'a, '_> {
    fn bytes(&self, i: usize) -> Result<Bytes<'a>, FlatError> {
        let (off, len) = (
            u32_at(&self.table, 8 * i) as usize,
            u32_at(&self.table, 8 * i + 4) as usize,
        );
        if !off.is_multiple_of(8) {
            return Err(FlatError::Section(i));
        }
        let b = self
            .image
            .try_slice(off..off.checked_add(len).ok_or(FlatError::Section(i))?)
            .ok_or(FlatError::Section(i))?;
        if let Col::Paged { at, .. } = b
            && let Some(&(_, whole)) = self.pinned.iter().find(|p| p.0 == at && p.1.len() == len)
        {
            return Ok(Col::Mem(whole));
        }
        Ok(b)
    }
    fn cast<T: bytemuck::Pod>(&self, i: usize) -> Result<Col<'a, T>, FlatError> {
        self.bytes(i)?.cast().ok_or(FlatError::Section(i))
    }
    /// A text pool: checked UTF-8 when mapped whole; when paged, checked only with `verify` (a pass over it).
    fn text(&self, i: usize, verify: bool) -> Result<Pool<'a>, FlatError> {
        let b = self.bytes(i)?;
        if let Some(m) = b.as_mem() {
            return core::str::from_utf8(m)
                .map(Pool::Mem)
                .map_err(|_| FlatError::Section(i));
        }
        if verify && String::from_utf8(b.to_vec(0..b.len())).is_err() {
            return Err(FlatError::Section(i));
        }
        Ok(Pool::Paged(b))
    }
}

/// The bytes of a small section, borrowed when mapped whole, else copied out.
fn owned_or_mem<'a>(b: Bytes<'a>, copy: &'a mut Vec<u8>) -> &'a [u8] {
    if let Some(m) = b.as_mem() {
        return m;
    }
    *copy = b.to_vec(0..b.len());
    copy
}

/// A column as the model's kind of storage holds it.
fn col<'a, S: Store<'a>, T: bytemuck::Pod>(c: Col<'a, T>) -> Result<S::Col<T>, FlatError> {
    S::col(c).ok_or(FlatError::Corrupt)
}

fn texts_of<'a, S: Store<'a>>(
    pool: Pool<'a>,
    ends: Col<'a, u32>,
    verify: bool,
) -> Result<Texts<'a, S>, FlatError> {
    if verify {
        texts(pool, ends)?;
    }
    Ok(Texts {
        pool: S::pool(pool).ok_or(FlatError::Corrupt)?,
        ends: col::<S, _>(ends)?,
    })
}

fn lists_of<'a, S: Store<'a>>(
    items: Col<'a, u32>,
    ends: Col<'a, u32>,
    verify: bool,
) -> Result<Lists<'a, S>, FlatError> {
    if verify {
        lists(items, ends)?;
    }
    Ok(Lists {
        items: col::<S, _>(items)?,
        ends: col::<S, _>(ends)?,
    })
}

/// Texts end to end: every end within the pool, ascending, on a character boundary.
fn texts<'a>(pool: Pool<'a>, ends: Col<'a, u32>) -> Result<(), FlatError> {
    let copy;
    let text: &str = match pool {
        Pool::Mem(p) => p,
        Pool::Paged(b) => {
            copy = String::from_utf8(b.to_vec(0..b.len())).map_err(|_| FlatError::Corrupt)?;
            &copy
        }
    };
    let mut last = 0;
    for e in ends.iter() {
        let e = e as usize;
        if e < last || e > text.len() || !text.is_char_boundary(e) {
            return Err(FlatError::Corrupt);
        }
        last = e;
    }
    Ok(())
}

fn lists<'a>(items: Col<'a, u32>, ends: Col<'a, u32>) -> Result<(), FlatError> {
    let mut last = 0;
    for e in ends.iter() {
        let e = e as usize;
        if e < last || e > items.len() {
            return Err(FlatError::Corrupt);
        }
        last = e;
    }
    Ok(())
}

/// Whether a column never goes down.
fn ascending(col: Col<'_, u32>) -> bool {
    let mut last = 0;
    col.iter().all(|v| {
        let ok = v >= last;
        last = v;
        ok
    })
}

fn table<'a, S: Store<'a>>(
    slots: Col<'a, u32>,
    shift: u32,
    ids: usize,
    verify: bool,
) -> Result<Table<'a, S>, FlatError> {
    if !slots.len().is_power_of_two()
        || 64 - shift != slots.len().trailing_zeros()
        || (verify && slots.iter().any(|s| s as usize > ids))
    {
        return Err(FlatError::Corrupt);
    }
    Ok(Table {
        slots: col::<S, _>(slots)?,
        shift,
    })
}

impl<'a> Model<'a, Mapped> {
    /// Open a flat image in place. Opening always checks the header, every section's bounds, lengths and alignment;
    /// with `verify` also the CRC and every index in the tables (passes over the whole image: about 30 MB of flash,
    /// so the brain verifies when the partition is written and opens without it at boot).
    pub fn open(image: &'a [u8], verify: bool) -> Result<Self, FlatError> {
        Self::open_bytes(Col::Mem(image), verify, &[])
    }

    /// [`Self::blob_id`] of an image read through pages.
    pub fn blob_id_pages(pages: &dyn Pages) -> Option<u64> {
        if pages.len() < 24 {
            return None;
        }
        let mut b = [0u8; 24];
        pages.read(0, &mut b);
        Self::blob_id(&b)
    }

    /// The blob id the image was made from (FNV-1a of the LYKS blob), what the tag-team handshake reports.
    pub fn blob_id(image: &[u8]) -> Option<u64> {
        let b = image.get(16..24)?;
        (image.get(..4)? == FLAT_MAGIC)
            .then(|| u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
    }
}

impl<'a> Model<'a, Paged> {
    /// An image mapped whole, opened as the paged kind of model (the type [`Self::open_pages`] gives), for a caller
    /// that holds either in one place (the brain). [`Model::open`] is the faster kind for a whole image.
    pub fn open_whole(image: &'a [u8], verify: bool) -> Result<Self, FlatError> {
        Self::open_bytes(Col::Mem(image), verify, &[])
    }

    /// Open a flat image read through `pages` (a partition bigger than the brain can map at once, read through a
    /// window of MMU pages, `steno_pages::Window`). Answers are the same as from [`Self::open`]; every read of the
    /// image is a copy out of a page (and a remap on a miss).
    pub fn open_pages(pages: &'a dyn Pages, verify: bool) -> Result<Self, FlatError> {
        Self::open_bytes(Col::paged(pages, 0, pages.len()), verify, &[])
    }

    /// [`Self::open_pages`] with some sections mapped whole by the caller (`pinned`: offset in the partition and
    /// its bytes, as [`pin_plan`] chose them): those are read as slices, the fast path, the rest through `pages`.
    pub fn open_pages_pinned(
        pages: &'a dyn Pages,
        pinned: &[(u32, &'a [u8])],
        verify: bool,
    ) -> Result<Self, FlatError> {
        Self::open_bytes(Col::paged(pages, 0, pages.len()), verify, pinned)
    }
}

impl<'a, S: Store<'a>> Model<'a, S> {
    fn open_bytes(
        image: Bytes<'a>,
        verify: bool,
        pinned: &[(u32, &'a [u8])],
    ) -> Result<Self, FlatError> {
        if !image.start().is_multiple_of(8) {
            return Err(FlatError::Alignment);
        }
        if image.len() < HEADER + 8 * sec::COUNT {
            return Err(FlatError::Truncated);
        }
        let mut head = [0u8; HEADER];
        image.read(0, &mut head);
        if &head[..4] != FLAT_MAGIC {
            return Err(FlatError::Magic);
        }
        if u32_at(&head, 4) != FLAT_VERSION {
            return Err(FlatError::Version(u32_at(&head, 4)));
        }
        if u32_at(&head, 8) != VERSION {
            return Err(FlatError::LyksVersion(u32_at(&head, 8)));
        }
        let total = u32_at(&head, 56) as usize;
        if total > image.len() || total < HEADER {
            return Err(FlatError::Truncated);
        }
        let image = image.slice(0..total);
        if u32_at(&head, 48) as usize != sec::COUNT {
            return Err(FlatError::Corrupt);
        }
        if verify && steno_pages::crc32(&image, HEADER..total) != u32_at(&head, 52) {
            return Err(FlatError::Crc);
        }
        let mut sections = [0u8; 8 * sec::COUNT];
        image.read(HEADER, &mut sections);
        let s = Sections {
            image,
            table: sections,
            pinned,
        };
        let c = Costs::new();
        let mut copy = Vec::new();
        let small_bytes = owned_or_mem(s.bytes(sec::SMALL)?, &mut copy);
        if small_bytes.len() < 10 || &small_bytes[..4] != MAGIC {
            return Err(FlatError::Section(sec::SMALL));
        }
        let mut r = Reader {
            b: small_bytes,
            at: 8,
        };
        let small = Self::small(&mut r, c)
            .filter(|_| r.at == small_bytes.len())
            .ok_or(FlatError::Section(sec::SMALL))?;

        let texts = |pool, ends| texts_of::<S>(pool, ends, verify);
        let lists = |items, ends| lists_of::<S>(items, ends, verify);
        let words = texts(
            s.text(sec::WORD_TEXT, verify)?,
            s.cast(sec::WORD_TEXT_ENDS)?,
        )?;
        let word_cost: Col<'a, u32> = s.cast(sec::WORD_COST)?;
        let first_morpheme = u32_at(&head, 36);
        let morpheme_prefix: Vec<bool> = s
            .bytes(sec::MORPHEME_PREFIX)?
            .iter()
            .map(|b| b != 0)
            .collect();
        if word_cost.len() != words.len()
            || first_morpheme as usize + morpheme_prefix.len() != words.len()
        {
            return Err(FlatError::Corrupt);
        }
        let stem_outlines = lists(s.cast(sec::STEM_ITEMS)?, s.cast(sec::STEM_ENDS)?)?;
        let stem_text = texts(
            s.text(sec::STEM_TEXT, verify)?,
            s.cast(sec::STEM_TEXT_ENDS)?,
        )?;
        let stem_cost: Col<'a, u32> = s.cast(sec::STEM_COST)?;
        let stem_nodes = lists(s.cast(sec::STEM_NODE_ITEMS)?, s.cast(sec::STEM_NODE_ENDS)?)?;
        let stems_n = stem_outlines.ends.len();
        if stem_text.len() != stems_n
            || stem_cost.len() != stems_n
            || stem_nodes.ends.len() != stems_n
        {
            return Err(FlatError::Corrupt);
        }
        let stems = table(s.cast(sec::STEM_SLOTS)?, u32_at(&head, 24), stems_n, verify)?;
        let known = table(
            s.cast(sec::KNOWN_SLOTS)?,
            u32_at(&head, 28),
            first_morpheme as usize,
            verify,
        )?;
        let spelling_hashes: Col<'a, u64> = s.cast(sec::SPELL_HASHES)?;
        let spelling_ranks: Col<'a, u32> = s.cast(sec::SPELL_RANKS)?;
        let spelling_buckets: Col<'a, u32> = s.cast(sec::SPELL_BUCKETS)?;
        if spelling_hashes.len() != spelling_ranks.len()
            || spelling_buckets.len() != (1 << super::SPELLING_BUCKET_BITS) + 1
            || (verify
                && spelling_buckets
                    .iter()
                    .any(|b| b as usize > spelling_hashes.len()))
        {
            return Err(FlatError::Corrupt);
        }
        let hot: Col<'a, u32> = s.cast(sec::NODE_HOT)?;
        let cold: Col<'a, [u32; 4]> = s.cast(sec::NODE_COUNTS)?;
        let big: Col<'a, u32> = s.cast(sec::NODE_BIG)?;
        if !big.len().is_multiple_of(2) || big.len() > 1 << 16 {
            return Err(FlatError::Corrupt);
        }
        let big: Vec<(u32, u32)> = (0..big.len() / 2)
            .map(|i| (big.get(2 * i), big.get(2 * i + 1)))
            .collect();
        let end_start: Col<'a, u32> = s.cast(sec::END_START)?;
        let masks: Col<'a, u64> = s.cast(sec::MASKS)?;
        let ends_word: Col<'a, u32> = s.cast(sec::ENDS_WORD)?;
        let ends_extra: Col<'a, u8> = s.bytes(sec::ENDS_EXTRA)?;
        let n = hot.len();
        // The beam's threshold must stay below a gap's "15 or more" ([`super::Hot`])
        if n == 0
            || n >= 1 << super::scratch::NODE_BITS
            || rel() >= 15
            || masks.is_empty()
            || masks.len() > 128
            || cold.len() != n.div_ceil(COUNT_BLOCK)
            || end_start.len() != n + 1
            || ends_word.len() != ends_extra.len()
            || end_start.get(n) as usize != ends_word.len()
        {
            return Err(FlatError::Corrupt);
        }
        if verify {
            // Every node's children follow the node before's, and the last node's end the trie
            let mut first = 1u32;
            for at in 0..n {
                if at % COUNT_BLOCK == 0 && cold.get(at / COUNT_BLOCK)[0] != first {
                    return Err(FlatError::Corrupt);
                }
                let block = cold.get(at / COUNT_BLOCK);
                let k = at % COUNT_BLOCK;
                let mut count = (block[1 + k / 4] >> (8 * (k % 4))) & 0xFF;
                if count == COUNT_BIG {
                    count = big
                        .binary_search_by_key(&(at as u32), |b| b.0)
                        .map_or(u32::MAX, |i| big[i].1);
                }
                first = first.checked_add(count).ok_or(FlatError::Corrupt)?;
                if Hot(hot.get(at)).0 as usize & 0x7F >= masks.len() {
                    return Err(FlatError::Corrupt);
                }
            }
            if first as usize != n
                || !ascending(end_start)
                || ends_word.iter().any(|w| w as usize >= words.len())
                || stem_nodes.items.iter().any(|node| node as usize >= n)
            {
                return Err(FlatError::Corrupt);
            }
        }
        let masks: Vec<u64> = masks.iter().collect();
        let ctx_words = texts(s.text(sec::CTX_TEXT, verify)?, s.cast(sec::CTX_TEXT_ENDS)?)?;
        let ctx_shift = u32_at(&head, 32);
        let ctx_slots: Col<'a, u32> = s.cast(sec::CTX_SLOTS)?;
        let rows: Col<'a, u32> = s.cast(sec::CTX_ROWS)?;
        let next: Col<'a, u32> = s.cast(sec::CTX_NEXT)?;
        let pmi: Col<'a, i8> = s.cast(sec::CTX_PMI)?;
        let (left, right) = (s.bytes(sec::CTX_LEFT)?, s.bytes(sec::CTX_RIGHT)?);
        if left.len() != ctx_words.len()
            || right.len() != ctx_words.len()
            || rows.len() != ctx_words.len() + 1
            || next.len() != pmi.len()
            || rows
                .len()
                .checked_sub(1)
                .is_some_and(|last| rows.get(last) as usize != next.len())
            || (verify && !ascending(rows))
        {
            return Err(FlatError::Corrupt);
        }
        let context = Context {
            words: ctx_words,
            table: if ctx_shift == 0 {
                None
            } else {
                Some(table(ctx_slots, ctx_shift, ctx_words.len(), verify)?)
            },
            left: col::<S, _>(left)?,
            right: col::<S, _>(right)?,
            rows: col::<S, _>(rows)?,
            next: col::<S, _>(next)?,
            pmi: col::<S, _>(pmi)?,
            unseen: u32_at(&head, 44),
        };
        let mut copy = Vec::new();
        let shown = shown(owned_or_mem(s.bytes(sec::SHOWN)?, &mut copy))?;
        let nested = s.bytes(sec::NAMES)?;
        let names = if nested.is_empty() {
            None
        } else {
            Some(alloc::boxed::Box::new(Self::open_bytes(
                nested, verify, pinned,
            )?))
        };
        let morpheme_text = |text: &str| {
            (first_morpheme as usize..words.len())
                .any(|w| !morpheme_prefix[w - first_morpheme as usize] && *words.get(w) == *text)
        };
        let chord_morpheme = (
            small
                .suffixes
                .iter()
                .map(|(_, text, _)| morpheme_text(text))
                .collect(),
            small
                .two_suffixes
                .iter()
                .map(|(_, _, text, _)| morpheme_text(text))
                .collect(),
        );
        let super::Small {
            sound_names,
            sound_spelling,
            sound_vowel,
            loose,
            confusable,
            onset,
            coda,
            onset_cost,
            coda_cost,
            vowel_readings,
            vowel_right,
            prefixes,
            heard,
            spelled_any,
            spelled,
            vowel_coda,
            suffixes,
            two_suffixes,
            spelling,
            r_sound,
            er_sound,
        } = small;
        let mut model = Self {
            sound_names,
            sound_spelling,
            sound_vowel,
            loose,
            confusable,
            onset,
            coda,
            onset_cost,
            coda_cost,
            vowel_readings,
            vowel_right,
            prefixes,
            heard,
            spelled_any,
            spelled,
            vowel_coda,
            suffixes,
            two_suffixes,
            spelling,
            stems,
            stem_outlines,
            stem_text,
            stem_cost: col::<S, _>(stem_cost)?,
            stem_nodes,
            max_stem: u32_at(&head, 40) as usize,
            r_sound,
            er_sound,
            known,
            spelling_hashes: col::<S, _>(spelling_hashes)?,
            spelling_ranks: col::<S, _>(spelling_ranks)?,
            spelling_buckets: col::<S, _>(spelling_buckets)?,
            first_morpheme,
            morpheme_prefix,
            chord_morpheme,
            words,
            word_cost: col::<S, _>(word_cost)?,
            hot: col::<S, _>(hot)?,
            cold: col::<S, _>(cold)?,
            big,
            root: (0, 0),
            end_start: col::<S, _>(end_start)?,
            masks,
            ctab: Vec::new(),
            ends_word: col::<S, _>(ends_word)?,
            ends_extra: col::<S, _>(ends_extra)?,
            context,
            names,
            shown,
            rel: rel(),
            beam: super::BEAM,
            c,
            plain: u32_at(&head, 60) & 1 != 0,
        };
        model.root = model.root_look_gap();
        model.ctab = model.consonant_tables();
        Ok(model)
    }
}

/// `n u32`, then each pair as two `u16`-length strings, sorted by key (as the LYKS blob has them).
fn shown(b: &[u8]) -> Result<Vec<(String, String)>, FlatError> {
    let bad = FlatError::Section(sec::SHOWN);
    let mut at = 0usize;
    let mut take = |n: usize| -> Result<&[u8], FlatError> {
        let s = b.get(at..at + n).ok_or(bad)?;
        at += n;
        Ok(s)
    };
    let n = u32::from_le_bytes(take(4)?.try_into().map_err(|_| bad)?) as usize;
    let mut out = Vec::with_capacity(n.min(b.len() / 4));
    for _ in 0..n {
        let mut pair = [String::new(), String::new()];
        for text in &mut pair {
            let len = take(2)?;
            let len = u16::from_le_bytes([len[0], len[1]]) as usize;
            *text = String::from_utf8_lossy(take(len)?).into_owned();
        }
        let [key, value] = pair;
        #[allow(clippy::tuple_array_conversions)]
        out.push((key, value));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::{Hot, Node};

    #[test]
    fn a_node_packs_into_its_hot_word() {
        let n = Node {
            first: 868_031,
            lookahead: 13,
            class: 53,
            skip: 20,
            letters: 0b10_0101,
            flags: 0x83,
            below: 5,
        };
        let hot = Hot(n.hot().unwrap());
        assert_eq!(
            (hot.class(), hot.vowel(), hot.below(), hot.letters()),
            (53, true, 5, 0b10_0101)
        );
        assert_eq!((hot.lookahead(), hot.gap(), hot.drop()), (13, 7, 3));
        assert_eq!(hot.key(), 0x35 | 0x80);
        // A leaf's skip (nothing to skip into) and any gap of 15 or more read as 15
        let leaf = Node {
            skip: u16::MAX,
            flags: 0x7F,
            ..n
        };
        let hot = Hot(leaf.hot().unwrap());
        assert_eq!((hot.gap(), hot.drop(), hot.vowel()), (15, 127, false));
        for bad in [
            Node { class: 128, ..n },
            Node { letters: 64, ..n },
            Node { below: 8, ..n },
            Node { lookahead: 16, ..n },
            Node { skip: 12, ..n },
        ] {
            assert_eq!(bad.hot(), None);
        }
    }
}
