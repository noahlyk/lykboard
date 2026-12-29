//! Reading a flash partition the ESP32-S3 cannot map whole (ARCHITECTURE.md 5.5, check 3).
//!
//! The ESP32-S3's MMU maps external memory in 64 KB pages, about 32 MB for code, rodata and PSRAM together; the
//! solver's lexicon (37.7 MB) and the packed dictionary (8 MB) do not fit at once. So the brain maps a few pages of a
//! partition at a time into a fixed virtual **window** and remaps the least recently used one on a miss:
//!
//! - [`Pages`]: bytes at an offset of a partition, however they are reached. Single-threaded (the brain reads from
//!   one task): no lock on the read path.
//! - [`Mapper`]: the hardware's part, "make page `p` visible in window slot `s`" (the brain: the ROM's MMU calls;
//!   the host: [`MemMapper`], a copy, for tests and the page-miss count).
//! - [`Window`]: [`Pages`] over a [`Mapper`]: a page table, LRU, counters.
//! - [`Col`]: a column of plain values (`u32`, `u64`, the solver's trie nodes) either in memory that is mapped whole
//!   (`Mem`, the fast path: the host, or a partition small enough to map) or read through [`Pages`] (`Paged`).
//!   Values come out by value, never as references into a page that a later read could unmap.
//! - [`Txt`]: a text read out of a column: borrowed when mapped whole, copied when paged.
//! - [`Store`]: what a reader of columns is generic over, so each kind is compiled on its own: [`Mapped`] (plain
//!   slices ([`Slice`]) and `&str`, no abstraction left on the fast path) or [`Paged`] ([`Col`], [`Pool`], [`Txt`]).

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![allow(
    clippy::cast_possible_truncation,
    clippy::must_use_candidate,
    clippy::missing_panics_doc,
    clippy::doc_markdown,
    clippy::len_without_is_empty,
    clippy::missing_errors_doc,
    clippy::return_self_not_must_use,
    clippy::iter_without_into_iter,
    // The whole-mapped columns must cost what a slice costs; the release profile is opt-level "s", whose inliner
    // does not always see that by itself (solver-bench, docs/solver-bench.md)
    clippy::inline_always
)]

extern crate alloc;

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::marker::PhantomData;
use core::ops::{Deref, Range};

/// The ESP32-S3 MMU page.
pub const PAGE: u32 = 0x1_0000;

/// Bytes of a partition, by offset.
pub trait Pages {
    /// The partition's length.
    fn len(&self) -> u32;
    /// Copy `out.len()` bytes at `offset` into `out`. Panics past the end (callers check their bounds).
    fn read(&self, offset: u32, out: &mut [u8]);
}

/// A partition mapped whole: [`Pages`] over a slice (tests, and the brain when it fits).
pub struct Whole<'a>(pub &'a [u8]);

impl Pages for Whole<'_> {
    fn len(&self) -> u32 {
        self.0.len() as u32
    }
    fn read(&self, offset: u32, out: &mut [u8]) {
        let at = offset as usize;
        out.copy_from_slice(&self.0[at..at + out.len()]);
    }
}

/// The hardware under a [`Window`]: slots of [`PAGE`] bytes in a fixed virtual range, each showing one page of the
/// partition.
pub trait Mapper {
    /// How many slots the window has.
    fn slots(&self) -> usize;
    /// The partition's length.
    fn len(&self) -> u32;
    /// Make page `page` (its offset is `page * PAGE` in the partition) visible in `slot`.
    fn map(&mut self, slot: usize, page: u32);
    /// The bytes `slot` shows now (at least up to the partition's end in its page).
    fn slot(&self, slot: usize) -> &[u8];
}

/// Counters of a [`Window`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Reads (one per value read through the window; a read across a page edge counts twice).
    pub reads: u64,
    /// Reads whose page was not in the window: a remap (on the brain: MMU update and cache refill from flash).
    pub misses: u64,
}

