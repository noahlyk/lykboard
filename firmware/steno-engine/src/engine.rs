//! keymux's engine loop (`keymux/src/steno/engine.rs`) over the translator: what is a mode of the engine rather
//! than a translation. The `{:outline:...}` commands and their modes (raw, next, explain, the `:each` forms), the
//! `{:surround:each:...}` wrap, `{:normal}`, held repeats, first-up, and the engine commands a keyboard with no
//! host can run itself. The rest of the commands ([`OutputOp::Command`]) are given back to the caller: leaving the
//! steno layer, the Unicode input mode, and what only the PC can do (lookup, overlay, `{:run:}`, `{:shell:}`).

use crate::action::Surround;
use crate::controls::engine_control;
use crate::formatter::Options;
use crate::meta::{surround_each, surround_once};
use crate::notation::{Notation, Spellings};
use crate::translate::{Dictionary, Followed, History, OutputOp, Reader, Translator};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Whether a stroke is one struck by hand or a repeat from holding its keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    No,
    /// The first repeat of a hold
    First,
    /// A later one
    Again,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verb {
    Last,
    Next,
    Explain,
    Raw,
}

/// How `{:outline:...}` writes: the theory's notation, or the layout's own keys (`:keys`).
type Keys = bool;

#[derive(Clone, Debug, Default)]
enum Mode {
    #[default]
    Off,
    Armed(Verb, Keys),
    Raw(Keys),
    Following(Box<Following>),
}

#[derive(Clone, Debug)]
struct Following {
    verb: Verb,
    keys: Keys,
    /// The history the strokes are struck on, to see how they group
    shadow: History,
    /// The text typed for the outline so far
    typed: String,
    /// What the solver reported about the strokes it read
    groups: Vec<(Vec<u32>, Vec<Vec<u32>>)>,
}

/// The engine's modes.
#[derive(Clone, Debug, Default)]
pub struct Modes {
    outline: Mode,
    /// `{:normal:next}`: the next stroke acts as it would with no mode on
    pass_next: bool,
    outline_each: Option<(Verb, Keys)>,
    wrap_each: Option<Surround>,
    /// Raw mode's copy, to keep undo in step
    raw_shadow: Option<History>,
    /// The history's length when a one-shot wrap was armed (see [`Engine::drop_undone_wrap`]); `{:normal}` keeps it,
    /// as keymux's does
    once_armed_at: Option<usize>,
}

impl Modes {
    /// Whether strokes translate as ever: no mode takes them.
    pub const fn plain(&self) -> bool {
        matches!(self.outline, Mode::Off) && self.wrap_each.is_none() && !self.pass_next
    }
}

/// Everything [`Engine::restore`] puts back.
#[derive(Clone, Debug)]
pub struct Snapshot {
    history: History,
    modes: Modes,
}

pub struct Engine<D, R> {
    pub translator: Translator<D, R>,
    modes: Modes,
    notation: Notation,
}

impl<D: Dictionary + Spellings, R: Reader> Engine<D, R> {
    /// An engine over `translator`; `notation` is how the outline commands write.
    pub fn new(translator: Translator<D, R>, notation: Notation) -> Self {
        Self {
            translator,
            modes: Modes::default(),
            notation,
        }
    }

    pub const fn modes(&self) -> &Modes {
        &self.modes
    }

