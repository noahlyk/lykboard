//! The packed dictionary: every outline and its translation, and the orthography's word list, in one byte image
//! that is read where it lies (memory-mapped flash on the brain, a file on the host). Nothing is copied or
//! decoded to look an outline up.
//!
//! The dictionaries are merged when packed, keymux's way: files in priority order, an outline means what the first
//! file that has it says (a `{:deleted}` / `{PLOVER:DELETED}` there hides it from the files after), and within one
//! file the last of two spellings of an outline wins. The longest key counts deleted outlines too, as keymux's
//! `longest_key` does.
//!
//! ```text
//! header, 18 little-endian u32:
//!   magic "SDCT", format version, dictionary version, entry count, longest key, entry bucket bits,
//!   entry buckets, entry hashes, entry records, word count, word bucket bits, word buckets, word hashes,
//!   word records, blob start, blob length, total length, CRC-32 of everything after the header
//! entry buckets  (2^bits + 1) u32: where each bucket's run starts in the hashes (hash >> (32 - bits))
//! entry hashes   n u32, sorted: FNV-1a over the strokes as little-endian u32
//! entry records  n u32: offset in the blob of [stroke count u8][strokes, 4 bytes each][text length u16][text]
//! word buckets, word hashes, word records: the same for the word list, records [length u8][word][rank u32]
//! blob
//! ```

use crate::orthography::{Orthography, WordRank};
use crate::translate::Dictionary;
use alloc::string::String;
use alloc::vec::Vec;

pub const MAGIC: &[u8; 4] = b"SDCT";
pub const FORMAT_VERSION: u32 = 1;
pub const HEADER_LEN: usize = 18 * 4;

/// Translations that hide an outline from the dictionaries after the one that has them.
pub const fn is_deleted(translation: &str) -> bool {
    translation.eq_ignore_ascii_case("{:deleted}")
        || translation.eq_ignore_ascii_case("{PLOVER:DELETED}")
}

/// FNV-1a, 32 bits.
fn fnv(bytes: impl Iterator<Item = u8>) -> u32 {
    bytes.fold(0x811c_9dc5, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

fn outline_hash(strokes: &[u32]) -> u32 {
    fnv(strokes.iter().flat_map(|s| s.to_le_bytes()))
}

fn word_hash(word: &str) -> u32 {
    fnv(word.bytes())
}

/// Why an image was not accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Magic,
    Version(u32),
    Truncated,
    Crc,
    /// A table points outside the image.
    Bounds,
}

#[derive(Clone, Copy, Debug)]
struct Table<'a> {
    count: usize,
    bits: u32,
    buckets: &'a [u8],
    hashes: &'a [u8],
    records: &'a [u8],
}

const fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[4 * i], b[4 * i + 1], b[4 * i + 2], b[4 * i + 3]])
}

impl Table<'_> {
    /// The record offsets whose hash is `hash`, in order.
    fn candidates(&self, hash: u32) -> impl Iterator<Item = u32> + '_ {
        let bucket = if self.bits == 0 {
            0
        } else {
            (hash >> (32 - self.bits)) as usize
        };
        let (lo, hi) = (
            u32_at(self.buckets, bucket) as usize,
            u32_at(self.buckets, bucket + 1) as usize,
        );
        // First hash >= `hash` in the bucket's run
        let (mut a, mut b) = (lo, hi);
        while a < b {
            let mid = a + (b - a) / 2;
            if u32_at(self.hashes, mid) < hash {
                a = mid + 1;
            } else {
                b = mid;
            }
        }
        (a..hi)
            .take_while(move |&i| u32_at(self.hashes, i) == hash)
            .map(move |i| u32_at(self.records, i))
    }
}

/// A packed dictionary, borrowed from its image.
#[derive(Clone, Copy, Debug)]
pub struct PackedDict<'a> {
    version: u32,
    max_len: usize,
    entries: Table<'a>,
    words: Table<'a>,
    blob: &'a [u8],
}

