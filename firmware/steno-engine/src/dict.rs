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
//! What the brain needs besides entries (the theory's notation, session options) is kept as entries under keys no
//! stroke can make (a first "stroke" of [`META`] or above); they are not outlines and do not count to the longest.
//!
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

use crate::layout::Layout;
use crate::notation::{Notation, Spellings};
use crate::orthography::{Orthography, WordRank};
use crate::translate::Dictionary;
use alloc::string::String;
use alloc::vec::Vec;
use steno_pages::{Col, Pages, Txt};

pub const MAGIC: &[u8; 4] = b"SDCT";
pub const FORMAT_VERSION: u32 = 1;
pub const HEADER_LEN: usize = 18 * 4;

/// First stroke of the entries that are not outlines.
pub const META: u32 = 0xFFFF_FF00;
/// The theory's notation file (`.keymux-notation.json`, its `outlines` and `agree` lists taken out).
const NOTATION_FILE: u32 = META;
/// `[SPELLED, strokes...]`: how the theory writes that outline.
const SPELLED: u32 = META + 1;
/// `[VOWEL, stroke, chord]`: another spelling of the stroke's vowel chord.
const VOWEL: u32 = META + 2;
/// `[AGREES, strokes...]`: the outline's split is the table's.
const AGREES: u32 = META + 3;
/// The session options the packer was given: [`Options`]' flags as `0`/`1` characters.
const OPTIONS: u32 = META + 4;
/// How much of the entries [`PackedDict::outlines_of`] reads at once.
const SCAN_BLOCK: usize = 8192;

fn meta_key(kind: u32, strokes: &[u32]) -> Vec<u32> {
    let mut key = alloc::vec![kind];
    key.extend_from_slice(strokes);
    key
}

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

/// The image's bytes: mapped whole, or read through a page window (`steno_pages`).
type Bytes<'a> = Col<'a, u8>;

#[derive(Clone, Copy)]
struct Table<'a> {
    count: usize,
    bits: u32,
    buckets: Bytes<'a>,
    hashes: Bytes<'a>,
    records: Bytes<'a>,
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
            self.buckets.u32_at(4 * bucket) as usize,
            self.buckets.u32_at(4 * (bucket + 1)) as usize,
        );
        // First hash >= `hash` in the bucket's run
        let (mut a, mut b) = (lo, hi);
        while a < b {
            let mid = a + (b - a) / 2;
            if self.hashes.u32_at(4 * mid) < hash {
                a = mid + 1;
            } else {
                b = mid;
            }
        }
        (a..hi)
            .take_while(move |&i| self.hashes.u32_at(4 * i) == hash)
            .map(move |i| self.records.u32_at(4 * i))
    }
}

/// (Board) A pass over the entries for the translations that begin with one letter ([`PackedDict::walk`]): begun when
/// the first letter of a word is known, long before the word is, and asked for the word at the end
/// ([`PackedDict::walked`]). It keeps four bytes for each of those entries (a tenth of the dictionary at most), not
/// the whole dictionary's.
#[derive(Clone, Debug)]
pub struct Walk {
    /// The first byte of the translations looked for, lower case
    first: u8,
    /// The entry the pass comes to next, and where that lies
    entry: usize,
    at: usize,
    /// What was read of the image last
    block: Vec<u8>,
    /// The entries found: where each lies (24 bits) and the low byte of its translation's hash. In lists of
    /// [`FOUND`], so none is ever copied to grow
    found: Vec<Vec<u32>>,
}

/// The longest translation a [`Walk`] finds.
pub const WALK_TEXT: usize = 255;
/// Entries a list of [`Walk::found`] holds.
const FOUND: usize = 1024;
/// The offsets a [`Walk`] can keep: below this (16 MB of entries).
const WALK_BLOB: usize = 1 << 24;

impl Walk {
    /// A pass for the words that begin as `word` does, whatever the case. `None` for no word, or one too long.
    pub fn new(word: &str) -> Option<Self> {
        let &first = word.as_bytes().first()?;
        (word.len() <= WALK_TEXT).then(|| Self {
            first: first.to_ascii_lowercase(),
            entry: 0,
            at: 0,
            block: Vec::new(),
            found: Vec::new(),
        })
    }

    /// Whether this pass finds `word`.
    pub fn finds(&self, word: &str) -> bool {
        word.len() <= WALK_TEXT
            && word.as_bytes().first().map(u8::to_ascii_lowercase) == Some(self.first)
    }
}

/// The byte of a translation a [`Walk`] keeps: of its hash in lower case.
fn mark(text: &[u8]) -> u8 {
    let h = fnv(text.iter().map(u8::to_ascii_lowercase));
    (h ^ (h >> 16)) as u8
}

