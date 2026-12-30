//! The timer-driven scan (`steno_common::sampler`): the chain of compare interrupts against a model of the mux, the
//! three ADCs and their circular DMA buffers; the consumer's plan against a stream of scans; the timer arithmetic.
//!
//! The model is strict about order: a step converts only after the one before was seen done, a key is read only after
//! its step was, and a select write while an ADC converts fails the test. Every scan in the ring is compared with what
//! the fingers "held" in that scan and with what the loop's `keys_from_dma` reads from the same buffers.

// Same pedantic opt-outs as common/src/lib.rs.
#![allow(
    clippy::pedantic,
    clippy::nursery,
    clippy::needless_range_loop,
    clippy::assertions_on_constants,
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::float_cmp,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::map_unwrap_or,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::redundant_closure_for_method_calls,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self
)]
use steno_common::keytable::{
    ADC_SEQ, ADC_SEQ_LEN, KEY_SLOTS, MUX_INPUTS, NUM_KEYS, SCAN_MATRIX, SCAN_STEPS,
};
use steno_common::sampler::{
    CHAIN_NS, Chain, GAP_TICKS, Hw, MAX_BACKLOG, MIN_AHEAD_TICKS, Next, PERIOD_TICKS, QUIET_TICKS,
    RING, Reader, TIMER_HZ, WAKE_STEPS, intact, next_compare, periods, quiet, slot_of,
};
use steno_common::scan::{DMA_LEN, DmaBuffers, KEY_SRC, keys_from_dma, step_keys_of};

struct Rng(u64);

impl Rng {
    const fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as u32
    }

    const fn below(&mut self, n: u32) -> u32 {
        self.next() % n
    }
}

/// What key `key` reads in scan `scan`.
fn truth(scan: u32, key: usize) -> u16 {
    ((scan.wrapping_mul(2_654_435_761) >> 20) as u16 ^ (key as u16 * 37)) & 0x0FFF
}

/// The mux, the ADCs and the DMA: a conversion writes what the selected channel of each mux input shows, at the
/// stream's place in its circular buffer.
struct Model {
    scan: u32,
    select: usize,
    bufs: DmaBuffers,
    at: [usize; 3],
    /// Steps started and steps seen done in the scan in flight.
    started: usize,
    waited: usize,
    open: bool,
    begins: u32,
    ends: u32,
    /// The step that never finishes, and on which ADC.
    stuck: Option<(usize, usize)>,
}

impl Model {
    fn new() -> Self {
        Self {
            scan: 0,
            select: SCAN_STEPS - 1,
            bufs: [[0; DMA_LEN]; 3],
            at: [0; 3],
            started: 0,
            waited: 0,
            open: false,
            begins: 0,
            ends: 0,
            stuck: None,
        }
    }

    /// As `Scanner::recover`: the streams back at the start of their buffers.
    fn recover(&mut self) {
        self.at = [0; 3];
        self.started = 0;
        self.waited = 0;
    }
}

impl Hw for Model {
    fn begin(&mut self) {
        assert!(!self.open, "a scan began inside another");
        assert_eq!(
            self.at, [0; 3],
            "a scan began with a stream off its boundary"
        );
        self.open = true;
        self.started = 0;
        self.waited = 0;
        self.begins += 1;
    }

    fn wait_step(&mut self, step: usize) -> Result<(), usize> {
        assert!(
            self.open && step + 1 == self.started,
            "waited for a step that was not started"
        );
        if let Some((s, adc)) = self.stuck
            && s == step
        {
            return Err(adc);
        }
        self.waited = step + 1;
        Ok(())
    }

    fn convert(&mut self, step: usize) {
        assert!(self.open, "a conversion outside a scan");
        assert_eq!(step, self.started, "steps out of order");
        assert_eq!(
            self.waited, step,
            "the selects moved while a step converted"
        );
        self.select = step;
        self.started = step + 1;
        if self.stuck.is_some_and(|(s, _)| s == step) {
            return;
        }
        for adc in 0..3 {
            for pos in 0..ADC_SEQ_LEN[adc] {
                let mux = ADC_SEQ[adc][pos] as usize;
                let v =
                    SCAN_MATRIX[mux][self.select].map_or(0x0AAA, |k| truth(self.scan, k as usize));
                self.bufs[adc][self.at[adc]] = v;
                self.at[adc] = (self.at[adc] + 1) % (ADC_SEQ_LEN[adc] * SCAN_STEPS);
            }
        }
    }

