//! Turns strokes into translations and translations into typing: keymux's port of Plover's `translation.py` and
//! its macros, ported from `keymux/src/steno/translate.rs` and `journal.rs`.
//!
//! Each stroke is translated greedily. The latest strokes are tried together with earlier ones to find the longest
//! outline in the dictionary, and a longer match replaces the translations it covers (`cat` typed, then `HROG`,
//! becomes `catalog`). Undoing a translation puts back what it replaced. Formatting is [`crate::formatter`]'s job.
//!
//! Left out of the port (they need the host or keymux's worker threads): plugin late answers and the preview,
//! held-run grouping of repeats, the stroke log a plugin reads back (the [`Reader`] is told the one stroke before a
//! run instead), several machines sharing one history, and keymux's check that a key combination parses.

use crate::action::{self, Action, Case, Surround};
use crate::formatter::{Formatter, Op, Options};
use crate::layout::{Layout, STAR, SUFFIX_KEYS, UNDO_STROKE};
use crate::orthography::Orthography;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// How many translations stay undoable at least. Plover's default.
pub const UNDO_LENGTH: usize = 100;

/// The longest stretch of text before an outline a [`Reader`] is told (keymux's `CONTEXT_BYTES`).
pub const CONTEXT_BYTES: usize = 256;

/// What undo does when there is nothing left of the steno output to take back.
const BACK_STRING: &str = "{#Control_L(BackSpace)}{^}";

/// Where a translation's text came from.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Origin {
    #[default]
    Stroke,
    /// Text typed by hand (another keyboard)
    Typed(String),
    /// Text erased by hand
    Erased(String),
}

impl Origin {
    pub const fn is_stroke(&self) -> bool {
        matches!(self, Self::Stroke)
    }
}

/// A sequence of strokes and what they translate to.
#[derive(Debug, Clone, Default)]
pub struct Translation {
    pub strokes: Vec<u32>,
    /// The dictionary's translation, or `None` for strokes that matched nothing
    pub english: Option<String>,
    /// The translations this one replaced, put back if it is undone
    pub replaced: Vec<Self>,
    /// What the formatter made of it
    pub formatting: Vec<Action>,
    pub is_retrospective_command: bool,
    /// Its engine command already ran: a command runs once, when the stroke that wrote it is struck
    pub command_ran: bool,
    pub origin: Origin,
    /// Where the text before it ends on screen (a byte offset into the history's `screen`) when it was made
    pub begins: Option<usize>,
}

impl Translation {
    pub const fn new(strokes: Vec<u32>, english: Option<String>) -> Self {
        Self {
            strokes,
            english,
            replaced: Vec::new(),
            formatting: Vec::new(),
            is_retrospective_command: false,
            command_ran: false,
            origin: Origin::Stroke,
            begins: None,
        }
    }

    /// Whether undoing it takes anything back: it typed something, deleted something, or replaced others.
    pub fn has_undo(&self) -> bool {
        if self.formatting.is_empty() || !self.replaced.is_empty() {
            return true;
        }
        self.formatting.iter().any(|a| {
            let a = a.effective();
            a.text.as_deref().is_some_and(|t| !t.is_empty())
                || !a.prev_replace.is_empty()
                || a.surround_next.is_some()
        })
    }
}

/// The action for text typed or erased by hand (keymux's `journal::recorded_action`).
pub fn recorded_action(origin: &Origin, last: &Action) -> Action {
    let mut action = last.new_state();
    match origin {
        Origin::Typed(text) => {
            action.prev_attach = true;
            action.text = Some(text.clone());
            let ends_in_space = text.ends_with(char::is_whitespace);
            action.word = Some(action::rightmost_word(text)).filter(|word| !word.is_empty());
            action.word_is_finished = ends_in_space;
            action.orthography = false;
            action.next_attach = ends_in_space;
            if ends_in_space && text.trim_end().ends_with(['.', '!', '?']) {
                action.next_case = Some(Case::CapFirstWord);
            }
        }
        Origin::Erased(text) => {
            let state = last.copy_state();
            action = Action {
                prev_attach: true,
                prev_replace: text.clone(),
                text: Some(String::new()),
                word: None,
                ..state
            };
        }
        Origin::Stroke => {}
    }
    action
}

/// One thing a stroke asks of the keyboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputOp {
    /// Delete this many characters (Unicode scalar values) before the cursor
    Backspaces(usize),
    /// Type this text
    Text(String),
    /// Press a key combination, in Plover's key combination language (`Control_L(BackSpace)`)
    Combo(String),
    /// A command for the steno engine (`toggle`, `set_config:...`, `run:NAME`)
    Command(String),
}

/// The dictionaries, as the translator reads them.
pub trait Dictionary {
    /// The translation of an exact outline, `None` if there is none or it was deleted.
    /// (A [`steno_pages::Txt`]: borrowed from a dictionary mapped whole, copied out of a page window.)
    fn lookup(&self, strokes: &[u32]) -> Option<steno_pages::Txt<'_>>;
    /// The length in strokes of the longest outline (deletions included).
    fn longest_key(&self) -> usize;
    /// How suffixes are spelled.
    fn orthography(&self) -> &dyn Orthography;
}