const NONE: u16 = u16::MAX;

struct State<M> {
    mapper: M,
    /// The slot each page is in, `NONE` when none
    slot_of: Vec<u16>,
    /// The page each slot shows, `u32::MAX` when none
    page_in: Vec<u32>,
    /// When each slot was last used (the LRU clock)
    used: Vec<u64>,
    clock: u64,
    /// The slot of the last read: most reads land on the page the one before did
    last: usize,
    stats: Stats,
}

/// [`Pages`] through a window of page slots, least recently used remapped first.
///
/// One reader at a time (a `RefCell`): the brain reads from one task, never from an interrupt handler.
pub struct Window<M: Mapper> {
    state: RefCell<State<M>>,
    len: u32,
}

impl<M: Mapper> Window<M> {
    pub fn new(mapper: M) -> Self {
        let len = mapper.len();
        let pages = len.div_ceil(PAGE) as usize;
        let slots = mapper.slots().clamp(1, NONE as usize - 1);
        Self {
            state: RefCell::new(State {
                mapper,
                slot_of: vec![NONE; pages],
                page_in: vec![u32::MAX; slots],
                used: vec![0; slots],
                clock: 0,
                last: 0,
                stats: Stats::default(),
            }),
            len,
        }
    }

    #[inline]
    fn with<R>(&self, f: impl FnOnce(&mut State<M>) -> R) -> R {
        f(&mut self.state.borrow_mut())
    }

    pub fn stats(&self) -> Stats {
        self.with(|s| s.stats)
    }

    pub fn reset_stats(&self) {
        self.with(|s| s.stats = Stats::default());
    }

    /// Pages in the window now.
    pub fn resident(&self) -> usize {
        self.with(|s| s.page_in.iter().filter(|&&p| p != u32::MAX).count())
    }

    /// Forget every mapping (after the partition was rewritten under it).
    pub fn flush(&self) {
        self.with(|s| {
            s.slot_of.fill(NONE);
            s.page_in.fill(u32::MAX);
            s.used.fill(0);
        });
    }

    /// The mapper, for its own counters.
    pub fn with_mapper<R>(&self, f: impl FnOnce(&M) -> R) -> R {
        self.with(|s| f(&s.mapper))
    }
}

impl<M: Mapper> State<M> {
    /// The slot showing `page`, mapping it there first on a miss.
    fn slot(&mut self, page: u32) -> usize {
        self.clock += 1;
        self.stats.reads += 1;
        if self.page_in[self.last] == page {
            self.used[self.last] = self.clock;
            return self.last;
        }
        let at = self.slot_of[page as usize];
        let slot = if at == NONE {
            self.stats.misses += 1;
            // An empty slot, else the least recently used
            let slot = (0..self.used.len())
                .min_by_key(|&i| (self.page_in[i] != u32::MAX, self.used[i]))
                .unwrap_or(0);
            if let Some(old) = self.slot_of.get_mut(self.page_in[slot] as usize) {
                *old = NONE;
            }
            self.mapper.map(slot, page);
            self.page_in[slot] = page;
            self.slot_of[page as usize] = slot as u16;
            slot
        } else {
            at as usize
        };
        self.used[slot] = self.clock;
        self.last = slot;
        slot
    }
}

impl<M: Mapper> Pages for Window<M> {
    fn len(&self) -> u32 {
        self.len
    }

    fn read(&self, offset: u32, out: &mut [u8]) {
        assert!(
            offset as usize + out.len() <= self.len as usize,
            "read past the partition"
        );
        self.with(|s| {
            let mut done = 0usize;
            while done < out.len() {
                let at = offset + done as u32;
                let (page, within) = (at / PAGE, (at % PAGE) as usize);
                let n = (out.len() - done).min(PAGE as usize - within);
                let slot = s.slot(page);
                out[done..done + n].copy_from_slice(&s.mapper.slot(slot)[within..within + n]);
                done += n;
            }
        });
    }
}

