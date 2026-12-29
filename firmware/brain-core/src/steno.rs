//! Strokes in, typing out: keymux's translator over the packed dictionary, lyk's solver after it for the runs the
//! dictionary misses, and the engine commands that belong to the engine itself.
//!
//! The solver is asked as keymux's plugin chain asks lyk's plugin (`lyk-steno-theory/src/rules/solve/plugin.rs`):
//! only for a run that is one word (every stroke after the first carries the join key `+`), with the text before
//! the run as its context and the name lane open when the stroke just before the run was `#` alone. A stroke
//! keymux would write with digits (`#` and a number key) reaches the plugin as digits, which lyk's parser refuses,
//! so it gets no reading here either.
//!
//! **Offload** (keymux there and agreed, `tagteam::caps::SOLVER_OFFLOAD`): a stroke the solver read is held, its
//! question goes to keymux through the F723, and the brain waits up to [`OFFLOAD_WAIT_MS`]: keymux's answer, when
//! it comes in time and differs, replaces the brain's (the stroke is struck again from the history before it, with
//! keymux's reading given for that run); else the brain's own is typed. Strokes after it wait behind it, in order.
//!
//! **Time** (no keymux to ask): a stroke's first reading has [`SOLVER_BUDGET_US`], keymux's 30 ms. One that runs out
//! of it is taken back untyped, the engine as it was before it, and read on in slices of [`SOLVER_SLICE_US`] by
//! [`Brain::read_slow`], which the glue calls between its link's transfers (`Session::work`; the F723 is told to
//! wait, `flags::BUSY`): the solver keeps the walk a slice cut short and goes on from it (`steno_solver`'s
//! `Partial`), so no slice's work is lost and the brain's loop is never away from the link for longer than a slice,
//! however long the stroke takes. Strokes and keys after it wait behind it, in order. Only after
//! [`SOLVER_SLOW_BUDGET_US`] in all is a reading typed cut short: what was read and the rest of the keys read back as
//! sounds (`STWI` as "stwih" for *city*), which keymux, whose plugin answers in a few milliseconds on a PC, never does.

use crate::link::{BrainLink, Out};
use crate::overlay::{Layered, Overlay, Region};
use crate::phases::{Counters, Phases, Track};
use crate::prompt::{Kind, Next, Prompt, SHOWN, Stage, Struck};
use crate::timing::Timing;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use steno_engine::dict::PackedDict;
use steno_engine::engine::{Engine, Repeat, Snapshot};
use steno_engine::formatter::Options;
use steno_engine::layout::{Layout, NUMBER};
use steno_engine::translate::{Dictionary, History, OutputOp, Reader, Translator};
use steno_protocol::link::{CommandKind, keys, repeat};
use steno_solver::{Model, Paged, Scratch};

/// lyk's join key in keymux's stroke bits.
pub const JOIN: u32 = 1 << 23;

/// How long a held stroke waits for keymux's answer to its solver question.
pub const OFFLOAD_WAIT_MS: u32 = 30;

/// How long a stroke's first solver reading may take, in microseconds on the brain's clock: keymux's
/// `plugin_deadline_ms`. A stroke read in time is answered as fast as ever, and the F723 never waits for it.
pub const SOLVER_BUDGET_US: u64 = 30_000;

/// How long a stroke whose first reading ran out of time may be read on for in all, in microseconds
/// ([`Brain::read_slow`], in slices of [`SOLVER_SLICE_US`]), every question of it counted. Past it the reading is typed
/// cut short: the stroke's keys read back as sounds (`STWI` as "stwih" for *city*), which keymux never does, so it is
/// long. The F723's patience does not bound it: the link is served after every slice (its ack is out, every frame
/// says `flags::BUSY`), so the brain is never silent for longer than a slice.
pub const SOLVER_SLOW_BUDGET_US: u64 = 4_000_000;

