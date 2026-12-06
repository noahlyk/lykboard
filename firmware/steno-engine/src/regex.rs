//! The regular expressions the formatter and the orthography need, on `regex-automata` (which runs without `std`).
//!
//! keymux uses `regex` for its fixed patterns and `fancy_regex` for the orthography and for `{=pattern/...}`; both
//! read the patterns as Python does for these uses (Unicode `\w`, `\s`, `\d`). `regex-automata`'s syntax is the
//! `regex` crate's, so the fixed patterns behave the same. What `fancy_regex` adds, look-around and
//! back-references, is not here: the one orthography rule with a look-behind is written out by hand
//! (`orthography.rs`), and a `{=pattern/...}` using them fails to compile and never matches (keymux would honour it).

use alloc::vec::Vec;
use regex_automata::meta;
use regex_automata::util::captures::Captures;

/// A compiled pattern.
#[derive(Clone, Debug)]
pub struct Regex(meta::Regex);

impl Regex {
    /// Compile `pattern`; `None` when it is not a valid pattern (or uses look-around).
    pub fn new(pattern: &str) -> Option<Self> {
        meta::Regex::new(pattern).ok().map(Self)
    }

    /// Every match, left to right, as byte ranges.
    pub fn find_iter<'h>(&'h self, text: &'h str) -> impl Iterator<Item = &'h str> + 'h {
        self.0.find_iter(text).map(move |m| &text[m.range()])
    }

    /// The first match's byte range.
    pub fn find(&self, text: &str) -> Option<core::ops::Range<usize>> {
        self.0.find(text).map(|m| m.range())
    }

    /// The groups of the first match (`None` for a group that did not take part), group 0 the whole match.
    pub fn captures<'h>(&self, text: &'h str) -> Option<Vec<Option<&'h str>>> {
        let mut caps: Captures = self.0.create_captures();
        self.0.captures(text, &mut caps);
        if !caps.is_match() {
            return None;
        }
        Some(
            (0..caps.group_len())
                .map(|i| caps.get_group(i).map(|span| &text[span.range()]))
                .collect(),
        )
    }
}

/// A pattern compiled on first use and kept: what `OnceLock<Regex>` is in keymux.
pub struct Lazy {
    pattern: &'static str,
    cell: once_cell::race::OnceBox<Regex>,
}

impl Lazy {
    pub const fn new(pattern: &'static str) -> Self {
        Self {
            pattern,
            cell: once_cell::race::OnceBox::new(),
        }
    }

    /// The compiled pattern. The patterns given to `Lazy` are fixed and tested, so they compile.
    pub fn get(&self) -> &Regex {
        self.cell.get_or_init(|| {
            alloc::boxed::Box::new(
                Regex::new(self.pattern).unwrap_or_else(|| panic!("pattern {}", self.pattern)),
            )
        })
    }
}
