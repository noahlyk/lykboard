//! The working memory's board additions: the beam's node index as a small hash table, and the deadline.
//!
//! lyk keeps one slot per trie node (868,031 nodes, 7 MB), which the ESP32-S3's 8 MB of PSRAM cannot spare. The
//! slot only says where a node sits in the beam being built, and a beam holds a few thousand nodes at most, so an
//! open-addressing table keyed by node, stamped with the beam's generation like lyk's slots, does the same job in
//! a few tens of KB: a slot of an older generation is empty for this one, exactly as lyk's stamp check reads it.

use super::{Cand, Model, Scratch, St};
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// Readings remembered by run and lock ([`Scratch::remember_readings`]), the oldest forgotten first.
pub struct Memo {
    map: BTreeMap<(Vec<u32>, Option<String>), Vec<Cand>>,
    order: VecDeque<(Vec<u32>, Option<String>)>,
    cap: usize,
    hits: u64,
    misses: u64,
}

impl Memo {
    pub(super) fn get(&mut self, run: &[u32], locked: Option<&str>) -> Option<Vec<Cand>> {
        let key = (run.to_vec(), locked.map(String::from));
        let found = self.map.get(&key).cloned();
        if found.is_some() {
            self.hits += 1;
        } else {
            self.misses += 1;
        }
        found
    }

    pub(super) fn put(&mut self, run: &[u32], locked: Option<&str>, cands: Vec<Cand>) {
        let key = (run.to_vec(), locked.map(String::from));
        if self.map.insert(key.clone(), cands).is_none() {
            self.order.push_back(key);
        }
        while self.order.len() > self.cap {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
    }
}

/// Where each node of the beam being built is in its list of positions: one word an entry, the node in bits 0-23,
/// the beam's stamp (never 0) in bits 24-39 and the index in bits 40-63, so a probe reads eight bytes and the table
/// of a usual beam (4096 entries, 32 KB) stays in the brain's internal RAM ([`Scratch::reserve`]).
///
/// The table has a home of [`START`] entries, enough for a beam of half as many positions, and a wide one for the beam
/// that outgrows it: the next beam starts in the home again. One table that only grew ended up, after the first wide
/// beam, as a quarter megabyte in the PSRAM that every later probe went out to.
pub struct SlotMap {
    entries: Vec<u64>,
    /// The table of a beam that outgrew [`Self::entries`] (empty until one does)
    wide: Vec<u64>,
    /// The current beam is in [`Self::wide`]
    in_wide: bool,
    /// Entries of the current stamp, and that stamp
    used: usize,
    stamp: u16,
}

/// The first size; it doubles while more than half full.
const START: usize = 1 << 12;
/// An entry's node and index are 24 bits each: the trie's size is checked at open ([`super::flat`]), and a beam of
/// 16 million positions does not exist.
pub(crate) const NODE_BITS: u32 = 24;
const LOW: u64 = (1 << NODE_BITS) - 1;

#[inline]
fn spot(node: u32, mask: usize) -> usize {
    // Fibonacci hashing: consecutive node ids spread over the table
    ((node.wrapping_mul(0x9E37_79B9) >> 12) as usize) & mask
}

impl SlotMap {
    pub fn new(_nodes: usize) -> Self {
        Self {
            entries: vec![0; START],
            wide: Vec::new(),
            in_wide: false,
            used: 0,
            stamp: 0,
        }
    }

    /// Forget every entry (the stamp wrapped).
    pub fn reset(&mut self) {
        self.entries.fill(0);
        self.wide.fill(0);
        self.used = 0;
        self.in_wide = false;
    }

    /// Where the home table lies (for the brain's status: is it in internal RAM?).
    pub fn home(&self) -> usize {
        self.entries.as_ptr() as usize
    }