/// A [`Mapper`] over a partition held in memory: each map copies the page into the slot, as the MMU makes it
/// visible. For host tests and for counting page misses (`solver-bench --window`).
pub struct MemMapper<'a> {
    data: &'a [u8],
    slots: Vec<Vec<u8>>,
    /// Maps done
    pub maps: u64,
}

impl<'a> MemMapper<'a> {
    pub fn new(data: &'a [u8], slots: usize) -> Self {
        Self {
            data,
            slots: vec![vec![0; PAGE as usize]; slots.max(1)],
            maps: 0,
        }
    }
}

impl Mapper for MemMapper<'_> {
    fn slots(&self) -> usize {
        self.slots.len()
    }
    fn len(&self) -> u32 {
        self.data.len() as u32
    }
    fn map(&mut self, slot: usize, page: u32) {
        let start = (page * PAGE) as usize;
        let end = (start + PAGE as usize).min(self.data.len());
        let s = &mut self.slots[slot];
        s.fill(0xEE);
        s[..end - start].copy_from_slice(&self.data[start..end]);
        self.maps += 1;
    }
    fn slot(&self, slot: usize) -> &[u8] {
        &self.slots[slot]
    }
}

/// A column of `T`: mapped whole, or read through [`Pages`] at a byte offset.
pub enum Col<'a, T> {
    Mem(&'a [T]),
    Paged {
        pages: &'a dyn Pages,
        /// Byte offset of the first value in the partition
        at: u32,
        /// Values
        len: u32,
        _t: PhantomData<T>,
    },
}

impl<T> Clone for Col<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Col<'_, T> {}

impl<T> Default for Col<'_, T> {
    fn default() -> Self {
        Self::Mem(&[])
    }
}

impl<'a, T: bytemuck::Pod> Col<'a, T> {
    const SIZE: u32 = size_of::<T>() as u32;

    /// `len` values at byte offset `at` of `pages`.
    pub fn paged(pages: &'a dyn Pages, at: u32, len: u32) -> Self {
        Self::Paged {
            pages,
            at,
            len,
            _t: PhantomData,
        }
    }

    #[inline]
    pub const fn len(&self) -> usize {
        match self {
            Self::Mem(s) => s.len(),
            Self::Paged { len, .. } => *len as usize,
        }
    }

    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Value `i`. Panics past the end, as slice indexing does.
    #[inline]
    pub fn get(&self, i: usize) -> T {
        match self {
            Self::Mem(s) => s[i],
            Self::Paged { .. } => self.get_paged(i),
        }
    }

    /// The paged read, out of line: the mapped path stays a bounds check and a load.
    #[cold]
    #[inline(never)]
    fn get_paged(&self, i: usize) -> T {
        let Self::Paged { pages, at, len, .. } = self else {
            unreachable!()
        };
        assert!(i < *len as usize, "index {i} past a column of {len}");
        let mut v = T::zeroed();
        pages.read(at + i as u32 * Self::SIZE, bytemuck::bytes_of_mut(&mut v));
        v
    }

    /// Value `i`, `None` past the end.
    #[inline]
    pub fn try_get(&self, i: usize) -> Option<T> {
        (i < self.len()).then(|| self.get(i))
    }

    /// The values `r`. Panics when `r` is not within the column, as slicing does.
    pub fn slice(&self, r: Range<usize>) -> Self {
        assert!(
            r.start <= r.end && r.end <= self.len(),
            "slice out of range"
        );
        match self {
            Self::Mem(s) => Self::Mem(&s[r]),
            Self::Paged { pages, at, .. } => Self::paged(
                *pages,
                at + r.start as u32 * Self::SIZE,
                (r.end - r.start) as u32,
            ),
        }
    }

