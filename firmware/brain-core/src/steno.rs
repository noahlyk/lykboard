//! Strokes in, typing out: keymux's translator over the packed dictionary, lyk's solver after it for the runs the
//! dictionary misses, and the engine commands that belong to the engine itself.
//!
//! The solver is asked as keymux's plugin chain asks lyk's plugin (`lyk-steno-theory/src/rules/solve/plugin.rs`):
//! only for a run that is one word (every stroke after the first carries the join key `+`), with the text before
//! the run as its context and the name lane open when the stroke just before the run was `#` alone. A stroke
//! keymux would write with digits (`#` and a number key) reaches the plugin as digits, which lyk's parser refuses,
//! so it gets no reading here either.
//!
//! **The race** (keymux there and agreed, `tagteam::caps::SOLVER_RACE`, and a lexicon whose blob id is known): a
//! stroke whose first go at the solver runs out of time is read on in slices as without keymux (below), and the
//! question that ran out goes to keymux through the F723 at once ([`Brain::race_answer`]). keymux reads it with lyk's
//! plugin, the same decoder over the same blob at the same beam, and answers with the id of the blob it read with.
//! An answer from another blob is refused; one from the brain's own is kept ([`Solver`]'s raced readings) and the
//! next slice's question is answered from it at once: whichever reads the question first, the brain or keymux, types
//! it, and the text is the same either way. The brain never waits for keymux: its own reading goes on until keymux's
//! answer is in, and a keymux that is slow, gone or busy costs nothing but the short budgets below, which end after
//! [`OFFLOAD_MISSES`] of a stroke's questions in a row without an answer in [`OFFLOAD_WAIT_MS`]. While keymux answers,
//! the first go has [`OFFLOAD_FIRST_US`], the brain holds off its own reading [`OFFLOAD_PAUSE_MS`] after the question
//! goes out (its slave armed for the answer's transfer) and a slice with a question out has [`OFFLOAD_SLICE_US`]. Every
//! keymux reading typed is read again by the brain in its idle time ([`CHECK_SLICE_US`] a go): one that differs is a
//! mismatch, and the first turns the race off until the brain restarts. A question whose context, cut to fit a report,
//! would read differently (another word before the run) is not sent.
//!
//! **Time** (no keymux to ask): a stroke's first go has [`SOLVER_BUDGET_US`]. One that runs out
//! of it is taken back untyped, the engine as it was before it, and read on in slices of [`SOLVER_SLICE_US`] by
//! [`Brain::read_slow`], which the glue calls between its link's transfers (`Session::work`; the F723 is told to
//! wait, `flags::BUSY`): the solver keeps the walk a slice cut short and goes on from it (`steno_solver`'s
//! `Partial`), so no slice's work is lost and the brain's loop is never away from the link for longer than a slice,
//! however long the stroke takes. Strokes and keys after it wait behind it, in order. Only after
//! [`SOLVER_SLOW_BUDGET_US`] in all is a reading typed cut short: what was read and the rest of the keys read back as
//! sounds (`STWI` as "stwih" for *city*), which keymux, whose plugin answers in a few milliseconds on a PC, never does.

use crate::link::{BrainLink, Out};
use crate::overlay::{Layered, Overlay, Region};
use crate::phases::{Counters, EngineTimes, Go, Grouping, Holds, Phases, Track};
use crate::prompt::{Kind, Next, Prompt, SHOWN, Stage, Struck};
use crate::timing::Timing;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use steno_engine::dict::{PackedDict, Walk};
use steno_engine::engine::{Engine, Repeat, Snapshot, cut_at};
use steno_engine::formatter::Options;
use steno_engine::layout::{Layout, NUMBER};
use steno_engine::translate::{Dictionary, History, OutputOp, Reader, Translator};
use steno_protocol::link::{CommandKind, keys, repeat};
use steno_solver::{Model, Paged, Scratch};

/// lyk's join key in keymux's stroke bits.
pub const JOIN: u32 = 1 << 23;

/// A race question keymux has not answered in this long is a timeout (its answer is still taken while the stroke is
/// being read): [`OFFLOAD_MISSES`] of a stroke's in a row end the short budgets until keymux answers again.
pub const OFFLOAD_WAIT_MS: u32 = 30;

/// A stroke's questions in a row keymux did not answer in [`OFFLOAD_WAIT_MS`] (or declined, or answered from another
/// blob) that end the race's short budgets ([`OFFLOAD_FIRST_US`], [`OFFLOAD_PAUSE_MS`], [`OFFLOAD_SLICE_US`]) until it
/// answers in time again.
pub const OFFLOAD_MISSES: u32 = 2;

/// How long the brain holds off its own reading of a stroke once the stroke's question went to keymux (while keymux
/// answers): its loop serves the link meanwhile with its slave armed, so keymux's answer, which the F723 clocks in as
/// soon as it comes, lands. A transfer clocked while the brain reads a slice finds no slave armed and is lost until
/// the F723 sends it again (100 ms later while the brain is busy, `steno_hands::link::PATIENT_RESEND_MS`). keymux
/// answers in 2 to 3 ms (measured host side through the board). Paid on every raced stroke whose keymux answer is
/// late, so only while keymux answers ([`OFFLOAD_MISSES`]).
pub const OFFLOAD_PAUSE_MS: u32 = 6;

/// A stroke's first go at the solver while keymux answers, in microseconds: one the brain cannot read in it is
/// taken back, its question goes to keymux, and it is read on in slices (no work is lost, the slice goes on from the
/// walk the go cut short). A stroke read in it is answered as ever.
pub const OFFLOAD_FIRST_US: u64 = 5_000;

/// One slice of a stroke read on while its question is out to keymux (and not timed out), in microseconds:
/// keymux's answer is taken at the next slice, so shorter than [`SOLVER_SLICE_US`].
pub const OFFLOAD_SLICE_US: u64 = 4_000;

/// One go at reading a keymux reading again in the brain's idle time ([`Brain::read_slow`]), in microseconds: a
/// stroke that comes meanwhile waits at most this long. The solver goes on from the walk a go cut short.
pub const CHECK_SLICE_US: u64 = 2_000;

/// keymux readings kept (for the slices of the stroke that asked, and for the same question asked again).
pub const RACED_KEPT: usize = 32;

/// The stroke frame of a race question asked while a chord's keys were coming up ([`Brain::read_ahead`]): no frame
/// is 0 (`steno_protocol::link::Seq`).
const AHEAD_SEQ: u16 = 0;

/// How long a stroke's first go at the solver may take, in microseconds on the brain's clock. A stroke read in time
/// is answered as fast as ever, and the F723 never waits for it; one that is not is read on in slices, so the
/// number decides only how long the brain's loop is away from its link in one piece, never what is typed. It was
/// keymux's `plugin_deadline_ms`, 30 ms: a go is its budget and the stretch it is in when the budget runs out (up to
/// some 25 ms on the chip), and the loop is to be back within 50.
pub const SOLVER_BUDGET_US: u64 = 15_000;

/// How long a stroke whose first reading ran out of time may be read on for in all, in microseconds
/// ([`Brain::read_slow`], in slices of [`SOLVER_SLICE_US`]), every question of it counted. Past it the reading is typed
/// cut short: the stroke's keys read back as sounds (`STWI` as "stwih" for *city*), which keymux never does, so it is
/// long. The F723's patience does not bound it: the link is served after every slice (its ack is out, every frame
/// says `flags::BUSY`), so the brain is never silent for longer than a slice.
pub const SOLVER_SLOW_BUDGET_US: u64 = 4_000_000;

/// How long one go at a stroke that is read again may take, in microseconds ([`Brain::read_slow`]): the longest the
/// brain's loop is away from its link for the solver. The solver goes on where the go before stopped, so a short
/// slice costs only the stroke's dictionary lookups again (a millisecond or two).
pub const SOLVER_SLICE_US: u64 = 15_000;

/// How long one go at a stroke read ahead may take, in microseconds ([`Brain::read_ahead`]): short, since the stroke
/// that then comes may be another one, and waits for the go to end.
pub const SOLVER_AHEAD_US: u64 = 10_000;

/// How many slices a stroke gets before its reading is typed cut short: [`SOLVER_SLOW_BUDGET_US`] of them.
pub const SOLVER_SLICES: u32 = (SOLVER_SLOW_BUDGET_US / SOLVER_SLICE_US) as u32;

/// Runs whose readings the solver remembers (`Scratch::remember_readings`): about a megabyte of PSRAM at most (the
/// trie's copy has most of the rest, `brain/src/main.rs`). A word
/// struck again, or the same stroke asked about after other text, is answered from them in microseconds instead of
/// tens to hundreds of milliseconds, with the same answer.
pub const MEMO_RUNS: usize = 4096;

/// About how much heap the remembered readings may take (`Scratch::remember_within`), the oldest runs forgotten
/// first. The brain's heap has 2.3 MB of PSRAM for everything: these, the runs the solver keeps, the lists of a
/// beam that outgrew its home (a megabyte, kept), the history. An allocation that finds no room is a panic.
pub const MEMO_BYTES: usize = 640 << 10;

/// How much of the heap the solver's working memory keeps from one run to the next in the lists a heavy stroke
/// made grow (`Scratch::trim`): what is over it goes back to the heap when the run is read, the largest list first.
/// The usual lists (a beam's spare of a few thousand positions, the wide slot table of a quarter megabyte) fit
/// and stay, so the usual stroke allocates nothing; a list of 32,768 positions (655 KB) does not stay.
pub const KEPT_BYTES: usize = 768 << 10;
/// The same for the working memory that traces key groups (the outline commands): rarely used, so less.
pub const KEPT_TRACING_BYTES: usize = 192 << 10;

/// How long the trail of the working memory that traces key groups may get before a new run starts it anew
/// ([`Solver`]'s `tracing`): twelve bytes an entry, a few thousand entries a stroke.
const TRAIL_KEPT: usize = 1 << 15;

/// A run the solver was asked to read: what an offload question carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    /// The run's strokes (keymux's bits)
    pub run: Vec<u32>,
    /// The text before it
    pub before: String,
    /// The name lane was open
    pub lane: bool,
    /// The brain's own answer
    pub answer: Option<String>,
}

