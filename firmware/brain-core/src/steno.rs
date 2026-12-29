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
//! of it (most solver strokes on the ESP32-S3, where lyk's solver takes tens to hundreds of milliseconds a stroke) is
//! taken back untyped, the engine as it was before it, and read again with [`SOLVER_SLOW_BUDGET_US`] by
//! [`Brain::read_slow`], which the glue calls once the frame acknowledging the stroke is armed (`Session::work`;
//! the F723 is told to wait, `flags::BUSY`). Strokes and keys after it wait behind it, in order. A reading cut short
//! types what was read and the rest of the keys read back as sounds (`STWI` as "stwih" for *city*): keymux, whose
//! plugin answers in a few milliseconds on a PC, never does.

use crate::link::{BrainLink, Out};
use crate::overlay::{Layered, Overlay, Region};
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use steno_engine::dict::PackedDict;
use steno_engine::engine::{Engine, Repeat, Snapshot};
use steno_engine::formatter::Options;
use steno_engine::layout::{Layout, NUMBER};
use steno_engine::translate::{OutputOp, Reader, Translator};
use steno_protocol::link::{CommandKind, keys, repeat};
use steno_solver::{Deadline, Model, Paged, Scratch};

/// lyk's join key in keymux's stroke bits.
pub const JOIN: u32 = 1 << 23;

/// How long a held stroke waits for keymux's answer to its solver question.
pub const OFFLOAD_WAIT_MS: u32 = 30;

/// How long a stroke's first solver reading may take, in microseconds on the brain's clock: keymux's
/// `plugin_deadline_ms`. A stroke read in time is answered as fast as ever, and the F723 never waits for it.
pub const SOLVER_BUDGET_US: u64 = 30_000;

/// How long the second reading of a stroke whose first ran out of time may take, in microseconds
/// ([`Brain::read_slow`]): its ack goes out first and the F723 is told to wait (`flags::BUSY`). lyk's solver at beam 512
/// takes tens to hundreds of milliseconds a stroke on the ESP32-S3 (a desktop core's 0.5 ms mean, 8 ms p99, times
/// 50-70), and a reading cut short types the stroke's keys read back as sounds (`STWI` as "stwih" for *city*), which
/// keymux never does. Below the F723's patience with a busy brain (`steno_hands::link::PATIENT_RESEND_MS` times
/// `PATIENT_TRIES`, 2 s).
pub const SOLVER_SLOW_BUDGET_US: u64 = 1_500_000;

/// Runs whose readings the solver remembers (`Scratch::remember_readings`): a megabyte or two of PSRAM at most. A word
/// struck again, or the same stroke asked about after other text, is answered from them in microseconds instead of
/// tens to hundreds of milliseconds, with the same answer.
pub const MEMO_RUNS: usize = 8192;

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
    /// How long a question of a stroke's second reading may take, in the clock's unit ([`Brain::read_slow`];
    /// `None`: a stroke whose reading ran out of time is typed with what was read, never read again)
    pub slow_budget: Option<u64>,
    /// The questions now are a second reading's
    slow: core::cell::Cell<bool>,
    /// A question since [`Self::begin_stroke`] ran out of time
    ran_out: core::cell::Cell<bool>,
    /// This stroke is taken back and read again if a question runs out of time ([`Self::begin_stroke`])
    retrying: core::cell::Cell<bool>,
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
        let mut scratch = model
            .as_ref()
            .map_or_else(Scratch::new_empty, Model::scratch);
        // A run asked again (a word struck again, a stroke after other text) is answered at once
        scratch.remember_readings(MEMO_RUNS);
        Self {
            model,
            scratch: RefCell::new(scratch),
            clock: None,
            slow_budget: None,
            slow: core::cell::Cell::new(false),
            ran_out: core::cell::Cell::new(false),
            retrying: core::cell::Cell::new(false),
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
    }

    /// Remember no readings (every question read in full, as before `MEMO_RUNS`): for measuring.
    pub fn forget_readings(&mut self) {
        self.scratch.get_mut().remember_readings(0);
    }

    /// Solver questions answered from remembered readings, and questions read (`Scratch::memo_counts`).
    pub fn memo_counts(&self) -> (u64, u64) {
        self.scratch.borrow().memo_counts()
    }

    /// Whether a question since [`Self::begin_stroke`] ran out of time.
    pub const fn ran_out(&self) -> bool {
        self.ran_out.get()
    }

    /// The next questions are a second reading's ([`Self::slow_budget`]), or not.
    pub fn set_slow(&self, on: bool) {
        self.slow.set(on);
    }
}

