//! The brain's solver strokes on a desktop, counted and priced as the ESP32-S3 pays for them.
//!
//! ```text
//! brain-bench --lexicon LEXICON --dict DICT --runs BACKUPS [--step N] [--slips PCT] [--heap llff|tlsf]
//!             [--internal KB,KB] [--slowdown K] [--remap-us U] [--no-slices] [--no-memo] [--limit N] [--host-only]
//! ```
//!
//! - `LEXICON`: `steno-lexicon-pack`'s image of lyk's `05-lyk-solver.bin`; `DICT`: `steno-dict-pack`'s image of the same
//!   folder; `BACKUPS`: lyk's `out/lyk/02-lyk-backups.json` (outlines its rules make that no dictionary holds: the
//!   solver's), every `N`th. Generated data only: never a tape, never what somebody typed.
//! - The strokes: a dictionary word, then a backup's run, stroke by stroke, one stream (the text before a run is what
//!   the stream typed); `--slips PCT` of the runs get one key of one stroke toggled (a finger that slipped).
//!
//! Every stroke goes through `steno_brain_core`'s `Brain` as the brain's loop drives it (`Brain::stroke`, then
//! `Brain::read_slow` while it reads slowly), three times:
//!
//! 1. **Reference**: no deadline, everything mapped whole. What every other pass must type (a digest per stroke).
//! 2. **Host time**: the same, timed: this machine's time per solver stroke.
//! 3. **The chip's model**: the lexicon and the dictionary read through counting pages laid out as the brain lays
//!    them out (`brain/src/main.rs`: the hottest `LEXICON_RAM` copied into PSRAM, the next `LEXICON_PIN` mapped whole
//!    from flash, the rest through a 64-page window; the dictionary through 32 pages), the ESP32-S3's data cache
//!    (64 KB, 8 ways, 32 B lines) in front of all of it and of the heap's PSRAM region, the heap as esp-alloc lays
//!    it out (first fit over the internal region then the PSRAM region; `llff` also counts the holes each call
//!    walks), and the solver's budgets on a clock that is the sum of what was counted:
//!
//!    ```text
//!    time = reads * (host ns per read * K)                  the core's own work (K: --slowdown, default 60;
//!                                                           --read-ns fixes the product by hand)
//!         + lines fetched from PSRAM * 1.14 us + from flash * 2.32 us     (measured on the board, brain status)
//!         + page remaps * --remap-us (default 30)           MMU entry + 64 KB of cache lines invalidated: unmeasured
//!         + heap calls * 0.4 us + holes walked * 0.05 us    (estimates)
//!    ```
//!
//!    A block the heap puts in PSRAM costs its lines once (written when it is filled); what reading it back misses
//!    is not seen here, so the heap's share is a lower bound.
//!
//! `--ahead MS`: the brain reads each stroke ahead (`Brain::read_ahead`) for MS of the model's time before the stroke
//! comes: the time from a chord's first key up, when the keyboard chip tells the brain of it, to its last. The
//! times are then from the stroke's coming, as ever.
//!
//! `typing digest`: one number for everything the stream types (the reference pass): two builds of the solver that
//! print the same one for the same arguments type the same. The model's pass also prints the longest stretches of
//! a go in which the solver's clock is not looked at (a deadline cannot end a go inside one).
//!
//! Build it as the brain is built, `cargo run --profile brain -p steno-brain-tools --bin brain-bench` (opt-level 3;
//! the workspace's release profile is `s`).
//!
//! Prints counts and times only, never an outline or a word.

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::too_many_lines,
    clippy::items_after_statements,
    clippy::similar_names
)]

use std::alloc::{GlobalAlloc, Layout as MemLayout, System};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use steno_brain_core::link::BrainLink;
use steno_brain_core::steno::{Brain, SOLVER_AHEAD_US, SOLVER_BUDGET_US, SOLVER_SLICE_US, Solver};
use steno_engine::dict::PackedDict;
use steno_engine::layout::Layout;
use steno_pages::Pages;
use steno_solver::{Aligned, Model};

// ---------------------------------------------------------------------------------------------------------------
// What is counted. One thread, so plain cells behind a Sync wrapper.

/// How many counters there are.
const N: usize = 14;
/// Reads of the lexicon by where the bytes live, and of the dictionary.
const READS_RAM: usize = 0;
const READS_PINNED: usize = 1;
const READS_WINDOW: usize = 2;
const READS_DICT: usize = 3;
/// Cache lines fetched: PSRAM (the lexicon's copy), flash, PSRAM (the heap).
const LINES_RAM: usize = 4;
const LINES_FLASH: usize = 5;
const LINES_HEAP: usize = 6;
/// Page-window remaps: lexicon, dictionary.
const REMAPS_LEXICON: usize = 7;
const REMAPS_DICT: usize = 8;
/// Heap calls (alloc and free), bytes asked for, bytes that landed in PSRAM, holes walked (first fit).
const HEAP_CALLS: usize = 9;
const HEAP_BYTES: usize = 10;
const HEAP_PSRAM_BYTES: usize = 11;
const HOLES: usize = 12;
/// Looks at the solver's clock.
const CHECKS: usize = 13;

struct Shared<T>(T);
// SAFETY: the benchmark is one thread
unsafe impl<T> Sync for Shared<T> {}

static COUNT: Shared<[Cell<u64>; N]> = Shared([const { Cell::new(0) }; N]);

fn bump(which: usize, n: u64) {
    let c = &COUNT.0[which];
    c.set(c.get() + n);
}

/// The counters at one moment.
#[derive(Clone, Copy, Default, Debug)]
struct Snap([u64; N]);

fn snap() -> Snap {
    let mut s = [0u64; N];
    for (v, c) in s.iter_mut().zip(&COUNT.0) {
        *v = c.get();
    }
    Snap(s)
}

