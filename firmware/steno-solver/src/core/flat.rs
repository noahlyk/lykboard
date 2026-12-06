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
//! 56  total length     60  reserved
//! 64  sections: (offset u32, length u32) each, offsets 8-aligned from the image start
//! ```
//!
//! The image must start 8-aligned (flash pages are; on the host the caller copies it into `u64`s).

use super::{Context, Costs, Lists, MAGIC, Model, Node, Reader, Table, Texts, VERSION, rel};
use alloc::string::String;
use alloc::vec::Vec;

pub const FLAT_MAGIC: &[u8; 4] = b"LYKF";
pub const FLAT_VERSION: u32 = 1;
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
    pub const NODES: usize = 17;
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
    pub const COUNT: usize = 32;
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

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

struct Sections<'a> {
    image: &'a [u8],
}

impl<'a> Sections<'a> {
    fn bytes(&self, i: usize) -> Result<&'a [u8], FlatError> {
        let at = HEADER + 8 * i;
        let (off, len) = (
            u32_at(self.image, at) as usize,
            u32_at(self.image, at + 4) as usize,
        );
        if !off.is_multiple_of(8) {
            return Err(FlatError::Section(i));
        }
        self.image
            .get(off..off.checked_add(len).ok_or(FlatError::Section(i))?)
            .ok_or(FlatError::Section(i))
    }
    fn cast<T: bytemuck::Pod>(&self, i: usize) -> Result<&'a [T], FlatError> {
        bytemuck::try_cast_slice(self.bytes(i)?).map_err(|_| FlatError::Section(i))
    }
    fn text(&self, i: usize) -> Result<&'a str, FlatError> {
        core::str::from_utf8(self.bytes(i)?).map_err(|_| FlatError::Section(i))
    }
}

/// Texts end to end: every end within the pool, ascending, on a character boundary.
fn texts<'a>(pool: &'a str, ends: &'a [u32]) -> Result<Texts<'a>, FlatError> {
    let mut last = 0;
    for &e in ends {
        let e = e as usize;
        if e < last || e > pool.len() || !pool.is_char_boundary(e) {
            return Err(FlatError::Corrupt);
        }
        last = e;
    }
    Ok(Texts { pool, ends })
}

fn lists<'a>(items: &'a [u32], ends: &'a [u32]) -> Result<Lists<'a>, FlatError> {
    let mut last = 0;
    for &e in ends {
        let e = e as usize;
        if e < last || e > items.len() {
            return Err(FlatError::Corrupt);
        }
        last = e;
    }
    Ok(Lists { items, ends })
}

fn table(slots: &[u32], shift: u32, ids: usize, verify: bool) -> Result<Table<'_>, FlatError> {
    if !slots.len().is_power_of_two()
        || 64 - shift != slots.len().trailing_zeros()
        || (verify && slots.iter().any(|&s| s as usize > ids))
    {
        return Err(FlatError::Corrupt);
    }
    Ok(Table { slots, shift })
}

