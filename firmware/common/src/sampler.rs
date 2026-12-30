//! The timer-driven scan: samples taken at exactly the scan rate whatever the executor is doing.
//!
//! The scan used to be a loop in a task: wait for the slot, step the mux and wait for the ADCs (about 50 us of every
//! 125 us, the CPU polling), then the pass. A pass that ran long, or another task's poll, cost the next slot its
//! sample. Here the sampling is a chain of timer compare interrupts (`app/src/sampler.rs`): one at the start of every
//! period, then one a step, each doing what the loop did for that step (check the step before, write the selects,
//! wait the settle time, start the three ADCs, take the finished step's readings) and returning. The CPU is free while
//! the ADCs convert, and the scan task only consumes: every complete scan sits in a ring of [`RING`] scans.
//!
//! This module is the part with no registers in it: the chain's order ([`Chain`], run against a model of the mux, the
//! ADCs and the DMA in `common/tests/sampler.rs`), what the consumer does with what has arrived ([`Reader`]), and the
//! timer arithmetic.
//!
//! **What the consumer does when it is behind.** Every sample goes through the filter, the depth and the learner
//! (`Frontend::step` and `finish`, then `note_visited`), in order. The rapid-trigger engine and everything after it
//! run on the newest sample only: an older one waiting with it is *merged*, which is what a rest pass would have left
//! in the front end. So a pass that took three periods no longer means two periods without a reading; it means two
//! readings that went through the filter and one pass. Nothing is skipped unless the consumer is more than
//! [`MAX_BACKLOG`] scans behind (4 ms; counted, `lost`).
//!
//! **The consumer gives the executor up after every pass** ([`Reader::must_wait`]). The loop did so by waiting for a
//! slot still ahead (`health::ScanHealth::next_deadline`: "the scan task yields every time"); a consumer that takes the
//! next scan whenever one is in the ring never does while its passes are longer than a period, and a full pass is
//! (about 190 us). The USB task then does not run from the first pass of a key edge to the first rest pass after it,
//! and the keyboard report it would have sent (one slot, the latest wins) is replaced by the next: a tap the keymap
//! makes up (a mod-tap's letter: down, and up eight passes later) never reaches the host, and a modifier and its key
//! a pass apart arrive as one report or as the later one alone (`hands/tests/rest.rs`, `timed`).

use crate::clocks::{APB2_DIV, PCLK2_HZ};
use crate::keytable::{NUM_KEYS, SCAN_STEPS};
use crate::scan::step_keys_of;
use crate::timing::{MUX_SETTLE_NS, REPORT_PERIOD_NS, conversion_ns, max_seq_len};

/// Scans the ring holds. A power of two: a slot is `seq % RING` across the counter's wrap.
pub const RING: usize = 32;
/// The most scans the consumer takes from the ring at once; older ones are lost (the slot of the scan in flight and
/// one more are never read: the chain may be writing them).
pub const MAX_BACKLOG: u32 = RING as u32 - 2;
/// The consumer is woken once this many steps of a scan are in the ring, and filters them while the rest convert
/// (as the loop's stepped scan did inside its wait). `SCAN_STEPS`: only when the scan is whole.
pub const WAKE_STEPS: u8 = 6;

const _: () =
    assert!(RING.is_power_of_two() && (WAKE_STEPS as usize) <= SCAN_STEPS && WAKE_STEPS > 0);

/// The timer's clock (TIM8 on APB2: twice the bus clock unless the bus runs at the core's).
pub const TIMER_HZ: u32 = if APB2_DIV == 1 {
    PCLK2_HZ
} else {
    2 * PCLK2_HZ
};
/// One scan period in timer ticks.
pub const PERIOD_TICKS: u32 = ticks(REPORT_PERIOD_NS);
/// Margin over the longest ADC sequence before the next compare.
///
/// Counted from the end of a handler's work (the step started, the step before copied). A step that has not finished
/// by then is waited for in the handler (bounded), as the loop waited.
pub const START_MARGIN_NS: u32 = 250;
pub const GAP_TICKS: u32 = ticks(max_seq_len() * conversion_ns() + START_MARGIN_NS);
/// What a handler takes besides the settle time, at most (entry, the checks, the copy, exit): for the budget only.
pub const HANDLER_NS: u32 = 1_500;
/// A whole scan by this arithmetic, start to the last handler's end.
pub const CHAIN_NS: u32 = SCAN_STEPS as u32
    * (MUX_SETTLE_NS + max_seq_len() * conversion_ns() + START_MARGIN_NS + HANDLER_NS)
    + HANDLER_NS;