impl Snap {
    fn since(self, then: Self) -> Self {
        let mut d = [0u64; N];
        for (i, v) in d.iter_mut().enumerate() {
            *v = self.0[i] - then.0[i];
        }
        Self(d)
    }
    fn add(&mut self, o: Self) {
        for (a, b) in self.0.iter_mut().zip(o.0) {
            *a += b;
        }
    }
    const fn reads(self) -> u64 {
        self.0[READS_RAM] + self.0[READS_PINNED] + self.0[READS_WINDOW] + self.0[READS_DICT]
    }
}

/// What the model charges, in nanoseconds.
#[derive(Clone, Copy, Debug)]
struct Price {
    read: f64,
    psram_line: f64,
    flash_line: f64,
    remap: f64,
    heap_call: f64,
    hole: f64,
}

static PRICE: Shared<Cell<Price>> = Shared(Cell::new(Price {
    read: 0.0,
    psram_line: 1140.0,
    flash_line: 2320.0,
    remap: 30_000.0,
    heap_call: 400.0,
    hole: 50.0,
}));

/// The model's time for counts, ns: the core's work, PSRAM lines of the lexicon, flash (lines and remaps), the heap.
fn phases(s: Snap) -> [f64; 4] {
    let p = PRICE.0.get();
    [
        s.reads() as f64 * p.read,
        s.0[LINES_RAM] as f64 * p.psram_line,
        (s.0[LINES_FLASH] as f64).mul_add(
            p.flash_line,
            (s.0[REMAPS_LEXICON] + s.0[REMAPS_DICT]) as f64 * p.remap,
        ),
        (s.0[LINES_HEAP] as f64).mul_add(
            p.psram_line,
            (s.0[HEAP_CALLS] as f64).mul_add(p.heap_call, s.0[HOLES] as f64 * p.hole),
        ),
    ]
}

/// The chip's clock by the model, microseconds: the brain's stopwatch.
fn stopwatch() -> u64 {
    (phases(snap()).iter().sum::<f64>() / 1000.0) as u64
}

/// The solver's deadline clock: the same, and a look at it is counted.
fn solver_clock() -> u64 {
    bump(CHECKS, 1);
    let now = stopwatch();
    stretch(now, usize::from(LOOKED.0.replace(true)));
    now
}

/// The stretches of a go the solver's clock is not looked at in, the longest of each kind since they were last
/// taken, in the model's microseconds: from the go's start to its first look, between two looks, and from the last
/// look to the go's end (a go no look was taken in is all of the last kind). A deadline cannot end a go inside one.
static STRETCH: Shared<[Cell<u64>; 3]> = Shared([const { Cell::new(0) }; 3]);
static LOOKED: Shared<Cell<bool>> = Shared(Cell::new(false));
static LOOK_AT: Shared<Cell<u64>> = Shared(Cell::new(0));

fn stretch(now: u64, kind: usize) {
    let cell = &STRETCH.0[kind];
    cell.set(cell.get().max(now.saturating_sub(LOOK_AT.0.get())));
    LOOK_AT.0.set(now);
}

/// A go begins.
fn go_begins() {
    LOOKED.0.set(false);
    LOOK_AT.0.set(stopwatch());
}

/// A go is over.
fn go_ends() {
    stretch(stopwatch(), 2);
}

/// The page windows' reads and remaps, as the brain's glue hands them to its status.
fn window_io() -> [u64; 4] {
    let s = snap();
    [
        s.0[READS_WINDOW],
        s.0[REMAPS_LEXICON],
        s.0[READS_DICT],
        s.0[REMAPS_DICT],
    ]
}

// ---------------------------------------------------------------------------------------------------------------
// The data cache: 64 KB, 8 ways, 32 B lines, least recently used way replaced.

const WAYS: usize = 8;
const SETS: usize = (64 << 10) / 32 / WAYS;

struct Dcache {
    /// (line + 1, last use) per way of each set
    ways: RefCell<Vec<(u64, u64)>>,
    clock: Cell<u64>,
}

static DCACHE: Shared<Dcache> = Shared(Dcache {
    ways: RefCell::new(Vec::new()),
    clock: Cell::new(0),
});

/// Address spaces (the line number carries them, so they never share a tag).
const AT_RAM: u64 = 1 << 32;
const AT_FLASH: u64 = 2 << 32;
const AT_DICT: u64 = 3 << 32;
const AT_HEAP: u64 = 4 << 32;