    /// `node`'s place in the beam of `stamp` (not 0): `(its index, false)` when it is there, else it is put at `at`
    /// and `(at, true)`.
    #[inline]
    pub fn find_or_insert(&mut self, node: u32, stamp: u16, at: u32) -> (u32, bool) {
        if stamp != self.stamp {
            self.stamp = stamp;
            self.used = 0;
            // A new beam starts in the home table
            self.in_wide = false;
        }
        let size = if self.in_wide {
            self.wide.len()
        } else {
            self.entries.len()
        };
        if 2 * (self.used + 1) > size {
            self.grow();
        }
        let entries = if self.in_wide {
            &mut self.wide
        } else {
            &mut self.entries
        };
        let mask = entries.len() - 1;
        let key = u64::from(node) | u64::from(stamp) << NODE_BITS;
        let mut i = spot(node, mask);
        loop {
            let e = entries[i];
            if (e >> NODE_BITS) as u16 != stamp {
                entries[i] = key | u64::from(at) << (NODE_BITS + 16);
                self.used += 1;
                return (at, true);
            }
            if e & (LOW | 0xFFFF << NODE_BITS) == key {
                return ((e >> (NODE_BITS + 16)) as u32, false);
            }
            i = (i + 1) & mask;
        }
    }

    /// The current beam's entries move to a table twice the size: the wide one (the home table is left as it is,
    /// for the next beam), which doubles while it must.
    #[cold]
    #[inline(never)]
    fn grow(&mut self) {
        let (from, size) = if self.in_wide {
            let size = 2 * self.wide.len();
            (core::mem::take(&mut self.wide), size)
        } else {
            let size = (2 * self.entries.len()).max(self.wide.len());
            // What the wide table holds is of older beams (a stamp is not used twice between two resets)
            (Vec::new(), size)
        };
        if self.wide.len() != size {
            self.wide = vec![0; size];
        }
        let mask = size - 1;
        let stamp = self.stamp;
        let old: &[u64] = if self.in_wide { &from } else { &self.entries };
        for &e in old
            .iter()
            .filter(|&&e| (e >> NODE_BITS) as u16 == stamp && stamp != 0)
        {
            let mut i = spot((e & LOW) as u32, mask);
            while (self.wide[i] >> NODE_BITS) as u16 == stamp {
                i = (i + 1) & mask;
            }
            self.wide[i] = e;
        }
        self.in_wide = true;
    }
}

/// Positions [`Scratch::reserve`] makes room for. A beam being built by a step passes 1,536 in one step of
/// fourteen and 4,096 in one of ten thousand (lyk's backups, beam 512); its copy for the skips is as long, a round of
/// skips shorter; the root's candidates a few hundred.
const RESERVE_BEAM: usize = 1536;
const RESERVE_ROOTS: usize = 448;
/// A step's result: the beam's width and the finished readings kept beside it ([`super::KEEP_ENDS`]).
pub(super) const LIST: usize = super::BEAM + super::KEEP_ENDS;
/// Lists of [`LIST`] positions kept to be used again ([`Scratch::list`]): a walk has one per token it is deep in a
/// stroke's readings (seven or fewer for 98 of 100 steps), and what it starts from.
const POOL: usize = 7;

/// A list of positions with a home that is reserved once ([`Scratch::reserve`]: on the brain its internal RAM, which no
/// cache stands in front of) and a wide spare for the times it outgrows the home: [`Self::begin`] goes back to the
/// home. A plain `Vec` that grew moved to the PSRAM for good with the first long beam, and from then on every step
/// wrote and read its tens of kilobytes through the 64 KB data cache, pushing the trie's lines out of it.
#[derive(Default)]
pub(super) struct Spill {
    list: Vec<St>,
    spare: Vec<St>,
    spilled: bool,
}

impl Spill {
    /// Empty, in the home.
    #[inline]
    pub fn begin(&mut self) {
        if self.spilled {
            core::mem::swap(&mut self.list, &mut self.spare);
            self.spilled = false;
        }
        self.list.clear();
    }