/// The solver as the translator's [`Reader`]. Its model is the paged kind (the brain reads the lexicon through the
/// page window; an image mapped whole opens as that kind too, `Model::open_whole`).
pub struct Solver<'a> {
    model: Option<Model<'a, Paged>>,
    scratch: RefCell<Scratch>,
    /// The hard deadline per question (`None`: none): a clock and how long a question may take in its unit
    pub clock: Option<(fn() -> u64, u64)>,
    /// How long a question of one slice of a stroke read again may take, in the clock's unit ([`Brain::read_slow`],
    /// [`SOLVER_SLICE_US`] on the brain; `None`: a stroke whose reading ran out of time is typed with what was read,
    /// never read again)
    pub slow_budget: Option<u64>,
    /// How long one go at a stroke read ahead may take, in the clock's unit ([`Brain::read_ahead`],
    /// [`SOLVER_AHEAD_US`] on the brain; `None`: no stroke is read ahead)
    pub ahead_budget: Option<u64>,
    /// The questions now are a second reading's
    slow: core::cell::Cell<bool>,
    /// The questions now are of a stroke read ahead
    ahead: core::cell::Cell<bool>,
    /// A question since [`Self::begin_stroke`] ran out of time
    ran_out: core::cell::Cell<bool>,
    /// This stroke is taken back and read again if a question runs out of time ([`Self::begin_stroke`])
    retrying: core::cell::Cell<bool>,
    /// When this go at the stroke runs out, on the clock, once a question has started it: the questions of one go
    /// share one budget (each had its own, so a stroke of four questions held the brain's loop four budgets long)
    until: core::cell::Cell<Option<u64>>,
    /// A clock to time the solver's own work with (microseconds; `None`: not timed), and that time since the start
    pub stopwatch: Option<fn() -> u64>,
    solving_us: core::cell::Cell<u64>,
    /// The same for [`Reader::groups`] (the outline commands' question of how a reading split its keys)
    grouping: core::cell::Cell<Grouping>,
    /// The run whose key groups were asked for last, and the working memory that traced it (`Model::groups_in`): a
    /// question the go's budget cut short is asked again by the next go at the same stroke and goes on in it
    tracing: RefCell<Option<(Vec<u32>, Scratch)>>,
    /// Questions asked and answered, and how many ran out of time
    pub asked: core::cell::Cell<u32>,
    pub late: core::cell::Cell<u32>,
    /// The last run read (for an offload question)
    question: RefCell<Option<Question>>,
    /// An answer to give for one run instead of reading it (keymux's)
    preset: RefCell<Option<(Vec<u32>, String)>>,
    /// The lexicon is being rewritten: it is not read
    paused: core::cell::Cell<bool>,
    /// The question that ran out of time since [`Self::begin_stroke`] (the race's question)
    expired: RefCell<Option<Question>>,
    /// keymux's readings, from the brain's own blob, newest last ([`Brain::race_answer`])
    raced: RefCell<VecDeque<Raced>>,
    /// Ids of the raced readings answered since [`Self::begin_stroke`]
    raced_used: RefCell<Vec<u16>>,
    /// The first go's budget while keymux answers ([`OFFLOAD_FIRST_US`]), and a slice's while a question is out
    /// ([`OFFLOAD_SLICE_US`]): only for a stroke that is taken back and read again when it runs out
    pub race_first: core::cell::Cell<Option<u64>>,
    pub race_slice: core::cell::Cell<Option<u64>>,
}

/// keymux's reading of a race question, from the brain's own blob.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raced {
    /// The question's id
    pub id: u16,
    pub run: Vec<u32>,
    pub before: String,
    pub lane: bool,
    pub reading: Option<String>,
    /// Typed, and given to the brain's check ([`Brain::read_slow`])
    pub checked: bool,
}

impl<'a> Solver<'a> {
    pub fn new(model: Option<Model<'a, Paged>>) -> Self {
        Self::with_scratch(model, Self::scratch())
    }

    /// The solver's working memory with the lists its beam is built in made already (`Scratch::reserve`). The brain
    /// makes it before anything else is on its heap, so they lie in its internal RAM, which no cache stands in front
    /// of: a quarter megabyte that every step of the beam reads and writes.
    pub fn scratch() -> Scratch {
        let mut scratch = Scratch::new_empty();
        scratch.reserve();
        scratch
    }

    /// [`Self::new`] with working memory made earlier ([`Self::scratch`]).
    pub fn with_scratch(model: Option<Model<'a, Paged>>, mut scratch: Scratch) -> Self {
        // A run asked again (a word struck again, a stroke after other text) is answered at once
        scratch.remember_readings(MEMO_RUNS);
        scratch.remember_within(MEMO_BYTES);
        Self {
            model,
            scratch: RefCell::new(scratch),
            clock: None,
            slow_budget: None,
            ahead_budget: None,
            slow: core::cell::Cell::new(false),
            ahead: core::cell::Cell::new(false),
            ran_out: core::cell::Cell::new(false),
            retrying: core::cell::Cell::new(false),
            until: core::cell::Cell::new(None),
            stopwatch: None,
            solving_us: core::cell::Cell::new(0),
            grouping: core::cell::Cell::new(Grouping {
                asked: 0,
                cut: 0,
                us: 0,
                max_us: 0,
            }),
            tracing: RefCell::new(None),
            asked: core::cell::Cell::new(0),
            late: core::cell::Cell::new(0),
            question: RefCell::new(None),
            preset: RefCell::new(None),
            paused: core::cell::Cell::new(false),
            expired: RefCell::new(None),
            raced: RefCell::new(VecDeque::new()),
            raced_used: RefCell::new(Vec::new()),
            race_first: core::cell::Cell::new(None),
            race_slice: core::cell::Cell::new(None),
        }
    }

    /// Stop reading the lexicon (its partition is being rewritten) or go on.
    pub fn set_paused(&self, on: bool) {
        self.paused.set(on);
    }

    /// The run read since the last call, if any.
    pub fn take_question(&self) -> Option<Question> {
        self.question.borrow_mut().take()
    }

    /// Answer `text` for `run` instead of reading it, until [`Self::clear_preset`].
    pub fn preset(&self, run: Vec<u32>, text: String) {
        *self.preset.borrow_mut() = Some((run, text));
    }

    pub fn clear_preset(&self) {
        *self.preset.borrow_mut() = None;
    }

    pub const fn model(&self) -> Option<&Model<'a, Paged>> {
        self.model.as_ref()
    }

    /// Whether a stroke whose reading runs out of time can be read again: a model to read, a clock, a second budget.
    pub fn reads_again(&self) -> bool {
        self.model.is_some()
            && !self.paused.get()
            && self.clock.is_some()
            && self.slow_budget.is_some()
    }

    /// A new stroke: nothing has run out of time yet. `retrying`: the stroke is taken back and read again if a
    /// question runs out (its other questions then get no reading, not being worth the wait).
    pub fn begin_stroke(&self, retrying: bool) {
        self.ran_out.set(false);
        self.retrying.set(retrying);
        self.until.set(None);
        self.expired.borrow_mut().take();
        self.raced_used.borrow_mut().clear();
    }

    /// The question that ran out of time since [`Self::begin_stroke`], once.
    pub fn take_expired(&self) -> Option<Question> {
        self.expired.borrow_mut().take()
    }

    /// keymux's reading of a question, kept: the solver answers that question with it from now on.
    pub fn add_raced(&self, raced: Raced) {
        let mut all = self.raced.borrow_mut();
        all.retain(|r| (&r.run, &r.before, r.lane) != (&raced.run, &raced.before, raced.lane));
        all.push_back(raced);
        while all.len() > RACED_KEPT {
            all.pop_front();
        }
    }

    /// Whether keymux's reading of this question is in.
    pub fn has_raced(&self, run: &[u32], before: &str, lane: bool) -> bool {
        self.raced
            .borrow()
            .iter()
            .any(|r| r.run == run && r.before == before && r.lane == lane)
    }

    /// Forget keymux's readings (a mismatch: none is trusted any more).
    pub fn clear_raced(&self) {
        self.raced.borrow_mut().clear();
    }

    /// Forget which raced readings were answered (a go read ahead: nothing of it is typed).
    pub fn raced_used_clear(&self) {
        self.raced_used.borrow_mut().clear();
    }

    /// The ids of the raced readings answered since [`Self::begin_stroke`], and those of them typed for the first
    /// time, marked so (for the brain's check).
    pub fn raced_used(&self) -> (Vec<u16>, Vec<Raced>) {
        let used = core::mem::take(&mut *self.raced_used.borrow_mut());
        let mut first = Vec::new();
        for r in self.raced.borrow_mut().iter_mut() {
            if used.contains(&r.id) && !r.checked {
                r.checked = true;
                first.push(r.clone());
            }
        }
        (used, first)
    }

    /// Read a question as [`Reader::read`] does, for the brain's check of keymux's reading: `None` while a go of
    /// `budget` (in the clock's unit) is not enough (the next call goes on from where it stopped), else the reading.
    /// `None` too without a model or a clock.
    #[allow(clippy::option_option)] // not read yet, and read as nothing, are different things
    pub fn check(
        &self,
        run: &[u32],
        before: &str,
        lane: bool,
        budget: u64,
    ) -> Option<Option<String>> {
        let model = self.model.as_ref().filter(|_| !self.paused.get())?;
        let (now, _) = self.clock?;
        let outline = Layout::lyk().render_strokes(run);
        let mut sc = self.scratch.borrow_mut();
        let until = now().saturating_add(budget);
        sc.set_deadline(Some(steno_solver::Deadline { now, until }));
        sc.set_drop_cut(true);
        let answer = model.answer_in(&mut sc, &outline, before, lane);
        if sc.expired() {
            return None;
        }
        sc.trim(KEPT_BYTES);
        Some(answer)
    }

    /// Remember no readings (every question read in full, as before `MEMO_RUNS`): for measuring.
    pub fn forget_readings(&mut self) {
        self.scratch.get_mut().remember_readings(0);
    }

    /// Runs whose readings are remembered now, and about how many bytes of heap they take.
    pub fn remembered(&self) -> (usize, usize) {
        self.scratch.borrow().remembered()
    }

    /// Solver questions answered from remembered readings, and questions read (`Scratch::memo_counts`).
    pub fn memo_counts(&self) -> (u64, u64) {
        self.scratch.borrow().memo_counts()
    }

    /// What the solver has done since the start: its own time, its questions, those remembered readings answered,
    /// the beam's steps. (The page windows' part of [`Counters`] is the glue's, [`Brain::io`].)
    pub fn counters(&self) -> Counters {
        let sc = self.scratch.borrow();
        Counters {
            solving_us: self.solving_us.get(),
            questions: u64::from(self.asked.get()),
            remembered: sc.memo_counts().0,
            steps: sc.checks(),
            io: [0; 4],
        }
    }

    /// The key-group questions since the start ([`Reader::groups`]): asked, cut short, their time on the stopwatch.
    pub const fn grouping(&self) -> Grouping {
        self.grouping.get()
    }

    /// Give `sc` what is left of this go's budget, or start the go's budget at its first look at the clock: the
    /// questions of one go share one budget.
    fn arm(&self, sc: &mut Scratch) {
        match (self.clock, self.until.get()) {
            // A question before this one started the go's budget: this one has what is left of it
            (Some((now, _)), Some(until)) => {
                sc.set_deadline(Some(steno_solver::Deadline { now, until }));
            }
            // The go's first question: its budget runs from here, not from the solver's first look at the clock,
            // which comes only after the stroke's readings are listed (a stretch of up to 25 ms that came on top
            // of the budget; a go that began with it and ended in another was three stretches long)
            (Some((now, budget)), None) => {
                // The race's budgets only for a stroke taken back and read on when it runs out
                let race =
                    |b: &core::cell::Cell<Option<u64>>| b.get().filter(|_| self.retrying.get());
                let budget = if self.ahead.get() {
                    self.ahead_budget.unwrap_or(budget)
                } else if self.slow.get() {
                    race(&self.race_slice)
                        .or(self.slow_budget)
                        .unwrap_or(budget)
                } else {
                    race(&self.race_first).unwrap_or(budget)
                };
                let until = now().saturating_add(budget);
                self.until.set(Some(until));
                sc.set_deadline(Some(steno_solver::Deadline { now, until }));
            }
            (None, _) => sc.set_budget(None),
        }
    }

    /// Where the lists the beam is built in lie (`Scratch::homes`), for the glue to say which are in internal RAM.
    pub fn homes(&self) -> Vec<usize> {
        self.scratch.borrow().homes()
    }

    /// Whether a question since [`Self::begin_stroke`] ran out of time.
    pub const fn ran_out(&self) -> bool {
        self.ran_out.get()
    }

    /// The next questions are a second reading's ([`Self::slow_budget`]), or not.
    pub fn set_slow(&self, on: bool) {
        self.slow.set(on);
    }

    /// The next questions are of a stroke read ahead ([`Self::ahead_budget`]), or not.
    pub fn set_ahead(&self, on: bool) {
        self.ahead.set(on);
    }
}