/// The other use of ADC1 (the radio board's injected conversion of the cell or the reference, about 18 us,
/// `board/src/wireless.rs`) may start only with this much of the period left and no scan in flight.
pub const QUIET_NS: u32 = 30_000;
pub const QUIET_TICKS: u32 = ticks(QUIET_NS);

const _: () = assert!(
    (TIMER_HZ as u64 * REPORT_PERIOD_NS as u64).is_multiple_of(1_000_000_000),
    "the scan period is not a whole number of timer ticks"
);
const _: () = assert!(PERIOD_TICKS <= 65_536, "TIM8 counts 16 bits");
const _: () = assert!(
    CHAIN_NS + QUIET_NS < REPORT_PERIOD_NS,
    "a scan and the other ADC work do not fit one period"
);

const fn ticks(ns: u32) -> u32 {
    (TIMER_HZ as u64 * ns as u64).div_ceil(1_000_000_000) as u32
}

/// The compare value for the next step: [`GAP_TICKS`] after `cnt`, the counter at the end of the handler's work.
///
/// Around the period's end if need be (a chain that started very late runs on into the next period, which then has
/// no scan).
pub const fn next_compare(cnt: u32) -> u32 {
    (cnt + GAP_TICKS) % PERIOD_TICKS
}

/// The other ADC work may start: no scan in flight and [`QUIET_TICKS`] left before the next one starts.
pub const fn quiet(in_flight: bool, cnt: u32) -> bool {
    !in_flight && cnt + QUIET_TICKS < PERIOD_TICKS
}

/// Whole periods between two scan starts `cycles` apart (rounded), for a period of `period` cycles, and how far
/// from a whole number that was. One period apart: `(1, jitter)`; more: periods with no scan.
pub const fn periods(cycles: u32, period: u32) -> (u32, u32) {
    if period == 0 {
        return (1, 0);
    }
    let n = (cycles + period / 2) / period;
    let whole = n * period;
    (n, cycles.abs_diff(whole))
}

/// What the chain needs of the hardware (`app/src/sampler.rs`: the registers; `common/tests/sampler.rs`: a model).
pub trait Hw {
    /// A scan starts (the strobe, the time).
    fn begin(&mut self);
    /// Every ADC's conversions of `step` are in the buffers (waited for, bounded); `Err`: the ADC that was not.
    ///
    /// # Errors
    /// The index of the ADC whose DMA stream had not moved the step's readings in time.
    fn wait_step(&mut self, step: usize) -> Result<(), usize>;
    /// The selects of `step`, the settle time, the three ADCs started.
    fn convert(&mut self, step: usize);
    /// The reading of `key`, a key of a step that [`Self::wait_step`] has seen done in this scan.
    fn reading(&self, key: usize) -> u16;
    /// The scan is over, whole or not (the DMA flags, the strobe).
    fn end(&mut self);
}

/// What the timer does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// A step converts: compare again [`next_compare`] from now. `taken` steps of this scan are in the ring.
    Step { taken: u8 },
    /// The scan is whole and in the ring: compare at the start of the next period.
    Done,
    /// A step never finished (the ADC's index): the scan is thrown away and the chain stops.
    Fault(usize),
}

/// The chain of one scan: `SCAN_STEPS + 1` compare interrupts.
///
/// Interrupt `k` does, in the loop's order (`Scanner::scan_stepped`): wait for step `k - 1`, select and start step
/// `k`, then take step `k - 1`'s readings while `k` converts. Nothing sits between the select write and SWSTART but
/// the settle time, so a key is sampled as the loop sampled it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Chain {
    step: u8,
}

impl Chain {
    pub const fn new() -> Self {
        Self { step: 0 }
    }

    /// A scan is in flight (between its first interrupt and its last).
    pub const fn in_flight(&self) -> bool {
        self.step != 0
    }