/// What reads a stroke the dictionaries miss: the lyk solver (keymux's plugin chain after the dictionaries).
pub trait Reader {
    /// Whether a stroke with these bits glues onto the word before it (lyk: the `+` key).
    fn joins(&self, stroke: u32) -> bool;
    /// A reading of `strokes`, a run that is one word, typed after `before` (at most [`CONTEXT_BYTES`] of the text
    /// before, empty when unknown); `prev_stroke` is the stroke struck just before the run.
    fn read(&self, strokes: &[u32], before: &str, prev_stroke: Option<u32>) -> Option<String>;
}

/// No reader: the dictionaries alone.
pub struct NoReader;

impl Reader for NoReader {
    fn joins(&self, _: u32) -> bool {
        false
    }
    fn read(&self, _: &[u32], _: &str, _: Option<u32>) -> Option<String> {
        None
    }
}

/// The macro a mapping stands for (keymux's `macro_names!` list).
pub(crate) mod macro_name {
    pub const UNDO: &str = "undo";
    pub const UNDO_WORD: &str = "undo_word";
    pub const UNDO_OR: &str = "undo_or";
    pub const REDO: &str = "redo";
    pub const AGAIN: &str = "again";
    pub const SWAP: &str = "swap";
    pub const REPEAT_LAST_STROKE: &str = "repeat_last_stroke";
    pub const RETRO_TOGGLE_ASTERISK: &str = "retro_toggle_asterisk";
    pub const REPEAT_LAST_TRANSLATION: &str = "repeat_last_translation";
    pub const REPEAT_LAST_WORD: &str = "repeat_last_word";
    pub const REPEAT_LAST_FRAGMENT: &str = "repeat_last_fragment";
    pub const REPEAT_LAST_CHARACTER: &str = "repeat_last_character";
    pub const RETRO_DELETE_SPACE: &str = "retro_delete_space";
    pub const RETROSPECTIVE_DELETE_SPACE: &str = "retrospective_delete_space";
    pub const RETRO_INSERT_SPACE: &str = "retro_insert_space";
    pub const RETROSPECTIVE_INSERT_SPACE: &str = "retrospective_insert_space";
    pub const RETROSPECTIVE_TOGGLE_ASTERISK: &str = "retrospective_toggle_asterisk";
}

/// Plover's `Macro`: a translation that is an action on the translator, not text.
pub(crate) struct Macro {
    pub name: String,
    pub stroke: u32,
    pub cmdline: String,
}

/// The key combination `{:undo_or:...}` falls back to; `ctrl+backspace` is shorthand for `Control_L(BackSpace)`.
pub fn undo_or_combo(argument: &str) -> String {
    let argument = argument.trim();
    if !argument.contains('+') || argument.contains(['(', ' ']) || argument == "+" {
        return argument.to_string();
    }
    let names: Vec<String> = argument
        .split('+')
        .map(|name| match name.trim().to_lowercase().as_str() {
            "ctrl" | "control" => "Control_L".to_string(),
            "shift" => "Shift_L".to_string(),
            "alt" => "Alt_L".to_string(),
            "super" | "win" | "meta" => "Super_L".to_string(),
            other => other.to_string(),
        })
        .collect();
    let Some((last, held)) = names.split_last() else {
        return String::new();
    };
    let mut combo = String::new();
    for name in held {
        combo.push_str(name);
        combo.push('(');
    }
    combo.push_str(last);
    combo.push_str(&")".repeat(held.len()));
    combo
}

/// The macro a mapping stands for. Nothing mapped is the undo stroke's macro when the stroke is the undo stroke.
pub(crate) fn mapping_to_macro(mapping: Option<&str>, stroke: u32) -> Option<Macro> {
    let Some(mapping) = mapping else {
        return (stroke == UNDO_STROKE).then(|| Macro {
            name: "undo".into(),
            stroke,
            cmdline: String::new(),
        });
    };
    let legacy = match mapping {
        "{*}" => Some("retro_toggle_asterisk"),
        "{*!}" => Some("retro_delete_space"),
        "{*?}" => Some("retro_insert_space"),
        "{*+}" => Some("repeat_last_stroke"),
        _ => None,
    };
    if let Some(name) = legacy {
        return Some(Macro {
            name: name.into(),
            stroke,
            cmdline: String::new(),
        });
    }
    if let Some(inner) = mapping
        .strip_prefix("{:")
        .and_then(|rest| rest.strip_suffix('}'))
    {
        let (name, cmdline) = inner.split_once(':').unwrap_or((inner, ""));
        let (name, cmdline) = match name.strip_prefix("undo_or_") {
            Some(combo) if cmdline.is_empty() => ("undo_or", combo),
            _ => (name, cmdline),
        };
        if crate::meta::find_meta(name).is_some_and(|known| known.whole_entry) {
            return Some(Macro {
                name: name.to_string(),
                stroke,
                cmdline: cmdline.to_string(),
            });
        }
    }
    let rest = mapping.strip_prefix('=')?;
    let name_len = rest
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    if name_len == 0 || !(name_len == rest.len() || rest[name_len..].starts_with(':')) {
        return None;
    }
    Some(Macro {
        name: rest[..name_len].to_string(),
        stroke,
        cmdline: rest[name_len..]
            .strip_prefix(':')
            .unwrap_or_default()
            .to_string(),
    })
}

