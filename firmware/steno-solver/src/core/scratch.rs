//! The working memory's board additions: the beam's node index as a small hash table, and the deadline.
//!
//! lyk keeps one slot per trie node (868,031 nodes, 7 MB), which the ESP32-S3's 8 MB of PSRAM cannot spare. The
//! slot only says where a node sits in the beam being built, and a beam holds a few thousand nodes at most, so an
//! open-addressing table keyed by node, stamped with the beam's generation like lyk's slots, does the same job in
//! a few tens of KB: a slot of an older generation is empty for this one, exactly as lyk's stamp check reads it.

use super::{Cand, Model, Scratch};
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
pub struct SlotMap {
    entries: Vec<u64>,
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
            used: 0,
            stamp: 0,
        }
    }

    /// Forget every entry (the stamp wrapped).
    pub fn reset(&mut self) {
        self.entries.fill(0);
        self.used = 0;
    }

    /// `node`'s place in the beam of `stamp` (not 0): `(its index, false)` when it is there, else it is put at `at`
    /// and `(at, true)`.
    #[inline]
    pub fn find_or_insert(&mut self, node: u32, stamp: u16, at: u32) -> (u32, bool) {
        if stamp != self.stamp {
            self.stamp = stamp;
            self.used = 0;
        }
        if 2 * (self.used + 1) > self.entries.len() {
            self.grow();
        }
        let mask = self.entries.len() - 1;
        let key = u64::from(node) | u64::from(stamp) << NODE_BITS;
        let mut i = spot(node, mask);
        loop {
            let e = self.entries[i];
            if (e >> NODE_BITS) as u16 != stamp {
                self.entries[i] = key | u64::from(at) << (NODE_BITS + 16);
                self.used += 1;
                return (at, true);
            }
            if e & (LOW | 0xFFFF << NODE_BITS) == key {
                return ((e >> (NODE_BITS + 16)) as u32, false);
            }
            i = (i + 1) & mask;
        }
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self) {
        let size = 2 * self.entries.len();
        let old = core::mem::replace(&mut self.entries, vec![0; size]);
        let mask = self.entries.len() - 1;
        for e in old
            .into_iter()
            .filter(|e| (e >> NODE_BITS) as u16 == self.stamp && self.stamp != 0)
        {
            let mut i = spot((e & LOW) as u32, mask);
            while (self.entries[i] >> NODE_BITS) as u16 == self.stamp {
                i = (i + 1) & mask;
            }
            self.entries[i] = e;
        }
    }
}

/// Positions [`Scratch::reserve`] makes room for: a beam being built seldom passes 1,500 (512 kept, their inserts and
/// their matches), the roots and a round of skips a few hundred.
const RESERVE_BEAM: usize = 1536;
const RESERVE_SIDE: usize = 512;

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
        self.roots.reserve(RESERVE_SIDE);
        self.frontier.reserve(RESERVE_BEAM);
        self.next.reserve(RESERVE_SIDE);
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

    /// How many strokes of the last run were read (all of them unless [`Self::expired`]).
    pub const fn strokes_done(&self) -> usize {
        self.done
    }

    pub(super) fn out_of_time(&mut self) -> bool {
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