impl Reader for Solver<'_> {
    fn joins(&self, stroke: u32) -> bool {
        // lyk's plugin: `joins(bits) = bits & JOIN != 0`, answered with or without a model
        stroke & JOIN != 0
    }

    fn plain(&self) -> bool {
        // An answer given for keymux's (`preset`) is keymux's solver's: plain too
        self.model.as_ref().is_some_and(Model::plain)
    }

    fn may_give_up(&self) -> bool {
        self.retrying.get()
    }

    fn gave_up(&self) -> bool {
        // A stroke's first reading that ran out of time is read again (`Brain::read_slow`)
        self.retrying.get() && self.ran_out.get()
    }

    fn ahead(&self) -> bool {
        self.ahead.get()
    }

    fn groups(
        &self,
        strokes: &[u32],
        before: &str,
        prev_stroke: Option<u32>,
    ) -> Option<Vec<Vec<u32>>> {
        let model = self.model.as_ref().filter(|_| !self.paused.get())?;
        // The stroke is read again anyway: not worth the wait
        let retrying = self.retrying.get();
        if retrying && self.ran_out.get() {
            return None;
        }
        // keymux asks with the outline as it writes it, and gets keys back in its own bits
        let outline = Layout::lyk().render_strokes(strokes);
        let began = self.stopwatch.map(|now| now());
        // The run is read again from its first stroke with every reading traced, as long as a run of the solver's
        // takes: on what is left of this go's budget when the stroke can be gone on with (a go cut short is asked
        // again, and goes on in the same working memory), else to the end as ever
        // One working memory for this, made at the first question and kept (made anew for every question, its
        // lists grew by doubling through the PSRAM each time). The run it read last, or one that run begins (the
        // same word a stroke longer, as the outline modes ask), goes on from what is there; any other run starts
        // anew in it
        let mut kept = self.tracing.borrow_mut();
        let (run, mut sc) = kept.take().unwrap_or_else(|| (Vec::new(), model.tracing()));
        if !strokes.starts_with(&run) || (run.len() != strokes.len() && sc.traced() > TRAIL_KEPT) {
            sc.retrace();
        }
        if retrying {
            self.arm(&mut sc);
        } else {
            sc.set_deadline(None);
        }
        let groups = model.groups_in(&mut sc, &outline, before, prev_stroke == Some(NUMBER));
        let cut = sc.expired();
        let mut g = self.grouping.get();
        g.asked += 1;
        g.cut += u64::from(cut);
        if let (Some(now), Some(began)) = (self.stopwatch, began) {
            let took = now().saturating_sub(began);
            g.us += took;
            g.max_us = g.max_us.max(took);
        }
        self.grouping.set(g);
        if !cut {
            sc.trim(KEPT_TRACING_BYTES);
        }
        *kept = Some((strokes.to_vec(), sc));
        drop(kept);
        if cut {
            self.late.set(self.late.get() + 1);
            self.ran_out.set(true);
            return None;
        }
        let groups = groups?;
        Some(
            groups
                .into_iter()
                .map(|stroke| stroke.into_iter().map(steno_solver::to_host).collect())
                .collect(),
        )
    }

    fn read(&self, strokes: &[u32], before: &str, prev_stroke: Option<u32>) -> Option<String> {
        if let Some((run, text)) = self.preset.borrow().as_ref()
            && run.as_slice() == strokes
        {
            return Some(text.clone());
        }
        let lane = prev_stroke == Some(NUMBER);
        // A stroke's first reading that ran out of time is taken back and read again (`Brain::read_slow`): its other
        // questions are not worth the wait
        if self.retrying.get() && self.ran_out.get() {
            return None;
        }
        // keymux read this question first (the race): its reading, from the brain's own blob, is the brain's
        if let Some(r) = self
            .raced
            .borrow()
            .iter()
            .rev()
            .find(|r| r.run == strokes && r.before == before && r.lane == lane)
        {
            self.raced_used.borrow_mut().push(r.id);
            return r.reading.clone();
        }
        let model = self.model.as_ref().filter(|_| !self.paused.get());
        // Asked as keymux asks lyk's plugin: the outline as keymux writes it, parsed by lyk (a stroke written with
        // digits, `+ə`, ... is no stroke to lyk, so the run gets no reading)
        let outline = Layout::lyk().render_strokes(strokes);
        let answer = model.and_then(|model| {
            let mut sc = self.scratch.borrow_mut();
            // The budget starts at the solver's first look at the clock: a question answered from remembered
            // readings takes none
            self.arm(&mut sc);
            // A reading cut short of a stroke that is read again is not used: none is made
            sc.set_drop_cut(self.retrying.get());
            self.asked.set(self.asked.get() + 1);
            let began = self.stopwatch.map(|now| now());
            let answer = model.answer_in(&mut sc, &outline, before, lane);
            if let (Some(now), Some(began)) = (self.stopwatch, began) {
                self.solving_us
                    .set(self.solving_us.get() + now().saturating_sub(began));
            }
            if sc.expired() {
                self.late.set(self.late.get() + 1);
                self.ran_out.set(true);
            } else {
                // The run is read: what it made the lists grow to beyond their share goes back to the heap
                sc.trim(KEPT_BYTES);
            }
            answer
        });
        let question = Question {
            run: strokes.to_vec(),
            before: String::from(before),
            lane,
            answer: answer.clone(),
        };
        if self.ran_out.get() {
            let mut expired = self.expired.borrow_mut();
            if expired.is_none() {
                *expired = Some(question.clone());
            }
        }
        *self.question.borrow_mut() = Some(question);
        answer
    }
}

/// The window an engine command asks for: `{:add_translation}`, `{:lookup}` and `{:lookup:open}` / `toggle`.
fn prompt_kind(command: &str) -> Option<Kind> {
    match command {
        "add_translation" => Some(Kind::Add),
        "lookup" | "overlay_control:lookup:open" | "overlay_control:lookup:toggle" => {
            Some(Kind::Lookup)
        }
        _ => None,
    }
}

/// A race question out to keymux.
#[derive(Clone, Debug)]
struct Asked {
    id: u16,
    /// The stroke's frame ([`AHEAD_SEQ`]: asked while a chord's keys came up)
    seq: u16,
    run: Vec<u32>,
    before: String,
    lane: bool,
    sent_ms: u32,
    /// When it was queued, on the stopwatch
    sent_us: Option<u64>,
    /// keymux answered (or declined, or refused)
    answered: bool,
    /// Counted as a timeout
    timed_out: bool,
    /// When the brain began to hold off its own reading for it ([`OFFLOAD_PAUSE_MS`]): the first call of
    /// [`Brain::read_slow`] after it was queued, about when it goes out
    paused_at: Option<u32>,
}

/// What the race did since the start (`steno_protocol::dict::detail::offload`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RaceStats {
    /// Questions sent to keymux
    pub offloaded: u64,
    /// Questions whose stroke was typed with keymux's reading, and with the brain's own (it read first)
    pub keymux_first: u64,
    pub brain_first: u64,
    /// keymux readings the brain read again and found different (must stay 0), and the same
    pub mismatches: u64,
    pub verified: u64,
    /// keymux readings the check gave up on (the solver paused, or out of every slice)
    pub unchecked: u64,
    /// Questions keymux had not answered in [`OFFLOAD_WAIT_MS`]
    pub timeouts: u64,
    /// Answers from another blob than the brain's, and questions keymux (or the F723) declined
    pub refused: u64,
    pub declined: u64,
    /// Questions not sent: the context cut to fit reads differently, or the outline does not fit
    pub unsent: u64,
    /// keymux readings used again (the same question later), not raced
    pub reused: u64,
    /// Round trips: their sum and the longest, microseconds, and how many
    pub rtt_us: u64,
    pub rtt_max_us: u64,
    pub rtt_n: u64,
}

/// What waits behind a held stroke.
enum Held {
    /// Frame, bits, repeat, and when it came on the stopwatch
    Stroke(u16, u32, u8, Option<u64>),
    Keys(String),
}

/// A stroke read again in slices ([`Brain::read_slow`]).
#[derive(Clone, Debug)]
struct Slow {
    seq: u16,
    bits: u32,
    repeat: u8,
    /// Slices it has had, and short ones while its question was out to keymux (not counted against its slices)
    slices: u32,
    short: u32,
    /// When its first go began, on the stopwatch ([`Brain::stopwatch`])
    began: Option<u64>,
    /// What it has cost so far
    track: Track,
    /// The stroke itself is read and stands; a command of it was cut short (`steno_engine::engine::cut_at`: the key
    /// groups `{:outline:last}` asks for): what the stroke typed before that command, and the output from that
    /// command on, still to run ([`Engine::resume`])
    cut: Option<(Vec<OutputOp>, Vec<OutputOp>)>,
    /// What is typed before the stroke's own answer: the board's window closing as the stroke came
    erase: Vec<OutputOp>,
    /// The solver's question count when the stroke came
    asked: u32,
}

/// What [`Brain::prompt_stroke`] made of a stroke.
enum Prompted {
    /// The prompt's own: answered
    Taken,
    /// Read as usual, after these are typed
    Usual(Vec<OutputOp>),
    /// The solver ran out of the go's time on it
    Cut,
}

/// The lookup window's search of the dictionary for a word, Enter pressed ([`Brain::read_slow`], a piece a go).
struct Search {
    /// The stroke that asked
    seq: u16,
    word: String,
    /// The pass over the packed dictionary, as far as it is: begun at the word's first letter
    /// ([`Brain::look_ahead`]). `None`: a word no pass can find
    walk: Option<Walk>,
}

/// How long one go of the pass begun while the word is still typed may take, in microseconds ([`Brain::read_slow`]):
/// short, since the next key (Enter, Esc) waits for it to end.
pub const LOOK_AHEAD_US: u64 = 4_000;

/// The clocks when a go began ([`Brain::mark`]).
#[derive(Clone, Copy)]
struct Mark {
    at: u64,
    solving_us: u64,
    grouping_us: u64,
    copying_us: u64,
}

/// A region with its writes and erases timed (the overlay's flash, for the status).
struct Timed<'r, R: Region> {
    region: &'r mut R,
    clock: Option<fn() -> u64>,
    longest_us: u64,
}

impl<R: Region> Timed<'_, R> {
    fn time<T>(&mut self, f: impl FnOnce(&mut R) -> T) -> T {
        let began = self.clock.map(|now| now());
        let out = f(self.region);
        if let (Some(now), Some(began)) = (self.clock, began) {
            self.longest_us = self.longest_us.max(now().saturating_sub(began));
        }
        out
    }
}

impl<R: Region> Region for Timed<'_, R> {
    fn len(&self) -> u32 {
        self.region.len()
    }
    fn read(&self, offset: u32, out: &mut [u8]) -> Result<(), ()> {
        self.region.read(offset, out)
    }
    fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), ()> {
        self.time(|r| r.write(offset, data))
    }
    fn erase(&mut self, offset: u32) -> Result<(), ()> {
        self.time(|r| r.erase(offset))
    }
}