    /// (Board) Whether a stroke struck now, not a repeat, that the reader gives up ([`Reader::gave_up`]) leaves the
    /// engine as it was with nothing to put back: no mode is on or armed, so the stroke goes straight to the
    /// translator, which takes it back itself ([`Translator::gave_up`]). Else the caller keeps a [`Self::snapshot`].
    pub const fn takes_back_itself(&self) -> bool {
        self.modes.plain()
            && self.modes.once_armed_at.is_none()
            && self.modes.outline_each.is_none()
            && self.modes.raw_shadow.is_none()
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            history: self.translator.history().clone(),
            modes: self.modes.clone(),
        }
    }

    pub fn restore(&mut self, snapshot: Snapshot) {
        self.translator.restore_history(snapshot.history);
        self.modes = snapshot.modes;
    }

    /// Translate a stroke and run the commands in what it made.
    pub fn stroke(&mut self, stroke: u32, repeat: Repeat) -> Vec<OutputOp> {
        let repeated = match repeat {
            Repeat::No => false,
            // A command is sent once, however long it is held
            Repeat::First if self.translator.is_command(stroke) => false,
            Repeat::Again if self.translator.is_command(stroke) => return Vec::new(),
            Repeat::First | Repeat::Again => true,
        };
        let history = self
            .modes
            .once_armed_at
            .map(|_| self.translator.history_len());
        // The wrap mode wraps each word: armed afresh before each stroke
        if let Some(wrap) = &self.modes.wrap_each {
            self.translator.arm_surround(wrap);
        }
        let output = match core::mem::take(&mut self.modes.outline) {
            mode if core::mem::take(&mut self.modes.pass_next) => {
                self.modes.outline = mode;
                if let Some(shadow) = &mut self.modes.raw_shadow {
                    self.translator.on_shadow(shadow, |t| {
                        let _ = t.stroke(stroke);
                    });
                }
                self.translator.stroke(stroke)
            }
            Mode::Off if repeated => self.translator.repeat_stroke(stroke),
            Mode::Off => self.translator.stroke(stroke),
            Mode::Armed(verb, keys) => self.begin_outline(verb, keys, stroke),
            Mode::Following(following) => self.follow_outline(following, stroke),
            Mode::Raw(keys) => self.raw_stroke(keys, stroke),
        };
        self.drop_undone_wrap(history);
        let output = self.run_commands(output);
        // The modal form is armed again for the next word
        if let (Some((verb, keys)), Mode::Off) = (self.modes.outline_each, &self.modes.outline) {
            self.modes.outline = Mode::Armed(verb, keys);
        }
        output
    }

    /// `{:normal}` and Escape: every mode and everything armed is let go. What is typed and undo are not touched.
    pub fn normal(&mut self) {
        self.modes = Modes {
            once_armed_at: self.modes.once_armed_at,
            ..Modes::default()
        };
        self.translator.clear_pending();
    }

    /// A one-shot wrap (`{:surround:once:...}`) is not in the history, so taking back what it wrapped would arm it
    /// again for the next word: once undo is back where it was armed, it goes too. `before` is the history's length
    /// before the stroke.
    fn drop_undone_wrap(&mut self, before: Option<usize>) {
        let (Some(armed_at), Some(before)) = (self.modes.once_armed_at, before) else {
            return;
        };
        let now = self.translator.history_len();
        if now < before && now <= armed_at {
            self.translator.disarm_surround();
            self.modes.once_armed_at = None;
        }
    }

    /// The steno layer was entered again. The history carries on; raw mode and the modal forms were switched on on
    /// purpose and stay on, what is armed for one stroke does not.
    pub fn enter(&mut self) {
        if matches!(self.modes.outline, Mode::Raw(_)) {
            self.modes.raw_shadow = Some(self.translator.shadow());
        } else {
            self.modes.outline = match self.modes.outline_each {
                Some((verb, keys)) => Mode::Armed(verb, keys),
                None => Mode::Off,
            };
            self.modes.raw_shadow = None;
        }
    }

    /// A key came up with others still down: whether the stroke so far (`stroke`) is sent now, because its entry
    /// carries `{:firstup}` and a key outside its exception list came up (`released`).
    pub fn sends_early(&self, released: u32, stroke: u32) -> bool {
        self.translator
            .first_up_exempt(stroke)
            .is_some_and(|exempt| released & !exempt != 0)
    }

    /// The stroke's `{:firstup}` rule: `None` without the marker, else the stroke bits whose coming up does not send
    /// it (`Translator::first_up_exempt`).
    pub fn first_up(&self, stroke: u32) -> Option<u32> {
        self.translator.first_up_exempt(stroke)
    }

    pub fn options(&self) -> Options {
        self.translator.options()
    }

    /// (Board) Run what [`cut_at`] found left over (the output from that command on), as the stroke that made
    /// it would have: the same commands in the same order. It may be cut short again.
    pub fn resume(&mut self, output: Vec<OutputOp>) -> Vec<OutputOp> {
        let output = self.run_commands(output);
        if let (Some((verb, keys)), Mode::Off) = (self.modes.outline_each, &self.modes.outline) {
            self.modes.outline = Mode::Armed(verb, keys);
        }
        output
    }

    fn run_commands(&mut self, output: Vec<OutputOp>) -> Vec<OutputOp> {
        let mut rest = Vec::new();
        let mut output = output.into_iter();
        while let Some(op) = output.next() {
            match op {
                OutputOp::Command(command) => {
                    let (name, args) = command.split_once(':').unwrap_or((&command, ""));
                    match name.trim().to_lowercase().as_str() {
                        "outline_control" => {
                            let args = args.split_once(':').map_or("", |(_, args)| args);
                            if let Some(typed) = self.run_outline_control(args) {
                                rest.extend(typed);
                            } else {
                                // (Board) The reader gave its question up: this command and what follows it wait
                                // as they are ([`cut_at`], `Self::resume`)
                                rest.push(OutputOp::Command(command));
                                rest.extend(output);
                                return rest;
                            }
                        }
                        "normal" if args.trim().eq_ignore_ascii_case("next") => {
                            self.modes.pass_next = true;
                        }
                        "normal" => self.normal(),
                        "surround" => {
                            if let Some(once) = surround_once(args) {
                                self.translator.arm_surround(&once);
                                self.modes.once_armed_at = Some(self.translator.history_len());
                            } else {
                                self.modes.wrap_each = surround_each(args);
                                if self.modes.wrap_each.is_none() {
                                    self.translator.disarm_surround();
                                }
                            }
                        }
                        "set_config" => self.set_config(args),
                        // Nothing to resume or give back: the dictionary is read where it lies
                        "resume" | "deleted" => {}
                        engine_control::COMMAND if args.ends_with("unload") => {}
                        _ => rest.push(OutputOp::Command(command)),
                    }
                }
                other => rest.push(other),
            }
        }
        rest
    }

    /// `{PLOVER:set_config:'start_attached':True,...}`: the options of a session.
    fn set_config(&mut self, args: &str) {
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
    }

    /// An outline written: in the theory's notation, or in the layout's own keys.
    fn written(
        &self,
        keys: Keys,
        strokes: &[u32],
        parts: &[Vec<u32>],
        groups: &[(Vec<u32>, Vec<Vec<u32>>)],
    ) -> String {
        if keys {
            self.notation.layout().render_strokes(strokes)
        } else {
            self.notation
                .written(strokes, parts, groups, self.translator.dictionary())
        }
    }

    fn outline_text(
        &self,
        verb: Verb,
        keys: Keys,
        followed: &Followed,
        groups: &[(Vec<u32>, Vec<Vec<u32>>)],
    ) -> String {
        let notation = self.written(keys, &followed.strokes, &followed.parts, groups);
        if verb == Verb::Explain {
            explanation(&notation, &followed.entries)
        } else {
            notation
        }
    }

    fn begin_outline(&mut self, verb: Verb, keys: Keys, stroke: u32) -> Vec<OutputOp> {
        let mut shadow = self.translator.shadow();
        if let Some(followed) = self.translator.follow_stroke(&mut shadow, stroke) {
            let groups: Vec<_> = self.groups_on(&mut shadow).into_iter().collect();
            let text = self.outline_text(verb, keys, &followed, &groups);
            let output = self.translator.type_text(&text);
            self.modes.outline = Mode::Following(Box::new(Following {
                verb,
                keys,
                shadow,
                typed: text,
                groups,
            }));
            return output;
        }
        // In the modal form the mode's own controls and undo run, as in raw mode
        if self.modes.outline_each.is_some()
            && runs_in_raw_mode(self.translator.explain(stroke).as_deref())
        {
            return self.translator.stroke(stroke);
        }
        let notation = self.written(keys, &[stroke], &[], &[]);
        let text = if verb == Verb::Explain {
            explanation(&notation, &[self.translator.explain(stroke)])
        } else {
            notation
        };
        self.translator.type_text(&text)
    }

    fn groups_on(&mut self, shadow: &mut History) -> Option<(Vec<u32>, Vec<Vec<u32>>)> {
        if self.notation.is_plain() {
            return None;
        }
        self.translator.on_shadow(shadow, |t| t.read_groups())
    }

    fn follow_outline(&mut self, mut following: Box<Following>, stroke: u32) -> Vec<OutputOp> {
        // A stroke with the join key always continues the outline (lyk's `07-lyk-outline-join` mod)
        let continues = self.translator.reader().joins(stroke);
        let grown = self
            .translator
            .follow_stroke(&mut following.shadow, stroke)
            .filter(|followed| followed.grew || continues);
        match grown {
            Some(followed) if self.translator.last_typed_is(&following.typed) => {
                following
                    .groups
                    .extend(self.groups_on(&mut following.shadow));
                let text =
                    self.outline_text(following.verb, following.keys, &followed, &following.groups);
                let output = self.translator.retype_text(&text);
                following.typed = text;
                self.modes.outline = Mode::Following(following);
                output
            }
            // The modal form: the stroke that starts the next word starts its outline
            _ => match self.modes.outline_each {
                Some((verb, keys)) => self.begin_outline(verb, keys, stroke),
                None => self.translator.stroke(stroke),
            },
        }
    }

    /// A stroke in raw mode: its own notation is typed as a word. Only the mode's own controls and undo run.
    fn raw_stroke(&mut self, keys: Keys, stroke: u32) -> Vec<OutputOp> {
        self.modes.outline = Mode::Raw(keys);
        if runs_in_raw_mode(self.translator.explain(stroke).as_deref()) {
            // The shadow takes it too, so an undo takes back what the last stroke resolved to
            if let Some(shadow) = &mut self.modes.raw_shadow {
                self.translator.on_shadow(shadow, |t| {
                    let _ = t.stroke(stroke);
                });
            }
            return self.translator.stroke(stroke);
        }
        let text = self.written(keys, &[stroke], &[], &[]);
        self.translator.type_text(&text)
    }

    /// What an `{:outline:...}` command types. (Board) `None`: the reader gave up the question the command asks
    /// (how the last reading split its keys); nothing was changed, and the command is run again later.
    fn run_outline_control(&mut self, args: &str) -> Option<Vec<OutputOp>> {
        let mut parts = args.split(':').map(str::trim);
        let verb = match parts.next() {
            Some("last") => Verb::Last,
            Some("next") => Verb::Next,
            Some("explain") => Verb::Explain,
            Some("raw") => Verb::Raw,
            _ => return Some(Vec::new()),
        };
        let (mut keys, mut each) = (false, false);
        for flag in parts {
            keys |= flag == "keys";
            each |= flag == "each";
        }
        match verb {
            // The modal form only switches on: `{:normal}` or Escape is the way out
            Verb::Next | Verb::Explain if each => {
                if self.modes.outline_each != Some((verb, keys)) {
                    self.modes.outline_each = Some((verb, keys));
                    self.modes.raw_shadow = None;
                    self.modes.outline = Mode::Armed(verb, keys);
                }
                if self.modes.wrap_each.take().is_some() {
                    self.translator.disarm_surround();
                }
            }
            Verb::Next | Verb::Explain => {
                self.modes.outline_each = None;
                self.modes.outline = Mode::Armed(verb, keys);
            }
            // The same stroke ends raw mode; the other style switches to it
            Verb::Raw => {
                self.modes.outline_each = None;
                self.modes.outline = match self.modes.outline {
                    Mode::Raw(on) if on == keys => Mode::Off,
                    _ => Mode::Raw(keys),
                };
                self.modes.raw_shadow = match self.modes.outline {
                    Mode::Raw(_) => self
                        .modes
                        .raw_shadow
                        .take()
                        .or_else(|| Some(self.translator.shadow())),
                    _ => None,
                };
            }
            Verb::Last => {
                let strokes = self.translator.last_outline();
                if !strokes.is_empty() {
                    let groups: Vec<_> = self.translator.read_groups().into_iter().collect();
                    // (Board) Out of time on the way: nothing is typed of half an answer
                    if self.translator.reader().gave_up() {
                        return None;
                    }
                    let text = self.written(keys, &strokes, &[], &groups);
                    return Some(self.translator.type_text(&text));
                }
            }
        }
        Some(Vec::new())
    }
}