/// A packed dictionary, borrowed from its image (mapped whole, or read through a page window).
#[derive(Clone, Copy)]
pub struct PackedDict<'a> {
    version: u32,
    /// The header's CRC-32 of everything after it, and the image's length: its identity
    crc: u32,
    total: u32,
    max_len: usize,
    entries: Table<'a>,
    words: Table<'a>,
    blob: Bytes<'a>,
}

impl core::fmt::Debug for PackedDict<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PackedDict")
            .field("version", &self.version)
            .field("entries", &self.entries.count)
            .field("words", &self.words.count)
            .finish_non_exhaustive()
    }
}

impl<'a> PackedDict<'a> {
    /// Open an image: check the header, the bounds of every table and (with `check_crc`) the CRC. Opening costs
    /// the header and, with the CRC, one pass over the image.
    pub fn open(image: &'a [u8], check_crc: bool) -> Result<Self, Error> {
        Self::open_bytes(Col::Mem(image), check_crc)
    }

    /// Open an image read through `pages` (the brain's page window over the dictionary partition). Lookups give
    /// the same answers as from [`Self::open`]; each reads the image a few bytes at a time.
    pub fn open_pages(pages: &'a dyn Pages, check_crc: bool) -> Result<Self, Error> {
        Self::open_bytes(Col::paged(pages, 0, pages.len()), check_crc)
    }

    fn open_bytes(image: Bytes<'a>, check_crc: bool) -> Result<Self, Error> {
        if image.len() < HEADER_LEN {
            return Err(Error::Truncated);
        }
        let mut head = [0u8; HEADER_LEN];
        image.read(0, &mut head);
        if &head[..4] != MAGIC {
            return Err(Error::Magic);
        }
        let h = |i: usize| u32_at(&head, i);
        if h(1) != FORMAT_VERSION {
            return Err(Error::Version(h(1)));
        }
        let total = h(16) as usize;
        if image.len() < total || total < HEADER_LEN {
            return Err(Error::Truncated);
        }
        let image = image.slice(0..total);
        if check_crc && steno_pages::crc32(&image, HEADER_LEN..total) != h(17) {
            return Err(Error::Crc);
        }
        let slice = |off: u32, words: usize| -> Result<Bytes<'a>, Error> {
            let off = off as usize;
            let end = words
                .checked_mul(4)
                .and_then(|n| n.checked_add(off))
                .ok_or(Error::Bounds)?;
            image.try_slice(off..end).ok_or(Error::Bounds)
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
            .try_slice(blob_off..blob_off + h(15) as usize)
            .ok_or(Error::Bounds)?;
        let dict = Self {
            version: h(2),
            crc: h(17),
            total: h(16),
            max_len: h(4) as usize,
            entries,
            words,
            blob,
        };
        // Bucket ends and record offsets stay in range, so lookups cannot index out of the image. (A pass over the
        // tables: about 2 MB of an 8 MB image, read once at boot.)
        for t in [&dict.entries, &dict.words] {
            let (buckets, records) = (t.buckets.cast::<u32>(), t.records.cast::<u32>());
            let (Some(buckets), Some(records)) = (buckets, records) else {
                // Not 4-aligned in memory: read byte-wise
                for i in 0..=(1usize << t.bits) {
                    if t.buckets.u32_at(4 * i) as usize > t.count {
                        return Err(Error::Bounds);
                    }
                }
                for i in 0..t.count {
                    if t.records.u32_at(4 * i) as usize >= dict.blob.len() {
                        return Err(Error::Bounds);
                    }
                }
                if t.buckets.u32_at(4 << t.bits) as usize != t.count {
                    return Err(Error::Bounds);
                }
                continue;
            };
            if buckets.get(1 << t.bits) as usize != t.count
                || buckets.iter().any(|b| b as usize > t.count)
                || records.iter().any(|r| r as usize >= dict.blob.len())
            {
                return Err(Error::Bounds);
            }
        }
        Ok(dict)
    }

    /// How the theory writes strokes: the packed notation, Plover's when there is none.
    pub fn notation(&self, layout: Layout) -> Notation {
        self.get(&[NOTATION_FILE])
            .and_then(|text| Notation::from_json(layout.clone(), &text).ok())
            .unwrap_or_else(|| Notation::plain(layout))
    }

    /// keymux's session options as packed: `(spaces_after, start_attached, start_capitalized)`.
    pub fn session_options(&self) -> Option<(bool, bool, bool)> {
        let text = self.get(&[OPTIONS])?;
        let flag = |i: usize| text.as_bytes().get(i) == Some(&b'1');
        Some((flag(0), flag(1), flag(2)))
    }