impl<'a> PackedDict<'a> {
    /// Open an image: check the header, the bounds of every table and (with `check_crc`) the CRC. Opening costs
    /// the header and, with the CRC, one pass over the image.
    pub fn open(image: &'a [u8], check_crc: bool) -> Result<Self, Error> {
        if image.len() < HEADER_LEN {
            return Err(Error::Truncated);
        }
        if &image[..4] != MAGIC {
            return Err(Error::Magic);
        }
        let h = |i: usize| u32_at(image, i);
        if h(1) != FORMAT_VERSION {
            return Err(Error::Version(h(1)));
        }
        let total = h(16) as usize;
        if image.len() < total || total < HEADER_LEN {
            return Err(Error::Truncated);
        }
        let image = &image[..total];
        if check_crc && crate::crc32(&image[HEADER_LEN..]) != h(17) {
            return Err(Error::Crc);
        }
        let slice = |off: u32, words: usize| -> Result<&'a [u8], Error> {
            let off = off as usize;
            let end = words
                .checked_mul(4)
                .and_then(|n| n.checked_add(off))
                .ok_or(Error::Bounds)?;
            image.get(off..end).ok_or(Error::Bounds)
        };
        let table = |count: u32, bits: u32, at: usize| -> Result<Table<'a>, Error> {
            if bits > 24 {
                return Err(Error::Bounds);
            }
            let n = count as usize;
            Ok(Table {
                count: n,
                bits,
                buckets: slice(h(at), (1usize << bits) + 1)?,
                hashes: slice(h(at + 1), n)?,
                records: slice(h(at + 2), n)?,
            })
        };
        let entries = table(h(3), h(5), 6)?;
        let words = table(h(9), h(10), 11)?;
        let blob_off = h(14) as usize;
        let blob = image
            .get(blob_off..blob_off + h(15) as usize)
            .ok_or(Error::Bounds)?;
        let dict = Self {
            version: h(2),
            max_len: h(4) as usize,
            entries,
            words,
            blob,
        };
        // Bucket ends and record offsets stay in range, so lookups cannot index out of the image
        for t in [&dict.entries, &dict.words] {
            let last = u32_at(t.buckets, 1 << t.bits) as usize;
            if last != t.count {
                return Err(Error::Bounds);
            }
            for i in 0..=(1usize << t.bits) {
                if u32_at(t.buckets, i) as usize > t.count {
                    return Err(Error::Bounds);
                }
            }
            for i in 0..t.count {
                if u32_at(t.records, i) as usize >= dict.blob.len() {
                    return Err(Error::Bounds);
                }
            }
        }
        Ok(dict)
    }

    /// The dictionary version the packer was given.
    pub const fn version(&self) -> u32 {
        self.version
    }

    /// How many outlines.
    pub const fn len(&self) -> usize {
        self.entries.count
    }

    pub const fn is_empty(&self) -> bool {
        self.entries.count == 0
    }

    /// How many words in the orthography's list.
    pub const fn word_count(&self) -> usize {
        self.words.count
    }

    /// The entry record at `at`: its strokes (as a byte run, 4 bytes each) and its text.
    fn entry(&self, at: u32) -> Option<(&'a [u8], &'a str)> {
        let b = self.blob.get(at as usize..)?;
        let n = *b.first()? as usize;
        let strokes = b.get(1..1 + 4 * n)?;
        let len_at = 1 + 4 * n;
        let len = u16::from_le_bytes([*b.get(len_at)?, *b.get(len_at + 1)?]) as usize;
        let text = b.get(len_at + 2..len_at + 2 + len)?;
        Some((strokes, core::str::from_utf8(text).ok()?))
    }

    /// Every entry, in hash order: for checks and reverse lookups on the host.
    pub fn iter(&self) -> impl Iterator<Item = (Vec<u32>, &'a str)> + '_ {
        (0..self.entries.count).filter_map(move |i| {
            let (strokes, text) = self.entry(u32_at(self.entries.records, i))?;
            Some((
                strokes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| u32::from_le_bytes(*c))
                    .collect(),
                text,
            ))
        })
    }

    /// The translation of `strokes`.
    pub fn get(&self, strokes: &[u32]) -> Option<&'a str> {
        if strokes.is_empty() || strokes.len() > 255 {
            return None;
        }
        let same = |packed: &[u8]| {
            packed.len() == 4 * strokes.len()
                && packed
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(strokes)
                    .all(|(c, &s)| u32::from_le_bytes(*c) == s)
        };
        self.entries
            .candidates(outline_hash(strokes))
            .find_map(|at| {
                let (packed, text) = self.entry(at)?;
                same(packed).then_some(text)
            })
    }
}

impl Dictionary for PackedDict<'_> {
    fn lookup(&self, strokes: &[u32]) -> Option<&str> {
        self.get(strokes)
    }
    fn longest_key(&self) -> usize {
        self.max_len
    }
    fn orthography(&self) -> &dyn Orthography {
        self
    }
}

impl WordRank for PackedDict<'_> {
    fn rank(&self, word: &str) -> Option<u32> {
        self.words.candidates(word_hash(word)).find_map(|at| {
            let b = self.blob.get(at as usize..)?;
            let n = *b.first()? as usize;
            let text = b.get(1..1 + n)?;
            (text == word.as_bytes()).then(|| {
                let r = b.get(1 + n..5 + n)?;
                Some(u32::from_le_bytes([r[0], r[1], r[2], r[3]]))
            })?
        })
    }
    fn has_words(&self) -> bool {
        self.words.count > 0
    }
}

impl Orthography for PackedDict<'_> {
    fn add_suffix(&self, word: &str, suffix: &str) -> String {
        crate::orthography::add_suffix(self, word, suffix)
    }
}

/// Builds an image from dictionaries given in priority order.
#[derive(Default)]
pub struct Builder {
    /// Outline -> translation, the first table's winning
    entries: alloc::collections::BTreeMap<Vec<u32>, String>,
    max_len: usize,
    words: alloc::collections::BTreeMap<String, u32>,
    /// Outlines and words that could not be packed (too long)
    pub skipped: usize,
}

impl Builder {
    pub fn new() -> Self {
        Self::default()
    }