/// Whether an entry makes a transparent stroke: `{:transparent}`, an overlay control, the lookup command alone, an
/// unload, an outline control, or nothing but run / shell commands.
pub fn is_transparent_mapping(text: &str) -> bool {
    use crate::controls::{engine_control, is_only_commands, outline_control, overlay_control};
    text.contains("{:transparent}")
        || text.trim().eq_ignore_ascii_case("{plover:lookup}")
        || text.trim().eq_ignore_ascii_case("{:lookup}")
        || overlay_control::is_in(text)
        || engine_control::is_transparent(text)
        || outline_control::is_in(text)
        || is_only_commands(text)
}

/// The keys that move the cursor or delete text around it: a key combination with one is a barrier.
const CURSOR_KEYS: [&str; 14] = [
    "left",
    "right",
    "up",
    "down",
    "home",
    "end",
    "page_up",
    "page_down",
    "prior",
    "next",
    "backspace",
    "delete",
    "kp_home",
    "kp_end",
];

/// Whether a translation ends the outline context.
fn is_barrier(translation: &Translation) -> bool {
    let english = translation.english.as_deref().unwrap_or_default();
    if english.contains("{:nobarrier}") {
        return false;
    }
    if english.contains("{:barrier}") || english.contains("{:back") {
        return true;
    }
    translation.formatting.iter().any(|action| {
        action.effective().combo.as_deref().is_some_and(|combo| {
            combo
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .any(|name| CURSOR_KEYS.iter().any(|key| name.eq_ignore_ascii_case(key)))
        })
    })
}

/// Whether a translation only types whitespace.
fn is_separator(translation: &Translation) -> bool {
    let mut typed = false;
    for action in &translation.formatting {
        if let Some(text) = action.effective().text.as_deref().filter(|t| !t.is_empty()) {
            if !text.trim().is_empty() {
                return false;
            }
            typed = true;
        }
    }
    typed
}

/// The translations still undoable, and the one before them for context.
#[derive(Debug, Clone, Default)]
pub struct State {
    pub translations: Vec<Translation>,
    pub tail: Option<Translation>,
}

impl State {
    /// Reduce the history to about `n` strokes.
    pub fn restrict_size(&mut self, n: usize) {
        let mut strokes = 0;
        let mut count = 0;
        for translation in self.translations.iter().rev() {
            strokes += translation.strokes.len().max(1);
            count += 1;
            if strokes >= n {
                break;
            }
        }
        let index = self.translations.len() - count;
        if index > 0 {
            self.tail = Some(self.translations[index - 1].clone());
        }
        self.translations.drain(..index);
    }
}

/// Everything the translator remembers between strokes.
#[derive(Debug, Clone, Default)]
pub struct History {
    pub state: State,
    pub to_undo: Vec<Translation>,
    pub to_do: usize,
    pub formatter: Formatter,
    /// What is on screen, as far as it is known
    pub screen: String,
    /// Groups of translations that undo took back, last group on top
    pub redo: Vec<Vec<Translation>>,
}

impl History {
    /// Forget everything but the formatter's options.
    pub fn fence(&mut self) {
        let formatter = self.formatter.clone();
        *self = Self {
            formatter,
            ..Self::default()
        };
    }
}

/// Converts a stream of strokes into typing.
pub struct Translator<D, R = NoReader> {
    dict: D,
    reader: R,
    hist: History,
    unmatched: bool,
    transparent: bool,
    ran_macro: bool,
    classes_enabled: bool,
    undo_stops_at_barrier: bool,
    stroke_start: usize,
}

impl<D: Dictionary> Translator<D, NoReader> {
    /// A translator over `dict` alone, keymux's defaults: the first word attaches to what is there.
    pub fn new(dict: D) -> Self {
        Self::with_reader(
            dict,
            NoReader,
            Options {
                start_attached: true,
                ..Options::default()
            },
        )
    }
}

impl<D: Dictionary, R: Reader> Translator<D, R> {
    pub fn with_reader(dict: D, reader: R, options: Options) -> Self {
        Self {
            dict,
            reader,
            hist: History {
                formatter: Formatter::new(options),
                ..History::default()
            },
            unmatched: false,
            transparent: false,
            ran_macro: false,
            classes_enabled: true,
            undo_stops_at_barrier: true,
            stroke_start: 0,
        }
    }

    /// The layout a stroke with no translation is typed in.
    pub fn set_layout(&mut self, layout: Layout) {
        self.hist.formatter.layout = layout;
    }

    pub const fn set_stroke_classes(&mut self, enabled: bool) {
        self.classes_enabled = enabled;
    }

    pub const fn set_undo_stops_at_barrier(&mut self, stops: bool) {
        self.undo_stops_at_barrier = stops;
    }

    pub fn set_options(&mut self, options: Options) {
        self.hist.formatter.options = options;
    }

    pub fn options(&self) -> Options {
        self.hist.formatter.options.clone()
    }

    pub const fn dictionary(&self) -> &D {
        &self.dict
    }

    pub const fn reader(&self) -> &R {
        &self.reader
    }

    /// Swap the dictionaries. What is typed stays undoable.
    pub fn set_dictionary(&mut self, dict: D) {
        self.dict = dict;
    }

    pub const fn was_unmatched(&self) -> bool {
        self.unmatched
    }

    pub const fn was_transparent(&self) -> bool {
        self.transparent
    }

    pub const fn ran_macro(&self) -> bool {
        self.ran_macro
    }

    /// The text on screen, as far as the translator knows it.
    pub fn text(&self) -> &str {
        &self.hist.screen
    }