/// The engine on the brain.
pub struct Brain<'a> {
    /// The packed dictionary with the overlay in front (`crate::overlay`)
    pub engine: Engine<Layered<'a>, Solver<'a>>,
    /// keymux agreed to race the solver (`tagteam::caps::SOLVER_RACE`)
    race: bool,
    /// The id of the blob the brain's lexicon was made from (0: none known, no race): keymux's answers must carry it
    pub blob_id: u64,
    /// Race questions out to keymux, oldest first, and the next one's id
    asked: VecDeque<Asked>,
    next_id: u16,
    /// A stroke's race questions in a row keymux did not answer in time ([`OFFLOAD_MISSES`] end the short budgets)
    misses: u32,
    /// A keymux reading differed from the brain's own: no more race until the brain restarts
    distrusted: bool,
    /// keymux readings typed, for the brain to read again in its idle time, and the goes the first has had
    checks: VecDeque<Raced>,
    check_goes: u32,
    /// What the race did
    pub race_stats: RaceStats,
    /// A stroke whose first reading ran out of time, nothing of it typed: read again by [`Self::read_slow`]
    slow: Option<Slow>,
    /// What came after a held stroke (or one read again), in order
    held: VecDeque<Held>,
    /// A stroke whose keys are coming up, read ahead ([`Self::read_ahead`]): its bits while it is being read, and
    /// the bits of the one last read ahead to the end
    ahead: Option<u32>,
    ahead_done: Option<u32>,
    /// Strokes that had been read ahead when they came, and of those the ones read to the end by then
    pub read_ahead: u32,
    pub read_ahead_done: u32,
    /// Strokes read again with more time, and how many of those ran out of it too (typed with what was read)
    pub read_again: u32,
    pub read_again_late: u32,
    /// keymux is there and runs steno's windows itself (`STENO_ON_BOARD` agreed)
    keymux: bool,
    /// The board's own add or lookup window (`crate::prompt`), without keymux
    prompt: Option<Prompt>,
    /// An entry the add window made, for [`Self::take_save`]
    save: Option<(Vec<u32>, String)>,
    /// A word the lookup window searches the dictionary for, a piece a go of [`Self::read_slow`]
    search: Option<Search>,
    /// The pass over the dictionary for the word being typed, before Enter: by then it is mostly over
    /// ([`Self::look_ahead`]), and whether it is
    walk: Option<Walk>,
    walked: bool,
    /// A clock for [`Self::timing`] (microseconds; `None`: nothing is timed). Not the solver's deadline clock: the
    /// host's models charge time for every look at that one.
    pub stopwatch: Option<fn() -> u64>,
    /// How long the strokes the solver read took, from their frame to their answer queued
    pub timing: Timing,
    /// Where that time went ([`crate::phases`])
    pub phases: Phases,
    /// Every go at every stroke, and what the engine does around the solver (the status's third page)
    pub engine_times: EngineTimes,
    /// What held the glue's loop up, by cause (`Session`'s, for the status)
    pub holds: Holds,
    /// The page windows' counters since the start, for [`Self::phases`]: reads and remaps of the lexicon's, then of
    /// the dictionary's (the glue's; `None`: not counted)
    pub io: Option<&'a dyn Fn() -> [u64; 4]>,
    /// The longest the glue's loop was held up, ms, and the page of the link and the memory as the glue last put it
    /// together (`steno_protocol::dict::detail::link`): both the glue's, for the status
    pub longest_loop_ms: u32,
    pub link_page: [u16; steno_protocol::dict::Detail::VALUES],
    /// The brain's half of the link's turn page (`crate::turn::Line::page`), as the glue last put it together
    pub turn_page: [u16; steno_protocol::dict::Detail::VALUES],
    /// Why the brain last started and its last panic (`crate::crash::page`): the glue's, for the status
    pub start_page: [u16; steno_protocol::dict::Detail::VALUES],
    /// A cache line's fetch from flash and from where the trie is read, in 10 ns, and the trie's place and the
    /// lexicon's presence (`steno_protocol::dict::solver_flags`): measured and set by the glue, for the status
    pub probe: (u16, u16, u8),
}

impl<'a> Brain<'a> {
    /// The notation and session options packed with the dictionary (keymux's defaults
    /// when none are: the first word attaches to what is there).
    pub fn new(dict: PackedDict<'a>, solver: Solver<'a>) -> Self {
        Self::with_overlay(dict, Overlay::none(), solver)
    }

    /// [`Self::new`] with the overlay read from flash at boot.
    pub fn with_overlay(dict: PackedDict<'a>, overlay: Overlay, solver: Solver<'a>) -> Self {
        let (spaces_after, start_attached, start_capitalized) =
            dict.session_options().unwrap_or((false, true, false));
        let notation = dict.notation(Layout::lyk());
        let translator = Translator::with_reader(
            Layered::new(dict, overlay),
            solver,
            Options {
                spaces_after,
                start_attached,
                start_capitalized,
                ..Options::default()
            },
        );
        // A stroke nothing reads is typed as keymux types it: in Plover's 23 keys (its default layout), so `+` and `ə`
        // drop out and a number stroke with them is still digits
        Self {
            engine: Engine::new(translator, notation),
            race: false,
            blob_id: 0,
            asked: VecDeque::new(),
            next_id: 0,
            misses: 0,
            distrusted: false,
            checks: VecDeque::new(),
            check_goes: 0,
            race_stats: RaceStats::default(),
            slow: None,
            held: VecDeque::new(),
            ahead: None,
            ahead_done: None,
            read_ahead: 0,
            read_ahead_done: 0,
            read_again: 0,
            read_again_late: 0,
            stopwatch: None,
            timing: Timing::new(),
            phases: Phases::new(),
            engine_times: EngineTimes::new(),
            holds: Holds {
                longest_ms: [0; 5],
                fine_ms: [0; 7],
                over: 0,
                cause: 0,
                fine_cause: 0,
                at_s: 0,
            },
            io: None,
            longest_loop_ms: 0,
            link_page: [0; steno_protocol::dict::Detail::VALUES],
            turn_page: [0; steno_protocol::dict::Detail::VALUES],
            start_page: [0; steno_protocol::dict::Detail::VALUES],
            probe: (0, 0, 0),
            keymux: false,
            prompt: None,
            save: None,
            search: None,
            walk: None,
            walked: false,
        }
    }

