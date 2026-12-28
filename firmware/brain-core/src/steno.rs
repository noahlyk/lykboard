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

/// The slots that are digits with `#` (Plover's number keys).
const DIGIT_SLOTS: u32 = (1 << 0)
    | (1 << 1)
    | (1 << 3)
    | (1 << 5)
    | (1 << 7)
    | (1 << 8)
    | (1 << 12)
    | (1 << 14)
    | (1 << 16)
    | (1 << 18);

/// How long a held stroke waits for keymux's answer to its solver question.
pub const OFFLOAD_WAIT_MS: u32 = 30;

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
        let scratch = model
            .as_ref()
            .map_or_else(Scratch::new_empty, Model::scratch);
        Self {
            model,
            scratch: RefCell::new(scratch),
            clock: None,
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
        if strokes
            .iter()
            .any(|&s| s & NUMBER != 0 && s & DIGIT_SLOTS != 0)
        {
            return None;
        }
        if let Some((run, text)) = self.preset.borrow().as_ref()
            && run.as_slice() == strokes
        {
            return Some(text.clone());
        }
        let lane = prev_stroke == Some(NUMBER);
        let model = self.model.as_ref().filter(|_| !self.paused.get());
        let answer = model.and_then(|model| {
            let run: alloc::vec::Vec<u32> = strokes
                .iter()
                .map(|&s| steno_solver::from_host(s))
                .collect();
            let mut sc = self.scratch.borrow_mut();
            sc.set_deadline(self.clock.map(|(now, budget)| Deadline {
                now,
                until: now().saturating_add(budget),
            }));
            self.asked.set(self.asked.get() + 1);
            let answer = model.answer_bits(&mut sc, &run, before, lane);
            if sc.expired() {
                self.late.set(self.late.get() + 1);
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

/// The engine on the brain.
pub struct Brain<'a> {
    /// The packed dictionary with the overlay in front (`crate::overlay`)
    pub engine: Engine<Layered<'a>, Solver<'a>>,
    /// keymux agreed to read solver misses too
    offload: bool,
    pending: Option<Pending>,
    /// What came after a held stroke, in order
    held: VecDeque<Held>,
    /// Questions sent to keymux, answers of keymux's typed, questions keymux did not answer in time
    pub offloaded: u32,
    pub keymux_won: u32,
    pub offload_late: u32,
}

impl<'a> Brain<'a> {
    /// lyk's layout (`+` is a key), the notation and session options packed with the dictionary (keymux's defaults
    /// when none are: the first word attaches to what is there).
    pub fn new(dict: PackedDict<'a>, solver: Solver<'a>) -> Self {
        Self::with_overlay(dict, Overlay::none(), solver)
    }

    /// [`Self::new`] with the overlay read from flash at boot.
    pub fn with_overlay(dict: PackedDict<'a>, overlay: Overlay, solver: Solver<'a>) -> Self {
        let (spaces_after, start_attached, start_capitalized) =
            dict.session_options().unwrap_or((false, true, false));
        let notation = dict.notation(Layout::lyk());
        let mut translator = Translator::with_reader(
            Layered::new(dict, overlay),
            solver,
            Options {
                spaces_after,
                start_attached,
                start_capitalized,
                ..Options::default()
            },
        );
        translator.set_layout(Layout::lyk());
        Self {
            engine: Engine::new(translator, notation),
            offload: false,
            pending: None,
            held: VecDeque::new(),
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
        if self.pending.is_some() {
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
        if self.pending.is_some() {
            self.held.push_back(Held::Stroke(seq, bits, repeat));
            return;
        }
        self.run_stroke(link, seq, bits, repeat, now_ms);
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
        let _ = self.engine.translator.reader().take_question();
        let ops = self.translate(bits, repeat);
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
        while self.pending.is_none()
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

    fn queue_ops(link: &mut BrainLink, seq: u16, ops: Vec<OutputOp>) {
        let mut backspaces = 0usize;
        let flush = |link: &mut BrainLink, backspaces: &mut usize, text: &str| {
            if *backspaces > 0 || !text.is_empty() {
                link.send_output(seq, u16::try_from(*backspaces).unwrap_or(u16::MAX), text);
                *backspaces = 0;
            }
        };
        for op in ops {
            match op {
                OutputOp::Backspaces(n) => backspaces += n,
                OutputOp::Text(text) => flush(link, &mut backspaces, &text),
                OutputOp::Combo(combo) => {
                    flush(link, &mut backspaces, "");
                    link.send(Out::Command {
                        stroke_seq: seq,
                        kind: CommandKind::KeyCombo,
                        text: combo,
                    });
                }
                OutputOp::Command(command) => {
                    flush(link, &mut backspaces, "");
                    // A command line from a dictionary never leaves the keyboard
                    if !command.starts_with("shell:") {
                        link.send(Out::Command {
                            stroke_seq: seq,
                            kind: CommandKind::Engine,
                            text: command,
                        });
                    }
                }
            }
        }
        flush(link, &mut backspaces, "");
    }

    /// Forget the text so far: focus moved (keymux's fence: the engine's modes stay). A held stroke and those behind
    /// it are dropped: they belong to the old place.
    pub fn reset(&mut self) {
        self.pending = None;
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