/// Touch the bytes `at..at + len`: the lines missed are added to counter `missed`.
fn touch(at: u64, len: usize, missed: usize) {
    let d = &DCACHE.0;
    let Ok(mut ways) = d.ways.try_borrow_mut() else {
        return;
    };
    if ways.is_empty() {
        return;
    }
    let last = at + len.max(1) as u64 - 1;
    for line in at >> 5..=last >> 5 {
        let now = d.clock.get() + 1;
        d.clock.set(now);
        let set = (line as usize % SETS) * WAYS;
        let ways = &mut ways[set..set + WAYS];
        if let Some(w) = ways.iter_mut().find(|w| w.0 == line + 1) {
            w.1 = now;
            continue;
        }
        bump(missed, 1);
        if let Some(w) = ways.iter_mut().min_by_key(|w| w.1) {
            *w = (line + 1, now);
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The heap as esp-alloc lays it out: an internal region, then the PSRAM region, first fit in address order.

struct HeapSim {
    /// Per region (the internal ones in the order esp-alloc was given them, the PSRAM last): its free stretches
    /// (start, length), by start
    holes: Vec<Vec<(u32, u32)>>,
    /// Real pointer to (region, start, length)
    live: HashMap<usize, (u8, u32, u32)>,
    /// Count the holes a call walks (LLFF); TLSF walks none
    walk: bool,
    /// Bytes of the PSRAM in use, the most there were at once, and calls that found no room in any region (the
    /// chip's allocator fails there, and a failed allocation is a panic: the brain restarts)
    psram_used: u32,
    psram_peak: u32,
    no_room: u64,
    no_room_bytes: u32,
}

static HEAP_ON: AtomicBool = AtomicBool::new(false);
static HEAP_BUSY: Shared<Cell<bool>> = Shared(Cell::new(false));
static HEAP: Shared<RefCell<Option<HeapSim>>> = Shared(RefCell::new(None));

impl HeapSim {
    fn new(internal: &[u32], psram: u32, walk: bool) -> Self {
        Self {
            holes: internal
                .iter()
                .chain([&psram])
                .map(|&size| vec![(0, size)])
                .collect(),
            live: HashMap::new(),
            walk,
            psram_used: 0,
            psram_peak: 0,
            no_room: 0,
            no_room_bytes: 0,
        }
    }

    /// Whether region `r` is the PSRAM.
    const fn psram(&self, r: usize) -> bool {
        r + 1 == self.holes.len()
    }

    /// The first `n` holes of region `r` are walked.
    fn walked(&self, r: usize, n: usize) {
        if !self.walk {
            return;
        }
        bump(HOLES, n as u64);
        if self.psram(r) {
            // A hole's head is in the PSRAM itself
            for h in &self.holes[r][..n] {
                touch(AT_HEAP + u64::from(h.0), 8, LINES_HEAP);
            }
        }
    }

    fn alloc(&mut self, ptr: usize, size: usize) {
        let size = (size.max(8).next_multiple_of(4)) as u32;
        bump(HEAP_CALLS, 1);
        bump(HEAP_BYTES, u64::from(size));
        for r in 0..self.holes.len() {
            let Some(at) = self.holes[r].iter().position(|h| h.1 >= size) else {
                self.walked(r, self.holes[r].len());
                continue;
            };
            self.walked(r, at + 1);
            let (start, len) = self.holes[r][at];
            if len - size < 8 {
                self.holes[r].remove(at);
            } else {
                self.holes[r][at] = (start + size, len - size);
            }
            if self.psram(r) {
                self.psram_used += size;
                self.psram_peak = self.psram_peak.max(self.psram_used);
                bump(HEAP_PSRAM_BYTES, u64::from(size));
                // Filled once: its lines come into the cache
                touch(AT_HEAP + u64::from(start), size as usize, LINES_HEAP);
            }
            self.live.insert(ptr, (r as u8, start, size));
            return;
        }
        self.no_room += 1;
        self.no_room_bytes = self.no_room_bytes.max(size);
    }

    fn free(&mut self, ptr: usize) {
        let Some((r, start, size)) = self.live.remove(&ptr) else {
            return;
        };
        let r = usize::from(r);
        bump(HEAP_CALLS, 1);
        if self.psram(r) {
            self.psram_used -= size;
        }
        let at = self.holes[r].partition_point(|h| h.0 < start);
        self.walked(r, at);
        let holes = &mut self.holes[r];
        holes.insert(at, (start, size));
        if at + 1 < holes.len() && holes[at].0 + holes[at].1 == holes[at + 1].0 {
            holes[at].1 += holes[at + 1].1;
            holes.remove(at + 1);
        }
        if at > 0 && holes[at - 1].0 + holes[at - 1].1 == holes[at].0 {
            holes[at - 1].1 += holes[at].1;
            holes.remove(at);
        }
    }
}

struct Counting;

impl Counting {
    fn with(f: impl FnOnce(&mut HeapSim)) {
        if !HEAP_ON.load(Ordering::Relaxed) || HEAP_BUSY.0.replace(true) {
            return;
        }
        if let Ok(mut heap) = HEAP.0.try_borrow_mut()
            && let Some(heap) = heap.as_mut()
        {
            f(heap);
        }
        HEAP_BUSY.0.set(false);
    }
}

// SAFETY: every call is the system allocator's; the model beside it only counts
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: MemLayout) -> *mut u8 {
        // SAFETY: the caller's contract, passed on
        let p = unsafe { System.alloc(layout) };
        Self::with(|h| h.alloc(p as usize, layout.size()));
        p
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: MemLayout) {
        Self::with(|h| h.free(ptr as usize));
        // SAFETY: the caller's contract, passed on
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: MemLayout, new_size: usize) -> *mut u8 {
        // esp-alloc's is the default: a new block, a copy, the old one freed
        // SAFETY: the caller's contract, passed on
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        Self::with(|h| {
            h.alloc(usize::MAX, new_size);
            h.free(ptr as usize);
            if let Some(block) = h.live.remove(&usize::MAX) {
                h.live.insert(p as usize, block);
            }
        });
        p
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

// ---------------------------------------------------------------------------------------------------------------
// The images as the brain reads them.

/// Where a stretch of the lexicon lives on the brain.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Ram,
    Pinned,
    Window,
}

/// A window of `slots` 64 KB pages, the least recently used remapped: only which pages are in it.
struct Lru {
    slots: usize,
    pages: RefCell<Vec<(u32, u64)>>,
    clock: Cell<u64>,
}

impl Lru {
    const fn new(slots: usize) -> Self {
        Self {
            slots,
            pages: RefCell::new(Vec::new()),
            clock: Cell::new(0),
        }
    }
    /// Whether `page` was in the window (else it is mapped now).
    fn hit(&self, page: u32) -> bool {
        let now = self.clock.get() + 1;
        self.clock.set(now);
        let mut pages = self.pages.borrow_mut();
        if let Some(p) = pages.iter_mut().find(|p| p.0 == page) {
            p.1 = now;
            return true;
        }
        if pages.len() < self.slots {
            pages.push((page, now));
        } else if let Some(p) = pages.iter_mut().min_by_key(|p| p.1) {
            *p = (page, now);
        }
        false
    }
    /// The pages of `offset..offset + len` that had to be mapped.
    fn misses(&self, offset: u32, len: usize) -> u64 {
        let last = offset + len.max(1) as u32 - 1;
        (offset >> 16..=last >> 16)
            .filter(|&p| !self.hit(p))
            .count() as u64
    }
}

struct LexiconPages<'a> {
    image: &'a [u8],
    /// (start, end, place), by start; what is in no span is read through the window
    spans: Vec<(u32, u32, Place)>,
    window: Lru,
}

impl Pages for LexiconPages<'_> {
    fn len(&self) -> u32 {
        self.image.len() as u32
    }
    fn read(&self, offset: u32, out: &mut [u8]) {
        let at = self.spans.partition_point(|s| s.0 <= offset);
        let place = at
            .checked_sub(1)
            .map(|k| self.spans[k])
            .filter(|s| offset < s.1)
            .map_or(Place::Window, |s| s.2);
        match place {
            Place::Ram => {
                bump(READS_RAM, 1);
                touch(AT_RAM + u64::from(offset), out.len(), LINES_RAM);
            }
            Place::Pinned => {
                bump(READS_PINNED, 1);
                touch(AT_FLASH + u64::from(offset), out.len(), LINES_FLASH);
            }
            Place::Window => {
                bump(READS_WINDOW, 1);
                bump(REMAPS_LEXICON, self.window.misses(offset, out.len()));
                touch(AT_FLASH + u64::from(offset), out.len(), LINES_FLASH);
            }
        }
        out.copy_from_slice(&self.image[offset as usize..offset as usize + out.len()]);
    }
}