    /// The values `r`, `None` when it is not within the column.
    pub fn try_slice(&self, r: Range<usize>) -> Option<Self> {
        (r.start <= r.end && r.end <= self.len()).then(|| self.slice(r))
    }

    /// Every value, in order.
    #[inline]
    pub fn iter(&self) -> Iter<'a, T> {
        match self {
            Self::Mem(s) => Iter::Mem(s.iter()),
            Self::Paged { .. } => Iter::Paged {
                col: *self,
                at: 0,
                end: self.len(),
            },
        }
    }

    /// The slice, when mapped whole.
    pub const fn as_mem(&self) -> Option<&'a [T]> {
        match self {
            Self::Mem(s) => Some(s),
            Self::Paged { .. } => None,
        }
    }

    /// Copy the values `r` into a vector.
    pub fn to_vec(&self, r: Range<usize>) -> Vec<T> {
        match self.slice(r) {
            Self::Mem(s) => s.to_vec(),
            Self::Paged { pages, at, len, .. } => {
                let mut v = vec![T::zeroed(); len as usize];
                pages.read(at, bytemuck::cast_slice_mut(&mut v));
                v
            }
        }
    }
}

impl<T: bytemuck::Pod + Ord> Col<'_, T> {
    /// As `slice::binary_search` (on a column without repeats the index is the same).
    pub fn binary_search(&self, x: &T) -> Result<usize, usize> {
        match self {
            Self::Mem(s) => s.binary_search(x),
            Self::Paged { .. } => {
                let (mut lo, mut hi) = (0, self.len());
                while lo < hi {
                    let mid = lo + (hi - lo) / 2;
                    match self.get(mid).cmp(x) {
                        core::cmp::Ordering::Less => lo = mid + 1,
                        core::cmp::Ordering::Greater => hi = mid,
                        core::cmp::Ordering::Equal => return Ok(mid),
                    }
                }
                Err(lo)
            }
        }
    }
}

impl<'a> Col<'a, u8> {
    /// These bytes as a column of `T`: `None` when the length is not a whole number of `T`s or the start is not
    /// aligned for `T` (in memory; in the partition when paged, the partition being page-aligned).
    pub fn cast<T: bytemuck::Pod>(&self) -> Option<Col<'a, T>> {
        let size = size_of::<T>();
        match self {
            Self::Mem(s) => bytemuck::try_cast_slice(s).ok().map(Col::Mem),
            Self::Paged { pages, at, len, .. } => ((*len as usize).is_multiple_of(size)
                && (*at as usize).is_multiple_of(align_of::<T>()))
            .then(|| Col::paged(*pages, *at, *len / size as u32)),
        }
    }

    /// The byte offset in the partition (paged), or the address (mapped), of the first byte: for alignment checks.
    pub fn start(&self) -> usize {
        match self {
            Self::Mem(s) => s.as_ptr() as usize,
            Self::Paged { at, .. } => *at as usize,
        }
    }

    /// The little-endian `u32` at byte `at`.
    #[inline]
    pub fn u32_at(&self, at: usize) -> u32 {
        match self {
            Self::Mem(s) => u32::from_le_bytes([s[at], s[at + 1], s[at + 2], s[at + 3]]),
            Self::Paged { .. } => {
                let mut b = [0u8; 4];
                self.read(at, &mut b);
                u32::from_le_bytes(b)
            }
        }
    }

    /// Bytes `at..at + out.len()` into `out`. Panics past the end.
    pub fn read(&self, at: usize, out: &mut [u8]) {
        match self {
            Self::Mem(s) => out.copy_from_slice(&s[at..at + out.len()]),
            Self::Paged {
                pages,
                at: base,
                len,
                ..
            } => {
                assert!(at + out.len() <= *len as usize, "read past a column");
                pages.read(base + at as u32, out);
            }
        }
    }

    /// Whether bytes `at..at + other.len()` are `other` (false when they run past the end).
    pub fn eq_at(&self, at: usize, other: &[u8]) -> bool {
        if at + other.len() > self.len() {
            return false;
        }
        match self {
            Self::Mem(s) => &s[at..at + other.len()] == other,
            Self::Paged { .. } => {
                let mut buf = [0u8; 64];
                other.chunks(buf.len()).enumerate().all(|(i, piece)| {
                    let b = &mut buf[..piece.len()];
                    self.read(at + i * 64, b);
                    b == piece
                })
            }
        }
    }

    /// The UTF-8 text in bytes `r`; empty when it is not UTF-8 or past the end.
    pub fn text(&self, r: Range<usize>) -> Txt<'a> {
        if r.start > r.end || r.end > self.len() {
            return Txt::Borrowed("");
        }
        match self {
            Self::Mem(s) => Txt::Borrowed(core::str::from_utf8(&s[r]).unwrap_or("")),
            Self::Paged { .. } => {
                let n = r.end - r.start;
                if n <= INLINE {
                    let mut buf = [0u8; INLINE];
                    self.read(r.start, &mut buf[..n]);
                    if core::str::from_utf8(&buf[..n]).is_ok() {
                        Txt::Inline(n as u8, buf)
                    } else {
                        Txt::Borrowed("")
                    }
                } else {
                    let mut v = vec![0u8; n];
                    self.read(r.start, &mut v);
                    String::from_utf8(v).map_or(Txt::Borrowed(""), Txt::Heap)
                }
            }
        }
    }
}

