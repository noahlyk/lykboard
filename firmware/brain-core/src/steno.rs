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
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use steno_engine::dict::PackedDict;
use steno_engine::formatter::Options;
use steno_engine::layout::{Layout, NUMBER};
use steno_engine::translate::{History, OutputOp, Reader, Translator};
use steno_protocol::link::CommandKind;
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
    /// The translator's history before the stroke
    before: History,
    /// What the stroke types with the brain's own reading
    ops: Vec<OutputOp>,
    question: Question,
    since_ms: u32,
}

/// The engine on the brain.
pub struct Brain<'a> {
    pub translator: Translator<PackedDict<'a>, Solver<'a>>,
    /// keymux agreed to read solver misses too
    offload: bool,
    pending: Option<Pending>,
    /// Strokes after a held one, in order
    held: VecDeque<(u16, u32)>,
    /// Questions sent to keymux, answers of keymux's typed, questions keymux did not answer in time
    pub offloaded: u32,
    pub keymux_won: u32,
    pub offload_late: u32,
}

impl<'a> Brain<'a> {
    /// keymux's defaults: the first word attaches to what is there; lyk's layout (`+` is a key).
    pub fn new(dict: PackedDict<'a>, solver: Solver<'a>) -> Self {
        let mut translator = Translator::with_reader(
            dict,
            solver,
            Options {
                start_attached: true,
                ..Options::default()
            },
        );
        translator.set_layout(Layout::lyk());
        Self {
            translator,
            offload: false,
            pending: None,
            held: VecDeque::new(),
            offloaded: 0,
            keymux_won: 0,
            offload_late: 0,
        }
    }

    /// What keymux agreed to (`tagteam::caps`; the F723 sends it, 0 when keymux is not there).
    pub fn set_host(&mut self, link: &mut BrainLink, caps: u32, now_ms: u32) {
        self.offload = caps & steno_protocol::tagteam::caps::SOLVER_OFFLOAD != 0;
        if !self.offload
            && let Some(p) = self.pending.take()
        {
            self.queue_ops(link, p.seq, p.ops);
            self.release_held(link, now_ms);
        }
    }