    /// The overlay (live entries, seq, log).
    pub fn overlay(&self) -> core::cell::Ref<'_, Overlay> {
        self.engine.translator.dictionary().overlay()
    }

    /// The packed main dictionary.
    pub const fn main_dict(&self) -> &PackedDict<'a> {
        &self.engine.translator.dictionary().main
    }

    /// A dictionary overlay request (tag-team 0x88-0x8C) relayed by the F723: its answer. A change applies from the
    /// next stroke on.
    pub fn dict_request<R: Region>(
        &mut self,
        region: &mut R,
        report: &[u8; steno_protocol::tagteam::REPORT_LEN],
        now_ms: u32,
    ) -> [u8; steno_protocol::tagteam::REPORT_LEN] {
        // A page of the brain's own measurements (`steno_protocol::dict::Detail`)
        match steno_protocol::dict::Detail::asked(report) {
            0 => {}
            steno_protocol::dict::detail::solver::PAGE => {
                use steno_protocol::dict::detail::solver as at;
                let mut page = self.phases.page(self.longest_loop_ms);
                page.set(at::READ_AHEAD, u64::from(self.read_ahead));
                page.set(at::READ_AHEAD_DONE, u64::from(self.read_ahead_done));
                return page.encode(report[1]);
            }
            steno_protocol::dict::detail::engine::PAGE => {
                let grouping = self.engine.translator.reader().grouping();
                return self
                    .engine_times
                    .page(&grouping, &self.holds)
                    .encode(report[1]);
            }
            steno_protocol::dict::detail::offload::PAGE => {
                return self.race_page().encode(report[1]);
            }
            page => {
                let mut detail = steno_protocol::dict::Detail::new(page);
                if page == steno_protocol::dict::detail::link::PAGE {
                    detail.values = self.link_page;
                } else if page == steno_protocol::dict::detail::start::PAGE {
                    detail.values = self.start_page;
                } else if page == steno_protocol::dict::detail::turn::PAGE {
                    detail.values = self.turn_page;
                }
                return detail.encode(report[1]);
            }
        }
        let dict = self.engine.translator.dictionary();
        let main = (!dict.main.is_empty()).then_some(&dict.main);
        let mut region = Timed {
            region,
            clock: self.stopwatch,
            longest_us: 0,
        };
        let mut answer = dict
            .overlay_mut()
            .request(&mut region, main, report, now_ms);
        self.engine_times.overlay_flash_max_us = self
            .engine_times
            .overlay_flash_max_us
            .max(region.longest_us);
        // A status answer carries the solver's timing in the bytes the overlay leaves free
        if answer[0] == steno_protocol::tagteam::cmd::DICT_STATUS
            && steno_protocol::dict::head(&answer).0 == 0
        {
            self.solver_stats().write(&mut answer);
        }
        answer
    }

    /// The solver's timing since the start, for the status.
    pub fn solver_stats(&self) -> steno_protocol::dict::SolverStats {
        let ms = |v: u32| u16::try_from(v).unwrap_or(u16::MAX);
        steno_protocol::dict::SolverStats {
            strokes: ms(self.timing.count()),
            p50_ms: ms(self.timing.percentile(50)),
            p95_ms: ms(self.timing.percentile(95)),
            p99_ms: ms(self.timing.percentile(99)),
            max_ms: ms(self.timing.max_ms()),
            sliced: ms(self.read_again),
            flash_fetch: self.probe.0,
            trie_fetch: self.probe.1,
            flags: self.probe.2,
        }
    }

    /// A solver stroke's answer is queued: how long it took since `began`, and where that went.
    fn timed(&mut self, began: Option<u64>, track: &Track) {
        if let (Some(now), Some(began)) = (self.stopwatch, began) {
            let now = now();
            self.timing.record(now.saturating_sub(began));
            let counters = self.counters();
            self.phases.record(track, now, &counters);
        }
    }

    /// An entry made on the board itself (origin board, the brain's time estimate), for keymux to pull back: the
    /// hook for an on-board add mode (none exists yet). `None` deletes. The new seq, or the overlay's code.
    pub fn board_put<R: Region>(
        &mut self,
        region: &mut R,
        strokes: &[u32],
        text: Option<&str>,
        now_ms: u32,
    ) -> Result<u32, u8> {
        use steno_protocol::dict::{Item, Outline, code, op, origin};
        let outline = Outline::new(strokes).map_err(|_| code::TOO_LONG)?;
        if !outline.valid() || text.is_some_and(|t| t.len() > steno_protocol::dict::MAX_TEXT) {
            return Err(code::BAD_REQUEST);
        }
        let item = Item {
            op: if text.is_some() { op::PUT } else { op::DELETE },
            origin: origin::BOARD,
            outline,
            text: text.unwrap_or("").as_bytes(),
        };
        let mut region = Timed {
            region,
            clock: self.stopwatch,
            longest_us: 0,
        };
        let done = self
            .engine
            .translator
            .dictionary()
            .overlay_mut()
            .apply(&mut region, [item], 0, now_ms)
            .map(|(seq, _)| seq);
        self.engine_times.overlay_flash_max_us = self
            .engine_times
            .overlay_flash_max_us
            .max(region.longest_us);
        done
    }

    /// One sector of the overlay's spare bank erased, when one is still to erase and no stroke is owed
    /// (`Overlay::tidy`): the glue's loop calls it between transfers, so a compaction, when it comes, only writes.
    pub fn tidy_overlay<R: Region>(&mut self, region: &mut R) -> bool {
        if self.reading_slow() {
            return false;
        }
        let dict = self.engine.translator.dictionary();
        if !dict.overlay().untidy() {
            return false;
        }
        let mut region = Timed {
            region,
            clock: self.stopwatch,
            longest_us: 0,
        };
        let done = dict.overlay_mut().tidy(&mut region);
        self.engine_times.overlay_flash_max_us = self
            .engine_times
            .overlay_flash_max_us
            .max(region.longest_us);
        done
    }

    /// The race as a status page (`steno_protocol::dict::detail::offload`).
    pub fn race_page(&self) -> steno_protocol::dict::Detail {
        use steno_protocol::dict::detail::offload as at;
        let s = &self.race_stats;
        let mut d = steno_protocol::dict::Detail::new(at::PAGE);
        d.set(at::OFFLOADED, s.offloaded);
        d.set(at::KEYMUX_FIRST, s.keymux_first);
        d.set(at::BRAIN_FIRST, s.brain_first);
        d.set(at::MISMATCHES, s.mismatches);
        d.set(at::TIMEOUTS, s.timeouts);
        d.set(at::REFUSED, s.refused);
        d.set(at::DECLINED, s.declined);
        d.set(at::VERIFIED, s.verified);
        d.set(at::RTT, s.rtt_us / s.rtt_n.max(1) / 100);
        d.set(at::RTT_MAX_MS, s.rtt_max_us / 1000);
        d.set(at::UNSENT, s.unsent);
        d.set(
            at::RACING,
            if self.quick() {
                2
            } else {
                u64::from(self.racing())
            },
        );
        d.set(at::DISTRUSTED, u64::from(self.distrusted));
        d.set(at::REUSED, s.reused);
        d
    }

    /// What keymux agreed to (`tagteam::caps`; the F723 sends it, 0 when keymux is not there).
    pub fn set_host(&mut self, _link: &mut BrainLink, caps: u32, _now_ms: u32) {
        let race = caps & steno_protocol::tagteam::caps::SOLVER_RACE != 0;
        if race != self.race {
            // A keymux that comes (back) starts with a clean slate; one that goes leaves nothing to wait for
            self.misses = 0;
            self.asked.clear();
        }
        self.race = race;
        self.keymux = caps & steno_protocol::tagteam::caps::STENO_ON_BOARD != 0;
    }

    /// Whether the brain races keymux now: agreed, a blob to check its answers by, and no mismatch yet.
    pub const fn racing(&self) -> bool {
        self.race && self.blob_id != 0 && !self.distrusted
    }

    /// Whether the race's short budgets are on: racing, and keymux answered in time lately.
    pub const fn quick(&self) -> bool {
        self.racing() && self.misses < OFFLOAD_MISSES
    }

    /// Race questions out to keymux now.
    pub fn questions_out(&self) -> usize {
        self.asked.len()
    }

    /// Whether keymux's answer to a race question may come any moment (asked, not answered, not timed out, the
    /// short budgets on): the glue keeps its link's slave armed then, so the answer's transfer is not lost
    /// (`Session::on_frame` reads no slice before the frame meanwhile).
    pub fn awaits_keymux(&self, now_ms: u32) -> bool {
        self.quick()
            && self.asked.iter().any(|a| {
                !a.answered && !a.timed_out && now_ms.wrapping_sub(a.sent_ms) < OFFLOAD_WAIT_MS
            })
    }

    /// The lexicon is being rewritten: the solver is not asked until it is not.
    pub fn set_solver_paused(&self, on: bool) {
        self.engine.translator.reader().set_paused(on);
    }

    /// A stroke while the dictionary's partition is being rewritten (it must not be read): typed as its keys, as a
    /// brain without a dictionary does, so the steno keys are never silent.
    pub fn stroke_unavailable(&mut self, link: &mut BrainLink, seq: u16, bits: u32) {
        let mut raw = Layout::lyk().render_raw_stroke(bits);
        if !raw.is_empty() {
            raw.push(' ');
            link.send_output(seq, 0, &raw);
        }
    }

    /// Whether the chord held (`stroke`) is sent now that the keys `released` came up (`{:firstup}`).
    pub fn sends_early(&self, released: u32, stroke: u32) -> bool {
        self.engine.sends_early(released, stroke)
    }

    /// The rule that answer came from, for the F723 to judge the chord's other keys by: the stroke's entry has no
    /// `{:firstup}`, or which keys do not send it.
    pub fn first_up(&self, stroke: u32) -> steno_protocol::link::FirstUp {
        use steno_protocol::link::FirstUp;
        self.engine
            .first_up(stroke)
            .map_or(FirstUp::No, FirstUp::Except)
    }

    /// What reached the PC outside steno (`link::keys`): keymux's journal of hand typing.
    pub fn keys(&mut self, link: &mut BrainLink, text: &str) {
        // Esc closes the board's window now, not behind what the window still has to read or search. So does a caret
        // gone elsewhere (a game's profile came on), or the answer would be typed there
        let text = match text.chars().next() {
            Some(c @ (keys::ESCAPE | keys::FENCE | keys::DISTRUST))
                if self.waits() && self.prompt.is_some() =>
            {
                self.end_owed(link, c);
                &text[c.len_utf8()..]
            }
            _ => text,
        };
        if text.is_empty() {
            return;
        }
        if self.waits() {
            self.held.push_back(Held::Keys(String::from(text)));
            return;
        }
        self.keys_now(link, text);
    }

    /// `end` (Esc; or the caret elsewhere, which takes nothing back) while the board's window is up and something is owed: a stroke struck in the window is being read, or its
    /// word searched, and strokes and keys may wait behind that. The window closes now and what it put on screen is
    /// taken back; the strokes meant for it go with it. A stroke that came after the Enter that ends the
    /// window is not the window's: it is read as ever, and the Esc after it. (What that Enter was to save is not saved.)
    fn end_owed(&mut self, link: &mut BrainLink, end: char) {
        // Enter ended the window before what came after it
        let mut ended = self.search.take().is_some();
        if let Some(slow) = self.slow.take() {
            self.asked.retain(|a| a.seq != slow.seq);
        }
        while let Some(held) = self.held.pop_front() {
            match held {
                // What was typed by hand meanwhile is on screen: the window takes it back too
                Held::Keys(text) => {
                    ended |= text.contains(keys::CONFIRM) && self.text_entry();
                    let typed: String = text.chars().filter(|&c| c != keys::CONFIRM).collect();
                    self.keys_read(link, &typed);
                }
                stroke @ Held::Stroke(..) if ended => {
                    self.held.push_front(stroke);
                    break;
                }
                Held::Stroke(..) => {}
            }
        }
        self.keys_read(link, &String::from(end));
        if !self.held.is_empty() {
            self.held.push_back(Held::Keys(String::from(end)));
        }
        self.look_ahead();
    }

    /// The lookup window's word has a first letter (or another one, or the window is gone): the pass over the
    /// dictionary for the words that begin so runs while the rest is typed ([`Self::read_slow`], [`LOOK_AHEAD_US`] a
    /// go). It reads megabytes of flash, about half a second: begun at Enter, that was the wait for the answer.
    fn look_ahead(&mut self) {
        let word = match &self.prompt {
            Some(p) if p.kind() == Kind::Lookup && p.stage() == Stage::Text => p.word(),
            _ => {
                self.walk = None;
                self.walked = false;
                return;
            }
        };
        // With the word taken back whole the pass is kept: the same letter may well come again
        if !word.is_empty() && !self.walk.as_ref().is_some_and(|w| w.finds(word)) {
            self.walk = Walk::new(word);
            self.walked = self.walk.is_none();
        }
    }

    fn keys_now(&mut self, link: &mut BrainLink, text: &str) {
        self.keys_read(link, text);
        self.look_ahead();
    }

    fn keys_read(&mut self, link: &mut BrainLink, text: &str) {
        for c in text.chars() {
            if self.prompt_key(link, c) {
                continue;
            }
            match c {
                keys::BACKSPACE => {
                    self.engine.translator.history_mut().backspace();
                }
                keys::ESCAPE => self.engine.normal(),
                keys::FENCE => self.engine.translator.start_fresh(),
                keys::DISTRUST => self.engine.translator.history_mut().distrust(),
                keys::ENTERED => self.engine.enter(),
                c => self.engine.translator.history_mut().typed(c),
            }
        }
    }

    /// A stroke from the F723 (frame `seq`): translate it and queue what it types (held behind a stroke that waits
    /// for keymux).
    pub fn stroke(&mut self, link: &mut BrainLink, seq: u16, bits: u32, repeat: u8, now_ms: u32) {
        // Whatever was being read ahead, this is the stroke that came: what was read of it is the solver's to use
        // (its remembered readings, the walk it kept), the rest is dropped
        let ahead = self.ahead.take();
        let done = self.ahead_done.take();
        if ahead == Some(bits) || done == Some(bits) {
            self.read_ahead += 1;
            self.read_ahead_done += u32::from(done == Some(bits));
        }
        if self.waits() {
            let since = self.stopwatch.map(|now| now());
            self.held.push_back(Held::Stroke(seq, bits, repeat, since));
            return;
        }
        self.run_stroke(link, seq, bits, repeat, now_ms);
    }

    /// A stroke waits to be read again, or something still waits behind one that did: what comes now waits behind
    /// it.
    fn waits(&self) -> bool {
        self.busy()
    }

    /// Whether an answer is owed that [`Self::read_slow`] works on: a stroke waits to be read again, a lookup to be
    /// searched, or strokes that waited behind one of those to be read (one a call). The F723 is told
    /// (`flags::BUSY`).
    pub fn busy(&self) -> bool {
        // Strokes that waited behind one that is answered now
        let behind = !self.held.is_empty();
        self.slow.is_some() || self.search.is_some() || behind
    }

    /// Whether [`Self::read_slow`] has something to do: an answer is owed ([`Self::busy`]), a stroke is being read
    /// ahead, or a keymux reading waits to be read again by the brain.
    pub fn reading_slow(&self) -> bool {
        self.busy() || self.ahead.is_some() || self.walking() || !self.checks.is_empty()
    }

    /// Whether the pass for a word still being typed has more to read ([`Self::look_ahead`]).
    const fn walking(&self) -> bool {
        self.walk.is_some() && !self.walked
    }

    /// The keys of a chord begin to come up while an answer of the lookup window is on screen: whatever the stroke will
    /// be, it takes the answer back first, so that is typed on the time the keys take.
    pub fn chord_ends(&mut self, link: &mut BrainLink) {
        if !self.busy()
            && let Some(p) = &mut self.prompt
            && p.stage() == Stage::Result
        {
            let ops = p.erase();
            Self::queue_ops(link, 0, ops);
        }
    }

    /// The keys of a chord are coming up (`bits`: the stroke it is so far, which it nearly always stays): read it
    /// ahead, a go at a time in [`Self::read_slow`], on the time until its last key is up. Nothing is typed and
    /// nothing changes but what the solver remembers: when the stroke comes its readings are there, or the walk
    /// that was cut short to go on from. Only where a stroke given up leaves no trace: no mode on, no stroke owed.
    pub fn read_ahead(&mut self, bits: u32) {
        let reader = self.engine.translator.reader();
        if self.waits()
            || self.prompt.is_some()
            || reader.ahead_budget.is_none()
            || !reader.reads_again()
            || !self.takes_back(repeat::NO)
        {
            return;
        }
        if self.ahead_done != Some(bits) {
            self.ahead = Some(bits);
        }
    }

    /// One go at the stroke read ahead.
    fn go_ahead(&mut self, link: &mut BrainLink, bits: u32, now_ms: u32) {
        let began = self.stopwatch.map(|now| now());
        self.go_ahead_untimed(link, bits, now_ms);
        if let (Some(now), Some(began)) = (self.stopwatch, began) {
            self.engine_times.ahead_max_us = self
                .engine_times
                .ahead_max_us
                .max(now().saturating_sub(began));
        }
    }

    /// A question it runs out of time on goes to keymux already (racing): its answer is there for the stroke when it
    /// comes, if it is that stroke.
    fn go_ahead_untimed(&mut self, link: &mut BrainLink, bits: u32, now_ms: u32) {
        let reader = self.engine.translator.reader();
        let _ = reader.take_question();
        reader.begin_stroke(true);
        reader.set_ahead(true);
        // Taken back whatever it reads (`Reader::ahead`): nothing comes of it here
        let _ = self.translate(bits, repeat::NO);
        let reader = self.engine.translator.reader();
        reader.set_ahead(false);
        let _ = reader.take_question();
        let expired = reader.take_expired();
        // Answers from keymux it took are the stroke's to count, when it comes
        reader.raced_used_clear();
        if reader.ran_out() {
            self.ahead = Some(bits);
        } else {
            self.ahead_done = Some(bits);
        }
        if let Some(q) = expired {
            self.ask_keymux(link, AHEAD_SEQ, q, now_ms);
        }
    }

    /// The window the board has up without keymux, and where it is.
    pub fn prompt(&self) -> Option<(Kind, Stage)> {
        self.prompt.as_ref().map(|p| (p.kind(), p.stage()))
    }

    /// The board's own window takes typed text: the lookup's word, the add window's translation. The F723 makes the
    /// steno keys plain QWERTY keys meanwhile (`link::flags::TEXT_ENTRY`) and keeps Esc and Enter for it.
    pub fn text_entry(&self) -> bool {
        self.prompt
            .as_ref()
            .is_some_and(|p| p.stage() == Stage::Text)
    }

    /// The entry the add window finished, once: written with [`Self::board_put`].
    pub const fn take_save(&mut self) -> Option<(Vec<u32>, String)> {
        self.save.take()
    }

    /// The entry [`Self::take_save`] gave could not be written: say so where the prompt was.
    pub fn save_failed(&mut self, link: &mut BrainLink) {
        Self::queue_ops(link, 0, alloc::vec![OutputOp::Text("add failed ".into())]);
    }

    /// Typed by hand while a prompt is up: whether the prompt took it. Enter the board kept (`keys::CONFIRM`) is
    /// always taken: it never reached the screen.
    fn prompt_key(&mut self, link: &mut BrainLink, c: char) -> bool {
        if c == keys::CONFIRM {
            if let Some(mut p) = self.prompt.take() {
                let next = p.enter();
                let _ = self.prompt_next(link, 0, p, next);
            }
            return true;
        }
        let Some(p) = &mut self.prompt else {
            return false;
        };
        match c {
            keys::ENTERED => false,
            keys::ESCAPE => {
                let ops = p.erase();
                self.prompt = None;
                Self::queue_ops(link, 0, ops);
                true
            }
            keys::FENCE | keys::DISTRUST => {
                self.prompt = None;
                false
            }
            c => {
                if p.by_hand(c) {
                    let ops = p.mend();
                    if !ops.is_empty() {
                        Self::queue_ops(link, 0, ops);
                    }
                    return true;
                }
                // With none of the prompt left on screen the key was the application's text's, as ever. Else the
                // prompt's line stays before the caret: the text before it is not known any more
                if !p.is_blank() {
                    self.engine.translator.start_fresh();
                }
                self.prompt = None;
                false
            }
        }
    }

    /// What `bits` means on a history of its own (nothing typed, nothing remembered by the engine). `None`: the
    /// solver ran out of this go's time on it (only with `retry`); the history is as it was, and the stroke is
    /// struck on it again by the next go.
    fn struck_on(
        &mut self,
        kind: Kind,
        history: &mut History,
        bits: u32,
        retry: bool,
    ) -> Option<Struck> {
        let translator = &mut self.engine.translator;
        translator.reader().begin_stroke(retry);
        let ops = translator.on_shadow(history, |t| t.stroke(bits));
        let _ = translator.reader().take_question();
        // The translator took the stroke back itself: it changes nothing before every question is answered
        if retry && translator.reader().ran_out() {
            return None;
        }
        let confirms = ops.iter().any(|op| match op {
            OutputOp::Text(text) => text.contains('\n'),
            OutputOp::Combo(combo) => {
                let combo = combo.trim();
                combo.eq_ignore_ascii_case("return") || combo.eq_ignore_ascii_case("kp_enter")
            }
            // The prompt's own stroke again (another window's is part of an outline)
            OutputOp::Command(command) => prompt_kind(command) == Some(kind),
            OutputOp::Backspaces(_) => false,
        });
        Some(if confirms {
            Struck::Confirm
        } else {
            Struck::Other(ops)
        })
    }

    fn empty_history(&self) -> History {
        let mut history = self.engine.translator.shadow();
        history.fence();
        history
    }

    /// A stroke while a prompt is up: the prompt's own ([`Prompted::Taken`]), or one that is read as usual after what
    /// is typed before it (a result line erased), or, with `retry`, one the solver ran out of this go's time on
    /// ([`Prompted::Cut`]: the prompt is as it was). A stroke in the board's window had no second go: its reading was
    /// typed cut short after the first 30 ms, the keys read back as sounds.
    fn prompt_stroke(
        &mut self,
        link: &mut BrainLink,
        seq: u16,
        bits: u32,
        retry: bool,
    ) -> Prompted {
        let Some(mut p) = self.prompt.take() else {
            return Prompted::Usual(Vec::new());
        };
        let undo = Layout::lyk().parse_stroke("*") == Some(bits);
        let struck = match p.stage() {
            // Undo takes back the text's last stroke while there is text
            Stage::Text if undo && !p.has_text() => Some(Struck::Undo),
            Stage::Text => {
                let mut history = core::mem::take(&mut p.history);
                let struck = self.struck_on(p.kind(), &mut history, bits, retry);
                p.history = history;
                struck
            }
            _ if undo => Some(Struck::Undo),
            _ => {
                let mut history = self.empty_history();
                self.struck_on(p.kind(), &mut history, bits, retry)
            }
        };
        let Some(struck) = struck else {
            self.prompt = Some(p);
            return Prompted::Cut;
        };
        let next = p.stroke(bits, struck);
        self.prompt_next(link, seq, p, next)
    }

    /// What the prompt `p` does next (`next`, for frame `seq`): it stays up, closes, saves or searches.
    fn prompt_next(&mut self, link: &mut BrainLink, seq: u16, p: Prompt, next: Next) -> Prompted {
        let ops = match next {
            Next::Again(ops) => return Prompted::Usual(ops),
            Next::Stay(ops) => {
                self.prompt = Some(p);
                ops
            }
            Next::Close(ops) => ops,
            Next::Save(ops, strokes, text) => {
                self.save = Some((strokes, text));
                ops
            }
            Next::Search(ops, word) => {
                self.prompt = Some(p);
                self.engine_times.searches += 1;
                let walk = self.walk.take().filter(|w| w.finds(&word));
                let walk = walk.or_else(|| Walk::new(&word));
                self.search = Some(Search { seq, word, walk });
                ops
            }
        };
        Self::queue_ops(link, seq, ops);
        self.look_ahead();
        Prompted::Taken
    }

    /// A stroke that asked for a window while keymux is not there to open it: the board's own comes up after what the
    /// stroke typed.
    fn open_prompt(&mut self, ops: &mut Vec<OutputOp>) {
        if self.keymux {
            return;
        }
        let found = ops.iter().enumerate().find_map(|(at, op)| match op {
            OutputOp::Command(command) => prompt_kind(command).map(|kind| (at, kind)),
            _ => None,
        });
        let Some((at, kind)) = found else {
            return;
        };
        ops.remove(at);
        let history = self.empty_history();
        let (prompt, shown) = Prompt::open(kind, history);
        self.prompt = Some(prompt);
        ops.extend(shown);
    }

    /// One go at a pass over the packed dictionary, until `budget` (in the clock's unit) is up; with no clock the
    /// whole pass, which is megabytes of flash read. True when the pass is over.
    fn walk_go(&self, walk: &mut Walk, budget: Option<u64>) -> bool {
        let dict = self.engine.translator.dictionary();
        let limit = self
            .engine
            .translator
            .reader()
            .clock
            .zip(budget)
            .map(|((now, _), budget)| (now, now().saturating_add(budget)));
        while !dict.main.walk(walk) {
            if limit.is_some_and(|(now, until)| now() >= until) {
                return false;
            }
        }
        true
    }

    /// Every outline of `word` the dictionary (`walk`: its pass, over, [`Self::walk_go`]) and its overlay have,
    /// shortest first, written.
    fn outlines_of(&self, word: &str, walk: Option<&Walk>) -> Vec<String> {
        let dict = self.engine.translator.dictionary();
        let mut found: Vec<(bool, Vec<u32>)> = Vec::new();
        if let Some(walk) = walk {
            dict.main.walked(walk, word, |strokes, exact| {
                found.push((!exact, strokes.to_vec()));
            });
        }
        let overlay = dict.overlay();
        // What the overlay has an entry for is the overlay's to say
        found.retain(|(_, strokes)| overlay.entry(strokes).is_none());
        for (strokes, entry) in overlay.iter() {
            if entry.op == steno_protocol::dict::op::PUT && entry.text.eq_ignore_ascii_case(word) {
                found.push((entry.text != word, strokes.clone()));
            }
        }
        // The word as written first; then the fewest strokes, then the fewest keys
        found.sort_by_key(|(loose, strokes)| {
            let keys: u32 = strokes.iter().map(|s| s.count_ones()).sum();
            (*loose, strokes.len(), keys, strokes.clone())
        });
        found.truncate(SHOWN);
        found
            .iter()
            .map(|(_, strokes)| Layout::lyk().render_strokes(strokes))
            .collect()
    }

    /// Read on at the stroke whose first reading ran out of time: one slice ([`Solver::slow_budget`]) of the solver's
    /// work, which goes on where the slice before stopped. When the stroke is read, queue what it types, then what
    /// waited behind it; else it is taken back again and waits for its next slice, up to [`SOLVER_SLICES`] of them
    /// (the last one's reading is typed as it is). The glue calls it between its link's transfers
    /// (`Session::work`), so the F723 is never left without an answer for longer than a slice. False with nothing
    /// to read.
    pub fn read_slow(&mut self, link: &mut BrainLink, now_ms: u32) -> bool {
        if let Some(mut search) = self.search.take() {
            let began = self.stopwatch.map(|now| now());
            let budget = self.engine.translator.reader().slow_budget;
            let done = search
                .walk
                .as_mut()
                .is_none_or(|walk| self.walk_go(walk, budget));
            self.engine_times.search_goes += 1;
            if let (Some(now), Some(began)) = (self.stopwatch, began) {
                self.engine_times.search_max_us = self
                    .engine_times
                    .search_max_us
                    .max(now().saturating_sub(began));
            }
            if !done {
                self.search = Some(search);
                return true;
            }
            let outlines = self.outlines_of(&search.word, search.walk.as_ref());
            if let Some(p) = &mut self.prompt {
                let ops = p.answer(&search.word, &outlines);
                Self::queue_ops(link, search.seq, ops);
            }
            return true;
        }
        let Some(mut slow) = self.slow.take() else {
            // Nothing is being read: the next of what waited behind
            if !self.held.is_empty() {
                self.release_held(link, now_ms);
                return true;
            }
            // Nothing is owed: the stroke whose keys are coming up
            if let Some(bits) = self.ahead.take() {
                if self.takes_back(repeat::NO) {
                    self.go_ahead(link, bits, now_ms);
                }
                return true;
            }
            // The word being typed: the dictionary's pass for it
            if self.walking()
                && let Some(mut walk) = self.walk.take()
            {
                self.walked = self.walk_go(&mut walk, Some(LOOK_AHEAD_US));
                self.walk = Some(walk);
                return true;
            }
            // Nothing at all: a go at reading a keymux reading again
            return self.check_one();
        };
        self.poll(link, now_ms);
        // The stroke's question just went to keymux: no slice yet, the link served with the slave armed, so the
        // answer lands ([`OFFLOAD_PAUSE_MS`])
        let quick = self.quick();
        let pause = quick
            && self.asked.iter_mut().any(|a| {
                a.seq == slow.seq
                    && !a.answered
                    && now_ms.wrapping_sub(*a.paused_at.get_or_insert(now_ms)) < OFFLOAD_PAUSE_MS
            });
        if pause {
            self.slow = Some(slow);
            return true;
        }
        // A question of this stroke out to keymux and not timed out: a short slice, so its answer is taken soon. It
        // does not count against the stroke's slices: the brain reads it for as long as without keymux, at least
        let waiting = quick
            && self.asked.iter().any(|a| {
                a.seq == slow.seq
                    && !a.answered
                    && !a.timed_out
                    && now_ms.wrapping_sub(a.sent_ms) < OFFLOAD_WAIT_MS
            });
        if waiting {
            slow.short += 1;
        } else {
            slow.slices += 1;
        }
        let reader = self.engine.translator.reader();
        reader.race_slice.set(waiting.then_some(OFFLOAD_SLICE_US));
        self.go_at(link, slow, now_ms);
        self.engine.translator.reader().race_slice.set(None);
        true
    }

    /// The clocks now, for [`Self::go_over`].
    fn mark(&self) -> Option<Mark> {
        let now = self.stopwatch?;
        let reader = self.engine.translator.reader();
        Some(Mark {
            at: now(),
            solving_us: reader.counters().solving_us,
            grouping_us: reader.grouping().us,
            copying_us: self.engine_times.copying_us,
        })
    }

    /// A go at a stroke that began at `mark` is over: what it was made of, for the status's engine page.
    fn go_over(&mut self, mark: Option<Mark>, kind: u16) {
        let (Some(now), Some(mark)) = (self.stopwatch, mark) else {
            return;
        };
        let reader = self.engine.translator.reader();
        let go = Go {
            took_us: now().saturating_sub(mark.at),
            solving_us: reader.counters().solving_us.saturating_sub(mark.solving_us),
            grouping_us: reader.grouping().us.saturating_sub(mark.grouping_us),
            copying_us: self.engine_times.copying_us.saturating_sub(mark.copying_us),
            kind,
        };
        self.engine_times.go(go);
    }

    /// A copy of the engine as it is, to put back ([`Self::taken_back`]): the whole history, timed.
    fn snapshot(&mut self) -> Snapshot {
        let began = self.stopwatch.map(|now| now());
        let copy = self.engine.snapshot();
        self.copied(began);
        copy
    }

    /// A copy that was not needed goes.
    fn dropped(&mut self, copy: Option<Snapshot>) {
        if let Some(copy) = copy {
            let began = self.stopwatch.map(|now| now());
            drop(copy);
            self.copied(began);
        }
    }

    fn copied(&mut self, began: Option<u64>) {
        if let (Some(now), Some(began)) = (self.stopwatch, began) {
            self.engine_times.copied(now().saturating_sub(began));
        }
    }

    /// A go at a stroke that began at `go` on the stopwatch is over.
    fn went(&self, track: &mut Track, go: Option<u64>) {
        if let (Some(now), Some(go)) = (self.stopwatch, go) {
            let took = now().saturating_sub(go);
            track.goes += 1;
            track.going_us += took;
            track.longest_us = track.longest_us.max(took);
        }
    }

    /// The solver's counters and the page windows' now.
    fn counters(&self) -> Counters {
        let mut c = self.engine.translator.reader().counters();
        if let Some(io) = self.io {
            c.io = io();
        }
        c
    }

    /// Whether a stroke struck now that the solver gives up needs nothing kept to put back: the translator takes
    /// it back itself (`Engine::takes_back_itself`; a repeat marks the strokes before it first, so it does not).
    const fn takes_back(&self, repeat: u8) -> bool {
        !matches!(repeat, repeat::FIRST | repeat::AGAIN) && self.engine.takes_back_itself()
    }

    /// A stroke whose reading ran out of time is as if never struck: put back from `rewind` (kept when the
    /// translator could not take it back itself), else taken back by the translator. False when neither holds (the
    /// stroke got through some other way: then what it typed stands).
    fn taken_back(&mut self, rewind: Option<Snapshot>) -> bool {
        match rewind {
            Some(rewind) => {
                let began = self.stopwatch.map(|now| now());
                self.engine.restore(rewind);
                self.copied(began);
                true
            }
            None => self.engine.translator.gave_up(),
        }
    }

    fn translate(&mut self, bits: u32, kind: u8) -> Vec<OutputOp> {
        let kind = match kind {
            repeat::FIRST => Repeat::First,
            repeat::AGAIN => Repeat::Again,
            _ => Repeat::No,
        };
        self.engine.stroke(bits, kind)
    }

    fn run_stroke(&mut self, link: &mut BrainLink, seq: u16, bits: u32, repeat: u8, now_ms: u32) {
        let began = self.stopwatch.map(|now| now());
        let slow = Slow {
            seq,
            bits,
            repeat,
            slices: 0,
            short: 0,
            began,
            track: Track {
                began: began.unwrap_or(0),
                from: self.counters(),
                ..Track::default()
            },
            cut: None,
            erase: Vec::new(),
            asked: self.engine.translator.reader().asked.get(),
        };
        self.go_at(link, slow, now_ms);
    }

    /// One go at a stroke: its first ([`Self::run_stroke`], `slices` 0) or a later one ([`Self::read_slow`]). Every
    /// go takes the stroke from where it came in: through the board's window when one is up, then the engine. A go
    /// the solver runs out of time on leaves everything as it was and the stroke in [`Self::slow`] for the next;
    /// the last one queues what the stroke types.
    fn go_at(&mut self, link: &mut BrainLink, mut slow: Slow, now_ms: u32) {
        use steno_protocol::dict::detail::engine as kind;
        let first = slow.slices == 0 && slow.short == 0;
        let go = self.stopwatch.map(|now| now());
        let mark = self.mark();
        let reader = self.engine.translator.reader();
        // A stroke whose reading runs out of time is taken back untyped and read on with more time once its ack is
        // out: a reading cut short types the keys read back as sounds. With keymux racing, the question that ran out
        // goes to keymux too, and the first go is short while keymux answers
        let retry = if first {
            reader.reads_again()
        } else {
            slow.slices < SOLVER_SLICES
        };
        self.go_begins(first, retry);
        let mut rewind = None;
        // The stroke stands, a command of it was cut short: on with the command
        let was_cut = slow.cut.take();
        let commanded = was_cut.is_some();
        let mut ops = if let Some((mut head, tail)) = was_cut {
            self.engine_times.resumed += 1;
            self.engine.translator.reader().begin_stroke(retry);
            head.extend(self.engine.resume(tail));
            head
        } else {
            match self.prompt_stroke(link, slow.seq, slow.bits, retry) {
                Prompted::Taken => {
                    self.gone(&mut slow, go, mark, first);
                    if !first {
                        self.read_again += 1;
                        self.timed(slow.began, &slow.track);
                    }
                    return;
                }
                Prompted::Cut => {
                    self.gone(&mut slow, go, mark, first);
                    self.ran_out_first(&slow, first);
                    self.slow = Some(slow);
                    return;
                }
                Prompted::Usual(erase) => slow.erase.extend(erase),
            }
            // `{:tape:peek}` shows keymux's tape while it is held (keymux does that from the keys mirrored to it):
            // it types nothing and takes no place in the history
            if self
                .engine
                .translator
                .dictionary()
                .lookup(&[slow.bits])
                .is_some_and(|entry| entry.trim().eq_ignore_ascii_case("{:tape:peek}"))
            {
                self.gone(&mut slow, go, mark, first);
                Self::queue_ops(link, slow.seq, slow.erase);
                return;
            }
            if first && !self.engine.takes_back_itself() {
                self.engine_times.mode_strokes += 1;
            }
            // The engine as it is now, to put back: only when the translator cannot take the stroke back itself (a
            // mode is on, the stroke is a repeat). Copying the history before every stroke cost more than most
            // strokes
            rewind = (retry && !self.takes_back(slow.repeat)).then(|| self.snapshot());
            let reader = self.engine.translator.reader();
            let _ = reader.take_question();
            reader.begin_stroke(retry);
            self.translate(slow.bits, slow.repeat)
        };
        let ran_out = self.engine.translator.reader().ran_out();
        let given_up = if retry && ran_out && !commanded {
            self.taken_back(rewind)
        } else {
            self.dropped(rewind);
            false
        };
        self.went(&mut slow.track, go);
        self.go_over(
            mark,
            if commanded {
                kind::KIND_COMMAND
            } else if first {
                kind::KIND_FIRST
            } else {
                kind::KIND_SLICE
            },
        );
        let expired = self.go_ends();
        if given_up {
            let _ = self.engine.translator.reader().take_question();
            self.ran_out_first(&slow, first);
            // The question that ran out goes to keymux too (when racing): the next go may have its answer
            if let Some(q) = expired {
                self.ask_keymux(link, slow.seq, q, now_ms);
            }
            self.slow = Some(slow);
            return;
        }
        // The stroke stands, but a command of it ran out of time on the question it asks (the key groups of the
        // last reading, `{:outline:last}`): what the stroke typed waits, and the command is gone on with in slices
        if retry
            && ran_out
            && let Some(at) = cut_at(&ops)
        {
            let _ = self.engine.translator.reader().take_question();
            let tail = ops.split_off(at);
            slow.cut = Some((ops, tail));
            self.slow = Some(slow);
            return;
        }
        self.answered(link, slow, ops, ran_out);
    }

    /// The solver's budgets for a go: a slice's (not the first go), and the race's short first go while keymux answers.
    fn go_begins(&self, first: bool, retry: bool) {
        let reader = self.engine.translator.reader();
        reader.set_slow(!first);
        let quick = first && retry && self.quick();
        reader.race_first.set(quick.then_some(OFFLOAD_FIRST_US));
    }

    /// The go's budgets back to the usual ones; the question it ran out on, if any (for keymux).
    fn go_ends(&self) -> Option<Question> {
        let reader = self.engine.translator.reader();
        reader.set_slow(false);
        reader.race_first.set(None);
        reader.take_expired()
    }

    /// A stroke is read ([`Self::go_at`]'s last go at it): its timing, the window it may open, its race questions
    /// settled, and what it types queued.
    fn answered(
        &mut self,
        link: &mut BrainLink,
        mut slow: Slow,
        mut ops: Vec<OutputOp>,
        ran_out: bool,
    ) {
        let first = slow.slices == 0 && slow.short == 0;
        if !first {
            self.read_again += 1;
            if ran_out {
                self.read_again_late += 1;
                self.phases.cut_short += 1;
            }
        }
        // A stroke the solver read: how long its answer took
        if !first || self.engine.translator.reader().asked.get() != slow.asked {
            self.timed(slow.began, &slow.track);
        }
        let _ = self.engine.translator.reader().take_question();
        self.settle_race(slow.seq);
        self.open_prompt(&mut ops);
        if !slow.erase.is_empty() {
            ops.splice(0..0, core::mem::take(&mut slow.erase));
        }
        Self::queue_ops(link, slow.seq, ops);
    }

    /// A go that ended in the board's window is over.
    fn gone(&mut self, slow: &mut Slow, go: Option<u64>, mark: Option<Mark>, first: bool) {
        use steno_protocol::dict::detail::engine as kind;
        self.went(&mut slow.track, go);
        self.go_over(
            mark,
            if first {
                kind::KIND_FIRST
            } else {
                kind::KIND_SLICE
            },
        );
        self.engine.translator.reader().set_slow(false);
    }

    /// Why a stroke's first go was not enough: its one question, or several sharing it.
    const fn ran_out_first(&mut self, slow: &Slow, first: bool) {
        if !first {
            return;
        }
        let asked = self.engine.translator.reader().asked.get();
        if asked.wrapping_sub(slow.asked) > 1 {
            self.phases.out_several += 1;
        } else {
            self.phases.out_one_question += 1;
        }
    }

    /// Ask keymux a question the solver ran out of time on (stroke frame `seq`): unless racing is off, it was asked
    /// already, keymux's reading is in, or the question would not read the same in a report (the outline does not
    /// fit, or the context cut to fit ends on another word before the run).
    fn ask_keymux(&mut self, link: &mut BrainLink, seq: u16, q: Question, now_ms: u32) {
        if !self.racing() {
            return;
        }
        let same = |a: &Asked| a.run == q.run && a.before == q.before && a.lane == q.lane;
        if self.asked.iter().any(same)
            || self
                .engine
                .translator
                .reader()
                .has_raced(&q.run, &q.before, q.lane)
        {
            return;
        }
        let outline = Layout::lyk().render_strokes(&q.run);
        if outline.len() > steno_protocol::tagteam::OFFLOAD_QUESTION {
            self.race_stats.unsent += 1;
            return;
        }
        let cut = steno_protocol::tagteam::offload_context(outline.len(), q.before.as_bytes());
        let cut = core::str::from_utf8(cut).unwrap_or("");
        // The solver reads the context only for the word it ends on: that word must be the same in what keymux gets
        if steno_solver::core::previous_word(cut) != steno_solver::core::previous_word(&q.before) {
            self.race_stats.unsent += 1;
            return;
        }
        self.next_id = self.next_id.wrapping_add(1);
        let id = self.next_id;
        link.send(Out::SolverOffload {
            stroke_seq: id,
            lane: q.lane,
            outline,
            context: String::from(cut),
        });
        self.race_stats.offloaded += 1;
        // Questions of strokes long typed whose answers never came: not kept for ever
        while self.asked.len() >= RACED_KEPT {
            self.asked.pop_front();
        }
        self.asked.push_back(Asked {
            id,
            seq,
            run: q.run,
            before: q.before,
            lane: q.lane,
            sent_ms: now_ms,
            sent_us: self.stopwatch.map(|now| now()),
            answered: false,
            timed_out: false,
            paused_at: None,
        });
    }

    /// Stroke `seq` is answered: its questions out to keymux are settled (keymux's reading typed, or the brain's),
    /// and the keymux readings typed for the first time wait for the brain's check.
    fn settle_race(&mut self, seq: u16) {
        let (used, first) = self.engine.translator.reader().raced_used();
        let mut mine = Vec::new();
        self.asked.retain(|a| {
            // A question asked while the stroke's keys came up is this stroke's when its answer was used, and done
            // with once answered or timed out
            let ahead = a.seq == AHEAD_SEQ && (used.contains(&a.id) || a.answered || a.timed_out);
            if a.seq == seq || ahead {
                mine.push(a.id);
                false
            } else {
                true
            }
        });
        for id in &mine {
            if used.contains(id) {
                self.race_stats.keymux_first += 1;
            } else {
                self.race_stats.brain_first += 1;
            }
        }
        self.race_stats.reused += used.iter().filter(|id| !mine.contains(id)).count() as u64;
        self.checks.extend(first);
    }

    /// keymux's answer to race question `id`: kept when it is from the brain's own blob (the next slice of the
    /// stroke that asked is answered from it), else counted and dropped. `blob_id` 0: keymux (or the F723) declined.
    pub fn race_answer(
        &mut self,
        _link: &mut BrainLink,
        id: u16,
        blob_id: u64,
        reading: Option<&[u8]>,
        _now_ms: u32,
    ) {
        // A question settled already (the brain read it first, or the stroke was dropped): nothing to do
        let Some(a) = self.asked.iter_mut().find(|a| a.id == id && !a.answered) else {
            return;
        };
        a.answered = true;
        let in_time = !a.timed_out;
        if blob_id == 0 {
            // No reading by keymux's deadline: as good as none in time, for the short budgets
            self.race_stats.declined += 1;
            if a.seq != AHEAD_SEQ {
                self.misses += 1;
            }
            return;
        }
        let reading = match reading.map(core::str::from_utf8) {
            None => Some(None),
            Some(Ok(text)) => Some(Some(String::from(text))),
            Some(Err(_)) => None,
        };
        let (Some(reading), true, false) = (reading, blob_id == self.blob_id, self.distrusted)
        else {
            // keymux reads another blob (a board one lexicon push behind): as good as no answer, for the short budgets
            self.race_stats.refused += 1;
            if a.seq != AHEAD_SEQ {
                self.misses += 1;
            }
            return;
        };
        if in_time {
            self.misses = 0;
        }
        if let (Some(now), Some(sent)) = (self.stopwatch, a.sent_us) {
            let took = now().saturating_sub(sent);
            self.race_stats.rtt_us += took;
            self.race_stats.rtt_n += 1;
            self.race_stats.rtt_max_us = self.race_stats.rtt_max_us.max(took);
        }
        let raced = Raced {
            id,
            run: a.run.clone(),
            before: a.before.clone(),
            lane: a.lane,
            reading,
            checked: false,
        };
        self.engine.translator.reader().add_raced(raced);
    }

    /// One go at reading the oldest keymux reading typed again ([`CHECK_SLICE_US`]): the same is verified, another
    /// is a mismatch, which turns the race off. False with none to read.
    fn check_one(&mut self) -> bool {
        let Some(c) = self.checks.front() else {
            return false;
        };
        let reader = self.engine.translator.reader();
        let found = reader.check(&c.run, &c.before, c.lane, CHECK_SLICE_US);
        self.check_goes += 1;
        match found {
            Some(mine) => {
                if mine == c.reading {
                    self.race_stats.verified += 1;
                } else {
                    self.race_stats.mismatches += 1;
                    self.distrusted = true;
                    reader.clear_raced();
                    self.asked.clear();
                }
            }
            // Not read to the end in the time a stroke gets in all: given up
            None if u64::from(self.check_goes) * CHECK_SLICE_US >= SOLVER_SLOW_BUDGET_US => {
                self.race_stats.unchecked += 1;
            }
            None => return true,
        }
        self.checks.pop_front();
        self.check_goes = 0;
        true
    }

    /// Time passing: a race question keymux has not answered in [`OFFLOAD_WAIT_MS`] is a timeout (nothing waits
    /// for it: the brain reads on).
    pub fn poll(&mut self, _link: &mut BrainLink, now_ms: u32) {
        for a in &mut self.asked {
            // A stroke's question is timed from when it was queued, or from when the brain held off for it (about
            // when it went out), whichever is later
            let from = a.paused_at.unwrap_or(a.sent_ms);
            let waited = now_ms
                .wrapping_sub(a.sent_ms)
                .min(now_ms.wrapping_sub(from));
            if !a.answered && !a.timed_out && waited >= OFFLOAD_WAIT_MS {
                a.timed_out = true;
                self.race_stats.timeouts += 1;
                // Only a stroke's own question counts against keymux: one asked while keys came up may be of a chord
                // that never came
                if a.seq != AHEAD_SEQ {
                    self.misses += 1;
                }
            }
        }
    }

    /// What waited behind a stroke goes on, in order, up to and with the next stroke. The strokes after that one
    /// wait for the next call ([`Self::read_slow`], which the glue calls between its link's transfers while
    /// [`Self::reading_slow`]): each stroke's first go is a call of its own, so the brain's loop is never away from
    /// its link for several strokes' goes on end, however many waited.
    fn release_held(&mut self, link: &mut BrainLink, now_ms: u32) {
        while self.slow.is_none()
            && self.search.is_none()
            && let Some(held) = self.held.pop_front()
        {
            match held {
                Held::Stroke(seq, bits, repeat, since) => {
                    if let (Some(now), Some(since)) = (self.stopwatch, since) {
                        self.phases.waited(now().saturating_sub(since));
                    }
                    self.run_stroke(link, seq, bits, repeat, now_ms);
                    break;
                }
                Held::Keys(text) => self.keys_now(link, &text),
            }
        }
    }

    /// Queue what a stroke's answer types. The F723 echoes a stroke's answer to keymux (tag-team `STROKE_ECHO`, its
    /// tape and its preview strike the same stroke on their own translator) and must see it as one: every frame of it
    /// but the last says more follows (`flags::MORE`), and an answer that types nothing, or ends in an engine command,
    /// ends with an empty output frame. Without that keymux saw a stroke that typed nothing not at all and one that
    /// typed in several frames several times, and its translator drifted from the board's.
    fn queue_ops(link: &mut BrainLink, seq: u16, ops: Vec<OutputOp>) {
        let mut frames: Vec<Out> = Vec::new();
        let mut backspaces = 0usize;
        let flush = |frames: &mut Vec<Out>, backspaces: &mut usize, text: &str| {
            if *backspaces > 0 || !text.is_empty() {
                frames.extend(crate::link::output_frames(
                    seq,
                    u16::try_from(*backspaces).unwrap_or(u16::MAX),
                    text,
                ));
                *backspaces = 0;
            }
        };
        for op in ops {
            match op {
                OutputOp::Backspaces(n) => backspaces += n,
                OutputOp::Text(text) => flush(&mut frames, &mut backspaces, &text),
                OutputOp::Combo(combo) => {
                    flush(&mut frames, &mut backspaces, "");
                    frames.push(Out::Command {
                        stroke_seq: seq,
                        kind: CommandKind::KeyCombo,
                        text: combo,
                        more: false,
                    });
                }
                OutputOp::Command(command) => {
                    flush(&mut frames, &mut backspaces, "");
                    // A command line from a dictionary never leaves the keyboard
                    if !command.starts_with("shell:") {
                        frames.push(Out::Command {
                            stroke_seq: seq,
                            kind: CommandKind::Engine,
                            text: command,
                            more: false,
                        });
                    }
                }
            }
        }
        flush(&mut frames, &mut backspaces, "");
        let typed_last = matches!(
            frames.last(),
            Some(
                Out::Output { .. }
                    | Out::Command {
                        kind: CommandKind::KeyCombo,
                        ..
                    }
            )
        );
        if !typed_last {
            frames.push(Out::Output {
                stroke_seq: seq,
                backspaces: 0,
                text: String::new(),
                more: false,
            });
        }
        let last = frames.len() - 1;
        for (i, mut frame) in frames.into_iter().enumerate() {
            if let Out::Output { more, .. } | Out::Command { more, .. } = &mut frame {
                *more = i < last;
            }
            link.send(frame);
        }
    }

    /// Forget the text so far: focus moved (keymux's fence: the engine's modes stay). A held stroke and those behind
    /// it are dropped: they belong to the old place.
    pub fn reset(&mut self) {
        // Their strokes are dropped: their questions are settled by nobody
        self.asked.clear();
        self.slow = None;
        self.search = None;
        self.walk = None;
        self.walked = false;
        self.ahead = None;
        self.ahead_done = None;
        // The text it typed is not where the caret is any more
        self.prompt = None;
        self.held.clear();
        self.engine.translator.start_fresh();
    }

    /// The F723 (re)started: a new session, no mode on.
    pub fn restart(&mut self) {
        self.engine.normal();
        self.reset();
    }

    pub fn set_options(
        &mut self,
        spaces_after: bool,
        start_attached: bool,
        start_capitalized: bool,
    ) {
        let mut options = self.engine.options();
        options.spaces_after = spaces_after;
        options.start_attached = start_attached;
        options.start_capitalized = start_capitalized;
        self.engine.translator.set_options(options);
    }
}