    /// One compare interrupt. `slot`: the ring's row for this scan.
    #[allow(clippy::inline_always)] // compiled into the handler, which is linked into the ITCM
    #[inline(always)]
    pub fn on_compare<H: Hw>(&mut self, hw: &mut H, slot: &mut [u16; NUM_KEYS]) -> Next {
        let k = self.step as usize;
        if k == 0 {
            hw.begin();
        } else if let Err(adc) = hw.wait_step(k - 1) {
            self.step = 0;
            hw.end();
            return Next::Fault(adc);
        }
        if k < SCAN_STEPS {
            hw.convert(k);
        }
        if k != 0 {
            for &key in step_keys_of(k - 1) {
                if let Some(out) = slot.get_mut(key as usize) {
                    *out = hw.reading(key as usize);
                }
            }
        }
        if k < SCAN_STEPS {
            self.step = k as u8 + 1;
            Next::Step { taken: k as u8 }
        } else {
            self.step = 0;
            hw.end();
            Next::Done
        }
    }
}

/// What the consumer does now ([`Reader::plan`]). Scans are numbered from the chain's start, wrapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Scans that were overwritten in the ring, or would be while they are read: never seen.
    pub lost: u32,
    /// Then this many scans from `first` on go through the front end only (merged).
    pub first: u32,
    pub merge: u32,
    /// And this one gets the pass. `None`: nothing has arrived.
    pub newest: Option<Newest>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Newest {
    pub seq: u32,
    /// Still converting: steps are read as the chain publishes them.
    pub in_flight: bool,
}

/// The consumer's place in the stream of scans.
#[derive(Clone, Copy, Debug)]
pub struct Reader {
    next: u32,
    /// A plan with a pass in it was handed out and the consumer has not waited since ([`Self::must_wait`]).
    passed: bool,
}

impl Reader {
    /// Starts at scan `next` (the chain's count of whole scans when the consumer joins).
    pub const fn new(next: u32) -> Self {
        Self {
            next,
            passed: false,
        }
    }

    /// Before the consumer looks for scans again: true once after every plan that had a pass in it. The consumer then
    /// waits for the timer's next word (a scan far enough or whole: at most a period away), out of the executor's run
    /// queue, whatever is in the ring already: every other task gets a turn between two passes, as the loop gave them
    /// one. What waited meanwhile is merged.
    pub const fn must_wait(&mut self) -> bool {
        let passed = self.passed;
        self.passed = false;
        passed
    }

    /// `done`: whole scans so far; `steps`: steps of scan `done` in the ring. Read together (`done` the same before
    /// and after `steps`). The plan is taken as carried out: the next call starts after its newest scan.
    pub const fn plan(&mut self, done: u32, steps: u8) -> Plan {
        // the scan in flight has had its pass already: nothing new until the next one is far enough
        if self.next.wrapping_sub(done) == 1 {
            return Plan {
                lost: 0,
                first: self.next,
                merge: 0,
                newest: None,
            };
        }
        let mut pending = done.wrapping_sub(self.next);
        let lost = pending.saturating_sub(MAX_BACKLOG);
        self.next = self.next.wrapping_add(lost);
        pending -= lost;
        let first = self.next;
        if steps >= WAKE_STEPS {
            self.next = done.wrapping_add(1);
            self.passed = true;
            return Plan {
                lost,
                first,
                merge: pending,
                newest: Some(Newest {
                    seq: done,
                    in_flight: true,
                }),
            };
        }
        if pending == 0 {
            return Plan {
                lost,
                first,
                merge: 0,
                newest: None,
            };
        }
        self.next = done;
        self.passed = true;
        Plan {
            lost,
            first,
            merge: pending - 1,
            newest: Some(Newest {
                seq: done.wrapping_sub(1),
                in_flight: false,
            }),
        }
    }
}

/// The ring's row of scan `seq`.
pub const fn slot_of(seq: u32) -> usize {
    seq as usize % RING
}

/// Scan `seq`'s row still held that scan after it was read: `done` is the count of whole scans read *after* the
/// row. The chain writes the row of scan `done`, so a row is another scan's from `seq + RING` on.
pub const fn intact(seq: u32, done: u32) -> bool {
    done.wrapping_sub(seq) < RING as u32
}