    fn reading(&self, key: usize) -> u16 {
        assert!(
            (KEY_SLOTS[key].channel as usize) < self.waited,
            "key {key} read before its step was seen done"
        );
        let (adc, idx) = KEY_SRC[key];
        self.bufs[adc as usize][idx as usize]
    }

    fn end(&mut self) {
        assert!(self.open, "a scan ended twice");
        self.open = false;
        self.ends += 1;
    }
}

/// One whole scan: the interrupts until the chain says it is done. Returns how many there were.
fn run_scan(chain: &mut Chain, hw: &mut Model, row: &mut [u16; NUM_KEYS]) -> Result<u32, usize> {
    let mut n = 0;
    loop {
        n += 1;
        match chain.on_compare(hw, row) {
            Next::Step { taken } => {
                assert_eq!(u32::from(taken) + 1, n, "steps in the ring");
                assert!(chain.in_flight());
                // exactly the keys of the steps taken are in the row
                for step in 0..taken as usize {
                    for &k in step_keys_of(step) {
                        assert_eq!(row[k as usize], truth(hw.scan, k as usize));
                    }
                }
            }
            Next::Done => return Ok(n),
            Next::Fault(adc) => return Err(adc),
        }
    }
}

#[test]
fn every_scan_in_the_ring_is_the_scan_the_loop_would_have_read() {
    let mut chain = Chain::new();
    let mut hw = Model::new();
    let mut ring = [[0u16; NUM_KEYS]; RING];
    for scan in 0..(5 * RING as u32 + 3) {
        hw.scan = scan;
        let row = slot_of(scan);
        assert_eq!(
            run_scan(&mut chain, &mut hw, &mut ring[row]),
            Ok(SCAN_STEPS as u32 + 1)
        );
        assert!(!chain.in_flight());
        let mut by_loop = [0u16; NUM_KEYS];
        keys_from_dma(&hw.bufs, &mut by_loop);
        assert_eq!(ring[row], by_loop, "scan {scan}");
        for (k, &r) in ring[row].iter().enumerate() {
            assert_eq!(r, truth(scan, k), "scan {scan} key {k}");
        }
        // the rows of the scans before it are untouched
        for back in 1..RING as u32 {
            if let Some(old) = scan.checked_sub(back) {
                assert_eq!(ring[slot_of(old)][7], truth(old, 7));
            }
        }
    }
    assert_eq!(hw.begins, hw.ends);
}

#[test]
fn the_mux_inputs_cover_the_model() {
    // the model reads what `KEY_SRC` says; make sure it is fed by the same tables the scanner programs
    for (k, slot) in KEY_SLOTS.iter().enumerate() {
        let mux = slot.mux as usize;
        assert_eq!(SCAN_MATRIX[mux][slot.channel as usize], Some(k as u8));
        assert!((1..=3).contains(&MUX_INPUTS[mux].adc));
    }
}

#[test]
fn a_step_that_never_finishes_stops_the_chain_and_a_restart_scans_again() {
    for step in 0..SCAN_STEPS {
        for adc in 0..3 {
            let mut chain = Chain::new();
            let mut hw = Model::new();
            let mut row = [0u16; NUM_KEYS];
            hw.scan = 1;
            assert!(run_scan(&mut chain, &mut hw, &mut row).is_ok());
            hw.scan = 2;
            hw.stuck = Some((step, adc));
            let before = row;
            assert_eq!(run_scan(&mut chain, &mut hw, &mut row), Err(adc));
            assert!(!chain.in_flight());
            assert_eq!(hw.begins, hw.ends, "the scan was closed");
            // only steps seen done were taken
            for s in step..SCAN_STEPS {
                for &k in step_keys_of(s) {
                    assert_eq!(row[k as usize], before[k as usize]);
                }
            }
            hw.stuck = None;
            hw.recover();
            hw.scan = 3;
            assert!(run_scan(&mut chain, &mut hw, &mut row).is_ok());
            for (k, &r) in row.iter().enumerate() {
                assert_eq!(r, truth(3, k));
            }
        }
    }
}