    pub const fn history(&self) -> &History {
        &self.hist
    }

    /// Put back a history taken with [`Self::history`] before a stroke: that stroke and what it typed are as if
    /// never struck (the brain does this to type keymux's reading of a solver miss instead of its own).
    pub fn restore_history(&mut self, hist: History) {
        self.hist = hist;
    }

    /// Forget what was typed: the next word starts a sentence.
    pub fn start_fresh(&mut self) {
        self.hist.fence();
    }

    /// Arm `surround` for the next text, unless something is armed already.
    pub fn arm_surround(&mut self, surround: &Surround) {
        if self.hist.state.translations.is_empty() {
            self.hist.formatter.start_surround = Some(Box::new(surround.clone()));
        } else if let Some(action) = self
            .hist
            .state
            .translations
            .last_mut()
            .and_then(|t| t.formatting.last_mut())
            .filter(|action| action.surround_next.is_none() && action.look_ahead.is_none())
        {
            action.surround_next = Some(Box::new(surround.clone()));
        }
    }

    /// Let go of a `{:surround:next:...}` armed for the next text.
    pub fn disarm_surround(&mut self) {
        self.hist.formatter.start_surround = None;
        if let Some(action) = self
            .hist
            .state
            .translations
            .last_mut()
            .and_then(|t| t.formatting.last_mut())
        {
            action.surround_next = None;
        }
    }

    const fn begin_stroke(&mut self) {
        self.unmatched = false;
        self.transparent = false;
        self.ran_macro = false;
    }

    /// Translate a finished stroke and say what to do with the keyboard, in order.
    pub fn stroke(&mut self, stroke: u32) -> Vec<OutputOp> {
        let ops = self.stroke_ops(stroke);
        self.finish(ops)
    }

    /// The operations a stroke makes, before they are merged; the screen is kept in step.
    pub fn stroke_ops(&mut self, stroke: u32) -> Vec<Op> {
        self.begin_stroke();
        self.stroke_start = self.hist.screen.len();
        let mut ops = Vec::new();
        self.translate_stroke(stroke, &mut ops);
        ops.extend(self.flush(None));
        for op in &ops {
            match op {
                Op::Backspaces(count) => {
                    let keep = self.hist.screen.chars().count().saturating_sub(*count);
                    self.hist.screen = self.hist.screen.chars().take(keep).collect();
                }
                Op::Text(text) => self.hist.screen.push_str(text),
                Op::Combo(_) | Op::Command(_) => {}
            }
        }
        ops
    }

    /// Type `text` as a translation of its own, with no strokes: spaced and capitalised like a word.
    pub fn type_text(&mut self, text: &str) -> Vec<OutputOp> {
        self.begin_stroke();
        self.stroke_start = self.hist.screen.len();
        self.hist.redo.clear();
        self.translate_translation(Translation::new(Vec::new(), Some(text.to_string())));
        let ops = self.flush(None);
        for op in &ops {
            match op {
                Op::Backspaces(count) => {
                    let keep = self.hist.screen.chars().count().saturating_sub(*count);
                    self.hist.screen = self.hist.screen.chars().take(keep).collect();
                }
                Op::Text(text) => self.hist.screen.push_str(text),
                Op::Combo(_) | Op::Command(_) => {}
            }
        }
        self.finish(ops)
    }

    /// Text after text is one piece of text, backspaces after backspaces one count.
    fn finish(&self, ops: Vec<Op>) -> Vec<OutputOp> {
        let mut merged: Vec<OutputOp> = Vec::with_capacity(ops.len());
        for op in ops {
            let op = match op {
                Op::Backspaces(n) => OutputOp::Backspaces(n),
                Op::Text(t) => OutputOp::Text(t),
                Op::Combo(c) => OutputOp::Combo(c),
                Op::Command(c) => OutputOp::Command(c),
            };
            match (merged.last_mut(), op) {
                (Some(OutputOp::Text(before)), OutputOp::Text(after)) => before.push_str(&after),
                (Some(OutputOp::Backspaces(before)), OutputOp::Backspaces(after)) => {
                    *before += after;
                }
                (_, op) => merged.push(op),
            }
        }
        merged
    }

    fn translate_stroke(&mut self, stroke: u32, ops: &mut Vec<Op>) {
        let max_len = self.dict.longest_key();
        let mapping = self.lookup_with_prefix(
            max_len,
            &self.hist.state.translations,
            &[stroke],
            &[],
            Some(self.stroke_start),
            self.hist.state.translations.len(),
        );
        if self.classes_enabled && !self.reader.joins(stroke) {
            if let Some(text) = mapping.as_deref().filter(|m| is_transparent_mapping(m)) {
                self.transparent = true;
                ops.extend(self.transparent_ops(stroke, text));
                return;
            }
        }
        if let Some(found) = mapping_to_macro(mapping.as_deref(), stroke) {
            let keeps_redo = matches!(
                found.name.as_str(),
                "undo" | "undo_word" | "undo_or" | "redo"
            );
            self.ran_macro = true;
            self.translate_macro(&found, ops);
            if !keeps_redo && self.hist.to_do > 0 {
                self.hist.redo.clear();
            }
            return;
        }
        self.hist.redo.clear();
        let joined = self.reader.joins(stroke);
        let count = self.history_window(max_len, joined);
        let split = self.hist.state.translations.len() - count;
        let window = &self.hist.state.translations[split..];
        let outlines = Self::outlines(window, stroke, joined);
        let translation = self
            .longest_match(split, &outlines, 2, &[])
            .or_else(|| mapping.map(|m| Translation::new(vec![stroke], Some(m))))
            .or_else(|| {
                let suffixes = self.involved_suffixes(
                    stroke,
                    &SUFFIX_KEYS,
                    Some(self.stroke_start),
                    split + count,
                );
                (!suffixes.is_empty())
                    .then(|| self.longest_match(split, &outlines, 1, &suffixes))
                    .flatten()
            })
            .unwrap_or_else(|| Translation::new(vec![stroke], None));
        if translation.english.is_none() {
            self.unmatched = true;
        }
        self.translate_translation(translation);
    }