    /// The dictionary version the packer was given.
    pub const fn version(&self) -> u32 {
        self.version
    }

    /// The header's CRC-32 of the image after the header: with [`Self::total_len`], which image this is (the
    /// packer makes the same image from the same input).
    pub const fn crc(&self) -> u32 {
        self.crc
    }

    /// The image's length in bytes.
    pub const fn total_len(&self) -> u32 {
        self.total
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

    /// The entry record at `at`: where its strokes start in the blob and how many, and its text's range.
    fn entry(&self, at: u32) -> Option<(usize, usize, core::ops::Range<usize>)> {
        let at = at as usize;
        let n = self.blob.try_get(at)? as usize;
        let len_at = at + 1 + 4 * n;
        let mut len = [0u8; 2];
        if len_at + 2 > self.blob.len() {
            return None;
        }
        self.blob.read(len_at, &mut len);
        let text = len_at + 2..len_at + 2 + u16::from_le_bytes(len) as usize;
        (text.end <= self.blob.len()).then_some((at + 1, n, text))
    }

    /// Every entry (the metadata ones included), in hash order: for checks and reverse lookups on the host.
    pub fn iter(&self) -> impl Iterator<Item = (Vec<u32>, Txt<'a>)> + '_ {
        (0..self.entries.count).filter_map(move |i| {
            let (strokes, n, text) = self.entry(self.entries.records.u32_at(4 * i))?;
            Some((
                (0..n).map(|k| self.blob.u32_at(strokes + 4 * k)).collect(),
                self.blob.text(text),
            ))
        })
    }

    /// Every outline whose translation is `word`, ignoring ASCII case: `found(strokes, exact)`, `exact` when the case
    /// matches too. The whole pass at once ([`Walk`]).
    pub fn outlines_of(&self, word: &str, found: impl FnMut(&[u32], bool)) {
        if let Some(mut walk) = Walk::new(word) {
            while !self.walk(&mut walk) {}
            self.walked(&walk, word, found);
        }
    }

    /// (Board) One block (8 KB) further with the pass `walk`; true when it is over. The whole pass reads every byte of
    /// the entries (megabytes of flash): the brain's loop cannot be away for that, so it takes it block by block
    /// between its link's transfers.
    pub fn walk(&self, walk: &mut Walk) -> bool {
        let Walk {
            first,
            entry,
            at,
            block,
            found,
        } = walk;
        let over = self.blob.len().min(WALK_BLOB);
        if *entry >= self.entries.count || *at >= over {
            block.clear();
            block.shrink_to_fit();
            return true;
        }
        let base = *at;
        block.resize(SCAN_BLOCK.min(self.blob.len() - base), 0);
        self.blob.read(base, block);
        while *entry < self.entries.count && *at < over {
            let head = block.get(*at - base..).unwrap_or_default();
            let Some(len_at) = head.first().map(|&n| 1 + 4 * usize::from(n)) else {
                break;
            };
            let Some(len) = head
                .get(len_at..len_at + 2)
                .map(|l| usize::from(u16::from_le_bytes([l[0], l[1]])))
            else {
                break;
            };
            // A translation too long to be looked for is stepped over; any other is read whole
            if len <= WALK_TEXT {
                let Some(text) = head.get(len_at + 2..len_at + 2 + len) else {
                    break;
                };
                if text.first().map(u8::to_ascii_lowercase) == Some(*first) {
                    if found.last().is_none_or(|l| l.len() == FOUND) {
                        found.push(Vec::with_capacity(FOUND));
                    }
                    if let Some(list) = found.last_mut() {
                        list.push((*at as u32) << 8 | u32::from(mark(text)));
                    }
                }
            }
            *at += len_at + 2 + len;
            *entry += 1;
        }
        // No entry's head and text are longer than a block: nothing read at all is an image cut short
        if *at == base {
            *entry = self.entries.count;
        }
        *entry >= self.entries.count
    }

    /// What the pass `walk` (over) has for `word`, as [`Self::outlines_of`].
    pub fn walked(&self, walk: &Walk, word: &str, mut found: impl FnMut(&[u32], bool)) {
        let wanted = mark(word.as_bytes());
        for &entry in walk.found.iter().flatten().filter(|&&e| e as u8 == wanted) {
            let Some((strokes, n, text)) = self.entry(entry >> 8) else {
                continue;
            };
            if text.len() != word.len() {
                continue;
            }
            let text = self.blob.text(text);
            if text.eq_ignore_ascii_case(word) {
                let strokes: Vec<u32> = (0..n).map(|k| self.blob.u32_at(strokes + 4 * k)).collect();
                if strokes.first().is_some_and(|&s| s < META) {
                    found(&strokes, *text == *word);
                }
            }
        }
    }

    /// The translation of `strokes`.
    pub fn get(&self, strokes: &[u32]) -> Option<Txt<'a>> {
        if strokes.is_empty() || strokes.len() > 255 {
            return None;
        }
        self.entries
            .candidates(outline_hash(strokes))
            .find_map(|at| {
                let (at, n, text) = self.entry(at)?;
                (n == strokes.len()
                    && strokes
                        .iter()
                        .enumerate()
                        .all(|(k, &s)| self.blob.u32_at(at + 4 * k) == s))
                .then(|| self.blob.text(text))
            })
    }
}

impl Dictionary for PackedDict<'_> {
    fn lookup(&self, strokes: &[u32]) -> Option<Txt<'_>> {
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
            let at = at as usize;
            let n = self.blob.try_get(at)? as usize;
            if at + 1 + n + 4 > self.blob.len() {
                return None;
            }
            self.blob
                .eq_at(at + 1, word.as_bytes())
                .then(|| (n == word.len()).then(|| self.blob.u32_at(at + 1 + n)))?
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

impl Spellings for PackedDict<'_> {
    fn spelled(&self, strokes: &[u32]) -> Option<String> {
        self.get(&meta_key(SPELLED, strokes))
            .map(|t| String::from(&*t))
    }
    fn vowel(&self, bits: u32, chord: u32) -> Option<String> {
        self.get(&[VOWEL, bits, chord]).map(|t| String::from(&*t))
    }
    fn agrees(&self, strokes: &[u32]) -> bool {
        self.get(&meta_key(AGREES, strokes)).is_some()
    }
}