    #[inline]
    pub fn push(&mut self, s: St) {
        if self.list.len() == self.list.capacity() {
            self.outgrown(1);
        }
        self.list.push(s);
    }

    pub fn extend_from_slice(&mut self, s: &[St]) {
        if self.list.capacity() - self.list.len() < s.len() {
            self.outgrown(s.len());
        }
        self.list.extend_from_slice(s);
    }

    pub fn truncate(&mut self, len: usize) {
        self.list.truncate(len);
    }

    /// Room for `more`: in the spare (the home stays where and as long as it is). A list with no home (never
    /// reserved: the host's) just grows.
    #[cold]
    #[inline(never)]
    fn outgrown(&mut self, more: usize) {
        if self.spilled || self.list.capacity() == 0 {
            self.list.reserve(more);
            return;
        }
        self.spare.clear();
        self.spare
            .reserve((2 * self.list.len()).max(self.list.len() + more));
        self.spare.extend_from_slice(&self.list);
        core::mem::swap(&mut self.list, &mut self.spare);
        self.spilled = true;
    }

    fn reserve(&mut self, n: usize) {
        self.list.reserve_exact(n);
    }

    /// Where the home lies.
    fn home(&self) -> usize {
        if self.spilled {
            self.spare.as_ptr() as usize
        } else {
            self.list.as_ptr() as usize
        }
    }
}

impl core::ops::Deref for Spill {
    type Target = [St];
    #[inline]
    fn deref(&self) -> &[St] {
        &self.list
    }
}

impl core::ops::DerefMut for Spill {
    #[inline]
    fn deref_mut(&mut self) -> &mut [St] {
        &mut self.list
    }
}

/// A hard deadline: `now()` (any monotonic clock, in the caller's unit) must stay below `until`.
#[derive(Clone, Copy, Debug)]
pub struct Deadline {
    pub now: fn() -> u64,
    pub until: u64,
}

impl Scratch {
    /// Working memory for any model (the slot table grows as it needs).
    pub fn new_empty() -> Self {
        Self::new(0)
    }

    /// Room for the usual beams now, so the lists the beam is built in are allocated once and early: on the brain
    /// that is its internal RAM (the allocator's first region), where a read costs no trip through the data cache;
    /// allocated later, after the remembered readings filled it, they would lie in the PSRAM behind that cache.
    pub fn reserve(&mut self) {
        self.beam.reserve(RESERVE_BEAM);
        self.roots.reserve_exact(RESERVE_ROOTS);
        self.frontier.reserve(RESERVE_BEAM + super::KEEP_ENDS);
        self.next.reserve(RESERVE_BEAM + super::KEEP_ENDS);
        while self.pool.len() < POOL {
            self.pool.push(Vec::with_capacity(LIST));
        }
    }

    /// (Board) Where the lists the beam is built in lie ([`Self::reserve`]): the slot table, the beam, the root's
    /// candidates, the two lists of the skips, then the lists kept for the walk. For the brain's status: how many
    /// of them are in its internal RAM.
    pub fn homes(&self) -> Vec<usize> {
        let mut homes = vec![
            self.slots.home(),
            self.beam.home(),
            self.roots.as_ptr() as usize,
            self.frontier.home(),
            self.next.home(),
        ];
        homes.extend(self.pool.iter().map(|l| l.as_ptr() as usize));
        homes
    }

    /// (Board) An empty list for a step's result or a walk's start, one kept from before when there is one.
    #[inline]
    pub(super) fn list(&mut self) -> Vec<St> {
        self.pool.pop().unwrap_or_else(|| Vec::with_capacity(LIST))
    }

    /// (Board) A list is done with: kept for [`Self::list`] when it is one of those (not one that had to grow, which
    /// lies somewhere else by now).
    #[inline]
    pub(super) fn recycle(&mut self, mut list: Vec<St>) {
        if list.capacity() == LIST && self.pool.len() < POOL {
            list.clear();
            self.pool.push(list);
        }
    }

