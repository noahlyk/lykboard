//! Ported from `keymux/src/steno/notation.rs` (without its file loading and keyboard-diagram groups): the brain
//! writes outlines with it (`{:outline:...}`), the packer reads dictionary keys spelled in it.
//!
//! Theory notation: how keymux writes strokes for people, and reads them back, when the
//! theory says so.
//!
//! keymux writes strokes in Plover's notation (`TPHAEPL`, `2R-R8`). A theory may ship, beside
//! its dictionaries, a file called [`FILE_NAME`] that gives key groups a short spelling of
//! their own: `TPH` written `N`, `-PL` written `M`, so `TPHAEPL` reads `NAEM`. keymux never
//! knows any theory's groups: they are only the file's data. With no file, everything is
//! Plover's notation exactly as before.
//!
//! The file (JSON; unknown fields are ignored):
//!
//! ```json
//! {
//!   "number": "letters",
//!   "left":  {"TPH": "N", "TP": "F", "TPHR": "FL"},
//!   "right": {"PB": "N", "PL": "M"},
//!   "outlines": {"TPHR-R": "NR-R"}
//! }
//! ```
//!
//! - `number`: `"letters"` writes a stroke with the number key as `#` and letters (`#TR-RL`);
//!   `"digits"`, the default, keeps Plover's digits (`2R-R8`) for a stroke that can have them.
//! - `left` and `right`: a set of one hand's keys (the right hand's without its `-`) and the
//!   letters it is written as. An entry whose keys are not keys of that hand, whose spelling is
//!   not ASCII letters, or holds a vowel key's letter, is dropped with a warning; so is a second
//!   entry with a spelling already taken (spellings must read back one way).
//! - `outlines`: a whole outline (as a dictionary key) and how to write it, ahead of the table.
//!   Kept only if it reads back as the same strokes.
//! - `agree` and `spelled` make the file strict: only a known split is written grouped, any other
//!   stroke a key each, unless `"unknown": "table"` says to write those by the table too (see the
//!   README's *Theory notation*).
//!
//! Writing a stroke ([`Notation::render_stroke`]): extra keys, then `#` (unless digits are kept
//! and the stroke can be written with them, when it is Plover's whole), then the left hand, the
//! vowels and star as they are, a `-` when there is no vowel or star and the right hand has keys,
//! then the right hand. A hand is written in tokens: take the lowest key left, the table's
//! largest set of keys that starts at it, is all down and is contiguous among the keys still to
//! write (no such key between its lowest and highest key that is not part of it), write its
//! spelling, and carry on; a key no entry covers is written as its own letter. So with `SR`
//! written `V`, `SR` is `V` but `STR` stays `STR`.
//!
//! Reading ([`Notation::parse_stroke`]): text that is exactly Plover's notation of what it
//! parses to is Plover's; otherwise the short form (extra keys and `#` anywhere, the hands split
//! at the first vowel, star or `-`, each hand read greedily, longest spelling first, from the
//! table's spellings and that hand's own letters); otherwise Plover's notation read leniently.
//! So both `TPHAEPL` and `NAEM` read as the same stroke.
//!
//! A [`Split`] says how a stroke's hands divide into groups when something knows better than the
//! table: an `outlines` entry (each of its strokes split as its short form reads), or a plugin
//! that read the word and reported its sound groups ([`Notation::render_strokes_split`];
//! precedence: `outlines` entry > report > table). The overlay draws a stroke's groups fused on
//! its keyboard ([`Notation::diagram_groups`]), a compound entry as the entries its spelling is
//! made of (`TPHR`, `FL`, as `TP` `F` and `HR` `L`).

use crate::layout::Layout;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

/// keymux logs what it drops from a notation file; here it is dropped quietly.
macro_rules! warn {
    ($($t:tt)*) => {{
        let _ = || {
            let _ = ::core::format_args!($($t)*);
        };
    }};
}

/// The name of a theory's notation file, beside its dictionaries. Hidden, so it is never read
/// as a dictionary.
pub const FILE_NAME: &str = ".keymux-notation.json";

/// How a stroke with the number key is written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NumberStyle {
    /// Plover's digits (`2R-R8`) for a stroke that can be written with them
    #[default]
    Digits,
    /// The number key and letters (`#TR-RL`)
    Letters,
}

/// One piece of a written stroke: its text and the stroke keys it stands for (`0` for the `-`
/// that only marks where the hands part). Joined, the texts are the written stroke.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub text: String,
    pub keys: u32,
}

/// A theory's notation file, read against one layout.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Table {
    number: NumberStyle,
    /// (keys, spelling) of each hand, in file order
    left: Vec<(u32, String)>,
    right: Vec<(u32, String)>,
    /// What each hand's text is read with: the spellings and the hand's own key letters,
    /// longest first
    left_tokens: Vec<(String, u32)>,
    right_tokens: Vec<(String, u32)>,
    /// Whole outlines written their own way, and the way back
    outlines: BTreeMap<Vec<u32>, String>,
    by_short: BTreeMap<String, Vec<u32>>,
    /// The vowel keys' entries (`AOEU` written `Ī`), and what the vowel part of a written stroke
    /// is read with: their spellings, their ASCII spellings, each middle key's letter and `-`
    middle: Vec<(u32, String)>,
    middle_tokens: Vec<(String, u32)>,
    /// Plain spellings read as input for a symbol (`SH` for `Š`), never written
    ascii: Vec<(String, String)>,
    /// The outlines whose split the theory knows and that its table writes as they split, by
    /// [`outline_hash`]: with `strict`, only these and the `outlines` entries are written with
    /// key groups; any other stroke is written a key each
    agree: BTreeSet<u64>,
    /// The file lists the outlines whose split it knows (`agree`): a group of keys is written as
    /// one only where the split is known. Without it, the table writes every stroke
    strict: bool,
    /// The theory's dictionary keys are spelled in this notation (`"spelled": "keys"`): a key that
    /// is not Plover's notation is read with the table, and is how that outline is written
    spelled: bool,
    /// `"unknown": "table"`: with `strict`, a stroke whose split nothing knows is still written
    /// (and drawn) with the table's groups, not a key each; known splits keep winning
    group_unknown: bool,
    /// A stroke whose outline is written with another spelling of its vowel chord's entry (the
    /// file's `ascii` for that entry, such as `Ʊ` for `Ü`): the stroke and the chord, the
    /// spelling, and whether a one-stroke outline gave it (those win). See
    /// [`Notation::vowel_spellings_of`].
    vowel_spellings: BTreeMap<(u32, u32), (String, bool)>,
}