/// (Board) Where `output`, as [`Engine::stroke`] gave it, holds a command that was not run because the reader gave up
/// the question it asks ([`Reader::gave_up`]: how the last reading split its keys, which `{:outline:last}` writes).
/// Everything from that command on is as the translator made it, nothing of it run: [`Engine::resume`] runs it. (An
/// outline command that ran is never in the output.)
pub fn cut_at(output: &[OutputOp]) -> Option<usize> {
    output.iter().position(|op| {
        matches!(op, OutputOp::Command(command)
            if command
                .split(':')
                .next()
                .is_some_and(|name| name.trim().eq_ignore_ascii_case("outline_control")))
    })
}

/// `{:outline:explain}`'s text: `NOTATION -> ENTRY ENTRY`, braces escaped so an entry is typed as it is written.
fn explanation(notation: &str, entries: &[Option<String>]) -> String {
    let shown: Vec<String> = entries
        .iter()
        .map(|entry| {
            entry.as_ref().map_or_else(
                || "(none)".to_string(),
                |text| text.replace('{', "\\{").replace('}', "\\}"),
            )
        })
        .collect();
    format!("{notation} -> {}", shown.join(" "))
}

fn runs_in_raw_mode(entry: Option<&str>) -> bool {
    let Some(text) = entry else {
        return false;
    };
    let text = text.to_ascii_lowercase();
    let text = text.trim();
    let modal_outline = text.contains("{:outline:") && text.contains(":each}");
    modal_outline
        || text.starts_with("=undo")
        || text.starts_with("=redo")
        || [
            "{:outline:raw",
            "{:normal",
            "{:surround:each:",
            "{:undo",
            "{:redo",
            // What only changes what is seen, or where the keys go
            "{:overlay:",
            "{:tape:",
            "{:keyboard:",
            "{:lookup",
            "{plover:lookup",
            "{:engine:",
            "{:board:",
        ]
        .iter()
        .any(|control| text.contains(control))
}

/// keymux's `config_pairs`: `'start_attached':True,'space_placement':'After Output'`.
fn config_pairs(args: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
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