    /// (Board) The caller reads a run again when its reading is cut short ([`Self::expired`]) and has no use for what
    /// was read so far: then no answer is made of it (the keys read back as sounds, which costs as much as a few
    /// steps of the beam).
    pub const fn set_drop_cut(&mut self, on: bool) {
        self.drop_cut = on;
    }

    /// Read the next runs against `deadline` (`None`: no deadline, lyk's behaviour). When it passes, the stroke
    /// being read is dropped and the answer is the best reading of the strokes before it with the rest read back
    /// as keys ([`Model::answer_in`]); the next call goes on from there, so no work is lost.
    pub fn set_deadline(&mut self, deadline: Option<Deadline>) {
        self.deadline = deadline;
        self.budget = None;
        self.expired = false;
        if let Some(names) = self.names.as_mut() {
            names.expired = false;
        }
    }

    /// [`Self::set_deadline`] for a deadline `budget` after the next runs' first look at the clock `now`, which is at
    /// their second step: a run answered from remembered readings, or read in one step, never looks at the clock.
    pub fn set_budget(&mut self, budget: Option<(fn() -> u64, u64)>) {
        self.set_deadline(None);
        self.budget = budget;
    }

    /// (Board) The deadline the runs are read against now, once it has started ([`Self::set_budget`] starts it at the
    /// first look at the clock): for a caller that gives several questions one budget together.
    pub const fn deadline(&self) -> Option<Deadline> {
        self.deadline
    }

    /// Remember the readings of up to `runs` runs read in full (0: remember none): a run asked again (the same word
    /// struck again, the same stroke after other text) is answered from them at once, the same answer as reading it
    /// again. The readings of a run do not depend on the text before it, only their ranking does, and the
    /// remembered ones are every reading that ranking could put first.
    pub fn remember_readings(&mut self, runs: usize) {
        self.memo = (runs > 0).then(|| {
            Box::new(Memo {
                map: BTreeMap::new(),
                order: VecDeque::new(),
                cap: runs,
                hits: 0,
                misses: 0,
            })
        });
    }

    /// Questions answered from remembered readings, and questions that had to be read.
    pub fn memo_counts(&self) -> (u64, u64) {
        self.memo.as_ref().map_or((0, 0), |m| (m.hits, m.misses))
    }

    /// A budget of beam steps for the next runs (`None`: none): the deadline in work instead of time, for tests and
    /// for measuring.
    pub fn set_step_budget(&mut self, steps: Option<u64>) {
        self.step_budget = steps;
        self.expired = false;
        if let Some(names) = self.names.as_mut() {
            names.expired = false;
        }
    }

    /// Whether the last run read ran out of time or steps, the names lane's included (it reads with a working
    /// memory of its own, [`Self::names_scratch`]).
    pub fn expired(&self) -> bool {
        self.expired || self.names.as_ref().is_some_and(|names| names.expired)
    }

    /// (Board) How many times this working memory asked whether there is time left: once before each step of the
    /// beam through a stroke's readings (the names lane's are its own). For measuring.
    pub const fn checks(&self) -> u64 {
        self.checks
    }

    /// How many strokes of the last run were read (all of them unless [`Self::expired`]).
    pub const fn strokes_done(&self) -> usize {
        self.done
    }

    pub(super) fn out_of_time(&mut self) -> bool {
        self.checks += 1;
        if self.expired {
            return true;
        }
        if let Some(left) = self.step_budget.as_mut() {
            if *left == 0 {
                self.expired = true;
                return true;
            }
            *left -= 1;
        }
        // The first look at the clock of a budget starts it
        if let Some((now, budget)) = self.budget.take() {
            self.deadline = Some(Deadline {
                now,
                until: now().saturating_add(budget),
            });
        } else if let Some(d) = self.deadline
            && (d.now)() >= d.until
        {
            self.expired = true;
        }
        self.expired
    }