    /// The text before an outline whose text starts at `begins` on screen, as a [`Reader`] is told it: at most the
    /// last [`CONTEXT_BYTES`], cut on a character boundary, and nothing from before a barrier.
    fn before(&self, begins: Option<usize>) -> &str {
        let screen = self.hist.screen.as_str();
        let Some(mut end) = begins else {
            return "";
        };
        end = end.min(screen.len());
        while !screen.is_char_boundary(end) {
            end -= 1;
        }
        let translations = &self.hist.state.translations;
        let wall = translations
            .iter()
            .rposition(|t| t.begins.is_some_and(|at| at <= end) && is_barrier(t))
            .map(|at| {
                translations
                    .get(at + 1)
                    .map_or(Some(self.stroke_start), |next| next.begins)
                    .unwrap_or(end)
            })
            .unwrap_or(0)
            .min(end);
        let mut start = end.saturating_sub(CONTEXT_BYTES).max(wall);
        while !screen.is_char_boundary(start) {
            start += 1;
        }
        &screen[start..end]
    }

    /// The stroke struck just before the translation at `index` of the history (the reader's
    /// `history_stroke(0)`), if a stroke made what is there.
    fn stroke_before(&self, index: usize) -> Option<u32> {
        let translations = &self.hist.state.translations;
        translations[..index.min(translations.len())]
            .iter()
            .rev()
            .find(|t| !t.strokes.is_empty())
            .filter(|t| t.origin.is_stroke())
            .and_then(|t| t.strokes.last().copied())
    }

    fn transparent_ops(&self, stroke: u32, text: &str) -> Vec<Op> {
        let mut formatter = self.hist.formatter.clone();
        let mut item = Translation::new(vec![stroke], Some(text.to_string()));
        formatter
            .format(&[], &mut [&mut item], &mut [], self.dict.orthography())
            .into_iter()
            .filter(|op| matches!(op, Op::Command(_) | Op::Combo(_)))
            .collect()
    }

    fn translate_macro(&mut self, found: &Macro, ops: &mut Vec<Op>) {
        match found.name.as_str() {
            macro_name::UNDO => {
                let count = Self::repeat_count(&found.cmdline).max(1);
                self.macro_undo(found.stroke, count, ops);
            }
            macro_name::UNDO_WORD => self.macro_undo_word(found.stroke, ops),
            macro_name::UNDO_OR => self.macro_undo_or(found.stroke, &found.cmdline, ops),
            macro_name::REDO => self.macro_redo(Self::repeat_count(&found.cmdline).max(1)),
            macro_name::AGAIN => self.macro_again(),
            macro_name::SWAP => self.macro_swap(),
            macro_name::REPEAT_LAST_STROKE => {
                let Some(&stroke) = self
                    .hist
                    .state
                    .translations
                    .last()
                    .and_then(|t| t.strokes.last())
                else {
                    return;
                };
                self.translate_stroke(stroke, ops);
            }
            macro_name::RETRO_TOGGLE_ASTERISK | macro_name::RETROSPECTIVE_TOGGLE_ASTERISK => {
                let Some(last) = self.hist.state.translations.last().cloned() else {
                    return;
                };
                if !last.origin.is_stroke() {
                    return;
                }
                self.untranslate_translation(&last);
                let Some(&stroke) = last.strokes.last() else {
                    return;
                };
                self.translate_stroke(stroke ^ STAR, ops);
            }
            macro_name::REPEAT_LAST_TRANSLATION => self.macro_repeat_translations(&found.cmdline),
            macro_name::REPEAT_LAST_WORD
            | macro_name::REPEAT_LAST_FRAGMENT
            | macro_name::REPEAT_LAST_CHARACTER => {
                self.macro_repeat_text(&found.name, &found.cmdline, found.stroke);
            }
            macro_name::RETRO_DELETE_SPACE | macro_name::RETROSPECTIVE_DELETE_SPACE => {
                self.macro_delete_space(found.stroke);
            }
            macro_name::RETRO_INSERT_SPACE | macro_name::RETROSPECTIVE_INSERT_SPACE => {
                self.macro_insert_space(found.stroke);
            }
            // An unknown macro does nothing (keymux logs it)
            _ => {}
        }
    }