    /// The lexicon is being rewritten: the solver is not asked until it is not.
    pub fn set_solver_paused(&self, on: bool) {
        self.translator.reader().set_paused(on);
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

    /// A stroke from the F723 (frame `seq`): translate it and queue what it types (held behind a stroke that waits
    /// for keymux).
    pub fn stroke(&mut self, link: &mut BrainLink, seq: u16, bits: u32, now_ms: u32) {
        if self.pending.is_some() {
            self.held.push_back((seq, bits));
            return;
        }
        self.run_stroke(link, seq, bits, now_ms);
    }

    /// A stroke sent again by holding its keys. Text repeats; a command is not run again (keymux sends it once).
    pub fn repeat_stroke(&mut self, link: &mut BrainLink, seq: u16, bits: u32, now_ms: u32) {
        if self.pending.is_none() {
            let before = self.translator.history().clone();
            let ops = self.translator.stroke(bits);
            self.translator.restore_history(before);
            let _ = self.translator.reader().take_question();
            if ops.iter().any(|op| matches!(op, OutputOp::Command(_))) {
                return;
            }
        }
        self.stroke(link, seq, bits, now_ms);
    }

    fn run_stroke(&mut self, link: &mut BrainLink, seq: u16, bits: u32, now_ms: u32) {
        let before = self.offload.then(|| self.translator.history().clone());
        let _ = self.translator.reader().take_question();
        let ops = self.translator.stroke(bits);
        let question = self.translator.reader().take_question();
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
                before,
                ops,
                question,
                since_ms: now_ms,
            });
            return;
        }
        self.queue_ops(link, seq, ops);
    }

    /// keymux's answer to the question of stroke `for_seq` (empty: no reading). Late or unasked: ignored.
    pub fn offload_answer(&mut self, link: &mut BrainLink, for_seq: u16, text: &str, now_ms: u32) {
        let Some(p) = self.pending.take_if(|p| p.seq == for_seq) else {
            return;
        };
        if text.is_empty() || p.question.answer.as_deref() == Some(text) {
            self.queue_ops(link, p.seq, p.ops);
        } else {
            self.translator.restore_history(p.before);
            let reader = self.translator.reader();
            reader.preset(p.question.run, String::from(text));
            let ops = self.translator.stroke(p.bits);
            let reader = self.translator.reader();
            reader.clear_preset();
            let _ = reader.take_question();
            self.keymux_won += 1;
            self.queue_ops(link, p.seq, ops);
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
            self.queue_ops(link, p.seq, p.ops);
            self.release_held(link, now_ms);
        }
    }

    fn release_held(&mut self, link: &mut BrainLink, now_ms: u32) {
        while self.pending.is_none()
            && let Some((seq, bits)) = self.held.pop_front()
        {
            self.run_stroke(link, seq, bits, now_ms);
        }
    }

    fn queue_ops(&mut self, link: &mut BrainLink, seq: u16, ops: alloc::vec::Vec<OutputOp>) {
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
                    if !self.run_command(&command) {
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

    /// The engine commands the brain runs itself (keymux's `StenoEngine::run_command`, the parts with no host):
    /// `set_config`, `surround` (once and each), `normal`. False for the rest, which go to the F723 (and keymux).
    fn run_command(&mut self, command: &str) -> bool {
        let (name, args) = command.split_once(':').unwrap_or((command, ""));
        match name.trim().to_lowercase().as_str() {
            "set_config" => {
                let mut options = self.translator.options();
                for (key, value) in config_pairs(args) {
                    let truth = value.eq_ignore_ascii_case("true");
                    match key.as_str() {
                        "start_attached" => options.start_attached = truth,
                        "start_capitalized" => options.start_capitalized = truth,
                        "space_placement" => {
                            options.spaces_after = value.eq_ignore_ascii_case("After Output");
                        }
                        _ => {}
                    }
                }
                self.translator.set_options(options);
                true
            }
            "surround" => {
                if let Some(once) = steno_engine::meta::surround_once(args) {
                    self.translator.arm_surround(&once);
                    true
                } else {
                    // The each-stroke wrap mode lives in keymux's engine loop: not on the board yet
                    false
                }
            }
            "deleted" | "resume" => true,
            _ => false,
        }
    }

    /// Forget the text so far: focus moved, the F723 restarted. A held stroke and those behind it are dropped (the
    /// F723 restarted: nothing waits for them; focus moved: they belong to the old place).
    pub fn reset(&mut self) {
        self.pending = None;
        self.held.clear();
        self.translator.start_fresh();
    }

    pub fn set_options(
        &mut self,
        spaces_after: bool,
        start_attached: bool,
        start_capitalized: bool,
    ) {
        let mut options = self.translator.options();
        options.spaces_after = spaces_after;
        options.start_attached = start_attached;
        options.start_capitalized = start_capitalized;
        self.translator.set_options(options);
    }
}

/// keymux's `config_pairs`: `'start_attached':True,'space_placement':'After Output'`.
fn config_pairs(args: &str) -> alloc::vec::Vec<(String, String)> {
    let mut pairs = alloc::vec::Vec::new();
    let mut part = String::new();
    let mut quote: Option<char> = None;
    let mut push = |part: &mut String| {
        if let Some((key, value)) = part.split_once(':') {
            let clean = |text: &str| String::from(text.trim().trim_matches(['\'', '"']));
            pairs.push((clean(key), clean(value)));
        }
        part.clear();
    };
    for c in args.chars() {
        match (c, quote) {
            ('\'' | '"', None) => {
                quote = Some(c);
                part.push(c);
            }
            (c2, Some(q)) if c2 == q => {
                quote = None;
                part.push(c2);
            }
            (',', None) => push(&mut part),
            _ => part.push(c),
        }
    }
    push(&mut part);
    pairs
}