/// [`Col::iter`]: a slice's own iterator when mapped whole.
pub enum Iter<'a, T> {
    Mem(core::slice::Iter<'a, T>),
    Paged {
        col: Col<'a, T>,
        at: usize,
        end: usize,
    },
}

impl<T: bytemuck::Pod> Iterator for Iter<'_, T> {
    type Item = T;
    #[inline]
    fn next(&mut self) -> Option<T> {
        match self {
            Self::Mem(i) => i.next().copied(),
            Self::Paged { col, at, end } => {
                if *at >= *end {
                    return None;
                }
                *at += 1;
                Some(col.get(*at - 1))
            }
        }
    }
    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = match self {
            Self::Mem(i) => i.len(),
            Self::Paged { at, end, .. } => end - at,
        };
        (n, Some(n))
    }
}

impl<T: bytemuck::Pod> DoubleEndedIterator for Iter<'_, T> {
    fn next_back(&mut self) -> Option<T> {
        match self {
            Self::Mem(i) => i.next_back().copied(),
            Self::Paged { col, at, end } => {
                if *at >= *end {
                    return None;
                }
                *end -= 1;
                Some(col.get(*end))
            }
        }
    }
}

impl<T: bytemuck::Pod> ExactSizeIterator for Iter<'_, T> {}

/// Texts this long or shorter are copied out of a page without a heap allocation.
pub const INLINE: usize = 46;

/// A text read from a column: borrowed when the column is mapped whole, else a copy (always UTF-8).
#[derive(Clone, Debug)]
pub enum Txt<'a> {
    Borrowed(&'a str),
    Inline(u8, [u8; INLINE]),
    Heap(String),
}

impl Deref for Txt<'_> {
    type Target = str;
    #[inline]
    fn deref(&self) -> &str {
        match self {
            Self::Borrowed(s) => s,
            // Checked when made; a failed check here would be a bug, read as empty
            Self::Inline(n, b) => core::str::from_utf8(&b[..*n as usize]).unwrap_or(""),
            Self::Heap(s) => s,
        }
    }
}

impl PartialEq<str> for Txt<'_> {
    fn eq(&self, other: &str) -> bool {
        **self == *other
    }
}

impl PartialEq<&str> for Txt<'_> {
    fn eq(&self, other: &&str) -> bool {
        **self == **other
    }
}