struct DictPages<'a> {
    image: &'a [u8],
    window: Lru,
}

impl Pages for DictPages<'_> {
    fn len(&self) -> u32 {
        self.image.len() as u32
    }
    fn read(&self, offset: u32, out: &mut [u8]) {
        bump(READS_DICT, 1);
        bump(REMAPS_DICT, self.window.misses(offset, out.len()));
        touch(AT_DICT + u64::from(offset), out.len(), LINES_FLASH);
        out.copy_from_slice(&self.image[offset as usize..offset as usize + out.len()]);
    }
}

/// The brain's shares (`brain/src/main.rs`).
const LEXICON_RAM: u32 = 5632 << 10;
const LEXICON_PIN: u32 = 14 << 20;
const LEXICON_SLOTS: usize = 64;
const DICT_SLOTS: usize = 32;

/// Where each hot section of the lexicon lives, as the brain's start decides it.
fn layout_of(image: &[u8], ram: u32) -> Vec<(u32, u32, Place)> {
    let whole = steno_pages::Whole(image);
    let (mut ram_left, mut pin_left) = (ram, LEXICON_PIN);
    let mut spans = Vec::new();
    for (off, len) in steno_solver::pin_plan(&whole, u32::MAX) {
        let span =
            ((off + len).div_ceil(steno_pages::PAGE) - off / steno_pages::PAGE) * steno_pages::PAGE;
        if len <= ram_left {
            ram_left -= len;
            spans.push((off, off + len, Place::Ram));
        } else if span <= pin_left {
            pin_left -= span;
            spans.push((off, off + len, Place::Pinned));
        }
    }
    spans.sort_unstable_by_key(|s| s.0);
    spans
}

// ---------------------------------------------------------------------------------------------------------------
// The strokes.

struct Rng(u64);