/// The consumer against a producer: random stalls, the counter wrapping. Every scan is merged, passed or lost exactly
/// once and in order; nothing is lost while the consumer is at most `MAX_BACKLOG` behind; a row is never planned once
/// the chain may be writing it.
#[test]
fn the_reader_takes_every_scan_once_in_order() {
    for start in [0u32, u32::MAX - 500] {
        let mut rng = Rng(u64::from(start) + 11);
        let mut reader = Reader::new(start);
        let mut done = start; // whole scans
        let mut steps = 0u8; // of scan `done`
        let mut expect = start; // the next scan the reader has not accounted for
        let (mut lost, mut merged, mut passed, mut live) = (0u32, 0u32, 0u32, 0u32);
        for _ in 0..400_000 {
            // the producer moves on by a few steps, now and then by many scans (a stalled consumer)
            let advance = if rng.below(500) == 0 {
                rng.below(60 * SCAN_STEPS as u32)
            } else {
                rng.below(12)
            };
            for _ in 0..advance {
                steps += 1;
                if steps as usize > SCAN_STEPS {
                    steps = 0;
                    done = done.wrapping_add(1);
                }
            }
            let behind = done.wrapping_sub(expect);
            let plan = reader.plan(done, steps.min(SCAN_STEPS as u8));
            if (behind as i32) < 0 {
                // the scan in flight has had its pass
                assert_eq!((plan.lost, plan.merge, plan.newest), (0, 0, None));
                continue;
            }
            assert_eq!(plan.lost, behind.saturating_sub(MAX_BACKLOG));
            assert_eq!(plan.first, expect.wrapping_add(plan.lost));
            lost += plan.lost;
            expect = plan.first;
            for i in 0..plan.merge {
                let q = plan.first.wrapping_add(i);
                assert!(
                    intact(q, done) && done.wrapping_sub(q) >= 1,
                    "a merged scan is whole and in the ring"
                );
                merged += 1;
            }
            expect = expect.wrapping_add(plan.merge);
            match plan.newest {
                Some(n) => {
                    assert_eq!(n.seq, expect, "in order, none skipped");
                    assert!(intact(n.seq, done));
                    if n.in_flight {
                        assert_eq!(n.seq, done);
                        assert!(steps >= WAKE_STEPS);
                        live += 1;
                    } else {
                        assert_eq!(n.seq.wrapping_add(1), done, "the newest whole scan");
                        assert!(steps < WAKE_STEPS);
                    }
                    passed += 1;
                    expect = expect.wrapping_add(1);
                }
                None => {
                    assert_eq!(plan.merge, 0);
                    assert_eq!(behind, 0);
                    assert!(steps < WAKE_STEPS);
                }
            }
            // the chain may finish the scan in flight while the plan is carried out: every planned row stays whole
            if plan.merge != 0 || plan.newest.is_some() {
                assert!(done.wrapping_sub(plan.first) <= MAX_BACKLOG);
                assert!(intact(plan.first, done.wrapping_add(1)));
            }
        }
        assert!(
            lost > 0 && merged > 0 && passed > 1000 && live > 100,
            "{lost} {merged} {passed} {live}"
        );
    }
}

#[test]
fn a_reader_on_time_passes_every_scan_and_merges_none() {
    let mut reader = Reader::new(0);
    for done in 0..10_000u32 {
        // woken when enough steps are in: the scan in flight
        let plan = reader.plan(done, WAKE_STEPS);
        assert_eq!((plan.lost, plan.merge), (0, 0));
        assert_eq!(
            plan.newest.map(|n| (n.seq, n.in_flight)),
            Some((done, true))
        );
        // woken again by the scan's end: nothing new
        assert_eq!(reader.plan(done.wrapping_add(1), 0).newest, None);
        assert_eq!(
            reader.plan(done.wrapping_add(1), WAKE_STEPS - 1).newest,
            None
        );
    }
}