/// What [`Store::Col`] is: a column of plain values read by index. Plain slices are one (the whole-mapped fast
/// path, every call a slice's own), [`Col`] the other.
pub trait Column<T>: Copy {
    type Iter: DoubleEndedIterator<Item = T> + ExactSizeIterator;
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Value `i`. Panics past the end.
    fn get(&self, i: usize) -> T;
    /// The values `r`. Panics when `r` is not within the column.
    fn slice(&self, r: Range<usize>) -> Self;
    /// The values `r` as a plain slice when the column is in memory, `None` when it is read through pages: a loop
    /// over a slice asks nothing of the column per value. Panics when `r` is not within the column.
    fn mem(&self, r: Range<usize>) -> Option<&[T]>;
    fn iter(&self) -> Self::Iter;
    /// As `slice::binary_search`.
    fn binary_search(&self, x: &T) -> Result<usize, usize>
    where
        T: Ord;
}

/// A slice as a [`Column`] (a newtype, so slices elsewhere keep their own `get` and `iter`): what [`Mapped`] reads,
/// every call inlined to the slice's own.
pub struct Slice<'a, T>(pub &'a [T]);

impl<T> Clone for Slice<'_, T> {
    #[inline(always)]
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Slice<'_, T> {}

impl<'a, T: bytemuck::Pod> Column<T> for Slice<'a, T> {
    type Iter = core::iter::Copied<core::slice::Iter<'a, T>>;
    #[inline(always)]
    fn len(&self) -> usize {
        self.0.len()
    }
    #[inline(always)]
    fn get(&self, i: usize) -> T {
        self.0[i]
    }
    #[inline(always)]
    fn slice(&self, r: Range<usize>) -> Self {
        Slice(&self.0[r])
    }
    #[inline(always)]
    fn mem(&self, r: Range<usize>) -> Option<&[T]> {
        Some(&self.0[r])
    }
    #[inline(always)]
    fn iter(&self) -> Self::Iter {
        self.0.iter().copied()
    }
    #[inline]
    fn binary_search(&self, x: &T) -> Result<usize, usize>
    where
        T: Ord,
    {
        self.0.binary_search(x)
    }
}

impl<'a, T: bytemuck::Pod> Column<T> for Col<'a, T> {
    type Iter = Iter<'a, T>;
    #[inline]
    fn len(&self) -> usize {
        Col::len(self)
    }
    #[inline]
    fn get(&self, i: usize) -> T {
        Col::get(self, i)
    }
    #[inline]
    fn slice(&self, r: Range<usize>) -> Self {
        Col::slice(self, r)
    }
    #[inline(always)]
    fn mem(&self, r: Range<usize>) -> Option<&[T]> {
        match self {
            Col::Mem(s) => Some(&s[r]),
            Col::Paged { .. } => None,
        }
    }
    #[inline]
    fn iter(&self) -> Self::Iter {
        Col::iter(self)
    }
    fn binary_search(&self, x: &T) -> Result<usize, usize>
    where
        T: Ord,
    {
        Col::binary_search(self, x)
    }
}

/// A pool of UTF-8 texts end to end: a `&str` when mapped whole, else bytes read through pages.
#[derive(Clone, Copy)]
pub enum Pool<'a> {
    Mem(&'a str),
    Paged(Col<'a, u8>),
}

impl<'a> Pool<'a> {
    /// The text in bytes `r`.
    #[inline]
    pub fn text(&self, r: Range<usize>) -> Txt<'a> {
        match self {
            Self::Mem(pool) => Txt::Borrowed(&pool[r]),
            Self::Paged(pool) => pool.text(r),
        }
    }
}

