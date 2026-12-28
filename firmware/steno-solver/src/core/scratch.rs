//! The working memory's board additions: the beam's node index as a small hash table, and the deadline.
//!
//! lyk keeps one slot per trie node (868,031 nodes, 7 MB), which the ESP32-S3's 8 MB of PSRAM cannot spare. The
//! slot only says where a node sits in the beam being built, and a beam holds a few thousand nodes at most, so an
//! open-addressing table keyed by node, stamped with the beam's generation like lyk's slots, does the same job in
//! a few tens of KB: a slot of an older generation is empty for this one, exactly as lyk's stamp check reads it.

use super::{Model, Scratch};
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

#[derive(Clone, Copy, Default)]
struct Entry {
    node: u32,
    stamp: u32,
    at: u32,
}

/// Where each node of the beam being built is in its list of positions.
pub struct SlotMap {
    entries: Vec<Entry>,
    /// Entries of the current generation, and that generation
    used: usize,
    generation: u32,
}

/// The first size; it doubles while more than half full.
const START: usize = 1 << 12;

fn spot(node: u32, mask: usize) -> usize {
    // Fibonacci hashing: consecutive node ids spread over the table
    (node.wrapping_mul(0x9E37_79B9) as usize) & mask
}

impl SlotMap {
    pub fn new(_nodes: usize) -> Self {
        Self {
            entries: vec![Entry::default(); START],
            used: 0,
            generation: 0,
        }
    }

    /// Forget every entry (the generation counter wrapped).
    pub fn reset(&mut self) {
        self.entries.fill(Entry::default());
        self.used = 0;
    }

    /// `node`'s place in the beam of `generation`: `(its index, false)` when it is there, else it is put at `at`
    /// and `(at, true)`.
    #[inline]
    pub fn find_or_insert(&mut self, node: u32, generation: u32, at: u32) -> (u32, bool) {
        if generation != self.generation {
            self.generation = generation;
            self.used = 0;
        }
        if 2 * (self.used + 1) > self.entries.len() {
            self.grow();
        }
        let mask = self.entries.len() - 1;
        let mut i = spot(node, mask);
        loop {
            let e = &mut self.entries[i];
            if e.stamp != generation {
                *e = Entry {
                    node,
                    stamp: generation,
                    at,
                };
                self.used += 1;
                return (at, true);
            }
            if e.node == node {
                return (e.at, false);
            }
            i = (i + 1) & mask;
        }
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self) {
        let size = 2 * self.entries.len();
        let old = core::mem::replace(&mut self.entries, vec![Entry::default(); size]);
        let mask = self.entries.len() - 1;
        for e in old
            .into_iter()
            .filter(|e| e.stamp == self.generation && self.generation != 0)
        {
            let mut i = spot(e.node, mask);
            while self.entries[i].stamp == self.generation {
                i = (i + 1) & mask;
            }
            self.entries[i] = e;
        }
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

    /// Read the next runs against `deadline` (`None`: no deadline, lyk's behaviour). When it passes, the stroke
    /// being read is dropped and the answer is the best reading of the strokes before it with the rest read back
    /// as keys ([`Model::answer_in`]); the next call goes on from there, so no work is lost.
    pub fn set_deadline(&mut self, deadline: Option<Deadline>) {
        self.deadline = deadline;
        self.expired = false;
        if let Some(names) = self.names.as_mut() {
            names.expired = false;
        }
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
        if let Some(d) = self.deadline
            && (d.now)() >= d.until
        {
            self.expired = true;
        }
        self.expired
    }

    /// The names model's working memory, sharing this one's deadline.
    pub(super) fn names_scratch(&mut self) -> &mut Self {
        let (deadline, budget, expired) = (self.deadline, self.step_budget, self.expired);
        let names = self.names.get_or_insert_with(|| Box::new(Self::new(0)));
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