    /// The names model's working memory, sharing this one's deadline.
    pub(super) fn names_scratch(&mut self) -> &mut Self {
        let (deadline, budget, expired) = (self.deadline, self.step_budget, self.expired);
        let clock = self.budget;
        let names = self.names.get_or_insert_with(|| Box::new(Self::new(0)));
        names.budget = clock;
        names.deadline = deadline;
        names.step_budget = budget;
        names.expired = expired;
        names.drop_cut = self.drop_cut;
        names
    }
}

impl<'a, S: steno_pages::Store<'a>> Model<'a, S> {
    /// Keep `beam` positions per step instead of [`super::BEAM`] (512): a narrower beam is faster and may miss.
    pub const fn set_beam(&mut self, beam: usize) {
        self.beam = if beam == 0 { 1 } else { beam };
        if let Some(names) = self.names.as_mut() {
            names.beam = self.beam;
        }
    }

    pub const fn beam(&self) -> usize {
        self.beam
    }
}

#[cfg(test)]
mod tests {
    use super::{START, SlotMap, Spill, St};

    fn at(node: u32) -> St {
        St {
            node,
            cost: node,
            back: 0,
            used: true,
            trail: 0,
            look: 0,
            gap: 0,
        }
    }

    #[test]
    fn a_beam_that_outgrows_the_home_table_goes_wide_and_the_next_starts_at_home() {
        let mut m = SlotMap::new(0);
        let home = m.home();
        // A long beam: every node found again where it was put
        for i in 0..3000u32 {
            assert_eq!(m.find_or_insert(7 * i + 1, 1, i), (i, true));
        }
        for i in 0..3000u32 {
            assert_eq!(m.find_or_insert(7 * i + 1, 1, 9_999), (i, false));
        }
        assert!(m.in_wide);
        // The next beam is in the home table, which is where and as long as it was, and sees nothing of the last
        assert_eq!(m.find_or_insert(8, 2, 0), (0, true));
        assert_eq!(m.find_or_insert(8, 2, 5), (0, false));
        assert!(!m.in_wide);
        assert_eq!((m.home(), m.entries.len()), (home, START));
        // A longer one still: the wide table again, twice over, none of the first beam's entries in the way
        for i in 0..9000u32 {
            assert_eq!(m.find_or_insert(7 * i + 1, 3, i + 10), (i + 10, true));
        }
        for i in 0..9000u32 {
            assert_eq!(m.find_or_insert(7 * i + 1, 3, 0), (i + 10, false));
        }
        // After a reset (the stamps start over) nothing is left anywhere
        m.reset();
        for i in 0..3000u32 {
            assert_eq!(m.find_or_insert(7 * i + 1, 1, i), (i, true));
        }
        assert_eq!(m.home(), home);
    }

    #[test]
    fn a_list_that_outgrows_its_home_spills_and_comes_back() {
        let mut list = Spill::default();
        list.reserve(8);
        let home = list.home();
        list.begin();
        for n in 0..8 {
            list.push(at(n));
        }
        assert!(!list.spilled);
        // The ninth goes to the spare, with the eight before it, in order
        list.extend_from_slice(&[at(8), at(9)]);
        list.push(at(10));
        assert!(list.spilled);
        assert_eq!(
            list.iter().map(|s| s.node).collect::<Vec<_>>(),
            (0..11).collect::<Vec<_>>()
        );
        list.truncate(3);
        assert_eq!(list.len(), 3);
        // The next use is at home again: the same place, the same room
        list.begin();
        assert!(list.is_empty() && !list.spilled);
        assert_eq!(list.home(), home);
        list.push(at(1));
        assert_eq!(list.home(), home);
        // A list never given a home just grows
        let mut plain = Spill::default();
        plain.begin();
        for n in 0..100 {
            plain.push(at(n));
        }
        assert_eq!(plain.len(), 100);
    }
}