    /// One dictionary file's entries, after every higher-priority one. Within the file the last spelling of an
    /// outline wins.
    pub fn add_table(&mut self, entries: impl IntoIterator<Item = (Vec<u32>, String)>) {
        let mut table: alloc::collections::BTreeMap<Vec<u32>, String> =
            alloc::collections::BTreeMap::new();
        for (strokes, text) in entries {
            self.max_len = self.max_len.max(strokes.len());
            table.insert(strokes, text);
        }
        for (strokes, text) in table {
            self.entries.entry(strokes).or_insert(text);
        }
    }

    /// The orthography's word list (word, rank), as Plover's `american_english_words.txt` gives it. The first word
    /// list given is the one used, as in keymux.
    pub fn set_words(&mut self, words: impl IntoIterator<Item = (String, u32)>) {
        if self.words.is_empty() {
            self.words.extend(words);
        }
    }

    /// The packed image.
    pub fn finish(mut self, version: u32) -> Vec<u8> {
        let mut blob = Vec::new();
        let mut entries: Vec<(u32, u32)> = Vec::new();
        for (strokes, text) in &self.entries {
            if is_deleted(text) {
                continue;
            }
            if strokes.is_empty() || strokes.len() > 255 || text.len() > 0xFFFF {
                self.skipped += 1;
                continue;
            }
            entries.push((outline_hash(strokes), blob.len() as u32));
            blob.push(strokes.len() as u8);
            for s in strokes {
                blob.extend_from_slice(&s.to_le_bytes());
            }
            blob.extend_from_slice(&(text.len() as u16).to_le_bytes());
            blob.extend_from_slice(text.as_bytes());
        }
        let mut words: Vec<(u32, u32)> = Vec::new();
        for (word, &rank) in &self.words {
            if word.len() > 255 {
                self.skipped += 1;
                continue;
            }
            words.push((word_hash(word), blob.len() as u32));
            blob.push(word.len() as u8);
            blob.extend_from_slice(word.as_bytes());
            blob.extend_from_slice(&rank.to_le_bytes());
        }
        // Stable: equal hashes keep the outline order, so the image is the same for the same input
        entries.sort_by_key(|e| e.0);
        words.sort_by_key(|e| e.0);
        let bits =
            |n: usize| -> u32 { (n / 4).max(1).next_power_of_two().trailing_zeros().min(20) };
        let (entry_bits, word_bits) = (bits(entries.len()), bits(words.len()));
        let buckets = |table: &[(u32, u32)], bits: u32| -> Vec<u32> {
            let mut b = alloc::vec![0u32; (1 << bits) + 1];
            for &(hash, _) in table {
                let at = if bits == 0 {
                    0
                } else {
                    (hash >> (32 - bits)) as usize
                };
                b[at + 1] += 1;
            }
            for i in 1..b.len() {
                b[i] += b[i - 1];
            }
            b
        };
        let mut out = alloc::vec![0u8; HEADER_LEN];
        let put = |out: &mut Vec<u8>, words: &[u32]| -> u32 {
            let at = out.len() as u32;
            for w in words {
                out.extend_from_slice(&w.to_le_bytes());
            }
            at
        };
        let eb = put(&mut out, &buckets(&entries, entry_bits));
        let eh = put(&mut out, &entries.iter().map(|e| e.0).collect::<Vec<_>>());
        let er = put(&mut out, &entries.iter().map(|e| e.1).collect::<Vec<_>>());
        let wb = put(&mut out, &buckets(&words, word_bits));
        let wh = put(&mut out, &words.iter().map(|e| e.0).collect::<Vec<_>>());
        let wr = put(&mut out, &words.iter().map(|e| e.1).collect::<Vec<_>>());
        let blob_at = out.len() as u32;
        out.extend_from_slice(&blob);
        let total = out.len() as u32;
        let header = [
            u32::from_le_bytes(*MAGIC),
            FORMAT_VERSION,
            version,
            entries.len() as u32,
            self.max_len as u32,
            entry_bits,
            eb,
            eh,
            er,
            words.len() as u32,
            word_bits,
            wb,
            wh,
            wr,
            blob_at,
            blob.len() as u32,
            total,
            crate::crc32(&out[HEADER_LEN..]),
        ];
        for (i, w) in header.iter().enumerate() {
            out[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
        }
        out
    }
}

/// Reading dictionary files (host only).
#[cfg(feature = "std")]
pub mod json {
    use crate::layout::Layout;
    use alloc::string::{String, ToString};
    use alloc::vec::Vec;

    /// Outlines and their translations.
    pub type Entries = Vec<(Vec<u32>, String)>;

    /// The entries of a Plover JSON dictionary (outline -> translation), the outlines parsed with `layout`. Entries
    /// whose outline does not parse are counted in the second value.
    pub fn read(text: &str, layout: &Layout) -> Result<(Entries, usize), serde_json::Error> {
        let map: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
        let mut out = Vec::with_capacity(map.len());
        let mut invalid = 0;
        for (key, value) in map {
            match (layout.parse_strokes(&key), value.as_str()) {
                (Some(strokes), Some(text)) => out.push((strokes, text.to_string())),
                _ => invalid += 1,
            }
        }
        Ok((out, invalid))
    }
}