/// How long one go at a stroke that is read again may take, in microseconds ([`Brain::read_slow`]): the longest the
/// brain's loop is away from its link for the solver. The solver goes on where the go before stopped, so a short
/// slice costs only the stroke's dictionary lookups again (a millisecond or two).
pub const SOLVER_SLICE_US: u64 = 25_000;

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
    /// Questions asked and answered, and how many ran out of time
    pub asked: core::cell::Cell<u32>,
    pub late: core::cell::Cell<u32>,
    /// The last run read (for an offload question)
    question: RefCell<Option<Question>>,
    /// An answer to give for one run instead of reading it (keymux's)
    preset: RefCell<Option<(Vec<u32>, String)>>,
    /// The lexicon is being rewritten: it is not read
    paused: core::cell::Cell<bool>,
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
            asked: core::cell::Cell::new(0),
            late: core::cell::Cell::new(0),
            question: RefCell::new(None),
            preset: RefCell::new(None),
            paused: core::cell::Cell::new(false),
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
    }

    /// Remember no readings (every question read in full, as before `MEMO_RUNS`): for measuring.
    pub fn forget_readings(&mut self) {
        self.scratch.get_mut().remember_readings(0);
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
        // keymux asks with the outline as it writes it, and gets keys back in its own bits
        let outline = Layout::lyk().render_strokes(strokes);
        let groups = model.groups_after(&outline, before, prev_stroke == Some(NUMBER))?;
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
        let model = self.model.as_ref().filter(|_| !self.paused.get());
        // Asked as keymux asks lyk's plugin: the outline as keymux writes it, parsed by lyk (a stroke written with
        // digits, `+ə`, ... is no stroke to lyk, so the run gets no reading)
        let outline = Layout::lyk().render_strokes(strokes);
        let answer = model.and_then(|model| {
            let mut sc = self.scratch.borrow_mut();
            // The budget starts at the solver's first look at the clock: a question answered from remembered
            // readings takes none
            match (self.clock, self.until.get()) {
                // A question before this one started the go's budget: this one has what is left of it
                (Some((now, _)), Some(until)) => {
                    sc.set_deadline(Some(steno_solver::Deadline { now, until }));
                }
                (clock, _) => sc.set_budget(clock.map(|(now, budget)| {
                    let budget = if self.ahead.get() {
                        self.ahead_budget.unwrap_or(budget)
                    } else if self.slow.get() {
                        self.slow_budget.unwrap_or(budget)
                    } else {
                        budget
                    };
                    (now, budget)
                })),
            }
            // A reading cut short of a stroke that is read again is not used: none is made
            sc.set_drop_cut(self.retrying.get());
            self.asked.set(self.asked.get() + 1);
            let began = self.stopwatch.map(|now| now());
            let answer = model.answer_in(&mut sc, &outline, before, lane);
            if let (Some(now), Some(began)) = (self.stopwatch, began) {
                self.solving_us
                    .set(self.solving_us.get() + now().saturating_sub(began));
            }
            if self.until.get().is_none() {
                self.until.set(sc.deadline().map(|d| d.until));
            }
            if sc.expired() {
                self.late.set(self.late.get() + 1);
                self.ran_out.set(true);
            }
            answer
        });
        *self.question.borrow_mut() = Some(Question {
            run: strokes.to_vec(),
            before: String::from(before),
            lane,
            answer: answer.clone(),
        });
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

/// A stroke held for keymux's answer.
struct Pending {
    seq: u16,
    bits: u32,
    repeat: u8,
    /// The engine before the stroke
    before: Snapshot,
    /// What the stroke types with the brain's own reading
    ops: Vec<OutputOp>,
    question: Question,
    since_ms: u32,
}

/// What waits behind a held stroke.
enum Held {
    /// Frame, bits, repeat, and when it came on the stopwatch
    Stroke(u16, u32, u8, Option<u64>),
    Keys(String),
}

/// A stroke read again in slices ([`Brain::read_slow`]).
#[derive(Clone, Copy, Debug)]
struct Slow {
    seq: u16,
    bits: u32,
    repeat: u8,
    /// Slices it has had
    slices: u32,
    /// When its first go began, on the stopwatch ([`Brain::stopwatch`])
    began: Option<u64>,
    /// What it has cost so far
    track: Track,
}

/// The engine on the brain.
pub struct Brain<'a> {
    /// The packed dictionary with the overlay in front (`crate::overlay`)
    pub engine: Engine<Layered<'a>, Solver<'a>>,
    /// keymux agreed to read solver misses too
    offload: bool,
    pending: Option<Pending>,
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
    /// Questions sent to keymux, answers of keymux's typed, questions keymux did not answer in time
    pub offloaded: u32,
    pub keymux_won: u32,
    pub offload_late: u32,
    /// Strokes read again with more time, and how many of those ran out of it too (typed with what was read)
    pub read_again: u32,
    pub read_again_late: u32,
    /// keymux is there and runs steno's windows itself (`STENO_ON_BOARD` agreed)
    keymux: bool,
    /// The board's own add or lookup window (`crate::prompt`), without keymux
    prompt: Option<Prompt>,
    /// An entry the add window made, for [`Self::take_save`]
    save: Option<(Vec<u32>, String)>,
    /// A word the lookup window searches for in [`Self::read_slow`], and the stroke that asked
    search: Option<(u16, String)>,
    /// A clock for [`Self::timing`] (microseconds; `None`: nothing is timed). Not the solver's deadline clock: the
    /// host's models charge time for every look at that one.
    pub stopwatch: Option<fn() -> u64>,
    /// How long the strokes the solver read took, from their frame to their answer queued
    pub timing: Timing,
    /// Where that time went ([`crate::phases`])
    pub phases: Phases,
    /// The page windows' counters since the start, for [`Self::phases`]: reads and remaps of the lexicon's, then of
    /// the dictionary's (the glue's; `None`: not counted)
    pub io: Option<&'a dyn Fn() -> [u64; 4]>,
    /// The longest the glue's loop was held up, ms, and the page of the link and the memory as the glue last put it
    /// together (`steno_protocol::dict::detail::link`): both the glue's, for the status
    pub longest_loop_ms: u32,
    pub link_page: [u16; steno_protocol::dict::Detail::VALUES],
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
            offload: false,
            pending: None,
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
            io: None,
            longest_loop_ms: 0,
            link_page: [0; steno_protocol::dict::Detail::VALUES],
            probe: (0, 0, 0),
            offloaded: 0,
            keymux_won: 0,
            offload_late: 0,
            keymux: false,
            prompt: None,
            save: None,
            search: None,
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
            page => {
                let mut detail = steno_protocol::dict::Detail::new(page);
                if page == steno_protocol::dict::detail::link::PAGE {
                    detail.values = self.link_page;
                }
                return detail.encode(report[1]);
            }
        }
        let dict = self.engine.translator.dictionary();
        let main = (!dict.main.is_empty()).then_some(&dict.main);
        let mut answer = dict.overlay_mut().request(region, main, report, now_ms);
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
        self.engine
            .translator
            .dictionary()
            .overlay_mut()
            .apply(region, [item], 0, now_ms)
            .map(|(seq, _)| seq)
    }

    /// What keymux agreed to (`tagteam::caps`; the F723 sends it, 0 when keymux is not there).
    pub fn set_host(&mut self, link: &mut BrainLink, caps: u32, now_ms: u32) {
        self.offload = caps & steno_protocol::tagteam::caps::SOLVER_OFFLOAD != 0;
        self.keymux = caps & steno_protocol::tagteam::caps::STENO_ON_BOARD != 0;
        if !self.offload
            && let Some(p) = self.pending.take()
        {
            Self::queue_ops(link, p.seq, p.ops);
            self.release_held(link, now_ms);
        }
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

    /// Whether a stroke is held for keymux.
    pub const fn waiting(&self) -> bool {
        self.pending.is_some()
    }

    /// Whether the chord held (`stroke`, with `released` already up) is sent now (`{:firstup}`).
    pub fn sends_early(&self, released: u32, stroke: u32) -> bool {
        self.engine.sends_early(released, stroke)
    }

    /// What reached the PC outside steno (`link::keys`): keymux's journal of hand typing.
    pub fn keys(&mut self, link: &mut BrainLink, text: &str) {
        if self.waits() {
            self.held.push_back(Held::Keys(String::from(text)));
            return;
        }
        self.keys_now(link, text);
    }

    fn keys_now(&mut self, link: &mut BrainLink, text: &str) {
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

    /// A stroke waits (for keymux, or to be read again), or something still waits behind one that did: what comes
    /// now waits behind it.
    fn waits(&self) -> bool {
        self.pending.is_some() || self.busy()
    }

    /// Whether an answer is owed that [`Self::read_slow`] works on: a stroke waits to be read again, a lookup to be
    /// searched, or strokes that waited behind one of those to be read (one a call). The F723 is told
    /// (`flags::BUSY`).
    pub fn busy(&self) -> bool {
        // Strokes that waited behind one that is answered now
        let behind = !self.held.is_empty();
        let free = self.pending.is_none();
        self.slow.is_some() || self.search.is_some() || (behind && free)
    }

    /// Whether [`Self::read_slow`] has something to do: an answer is owed ([`Self::busy`]), or a stroke is being read
    /// ahead.
    pub fn reading_slow(&self) -> bool {
        self.busy() || self.ahead.is_some()
    }

    /// The keys of a chord are coming up (`bits`: the stroke it is so far, which it nearly always stays): read it
    /// ahead, a go at a time in [`Self::read_slow`], on the time until its last key is up. Nothing is typed and
    /// nothing changes but what the solver remembers: when the stroke comes its readings are there, or the walk
    /// that was cut short to go on from. Only where a stroke given up leaves no trace: no mode on, no stroke owed.
    pub fn read_ahead(&mut self, bits: u32) {
        let reader = self.engine.translator.reader();
        if self.waits()
            || self.offload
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
    fn go_ahead(&mut self, bits: u32) {
        let reader = self.engine.translator.reader();
        let _ = reader.take_question();
        reader.begin_stroke(true);
        reader.set_ahead(true);
        // Taken back whatever it reads (`Reader::ahead`): nothing comes of it here
        let _ = self.translate(bits, repeat::NO);
        let reader = self.engine.translator.reader();
        reader.set_ahead(false);
        let _ = reader.take_question();
        if reader.ran_out() {
            self.ahead = Some(bits);
        } else {
            self.ahead_done = Some(bits);
        }
    }

    /// The window the board has up without keymux, and where it is.
    pub fn prompt(&self) -> Option<(Kind, Stage)> {
        self.prompt.as_ref().map(|p| (p.kind(), p.stage()))
    }

    /// The entry the add window finished, once: written with [`Self::board_put`].
    pub const fn take_save(&mut self) -> Option<(Vec<u32>, String)> {
        self.save.take()
    }

    /// The entry [`Self::take_save`] gave could not be written: say so where the prompt was.
    pub fn save_failed(&mut self, link: &mut BrainLink) {
        Self::queue_ops(link, 0, alloc::vec![OutputOp::Text("add failed ".into())]);
    }

    /// Typed by hand while a prompt is up: whether the prompt took it.
    fn prompt_key(&mut self, link: &mut BrainLink, c: char) -> bool {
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
                if !p.by_hand(c) {
                    self.prompt = None;
                }
                true
            }
        }
    }

    /// What `bits` means on a history of its own (nothing typed, nothing remembered by the engine).
    fn struck_on(&mut self, kind: Kind, history: &mut History, bits: u32) -> Struck {
        let translator = &mut self.engine.translator;
        translator.reader().begin_stroke(false);
        let ops = translator.on_shadow(history, |t| t.stroke(bits));
        let _ = translator.reader().take_question();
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
        if confirms {
            Struck::Confirm
        } else {
            Struck::Other(ops)
        }
    }

    fn empty_history(&self) -> History {
        let mut history = self.engine.translator.shadow();
        history.fence();
        history
    }

    /// A stroke while a prompt is up: `None` when it is the prompt's, else what to type before it (a result line
    /// erased) as it is read as usual.
    fn prompt_stroke(
        &mut self,
        link: &mut BrainLink,
        seq: u16,
        bits: u32,
    ) -> Option<Vec<OutputOp>> {
        let Some(mut p) = self.prompt.take() else {
            return Some(Vec::new());
        };
        let undo = Layout::lyk().parse_stroke("*") == Some(bits);
        let struck = match p.stage() {
            // Undo takes back the text's last stroke while there is text
            Stage::Text if undo && !p.has_text() => Struck::Undo,
            Stage::Text => {
                let mut history = core::mem::take(&mut p.history);
                let struck = self.struck_on(p.kind(), &mut history, bits);
                p.history = history;
                struck
            }
            _ if undo => Struck::Undo,
            _ => {
                let mut history = self.empty_history();
                self.struck_on(p.kind(), &mut history, bits)
            }
        };
        let ops = match p.stroke(bits, struck) {
            Next::Again(ops) => return Some(ops),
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
                self.search = Some((seq, word));
                ops
            }
        };
        Self::queue_ops(link, seq, ops);
        None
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

    /// Every outline of `word` the dictionary and its overlay have, shortest first, written.
    fn outlines_of(&self, word: &str) -> Vec<String> {
        let dict = self.engine.translator.dictionary();
        let overlay = dict.overlay();
        let mut found: Vec<(bool, Vec<u32>)> = Vec::new();
        dict.main.outlines_of(word, |strokes, exact| {
            if overlay.entry(strokes).is_none() {
                found.push((!exact, strokes.to_vec()));
            }
        });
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
        if let Some((seq, word)) = self.search.take() {
            let outlines = self.outlines_of(&word);
            if let Some(p) = &mut self.prompt {
                let ops = p.answer(&word, &outlines);
                Self::queue_ops(link, seq, ops);
            }
            return true;
        }
        let Some(mut slow) = self.slow.take() else {
            // Nothing is being read: the next of what waited behind
            if self.pending.is_none() && !self.held.is_empty() {
                self.release_held(link, now_ms);
                return true;
            }
            // Nothing is owed: the stroke whose keys are coming up
            if let Some(bits) = self.ahead.take() {
                if self.pending.is_none() && self.takes_back(repeat::NO) {
                    self.go_ahead(bits);
                }
                return true;
            }
            return false;
        };
        slow.slices += 1;
        let go = self.stopwatch.map(|now| now());
        let retry = slow.slices < SOLVER_SLICES;
        let rewind = (retry && !self.takes_back(slow.repeat)).then(|| self.engine.snapshot());
        let reader = self.engine.translator.reader();
        let _ = reader.take_question();
        reader.begin_stroke(retry);
        reader.set_slow(true);
        let ops = self.translate(slow.bits, slow.repeat);
        let reader = self.engine.translator.reader();
        reader.set_slow(false);
        let _ = reader.take_question();
        let ran_out = reader.ran_out();
        self.went(&mut slow.track, go);
        if retry && ran_out && self.taken_back(rewind) {
            self.slow = Some(slow);
            return true;
        }
        self.read_again += 1;
        if ran_out {
            self.read_again_late += 1;
            self.phases.cut_short += 1;
        }
        self.timed(slow.began, &slow.track);
        Self::queue_ops(link, slow.seq, ops);
        // What waited behind it goes on with the glue's next calls, a stroke each: the link is served in between
        let _ = now_ms;
        true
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
                self.engine.restore(rewind);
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
        let Some(erase) = self.prompt_stroke(link, seq, bits) else {
            return;
        };
        // `{:tape:peek}` shows keymux's tape while it is held (keymux does that from the keys mirrored to it): it types
        // nothing and takes no place in the history
        if self
            .engine
            .translator
            .dictionary()
            .lookup(&[bits])
            .is_some_and(|entry| entry.trim().eq_ignore_ascii_case("{:tape:peek}"))
        {
            Self::queue_ops(link, seq, erase);
            return;
        }
        // Only a stroke no mode takes is asked about: the outline modes read on a copy
        let before = (self.offload && erase.is_empty() && self.engine.modes().plain())
            .then(|| self.engine.snapshot());
        // Without keymux to answer, a stroke whose reading runs out of time is taken back untyped and read again
        // with more time once its ack is out (`read_slow`): a reading cut short types the keys read back as sounds
        let reader = self.engine.translator.reader();
        let retry = !self.offload && erase.is_empty() && reader.reads_again();
        // The engine as it is now, to put back: only when the translator cannot take the stroke back itself (a
        // mode is on, the stroke is a repeat). Copying the history before every stroke cost more than most strokes
        let rewind = (retry && !self.takes_back(repeat)).then(|| self.engine.snapshot());
        let began = self.stopwatch.map(|now| now());
        let mut track = Track {
            began: began.unwrap_or(0),
            from: self.counters(),
            ..Track::default()
        };
        let reader = self.engine.translator.reader();
        let asked = reader.asked.get();
        let _ = reader.take_question();
        reader.begin_stroke(retry);
        let ops = self.translate(bits, repeat);
        self.went(&mut track, began);
        if retry && self.engine.translator.reader().ran_out() && self.taken_back(rewind) {
            let reader = self.engine.translator.reader();
            let _ = reader.take_question();
            // Why the first go was not enough: its one question, or several sharing it
            if reader.asked.get().wrapping_sub(asked) > 1 {
                self.phases.out_several += 1;
            } else {
                self.phases.out_one_question += 1;
            }
            self.slow = Some(Slow {
                seq,
                bits,
                repeat,
                slices: 0,
                began,
                track,
            });
            return;
        }
        // A stroke the solver read: how long its answer took
        if self.engine.translator.reader().asked.get() != asked {
            self.timed(began, &track);
        }
        let question = self.engine.translator.reader().take_question();
        let mut ops = ops;
        self.open_prompt(&mut ops);
        if !erase.is_empty() {
            ops.splice(0..0, erase);
        }
        if let (Some(before), Some(question)) = (before, question) {
            link.send(Out::SolverOffload {
                stroke_seq: seq,
                lane: question.lane,
                outline: Layout::lyk().render_strokes(&question.run),
                context: question.before.clone(),
            });
            self.offloaded += 1;
            self.pending = Some(Pending {
                seq,
                bits,
                repeat,
                before,
                ops,
                question,
                since_ms: now_ms,
            });
            return;
        }
        Self::queue_ops(link, seq, ops);
    }

    /// keymux's answer to the question of stroke `for_seq` (empty: no reading). Late or unasked: ignored.
    pub fn offload_answer(&mut self, link: &mut BrainLink, for_seq: u16, text: &str, now_ms: u32) {
        let Some(p) = self.pending.take_if(|p| p.seq == for_seq) else {
            return;
        };
        if text.is_empty() || p.question.answer.as_deref() == Some(text) {
            Self::queue_ops(link, p.seq, p.ops);
        } else {
            self.engine.restore(p.before);
            let reader = self.engine.translator.reader();
            reader.begin_stroke(false);
            reader.preset(p.question.run, String::from(text));
            let ops = self.translate(p.bits, p.repeat);
            let reader = self.engine.translator.reader();
            reader.clear_preset();
            let _ = reader.take_question();
            self.keymux_won += 1;
            Self::queue_ops(link, p.seq, ops);
        }
        self.release_held(link, now_ms);
    }

    /// Time passing: a held stroke past [`OFFLOAD_WAIT_MS`] types the brain's own reading.
    pub fn poll(&mut self, link: &mut BrainLink, now_ms: u32) {
        if let Some(p) = self
            .pending
            .take_if(|p| now_ms.wrapping_sub(p.since_ms) >= OFFLOAD_WAIT_MS)
        {
            self.offload_late += 1;
            Self::queue_ops(link, p.seq, p.ops);
            self.release_held(link, now_ms);
        }
    }

    /// What waited behind a stroke goes on, in order, up to and with the next stroke. The strokes after that one
    /// wait for the next call ([`Self::read_slow`], which the glue calls between its link's transfers while
    /// [`Self::reading_slow`]): each stroke's first go is a call of its own, so the brain's loop is never away from
    /// its link for several strokes' goes on end, however many waited.
    fn release_held(&mut self, link: &mut BrainLink, now_ms: u32) {
        while self.pending.is_none()
            && self.slow.is_none()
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
        self.pending = None;
        self.slow = None;
        self.search = None;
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
