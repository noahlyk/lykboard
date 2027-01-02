//! `{:add_translation}` and `{:lookup}` on the board alone (no keymux, which opens its own window for them): there is
//! no screen, so the brain types a short prompt into the focused field and takes it back.
//!
//! **Add**: `outline? ` then the strokes of the new entry, shown in the layout's keys (`*` takes the last one back;
//! `*` with none cancels). A stroke that types a new line, or the add stroke again, moves on to `text? `, where the
//! strokes (and anything typed by hand) make the translation; `*` takes a stroke back, and with nothing left goes back
//! to the outline. The same confirm saves it into the dictionary overlay (keymux pulls it into `00-user.json`), the
//! prompt is erased. An empty translation cancels.
//!
//! **Lookup**: `lookup? ` then the word, confirmed the same way; the line goes on `lookup? word = OUTLINE, OUTLINE `
//! (the shortest first; the word stays where it is, so nothing is taken back and typed again before the answer) and the
//! next stroke erases it (`*`, the confirm or the lookup stroke only erase it; any other
//! stroke then does what it always does).
//!
//! **Typed by hand**: while the word (or the translation) is being written the F723 makes the steno keys plain QWERTY
//! keys (`link::flags::TEXT_ENTRY`): what they type reaches the prompt as hand typing ([`Prompt::by_hand`]), Enter
//! confirms ([`Prompt::enter`]; the board keeps the key) and Esc cancels; the keys are steno again once the prompt
//! has moved on.
//!
//! **Cancel**: Escape erases and ends it, at once, whatever is still being read or searched
//! ([`crate::steno::Brain::keys`]). A focus change or click ends it without erasing (the caret is elsewhere).
//!
//! This module holds what is on screen and the state machine; [`crate::steno::Brain`] translates the strokes and
//! reports what they made.

use alloc::string::String;
use alloc::vec::Vec;
use steno_engine::layout::Layout;
use steno_engine::translate::{History, OutputOp};

/// Longest outline an entry can have (the overlay's records).
pub const MAX_STROKES: usize = steno_protocol::dict::MAX_STROKES;
/// Longest text or word taken, in bytes.
pub const MAX_TEXT: usize = 200;
/// Outlines shown for a looked up word.
pub const SHOWN: usize = 4;

/// Which window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Add,
    Lookup,
}

/// Where the prompt is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Striking the outline (add only)
    Outline,
    /// Writing the translation, or the word to look up
    Text,
    /// The word is being searched
    Searching,
    /// The answer is on screen until the next stroke
    Result,
}

/// What a stroke in the prompt meant, as the brain found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Struck {
    /// The undo stroke
    Undo,
    /// A new line, or the prompt's own stroke again
    Confirm,
    /// Any other stroke: in [`Stage::Text`], what it typed
    Other(Vec<OutputOp>),
}

/// What the brain does next.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// Stay, typing these
    Stay(Vec<OutputOp>),
    /// The prompt is over, typing these
    Close(Vec<OutputOp>),
    /// Over: save the entry, after typing these
    Save(Vec<OutputOp>, Vec<u32>, String),
    /// Search for the word, typing these meanwhile
    Search(Vec<OutputOp>, String),
    /// The result was erased (these); the stroke is then read as usual
    Again(Vec<OutputOp>),
}

pub struct Prompt {
    kind: Kind,
    stage: Stage,
    /// What the prompt has put on screen
    shown: String,
    strokes: Vec<u32>,
    text: String,
    /// The translator's history for the text's strokes
    pub history: History,
}

impl Prompt {
    /// A new prompt, and what it types first. `history`: an empty one for the text's strokes.
    pub fn open(kind: Kind, history: History) -> (Self, Vec<OutputOp>) {
        let mut p = Self {
            kind,
            stage: if kind == Kind::Add {
                Stage::Outline
            } else {
                Stage::Text
            },
            shown: String::new(),
            strokes: Vec::new(),
            text: String::new(),
            history,
        };
        let ops = p.draw();
        (p, ops)
    }

    pub const fn kind(&self) -> Kind {
        self.kind
    }

    pub const fn stage(&self) -> Stage {
        self.stage
    }

    /// Whether the translation (or word) has anything in it.
    pub const fn has_text(&self) -> bool {
        !self.text.is_empty()
    }

    /// Nothing of it is on screen.
    pub const fn is_blank(&self) -> bool {
        self.shown.is_empty()
    }

    /// The word (or translation) so far, as it will be confirmed.
    pub fn word(&self) -> &str {
        self.text.trim()
    }

    /// The line the prompt stands for now.
    fn line(&self) -> String {
        let mut line = String::from(match (self.stage, self.kind) {
            (Stage::Outline, _) => "outline? ",
            (_, Kind::Add) => "text? ",
            (_, Kind::Lookup) => "lookup? ",
        });
        if self.stage == Stage::Outline {
            line.push_str(&ascii(&Layout::lyk().render_strokes(&self.strokes)));
        } else {
            line.push_str(&self.text);
        }
        line
    }