/// A stable hash of an outline's strokes, to look it up in [`Table::agree`].
fn outline_hash(strokes: &[u32]) -> u64 {
    // FNV-1a over the strokes' bytes: the same for the same strokes in every process
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &stroke in strokes {
        for byte in stroke.to_le_bytes() {
            h = (h ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
        h = (h ^ 0xff).wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// How one stroke's hands split into key groups, each written as one piece.
///
/// The sets of two keys or more that go together (each within one hand). Every key of a hand in
/// no group is written alone. A stroke written by the table alone has no `Split`: the table
/// decides.
pub type Split = Vec<u32>;

/// How a stroke's keys are grouped when it is written: as a split says (an empty split: every key
/// on its own), or by the table.
#[derive(Clone, Copy)]
enum Mode<'a> {
    Split(&'a [u32]),
    Table,
}

/// Outlines and how the theory writes them.
pub type Outlines = Vec<(Vec<u32>, String)>;
/// `(stroke, vowel chord)` and the other spelling of the chord there.
pub type Vowels = Vec<((u32, u32), String)>;

/// What the theory knows about outlines that is kept outside the table: on the brain, in the packed dictionary
/// (`dict::PackedDict`), so a theory's thousands of spellings cost no memory.
pub trait Spellings {
    /// The theory's own way of writing this exact outline.
    fn spelled(&self, _: &[u32]) -> Option<String> {
        None
    }
    /// Another spelling of a stroke's vowel chord (`BƱK` for `AO`'s `Ü`).
    fn vowel(&self, _: u32, _: u32) -> Option<String> {
        None
    }
    /// Whether the theory knows this outline's split to be the table's (`agree`).
    fn agrees(&self, _: &[u32]) -> bool {
        false
    }
}

/// Nothing beyond the table.
impl Spellings for () {}

/// How a layer writes and reads strokes: its [`Layout`] and, when the theory ships one, its
/// notation file. Cheap to clone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notation {
    layout: Layout,
    table: Option<Arc<Table>>,
}

impl From<Layout> for Notation {
    fn from(layout: Layout) -> Self {
        Self::plain(layout)
    }
}

impl Notation {
    /// Plover's notation in `layout`, what keymux writes with no notation file.
    #[must_use]
    pub const fn plain(layout: Layout) -> Self {
        Self {
            layout,
            table: None,
        }
    }

    /// Whether the theory's dictionary keys are spelled in this notation (see [`Self::for_keys_in`]).
    #[must_use]
    pub fn spells_keys(&self) -> bool {
        self.table.as_ref().is_some_and(|table| table.spelled)
    }

    /// Learns how a dictionary's keys spell their outlines: each key that is not Plover's notation
    /// and reads back as an outline is that outline's way of writing (kept like an `outlines`
    /// entry; its groups are read from it when asked). Returns how many.
    pub fn learn_keys(&mut self, json: &str) -> usize {
        let mut found: Vec<(Vec<u32>, String)> = Vec::new();
        let entries: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(json.trim_start_matches('\u{feff}')).unwrap_or_default();
        for key in entries.keys() {
            if self
                .layout
                .parse_strokes(key)
                .is_some_and(|strokes| self.layout.render_strokes(&strokes) == *key)
            {
                continue;
            }
            if let Some(strokes) = self.parse_strokes(key) {
                found.push((strokes, key.clone()));
            }
        }
        // With `"unknown": "table"`, a key that is just the table's writing of its outline needs
        // no entry: the outline is written and drawn so anyway
        if self.table.as_ref().is_some_and(|table| table.group_unknown) {
            found.retain(|(strokes, key)| {
                strokes
                    .iter()
                    .map(|&bits| {
                        self.pieces(bits, Mode::Table)
                            .into_iter()
                            .map(|piece| piece.text)
                            .collect::<String>()
                    })
                    .collect::<Vec<_>>()
                    .join("/")
                    != *key
            });
        }
        let count = found.len();
        let Some(table) = self.table.as_mut() else {
            return 0;
        };
        let table = Arc::make_mut(table);
        for (strokes, key) in &found {
            table
                .outlines
                .entry(strokes.clone())
                .or_insert_with(|| key.clone());
        }
        let spellings = self.vowel_spellings_of(&found);
        self.keep_vowel_spellings(spellings);
        count
    }

    /// The strokes of `outlines` (strokes and how they are written) whose vowel chord is written
    /// with another spelling of its entry (the file's `ascii` for a middle entry, such as `Ʊ` for
    /// `Ü`): each stroke and chord, the spelling, and whether the outline is one stroke. A theory
    /// writes one chord two ways when it stands for two sounds (lyk's `AO`, `KÜL` and `BƱK`), and
    /// a stroke drawn from its groups ([`Self::pieces`]) keeps that spelling.
    fn vowel_spellings_of(
        &self,
        outlines: &[(Vec<u32>, String)],
    ) -> Vec<((u32, u32), String, bool)> {
        let Some(table) = &self.table else {
            return Vec::new();
        };
        let others: Vec<(&str, &str)> = table
            .ascii
            .iter()
            .filter(|(symbol, _)| table.middle.iter().any(|(_, spelling)| spelling == symbol))
            .map(|(symbol, other)| (symbol.as_str(), other.as_str()))
            .collect();
        let mut out = Vec::new();
        if others.is_empty() {
            return out;
        }
        for (strokes, written) in outlines {
            if !others.iter().any(|(_, other)| written.contains(other)) {
                continue;
            }
            let parts: Vec<&str> = written.split('/').collect();
            if parts.len() != strokes.len() {
                continue;
            }
            for (&bits, part) in strokes.iter().zip(parts) {
                let Some(groups) = self.written_groups(part) else {
                    continue;
                };
                let pieces = self.pieces(bits, Mode::Split(&groups));
                for (symbol, other) in &others {
                    let Some(chord) = pieces.iter().find(|p| p.text == *symbol).map(|p| p.keys)
                    else {
                        continue;
                    };
                    let respelled: String = pieces
                        .iter()
                        .map(|p| {
                            if p.keys == chord {
                                *other
                            } else {
                                p.text.as_str()
                            }
                        })
                        .collect();
                    if respelled == part {
                        out.push(((bits, chord), (*other).to_string(), strokes.len() == 1));
                    }
                }
            }
        }
        out
    }

    /// Keep what [`Self::vowel_spellings_of`] found: the first for each stroke and chord, a
    /// one-stroke outline's over a longer one's.
    fn keep_vowel_spellings(&mut self, spellings: Vec<((u32, u32), String, bool)>) {
        if spellings.is_empty() {
            return;
        }
        let Some(table) = self.table.as_mut() else {
            return;
        };
        let table = Arc::make_mut(table);
        for (key, spelling, one_stroke) in spellings {
            match table.vowel_spellings.get(&key) {
                Some((_, true)) => {}
                Some((_, false)) if !one_stroke => {}
                _ => {
                    table.vowel_spellings.insert(key, (spelling, one_stroke));
                }
            }
        }
    }

    /// The notation a file's text gives. Entries that cannot be used are dropped with a
    /// warning; only text that is not a JSON object at all is an error.
    ///
    /// # Errors
    /// When `text` is not a JSON object.
    pub fn from_json(layout: Layout, text: &str) -> Result<Self, String> {
        let value: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let object = value
            .as_object()
            .ok_or_else(|| "not a JSON object".to_string())?;
        let mut table = Table {
            number: match object.get("number").and_then(serde_json::Value::as_str) {
                Some("letters") => NumberStyle::Letters,
                Some("digits") | None => NumberStyle::Digits,
                Some(other) => {
                    warn!(
                        "steno notation: number {other:?} is not \"letters\" or \"digits\"; digits it is"
                    );
                    NumberStyle::Digits
                }
            },
            ..Table::default()
        };
        table.ascii = object
            .get("ascii")
            .and_then(serde_json::Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(symbol, text)| {
                let text = text.as_str()?.to_uppercase();
                (!text.is_empty()).then(|| (symbol.to_uppercase(), text))
            })
            .collect();
        table.middle = middle_entries(&layout, object.get("middle"));
        table.middle_tokens = middle_tokens(&layout, &table.middle, &table.ascii);
        let middle_chars: Vec<char> = table
            .middle_tokens
            .iter()
            .flat_map(|(text, _)| text.chars())
            .collect();
        table.left = hand_entries(&layout, object.get("left"), Hand::Left, &middle_chars);
        table.right = hand_entries(&layout, object.get("right"), Hand::Right, &middle_chars);
        table.left_tokens = tokens(&layout, &table.left, Hand::Left, &table.ascii);
        table.right_tokens = tokens(&layout, &table.right, Hand::Right, &table.ascii);
        // (board) The packed file keeps its strictness without its `agree` list
        table.strict = object.get("strict").and_then(serde_json::Value::as_bool) == Some(true);
        if object.get("spelled").and_then(serde_json::Value::as_str) == Some("keys") {
            // The keys spell every known split; any other outline is written a key each
            table.spelled = true;
            table.strict = true;
        }
        match object.get("unknown").and_then(serde_json::Value::as_str) {
            Some("table") => table.group_unknown = true,
            Some("keys") | None => {}
            Some(other) => {
                warn!("steno notation: unknown {other:?} is not \"table\" or \"keys\"; keys it is");
            }
        }
        if let Some(agree) = object.get("agree").and_then(serde_json::Value::as_array) {
            table.strict = true;
            table.agree = agree
                .iter()
                .filter_map(|raw| layout.parse_strokes(raw.as_str()?))
                .map(|strokes| outline_hash(&strokes))
                .collect();
        }
        let mut notation = Self {
            layout,
            table: Some(Arc::new(table)),
        };
        // Outlines are checked by reading them back with the table, so they come last
        let outlines = object
            .get("outlines")
            .and_then(serde_json::Value::as_object);
        let mut kept = Vec::new();
        for (raw, short) in outlines.into_iter().flatten() {
            let Some(short) = short.as_str() else {
                warn!("steno notation: outline {raw:?} is not written as text; dropped");
                continue;
            };
            let Some(strokes) = notation.layout.parse_strokes(raw) else {
                warn!("steno notation: outline {raw:?} is not stroke notation; dropped");
                continue;
            };
            if notation.parse_strokes(short).as_ref() != Some(&strokes) {
                warn!(
                    "steno notation: outline {raw:?} written {short:?} does not read back as {raw:?}; dropped"
                );
                continue;
            }
            // Its groups are read from its short form when asked (`outline_split`)
            kept.push((strokes, short.to_string()));
        }
        if let Some(table) = notation.table.as_mut().and_then(Arc::get_mut) {
            for (strokes, short) in &kept {
                table.by_short.insert(short.clone(), strokes.clone());
                table.outlines.insert(strokes.clone(), short.clone());
            }
        }
        let spellings = notation.vowel_spellings_of(&kept);
        notation.keep_vowel_spellings(spellings);
        notation.check_round_trips();
        Ok(notation)
    }

    /// The layout strokes are made of.
    #[must_use]
    pub const fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Whether this is Plover's notation alone, with no notation file.
    #[must_use]
    pub const fn is_plain(&self) -> bool {
        self.table.is_none()
    }

    /// One stroke, written in pieces (see [`Piece`]), as [`Self::render_stroke`] writes it.
    #[must_use]
    pub fn render_stroke_pieces(&self, bits: u32) -> Vec<Piece> {
        self.outline_split(&[bits]).map_or_else(
            || self.render_stroke_pieces_split(bits, None),
            |split| self.pieces(bits, Mode::Split(&split[0])),
        )
    }

    /// One stroke, written in pieces with its keys grouped as `split` says (see [`Split`]). With
    /// no split, a file that lists the outlines whose split it knows (`agree`) writes every key on
    /// its own, unless it says `"unknown": "table"`; one that does not writes the table's groups. A group that is not all down in
    /// `bits`, or holds keys of two parts of the keyboard, is not used.
    #[must_use]
    pub fn render_stroke_pieces_split(&self, bits: u32, split: Option<&[u32]>) -> Vec<Piece> {
        match (split, self.table.as_ref()) {
            (Some(split), _) => self.pieces(bits, Mode::Split(split)),
            (None, Some(table)) if table.strict && !table.group_unknown => {
                self.pieces(bits, Mode::Split(&[]))
            }
            (None, _) => self.pieces(bits, Mode::Table),
        }
    }

    /// One stroke in pieces: the extra keys, `#` (or Plover's digits), the left hand, the vowel
    /// part (a vowel entry's spelling for its keys, then the other middle keys as they are), a `-`
    /// when nothing else parts the hands, the right hand. `mode` says how keys are grouped.
    fn pieces(&self, bits: u32, mode: Mode) -> Vec<Piece> {
        self.pieces_with(bits, mode, &())
    }

    fn pieces_with(&self, bits: u32, mode: Mode, ext: &dyn Spellings) -> Vec<Piece> {
        let layout = &self.layout;
        // keymux gives Plover's notation a piece a key; only the joined text is read here
        let plover = || {
            vec![Piece {
                text: layout.render_stroke(bits),
                keys: bits,
            }]
        };
        let Some(table) = &self.table else {
            return plover();
        };
        let number_slot = layout.number_slot();
        let number = bits & (1 << number_slot) != 0;
        if number && table.number == NumberStyle::Digits && layout.can_be_digits(bits) {
            return plover();
        }
        let mut out = Vec::new();
        let extra_start = layout.extra_start();
        for (i, key) in layout.extra_keys().iter().enumerate() {
            let bit = 1 << (extra_start + i);
            if bits & bit != 0 {
                out.push(Piece {
                    text: key.to_string(),
                    keys: bit,
                });
            }
        }
        if number {
            out.push(Piece {
                text: self.char_of(number_slot).to_string(),
                keys: 1 << number_slot,
            });
        }
        let left_end = layout.left_end();
        let right_start = layout.right_start();
        let mask = |range: core::ops::Range<usize>| range.fold(0u32, |m, slot| m | (1 << slot));
        let middle_mask = mask(left_end..right_start);
        let middle = bits & middle_mask;
        let right = bits & mask(right_start..number_slot);
        let left = bits & mask(0..left_end);
        let hand = |keys: u32, entries: &[(u32, String)], out: &mut Vec<Piece>| match mode {
            Mode::Split(groups) => self.split_hand(keys, groups, entries, out),
            Mode::Table => self.cluster(keys, entries, out),
        };
        hand(left, &table.left, &mut out);
        // The vowel chord written as one: the group the split has, or the table's entry for
        // exactly the vowel keys its entries use
        let chord = match mode {
            Mode::Split(groups) => groups
                .iter()
                .copied()
                .find(|&g| g != 0 && g & !middle == 0 && g & !middle_mask == 0),
            Mode::Table => {
                let used = table.middle.iter().fold(0, |m, (keys, _)| m | keys);
                Some(middle & used).filter(|&keys| keys != 0)
            }
        };
        let mut rest = middle;
        if let Some((keys, spelling)) =
            chord.and_then(|chord| table.middle.iter().find(|(keys, _)| *keys == chord))
        {
            // Grouped as its outline is written: the spelling that outline gave the chord
            let respelled = matches!(mode, Mode::Split(_))
                .then(|| {
                    table
                        .vowel_spellings
                        .get(&(bits, *keys))
                        .map(|(text, _)| text.clone())
                        .or_else(|| ext.vowel(bits, *keys))
                })
                .flatten();
            out.push(Piece {
                text: respelled.unwrap_or_else(|| spelling.clone()),
                keys: *keys,
            });
            rest &= !keys;
        }
        for slot in left_end..right_start {
            if rest & (1 << slot) != 0 {
                out.push(Piece {
                    text: self.char_of(slot).to_string(),
                    keys: 1 << slot,
                });
            }
        }
        if middle == 0 && right != 0 {
            out.push(Piece {
                text: "-".to_string(),
                keys: 0,
            });
        }
        hand(right, &table.right, &mut out);
        out
    }

    /// One stroke, written out: grouped where its split is known (the one-stroke outline's
    /// own), else as [`Self::render_stroke_pieces_split`] writes it with no split.
    #[must_use]
    pub fn render_stroke(&self, bits: u32) -> String {
        if self.table.is_none() {
            return self.layout.render_stroke(bits);
        }
        self.render_stroke_pieces(bits)
            .into_iter()
            .map(|piece| piece.text)
            .collect()
    }

    /// An outline, its strokes separated by `/`: the file's own way of writing this exact
    /// outline if it has one, otherwise each stroke grouped as the outline's known split says
    /// ([`Self::outline_split`]), otherwise each with no split.
    #[must_use]
    pub fn render_strokes(&self, strokes: &[u32]) -> String {
        let Some(table) = &self.table else {
            return self.layout.render_strokes(strokes);
        };
        if let Some(short) = table.outlines.get(strokes) {
            return short.clone();
        }
        self.render_strokes_pieces(strokes)
            .unwrap_or_default()
            .iter()
            .map(|pieces| pieces.iter().map(|p| p.text.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("/")
    }

    /// An outline's strokes in pieces, as [`Self::render_strokes`] writes them; `None` for an
    /// outline the file writes its own way as a whole, or with no notation file.
    #[must_use]
    pub fn render_strokes_pieces(&self, strokes: &[u32]) -> Option<Vec<Vec<Piece>>> {
        let table = self.table.as_ref()?;
        if table.outlines.contains_key(strokes) {
            return None;
        }
        let split = self.outline_split(strokes);
        Some(
            strokes
                .iter()
                .enumerate()
                .map(|(i, &bits)| {
                    split.as_ref().map_or_else(
                        || self.render_stroke_pieces_split(bits, None),
                        |split| self.pieces(bits, Mode::Split(&split[i])),
                    )
                })
                .collect(),
        )
    }

    /// The file's own way of writing this exact outline, if it has one.
    #[must_use]
    pub fn outline_override(&self, strokes: &[u32]) -> Option<&str> {
        self.table
            .as_ref()?
            .outlines
            .get(strokes)
            .map(String::as_str)
    }

    /// An outline written for people when something says how its strokes split (see [`Split`]):
    /// the file's own way of writing this exact outline first, then `split` (one per stroke,
    /// such as a plugin reports for a word it read), then [`Self::render_strokes`]. **Precedence:
    /// `outlines` entry > `split` > known split (`agree`) > none.**
    #[must_use]
    pub fn render_strokes_split(&self, strokes: &[u32], split: Option<&[Split]>) -> String {
        let split = split.filter(|split| split.len() == strokes.len());
        match (&self.table, split) {
            (Some(table), Some(split)) if !table.outlines.contains_key(strokes) => strokes
                .iter()
                .zip(split)
                .map(|(&bits, groups)| {
                    self.pieces(bits, Mode::Split(groups))
                        .into_iter()
                        .map(|piece| piece.text)
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("/"),
            _ => self.render_strokes(strokes),
        }
    }

    /// How each stroke of this exact outline splits when the file knows: its `outlines` entry
    /// (each stroke as its short form reads), or, for an outline in its `agree` list, the table's
    /// groups. `None` when nothing is known.
    #[must_use]
    pub fn outline_split(&self, strokes: &[u32]) -> Option<Vec<Split>> {
        let table = self.table.as_ref()?;
        // An `outlines` entry, or a key that spells its outline (see `learn_keys`): its groups,
        // read from its short form
        if let Some(short) = table.outlines.get(strokes) {
            let groups = short
                .split('/')
                .map(|part| self.written_groups(part))
                .collect::<Option<Vec<Split>>>();
            if let Some(groups) = groups.filter(|g| g.len() == strokes.len()) {
                return Some(groups);
            }
        }
        (table.strict && !strokes.is_empty() && table.agree.contains(&outline_hash(strokes)))
            .then(|| strokes.iter().map(|&bits| self.table_split(bits)).collect())
    }

    /// Whether the file lists the outlines whose split it knows, so that any other stroke is
    /// written a key each (see `agree`).
    #[must_use]
    pub fn is_strict(&self) -> bool {
        self.table.as_ref().is_some_and(|table| table.strict)
    }

    /// The key groups the table writes one stroke with: each piece of two keys or more.
    #[must_use]
    pub fn table_split(&self, bits: u32) -> Split {
        self.pieces(bits, Mode::Table)
            .into_iter()
            .filter(|piece| piece.keys.count_ones() > 1)
            .map(|piece| piece.keys)
            .collect()
    }

    /// An outline as the outline commands type it (keymux's `render_display` over `preview::splits_of`): the
    /// theory's own way of writing this exact outline, else each stroke grouped by what is known, in order of
    /// precedence: its own entry's split, the split the solver reported (`groups`), the `agree` list, none. An
    /// outline of several translations (`parts`) not known whole is written a translation at a time.
    pub fn written(
        &self,
        strokes: &[u32],
        parts: &[Vec<u32>],
        groups: &[(Vec<u32>, Vec<Vec<u32>>)],
        ext: &dyn Spellings,
    ) -> String {
        if self.table.is_none() {
            return self.layout.render_strokes(strokes);
        }
        if let Some(short) = self.own_spelling(strokes, ext) {
            return short;
        }
        let known = |outline: &[u32]| -> Vec<Option<Split>> {
            let reported = groups
                .iter()
                .rev()
                .find(|(read, groups)| read == outline && groups.len() == outline.len())
                .map(|(_, groups)| groups.clone());
            reported
                .or_else(|| {
                    self.outline_split(outline).or_else(|| {
                        ext.agrees(outline)
                            .then(|| outline.iter().map(|&bits| self.table_split(bits)).collect())
                    })
                })
                .map_or_else(
                    || vec![None; outline.len()],
                    |split| split.into_iter().map(Some).collect(),
                )
        };
        let mut splits = known(strokes);
        if parts.len() >= 2 && splits.iter().all(Option::is_none) && parts.concat() == strokes {
            splits = parts.iter().flat_map(|part| known(part)).collect();
        }
        strokes
            .iter()
            .zip(&splits)
            .map(|(&bits, split)| {
                let strict = self
                    .table
                    .as_ref()
                    .is_some_and(|t| t.strict && !t.group_unknown);
                let mode = match split {
                    Some(split) => Mode::Split(split),
                    None if strict => Mode::Split(&[]),
                    None => Mode::Table,
                };
                self.pieces_with(bits, mode, ext)
                    .into_iter()
                    .map(|piece| piece.text)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("/")
    }

    /// The theory's own way of writing this exact outline, from the file or from outside it.
    fn own_spelling(&self, strokes: &[u32], ext: &dyn Spellings) -> Option<String> {
        self.outline_override(strokes)
            .map(String::from)
            .or_else(|| ext.spelled(strokes))
    }

    /// What a packer keeps outside the table: every outline written its own way and every vowel spelling.
    pub fn exceptions(&self) -> (Outlines, Vowels) {
        let Some(table) = &self.table else {
            return Default::default();
        };
        (
            table
                .outlines
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            table
                .vowel_spellings
                .iter()
                .map(|(k, (v, _))| (*k, v.clone()))
                .collect(),
        )
    }

    /// Read one stroke, Plover's notation or the short form; `None` for anything else and for a
    /// stroke with no keys.
    #[must_use]
    pub fn parse_stroke(&self, text: &str) -> Option<u32> {
        self.parse_bits(text).filter(|&bits| bits != 0)
    }

    /// Read an outline, strokes separated by `/` (a leading `/` is the empty stroke that marks a
    /// word boundary, as [`Layout::parse_strokes`] has it). A whole outline the file writes its
    /// own way is read back first.
    #[must_use]
    pub fn parse_strokes(&self, text: &str) -> Option<Vec<u32>> {
        let Some(table) = &self.table else {
            return self.layout.parse_strokes(text);
        };
        if let Some(strokes) = table.by_short.get(text) {
            return Some(strokes.clone());
        }
        let parts: Vec<&str> = text.split('/').collect();
        let mut strokes = Vec::with_capacity(parts.len());
        for (i, part) in parts.iter().enumerate() {
            if part.is_empty() {
                if i == 0 && parts.len() > 1 {
                    strokes.push(0);
                    continue;
                }
                return None;
            }
            strokes.push(self.parse_bits(part)?);
        }
        Some(strokes)
    }

    /// Like [`Self::parse_strokes`], for what people type: spaces around a slash are not part
    /// of a stroke.
    #[must_use]
    pub fn parse_strokes_trimmed(&self, text: &str) -> Option<Vec<u32>> {
        self.parse_strokes(&text.split('/').map(str::trim).collect::<Vec<_>>().join("/"))
    }

    /// One stroke's keys, `0` for a lone `-`.
    fn parse_bits(&self, text: &str) -> Option<u32> {
        let raw = self.layout.parse_stroke_bits(text);
        let Some(table) = &self.table else {
            return raw;
        };
        if let Some(bits) = raw {
            if self.layout.render_stroke(bits) == text {
                return Some(bits);
            }
        }
        self.parse_short(table, text, None).or(raw)
    }

    /// The key groups one stroke's written text splits its hands into (see [`Split`]): none for
    /// text that is exactly Plover's notation (every key its own letter), else the short form's
    /// pieces of two keys or more. `None` when it reads as neither.
    fn written_groups(&self, text: &str) -> Option<Split> {
        let table = self.table.as_ref()?;
        if let Some(bits) = self.layout.parse_stroke_bits(text) {
            if self.layout.render_stroke(bits) == text {
                return Some(Vec::new());
            }
        }
        let mut groups = Vec::new();
        self.parse_short(table, text, Some(&mut groups))?;
        Some(groups)
    }

    /// The short form: extra keys and `#` anywhere, the left hand up to the first vowel, star or
    /// `-`, those as they are, then the right hand.
    fn parse_short(
        &self,
        table: &Table,
        text: &str,
        mut groups: Option<&mut Vec<u32>>,
    ) -> Option<u32> {
        let layout = &self.layout;
        let extra_start = layout.extra_start();
        let number_slot = layout.number_slot();
        let mut bits = 0u32;
        let mut rest = String::with_capacity(text.len());
        for ch in text.chars() {
            if let Some(i) = layout.extra_keys().iter().position(|&k| k == ch) {
                let bit = 1 << (extra_start + i);
                if bits & bit != 0 {
                    return None;
                }
                bits |= bit;
            } else if ch == self.char_of(number_slot) {
                if bits & (1 << number_slot) != 0 {
                    return None;
                }
                bits |= 1 << number_slot;
            } else {
                rest.push(ch);
            }
        }
        // The vowel part: every character of a middle token (a vowel key, the star, `-`, a vowel
        // entry's spelling or its ASCII spelling)
        let is_middle = |ch: char| {
            table
                .middle_tokens
                .iter()
                .any(|(text, _)| text.contains(ch))
        };
        let start = rest.find(is_middle).unwrap_or(rest.len());
        let end = rest[start..]
            .find(|ch: char| !is_middle(ch))
            .map_or(rest.len(), |i| start + i);
        bits |= read_hand(&rest[..start], &table.left_tokens, groups.as_deref_mut())?;
        // Its tokens in any order, each key once and one `-` at most: `Ī*` and `*Ī` alike
        let mut text = &rest[start..end];
        let mut middle = 0u32;
        let mut dashed = false;
        while !text.is_empty() {
            let (token, keys) = table
                .middle_tokens
                .iter()
                .find(|(token, _)| text.starts_with(token.as_str()))?;
            if *keys == 0 {
                if dashed {
                    return None;
                }
                dashed = true;
            } else if middle & keys != 0 {
                return None;
            }
            middle |= keys;
            if keys.count_ones() > 1 {
                if let Some(groups) = groups.as_deref_mut() {
                    groups.push(*keys);
                }
            }
            text = &text[token.len()..];
        }
        bits |= middle;
        bits |= read_hand(&rest[end..], &table.right_tokens, groups)?;
        Some(bits)
    }

    /// Write one hand's keys as tokens: at the lowest key left, the largest entry starting
    /// there that is all down and contiguous among the keys still to write (no such key lies
    /// inside its span without being part of it), else that key's own letter.
    fn cluster(&self, mut keys: u32, entries: &[(u32, String)], out: &mut Vec<Piece>) {
        while keys != 0 {
            let low = keys & keys.wrapping_neg();
            let best = entries
                .iter()
                .filter(|(chord, _)| {
                    (chord & chord.wrapping_neg()) == low && chord & !keys == 0 && {
                        // Contiguous among the keys still to write: none of them lies between
                        // the chord's lowest and highest key without being part of it
                        let high = 31 - chord.leading_zeros();
                        let span = (u32::MAX >> (31 - high)) & !(low - 1);
                        keys & span & !chord == 0
                    }
                })
                .fold(None::<&(u32, String)>, |best, entry| match best {
                    Some(b) if b.0.count_ones() >= entry.0.count_ones() => Some(b),
                    _ => Some(entry),
                });
            let (chord, text) = best.map_or_else(
                || (low, self.char_of(low.trailing_zeros() as usize).to_string()),
                |(chord, text)| (*chord, text.clone()),
            );
            out.push(Piece { text, keys: chord });
            keys &= !chord;
        }
    }

    /// Write one hand's keys as `groups` split them: from the lowest key left, the group holding
    /// it (all down, all in this hand), written as the table's spelling for exactly those keys or
    /// else as their own letters, else the key's own letter.
    fn split_hand(
        &self,
        mut keys: u32,
        groups: &[u32],
        entries: &[(u32, String)],
        out: &mut Vec<Piece>,
    ) {
        let hand = keys;
        while keys != 0 {
            let low = keys & keys.wrapping_neg();
            let group = groups
                .iter()
                .copied()
                .find(|&g| g & low != 0 && g & !keys == 0 && g & !hand == 0)
                .unwrap_or(low);
            let text = entries
                .iter()
                .find(|(chord, _)| *chord == group)
                .map_or_else(|| self.letters_of(group), |(_, text)| text.clone());
            out.push(Piece { text, keys: group });
            keys &= !group;
        }
    }

    /// Keys written as their own letters, in key order.
    fn letters_of(&self, keys: u32) -> String {
        (0..32)
            .filter(|slot| keys & (1 << slot) != 0)
            .map(|slot| self.char_of(slot))
            .collect()
    }

    fn char_of(&self, slot: usize) -> char {
        self.layout.key_at(slot).unwrap_or('?')
    }

    /// Every set of one hand's keys, written and read back, must come back as itself; a table
    /// whose spellings read back another way is reported once (it still works for the rest).
    fn check_round_trips(&self) {
        let wrong = self.round_trip_failures();
        if let Some((raw, written)) = wrong.first() {
            warn!(
                "steno notation: {} key set(s) do not read back as themselves, such as {raw} written {written}",
                wrong.len()
            );
        }
    }

    /// The sets of one hand's keys that do not read back as themselves once written: (Plover's
    /// notation, this notation).
    fn round_trip_failures(&self) -> Vec<(String, String)> {
        let layout = &self.layout;
        let mask = |range: core::ops::Range<usize>| range.fold(0u32, |m, slot| m | (1 << slot));
        let mut wrong = Vec::new();
        for hand in [Hand::Left, Hand::Right] {
            let keys = mask(hand_slots(layout, hand));
            let mut sub = keys;
            // Every non-empty subset of the hand's keys
            while sub != 0 {
                let written = self.render_stroke(sub);
                if self.parse_stroke(&written) != Some(sub) {
                    wrong.push((layout.render_stroke(sub), written));
                }
                sub = (sub - 1) & keys;
            }
        }
        wrong
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hand {
    Left,
    Right,
}

/// The slots of one hand.
const fn hand_slots(layout: &Layout, hand: Hand) -> core::ops::Range<usize> {
    match hand {
        Hand::Left => 0..layout.left_end(),
        Hand::Right => layout.right_start()..layout.number_slot(),
    }
}

/// One hand's table entries that can be used, in file order.
fn hand_entries(
    layout: &Layout,
    value: Option<&serde_json::Value>,
    hand: Hand,
    middle_chars: &[char],
) -> Vec<(u32, String)> {
    let Some(value) = value else {
        return Vec::new();
    };
    let side = if hand == Hand::Left { "left" } else { "right" };
    let Some(object) = value.as_object() else {
        warn!("steno notation: {side} is not an object; ignored");
        return Vec::new();
    };
    let mask = hand_slots(layout, hand).fold(0u32, |m, slot| m | (1 << slot));
    let middle: Vec<char> = (layout.left_end()..layout.right_start())
        .filter_map(|slot| layout.key_at(slot))
        .chain(middle_chars.iter().copied())
        .collect();
    let mut entries: Vec<(u32, String)> = Vec::new();
    for (keys, spelling) in object {
        let written = if hand == Hand::Left {
            keys.clone()
        } else {
            format!("-{keys}")
        };
        let chord = layout
            .parse_stroke(&written)
            .filter(|&bits| bits & !mask == 0);
        let Some(chord) = chord else {
            warn!("steno notation: {side} {keys:?} is not a set of {side}-hand keys; dropped");
            continue;
        };
        let Some(spelling) = spelling.as_str() else {
            warn!("steno notation: {side} {keys:?} is not written as text; dropped");
            continue;
        };
        // Letters, a capital with a mark among them (`Š`): any alphabetic character
        if spelling.is_empty() || !spelling.chars().all(char::is_alphabetic) {
            warn!("steno notation: {side} {keys:?} written {spelling:?}: not letters; dropped");
            continue;
        }
        let spelling = spelling.to_uppercase();
        if spelling.chars().any(|c| middle.contains(&c)) {
            warn!(
                "steno notation: {side} {keys:?} written {spelling:?} has a vowel key's letter, which splits the hands; dropped"
            );
            continue;
        }
        if entries.iter().any(|(_, taken)| *taken == spelling) {
            warn!(
                "steno notation: {side} {keys:?} written {spelling:?}: that spelling is taken; dropped"
            );
            continue;
        }
        if entries.iter().any(|(taken, _)| *taken == chord) {
            warn!("steno notation: {side} {keys:?} is listed twice; the first is kept");
            continue;
        }
        entries.push((chord, spelling));
    }
    entries
}

/// What one hand's text is read with: its entries' spellings, its keys' own letters, and the
/// ASCII spelling of an entry's symbol where no entry is spelled so, longest first (an entry
/// before a key letter of the same length, an ASCII spelling after both).
fn tokens(
    layout: &Layout,
    entries: &[(u32, String)],
    hand: Hand,
    ascii: &[(String, String)],
) -> Vec<(String, u32)> {
    let mut tokens: Vec<(String, u32)> = entries
        .iter()
        .map(|(chord, spelling)| (spelling.clone(), *chord))
        .chain(
            hand_slots(layout, hand)
                .filter_map(|slot| layout.key_at(slot).map(|k| (k.to_string(), 1 << slot))),
        )
        .collect();
    tokens.extend(with_ascii(entries, ascii));
    tokens.sort_by_key(|(text, _)| core::cmp::Reverse(text.chars().count()));
    tokens
}

/// The ASCII spellings of `entries`' symbols, as tokens, where no entry is spelled so.
fn with_ascii(entries: &[(u32, String)], ascii: &[(String, String)]) -> Vec<(String, u32)> {
    ascii
        .iter()
        .filter(|(_, text)| !entries.iter().any(|(_, spelling)| spelling == text))
        .filter_map(|(symbol, text)| {
            let (chord, _) = entries.iter().find(|(_, spelling)| spelling == symbol)?;
            Some((text.clone(), *chord))
        })
        .collect()
}

/// The vowel keys' entries that can be used: keys of the middle of the keyboard (between the
/// hands), written as letters, each spelling and each set of keys once.
fn middle_entries(layout: &Layout, value: Option<&serde_json::Value>) -> Vec<(u32, String)> {
    let Some(object) = value.and_then(serde_json::Value::as_object) else {
        if value.is_some() {
            warn!("steno notation: middle is not an object; ignored");
        }
        return Vec::new();
    };
    let mask = (layout.left_end()..layout.right_start()).fold(0u32, |m, slot| m | (1 << slot));
    let mut entries: Vec<(u32, String)> = Vec::new();
    for (keys, spelling) in object {
        let chord = layout
            .parse_stroke(keys)
            .filter(|&bits| bits & !mask == 0 && bits.count_ones() > 1);
        let (Some(chord), Some(spelling)) = (chord, spelling.as_str()) else {
            warn!(
                "steno notation: middle {keys:?} is not a chord of the vowel keys written as text; dropped"
            );
            continue;
        };
        let spelling = spelling.to_uppercase();
        if spelling.is_empty() || !spelling.chars().all(char::is_alphabetic) {
            warn!("steno notation: middle {keys:?} written {spelling:?}: not letters; dropped");
            continue;
        }
        if entries
            .iter()
            .any(|(taken, text)| *taken == chord || *text == spelling)
        {
            warn!("steno notation: middle {keys:?} written {spelling:?}: taken; dropped");
            continue;
        }
        entries.push((chord, spelling));
    }
    entries
}

/// What the vowel part of a written stroke is read with: the middle entries' spellings, their
/// ASCII spellings, each middle key's letter, and `-` (no keys), longest first.
fn middle_tokens(
    layout: &Layout,
    entries: &[(u32, String)],
    ascii: &[(String, String)],
) -> Vec<(String, u32)> {
    let mut tokens: Vec<(String, u32)> = entries
        .iter()
        .map(|(chord, spelling)| (spelling.clone(), *chord))
        .chain(with_ascii(entries, ascii))
        .chain(
            (layout.left_end()..layout.right_start())
                .filter_map(|slot| layout.key_at(slot).map(|k| (k.to_string(), 1 << slot))),
        )
        .chain(core::iter::once(("-".to_string(), 0)))
        .collect();
    tokens.sort_by_key(|(text, _)| core::cmp::Reverse(text.chars().count()));
    tokens
}

/// One hand's keys from its text, greedily, longest token first; `None` if some text is left
/// that no token reads.
fn read_hand(
    mut text: &str,
    tokens: &[(String, u32)],
    mut groups: Option<&mut Vec<u32>>,
) -> Option<u32> {
    let mut bits = 0;
    while !text.is_empty() {
        let (token, keys) = tokens
            .iter()
            .find(|(token, _)| text.starts_with(token.as_str()))?;
        bits |= keys;
        if keys.count_ones() > 1 {
            if let Some(groups) = groups.as_deref_mut() {
                groups.push(*keys);
            }
        }
        text = &text[token.len()..];
    }
    Some(bits)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for a theory's table (the shape lyk's has).
    const TABLE: &str = r#"{
        "left": {"TPH": "N", "TP": "F", "HR": "L", "PH": "M", "TK": "D", "PW": "B",
                 "TKPW": "G", "SR": "V", "KP": "X", "SKWR": "J", "STKPW": "Z", "KWR": "Y",
                 "TPHR": "FL", "PHR": "PL"},
        "right": {"PB": "N", "PL": "M", "BG": "K", "FP": "CH", "RB": "SH", "PBLG": "J",
                  "PBG": "NG"}
    }"#;

    fn table(text: &str) -> Notation {
        Notation::from_json(Layout { extra: vec!['+'] }, text).unwrap()
    }

    fn plain() -> Notation {
        Notation::plain(Layout { extra: vec!['+'] })
    }

    fn raw(notation: &Notation, text: &str) -> u32 {
        notation.layout().parse_stroke(text).unwrap()
    }

    fn written(notation: &Notation, text: &str) -> String {
        notation.render_stroke(raw(notation, text))
    }

    #[test]
    fn key_groups_are_written_with_their_short_spelling() {
        let n = table(TABLE);
        assert_eq!(written(&n, "TPHAEPL"), "NAEM");
        assert_eq!(written(&n, "TPHROUR"), "FLOUR");
        assert_eq!(written(&n, "-PB"), "-N");
        assert_eq!(written(&n, "SKWRAPBLG"), "JAJ");
        assert_eq!(written(&n, "KAT"), "KAT");
        assert_eq!(written(&n, "PHR"), "PL");
        // Extra keys come first, as ever
        assert_eq!(written(&n, "+-PBG"), "+-NG");
    }

    #[test]
    fn a_chord_is_only_used_when_no_key_still_to_write_lies_inside_it() {
        let n = table(r#"{"left": {"SR": "V"}, "right": {"RB": "SH", "PB": "N", "FRB": "FRB"}}"#);
        assert_eq!(written(&n, "STR"), "STR");
        assert_eq!(written(&n, "SR"), "V");
        assert_eq!(written(&n, "-RPB"), "-RN");
        assert_eq!(written(&n, "-RB"), "-SH");
        // A spelling that is its own keys' letters only stops a shorter one from applying
        assert_eq!(written(&n, "-FRB"), "-FRB");
        assert_eq!(n.round_trip_failures(), []);
        for text in ["STR", "-RPB", "-FRB"] {
            assert_eq!(n.parse_stroke(&written(&n, text)), Some(raw(&n, text)));
        }
    }

    #[test]
    fn without_a_compound_the_tokens_follow_their_lowest_key() {
        let n = table(r#"{"left": {"TPH": "N", "HR": "L"}}"#);
        assert_eq!(written(&n, "TPHROUR"), "NROUR");
        assert_eq!(n.parse_stroke("NROUR"), Some(raw(&n, "TPHROUR")));
    }

    #[test]
    fn a_spelling_that_reads_back_as_other_keys_is_found() {
        assert_eq!(table(TABLE).round_trip_failures(), []);
        // `HR` written `T` reads back as the key `T`
        let bad = table(r#"{"left": {"HR": "T"}}"#);
        assert!(
            bad.round_trip_failures()
                .contains(&("HR".to_string(), "T".to_string()))
        );
    }

    #[test]
    fn number_strokes_keep_digits_unless_the_file_says_letters() {
        let letters = table(r#"{"number": "letters"}"#);
        assert_eq!(written(&letters, "2R-R8"), "#TR-RL");
        assert_eq!(letters.parse_stroke("#TR-RL"), Some(raw(&letters, "2R-R8")));
        let digits = table(r#"{"left": {"TPH": "N"}}"#);
        assert_eq!(written(&digits, "2R-R8"), "2R-R8");
        assert_eq!(written(&plain(), "2R-R8"), "2R-R8");
        // A number stroke with no key that doubles as a digit is `#` and letters either way
        assert_eq!(written(&table(TABLE), "#-BG"), "#-K");
        assert_eq!(table(TABLE).parse_stroke("#-K"), Some(raw(&digits, "#-BG")));
    }

    #[test]
    fn plover_notation_stays_plover_and_the_short_form_reads_too() {
        let n = table(TABLE);
        let enemy = raw(&n, "TPHAEPL");
        assert_eq!(n.parse_stroke("TPHAEPL"), Some(enemy));
        assert_eq!(n.parse_stroke("NAEM"), Some(enemy));
        // `PL` is not how Plover writes `P-L`, so it is the short form: P H R
        assert_eq!(n.parse_stroke("PL"), Some(raw(&n, "PHR")));
        assert_eq!(n.parse_stroke("P-L"), Some(raw(&n, "P-L")));
        assert_eq!(n.parse_stroke("-N"), Some(raw(&n, "-PB")));
        assert_eq!(n.parse_stroke("FLOUR"), Some(raw(&n, "TPHROUR")));
        assert_eq!(n.parse_stroke("NAEQ"), None);
        assert_eq!(
            n.parse_strokes("/NAEM/KAT"),
            Some(vec![0, enemy, raw(&n, "KAT")])
        );
        assert_eq!(
            n.parse_strokes_trimmed("NAEM / KAT").map(|s| s.len()),
            Some(2)
        );
    }

    #[test]
    fn a_whole_outline_override_wins_and_one_that_does_not_read_back_is_dropped() {
        let n = table(
            r#"{"left": {"TPH": "N", "TPHR": "FL"},
                "outlines": {"TPHR-R": "NR-R", "KAT": "KOT", "TPHAEU/KAT": "NAEU/KAT"}}"#,
        );
        let fr = raw(&n, "TPHR-R");
        assert_eq!(n.render_strokes(&[fr]), "NR-R");
        // The stroke alone is that one-stroke outline: its own split; the table writes FL-R
        assert_eq!(n.render_stroke(fr), "NR-R");
        assert_eq!(
            n.render_stroke_pieces_split(fr, None)
                .iter()
                .map(|p| p.text.as_str())
                .collect::<String>(),
            "FL-R"
        );
        assert_eq!(n.parse_strokes("NR-R"), Some(vec![fr]));
        assert_eq!(n.render_strokes(&[raw(&n, "KAT")]), "KAT");
        assert_eq!(n.outline_override(&[raw(&n, "KAT")]), None);
        assert_eq!(
            n.outline_override(&[raw(&n, "TPHAEU"), raw(&n, "KAT")]),
            Some("NAEU/KAT")
        );
    }

    #[test]
    fn unusable_entries_are_dropped_and_the_rest_kept() {
        let n = table(
            r#"{"left": {"TPH": "N", "PB": "Q", "TK": "", "PW": "B1", "HR": "LA", "SR": "N",
                         "KP": "x"},
                "right": {"T": "", "PB": "N", "AU": "M"}, "colour": "blue"}"#,
        );
        let t = n.table.as_ref().unwrap();
        assert_eq!(
            t.left.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>(),
            ["N", "X"]
        );
        assert_eq!(
            t.right.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>(),
            ["N"]
        );
        assert!(Notation::from_json(Layout::plover(), "[1, 2]").is_err());
        assert!(Notation::from_json(Layout::plover(), "not json").is_err());
    }

    #[test]
    fn written_strokes_read_back_as_themselves() {
        let tables = [plain(), table(TABLE), table(r#"{"number": "letters"}"#)];
        // A spread of strokes over every key, extra key and number key included
        let mut state = 0x2545_f491_u32;
        for _ in 0..4000 {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let bits = state & ((1 << 24) - 1);
            if bits == 0 {
                continue;
            }
            for n in &tables {
                let text = n.render_stroke(bits);
                assert_eq!(n.parse_stroke(&text), Some(bits), "{text}");
            }
        }
    }

    #[test]
    fn with_no_table_it_is_plover_notation_exactly() {
        let n = plain();
        let layout = n.layout().clone();
        for text in ["KAT", "2R-R8", "+-D", "-PB", "#", "STKPWHRAO*EUFRPBLGTSDZ"] {
            let bits = layout.parse_stroke(text).unwrap();
            assert_eq!(n.render_stroke(bits), layout.render_stroke(bits));
            assert_eq!(n.parse_stroke(text), layout.parse_stroke(text));
            let pieces: String = n
                .render_stroke_pieces(bits)
                .into_iter()
                .map(|p| p.text)
                .collect();
            assert_eq!(pieces, layout.render_stroke(bits));
        }
        assert_eq!(n.parse_strokes("/S"), layout.parse_strokes("/S"));
        assert_eq!(n.parse_stroke("NAEM"), None);
    }

    #[test]
    fn a_reported_split_comes_after_the_outlines_entry_and_before_the_table() {
        let n = table(r#"{"left": {"TPH": "N", "HR": "L"}, "outlines": {"TPHO": "TPHO"}}"#);
        let flow = raw(&n, "TPHROE");
        assert_eq!(n.render_strokes(&[flow]), "NROE");
        // A plugin read it as F + L
        let split = vec![vec![raw(&n, "TP"), raw(&n, "HR")]];
        assert_eq!(n.render_strokes_split(&[flow], Some(&split)), "TPLOE");
        assert_eq!(
            n.parse_strokes(&n.render_strokes_split(&[flow], Some(&split))),
            Some(vec![flow])
        );
        // The outlines entry wins over a report; a report for other strokes is not used
        let no = raw(&n, "TPHO");
        assert_eq!(
            n.render_strokes_split(&[no], Some(&[vec![raw(&n, "TP")]])),
            "TPHO"
        );
        assert_eq!(n.render_strokes_split(&[flow], Some(&[])), "NROE");
        assert_eq!(n.table_split(flow), [raw(&n, "TPH")]);
        // A group not all down, or across both hands, is not used
        assert_eq!(
            n.render_strokes_split(&[flow], Some(&[vec![raw(&n, "SKWR")]])),
            "TPHROE"
        );
    }

    /// lyk's table shape with vowel marks, symbols, ASCII input and the outlines whose split it
    /// knows (`agree`).
    const MARKED: &str = r#"{
        "number": "letters",
        "left": {"TPH": "N", "TP": "F", "TPHR": "FL", "SH": "Š", "KH": "Č", "HR": "L", "PW": "B"},
        "right": {"PB": "N", "RB": "Š", "PBG": "Ŋ", "GS": "ŠN", "BGS": "X", "BG": "K"},
        "middle": {"AEU": "Ā", "AOE": "Ē", "AOEU": "Ī", "OE": "Ō", "AOU": "Ū", "AU": "Ô",
                   "AO": "Ʊ", "EU": "I", "OEU": "OI"},
        "ascii": {"Š": "SH", "Č": "CH", "Ŋ": "NG", "Ʊ": "OO"},
        "outlines": {"ORB": "ORB"},
        "agree": ["TPHRAOEUT", "WEURB", "TPHAO*EUT", "TPHAEUGS", "PWOEUL/TPHAOEUT", "AEU"]
    }"#;

    #[test]
    fn vowel_marks_and_symbols_are_written_only_where_the_split_is_known() {
        let n = table(MARKED);
        assert!(n.is_strict());
        let w = |text: &str| n.render_strokes(&n.layout().parse_strokes(text).unwrap());
        // Known: grouped, with the vowel mark and the symbols; the star after the mark
        assert_eq!(w("TPHRAOEUT"), "FLĪT");
        assert_eq!(w("WEURB"), "WIŠ");
        assert_eq!(w("TPHAO*EUT"), "NĪ*T");
        assert_eq!(w("TPHAEUGS"), "NĀŠN");
        assert_eq!(w("PWOEUL/TPHAOEUT"), "BOIL/NĪT");
        assert_eq!(w("ORB"), "ORB");
        // Not known (a brief, a stroke no entry has): raw, a key each, never the table's guess
        assert_eq!(w("TPHAEPL"), "TPHAEPL");
        assert_eq!(w("TPHRA*EUTS"), "TPHRA*EUTS");
        assert_eq!(w("#TPH-PB"), "#TPH-PB");
        // A reported split (a plugin's reading) is written grouped
        let flt = raw(&n, "TPHRAOEUT");
        let report = vec![vec![raw(&n, "TP"), raw(&n, "HR"), raw(&n, "AOEU")]];
        assert_eq!(
            n.render_strokes_split(
                &[raw(&n, "TPHRAOEUTS")],
                Some(&[vec![raw(&n, "TPHR"), raw(&n, "AOEU")]])
            ),
            "FLĪTS"
        );
        assert_eq!(n.outline_split(&[flt]).unwrap()[0].len(), 2, "FL and Ī");
        assert!(
            n.render_strokes_split(&[flt], Some(&report))
                .ends_with("ĪT")
        );
        // Both forms read back, ASCII where it reads no other keys, the star either side
        for (text, keys) in [
            ("FLĪT", "TPHRAOEUT"),
            ("TPHRAOEUT", "TPHRAOEUT"),
            ("WISH", "WEURB"),
            ("NĪ*T", "TPHAO*EUT"),
            ("N*ĪT", "TPHAO*EUT"),
            ("BOIL", "PWOEUL"),
            ("BOOK", "PWAOBG"),
            ("NĀŠN", "TPHAEUGS"),
            ("TAX", "TABGS"),
            ("ĀT", "AEUT"),
        ] {
            assert_eq!(n.parse_stroke(text), Some(raw(&n, keys)), "{text}");
        }
        assert_eq!(n.parse_stroke("NĪAT"), None, "a key twice");
        // Every stroke written reads back as itself, grouped or raw
        let mut state = 0x2545_f491_u32;
        for _ in 0..4000 {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let bits = state & ((1 << 24) - 1);
            if bits == 0 {
                continue;
            }
            for split in [None, Some(n.table_split(bits))] {
                let text: String = n
                    .render_stroke_pieces_split(bits, split.as_deref())
                    .into_iter()
                    .map(|p| p.text)
                    .collect();
                assert_eq!(n.parse_stroke(&text), Some(bits), "{text}");
            }
        }
    }

    fn spelled_theory(file: &str, words: &str) -> Notation {
        let mut n = table(file);
        n.learn_keys(words);
        n
    }

    #[test]
    fn keys_spelled_in_the_notation_are_read_and_written_as_spelled() {
        let file = r#"{"number": "letters", "left": {"TPH": "N", "TPHR": "FL"}, "right": {"RB": "Š"},
            "middle": {"AOEU": "Ī", "OU": "OU"}, "ascii": {"Š": "SH"}, "spelled": "keys"}"#;
        let n = spelled_theory(
            file,
            "{\"NĪT\": \"night\", \"FLOUR\": \"flower\", \"TPHO\": \"no\", \"NĪT/+-Š\": \"nightish\"}",
        );
        assert!(n.spells_keys());
        let layout = n.layout().clone();
        let strokes = |text: &str| layout.parse_strokes(text).unwrap();
        let night = strokes("TPHAOEUT");
        assert_eq!(n.parse_strokes("NĪT"), Some(night.clone()));
        assert_eq!(n.parse_strokes("FLOUR"), Some(strokes("TPHROUR")));
        assert_eq!(n.parse_strokes("NĪT/+-Š"), Some(strokes("TPHAOEUT/+-RB")));
        assert_eq!(n.render_strokes(&night), "NĪT");
        assert_eq!(n.render_strokes(&strokes("TPHAOEUT/+-RB")), "NĪT/+-Š");
        // No key spells `TPHO` short, nor this stroke: both are raw
        assert_eq!(n.render_strokes(&strokes("TPHO")), "TPHO");
        assert_eq!(n.render_strokes(&strokes("TPHAOEUD")), "TPHAOEUD");
        assert_eq!(
            n.outline_split(&night),
            Some(vec![vec![raw(&n, "TPH"), raw(&n, "AOEU")]])
        );
    }

    #[test]
    fn unknown_splits_are_written_by_the_table_when_the_file_says_so() {
        let mut n = spelled_theory(
            r#"{"number": "letters", "left": {"TPH": "N", "TPHR": "FL", "TK": "D"},
                "right": {"RB": "Š", "PL": "M"}, "middle": {"AOEU": "Ī"},
                "outlines": {"ORB": "ORB"}, "spelled": "keys", "unknown": "table"}"#,
            r#"{"NĪT": "night", "NRĪT": "nrite", "ORB": "orb", "NAEM": "enemy"}"#,
        );
        let layout = n.layout().clone();
        let s = |text: &str| layout.parse_stroke(text).unwrap();
        assert!(n.is_strict());
        assert_eq!(n.render_stroke(s("TPHRAOEUT")), "NRĪT");
        assert_eq!(n.render_stroke(s("ORB")), "ORB");
        assert_eq!(n.render_stroke(s("TPHAEPL")), "NAEM");
        assert_eq!(n.render_strokes(&[s("TKPWR-P"), s("+TKU")]), "DPWR-P/+DU");
        assert_eq!(n.render_stroke(s("TPHRAOEUTS")), "FLĪTS");
        // Only the keys that are not the table's writing are kept
        assert_eq!(n.exceptions().0.len(), 2, "ORB and NRĪT");
        let table = Arc::make_mut(n.table.as_mut().unwrap());
        table.group_unknown = false;
        assert_eq!(n.render_stroke(s("TPHAEPL")), "TPHAEPL");
    }

    #[test]
    fn a_vowel_chord_spelled_another_way_by_a_key_is_drawn_so() {
        let file = r#"{"number": "letters", "left": {"PW": "B"}, "right": {"-BG": "K"},
            "middle": {"AO": "Ü"}, "ascii": {"Ü": "Ʊ"}, "spelled": "keys"}"#;
        let n = spelled_theory(
            file,
            "{\"BƱK\": \"book\", \"KÜL\": \"cool\", \"BƱK/KAEUS\": \"bookcase\"}",
        );
        let layout = n.layout().clone();
        let s = |text: &str| layout.parse_stroke(text).unwrap();
        assert_eq!(n.render_stroke(s("PWAOBG")), "BƱK");
        assert_eq!(n.render_stroke(s("KAOL")), "KÜL");
        assert_eq!(
            n.render_strokes_split(&[s("PWAOBG")], Some(&[vec![s("PW"), s("AO"), s("-BG")]])),
            "BƱK"
        );
        // The brain builds its notation from the table and keeps the exceptions outside it: the same there
        struct Outside(Vec<((u32, u32), String)>);
        impl Spellings for Outside {
            fn vowel(&self, bits: u32, chord: u32) -> Option<String> {
                self.0
                    .iter()
                    .find(|(k, _)| *k == (bits, chord))
                    .map(|(_, v)| v.clone())
            }
        }
        let packed = table(file);
        let groups = [(vec![s("PWAOBG")], vec![vec![s("PW"), s("AO"), s("-BG")]])];
        assert_eq!(
            packed.written(&[s("PWAOBG")], &[], &groups, &Outside(n.exceptions().1)),
            "BƱK"
        );
    }
}