    /// Take translations back from the end, last first, until `stop` says so for one that had an effect.
    fn take_back(&mut self, mut stop: impl FnMut(&Translation) -> bool) -> bool {
        let mut group = Vec::new();
        let mut effective = false;
        while let Some(translation) = self.hist.state.translations.last().cloned() {
            if self.classes_enabled && self.undo_stops_at_barrier && is_barrier(&translation) {
                if translation.has_undo() {
                    self.untranslate_translation(&translation);
                    group.push(translation);
                    effective = true;
                } else if !effective {
                    let state = &mut self.hist.state;
                    state.tail = state.translations.pop();
                    state.translations.clear();
                }
                break;
            }
            self.untranslate_translation(&translation);
            let had = translation.has_undo();
            if had {
                effective = true;
            }
            let stops = had && stop(&translation);
            group.push(translation);
            if stops {
                break;
            }
        }
        if effective {
            group.reverse();
            self.hist.redo.push(group);
        }
        effective
    }

    fn undo_fallback(&mut self, stroke: u32, ops: &mut Vec<Op>) {
        let extra = Translation::new(vec![stroke], Some(BACK_STRING.to_string()));
        ops.extend(self.flush(Some(extra)));
    }

    fn macro_undo(&mut self, stroke: u32, count: usize, ops: &mut Vec<Op>) {
        let mut left = count;
        let found = self.take_back(|_| {
            left -= 1;
            left == 0
        });
        if !found {
            self.undo_fallback(stroke, ops);
        }
    }

    fn macro_undo_or(&mut self, stroke: u32, cmdline: &str, ops: &mut Vec<Op>) {
        if self.take_back(|_| true) {
            return;
        }
        self.hist.redo.clear();
        let combo = undo_or_combo(cmdline);
        if combo.is_empty() {
            self.undo_fallback(stroke, ops);
            return;
        }
        let extra = Translation::new(vec![stroke], Some(format!("{{#{combo}}}{{^}}")));
        ops.extend(self.flush(Some(extra)));
    }

    fn macro_undo_word(&mut self, stroke: u32, ops: &mut Vec<Op>) {
        let starts_word = |translation: &Translation| {
            !translation.origin.is_stroke()
                || translation
                    .formatting
                    .iter()
                    .map(Action::effective)
                    .find(|action| action.text.as_deref().is_some_and(|text| !text.is_empty()))
                    .is_none_or(|action| !action.prev_attach)
        };
        let mut groups = 0;
        while self.take_back(|_| true) {
            groups += 1;
            let taken = self.hist.redo.last().and_then(|group| group.last());
            if taken.is_none_or(|t| starts_word(t) && t.replaced.is_empty()) {
                break;
            }
        }
        if groups == 0 {
            self.undo_fallback(stroke, ops);
            return;
        }
        let at = self.hist.redo.len() - groups;
        let whole: Vec<Translation> = self.hist.redo.drain(at..).rev().flatten().collect();
        self.hist.redo.push(whole);
    }

    fn macro_redo(&mut self, count: usize) {
        for _ in 0..count {
            let Some(group) = self.hist.redo.pop() else {
                return;
            };
            for translation in group {
                self.translate_translation(translation);
            }
        }
    }

    fn macro_again(&mut self) {
        let Some(last) = self
            .hist
            .state
            .translations
            .iter()
            .rev()
            .find(|t| t.has_undo())
            .cloned()
        else {
            return;
        };
        let again = match &last.origin {
            Origin::Stroke => Translation::new(last.strokes.clone(), last.english.clone()),
            Origin::Typed(text) => {
                let mut typed = Translation::new(Vec::new(), None);
                typed.origin = Origin::Typed(text.clone());
                typed
            }
            Origin::Erased(_) => return,
        };
        self.translate_translation(again);
    }

    fn macro_swap(&mut self) {
        let translations = &self.hist.state.translations;
        let Some([first, second]) = translations
            .len()
            .checked_sub(2)
            .map(|from| &translations[from..])
        else {
            return;
        };
        let (first, second) = (first.clone(), second.clone());
        let swapped = match (&first.origin, &second.origin) {
            (Origin::Stroke, Origin::Stroke)
                if !first.is_retrospective_command && !second.is_retrospective_command =>
            {
                [
                    Translation::new(second.strokes.clone(), second.english.clone()),
                    Translation::new(first.strokes.clone(), first.english.clone()),
                ]
            }
            (Origin::Typed(a), Origin::Typed(b)) => {
                let split = |text: &str| {
                    let core = text.trim_end().len();
                    (text[..core].to_string(), text[core..].to_string())
                };
                let ((a_word, a_space), (b_word, b_space)) = (split(a), split(b));
                let typed = |text: String| {
                    let mut translation = Translation::new(Vec::new(), None);
                    translation.origin = Origin::Typed(text);
                    translation
                };
                [
                    typed(format!("{b_word}{a_space}")),
                    typed(format!("{a_word}{b_space}")),
                ]
            }
            _ => return,
        };
        self.pop_translations(&[first, second]);
        for translation in swapped {
            self.translate_translation(translation);
        }
    }

    fn repeat_count(cmdline: &str) -> usize {
        cmdline
            .split(',')
            .next()
            .and_then(|n| n.trim().parse().ok())
            .unwrap_or(1)
    }

    fn macro_repeat_translations(&mut self, cmdline: &str) {
        let translations = &self.hist.state.translations;
        if translations.is_empty() {
            return;
        }
        let count = Self::repeat_count(cmdline);
        let from = if count == 0 {
            0
        } else {
            translations.len().saturating_sub(count)
        };
        let again: Vec<Translation> = translations[from..]
            .iter()
            .filter(|t| t.origin.is_stroke())
            .map(|t| Translation::new(t.strokes.clone(), t.english.clone()))
            .collect();
        for translation in again {
            self.translate_translation(translation);
        }
    }