impl Rng {
    const fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// The stream: (stroke, whether it belongs to a run of the solver's).
fn stream(
    dict: &PackedDict<'_>,
    backups: &str,
    step: usize,
    slips: u64,
    limit: usize,
) -> Vec<(u32, bool)> {
    let notation = dict.notation(Layout::lyk());
    // Single strokes that type a plain word: what stands between the runs
    let words: Vec<u32> = dict
        .iter()
        .filter(|(s, text)| {
            s.len() == 1 && s[0] < steno_engine::dict::META && !text.contains(['{', '}', '=', '#'])
        })
        .map(|(s, _)| s[0])
        .collect();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut out = Vec::new();
    let mut runs = 0usize;
    for line in backups.lines().step_by(step.max(1)) {
        let Some((outline, _)) = line
            .trim()
            .strip_prefix('"')
            .and_then(|l| l.split_once("\": \""))
        else {
            continue;
        };
        let Some(mut run) = notation.parse_strokes(outline) else {
            continue;
        };
        if runs >= limit {
            break;
        }
        runs += 1;
        if !words.is_empty() {
            out.push((words[(rng.next() % words.len() as u64) as usize], false));
        }
        if rng.next() % 100 < slips {
            // One of the 22 steno keys (not the number key, not the join key) of one stroke, toggled
            let at = (rng.next() % run.len() as u64) as usize;
            let key = 1u32 << (rng.next() % 22);
            if (run[at] ^ key) & 0x3F_FFFF != 0 {
                run[at] ^= key;
            }
        }
        out.extend(run.into_iter().map(|s| (s, true)));
    }
    out
}

/// What one stroke cost.
#[derive(Clone, Copy, Default)]
struct Cost {
    /// The solver was asked
    solver: bool,
    /// Goes at it (1: read in its first budget)
    goes: u32,
    questions: u32,
    /// Host time (the timed pass) or the model's, ns
    ns: f64,
    /// The longest single go, ns
    longest_go: f64,
    /// The longest stretches of a go without a look at the solver's clock, ns ([`STRETCH`])
    stretches: [f64; 3],
    counts: Snap,
    digest: u64,
}

/// One pass of the stream through a brain. `clock`: the time now, ns. `ahead`: each stroke is read ahead for this
/// long before it comes (ns: the time its chord's keys take to come up), when the brain reads ahead at all.
fn pass(
    brain: &mut Brain<'_>,
    strokes: &[(u32, bool)],
    clock: &dyn Fn() -> f64,
    ahead: f64,
) -> Vec<Cost> {
    let mut link = BrainLink::new();
    let mut out = Vec::with_capacity(strokes.len());
    for (i, &(bits, _)) in strokes.iter().enumerate() {
        if ahead > 0.0 {
            // The first key of the chord comes up: the brain is told, and reads until the last one is up
            let from = clock();
            brain.read_ahead(bits);
            while brain.reading_slow() && clock() - from < ahead {
                go_begins();
                brain.read_slow(&mut link, 0);
                go_ends();
            }
        }
        for s in &STRETCH.0 {
            s.set(0);
        }
        let asked = brain.engine.translator.reader().asked.get();
        let (c0, t0) = (snap(), clock());
        go_begins();
        brain.stroke(&mut link, i as u16, bits, 0, 0);
        go_ends();
        let mut longest = clock() - t0;
        let mut goes = 1;
        while brain.reading_slow() {
            let t = clock();
            go_begins();
            brain.read_slow(&mut link, 0);
            go_ends();
            longest = longest.max(clock() - t);
            goes += 1;
        }
        let stretches = [0, 1, 2].map(|k| STRETCH.0[k].get() as f64 * 1000.0);
        let ns = clock() - t0;
        let counts = snap().since(c0);
        let questions = brain.engine.translator.reader().asked.get() - asked;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for frame in link.take_queued() {
            format!("{frame:?}").hash(&mut hasher);
        }
        out.push(Cost {
            solver: questions > 0,
            goes,
            questions,
            ns,
            longest_go: longest,
            stretches,
            counts,
            digest: hasher.finish(),
        });
    }
    out
}

fn percentiles(mut v: Vec<f64>) -> [f64; 6] {
    v.sort_by(f64::total_cmp);
    let n = v.len().max(1);
    let at = |p: usize| v.get((n - 1) * p / 100).copied().unwrap_or(0.0);
    [
        v.iter().sum::<f64>() / n as f64,
        at(50),
        at(90),
        at(95),
        at(99),
        at(100),
    ]
}

fn ms(ns: f64) -> String {
    format!("{:.1}", ns / 1e6)
}

fn line(name: &str, v: Vec<f64>, show: impl Fn(f64) -> String) {
    let p = percentiles(v);
    println!(
        "  {name:<34} mean {:>9}  p50 {:>9}  p90 {:>9}  p95 {:>9}  p99 {:>9}  max {:>9}",
        show(p[0]),
        show(p[1]),
        show(p[2]),
        show(p[3]),
        show(p[4]),
        show(p[5])
    );
}

/// This machine's time since the first call, ns.
fn host_ns() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

/// The kinds of stroke of the mixed stream.
const KINDS: [&str; 7] = [
    "word", "command", "undo", "joined", "fresh", "number", "random",
];

/// `--mix N`: N strokes of every kind on one long history, as a session is (the runs of [`stream`] are the
/// solver's alone): dictionary entries of any length, entries that are commands or macros (a fifth), undo, words
/// then joined strokes, fresh random strokes with joined ones after, number strokes, random strokes. With `modes`
/// the commands include the outline and wrap modes and the lookup and add windows (a modal one stays on until a
/// stroke ends it); without, those entries are left out and no mode is ever on. Each stroke with its kind
/// ([`KINDS`]).
fn mixed_stream(dict: &PackedDict<'_>, n: usize, modes: bool) -> Vec<(u32, usize)> {
    const JOIN: u32 = 1 << 23;
    let entries: Vec<(Vec<u32>, bool)> = dict
        .iter()
        .filter(|(s, _)| s[0] < steno_engine::dict::META)
        .filter(|(_, t)| {
            let t = t.to_ascii_lowercase();
            modes
                || !["outline", "surround", "lookup", "add_translation", "normal"]
                    .iter()
                    .any(|mode| t.contains(mode))
        })
        .map(|(s, t)| {
            let special = t.contains('{') || t.starts_with('=') || t.contains('\\');
            (s, special)
        })
        .collect();
    let special: Vec<usize> = (0..entries.len()).filter(|&i| entries[i].1).collect();
    let mut rng = Rng(0x1234_5678_9ABC_DEF1);
    let keys = |rng: &mut Rng| ((rng.next() as u32) & (rng.next() as u32) & 0x3F_FFFF).max(1);
    let mut seq: Vec<(u32, usize)> = Vec::new();
    while seq.len() < n {
        let entry = |rng: &mut Rng| &entries[(rng.next() % entries.len() as u64) as usize].0;
        match rng.next() % 100 {
            0..40 => seq.extend(entry(&mut rng).iter().map(|&s| (s, 0))),
            40..62 if !special.is_empty() => {
                let at = special[(rng.next() % special.len() as u64) as usize];
                seq.extend(entries[at].0.iter().map(|&s| (s, 1)));
            }
            62..72 => seq.push((1 << 9, 2)),
            72..82 => {
                seq.extend(entry(&mut rng).iter().map(|&s| (s, 0)));
                for _ in 0..=(rng.next() % 3) {
                    seq.push((keys(&mut rng) | JOIN, 3));
                }
            }
            82..88 => {
                seq.push((keys(&mut rng), 4));
                for _ in 0..(rng.next() % 3) {
                    seq.push((keys(&mut rng) | JOIN, 3));
                }
            }
            88..93 => seq.push(((1 << 22) | keys(&mut rng), 5)),
            _ => seq.push((
                ((rng.next() as u32) & (rng.next() as u32) & 0x1FF_FFFF).max(1),
                6,
            )),
        }
    }
    seq
}

/// This machine's time outside the solver (its readings and its key groups), by kind of stroke of the mixed
/// stream, with no deadline: what the engine itself costs (the lower of two passes: the machine has other work).
fn outside<'a>(brain: impl Fn() -> Brain<'a>, seq: &[(u32, usize)]) {
    let mut outside = vec![u64::MAX; seq.len()];
    let mut grouping = steno_brain_core::phases::Grouping::default();
    for _ in 0..2 {
        let mut b = brain();
        let mut link = BrainLink::new();
        for (i, &(bits, _)) in seq.iter().enumerate() {
            let reader = b.engine.translator.reader();
            let inside = reader.counters().solving_us + reader.grouping().us;
            let began = host_ns();
            b.stroke(&mut link, i as u16, bits, 0, 0);
            while b.reading_slow() {
                b.read_slow(&mut link, 0);
            }
            let took = host_ns() - began;
            let reader = b.engine.translator.reader();
            let inside = reader.counters().solving_us + reader.grouping().us - inside;
            outside[i] = outside[i].min(took.saturating_sub(inside));
            let _ = link.take_queued();
        }
        grouping = b.engine.translator.reader().grouping();
    }
    println!(
        "this machine, no deadline: key groups asked {} times, {:.1} ms in all, {:.2} ms the longest; time outside \
         the solver by kind of stroke, us:",
        grouping.asked,
        grouping.us as f64 / 1e6,
        grouping.max_us as f64 / 1e6
    );
    for (kind, name) in KINDS.iter().enumerate() {
        let v: Vec<f64> = (0..seq.len())
            .filter(|&i| seq[i].1 == kind)
            .map(|i| outside[i] as f64)
            .collect();
        if !v.is_empty() {
            line(&format!("{name} ({})", v.len()), v, |ns| {
                format!("{:.1}", ns / 1e3)
            });
        }
    }
}