/// Builds an image from dictionaries given in priority order.
#[derive(Default)]
pub struct Builder {
    /// The entries that are not outlines (see [`META`])
    meta: alloc::collections::BTreeMap<Vec<u32>, String>,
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

    /// The theory's notation: its file's text, and the dictionary files' texts when their keys are spelled in it
    /// (`"spelled": "keys"`), for the outlines they spell their own way.
    pub fn set_notation<'t>(
        &mut self,
        layout: &Layout,
        file: &str,
        dictionaries: impl IntoIterator<Item = &'t str>,
    ) -> Result<(), String> {
        let mut notation = Notation::from_json(layout.clone(), file)?;
        if notation.spells_keys() {
            for text in dictionaries {
                notation.learn_keys(text);
            }
        }
        let (spelled, vowels) = notation.exceptions();
        let strict = notation.is_strict();
        for (strokes, text) in spelled {
            self.meta.insert(meta_key(SPELLED, &strokes), text);
        }
        for ((bits, chord), text) in vowels {
            self.meta.insert(alloc::vec![VOWEL, bits, chord], text);
        }
        self.add_notation_file(layout, file, strict)
    }

    /// The options a session starts with (keymux's `spaces_after`, `start_attached`, `start_capitalized`).
    pub fn set_options(
        &mut self,
        spaces_after: bool,
        start_attached: bool,
        start_capitalized: bool,
    ) {
        let flags =
            [spaces_after, start_attached, start_capitalized].map(|f| if f { '1' } else { '0' });
        self.meta
            .insert(alloc::vec![OPTIONS], flags.iter().collect());
    }

    /// The packed image.
    pub fn finish(mut self, version: u32) -> Vec<u8> {
        let mut blob = Vec::new();
        let mut entries: Vec<(u32, u32)> = Vec::new();
        for (strokes, text) in self.entries.iter().chain(&self.meta) {
            if is_deleted(text) && strokes.first().is_none_or(|&s| s < META) {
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

impl Builder {
    /// The notation file as the brain keeps it: without its `outlines` and `agree` lists (kept as entries).
    fn add_notation_file(
        &mut self,
        layout: &Layout,
        file: &str,
        strict: bool,
    ) -> Result<(), String> {
        let mut object: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(file).map_err(|e| alloc::format!("{e}"))?;
        object.remove("outlines");
        if let Some(serde_json::Value::Array(agree)) = object.remove("agree") {
            for strokes in agree
                .iter()
                .filter_map(|raw| layout.parse_strokes(raw.as_str()?))
            {
                self.meta.insert(meta_key(AGREES, &strokes), String::new());
            }
        }
        if strict {
            object.insert(String::from("strict"), serde_json::Value::Bool(true));
        }
        let text = serde_json::to_string(&object).map_err(|e| alloc::format!("{e}"))?;
        if text.len() > 0xFFFF {
            return Err(String::from("the notation file is over 64 KB"));
        }
        self.meta.insert(alloc::vec![NOTATION_FILE], text);
        Ok(())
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