#[test]
fn timer_arithmetic() {
    assert_eq!(TIMER_HZ, 216_000_000);
    assert_eq!(PERIOD_TICKS, 27_000, "125 us");
    // 4 conversions of 1 us, counted from the step's SWSTART: no margin on top
    let seq = ADC_SEQ_LEN.iter().copied().max().unwrap() as u32;
    assert_eq!(GAP_TICKS, seq * 1000 * 216 / 1000);
    // 8 x (the interrupt's own work + the settle time + the conversions) + the last interrupt
    assert_eq!(CHAIN_NS, 8 * (650 + 1000 + seq * 1000) + 1000);
    assert!(CHAIN_NS < 47_000, "{CHAIN_NS}");
    // the usual case: the handler is done long before its step has converted
    assert_eq!(next_compare(300, 420), 300 + GAP_TICKS);
    assert_eq!(next_compare(0, 0), GAP_TICKS);
    // a handler that ran to the end of its step's conversions, or past it: a little ahead of the counter, never
    // at or behind it (that compare would not match before the next period)
    assert_eq!(
        next_compare(300, 300 + GAP_TICKS - MIN_AHEAD_TICKS),
        300 + GAP_TICKS
    );
    assert_eq!(
        next_compare(300, 300 + GAP_TICKS - MIN_AHEAD_TICKS + 1),
        300 + GAP_TICKS + 1
    );
    assert_eq!(
        next_compare(300, 300 + 3 * GAP_TICKS),
        300 + 3 * GAP_TICKS + MIN_AHEAD_TICKS
    );
    // around the period's end
    assert_eq!(
        next_compare(PERIOD_TICKS - 1, PERIOD_TICKS - 1),
        GAP_TICKS - 1
    );
    assert_eq!(
        next_compare(PERIOD_TICKS - 10, 5),
        GAP_TICKS - 10,
        "the counter wrapped since the step started"
    );
    for started in (0..PERIOD_TICKS).step_by(7) {
        for late in [0, 1, 100, GAP_TICKS - 1, GAP_TICKS, GAP_TICKS + 500, 20_000] {
            let now = (started + late) % PERIOD_TICKS;
            let c = next_compare(started, now);
            assert!(c < PERIOD_TICKS);
            let ahead = (c + PERIOD_TICKS - now) % PERIOD_TICKS;
            assert!(
                ahead >= MIN_AHEAD_TICKS && ahead <= GAP_TICKS.max(MIN_AHEAD_TICKS),
                "{started} {late}: {ahead}"
            );
            let from_start = (c + PERIOD_TICKS - started) % PERIOD_TICKS;
            assert!(
                from_start >= GAP_TICKS,
                "{started} {late}: never before the step is over"
            );
        }
    }
    assert_eq!(periods(27_000, 27_000), (1, 0));
    assert_eq!(periods(27_050, 27_000), (1, 50));
    assert_eq!(periods(26_900, 27_000), (1, 100));
    assert_eq!(periods(54_010, 27_000), (2, 10));
    assert_eq!(periods(17 * 27_000 - 3, 27_000), (17, 3));
    assert_eq!(periods(5, 0), (1, 0));
    assert!(quiet(false, 0) && quiet(false, PERIOD_TICKS - QUIET_TICKS - 1));
    assert!(!quiet(false, PERIOD_TICKS - QUIET_TICKS) && !quiet(true, 0));
    assert_eq!(slot_of(u32::MAX), RING - 1);
    assert_eq!(slot_of(u32::MAX.wrapping_add(1)), 0);
}

/// The consumer owes the other tasks a wait after every pass, and only then (`hands/tests/rest.rs`, `timed`: what
/// happens to the keyboard reports without it).
#[test]
fn a_wait_is_owed_after_every_pass_and_only_then() {
    let mut reader = Reader::new(0);
    assert!(!reader.must_wait(), "nothing has run yet");
    assert_eq!(reader.plan(0, 0).newest, None);
    assert!(!reader.must_wait(), "no pass, no wait owed");
    // a scan in flight gets the pass
    assert!(reader.plan(0, WAKE_STEPS).newest.is_some());
    assert!(reader.must_wait());
    assert!(!reader.must_wait(), "owed once");
    // so does a whole one, with others waiting or not
    assert!(reader.plan(3, 0).newest.is_some());
    assert!(reader.plan(5, 0).newest.is_some());
    assert!(reader.must_wait());
    // nothing new after it: nothing owed
    assert_eq!(reader.plan(5, 0).newest, None);
    assert!(!reader.must_wait());
}