/// How a reader's columns are stored, chosen once at its type.
///
/// The reader is compiled once per kind, so the whole-mapped kind ([`Mapped`]) reads plain slices with no dispatch at all and the paged kind ([`Paged`]) goes
/// through [`Col`] (which still reads a section mapped whole, a pinned one, as a slice).
pub trait Store<'a>: Copy + 'a {
    /// A column of `T`.
    type Col<T: bytemuck::Pod>: Column<T>;
    /// A text pool.
    type Pool: Copy;
    /// A text read from a pool.
    type Text: Deref<Target = str>;
    /// A column as this kind holds it, `None` when it cannot (a paged column for [`Mapped`]).
    fn col<T: bytemuck::Pod>(col: Col<'a, T>) -> Option<Self::Col<T>>;
    /// A pool as this kind holds it.
    fn pool(pool: Pool<'a>) -> Option<Self::Pool>;
    /// The text in bytes `r` of `pool`.
    fn text(pool: Self::Pool, r: Range<usize>) -> Self::Text;
    /// A text as a [`Txt`].
    fn txt(text: Self::Text) -> Txt<'a>;
}

/// Mapped whole: slices and `&str`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Mapped;

/// Read through pages (or pinned sections mapped whole): [`Col`], [`Pool`], [`Txt`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Paged;

impl<'a> Store<'a> for Mapped {
    type Col<T: bytemuck::Pod> = Slice<'a, T>;
    type Pool = &'a str;
    type Text = &'a str;
    fn col<T: bytemuck::Pod>(col: Col<'a, T>) -> Option<Slice<'a, T>> {
        col.as_mem().map(Slice)
    }
    fn pool(pool: Pool<'a>) -> Option<&'a str> {
        match pool {
            Pool::Mem(s) => Some(s),
            Pool::Paged(b) => core::str::from_utf8(b.as_mem()?).ok(),
        }
    }
    #[inline(always)]
    fn text(pool: &'a str, r: Range<usize>) -> &'a str {
        &pool[r]
    }
    #[inline(always)]
    fn txt(text: &'a str) -> Txt<'a> {
        Txt::Borrowed(text)
    }
}

impl<'a> Store<'a> for Paged {
    type Col<T: bytemuck::Pod> = Col<'a, T>;
    type Pool = Pool<'a>;
    type Text = Txt<'a>;
    fn col<T: bytemuck::Pod>(col: Col<'a, T>) -> Option<Col<'a, T>> {
        Some(col)
    }
    fn pool(pool: Pool<'a>) -> Option<Pool<'a>> {
        Some(pool)
    }
    #[inline]
    fn text(pool: Pool<'a>, r: Range<usize>) -> Txt<'a> {
        pool.text(r)
    }
    #[inline]
    fn txt(text: Txt<'a>) -> Txt<'a> {
        text
    }
}

/// CRC-32/ISO-HDLC (zlib), fed in pieces: the solver's and the dictionary's image checks over [`Pages`].
#[derive(Clone, Copy, Debug)]
pub struct Crc32(u32);

impl Default for Crc32 {
    fn default() -> Self {
        Self::new()
    }
}

impl Crc32 {
    pub const fn new() -> Self {
        Self(0xFFFF_FFFF)
    }
    pub fn update(&mut self, data: &[u8]) {
        for &b in data {
            self.0 ^= u32::from(b);
            for _ in 0..8 {
                self.0 = if self.0 & 1 != 0 {
                    0xEDB8_8320 ^ (self.0 >> 1)
                } else {
                    self.0 >> 1
                };
            }
        }
    }
    pub const fn finish(self) -> u32 {
        !self.0
    }
}

/// The CRC-32 of bytes `r` of `col`, read 4 KB at a time.
pub fn crc32(col: &Col<'_, u8>, r: Range<usize>) -> u32 {
    let mut crc = Crc32::new();
    if let Some(s) = col.as_mem() {
        crc.update(&s[r]);
        return crc.finish();
    }
    let mut buf = [0u8; 4096];
    let mut at = r.start;
    while at < r.end {
        let n = (r.end - at).min(buf.len());
        col.read(at, &mut buf[..n]);
        crc.update(&buf[..n]);
        at += n;
    }
    crc.finish()
}
