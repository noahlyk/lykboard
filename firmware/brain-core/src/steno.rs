//! Strokes in, typing out: keymux's translator over the packed dictionary, lyk's solver after it for the runs the
//! dictionary misses, and the engine commands that belong to the engine itself.
//!
//! The solver is asked as keymux's plugin chain asks lyk's plugin (`lyk-steno-theory/src/rules/solve/plugin.rs`):
//! only for a run that is one word (every stroke after the first carries the join key `+`), with the text before
//! the run as its context and the name lane open when the stroke just before the run was `#` alone. A stroke
//! keymux would write with digits (`#` and a number key) reaches the plugin as digits, which lyk's parser refuses,
//! so it gets no reading here either.

use crate::link::{BrainLink, Out};
use alloc::string::String;
use core::cell::RefCell;
use steno_engine::dict::PackedDict;
use steno_engine::formatter::Options;
use steno_engine::layout::{Layout, NUMBER};
use steno_engine::translate::{OutputOp, Reader, Translator};
use steno_protocol::link::CommandKind;
use steno_solver::{Deadline, Model, Scratch};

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

/// The solver as the translator's [`Reader`].
pub struct Solver<'a> {
    model: Option<Model<'a>>,
    scratch: RefCell<Scratch>,
    /// The hard deadline per question (`None`: none): a clock and how long a question may take in its unit
    pub clock: Option<(fn() -> u64, u64)>,
    /// Questions asked and answered, and how many ran out of time
    pub asked: core::cell::Cell<u32>,
    pub late: core::cell::Cell<u32>,
}

impl<'a> Solver<'a> {
    pub fn new(model: Option<Model<'a>>) -> Self {
        let scratch = model
            .as_ref()
            .map_or_else(Scratch::new_empty, Model::scratch);
        Self {
            model,
            scratch: RefCell::new(scratch),
            clock: None,
            asked: core::cell::Cell::new(0),
            late: core::cell::Cell::new(0),
        }
    }

    pub const fn model(&self) -> Option<&Model<'a>> {
        self.model.as_ref()
    }
}

impl Reader for Solver<'_> {
    fn joins(&self, stroke: u32) -> bool {
        // lyk's plugin: `joins(bits) = bits & JOIN != 0`, answered with or without a model
        stroke & JOIN != 0
    }

    fn read(&self, strokes: &[u32], before: &str, prev_stroke: Option<u32>) -> Option<String> {
        let model = self.model.as_ref()?;
        if strokes
            .iter()
            .any(|&s| s & NUMBER != 0 && s & DIGIT_SLOTS != 0)
        {
            return None;
        }
        let run: alloc::vec::Vec<u32> = strokes
            .iter()
            .map(|&s| steno_solver::from_host(s))
            .collect();
        // `history_stroke(0)` is the stroke before the run, `#` alone opens the name lane
        let lane = prev_stroke == Some(NUMBER);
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
    }
}

/// The engine on the brain.
pub struct Brain<'a> {
    pub translator: Translator<PackedDict<'a>, Solver<'a>>,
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
        Self { translator }
    }

    /// A stroke from the F723 (frame `seq`): translate it and queue what it types.
    pub fn stroke(&mut self, link: &mut BrainLink, seq: u16, bits: u32) {
        let ops = self.translator.stroke(bits);
        self.queue_ops(link, seq, ops);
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

    /// Forget the text so far: focus moved, the F723 restarted.
    pub fn reset(&mut self) {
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