    fn macro_repeat_text(&mut self, name: &str, cmdline: &str, stroke: u32) {
        if self.hist.state.translations.is_empty() {
            return;
        }
        let count = Self::repeat_count(cmdline);
        let actions: Vec<&Action> = self
            .hist
            .state
            .translations
            .iter()
            .rev()
            .flat_map(|t| t.formatting.iter().rev())
            .collect();
        let pieces: Vec<String> = match name {
            "repeat_last_word" => action::last_words(&actions, count),
            "repeat_last_fragment" => action::last_fragments_in_order(&actions, count),
            _ => vec![action::last_text(&actions, count)],
        };
        for text in pieces {
            self.translate_translation(Translation::new(vec![stroke], Some(text)));
        }
    }

    fn macro_delete_space(&mut self, stroke: u32) {
        let translations = &self.hist.state.translations;
        if translations.len() < 2 {
            return;
        }
        let replaced: Vec<Translation> = translations[translations.len() - 2..].to_vec();
        if replaced[1].is_retrospective_command || replaced.iter().any(|t| !t.origin.is_stroke()) {
            return;
        }
        let layout = &self.hist.formatter.layout;
        let mut english = Vec::new();
        for t in &replaced {
            if let Some(text) = &t.english {
                english.push(text.clone());
            } else if t.strokes.len() == 1 {
                let steno = layout.render_stroke(t.strokes[0]);
                if action::is_digits(&steno) {
                    english.push(format!("{{&{steno}}}"));
                }
            }
        }
        if english.len() > 1 {
            let mut t = Translation::new(vec![stroke], Some(english.join("{^~|^}")));
            t.replaced = replaced;
            t.is_retrospective_command = true;
            self.translate_translation(t);
        }
    }

    fn macro_insert_space(&mut self, stroke: u32) {
        let Some(last) = self.hist.state.translations.last().cloned() else {
            return;
        };
        if last.is_retrospective_command || !last.origin.is_stroke() {
            return;
        }
        let Some(&lookup_stroke) = last.strokes.last() else {
            return;
        };
        let layout = self.hist.formatter.layout.clone();
        let mut english: Vec<String> = last
            .replaced
            .iter()
            .map(|t| match &t.english {
                Some(text) if !text.is_empty() => text.clone(),
                _ => layout.render_strokes(&t.strokes),
            })
            .collect();
        if !english.is_empty() {
            let begins = last.replaced.last().and_then(|t| t.begins);
            let index = self.hist.state.translations.len() - 1;
            english.push(
                self.lookup(&[lookup_stroke], &SUFFIX_KEYS, begins, index)
                    .unwrap_or_else(|| layout.render_stroke(lookup_stroke)),
            );
            let mut t = Translation::new(vec![stroke], Some(english.join(" ")));
            t.replaced = vec![last];
            t.is_retrospective_command = true;
            self.translate_translation(t);
        }
    }

    fn translate_translation(&mut self, mut translation: Translation) {
        if translation.begins.is_none() {
            translation.begins = translation
                .replaced
                .first()
                .map_or(Some(self.stroke_start), |t| t.begins);
        }
        let replaced = translation.replaced.clone();
        self.exchange(&replaced, vec![translation]);
    }

    fn untranslate_translation(&mut self, translation: &Translation) {
        self.exchange(
            core::slice::from_ref(translation),
            translation.replaced.clone(),
        );
    }

    fn exchange(&mut self, removed: &[Translation], added: Vec<Translation>) {
        self.pop_translations(removed);
        self.hist.to_do += added.len();
        self.hist.state.translations.extend(added);
    }

    fn pop_translations(&mut self, translations: &[Translation]) {
        for _ in translations.iter().rev() {
            let Some(popped) = self.hist.state.translations.pop() else {
                return;
            };
            if self.hist.to_do > 0 {
                self.hist.to_do -= 1;
            } else {
                self.hist.to_undo.insert(0, popped);
            }
        }
    }

    /// How many of the last translations a new stroke may make a longer outline with.
    fn history_window(&self, max_len: usize, joined: bool) -> usize {
        let mut num_strokes = 1;
        let mut count = 0;
        for t in self.hist.state.translations.iter().rev() {
            if !t.origin.is_stroke() || t.strokes.is_empty() {
                break;
            }
            if self.classes_enabled && (is_barrier(t) || (joined && is_separator(t))) {
                break;
            }
            num_strokes += t.strokes.len();
            if !joined && num_strokes > max_len {
                break;
            }
            count += 1;
        }
        count
    }

    /// Every outline ending in `stroke` that the window allows, longest first, with the index it starts at.
    fn outlines(window: &[Translation], stroke: u32, joined: bool) -> Vec<(usize, Vec<u32>)> {
        let end = window.len() + usize::from(!joined);
        (0..end)
            .map(|i| {
                let mut strokes: Vec<u32> = window[i..]
                    .iter()
                    .flat_map(|t| t.strokes.iter().copied())
                    .collect();
                strokes.push(stroke);
                (i, strokes)
            })
            .collect()
    }

