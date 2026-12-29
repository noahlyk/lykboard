//! Turns strokes into translations and translations into typing: keymux's port of Plover's `translation.py` and
//! its macros, ported from `keymux/src/steno/translate.rs` and `journal.rs`.
//!
//! Each stroke is translated greedily. The latest strokes are tried together with earlier ones to find the longest
//! outline in the dictionary, and a longer match replaces the translations it covers (`cat` typed, then `HROG`,
//! becomes `catalog`). Undoing a translation puts back what it replaced. Formatting is [`crate::formatter`]'s job.
//!
//! Left out of the port (they need keymux's worker threads, a screen or several keyboards): plugin late answers (the
//! solver answers within its deadline instead), the overlay's preview, several machines sharing one history, and
//! keymux's check that a key combination parses. keymux's stroke log is not kept whole: lyk's solver reads only the
//! stroke before a run, which the history gives with the log's walls (`stroke_before`).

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

/// The most text `{:retro_join}` will erase and type again, in characters.
const RETRO_JOIN_CHARS: usize = 100;

/// How many more translations than usual the history keeps to keep a held run whole.
const RUN_KEPT_WHOLE: usize = 1000;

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
    /// The held run it belongs to (see [`Translator::repeat_stroke`]): a stroke repeated by holding its keys, the
    /// tap before the hold included. Undo takes a run back as one.
    pub run: Option<u32>,
    /// `{:retro_join}`: the text that followed the space it took out, typed again without it
    pub rejoin: Option<String>,
    /// `{:retro_space}`: the text it erased and typed again with a space in front of it
    pub respace: Option<String>,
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
            run: None,
            rejoin: None,
            respace: None,
        }
    }

    /// Whether undoing it takes anything back: it typed something, deleted something, or replaced others.
    pub fn has_undo(&self) -> bool {
        if self.formatting.is_empty() || !self.replaced.is_empty() || self.rejoin.is_some() {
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
    /// (Board) Whether every reading is plain text: none begins with `=`, `{:` or `{*`, so none is a macro
    /// (`mapping_to_macro`). The translator then asks about a joined stroke alone only when it needs the answer.
    fn plain(&self) -> bool {
        false
    }
    /// How the reading of `strokes` split each stroke's keys into sounds, for writing the outline (keymux's
    /// `groups` export), if known.
    fn groups(&self, _: &[u32], _: &str, _: Option<u32>) -> Option<Vec<Vec<u32>>> {
        None
    }
    /// (Board) Whether the reader may give the stroke being translated up ([`Self::gave_up`]).
    fn may_give_up(&self) -> bool {
        false
    }
    /// (Board) Whether the stroke being translated is given up: a reading ran out of its time, and the caller
    /// strikes the stroke again later with more of it. The translator then stops and leaves everything as it was
    /// before the stroke ([`Translator::gave_up`]), so nothing has to be copied beforehand to put back: copying the
    /// history for every stroke cost the brain more than most strokes' translation.
    fn gave_up(&self) -> bool {
        false
    }
    /// (Board) Whether the stroke being translated is only read ahead: its keys are still coming up and it may yet
    /// be another stroke. Every question of it is asked (so the reader has its answers when the stroke does come),
    /// and then it is taken back as a stroke given up is, whatever was read; a stroke that is a macro or types
    /// nothing is not gone into at all.
    fn ahead(&self) -> bool {
        false
    }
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
    pub const RETRO_JOIN: &str = "retro_join";
    pub const RETRO_SPACE: &str = "retro_space";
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
    use crate::controls::{
        board_control, engine_control, is_only_commands, outline_control, overlay_control,
    };
    text.contains("{:transparent}")
        || text.trim().eq_ignore_ascii_case("{plover:lookup}")
        || text.trim().eq_ignore_ascii_case("{:lookup}")
        || text.trim().eq_ignore_ascii_case("{:add_translation}")
        || overlay_control::is_in(text)
        || engine_control::is_transparent(text)
        || outline_control::is_in(text)
        || board_control::is_in(text)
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
        let mut index = self.translations.len() - count;
        // A held run is undone as one, so it is kept whole (up to a bound): cut before it, not through it
        let run = self.translations.get(index).and_then(|t| t.run);
        let mut kept = 0;
        while index > 0
            && run.is_some()
            && self.translations[index - 1].run == run
            && kept < RUN_KEPT_WHOLE
        {
            index -= 1;
            kept += 1;
        }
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
    /// Where in [`Self::screen`] the last key press (a `{#...}` combination) was sent
    pub keys_at: Option<usize>,
    /// What is in [`Self::screen`] before this offset may no longer be what is before the cursor (a click, a key
    /// held long enough to repeat): `{:retro_join}` does not reach back past it
    pub sure_from: usize,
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

    /// What is on screen so far can no longer be relied on (see [`Self::sure_from`]).
    pub const fn distrust(&mut self) {
        self.sure_from = self.screen.len();
    }

    /// Text was taken off the end of the screen: a mark past the end moves back to it.
    fn keep_keys_mark(&mut self) {
        let end = self.screen.len();
        self.sure_from = self.sure_from.min(end);
        if let Some(at) = self.keys_at.as_mut() {
            *at = (*at).min(end);
        }
    }

    /// Keep the screen in step with one operation.
    fn follow(&mut self, op: &Op) {
        match op {
            Op::Backspaces(count) => {
                if *count > 0 {
                    // Where the last `count` characters start, or 0 if there are fewer
                    let cut = self
                        .screen
                        .char_indices()
                        .nth_back(count - 1)
                        .map_or(0, |(at, _)| at);
                    self.screen.truncate(cut);
                    self.keep_keys_mark();
                }
            }
            Op::Text(text) => self.screen.push_str(text),
            Op::Combo(_) => self.keys_at = Some(self.screen.len()),
            Op::Command(_) => {}
        }
    }

    /// Text was typed by hand (one character at a time). It extends the word being typed, or starts a new one.
    pub fn typed(&mut self, ch: char) {
        self.redo.clear();
        self.screen.push(ch);
        let extends = matches!(
            self.state.translations.last(),
            Some(Translation { origin: Origin::Typed(text), .. })
                if !text.ends_with(char::is_whitespace)
        );
        if extends {
            let Some(last) = self.state.translations.pop() else {
                return;
            };
            let Origin::Typed(mut text) = last.origin else {
                return;
            };
            text.push(ch);
            self.push_recorded(Origin::Typed(text));
        } else {
            self.push_recorded(Origin::Typed(ch.to_string()));
        }
    }

    /// A Backspace reached the screen. It shortens what was typed by hand, or else takes a character out of a
    /// stroke's text, which is remembered so `*` can put it back. Returns whether anything was recorded.
    pub fn backspace(&mut self) -> bool {
        self.redo.clear();
        let Some(last) = self.state.translations.pop() else {
            return false;
        };
        let recorded = self.backspace_recorded(last);
        self.keep_keys_mark();
        recorded
    }

    fn backspace_recorded(&mut self, last: Translation) -> bool {
        match last.origin.clone() {
            Origin::Typed(mut text) => {
                self.screen.pop();
                text.pop();
                // Backspacing over the word's end leaves the rest as a word that is still open
                if !text.is_empty() {
                    self.push_recorded(Origin::Typed(text));
                }
            }
            Origin::Erased(mut erased) => {
                // The character this Backspace removed comes before the ones already erased
                let Some(ch) = self.screen.pop() else {
                    self.state.translations.push(last);
                    return false;
                };
                erased.insert(0, ch);
                self.push_recorded(Origin::Erased(erased));
            }
            Origin::Stroke => {
                self.state.translations.push(last);
                let Some(ch) = self.screen.pop() else {
                    return false;
                };
                self.push_recorded(Origin::Erased(ch.to_string()));
            }
        }
        true
    }

    /// Record an entry that is already on screen, with its formatting made for it.
    fn push_recorded(&mut self, origin: Origin) {
        let before: &[Translation] = match (&self.state.translations[..], &self.state.tail) {
            ([], Some(tail)) => core::slice::from_ref(tail),
            (translations, _) => translations,
        };
        let last = self.formatter.last_action(before);
        let mut translation = Translation::new(Vec::new(), None);
        translation.formatting = vec![recorded_action(&origin, &last)];
        translation.origin = origin;
        self.state.translations.push(translation);
        self.state.restrict_size(UNDO_LENGTH);
    }
}

/// What strokes followed on a shadow history make (`{:outline:next}`, `{:outline:explain}`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Followed {
    /// Every stroke followed
    pub strokes: Vec<u32>,
    /// What each translation of them looks up to (`None`: nothing)
    pub entries: Vec<Option<String>>,
    /// Whether the last stroke grew the translation before it
    pub grew: bool,
    /// Each translation's strokes
    pub parts: Vec<Vec<u32>>,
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
    /// The held run the last stroke was part of, if it was a repeat
    run: Option<u32>,
    next_run: u32,
    /// How many translations the last stroke put on the end of the history
    last_added: usize,
    /// (Board) The reader is not asked now, only noted as wanted ([`Self::translate_stroke`]: a joined stroke's
    /// reading alone is asked for only when no longer outline matched)
    defer: core::cell::Cell<bool>,
    deferred: core::cell::Cell<bool>,
    /// (Board) The last stroke was given up by the reader and taken back whole ([`Self::gave_up`])
    gave_up: bool,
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
            defer: core::cell::Cell::new(false),
            deferred: core::cell::Cell::new(false),
            gave_up: false,
            unmatched: false,
            transparent: false,
            ran_macro: false,
            classes_enabled: true,
            undo_stops_at_barrier: true,
            stroke_start: 0,
            run: None,
            next_run: 1,
            last_added: 0,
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
    /// How many translations the history holds.
    pub const fn history_len(&self) -> usize {
        self.hist.state.translations.len()
    }

    pub fn start_fresh(&mut self) {
        self.hist.fence();
    }

    /// The history, to record what was typed by hand ([`History::typed`], [`History::backspace`], ...).
    pub const fn history_mut(&mut self) -> &mut History {
        &mut self.hist
    }

    /// Let go of what the last word left armed for the next: a capital or case, a join, a
    /// `{:surround:next:...}`. What is typed is untouched, and so is undo.
    pub fn clear_pending(&mut self) {
        // After a word the next one is attached only where the spaces go after the words
        let attached = self.hist.formatter.options.spaces_after;
        self.hist.formatter.start_surround = None;
        if let Some(action) = self
            .hist
            .state
            .translations
            .last_mut()
            .and_then(|t| t.formatting.last_mut())
        {
            action.next_case = None;
            action.surround_next = None;
            action.next_attach = attached;
        }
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

    /// (Board) Whether the last stroke struck was given up by the reader ([`Reader::gave_up`]) and taken back: it
    /// typed nothing, and the history, the screen and the redo list are as they were before it. (A repeated
    /// stroke's run marks on the strokes before it are not taken back: [`Self::repeat_stroke`].)
    pub const fn gave_up(&self) -> bool {
        self.gave_up
    }

    /// Translate a finished stroke and say what to do with the keyboard, in order.
    pub fn stroke(&mut self, stroke: u32) -> Vec<OutputOp> {
        let ops = self.stroke_ops(stroke);
        self.finish(ops)
    }

    /// The operations a stroke makes, before they are merged; the screen is kept in step.
    pub fn stroke_ops(&mut self, stroke: u32) -> Vec<Op> {
        self.strike(stroke, None, 0)
    }

    /// [`Self::stroke`], for a stroke repeated by holding its keys. The repeats of one hold make a *run*, and so
    /// does the tap before the hold: undo takes the whole run back at once. Any other stroke ends the run. A macro
    /// or a transparent stroke adds nothing to a run, so holding `*` still takes back one thing per repeat.
    pub fn repeat_stroke(&mut self, stroke: u32) -> Vec<OutputOp> {
        let ops = if let Some(run) = self.run {
            self.strike(stroke, Some(run), 0)
        } else {
            let run = self.next_run;
            self.next_run = self.next_run.wrapping_add(1).max(1);
            // The tap the hold repeats is the run's first stroke
            let tap = self.last_added;
            self.strike(stroke, Some(run), tap)
        };
        self.finish(ops)
    }

    fn strike(&mut self, stroke: u32, run: Option<u32>, earlier: usize) -> Vec<Op> {
        // What a stroke the reader gives up is put back to
        let before = (
            self.unmatched,
            self.transparent,
            self.ran_macro,
            self.stroke_start,
            self.run,
            self.last_added,
        );
        self.begin_stroke();
        self.run = run;
        if let Some(run) = run {
            self.tag_earlier(stroke, run, earlier);
        }
        self.stroke_start = self.hist.screen.len();
        let mut ops = Vec::new();
        self.gave_up = !self.translate_stroke(stroke, &mut ops);
        if self.gave_up {
            (
                self.unmatched,
                self.transparent,
                self.ran_macro,
                self.stroke_start,
                self.run,
                self.last_added,
            ) = before;
            return Vec::new();
        }
        self.last_added = self.added();
        self.tag_added(run);
        ops.extend(self.flush(None));
        for op in &ops {
            self.hist.follow(op);
        }
        ops
    }

    /// How many translations the stroke just translated put on the end of the history.
    const fn added(&self) -> usize {
        if self.ran_macro || self.transparent {
            0
        } else {
            self.hist.to_do
        }
    }

    /// Mark the translations the stroke just translated put on as part of the run `run`.
    fn tag_added(&mut self, run: Option<u32>) {
        if run.is_none() {
            return;
        }
        let added = self.added();
        let translations = &mut self.hist.state.translations;
        let from = translations.len().saturating_sub(added);
        for translation in &mut translations[from..] {
            translation.run = run;
        }
    }

    /// Take the last `count` translations into the run `run`: what the tap before a hold typed, if they are still
    /// the end of the history and the last of them is `stroke`'s.
    fn tag_earlier(&mut self, stroke: u32, run: u32, count: usize) {
        let translations = &mut self.hist.state.translations;
        let Some(from) = translations.len().checked_sub(count) else {
            return;
        };
        let tail = &mut translations[from..];
        let ours = tail
            .last()
            .is_some_and(|last| last.strokes.last() == Some(&stroke))
            && tail.iter().all(|t| t.origin.is_stroke() && t.run.is_none());
        if ours {
            for translation in tail {
                translation.run = Some(run);
            }
        }
    }

    /// Type `text` as a translation of its own, with no strokes: spaced and capitalised like a word.
    pub fn type_text(&mut self, text: &str) -> Vec<OutputOp> {
        self.begin_stroke();
        self.stroke_start = self.hist.screen.len();
        self.hist.redo.clear();
        self.translate_translation(Translation::new(Vec::new(), Some(text.to_string())));
        let ops = self.flush(None);
        for op in &ops {
            self.hist.follow(op);
        }
        self.finish(ops)
    }

    /// Put `text` in place of the text [`Self::type_text`] typed last (see [`Self::last_typed_is`]), formatted
    /// again from what came before it. Undo takes the new text back as one.
    pub fn retype_text(&mut self, text: &str) -> Vec<OutputOp> {
        self.begin_stroke();
        let Some(last) = self
            .hist
            .state
            .translations
            .last()
            .filter(|t| t.strokes.is_empty() && t.origin.is_stroke())
            .cloned()
        else {
            return Vec::new();
        };
        self.stroke_start = last.begins.unwrap_or(self.hist.screen.len());
        self.hist.redo.clear();
        self.untranslate_translation(&last);
        self.translate_translation(Translation::new(Vec::new(), Some(text.to_string())));
        let ops = self.flush(None);
        for op in &ops {
            self.hist.follow(op);
        }
        self.finish(ops)
    }

    /// Whether the last translation is `text` typed by [`Self::type_text`].
    pub fn last_typed_is(&self, text: &str) -> bool {
        self.hist.state.translations.last().is_some_and(|t| {
            t.strokes.is_empty() && t.origin.is_stroke() && t.english.as_deref() == Some(text)
        })
    }

    /// The strokes of the last translation that strokes made (`{:outline:last}`). Empty with none.
    pub fn last_outline(&self) -> Vec<u32> {
        self.hist
            .state
            .translations
            .iter()
            .rev()
            .find(|t| t.origin.is_stroke() && !t.strokes.is_empty())
            .map(|t| t.strokes.clone())
            .unwrap_or_default()
    }

    /// A history to follow strokes on for the outline modes: the same text on screen, nothing translated yet.
    pub fn shadow(&self) -> History {
        History {
            state: State::default(),
            to_undo: Vec::new(),
            to_do: 0,
            redo: Vec::new(),
            ..self.hist.clone()
        }
    }

    /// Run `f` with `shadow` as the history: what it types goes nowhere.
    pub fn on_shadow<T>(&mut self, shadow: &mut History, f: impl FnOnce(&mut Self) -> T) -> T {
        core::mem::swap(&mut self.hist, shadow);
        let (run, last_added) = (self.run, self.last_added);
        let out = f(self);
        (self.run, self.last_added) = (run, last_added);
        core::mem::swap(&mut self.hist, shadow);
        out
    }

    /// Strike `stroke` on a [`Self::shadow`] and say how its translations now group. `None` for a stroke that
    /// makes no translation of its own: a transparent one, or a macro such as undo.
    pub fn follow_stroke(&mut self, shadow: &mut History, stroke: u32) -> Option<Followed> {
        let before = shadow.state.translations.len();
        self.on_shadow(shadow, |t| {
            let _ = t.stroke(stroke);
        });
        if self.transparent || self.ran_macro {
            return None;
        }
        let translations = &shadow.state.translations;
        let last = translations.last()?;
        if !last.origin.is_stroke() || last.strokes.last() != Some(&stroke) {
            return None;
        }
        let parts: Vec<Vec<u32>> = translations.iter().map(|t| t.strokes.clone()).collect();
        Some(Followed {
            strokes: parts.concat(),
            entries: translations.iter().map(|t| t.english.clone()).collect(),
            grew: before > 0 && translations.len() <= before,
            parts,
        })
    }

    /// How the reader split the strokes of the last translation, when it was the reader that read it.
    pub fn read_groups(&self) -> Option<(Vec<u32>, Vec<Vec<u32>>)> {
        let translations = &self.hist.state.translations;
        let last = translations.last()?;
        if last.english.is_none() || self.dict.lookup(&last.strokes).is_some() {
            return None;
        }
        let index = translations.len() - 1;
        let groups = self.reader.groups(
            &last.strokes,
            self.before(last.begins),
            self.stroke_before(index),
        )?;
        Some((last.strokes.clone(), groups))
    }

    /// What `stroke` on its own would look up to if it were struck now: nothing runs, nothing is typed.
    pub fn explain(&mut self, stroke: u32) -> Option<String> {
        self.stroke_start = self.hist.screen.len();
        self.lookup(
            &[stroke],
            &SUFFIX_KEYS,
            Some(self.stroke_start),
            self.hist.state.translations.len(),
        )
    }

    /// Whether the dictionary entry for this stroke alone carries `{:firstup}` or `{:firstup:except=KEYS}`:
    /// `Some(exempt)`, the stroke bits whose coming up does not send it (`0` for the plain marker).
    pub fn first_up_exempt(&self, stroke: u32) -> Option<u32> {
        let text = self.dict.lookup(&[stroke])?;
        let (_, _, keys) = crate::meta::first_up_marker(&text)?;
        Some(
            keys.and_then(|keys| self.hist.formatter.layout.parse_stroke(keys.trim()))
                .unwrap_or(0),
        )
    }

    /// Whether the stroke makes an engine command, which must never repeat.
    pub fn is_command(&self, stroke: u32) -> bool {
        use crate::controls::{engine_control, outline_control, overlay_control, run_control};
        self.dict.lookup(&[stroke]).is_some_and(|text| {
            text.as_bytes()
                .windows(8)
                .any(|window| window.eq_ignore_ascii_case(b"{plover:"))
                || (self.classes_enabled && is_transparent_mapping(&text))
                || overlay_control::is_in(&text)
                || engine_control::is_in(&text)
                || outline_control::is_in(&text)
                || run_control::is_in(&text)
                || crate::controls::board_control::is_in(&text)
        })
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

    /// False when the reader gave the stroke up ([`Reader::gave_up`]): nothing was changed.
    fn translate_stroke(&mut self, stroke: u32, ops: &mut Vec<Op>) -> bool {
        let max_len = self.dict.longest_key();
        // (Board) keymux looks the stroke up alone first, reader and all, though it only uses a reader's answer
        // for it when no longer outline matches. A reading costs the brain tens of milliseconds and a joined
        // stroke's longer outline nearly always matches (the reader reads the run), so for a joined stroke the
        // reader is asked about the stroke alone only then, with the same arguments. What is typed is the same:
        // between here and there the answer could only matter as a macro, which a reader that answers plain text
        // only ([`Reader::plain`]) never gives, and nothing mapped is the undo macro only for the undo stroke,
        // which is not a joined one.
        let alone_at = self.hist.state.translations.len();
        self.defer
            .set(self.reader.joins(stroke) && self.reader.plain() && stroke != UNDO_STROKE);
        self.deferred.set(false);
        let mapping = self.lookup_with_prefix(
            max_len,
            &self.hist.state.translations,
            &[stroke],
            &[],
            Some(self.stroke_start),
            alone_at,
        );
        self.defer.set(false);
        let deferred = self.deferred.take();
        // (Board) Nothing is changed yet
        if self.reader.gave_up() {
            return false;
        }
        let ahead = self.reader.ahead();
        if self.classes_enabled && !self.reader.joins(stroke) {
            if let Some(text) = mapping.as_deref().filter(|m| is_transparent_mapping(m)) {
                if ahead {
                    return false;
                }
                self.transparent = true;
                ops.extend(self.transparent_ops(stroke, text));
                return true;
            }
        }
        if let Some(found) = mapping_to_macro(mapping.as_deref(), stroke) {
            let keeps_redo = matches!(
                found.name.as_str(),
                "undo" | "undo_word" | "undo_or" | "redo"
            );
            if ahead {
                return false;
            }
            self.ran_macro = true;
            if !self.translate_macro(&found, ops) {
                return false;
            }
            if !keeps_redo && self.hist.to_do > 0 {
                self.hist.redo.clear();
            }
            return true;
        }
        // (Board) The redo list is dropped once the stroke is read: a stroke the reader gives up keeps it
        let redo = core::mem::take(&mut self.hist.redo);
        let joined = self.reader.joins(stroke);
        let count = self.history_window(max_len, joined);
        let split = self.hist.state.translations.len() - count;
        let window = &self.hist.state.translations[split..];
        let outlines = Self::outlines(window, stroke, joined);
        let translation = self
            .longest_match(split, &outlines, 2, &[])
            .or_else(|| {
                // (Board) The stroke alone: now the reader is asked, if it was not before
                let mapping = if deferred {
                    self.reader.read(
                        &[stroke],
                        self.before(Some(self.stroke_start)),
                        self.stroke_before(alone_at),
                    )
                } else {
                    mapping
                };
                mapping.map(|m| Translation::new(vec![stroke], Some(m)))
            })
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
        // (Board) Every question of the stroke is asked by now, and nothing is changed yet
        if self.reader.gave_up() || ahead {
            self.hist.redo = redo;
            return false;
        }
        if translation.english.is_none() {
            self.unmatched = true;
        }
        self.translate_translation(translation);
        true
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

    /// The stroke struck just before the translation at `index` of the history (the reader's `history_stroke(0)`),
    /// with the walls of keymux's stroke log: nothing from before a barrier or text not made by strokes.
    fn stroke_before(&self, index: usize) -> Option<u32> {
        let translations = &self.hist.state.translations;
        for t in translations[..index.min(translations.len())].iter().rev() {
            if !t.origin.is_stroke() || is_barrier(t) {
                return None;
            }
            // The notation an outline command typed has no strokes
            if let Some(&stroke) = t.strokes.last() {
                return Some(stroke);
            }
        }
        None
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

    /// False when the reader gave up a stroke the macro strikes ([`Reader::gave_up`]): nothing was changed.
    fn translate_macro(&mut self, found: &Macro, ops: &mut Vec<Op>) -> bool {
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
                    return true;
                };
                return self.translate_stroke(stroke, ops);
            }
            macro_name::RETRO_TOGGLE_ASTERISK | macro_name::RETROSPECTIVE_TOGGLE_ASTERISK => {
                let Some(last) = self.hist.state.translations.last().cloned() else {
                    return true;
                };
                if !last.origin.is_stroke() {
                    return true;
                }
                // (Board) The one macro that changes the history before it asks the reader: what a stroke given
                // up is put back to
                let before = self.reader.may_give_up().then(|| self.hist.clone());
                self.untranslate_translation(&last);
                let Some(&stroke) = last.strokes.last() else {
                    return true;
                };
                if !self.translate_stroke(stroke ^ STAR, ops)
                    && let Some(before) = before
                {
                    self.hist = before;
                    return false;
                }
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
            macro_name::RETRO_JOIN => self.macro_retro_join(found.stroke),
            macro_name::RETRO_SPACE => self.macro_retro_space(found.stroke),
            // An unknown macro does nothing (keymux logs it)
            _ => {}
        }
        true
    }

    /// Take translations back from the end, last first, until `stop` says so for one that had an effect.
    fn take_back(&mut self, mut stop: impl FnMut(&Translation) -> bool) -> bool {
        let mut group = Vec::new();
        let mut effective = false;
        // Whether the translations taken back since `stop` was last asked had an effect
        let mut unit_effective = false;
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
            if translation.has_undo() {
                effective = true;
                unit_effective = true;
            }
            // The rest of its held run, if it is in one, goes with it
            let run_goes_on = translation.run.is_some()
                && self
                    .hist
                    .state
                    .translations
                    .last()
                    .is_some_and(|next| next.run == translation.run);
            let stops = unit_effective && !run_goes_on && stop(&translation);
            if unit_effective && !run_goes_on {
                unit_effective = false;
            }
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

    /// `{:retro_join}`: take out the nearest space behind the cursor, whatever wrote the text around it, and again
    /// each time it is struck. Not past a new line or Tab, a key press, a barrier, a click or a held key, and not
    /// further back than [`RETRO_JOIN_CHARS`].
    fn macro_retro_join(&mut self, stroke: u32) {
        let screen = self.hist.screen.as_str();
        let known = self.before(Some(screen.len()));
        let floor = (screen.len() - known.len())
            .max(self.hist.sure_from)
            .max(self.hist.keys_at.unwrap_or(0))
            .max(
                known
                    .rfind(['\n', '\t'])
                    .map_or(0, |at| screen.len() - known.len() + at + 1),
            )
            .min(screen.len());
        let mut end = screen.len();
        // Where spaces go after the words, the last word's own is not between two words
        if self.hist.formatter.options.spaces_after && screen.ends_with(' ') {
            end -= 1;
        }
        let Some(at) = screen.get(floor..end).and_then(|zone| zone.rfind(' ')) else {
            return;
        };
        let tail = &screen[floor + at + 1..];
        if tail.chars().count() >= RETRO_JOIN_CHARS {
            return;
        }
        let mut t = Translation::new(vec![stroke], Some(String::new()));
        t.rejoin = Some(tail.to_string());
        t.is_retrospective_command = true;
        self.translate_translation(t);
    }

    /// `{:retro_space}`: put a space in front of the last word, whatever joined it to the text before it, and another
    /// each time it is struck. The last word is what the last stroke typed; a space it already starts with stays, so a
    /// second strike makes two. It looks only at text that is still known to be before the cursor, like
    /// [`Self::macro_retro_join`], and not further back than [`RETRO_JOIN_CHARS`]. `*` takes a space back.
    fn macro_retro_space(&mut self, stroke: u32) {
        let translations = &self.hist.state.translations;
        let Some(last) = translations.last() else {
            return;
        };
        // Struck again: the same word gets one more space
        let tail = if let Some(tail) = &last.respace {
            tail.clone()
        } else {
            if last.is_retrospective_command || !last.origin.is_stroke() {
                return;
            }
            let Some(begins) = last.begins else {
                return;
            };
            let screen = self.hist.screen.as_str();
            let known = self.before(Some(screen.len()));
            let floor = (screen.len() - known.len())
                .max(self.hist.sure_from)
                .max(self.hist.keys_at.unwrap_or(0))
                .min(screen.len());
            let Some(tail) = screen.get(begins.max(floor)..) else {
                return;
            };
            if begins < floor || tail.contains(['\n', '\t']) {
                return;
            }
            tail.to_string()
        };
        if tail.is_empty() || tail.chars().count() >= RETRO_JOIN_CHARS {
            return;
        }
        let mut t = Translation::new(vec![stroke], Some(String::new()));
        t.respace = Some(tail);
        t.is_retrospective_command = true;
        self.translate_translation(t);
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
            // Outlines are written for one set of dictionaries: text typed by hand, or a retro_join / retro_space
            // (text typed again), ends the run
            if !t.origin.is_stroke()
                || t.strokes.is_empty()
                || t.rejoin.is_some()
                || t.respace.is_some()
            {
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
            if self.defer.get() {
                self.deferred.set(true);
                return None;
            }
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