const USAGE: &str = "brain-bench --lexicon FILE --dict FILE --runs BACKUPS.json [--step N] [--slips PCT] [--limit N] \
                     [--heap llff|tlsf] [--internal KB,KB] [--lexicon-ram KB] [--slowdown K] [--read-ns N] [--remap-us U] \
                     [--ahead MS] [--no-slices] [--no-memo] [--host-only] [--mix N [--no-modes]] [--psram-kb KB]";

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut lexicon, mut dict, mut runs) = (None, None, None);
    let (mut step, mut slips, mut limit) = (3000usize, 0u64, usize::MAX);
    let (mut walk, mut internal_kb, mut ram_kb) = (true, vec![160u32], LEXICON_RAM >> 10);
    let (mut slowdown, mut slices, mut memo, mut host_only) = (60.0f64, true, true, false);
    let (mut read_ns, mut ahead_ms) = (None, 0.0f64);
    let (mut mix, mut modes) = (None, true);
    let mut psram_heap_kb = None;
    while let Some(a) = args.next() {
        let mut number = || -> f64 {
            args.next().and_then(|v| v.parse().ok()).unwrap_or_else(|| {
                eprintln!("{a} takes a number\n{USAGE}");
                std::process::exit(2)
            })
        };
        match a.as_str() {
            "--step" => step = number() as usize,
            "--slips" => slips = number() as u64,
            "--limit" => limit = number() as usize,
            "--internal" => {
                internal_kb = args
                    .next()
                    .map(|v| v.split(',').filter_map(|k| k.parse().ok()).collect())
                    .unwrap_or_default();
            }
            "--lexicon-ram" => ram_kb = number() as u32,
            "--slowdown" => slowdown = number(),
            "--read-ns" => read_ns = Some(number()),
            "--ahead" => ahead_ms = number(),
            "--remap-us" => {
                let mut p = PRICE.0.get();
                p.remap = number() * 1000.0;
                PRICE.0.set(p);
            }
            "--lexicon" => lexicon = args.next(),
            "--dict" => dict = args.next(),
            "--runs" => runs = args.next(),
            "--no-slices" => slices = false,
            "--no-memo" => memo = false,
            "--host-only" => host_only = true,
            "--mix" => mix = Some(number() as usize),
            "--no-modes" => modes = false,
            "--psram-kb" => psram_heap_kb = Some(number() as u32),
            "--heap" => walk = args.next().as_deref() != Some("tlsf"),
            _ => {
                eprintln!("{USAGE}");
                std::process::exit(2);
            }
        }
    }
    let (Some(lexicon), Some(dict), Some(runs)) = (lexicon, dict, runs) else {
        eprintln!("{USAGE}");
        std::process::exit(2)
    };
    let lexicon = Aligned::from_bytes(&std::fs::read(&lexicon).expect("the lexicon image"));
    let dict_image = Aligned::from_bytes(&std::fs::read(&dict).expect("the dictionary image"));
    let backups = std::fs::read_to_string(&runs).expect("the backups");
    let whole_dict = PackedDict::open(dict_image.bytes(), false).expect("the dictionary opens");
    let kinds = mix.map(|n| mixed_stream(&whole_dict, n, modes));
    let strokes = kinds.as_ref().map_or_else(
        || stream(&whole_dict, &backups, step, slips, limit),
        |seq| seq.iter().map(|&(bits, kind)| (bits, kind >= 3)).collect(),
    );
    drop(backups);
    let in_runs = strokes.iter().filter(|s| s.1).count();
    if kinds.is_some() {
        println!(
            "{} strokes of every kind on one history, {}",
            strokes.len(),
            if modes {
                "the outline and wrap modes and the board's windows among the commands"
            } else {
                "no mode ever on"
            }
        );
    } else {
        println!(
            "{} strokes: {} of the solver's runs (every {step}th backup, {slips} % with a slipped key), {} dictionary words between",
            strokes.len(),
            in_runs,
            strokes.len() - in_runs
        );
    }

    let fast_brain = || {
        let model = Model::open_whole(lexicon.bytes(), false).expect("the lexicon opens");
        let mut solver = Solver::new(Some(model));
        if !memo {
            solver.forget_readings();
        }
        Brain::new(
            PackedDict::open(dict_image.bytes(), false).expect("opens"),
            solver,
        )
    };
    // 1 and 2: the reference, then the same timed
    let start = Instant::now();
    let host_clock = || start.elapsed().as_nanos() as f64;
    let reference = pass(&mut fast_brain(), &strokes, &host_clock, 0.0);
    let host = pass(&mut fast_brain(), &strokes, &host_clock, 0.0);
    // What the whole stream typed, as one number: the same stream through another build of the solver must give the
    // same one (`docs/solver-bench.md`)
    let mut typed = std::collections::hash_map::DefaultHasher::new();
    for c in &reference {
        c.digest.hash(&mut typed);
    }
    println!("typing digest {:016x}", typed.finish());
    let solver_strokes = reference.iter().filter(|c| c.solver).count();
    println!(
        "the solver was asked on {solver_strokes} strokes ({:.2} questions each)",
        reference
            .iter()
            .map(|c| f64::from(c.questions))
            .sum::<f64>()
            / solver_strokes.max(1) as f64
    );
    println!("this machine, one thread, per solver stroke, ms:");
    line(
        "time",
        host.iter().filter(|c| c.solver).map(|c| c.ns).collect(),
        |v| format!("{:.3}", v / 1e6),
    );

    if let Some(seq) = &kinds {
        outside(
            || {
                let model = Model::open_whole(lexicon.bytes(), false).expect("the lexicon opens");
                let mut solver = Solver::new(Some(model));
                solver.stopwatch = Some(host_ns);
                let mut brain = Brain::new(
                    PackedDict::open(dict_image.bytes(), false).expect("opens"),
                    solver,
                );
                brain.stopwatch = Some(host_ns);
                brain
            },
            seq,
        );
    }
    if host_only {
        return;
    }
    // 3: the chip's model
    let spans = layout_of(lexicon.bytes(), ram_kb << 10);
    let size_of = |place: Place| -> u32 {
        spans
            .iter()
            .filter(|s| s.2 == place)
            .map(|s| s.1 - s.0)
            .sum()
    };
    let (in_ram, pinned) = (size_of(Place::Ram), size_of(Place::Pinned));
    let lex_pages = LexiconPages {
        image: lexicon.bytes(),
        spans,
        window: Lru::new(LEXICON_SLOTS),
    };
    let dict_pages = DictPages {
        image: dict_image.bytes(),
        window: Lru::new(DICT_SLOTS),
    };
    *DCACHE.0.ways.borrow_mut() = vec![(0, 0); SETS * WAYS];
    // The heap as the brain's start leaves it: the solver's lists first, then the engine
    // (--psram-kb: the heap's PSRAM by hand. This machine's lists and strings have 64-bit heads: what the start
    // leaves in the PSRAM here is some 680 KB more than on the chip, which says 2369 KB free of 2563)
    let psram_kb = psram_heap_kb.unwrap_or(8192 - (in_ram >> 10));
    let internal: Vec<u32> = internal_kb.iter().map(|kb| kb << 10).collect();
    *HEAP.0.borrow_mut() = Some(HeapSim::new(&internal, psram_kb << 10, walk));
    HEAP_ON.store(true, Ordering::Relaxed);
    let model = Model::open_pages(&lex_pages, false).expect("the lexicon opens through pages");
    let mut solver = Solver::new(Some(model));
    if !memo {
        solver.forget_readings();
    }
    solver.clock = Some((solver_clock as fn() -> u64, SOLVER_BUDGET_US));
    solver.stopwatch = Some(stopwatch);
    if slices {
        solver.slow_budget = Some(SOLVER_SLICE_US);
    }
    if ahead_ms > 0.0 {
        solver.ahead_budget = Some(SOLVER_AHEAD_US);
    }
    let mut brain = Brain::new(
        PackedDict::open_pages(&dict_pages, false).expect("opens"),
        solver,
    );
    // As the glue sets it up: the status page of this pass is printed below
    brain.stopwatch = Some(stopwatch);
    brain.io = Some(&window_io);
    // The price of the core's work: what makes the model's compute K times this machine's time over the stream
    // (the reads counted in a pass without a deadline: the reference's own work, read by read)
    let total_host: f64 = host.iter().filter(|c| c.solver).map(|c| c.ns).sum();
    let mut price = PRICE.0.get();
    {
        HEAP_ON.store(false, Ordering::Relaxed);
        let model = Model::open_pages(&lex_pages, false).expect("opens");
        let mut solver = Solver::new(Some(model));
        if !memo {
            solver.forget_readings();
        }
        let mut counted = Brain::new(
            PackedDict::open_pages(&dict_pages, false).expect("opens"),
            solver,
        );
        let trial = pass(&mut counted, &strokes, &|| 0.0, 0.0);
        let reads: u64 = trial
            .iter()
            .filter(|c| c.solver)
            .map(|c| c.counts.reads())
            .sum();
        // (--read-ns: a price fixed by hand, to compare two builds on a machine that is busy with other work)
        price.read = read_ns.unwrap_or_else(|| slowdown * total_host / reads.max(1) as f64);
        HEAP_ON.store(true, Ordering::Relaxed);
    }
    PRICE.0.set(price);
    println!(
        "the chip's model: lexicon {:.1} MB in PSRAM, {:.1} MB mapped whole, the rest through {LEXICON_SLOTS} pages; \
         heap {internal_kb:?} KB internal + {psram_kb} KB PSRAM, {}; a read {:.0} ns of the core ({slowdown} x this machine)",
        f64::from(in_ram) / 1e6,
        f64::from(pinned) / 1e6,
        if walk { "first fit (LLFF)" } else { "TLSF" },
        price.read
    );
    let model_clock = || phases(snap()).iter().sum::<f64>();
    let chip = pass(&mut brain, &strokes, &model_clock, ahead_ms * 1e6);
    HEAP_ON.store(false, Ordering::Relaxed);
    let heap_room = HEAP
        .0
        .borrow()
        .as_ref()
        .map_or((0, 0, 0), |h| (h.psram_peak, h.no_room, h.no_room_bytes));

    let differ = chip
        .iter()
        .zip(&reference)
        .filter(|(a, b)| a.digest != b.digest)
        .count();
    let of = |f: &dyn Fn(&Cost) -> f64| -> Vec<f64> {
        chip.iter().filter(|c| c.solver).map(f).collect()
    };
    let count = |which: usize| of(&|c| c.counts.0[which] as f64);
    println!(
        "the chip by the model, per solver stroke ({} of them):",
        chip.iter().filter(|c| c.solver).count()
    );
    line("stroke to answer, ms", of(&|c| c.ns), ms);
    line("  the core's work, ms", of(&|c| phases(c.counts)[0]), ms);
    line(
        "  PSRAM lines (lexicon), ms",
        of(&|c| phases(c.counts)[1]),
        ms,
    );
    line(
        "  flash lines and remaps, ms",
        of(&|c| phases(c.counts)[2]),
        ms,
    );
    line(
        "  heap (calls, holes, PSRAM), ms",
        of(&|c| phases(c.counts)[3]),
        ms,
    );
    line("longest single go, ms", of(&|c| c.longest_go), ms);
    // Where a go passes its budget: the clock is looked at between two steps of the beam, and nowhere else
    line("  no look: start to first, ms", of(&|c| c.stretches[0]), ms);
    line("  no look: between two, ms", of(&|c| c.stretches[1]), ms);
    line("  no look: last to end, ms", of(&|c| c.stretches[2]), ms);
    let int = |v: f64| format!("{v:.0}");
    line("goes at the stroke", of(&|c| f64::from(c.goes)), int);
    line("questions", of(&|c| f64::from(c.questions)), int);
    line("reads: lexicon in PSRAM", count(READS_RAM), int);
    line("reads: lexicon mapped whole", count(READS_PINNED), int);
    line("reads: lexicon through window", count(READS_WINDOW), int);
    line("reads: dictionary", count(READS_DICT), int);
    line("lines fetched: PSRAM (lexicon)", count(LINES_RAM), int);
    line("lines fetched: flash", count(LINES_FLASH), int);
    line("lines fetched: PSRAM (heap)", count(LINES_HEAP), int);
    line("remaps: lexicon window", count(REMAPS_LEXICON), int);
    line("remaps: dictionary window", count(REMAPS_DICT), int);
    line("heap calls", count(HEAP_CALLS), int);
    line("heap bytes asked for", count(HEAP_BYTES), int);
    line(
        "heap bytes that land in PSRAM",
        count(HEAP_PSRAM_BYTES),
        int,
    );
    line("holes walked", count(HOLES), int);
    let remembered = brain.engine.translator.reader().remembered();
    println!(
        "  remembered readings at the end: {} runs, about {} KB of heap",
        remembered.0,
        remembered.1 >> 10
    );
    println!(
        "  the heap's PSRAM: {} KB of {psram_kb} KB in use at the most; {} allocations found no room anywhere (the \
         largest {} bytes): on the chip the first of those is a panic and a restart",
        heap_room.0 >> 10,
        heap_room.1,
        heap_room.2
    );
    line("looks at the clock", count(CHECKS), int);
    let sliced = chip.iter().filter(|c| c.solver && c.goes > 1).count();
    let mut total = Snap::default();
    chip.iter()
        .filter(|c| c.solver)
        .for_each(|c| total.add(c.counts));
    let share = phases(total);
    let all: f64 = share.iter().sum();
    println!(
        "  read in more than one go: {sliced}; where the time goes: the core {:.0} %, PSRAM lines {:.0} %, flash {:.0} %, heap {:.0} %",
        100.0 * share[0] / all,
        100.0 * share[1] / all,
        100.0 * share[2] / all,
        100.0 * share[3] / all
    );
    line(
        "dictionary strokes, ms",
        chip.iter().filter(|c| !c.solver).map(|c| c.ns).collect(),
        ms,
    );
    // The brain's own account of the same pass, as `lykboard-calib brain status` prints it from the chip
    let longest_go = of(&|c| c.longest_go).into_iter().fold(0.0, f64::max);
    let mut page = brain.phases.page((longest_go / 1e6).ceil() as u32);
    page.set(
        steno_protocol::dict::detail::solver::READ_AHEAD,
        u64::from(brain.read_ahead),
    );
    page.set(
        steno_protocol::dict::detail::solver::READ_AHEAD_DONE,
        u64::from(brain.read_ahead_done),
    );
    println!("the same pass by the brain's own status page:");
    let mut text = String::new();
    let _ = steno_protocol::dict::detail::write_solver(&page, &mut text);
    let grouping = brain.engine.translator.reader().grouping();
    let _ = steno_protocol::dict::detail::write_engine(
        &brain.engine_times.page(&grouping, &brain.holds),
        &mut text,
    );
    for l in text.lines() {
        println!("  {l}");
    }
    println!(
        "strokes whose typing differs from the reference: {differ} of {}",
        chip.len()
    );
    if differ > 0 {
        std::process::exit(1);
    }
}