    /// The ops that turn what is on screen into `to`.
    fn show(&mut self, to: String) -> Vec<OutputOp> {
        let keep: usize = self
            .shown
            .chars()
            .zip(to.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        let back = self.shown[keep..].chars().count();
        let mut ops = Vec::new();
        if back > 0 {
            ops.push(OutputOp::Backspaces(back));
        }
        if keep < to.len() {
            ops.push(OutputOp::Text(String::from(&to[keep..])));
        }
        self.shown = to;
        ops
    }

    fn draw(&mut self) -> Vec<OutputOp> {
        let line = self.line();
        self.show(line)
    }

    /// Take everything off the screen.
    pub fn erase(&mut self) -> Vec<OutputOp> {
        self.show(String::new())
    }

    /// A stroke (`bits`) in the prompt, meaning `struck`.
    pub fn stroke(&mut self, bits: u32, struck: Struck) -> Next {
        match (self.stage, struck) {
            (Stage::Result, struck) => {
                let ops = self.erase();
                if matches!(struck, Struck::Other(_)) {
                    Next::Again(ops)
                } else {
                    Next::Close(ops)
                }
            }
            (Stage::Outline, Struck::Undo) => {
                if self.strokes.pop().is_none() {
                    return Next::Close(self.erase());
                }
                Next::Stay(self.draw())
            }
            (Stage::Outline, Struck::Confirm) => {
                if self.strokes.is_empty() {
                    return Next::Stay(Vec::new());
                }
                self.stage = Stage::Text;
                Next::Stay(self.draw())
            }
            (Stage::Outline, Struck::Other(_)) => {
                if self.strokes.len() < MAX_STROKES {
                    self.strokes.push(bits);
                }
                Next::Stay(self.draw())
            }
            (Stage::Text, Struck::Confirm) => self.confirm(),
            (Stage::Text, Struck::Undo) if self.text.is_empty() => {
                if self.kind == Kind::Lookup {
                    return Next::Close(self.erase());
                }
                self.stage = Stage::Outline;
                Next::Stay(self.draw())
            }
            // Undo with text left is read as its ops (above), and while searching nothing is taken
            (Stage::Searching, _) | (Stage::Text, Struck::Undo) => Next::Stay(Vec::new()),
            (Stage::Text, Struck::Other(ops)) => self.typed(ops),
        }
    }

    /// What a stroke typed, into the text; a new line in it confirms.
    pub fn typed(&mut self, ops: Vec<OutputOp>) -> Next {
        for op in ops {
            match op {
                OutputOp::Backspaces(n) => {
                    for _ in 0..n {
                        self.text.pop();
                    }
                }
                OutputOp::Text(t) => {
                    let (before, newline) =
                        t.split_once('\n').map_or((&*t, false), |(b, _)| (b, true));
                    if self.text.len() + before.len() <= MAX_TEXT {
                        self.text.push_str(before);
                    }
                    if newline {
                        return self.confirm();
                    }
                }
                OutputOp::Combo(_) | OutputOp::Command(_) => {}
            }
        }
        Next::Stay(self.draw())
    }

    /// Enter on the board while the text is typed by hand (the board kept the key, `link::keys::CONFIRM`): it confirms
    /// as a new line does. Anywhere else it does nothing.
    pub fn enter(&mut self) -> Next {
        if self.stage == Stage::Text {
            self.confirm()
        } else {
            Next::Stay(Vec::new())
        }
    }

    fn confirm(&mut self) -> Next {
        let text = String::from(self.word());
        match self.kind {
            _ if text.is_empty() => Next::Close(self.erase()),
            Kind::Add => {
                let ops = self.erase();
                Next::Save(ops, core::mem::take(&mut self.strokes), text)
            }
            Kind::Lookup => {
                self.stage = Stage::Searching;
                Next::Search(self.draw(), text)
            }
        }
    }

    /// The looked up word's outlines, written.
    pub fn answer(&mut self, word: &str, outlines: &[String]) -> Vec<OutputOp> {
        self.stage = Stage::Result;
        let mut line = String::from("lookup? ");
        line.push_str(word);
        line.push_str(" = ");
        if outlines.is_empty() {
            line.push('?');
        } else {
            line.push_str(&ascii(&outlines.join(", ")));
        }
        line.push(' ');
        self.show(line)
    }

    /// A Backspace by hand went into the prompt itself, no word being left (a board that lets it through): written again.
    pub fn mend(&mut self) -> Vec<OutputOp> {
        if self.stage == Stage::Text && self.text.is_empty() {
            self.draw()
        } else {
            Vec::new()
        }
    }

    /// Text typed by hand reached the screen (a Backspace takes one off). The text stage takes it. A letter that comes
    /// while the word is searched (the next key, pressed before Enter was up) is no part of the word, but it is on
    /// screen after it: the answer or the erasing takes it back. Elsewhere the caret's text is no longer the prompt's,
    /// so it ends without erasing (`false`). So does a Backspace with nothing of the prompt left: it was the application's.
    pub fn by_hand(&mut self, c: char) -> bool {
        let text = self.stage == Stage::Text;
        if !text && self.stage != Stage::Searching {
            return false;
        }
        if c == steno_protocol::link::keys::BACKSPACE {
            if self.shown.pop().is_none() {
                return false;
            }
            if text {
                self.text.pop();
            }
        } else {
            self.shown.push(c);
            if text && self.text.len() + c.len_utf8() <= MAX_TEXT {
                self.text.push(c);
            }
        }
        true
    }
}

/// The prompt is taken back by counting characters, so it types only what every host types as one: ASCII.
fn ascii(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_ascii() { c } else { '?' })
        .collect()
}