impl<'a> Model<'a> {
    /// Open a flat image in place. Opening always checks the header, every section's bounds, lengths and alignment;
    /// with `verify` also the CRC and every index in the tables (passes over the whole image: about 30 MB of flash,
    /// so the brain verifies when the partition is written and opens without it at boot).
    pub fn open(image: &'a [u8], verify: bool) -> Result<Self, FlatError> {
        if !(image.as_ptr() as usize).is_multiple_of(8) {
            return Err(FlatError::Alignment);
        }
        if image.len() < HEADER + 8 * sec::COUNT {
            return Err(FlatError::Truncated);
        }
        if &image[..4] != FLAT_MAGIC {
            return Err(FlatError::Magic);
        }
        if u32_at(image, 4) != FLAT_VERSION {
            return Err(FlatError::Version(u32_at(image, 4)));
        }
        if u32_at(image, 8) != VERSION {
            return Err(FlatError::LyksVersion(u32_at(image, 8)));
        }
        let total = u32_at(image, 56) as usize;
        if total > image.len() || total < HEADER {
            return Err(FlatError::Truncated);
        }
        let image = &image[..total];
        if u32_at(image, 48) as usize != sec::COUNT {
            return Err(FlatError::Corrupt);
        }
        if verify && crate::crc32(&image[HEADER..]) != u32_at(image, 52) {
            return Err(FlatError::Crc);
        }
        let s = Sections { image };
        let c = Costs::new();
        let small_bytes = s.bytes(sec::SMALL)?;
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

        let texts = |pool, ends| {
            if verify {
                texts(pool, ends)
            } else {
                Ok(Texts { pool, ends })
            }
        };
        let lists = |items, ends| {
            if verify {
                lists(items, ends)
            } else {
                Ok(Lists { items, ends })
            }
        };
        let words = texts(s.text(sec::WORD_TEXT)?, s.cast(sec::WORD_TEXT_ENDS)?)?;
        let word_cost: &[u32] = s.cast(sec::WORD_COST)?;
        let first_morpheme = u32_at(image, 36);
        let morpheme_prefix: Vec<bool> = s
            .bytes(sec::MORPHEME_PREFIX)?
            .iter()
            .map(|&b| b != 0)
            .collect();
        if word_cost.len() != words.len()
            || first_morpheme as usize + morpheme_prefix.len() != words.len()
        {
            return Err(FlatError::Corrupt);
        }
        let stem_outlines = lists(s.cast(sec::STEM_ITEMS)?, s.cast(sec::STEM_ENDS)?)?;
        let stem_text = texts(s.text(sec::STEM_TEXT)?, s.cast(sec::STEM_TEXT_ENDS)?)?;
        let stem_cost: &[u32] = s.cast(sec::STEM_COST)?;
        let stem_nodes = lists(s.cast(sec::STEM_NODE_ITEMS)?, s.cast(sec::STEM_NODE_ENDS)?)?;
        let stems_n = stem_outlines.ends.len();
        if stem_text.len() != stems_n
            || stem_cost.len() != stems_n
            || stem_nodes.ends.len() != stems_n
        {
            return Err(FlatError::Corrupt);
        }
        let stems = table(s.cast(sec::STEM_SLOTS)?, u32_at(image, 24), stems_n, verify)?;
        let known = table(
            s.cast(sec::KNOWN_SLOTS)?,
            u32_at(image, 28),
            first_morpheme as usize,
            verify,
        )?;
        let spelling_hashes: &[u64] = s.cast(sec::SPELL_HASHES)?;
        let spelling_ranks: &[u32] = s.cast(sec::SPELL_RANKS)?;
        let spelling_buckets: &[u32] = s.cast(sec::SPELL_BUCKETS)?;
        if spelling_hashes.len() != spelling_ranks.len()
            || spelling_buckets.len() != (1 << super::SPELLING_BUCKET_BITS) + 1
            || (verify
                && spelling_buckets
                    .iter()
                    .any(|&b| b as usize > spelling_hashes.len()))
        {
            return Err(FlatError::Corrupt);
        }
        let nodes: &[Node] = s.cast(sec::NODES)?;
        let end_start: &[u32] = s.cast(sec::END_START)?;
        let masks: &[u64] = s.cast(sec::MASKS)?;
        let ends_word: &[u32] = s.cast(sec::ENDS_WORD)?;
        let ends_extra: &[u8] = s.bytes(sec::ENDS_EXTRA)?;
        // `nodes` has one past the last node, whose `first` ends the last node's children
        let n = nodes.len().checked_sub(1).ok_or(FlatError::Corrupt)?;
        if n == 0
            || end_start.len() != n + 1
            || ends_word.len() != ends_extra.len()
            || end_start[n] as usize != ends_word.len()
            || (verify
                && (nodes.iter().any(|node| {
                    node.first as usize > n || node.class as usize >= masks.len().max(1)
                }) || end_start.windows(2).any(|w| w[0] > w[1])
                    || ends_word.iter().any(|&w| w as usize >= words.len())
                    || stem_nodes.items.iter().any(|&node| node as usize >= n)))
        {
            return Err(FlatError::Corrupt);
        }
        let ctx_words = texts(s.text(sec::CTX_TEXT)?, s.cast(sec::CTX_TEXT_ENDS)?)?;
        let ctx_shift = u32_at(image, 32);
        let ctx_slots: &[u32] = s.cast(sec::CTX_SLOTS)?;
        let rows: &[u32] = s.cast(sec::CTX_ROWS)?;
        let next: &[u32] = s.cast(sec::CTX_NEXT)?;
        let pmi: &[i8] = s.cast(sec::CTX_PMI)?;
        let (left, right) = (s.bytes(sec::CTX_LEFT)?, s.bytes(sec::CTX_RIGHT)?);
        if left.len() != ctx_words.len()
            || right.len() != ctx_words.len()
            || rows.len() != ctx_words.len() + 1
            || next.len() != pmi.len()
            || rows.last().is_some_and(|&m| m as usize != next.len())
            || (verify && rows.windows(2).any(|w| w[0] > w[1]))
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
            left,
            right,
            rows,
            next,
            pmi,
            unseen: u32_at(image, 44),
        };
        let shown = shown(s.bytes(sec::SHOWN)?)?;
        let nested = s.bytes(sec::NAMES)?;
        let names = if nested.is_empty() {
            None
        } else {
            Some(alloc::boxed::Box::new(Self::open(nested, verify)?))
        };
        let morpheme_text = |text: &str| {
            (first_morpheme as usize..words.len())
                .any(|w| !morpheme_prefix[w - first_morpheme as usize] && &words[w] == text)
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
        Ok(Self {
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
            stem_cost,
            stem_nodes,
            max_stem: u32_at(image, 40) as usize,
            r_sound,
            er_sound,
            known,
            spelling_hashes,
            spelling_ranks,
            spelling_buckets,
            first_morpheme,
            morpheme_prefix,
            chord_morpheme,
            words,
            word_cost,
            nodes,
            end_start,
            masks,
            ends_word,
            ends_extra,
            context,
            names,
            shown,
            rel: rel(),
            beam: super::BEAM,
            c,
        })
    }

    /// The blob id the image was made from (FNV-1a of the LYKS blob), what the tag-team handshake reports.
    pub fn blob_id(image: &[u8]) -> Option<u64> {
        let b = image.get(16..24)?;
        (image.get(..4)? == FLAT_MAGIC)
            .then(|| u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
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