impl Reader for Solver<'_> {
    fn joins(&self, stroke: u32) -> bool {
        // lyk's plugin: `joins(bits) = bits & JOIN != 0`, answered with or without a model
        stroke & JOIN != 0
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
            sc.set_deadline(self.clock.map(|(now, budget)| {
                let budget = if self.slow.get() {
                    self.slow_budget.unwrap_or(budget)
                } else {
                    budget
                };
                Deadline {
                    now,
                    until: now().saturating_add(budget),
                }
            }));
            self.asked.set(self.asked.get() + 1);
            let answer = model.answer_in(&mut sc, &outline, before, lane);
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
    Stroke(u16, u32, u8),
    Keys(String),
}

/// A stroke read again with more time ([`Brain::read_slow`]).
#[derive(Clone, Copy, Debug)]
struct Slow {
    seq: u16,
    bits: u32,
    repeat: u8,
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
    /// Questions sent to keymux, answers of keymux's typed, questions keymux did not answer in time
    pub offloaded: u32,
    pub keymux_won: u32,
    pub offload_late: u32,
    /// Strokes read again with more time, and how many of those ran out of it too (typed with what was read)
    pub read_again: u32,
    pub read_again_late: u32,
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
            read_again: 0,
            read_again_late: 0,
            offloaded: 0,
            keymux_won: 0,
            offload_late: 0,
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
        let dict = self.engine.translator.dictionary();
        let main = (!dict.main.is_empty()).then_some(&dict.main);
        dict.overlay_mut().request(region, main, report, now_ms)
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
    pub fn keys(&mut self, text: &str) {
        if self.waits() {
            self.held.push_back(Held::Keys(String::from(text)));
            return;
        }
        for c in text.chars() {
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
        if self.waits() {
            self.held.push_back(Held::Stroke(seq, bits, repeat));
            return;
        }
        self.run_stroke(link, seq, bits, repeat, now_ms);
    }

    /// A stroke waits (for keymux, or to be read again): what comes after it waits behind it.
    const fn waits(&self) -> bool {
        self.pending.is_some() || self.slow.is_some()
    }

    /// Whether a stroke waits to be read again ([`Self::read_slow`]).
    pub const fn reading_slow(&self) -> bool {
        self.slow.is_some()
    }

    /// Read the stroke whose first reading ran out of time again, the solver given [`Solver::slow_budget`], and queue
    /// what it types, then what waited behind it. The glue calls it once the stroke's ack is on its way
    /// (`Session::work`), so the F723 is not left waiting for it. False with nothing to read.
    pub fn read_slow(&mut self, link: &mut BrainLink, now_ms: u32) -> bool {
        let Some(slow) = self.slow.take() else {
            return false;
        };
        let reader = self.engine.translator.reader();
        let _ = reader.take_question();
        reader.begin_stroke(false);
        reader.set_slow(true);
        let ops = self.translate(slow.bits, slow.repeat);
        let reader = self.engine.translator.reader();
        reader.set_slow(false);
        let _ = reader.take_question();
        self.read_again += 1;
        if reader.ran_out() {
            self.read_again_late += 1;
        }
        Self::queue_ops(link, slow.seq, ops);
        self.release_held(link, now_ms);
        true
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
        // Only a stroke no mode takes is asked about: the outline modes read on a copy
        let before = (self.offload && self.engine.modes().plain()).then(|| self.engine.snapshot());
        // Without keymux to answer, a stroke whose reading runs out of time is taken back untyped and read again
        // with more time once its ack is out (`read_slow`): a reading cut short types the keys read back as sounds
        let reader = self.engine.translator.reader();
        let rewind = (!self.offload && reader.reads_again()).then(|| self.engine.snapshot());
        let reader = self.engine.translator.reader();
        let _ = reader.take_question();
        reader.begin_stroke(rewind.is_some());
        let ops = self.translate(bits, repeat);
        if let Some(rewind) = rewind
            && self.engine.translator.reader().ran_out()
        {
            self.engine.restore(rewind);
            let _ = self.engine.translator.reader().take_question();
            self.slow = Some(Slow { seq, bits, repeat });
            return;
        }
        let question = self.engine.translator.reader().take_question();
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

    fn release_held(&mut self, link: &mut BrainLink, now_ms: u32) {
        while !self.waits()
            && let Some(held) = self.held.pop_front()
        {
            match held {
                Held::Stroke(seq, bits, repeat) => {
                    self.run_stroke(link, seq, bits, repeat, now_ms);
                }
                Held::Keys(text) => self.keys(&text),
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