    /// The translation of the first of `outlines` in the dictionary, at least `min_len` strokes long. `split` is
    /// where the window starts in the history.
    fn longest_match(
        &self,
        split: usize,
        outlines: &[(usize, Vec<u32>)],
        min_len: usize,
        suffixes: &[(u32, String)],
    ) -> Option<Translation> {
        let max_len = self.dict.longest_key();
        let window = &self.hist.state.translations[split..];
        outlines
            .iter()
            .filter(|(_, strokes)| strokes.len() >= min_len)
            .find_map(|(i, strokes)| {
                let begins = window.get(*i).map_or(Some(self.stroke_start), |t| t.begins);
                let mapping = self.lookup_with_prefix(
                    max_len,
                    &self.hist.state.translations[..split + *i],
                    strokes,
                    suffixes,
                    begins,
                    split + *i,
                )?;
                let mut translation = Translation::new(strokes.clone(), Some(mapping));
                translation.replaced = window[*i..].to_vec();
                Some(translation)
            })
    }

    /// The dictionaries, then the reader for a run that is one word.
    fn lookup_strokes(
        &self,
        strokes: &[u32],
        begins: Option<usize>,
        index: usize,
    ) -> Option<String> {
        if let Some(found) = self.dict.lookup(strokes) {
            return Some(found.to_string());
        }
        if self.is_one_word(strokes) {
            return self
                .reader
                .read(strokes, self.before(begins), self.stroke_before(index));
        }
        None
    }

    fn is_one_word(&self, strokes: &[u32]) -> bool {
        match strokes {
            [] => false,
            [single] => *single != 0,
            [first, rest @ ..] => *first != 0 && rest.iter().all(|&s| self.reader.joins(s)),
        }
    }

    fn lookup_with_suffix(
        &self,
        strokes: &[u32],
        suffixes: &[(u32, String)],
        begins: Option<usize>,
        index: usize,
    ) -> Option<String> {
        if suffixes.is_empty() {
            return self.lookup_strokes(strokes, begins, index);
        }
        let (last, rest) = strokes.split_last()?;
        for (suffix_stroke, suffix_mapping) in suffixes {
            let mut without = rest.to_vec();
            without.push(last & !suffix_stroke);
            if let Some(main) = self.lookup_strokes(&without, begins, index) {
                return Some(format!("{main} {suffix_mapping}"));
            }
        }
        None
    }

    fn involved_suffixes(
        &self,
        stroke: u32,
        suffix_keys: &[u32],
        begins: Option<usize>,
        index: usize,
    ) -> Vec<(u32, String)> {
        suffix_keys
            .iter()
            .filter(|&&key| stroke & key == key)
            .filter_map(|&key| Some((key, self.lookup_strokes(&[key], begins, index)?)))
            .collect()
    }

    fn lookup(
        &self,
        strokes: &[u32],
        suffix_keys: &[u32],
        begins: Option<usize>,
        index: usize,
    ) -> Option<String> {
        if let Some(found) = self.lookup_strokes(strokes, begins, index) {
            return Some(found);
        }
        let suffixes = self.involved_suffixes(*strokes.last()?, suffix_keys, begins, index);
        if suffixes.is_empty() {
            return None;
        }
        self.lookup_with_suffix(strokes, &suffixes, begins, index)
    }

    fn previous_word_is_finished(last: &[Translation]) -> bool {
        last.last()
            .and_then(|t| t.formatting.last())
            .is_none_or(|action| action.effective().word_is_finished)
    }

    fn is_join_continuation(&self, strokes: &[u32]) -> bool {
        matches!(strokes, [_, rest @ ..] if !rest.is_empty() && rest.iter().all(|&s| self.reader.joins(s)))
    }

    fn lookup_with_prefix(
        &self,
        max_len: usize,
        last_translations: &[Translation],
        strokes: &[u32],
        suffixes: &[(u32, String)],
        begins: Option<usize>,
        index: usize,
    ) -> Option<String> {
        if strokes.len() < max_len && Self::previous_word_is_finished(last_translations) {
            let mut prefixed = vec![0];
            prefixed.extend_from_slice(strokes);
            if let Some(found) = self.lookup_with_suffix(&prefixed, suffixes, begins, index) {
                return Some(found);
            }
        }
        if strokes.len() <= max_len || self.is_join_continuation(strokes) {
            return self.lookup_with_suffix(strokes, suffixes, begins, index);
        }
        None
    }

    /// Format what was done and undone since the last flush. `extra` is typed too but not kept.
    fn flush(&mut self, extra: Option<Translation>) -> Vec<Op> {
        let to_do = self.hist.to_do;
        let undo = core::mem::take(&mut self.hist.to_undo);
        self.hist.to_do = 0;
        let mut extra = extra;
        let ops = if !undo.is_empty() || to_do > 0 || extra.is_some() {
            let State { translations, tail } = &mut self.hist.state;
            let split = translations.len() - to_do;
            let (before, rest) = translations.split_at_mut(split);
            let mut tail_holder;
            let prev: &mut [Translation] = if !before.is_empty() {
                before
            } else if let Some(tail) = tail.as_ref() {
                tail_holder = vec![tail.clone()];
                &mut tail_holder
            } else {
                &mut []
            };
            let mut doing: Vec<&mut Translation> = rest.iter_mut().collect();
            if let Some(extra) = extra.as_mut() {
                doing.push(extra);
            }
            self.hist
                .formatter
                .format(&undo, &mut doing, prev, self.dict.orthography())
        } else {
            Vec::new()
        };
        let keep = self.dict.longest_key().max(UNDO_LENGTH);
        self.hist.state.restrict_size(keep);
        ops
    }
}
