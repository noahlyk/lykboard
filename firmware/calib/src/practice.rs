//! `stroke practice`: a tuning session the owner types through, built from their own steno.
//!
//! The prompts are the owner's own one-stroke outlines of common words (from their dictionaries), chosen so that
//! together they press every key: each word written six times in a row first (repetition shows how the keys of real
//! chords move: how deep an intended press goes, how far a held key settles, how fast it goes down and comes up, how
//! far its neighbours follow it, how far apart the keys of one chord land and let go), then two words in turn, runs of
//! four words, and runs of eight as the check. Each prompt shows the word and its outline.
//!
//! The board is in dry mode meanwhile (`steno_common::dry`: it sends nothing to the computer, so no stroke types into
//! the terminal), and the depth stream is recorded with the keys the board's key engine had down in every scan; the
//! strokes the board would have sent are made from those by the board's own chord capture (`steno_hands::capture`),
//! or by its depth-stroke engine when the steno slot has it on. A prompt counts only once every key has been up for a
//! moment ([`ARM_QUIET_US`]), so nothing of the last prompt is held against the next. Every prompt is compared with
//! what the board made: missed keys, extra keys, a stroke split in two, two merged, strokes nobody meant (phantoms).
//!
//! After each round everything recorded so far is fitted (`fit`), safely: per key the actuation goes between the
//! deepest brush of that key (99th percentile, plus a margin: a brush is the key's depth while a neighbour of it is
//! pressed in a prompt that means neither it nor anything of the prompts around) and its shallowest intended press (5th
//! percentile, less a margin), the release below the lowest a held press settled (less a margin) and otherwise as high
//! as that allows (two strokes rolled into each other come apart sooner). A key whose brushes reach its intended
//! presses has no safe actuation and is left alone (and named). Then the fitted settings are replayed on the
//! recording: a key whose change makes more errors there is put back. The depth-stroke engine, with the reach of these
//! presses, is replayed too and taken only when clearly better. What changed is applied to the board's steno slot in
//! RAM (`profile set`, `stroke set`, `stroke reach-set` do the same), with the reason, and the next round runs on it. At
//! the end the tool asks before it saves (flash), and prints what keymux's `config.ron` needs so its settings sync
//! does not put the old values back (it never edits that file). The engine's two universal constants
//! (`depthstroke::Tuning`) are fixed in the firmware: the measured chord spreads are shown, not applied.
//!
//! Keys one finger presses on the crack (`crackfit`): two rounds of them (words that have such a pair, then the pairs
//! themselves), which `--crack` runs alone, and the fit of each pair's crack assist level.
//!
//! Privacy: the prompts are dictionary outlines; the recording (depths, key states, the prompts' strokes as key bits,
//! no words) stays in `~/.cache/lykboard/practice/`, readable by the owner only, and every report is counts and depths.
//! `stroke practice-report DIR` reads a recording again (nothing is written to the board).

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::format_push_string
)]

use crate::crackfit::{self, crack_text, fit_crack, levels_list, pair_motion};
use crate::profiles::{Link, ack, read_keys};
use crate::stroke::{Counts, align, read_cfg, read_refs, write_reach};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use steno_common::crack::{self, KEYS as CRACK_KEYS, Levels, NAMES, PAIRS};
use steno_common::keytable::{KEY_IDS, NUM_KEYS, key_index};
use steno_common::profile::{KeyParams, field};
use steno_common::protocol::{Request, Target};
use steno_common::refs::Refs;
use steno_common::rt::Scaler;
use steno_common::strokecfg::{DepthStrokeCfg, MAX_REACH, MIN_REACH};
use steno_engine::layout::Layout;
use steno_hands::capture::{Capture, StenoMap};
use steno_hands::crack::Crack;
use steno_hands::depthstroke::DepthStroke;

/// The steno slot.
pub const SLOT: u8 = 2;

/// One scan of the recording: board time (microseconds, unwrapped), every key's depth, the keys the key engine had
/// down.
#[derive(Clone, Debug)]
pub struct Frame {
    pub t: u64,
    pub depth: [u16; NUM_KEYS],
    pub down: u128,
}

impl Frame {
    const fn is_down(&self, k: usize) -> bool {
        self.down >> k & 1 != 0
    }
}

/// What a prompt asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// One word written again and again: its strokes show how the keys of a real chord move.
    Repeat,
    /// Two words in turn.
    Pair,
    /// A few words one after the other.
    Phrase,
    /// A longer run of words: the check.
    Sentence,
}

impl Kind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Repeat => "one word again and again",
            Self::Pair => "two words in turn",
            Self::Phrase => "short phrases",
            Self::Sentence => "sentences",
        }
    }

    const fn code(self) -> &'static str {
        match self {
            Self::Repeat => "repeat",
            Self::Pair => "pair",
            Self::Phrase => "phrase",
            Self::Sentence => "sentence",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "repeat" | "single" | "chord" | "split" => Self::Repeat,
            "pair" => Self::Pair,
            "phrase" | "fast" => Self::Phrase,
            "sentence" => Self::Sentence,
            _ => return None,
        })
    }
}

/// A prompt: what is shown, and the strokes meant.
#[derive(Clone, Debug)]
pub struct Prompt {
    pub kind: Kind,
    pub shown: String,
    pub strokes: Vec<u32>,
}

/// One prompt as it was written: the time it was written in and the strokes meant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attempt {
    pub kind: Kind,
    pub t0: u64,
    pub t1: u64,
    pub meant: Vec<u32>,
}

// ---------------------------------------------------------------------------------------------------------------
// Prompts

fn layout() -> Layout {
    Layout::lyk()
}

/// A stroke in Plover's notation (`STKPW`, `-FRPB`, `+`, `ə`).
pub fn notation(bits: u32) -> String {
    layout().render_stroke(bits)
}

/// Common English words, most common first; their outlines come from the owner's own dictionaries (one stroke).
pub const WORDS: [&str; 155] = [
    "the", "be", "to", "of", "and", "a", "in", "that", "have", "I", "it", "for", "not", "on",
    "with", "he", "as", "you", "do", "at", "this", "but", "his", "by", "from", "they", "we", "say",
    "her", "she", "or", "an", "will", "my", "one", "all", "would", "there", "their", "what", "so",
    "up", "out", "if", "about", "who", "get", "which", "go", "me", "when", "make", "can", "like",
    "time", "no", "just", "him", "know", "take", "people", "into", "year", "your", "good", "some",
    "could", "them", "see", "other", "than", "then", "now", "look", "only", "come", "its", "over",
    "think", "also", "back", "after", "use", "two", "how", "our", "work", "first", "well", "way",
    "even", "new", "want", "because", "any", "these", "give", "day", "most", "us", "is", "was",
    "are", "has", "had", "did", "said", "very", "where", "much", "here", "thing", "things",
    "world", "hello", "test", "type", "keep", "write", "words", "days", "goes", "makes", "tests",
    "does", "days", "needs", "help", "hand", "word", "best", "last", "left", "right", "big",
    "small", "start", "stop", "run", "play", "read", "show", "call", "turn", "find", "tell", "ask",
    "feel", "try", "leave", "put", "mean", "let", "begin", "seem",
];

/// The owner's dictionaries: every `*.json` under `dir` (not in hidden folders), in name order.
pub fn dictionary_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else if Path::new(&name)
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("json"))
            {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// The one-stroke outline of each word in `words` that the dictionaries (`(file name, JSON text)`, in priority order)
/// have: the first file that has one (files of alternates last), the fewest keys in it. In the order of `words`.
pub fn word_outlines(dicts: &[(String, String)], words: &[&str]) -> Vec<(String, u32)> {
    let lay = layout();
    let mut order: Vec<&(String, String)> = dicts.iter().collect();
    order.sort_by_key(|(name, _)| name.contains("alternate"));
    let mut found: BTreeMap<&str, u32> = BTreeMap::new();
    for (_, text) in order {
        let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(text)
        else {
            continue;
        };
        let mut here: BTreeMap<&str, u32> = BTreeMap::new();
        for (outline, tr) in &map {
            let Some(tr) = tr.as_str() else { continue };
            let Some(w) = words.iter().find(|w| **w == tr) else {
                continue;
            };
            if found.contains_key(w) || outline.contains('/') {
                continue;
            }
            let Some(bits) = lay.parse_stroke(outline) else {
                continue;
            };
            let e = here.entry(w).or_insert(bits);
            if bits.count_ones() < e.count_ones() {
                *e = bits;
            }
        }
        for (w, b) in here {
            found.entry(w).or_insert(b);
        }
    }
    let mut seen = Vec::new();
    words
        .iter()
        .filter(|w| {
            let new = !seen.contains(w);
            seen.push(*w);
            new
        })
        .filter_map(|w| found.get(w).map(|&b| ((*w).to_owned(), b)))
        .collect()
}

/// A small deterministic generator (the order of the prompts changes from session to session).
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub const fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    pub const fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % if n == 0 { 1 } else { n as u64 }) as usize
    }

    fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            v.swap(i, self.below(i + 1));
        }
    }
}

/// One round of the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Round {
    /// Words, each six times in a row.
    Words,
    /// More words, each six times: together the two rounds have every key.
    MoreWords,
    /// Words with two keys of one finger, each six times.
    CrackWords,
    /// Just the two keys of one finger, each pair six times.
    CrackChords,
    /// Two words in turn, three times.
    Pairs,
    /// Four words one after the other.
    Phrases,
    /// Eight words: the check.
    Sentence,
}

/// The rounds of one session, in order.
pub const ROUNDS: [Round; 7] = [
    Round::Words,
    Round::MoreWords,
    Round::CrackWords,
    Round::CrackChords,
    Round::Pairs,
    Round::Phrases,
    Round::Sentence,
];

/// The rounds of `--crack`.
pub const CRACK_ROUNDS: [Round; 2] = [Round::CrackWords, Round::CrackChords];

impl Round {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Words => "words, each six times in a row",
            Self::MoreWords => "more words, each six times in a row",
            Self::CrackWords => "words on the crack (one finger for two keys), each six times",
            Self::CrackChords => "one finger on two keys, each pair six times",
            Self::Pairs => "two words in turn",
            Self::Phrases => "four words in a row",
            Self::Sentence => "eight words in a row (the check)",
        }
    }
}

/// Words drilled per round of repeats, times each is written.
const DRILL_WORDS: usize = 8;
const REPS: usize = 6;

/// The words to drill: common ones that together press every key of the layout, each with a few keys (a real chord),
/// then the most common others; `2 * DRILL_WORDS` at most.
pub fn drill_words(words: &[(String, u32)]) -> Vec<(String, u32)> {
    let mut left: Vec<&(String, u32)> = words.iter().collect();
    let mut out: Vec<(String, u32)> = Vec::new();
    let mut covered = 0u32;
    while out.len() < 2 * DRILL_WORDS && !left.is_empty() {
        // the most new keys (then the earliest, the most common), a word of two keys or more first
        let pick = left
            .iter()
            .enumerate()
            .max_by_key(|(i, (_, b))| {
                (
                    (b & !covered).count_ones(),
                    b.count_ones() >= 2,
                    core::cmp::Reverse(*i),
                )
            })
            .map(|(i, _)| i)
            .unwrap_or(0);
        let w = left.remove(pick);
        covered |= w.1;
        out.push(w.clone());
    }
    out
}

/// The keys the drilled words press and the steno keys they leave out, in notation.
pub fn coverage_text(words: &[(String, u32)]) -> String {
    let drill = drill_words(words);
    let got = drill.iter().fold(0, |a, w| a | w.1);
    // every bit a key of the board makes, the number bar and the extra keys too
    let map = StenoMap::LYK;
    let all = steno_keys().iter().fold(0, |a, &k| a | map.bits(k));
    let missing: Vec<String> = (0..32)
        .map(|i| 1u32 << i)
        .filter(|b| all & b != 0 && got & b == 0)
        .map(notation)
        .collect();
    format!(
        "{} words drilled from {} one-stroke outlines; keys they leave out: {}",
        drill.len(),
        words.len(),
        if missing.is_empty() {
            "none".to_owned()
        } else {
            missing.join(" ")
        }
    )
}

/// The stroke bits of a pair's two keys (the number bar: over `T`).
fn pair_bits(pair: usize) -> [u32; 2] {
    let map = StenoMap::LYK;
    let of = |id: &str| key_index(id).map_or(0, |k| map.bits(k));
    let mut keys = CRACK_KEYS.iter().filter(|k| k.0 == pair);
    let (first, second) = (keys.next(), keys.next());
    second.or(first).map_or([0; 2], |&(_, a, b)| [of(a), of(b)])
}

/// For every pair of one finger's keys the most common word whose outline has both, each word once.
pub fn crack_words(words: &[(String, u32)]) -> Vec<(String, u32)> {
    let mut out: Vec<(String, u32)> = Vec::new();
    for pair in 0..PAIRS {
        let [a, b] = pair_bits(pair);
        if let Some(w) = words
            .iter()
            .find(|w| w.1 & a != 0 && w.1 & b != 0 && !out.contains(w))
        {
            out.push(w.clone());
        }
    }
    out
}

fn word_shown(w: &str, b: u32) -> String {
    format!("{w} {}", notation(b))
}

/// The prompts of a round: the owner's own outlines of common words, written again and again (repetition shows how the
/// keys of real chords move), then in turn and in runs.
pub fn round_prompts(round: Round, words: &[(String, u32)], rng: &mut Rng) -> Vec<Prompt> {
    let drill = drill_words(words);
    if drill.is_empty() {
        return Vec::new();
    }
    let run = |rng: &mut Rng, n: usize, kind: Kind| {
        let picks: Vec<&(String, u32)> = (0..n).map(|_| &drill[rng.below(drill.len())]).collect();
        Prompt {
            kind,
            shown: picks
                .iter()
                .map(|(w, b)| word_shown(w, *b))
                .collect::<Vec<_>>()
                .join("   "),
            strokes: picks.iter().map(|(_, b)| *b).collect(),
        }
    };
    let mut out = Vec::new();
    match round {
        Round::CrackWords => {
            let mut picks = crack_words(words);
            rng.shuffle(&mut picks);
            for (w, b) in picks {
                out.push(Prompt {
                    kind: Kind::Repeat,
                    shown: format!("{}   x{REPS}", word_shown(&w, b)),
                    strokes: vec![b; REPS],
                });
            }
        }
        Round::CrackChords => {
            let mut picks: Vec<usize> = (0..PAIRS).collect();
            rng.shuffle(&mut picks);
            for pair in picks {
                let [a, b] = pair_bits(pair);
                out.push(Prompt {
                    kind: Kind::Repeat,
                    shown: format!("{}   x{REPS}", notation(a | b)),
                    strokes: vec![a | b; REPS],
                });
            }
        }
        Round::Words | Round::MoreWords => {
            let half = if round == Round::Words {
                &drill[..drill.len().min(DRILL_WORDS)]
            } else {
                &drill[drill.len().min(DRILL_WORDS)..]
            };
            let mut half: Vec<&(String, u32)> = half.iter().collect();
            rng.shuffle(&mut half);
            for (w, b) in half {
                out.push(Prompt {
                    kind: Kind::Repeat,
                    shown: format!("{}   x{REPS}", word_shown(w, *b)),
                    strokes: vec![*b; REPS],
                });
            }
        }
        Round::Pairs => {
            for _ in 0..6 {
                let a = &drill[rng.below(drill.len())];
                let mut b = &drill[rng.below(drill.len())];
                if b.1 == a.1 && drill.len() > 1 {
                    b = &drill
                        [(drill.iter().position(|x| x.1 == a.1).unwrap_or(0) + 1) % drill.len()];
                }
                out.push(Prompt {
                    kind: Kind::Pair,
                    shown: format!("{}   {}   x3", word_shown(&a.0, a.1), word_shown(&b.0, b.1)),
                    strokes: [a.1, b.1].repeat(3),
                });
            }
        }
        Round::Phrases => {
            for _ in 0..4 {
                out.push(run(rng, 4, Kind::Phrase));
            }
        }
        Round::Sentence => {
            for _ in 0..2 {
                out.push(run(rng, 8, Kind::Sentence));
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// Rules: the strokes a recording makes

/// How the strokes are made from a recording.
#[derive(Clone, Copy, Debug)]
pub enum Rule<'a> {
    /// The keys the board's engine had down (the board's own thresholds as they were).
    Board,
    /// Fixed actuation / release per key, "all keys up" ends a stroke (the steno slot without depth strokes).
    Fixed(&'a [KeyParams]),
    /// [`Self::Fixed`] with crack assist at these levels.
    Assist(&'a [KeyParams], &'a Levels),
    /// The depth-stroke engine.
    Depth(&'a DepthStrokeCfg, &'a Refs),
}

/// The strokes made (when, bits) and every key edge (when, key, down).
#[derive(Clone, Debug, Default)]
pub struct Made {
    pub strokes: Vec<(u64, u32)>,
    pub edges: Vec<(u64, usize, bool)>,
}

fn steno_keys() -> Vec<usize> {
    let map = StenoMap::LYK;
    (0..NUM_KEYS).filter(|&k| map.is_steno(k)).collect()
}

fn scalers(params: &[KeyParams]) -> Vec<Scaler> {
    params.iter().map(|p| Scaler::new(&p.to_rt())).collect()
}

/// Fixed thresholds (and crack assist) on the recorded depths: every key edge, in order.
struct Fingers {
    cfg: Vec<steno_common::rt::RtConfig>,
    sc: Vec<Scaler>,
    levels: Levels,
    crack: Crack,
    real: [bool; NUM_KEYS],
    actuation: [u16; NUM_KEYS],
}

impl Fingers {
    fn new(params: &[KeyParams], levels: &Levels) -> Self {
        Self {
            cfg: params.iter().map(KeyParams::to_rt).collect(),
            sc: scalers(params),
            levels: *levels,
            crack: Crack::new(),
            real: [false; NUM_KEYS],
            actuation: core::array::from_fn(|k| params[k].actuation),
        }
    }

    /// The keys down after this frame.
    fn step(&mut self, f: &Frame, keys: &[usize]) -> [bool; NUM_KEYS] {
        let mut depth = [0u16; NUM_KEYS];
        for &k in keys {
            depth[k] = self.sc[k].apply(f.depth[k]);
            self.real[k] = if self.real[k] {
                depth[k] > self.cfg[k].reset_point()
            } else {
                depth[k] >= self.cfg[k].actuation
            };
        }
        self.crack.step(
            &self.levels,
            &self.real,
            &depth,
            &self.actuation,
            (f.t / 1000) as u32,
        )
    }
}

fn make_fixed(
    params: &[KeyParams],
    levels: &Levels,
    frames: &[Frame],
    keys: &[usize],
    edge: &mut dyn FnMut(u64, usize, bool),
) {
    let mut fingers = Fingers::new(params, levels);
    let mut was = [false; NUM_KEYS];
    for f in frames {
        let now = fingers.step(f, keys);
        for &k in keys {
            if now[k] != was[k] {
                was[k] = now[k];
                edge(f.t, k, now[k]);
            }
        }
    }
}

/// The rule of the fixed thresholds: with crack assist when any pair has it.
pub const fn fixed<'a>(params: &'a [KeyParams], levels: &'a Levels) -> Rule<'a> {
    if crack::is_off(levels) {
        Rule::Fixed(params)
    } else {
        Rule::Assist(params, levels)
    }
}

/// The strokes `rule` makes from `frames` (one window: the capture starts with every key up).
pub fn make(rule: Rule<'_>, frames: &[Frame]) -> Made {
    let map = StenoMap::LYK;
    let keys = steno_keys();
    let mut cap = Capture::new(map);
    let mut was = [false; NUM_KEYS];
    let mut out = Made::default();
    let apply = |out: &mut Made, cap: &mut Capture, t: u64, k: usize, down: bool| {
        out.edges.push((t, k, down));
        let ms = (t / 1000) as u32;
        if down {
            cap.press_at(k, ms);
        } else if let Some(bits) = cap.release_at(k, ms) {
            out.strokes.push((t, bits));
        }
    };
    match rule {
        Rule::Board => {
            for f in frames {
                for &k in &keys {
                    let d = f.is_down(k);
                    if d != was[k] {
                        was[k] = d;
                        apply(&mut out, &mut cap, f.t, k, d);
                    }
                }
            }
        }
        Rule::Fixed(params) => {
            make_fixed(params, &crack::OFF, frames, &keys, &mut |t, k, d| {
                apply(&mut out, &mut cap, t, k, d);
            });
        }
        Rule::Assist(params, levels) => {
            make_fixed(params, levels, frames, &keys, &mut |t, k, d| {
                apply(&mut out, &mut cap, t, k, d);
            });
        }
        Rule::Depth(cfg, refs) => {
            let mut cfg = *cfg;
            cfg.enabled = true;
            let mut ds = DepthStroke::new();
            for f in frames {
                let virt = *ds.step(&cfg, refs, &map, &f.depth, f.t as u32);
                // key-ups first, as the board does
                for pass in [false, true] {
                    for &k in &keys {
                        if virt[k] != was[k] && virt[k] == pass {
                            was[k] = virt[k];
                            apply(&mut out, &mut cap, f.t, k, virt[k]);
                        }
                    }
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// Scoring

/// Errors on a set of attempts, by kind and in all.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub all: Counts,
    /// Strokes made that share no key with anything the prompt meant.
    pub phantoms: usize,
    /// (meant, exact) per kind
    pub kinds: BTreeMap<Kind, (usize, usize)>,
}

impl Tally {
    pub const fn errors(&self) -> usize {
        self.all.errors()
    }

    fn add(&mut self, c: &Counts, kind: Kind, phantoms: usize) {
        let a = &mut self.all;
        a.meant += c.meant;
        a.sent += c.sent;
        a.exact += c.exact;
        a.splits += c.splits;
        a.merges += c.merges;
        a.dropped_keys += c.dropped_keys;
        a.extra_keys += c.extra_keys;
        a.extra_strokes += c.extra_strokes;
        a.missing_strokes += c.missing_strokes;
        self.phantoms += phantoms;
        let e = self.kinds.entry(kind).or_default();
        e.0 += c.meant;
        e.1 += c.exact;
    }

    /// Exact strokes, percent of those meant.
    pub fn accuracy(&self) -> f64 {
        if self.all.meant == 0 {
            return 0.0;
        }
        100.0 * self.all.exact as f64 / self.all.meant as f64
    }
}

/// The frames of an attempt's window.
pub fn window<'f>(frames: &'f [Frame], a: &Attempt) -> &'f [Frame] {
    let lo = frames.partition_point(|f| f.t < a.t0);
    let hi = frames.partition_point(|f| f.t <= a.t1);
    &frames[lo..hi.max(lo)]
}

/// One attempt through `rule`: its counts, phantoms, and what was made.
pub fn score_attempt(rule: Rule<'_>, frames: &[Frame], a: &Attempt) -> (Counts, usize, Made) {
    let made = make(rule, window(frames, a));
    let sent: Vec<u32> = made.strokes.iter().map(|s| s.1).collect();
    let (c, _) = align(&sent, &a.meant);
    let union = a.meant.iter().fold(0, |x, y| x | y);
    let phantoms = sent.iter().filter(|&&s| s & union == 0).count();
    (c, phantoms, made)
}

pub fn score(rule: Rule<'_>, frames: &[Frame], attempts: &[Attempt]) -> Tally {
    let mut t = Tally::default();
    for a in attempts {
        let (c, p, _) = score_attempt(rule, frames, a);
        t.add(&c, a.kind, p);
    }
    t
}

/// What went wrong with a key (on one rule), summed over the attempts.
#[derive(Clone, Debug, Default)]
pub struct KeyDiag {
    /// Prompts that meant the key.
    pub meant: usize,
    /// Meant and in no stroke made: the deepest the key got each time.
    pub missed: Vec<u16>,
    /// In a stroke and not meant: the deepest it got, and whether a meant neighbour was pressed (a brush, the PCB
    /// flexing).
    pub extra: Vec<(u16, bool)>,
    /// Pressed more often than the prompt's strokes have it (let go and pressed again: a split).
    pub repressed: usize,
}

/// Whether two keys are next to each other on the board.
pub fn neighbours(a: usize, b: usize) -> bool {
    let pos = |k: usize| -> Option<(i32, i32)> {
        let id = KEY_IDS[k];
        if let Some(t) = id.strip_prefix('T') {
            let n: i32 = t.parse().ok()?;
            return Some((10, if n <= 2 { n } else { n + 10 }));
        }
        let (r, c) = id.strip_prefix('R')?.split_once('C')?;
        Some((r.parse().ok()?, c.parse().ok()?))
    };
    match (pos(a), pos(b)) {
        (Some((r1, c1)), Some((r2, c2))) => (r1 - r2).abs() + (c1 - c2).abs() == 1,
        _ => false,
    }
}

/// Of the keys that make bit `b` (`#`, `+` and `*` are on several), the one that went deepest in `w`.
fn deepest_of(w: &[Frame], keys: &[usize], b: u32) -> Option<usize> {
    let map = StenoMap::LYK;
    keys.iter()
        .copied()
        .filter(|&j| map.bits(j) == b)
        .max_by_key(|&j| w.iter().map(|f| f.depth[j]).max().unwrap_or(0))
}

/// Per key (indexed by key) what `rule` got wrong on the attempts.
pub fn diagnose(rule: Rule<'_>, frames: &[Frame], attempts: &[Attempt]) -> Vec<KeyDiag> {
    let map = StenoMap::LYK;
    let keys = steno_keys();
    let mut out = vec![KeyDiag::default(); NUM_KEYS];
    for a in attempts {
        let w = window(frames, a);
        let (_, _, made) = score_attempt(rule, frames, a);
        let meant = a.meant.iter().fold(0, |x, y| x | y);
        let got = made.strokes.iter().fold(0, |x, y| x | y.1);
        let peak = |k: usize| w.iter().map(|f| f.depth[k]).max().unwrap_or(0);
        for &k in &keys {
            let b = map.bits(k);
            if deepest_of(w, &keys, b) != Some(k) {
                continue;
            }
            if meant & b != 0 {
                out[k].meant += 1;
                if got & b == 0 {
                    out[k].missed.push(peak(k));
                }
                let presses = made
                    .edges
                    .iter()
                    .filter(|e| e.2 && map.bits(e.1) == b)
                    .count();
                let want = a.meant.iter().filter(|s| *s & b != 0).count();
                if presses > want {
                    out[k].repressed += 1;
                }
            } else if got & b != 0 {
                let near = keys
                    .iter()
                    .any(|&j| map.bits(j) & meant != 0 && neighbours(j, k) && peak(j) >= 300);
                out[k].extra.push((peak(k), near));
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// Kinematics

/// How one key moved in the drills. Depths in the key's own thresholds' units (after its dead zones, as actuation and
/// release are), times in milliseconds.
#[derive(Clone, Debug, Default)]
pub struct KeyMotion {
    /// The deepest point of each intended press.
    pub intended: Vec<u16>,
    /// How far each intended press settled while held: the lowest point between first reaching 90 % of its peak and
    /// last being there.
    pub settle: Vec<u16>,
    /// The deepest point of the key in each prompt that did not mean it (0 when it did not move): brushes, flex.
    pub brush: Vec<u16>,
    /// Going down from 20 % to 80 % of the peak, coming up from 80 % to 20 %, and the time above half of it.
    pub down_ms: Vec<f64>,
    pub up_ms: Vec<f64>,
    pub dwell_ms: Vec<f64>,
}

/// The drills' kinematics: per key, and how far apart the keys of one chord land and let go.
#[derive(Clone, Debug, Default)]
pub struct Motion {
    pub keys: Vec<KeyMotion>,
    pub onset_ms: Vec<f64>,
    pub release_ms: Vec<f64>,
}

/// A press starts past this (thousandths of travel, before the dead zones) and ends below half of it.
pub const SEG: u16 = 150;

/// The presses of one key in `w`: (first, last) frame index of each. A press ends when the key comes back below
/// `SEG / 2` or below 40 % of its deepest point (let go and pressed again without coming all the way up is two).
fn segments(w: &[Frame], k: usize) -> Vec<(usize, usize)> {
    enum S {
        Up,
        In(usize, u16),
        /// Ended part way up: a new press needs a rise of `SEG` from the lowest point since
        Rearm(u16),
    }
    let mut out = Vec::new();
    let mut st = S::Up;
    for (i, f) in w.iter().enumerate() {
        let d = f.depth[k];
        st = match st {
            S::Up if d >= SEG => S::In(i, d),
            S::Up => S::Up,
            S::In(s, peak) => {
                let peak = peak.max(d);
                if d < SEG / 2 {
                    out.push((s, i));
                    S::Up
                } else if d < peak * 2 / 5 {
                    out.push((s, i));
                    S::Rearm(d)
                } else {
                    S::In(s, peak)
                }
            }
            S::Rearm(_) if d < SEG / 2 => S::Up,
            S::Rearm(low) if d >= low + SEG => S::In(i, d),
            S::Rearm(low) => S::Rearm(low.min(d)),
        };
    }
    if let S::In(s, _) = st {
        out.push((s, w.len() - 1));
    }
    out
}

fn ms(a: u64, b: u64) -> f64 {
    b.saturating_sub(a) as f64 / 1000.0
}

pub fn motion(frames: &[Frame], attempts: &[Attempt], params: &[KeyParams]) -> Motion {
    let map = StenoMap::LYK;
    let keys = steno_keys();
    let sc = scalers(params);
    let mut m = Motion {
        keys: vec![KeyMotion::default(); NUM_KEYS],
        ..Motion::default()
    };
    let union = |a: Option<&Attempt>| a.map_or(0, |a| a.meant.iter().fold(0, |x, y| x | y));
    for (ai, a) in attempts.iter().enumerate() {
        let w = window(frames, a);
        if w.is_empty() {
            continue;
        }
        let meant = union(Some(a));
        // keys of the prompts before and after are no brushes: a hand on its way
        let around =
            union(ai.checked_sub(1).and_then(|i| attempts.get(i))) | union(attempts.get(ai + 1));
        // the keys that make the prompt's chords, the deepest of each bit
        let pressed: Vec<usize> = keys
            .iter()
            .copied()
            .filter(|&k| map.bits(k) & meant != 0 && deepest_of(w, &keys, map.bits(k)) == Some(k))
            .collect();
        for &k in &keys {
            let b = map.bits(k);
            let d = |i: usize| sc[k].apply(w[i].depth[k]);
            if meant & b == 0 {
                // A brush: a neighbour of a key being pressed, while it is pressed, and not a key of the prompts
                // around it
                let near: Vec<usize> = pressed
                    .iter()
                    .copied()
                    .filter(|&j| neighbours(j, k))
                    .collect();
                if near.is_empty() || around & b != 0 {
                    continue;
                }
                let peak = (0..w.len())
                    .filter(|&i| near.iter().any(|&j| w[i].depth[j] >= 500))
                    .map(d)
                    .max();
                if let Some(p) = peak {
                    m.keys[k].brush.push(p);
                }
                continue;
            }
            if !pressed.contains(&k) {
                continue;
            }
            let segs = segments(w, k);
            let raw_peaks: Vec<u16> = segs
                .iter()
                .map(|&(s, e)| (s..=e).map(|i| w[i].depth[k]).max().unwrap_or(0))
                .collect();
            // a press is at least half as deep as this key's usual press here: a resting finger is none
            let usual = quantile(&raw_peaks, 0.5).unwrap_or(0);
            let km = &mut m.keys[k];
            for (&(s, e), &raw_peak) in segs.iter().zip(&raw_peaks) {
                if raw_peak < (usual / 2).max(300) {
                    continue;
                }
                let peak = (s..=e).map(d).max().unwrap_or(0);
                km.intended.push(peak);
                let at = |frac: f64, from_end: bool| {
                    let line = (f64::from(raw_peak) * frac) as u16;
                    if from_end {
                        (s..=e).rev().find(|&i| w[i].depth[k] >= line)
                    } else {
                        (s..=e).find(|&i| w[i].depth[k] >= line)
                    }
                    .map(|i| w[i].t)
                };
                if let (Some(a1), Some(a2), Some(b2), Some(b1)) =
                    (at(0.2, false), at(0.8, false), at(0.8, true), at(0.2, true))
                {
                    km.down_ms.push(ms(a1, a2));
                    km.up_ms.push(ms(b2, b1));
                }
                if let (Some(h0), Some(h1)) = (at(0.5, false), at(0.5, true)) {
                    km.dwell_ms.push(ms(h0, h1));
                }
                if let (Some(h0), Some(h1)) = (at(0.9, false), at(0.9, true))
                    && let Some(low) = (s..=e)
                        .filter(|&i| w[i].t >= h0 && w[i].t <= h1)
                        .map(d)
                        .min()
                {
                    km.settle.push(low);
                }
            }
        }
        // chords: how far apart their keys land and let go (half way down), each time the chord is held
        if pressed.len() < 2 {
            continue;
        }
        let half = |k: usize, i: usize| w[i].depth[k] >= 500;
        let mut i = 0;
        while i < w.len() {
            if !pressed.iter().any(|&k| half(k, i)) {
                i += 1;
                continue;
            }
            let s = i;
            while i < w.len() && pressed.iter().any(|&k| half(k, i)) {
                i += 1;
            }
            let e = i - 1;
            let firsts: Vec<u64> = pressed
                .iter()
                .filter_map(|&k| (s..=e).find(|&j| half(k, j)).map(|j| w[j].t))
                .collect();
            let lasts: Vec<u64> = pressed
                .iter()
                .filter_map(|&k| (s..=e).rev().find(|&j| half(k, j)).map(|j| w[j].t))
                .collect();
            // only the stroke of the prompt that has all these keys: other strokes of a pair have fewer
            if firsts.len() == pressed.len()
                && a.meant
                    .iter()
                    .any(|&st| pressed.iter().all(|&k| map.bits(k) & st != 0))
            {
                let (a0, a1) = (firsts.iter().min().unwrap(), firsts.iter().max().unwrap());
                let (b0, b1) = (lasts.iter().min().unwrap(), lasts.iter().max().unwrap());
                m.onset_ms.push(ms(*a0, *a1));
                m.release_ms.push(ms(*b0, *b1));
            }
        }
    }
    m
}

/// The `p`-th quantile (0..=1), `None` for nothing.
pub fn quantile<T: Copy + PartialOrd>(v: &[T], p: f64) -> Option<T> {
    if v.is_empty() {
        return None;
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
    Some(s[(((s.len() - 1) as f64) * p).round() as usize])
}

// ---------------------------------------------------------------------------------------------------------------
// Fitting, safely

/// A key needs this many intended presses (and brushes, and settles) before its thresholds are fitted.
pub const MIN_SAMPLES: usize = 6;
/// The actuation stays this far below the shallowest intended presses (5th percentile) ...
pub const PRESS_MARGIN: u16 = 60;
/// ... and this far above the deepest brushes (99th percentile).
pub const BRUSH_MARGIN: u16 = 60;
/// The release stays this far below the lowest a held key settled.
pub const SETTLE_MARGIN: u16 = 60;
/// Actuation and release at least this far apart (the noise of a held key).
pub const GAP_MIN: u16 = 100;
const ACT_MIN: u16 = 300;
const ACT_MAX: u16 = 900;
/// A release lower than this keeps a stroke open while the next one starts (merges).
const REL_MIN: u16 = 300;
/// One fit moves a key's actuation or release by this much at most: the next round shows where it really goes.
pub const MAX_STEP: u16 = 150;
/// Smaller moves than this are not made.
const STEP_MIN: u16 = 20;

/// What the fit did with one key and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Kept(String),
    Changed(String),
    /// Its brushes reach its intended presses: no actuation separates them.
    Unsafe(String),
    /// Fitted, but more errors on the recording with it: put back.
    Reverted(String),
}

/// What the recording says the steno slot should run on.
#[derive(Clone, Debug)]
pub struct Fit {
    pub params: Vec<KeyParams>,
    /// Keys whose actuation or release changed.
    pub changed: Vec<usize>,
    pub verdicts: Vec<(usize, Verdict)>,
    pub depth: bool,
    pub reach: Option<[u8; NUM_KEYS]>,
    pub before: usize,
    pub fixed_after: usize,
    pub depth_errors: usize,
    pub meant: usize,
    /// Crack assist: the levels to run (`fixed_after` is with them) and why, per pair.
    pub crack: Levels,
    pub crack_verdicts: Vec<(usize, Verdict)>,
}

const fn round10(v: u16) -> u16 {
    v / 10 * 10
}

pub fn errors_on(rule: Rule<'_>, frames: &[Frame], attempts: &[Attempt]) -> usize {
    score(rule, frames, attempts).errors()
}

/// One key's thresholds from its kinematics, or why not.
fn key_fit(
    km: &KeyMotion,
    cur: &KeyParams,
    all_b99: Option<u16>,
) -> Result<(u16, u16, String), Verdict> {
    if km.intended.len() < MIN_SAMPLES {
        return Err(Verdict::Kept(format!(
            "{} intended presses, {MIN_SAMPLES} needed",
            km.intended.len()
        )));
    }
    let p5 = quantile(&km.intended, 0.05).unwrap_or(0);
    let b99 = if km.brush.len() >= MIN_SAMPLES {
        quantile(&km.brush, 0.99).unwrap_or(0)
    } else {
        // not seen beside its neighbours enough: the brushes of every key, else the actuation where it is or deeper
        all_b99.unwrap_or_else(|| cur.actuation.saturating_sub(BRUSH_MARGIN))
    };
    let hi = p5.saturating_sub(PRESS_MARGIN).min(ACT_MAX);
    let lo = (b99 + BRUSH_MARGIN).max(ACT_MIN);
    if hi < ACT_MIN {
        return Err(Verdict::Unsafe(format!(
            "its shallowest presses ({p5}, 5th pct) leave no actuation of {ACT_MIN} or more {PRESS_MARGIN} below them (pressed that lightly, or a calibrated bottom deeper than the key goes)"
        )));
    }
    if hi < lo {
        return Err(Verdict::Unsafe(format!(
            "deepest brushes {b99} reach its shallowest presses {p5}: no actuation separates them (a keycap rubbing, the switch, the PCB flexing under its neighbours)"
        )));
    }
    // one step at a time, and never outside the safe window
    let act = round10(u16::midpoint(lo, hi))
        .clamp(
            cur.actuation.saturating_sub(MAX_STEP),
            cur.actuation + MAX_STEP,
        )
        .clamp(lo, hi);
    // the lowest a held press went: a release above it ends a single-key stroke early (a split)
    let settle = (km.settle.len() >= MIN_SAMPLES)
        .then(|| quantile(&km.settle, 0.0))
        .flatten();
    if let Some(s) = settle
        && s < REL_MIN + SETTLE_MARGIN
    {
        return Err(Verdict::Unsafe(format!(
            "held presses sink to {s}: no release at {REL_MIN} or more stays below them (the key does not stay down: its switch or keycap, or a calibrated bottom deeper than it goes)"
        )));
    }
    let rel_cap = act.saturating_sub(GAP_MIN);
    let rel = settle
        .map_or_else(
            || act.saturating_sub(cur.actuation.saturating_sub(cur.release_point).max(GAP_MIN)),
            |s5| round10(s5.saturating_sub(SETTLE_MARGIN).min(rel_cap)),
        )
        .clamp(
            cur.release_point.saturating_sub(MAX_STEP),
            cur.release_point + MAX_STEP,
        )
        .max(REL_MIN);
    if act < rel + GAP_MIN {
        return Err(Verdict::Unsafe(format!(
            "it settles to {} while held: no room for a release {GAP_MIN} below an actuation of {act}",
            settle.unwrap_or(0)
        )));
    }
    let why = format!(
        "presses 5th pct {p5}, brushes 99th pct {b99}, held presses settled to {} at the lowest",
        settle.map_or_else(|| "? (too few holds)".to_owned(), |s| s.to_string())
    );
    Ok((act, rel, why))
}

/// Fits the steno keys' thresholds to the drills' kinematics, checks them on the recording, and compares the
/// depth-stroke engine (see the module).
pub fn fit(
    frames: &[Frame],
    attempts: &[Attempt],
    params: &[KeyParams],
    cfg: &DepthStrokeCfg,
    refs: &Refs,
) -> Fit {
    let keys = steno_keys();
    let before = errors_on(fixed(params, &cfg.crack), frames, attempts);
    let meant = attempts.iter().map(|a| a.meant.len()).sum();
    let m = motion(frames, attempts, params);
    let mut new = params.to_vec();
    let mut verdicts = Vec::new();
    let mut why = BTreeMap::new();
    let all: Vec<u16> = m
        .keys
        .iter()
        .flat_map(|k| k.brush.iter().copied())
        .collect();
    let all_b99 = (all.len() >= MIN_SAMPLES)
        .then(|| quantile(&all, 0.99))
        .flatten();
    for &k in &keys {
        match key_fit(&m.keys[k], &params[k], all_b99) {
            Ok((act, rel, w)) => {
                let cur = &params[k];
                if act.abs_diff(cur.actuation) < STEP_MIN
                    && rel.abs_diff(cur.release_point) < STEP_MIN
                {
                    verdicts.push((k, Verdict::Kept(format!("already right ({w})"))));
                    continue;
                }
                let mut p = *cur;
                p.actuation = act;
                p.release_point = rel;
                if p.validate().is_err() {
                    verdicts.push((k, Verdict::Kept("the board would refuse it".into())));
                    continue;
                }
                new[k] = p;
                why.insert(k, w);
            }
            Err(v) => verdicts.push((k, v)),
        }
    }
    // Every change checked on the recording: one that makes more errors where its key took part is put back
    for (&k, w) in &why {
        let involved: Vec<Attempt> = attempts
            .iter()
            .filter(|a| window(frames, a).iter().any(|f| f.depth[k] >= SEG))
            .cloned()
            .collect();
        let mut old = new.clone();
        old[k] = params[k];
        let (e_new, e_old) = (
            errors_on(fixed(&new, &cfg.crack), frames, &involved),
            errors_on(fixed(&old, &cfg.crack), frames, &involved),
        );
        let text = format!(
            "{} -> {} / {} -> {}: {w}; errors where it took part {e_old} -> {e_new}",
            params[k].actuation, new[k].actuation, params[k].release_point, new[k].release_point
        );
        if e_new > e_old {
            new[k] = params[k];
            verdicts.push((k, Verdict::Reverted(text)));
        } else {
            verdicts.push((k, Verdict::Changed(text)));
        }
    }
    if errors_on(fixed(&new, &cfg.crack), frames, attempts) > before {
        // together they do worse: nothing changes
        for v in &mut verdicts {
            if let (_, Verdict::Changed(t)) = v {
                v.1 = Verdict::Reverted(format!("{t}; all the changes together made more errors"));
            }
        }
        new = params.to_vec();
    }
    verdicts.sort_by_key(|v| v.0);
    let changed: Vec<usize> = keys
        .iter()
        .copied()
        .filter(|&k| new[k] != params[k])
        .collect();
    // Then the pairs of one finger, on the thresholds as they are now
    let cf = fit_crack(
        frames,
        attempts,
        &new,
        &cfg.crack,
        &motion(frames, attempts, &new),
    );
    let fixed_after = errors_on(fixed(&new, &cf.levels), frames, attempts);
    // The depth-stroke engine, with the reach of these presses where there are enough of them
    let cap: Vec<crate::stroke::CapFrame> = frames
        .iter()
        .map(|f| crate::stroke::CapFrame {
            time_us: f.t as u32,
            depth: f.depth,
        })
        .collect();
    let measured = crate::stroke::measure(&cap);
    let mut dcfg = *cfg;
    let mut reach = None;
    if measured.keys.iter().any(Option::is_some) {
        let mut r = dcfg.reach;
        for (k, v) in measured.keys.iter().enumerate() {
            if let Some((_, _, v)) = v {
                r[k] = (*v).clamp(MIN_REACH, MAX_REACH);
            }
        }
        dcfg.reach = r;
        if dcfg.validate().is_ok() {
            reach = Some(r);
        } else {
            dcfg.reach = cfg.reach;
        }
    }
    let depth_errors = errors_on(Rule::Depth(&dcfg, refs), frames, attempts);
    // Only clearly better switches: two errors and a tenth of them
    let margin = |e: usize| 2.max(e / 10);
    let depth = if cfg.enabled {
        fixed_after + margin(depth_errors) > depth_errors
    } else {
        depth_errors + margin(fixed_after) <= fixed_after
    };
    Fit {
        params: new,
        changed,
        verdicts,
        depth,
        reach,
        before,
        fixed_after,
        depth_errors,
        meant,
        crack: cf.levels,
        crack_verdicts: cf.verdicts,
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Reports

fn pct(a: usize, b: usize) -> String {
    if b == 0 {
        "-".into()
    } else {
        format!("{:.0} %", 100.0 * a as f64 / b as f64)
    }
}

pub fn tally_text(name: &str, t: &Tally) -> String {
    let c = &t.all;
    let mut s = format!(
        "  {name:<28} {} of {} strokes exact ({}); missed keys {}, extra keys {}, splits {}, merges {}, phantom strokes {}, missing strokes {}\n",
        c.exact,
        c.meant,
        pct(c.exact, c.meant),
        c.dropped_keys,
        c.extra_keys,
        c.splits,
        c.merges,
        t.phantoms,
        c.missing_strokes
    );
    let kinds: Vec<String> = t
        .kinds
        .iter()
        .map(|(k, (m, e))| format!("{} {}", k.name(), pct(*e, *m)))
        .collect();
    s.push_str(&format!("  {:<28} {}\n", "", kinds.join(", ")));
    s
}

fn list(v: &[u16]) -> String {
    let mut v = v.to_vec();
    v.sort_unstable();
    v.iter().map(u16::to_string).collect::<Vec<_>>().join(",")
}

/// The keys with something wrong, one line each.
pub fn diag_text(diag: &[KeyDiag], params: &[KeyParams]) -> String {
    let map = StenoMap::LYK;
    let mut s = String::from(
        "  key    is   meant  missed (deepest)   extra (deepest; beside a meant key)  re-pressed  act/rel\n",
    );
    let mut any = false;
    for k in steno_keys() {
        let d = &diag[k];
        if d.missed.is_empty() && d.extra.is_empty() && d.repressed == 0 {
            continue;
        }
        any = true;
        let extra: Vec<u16> = d.extra.iter().map(|e| e.0).collect();
        let near = d.extra.iter().filter(|e| e.1).count();
        s.push_str(&format!(
            "  {:<6} {:<4} {:>5}  {:>2} ({:<14})  {:>2} ({:<14}; {near:>2})       {:>4}   {}/{}\n",
            KEY_IDS[k],
            notation(map.bits(k)),
            d.meant,
            d.missed.len(),
            list(&d.missed),
            extra.len(),
            list(&extra),
            d.repressed,
            params[k].actuation,
            params[k].release_point
        ));
    }
    if !any {
        s.push_str("  (no key got anything wrong)\n");
    }
    s.push_str("  deepest: thousandths of the key's travel, before its dead zones\n");
    s
}

fn med(v: &[f64]) -> String {
    quantile(v, 0.5).map_or_else(|| "-".into(), |x| format!("{x:.0}"))
}

/// The kinematics in a few lines: per key presses, settle, brush; the chords' spreads.
pub fn motion_text(m: &Motion) -> String {
    let map = StenoMap::LYK;
    let mut s = String::from(
        "  key    is   presses  5th/50th pct  settled (lowest)  brushes 99th  down/up/held ms (median)\n",
    );
    for k in steno_keys() {
        let km = &m.keys[k];
        if km.intended.is_empty() {
            continue;
        }
        let q = |v: &[u16], p| quantile(v, p).map_or_else(|| "-".into(), |x: u16| x.to_string());
        s.push_str(&format!(
            "  {:<6} {:<4} {:>7}  {:>5}/{:<5}    {:>6}       {:>6}       {}/{}/{}\n",
            KEY_IDS[k],
            notation(map.bits(k)),
            km.intended.len(),
            q(&km.intended, 0.05),
            q(&km.intended, 0.5),
            q(&km.settle, 0.0),
            q(&km.brush, 0.99),
            med(&km.down_ms),
            med(&km.up_ms),
            med(&km.dwell_ms)
        ));
    }
    let q95 = |v: &[f64]| quantile(v, 0.95).map_or_else(|| "-".into(), |x| format!("{x:.0}"));
    s.push_str(&format!(
        "  chords ({} held): keys land within {} ms (95th pct {}), let go within {} ms (95th pct {})\n",
        m.onset_ms.len(),
        med(&m.onset_ms),
        q95(&m.onset_ms),
        med(&m.release_ms),
        q95(&m.release_ms)
    ));
    s.push_str("  depths: thousandths of travel after the key's dead zones (as actuation and release are)\n");
    s
}

pub fn fit_text(f: &Fit) -> String {
    let mut s = format!(
        "fit on {} strokes: fixed thresholds {} errors now, {} with the fitted ones; depth strokes {} errors; chosen: {}\n",
        f.meant,
        f.before,
        f.fixed_after,
        f.depth_errors,
        if f.depth {
            "depth strokes ON"
        } else {
            "fixed thresholds (depth strokes off)"
        }
    );
    for (k, v) in &f.verdicts {
        let (tag, text) = match v {
            Verdict::Changed(t) => ("changed ", t),
            Verdict::Reverted(t) => ("put back", t),
            Verdict::Unsafe(t) => ("UNSAFE  ", t),
            Verdict::Kept(t) => ("kept    ", t),
        };
        if matches!(v, Verdict::Kept(_)) && !text.starts_with("already") {
            continue;
        }
        s.push_str(&format!("  {:<6} {tag} {text}\n", KEY_IDS[*k]));
    }
    for (pair, v) in &f.crack_verdicts {
        let (tag, text) = match v {
            Verdict::Changed(t) => ("changed ", t),
            Verdict::Reverted(t) => ("off     ", t),
            Verdict::Unsafe(t) => ("UNSAFE  ", t),
            Verdict::Kept(t) => ("kept    ", t),
        };
        s.push_str(&format!("  crack {:<4} {tag} {text}\n", NAMES[*pair]));
    }
    s
}

/// What keymux's `config.ron` needs (`lykboard.slots."steno"`) for the settings now on the board, so its settings sync
/// keeps them. Printed, never written.
pub fn config_ron_text(params: &[KeyParams], changed: &[usize], cfg: &DepthStrokeCfg) -> String {
    let mut s = String::from(
        "keymux's ~/.config/keymux/config.ron, lykboard: ( slots: { \"steno\": ( ... ) } ), so its settings sync keeps these:\n  in keys: { ... } replace:\n",
    );
    for &k in changed {
        let p = &params[k];
        s.push_str(&format!(
            "                    {}: (actuation: {}, release_point: {}, rapid_trigger: {}, rt_press: {}, rt_release: {}, top_deadzone: {}, bottom_deadzone: {}),\n",
            KEY_IDS[k],
            p.actuation,
            p.release_point,
            if p.rt_auto {
                "auto"
            } else if p.rapid_trigger {
                "on"
            } else {
                "off"
            },
            p.rt_press,
            p.rt_release,
            p.top_deadzone,
            p.bottom_deadzone
        ));
    }
    s.push_str(&format!(
        "  in stroke: ( ... ): enabled: {},\n",
        cfg.enabled
    ));
    if !crack::is_off(&cfg.crack) {
        s.push_str(&format!(
            "  and in stroke: ( ... ): crack: ( {} ),\n",
            levels_list(&cfg.crack)
        ));
    }
    if cfg.enabled {
        s.push_str("  and its reach: {\n");
        for k in steno_keys() {
            s.push_str(&format!(
                "                        {}: {},\n",
                KEY_IDS[k], cfg.reach[k]
            ));
        }
        s.push_str("  },\n");
    }
    s
}

// ---------------------------------------------------------------------------------------------------------------
// The recording on disk

/// `$XDG_CACHE_HOME/lykboard/practice` (`~/.cache/lykboard/practice`).
pub fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("lykboard").join("practice")
}

/// A new folder for one session, readable by the owner only.
pub fn new_session_dir() -> Result<PathBuf, String> {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let dir = cache_dir().join(format!("{secs}"));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    private(&dir)?;
    Ok(dir)
}

fn private(p: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mode = if p.is_dir() { 0o700 } else { 0o600 };
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode))
        .map_err(|e| format!("{}: {e}", p.display()))
}

/// Writes the recording: `capture.csv` (`stream --csv` columns plus the keys down, hex), `attempts.tsv` (kind, start and
/// end in microseconds, the meant strokes as hex bits) and `params.tsv` (the settings at the start).
pub fn save(
    dir: &Path,
    frames: &[Frame],
    attempts: &[Attempt],
    params: &[KeyParams],
    cfg: &DepthStrokeCfg,
) -> Result<(), String> {
    let mut csv = String::with_capacity(frames.len() * 300);
    for (i, f) in frames.iter().enumerate() {
        let _ = write!(csv, "{i},{},2,0", f.t);
        for d in f.depth {
            let _ = write!(csv, ",{d}");
        }
        let _ = writeln!(csv, ",{:x}", f.down);
    }
    let mut att = String::new();
    for a in attempts {
        let m: Vec<String> = a.meant.iter().map(|b| format!("{b:x}")).collect();
        let _ = writeln!(
            att,
            "{}\t{}\t{}\t{}",
            a.kind.code(),
            a.t0,
            a.t1,
            m.join(",")
        );
    }
    let mut par = format!("depth\t{}\ncrack", u8::from(cfg.enabled));
    for l in cfg.crack {
        let _ = write!(par, "\t{l}");
    }
    par.push('\n');
    for (k, p) in params.iter().enumerate() {
        let _ = writeln!(
            par,
            "{}\t{}\t{}\t{}\t{}\t{}",
            KEY_IDS[k],
            p.actuation,
            p.release_point,
            p.top_deadzone,
            p.bottom_deadzone,
            u8::from(p.rapid_trigger)
        );
    }
    for (name, text) in [
        ("capture.csv", csv),
        ("attempts.tsv", att),
        ("params.tsv", par),
    ] {
        let p = dir.join(name);
        std::fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))?;
        private(&p)?;
    }
    Ok(())
}

/// A recording read back: frames, attempts, the key settings at its start, and whether depth strokes were on.
pub type Recording = (Vec<Frame>, Vec<Attempt>, Vec<KeyParams>, bool);

pub fn load(dir: &Path) -> Result<Recording, String> {
    let read = |n: &str| {
        let p = dir.join(n);
        std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))
    };
    let mut frames = Vec::new();
    for line in read("capture.csv")?.lines() {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() != 5 + NUM_KEYS {
            continue;
        }
        let mut depth = [0u16; NUM_KEYS];
        for (d, s) in depth.iter_mut().zip(&f[4..4 + NUM_KEYS]) {
            *d = s.parse().map_err(|_| "capture.csv: bad depth")?;
        }
        frames.push(Frame {
            t: f[1].parse().map_err(|_| "capture.csv: bad time")?,
            depth,
            down: u128::from_str_radix(f[4 + NUM_KEYS], 16).map_err(|_| "capture.csv: bad keys")?,
        });
    }
    let mut attempts = Vec::new();
    for line in read("attempts.tsv")?.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() != 4 {
            continue;
        }
        attempts.push(Attempt {
            kind: Kind::parse(f[0]).ok_or("attempts.tsv: bad kind")?,
            t0: f[1].parse().map_err(|_| "attempts.tsv: bad time")?,
            t1: f[2].parse().map_err(|_| "attempts.tsv: bad time")?,
            meant: f[3]
                .split(',')
                .filter(|s| !s.is_empty())
                .map(|s| u32::from_str_radix(s, 16).map_err(|_| "attempts.tsv: bad stroke"))
                .collect::<Result<_, _>>()?,
        });
    }
    let mut params = vec![KeyParams::steno(); NUM_KEYS];
    let mut depth = false;
    for line in read("params.tsv")?.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        if f.first() == Some(&"depth") {
            depth = f.get(1) == Some(&"1");
            continue;
        }
        let Some(k) = KEY_IDS.iter().position(|id| Some(id) == f.first()) else {
            continue;
        };
        let n = |i: usize| f.get(i).and_then(|s| s.parse::<u16>().ok());
        if let (Some(a), Some(r), Some(t), Some(b)) = (n(1), n(2), n(3), n(4)) {
            params[k].actuation = a;
            params[k].release_point = r;
            params[k].top_deadzone = t;
            params[k].bottom_deadzone = b;
            params[k].rapid_trigger = n(5) == Some(1);
        }
    }
    if frames.is_empty() || attempts.is_empty() {
        return Err(format!("{}: no recording in it", dir.display()));
    }
    Ok((frames, attempts, params, depth))
}

/// The crack assist levels the recording was made with (all off for one from before them).
pub fn load_crack(dir: &Path) -> Levels {
    let mut levels = crack::OFF;
    let text = std::fs::read_to_string(dir.join("params.tsv")).unwrap_or_default();
    if let Some(line) = text.lines().find(|l| l.starts_with("crack\t")) {
        for (l, v) in levels.iter_mut().zip(line.split('\t').skip(1)) {
            *l = v.parse().ok().filter(|&v| crack::valid(v)).unwrap_or(0);
        }
    }
    levels
}

/// `stroke practice-report DIR`: the recording on the settings it was made with, per key, the kinematics and what a
/// fit would change. Nothing is written to the board.
pub fn report(dir: &Path, cfg: &DepthStrokeCfg, refs: &Refs) -> Result<String, String> {
    let (frames, attempts, params, depth_on) = load(dir)?;
    let mut cfg = *cfg;
    cfg.enabled = depth_on;
    cfg.crack = load_crack(dir);
    let mut s = format!(
        "recording {}: {} prompts, {} strokes meant, {:.0} s\n",
        dir.display(),
        attempts.len(),
        attempts.iter().map(|a| a.meant.len()).sum::<usize>(),
        frames.last().map_or(0.0, |l| ms(frames[0].t, l.t) / 1000.0)
    );
    s.push_str(&tally_text(
        "the board (as it ran)",
        &score(Rule::Board, &frames, &attempts),
    ));
    s.push_str(&tally_text(
        "its thresholds (replayed)",
        &score(fixed(&params, &cfg.crack), &frames, &attempts),
    ));
    s.push_str(&tally_text(
        "with crack assist, all pairs",
        &score(
            Rule::Assist(&params, &[crackfit::DEFAULT_PERCENT; PAIRS]),
            &frames,
            &attempts,
        ),
    ));
    s.push_str(&tally_text(
        "depth strokes (replayed)",
        &score(Rule::Depth(&cfg, refs), &frames, &attempts),
    ));
    s.push_str("per key, the board as it ran:\n");
    s.push_str(&diag_text(
        &diagnose(Rule::Board, &frames, &attempts),
        &params,
    ));
    s.push_str("how the keys moved:\n");
    s.push_str(&motion_text(&motion(&frames, &attempts, &params)));
    s.push_str("the keys of one finger:\n");
    s.push_str(&crack_text(&pair_motion(&frames, &attempts, &params)));
    s.push_str(&fit_text(&fit(&frames, &attempts, &params, &cfg, refs)));
    Ok(s)
}

// ---------------------------------------------------------------------------------------------------------------
// Applying to the board

/// Puts the fit on the board's steno slot, in RAM. Returns the depth-stroke settings now on it.
pub fn apply(link: &dyn Link, f: &Fit, cfg: &DepthStrokeCfg) -> Result<DepthStrokeCfg, String> {
    let mut groups: BTreeMap<(u16, u16), Vec<usize>> = BTreeMap::new();
    for &k in &f.changed {
        groups
            .entry((f.params[k].actuation, f.params[k].release_point))
            .or_default()
            .push(k);
    }
    for ((actuation, release_point), keys) in groups {
        let params = KeyParams {
            actuation,
            release_point,
            ..f.params[keys[0]]
        };
        ack(
            link,
            Request::SetKeyParams {
                slot: SLOT,
                mask: field::ACTUATION | field::RELEASE_POINT,
                target: Target::keys(&keys),
                params,
            },
        )?;
    }
    let mut c = *cfg;
    if f.depth
        && let Some(r) = f.reach
        && r != c.reach
    {
        write_reach(link, SLOT, &r)?;
        c.reach = r;
    }
    if c.enabled != f.depth {
        c.enabled = f.depth;
        c.validate().map_err(str::to_owned)?;
        ack(
            link,
            Request::SetStroke {
                slot: SLOT,
                cfg: c,
                reset: true,
            },
        )?;
    }
    if c.crack != f.crack {
        let mut with = c;
        with.crack = f.crack;
        with.validate().map_err(str::to_owned)?;
        match ack(
            link,
            Request::SetStroke {
                slot: SLOT,
                cfg: with,
                reset: false,
            },
        ) {
            Ok(_) => c = with,
            Err(e) => println!("crack assist not set (the board's firmware has none yet?): {e}"),
        }
    }
    Ok(c)
}

/// The steno slot as the board has it: key settings, depth-stroke settings, the keys' reference frames.
pub fn read_board(link: &dyn Link) -> Result<(Vec<KeyParams>, DepthStrokeCfg, Refs), String> {
    Ok((
        read_keys(link, SLOT)?,
        read_cfg(link, SLOT)?,
        read_refs(link)?,
    ))
}

// ---------------------------------------------------------------------------------------------------------------
// Live: when a prompt is done

/// A prompt starts counting only once every key has been up this long: what the hands were still doing for the last
/// one is not this one's.
pub const ARM_QUIET_US: u64 = 200_000;
/// After the strokes asked for, every key up this long ends the prompt ...
pub const DONE_QUIET_US: u64 = 400_000;
/// ... and after fewer strokes this long (a stroke merged or lost).
pub const SHORT_QUIET_US: u64 = 2_500_000;
/// Nothing at all for this long: the prompt is skipped; and no prompt lasts longer.
pub const IDLE_US: u64 = 20_000_000;

/// Follows one prompt live: the strokes the board makes and when the prompt is done.
pub struct Live {
    map: StenoMap,
    keys: Vec<usize>,
    cap: Capture,
    ds: DepthStroke,
    /// Crack assist as the board runs it (the board's key engine does not show it)
    fingers: Option<Fingers>,
    was: [bool; NUM_KEYS],
    pub strokes: Vec<u32>,
    pub started: Option<u64>,
    /// Every key has been up long enough since the prompt was shown
    armed: bool,
    last_touch: Option<u64>,
    shown_at: Option<u64>,
}

/// What a frame did to the prompt.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Going,
    /// Done: its window (start, end).
    Done(u64, u64),
    Skipped,
}

impl Default for Live {
    fn default() -> Self {
        Self::new()
    }
}

impl Live {
    pub fn new() -> Self {
        Self {
            map: StenoMap::LYK,
            keys: steno_keys(),
            cap: Capture::new(StenoMap::LYK),
            ds: DepthStroke::new(),
            fingers: None,
            was: [false; NUM_KEYS],
            strokes: Vec::new(),
            started: None,
            armed: false,
            last_touch: None,
            shown_at: None,
        }
    }

    /// The next prompt (the engines carry on; it counts once every key has been up for [`ARM_QUIET_US`]).
    pub fn next(&mut self) {
        self.strokes.clear();
        self.started = None;
        self.armed = false;
        self.shown_at = None;
    }

    /// The board's thresholds and crack assist levels from now on (nothing changes with every level off).
    pub fn set_assist(&mut self, params: &[KeyParams], levels: &Levels) {
        self.fingers = (!crack::is_off(levels)).then(|| Fingers::new(params, levels));
    }

    /// Whether the prompt counts yet (every key was up long enough).
    pub const fn armed(&self) -> bool {
        self.armed
    }

    /// One frame; `want` strokes are asked for; `depth` when the board judges by the depth-stroke engine.
    pub fn step(
        &mut self,
        f: &Frame,
        want: usize,
        depth: Option<(&DepthStrokeCfg, &Refs)>,
    ) -> Step {
        let shown = *self.shown_at.get_or_insert(f.t);
        let virt: [bool; NUM_KEYS] = match depth {
            Some((cfg, refs)) => *self.ds.step(cfg, refs, &self.map, &f.depth, f.t as u32),
            None => match &mut self.fingers {
                Some(fingers) => fingers.step(f, &self.keys),
                None => core::array::from_fn(|k| f.is_down(k)),
            },
        };
        let any_down = self.keys.iter().any(|&k| virt[k]);
        let touched = any_down || self.keys.iter().any(|&k| f.depth[k] >= SEG);
        let quiet_since = self.last_touch.unwrap_or(0);
        if !self.armed && !touched && f.t.saturating_sub(quiet_since) >= ARM_QUIET_US {
            self.armed = true;
        }
        if self.armed && self.started.is_none() && any_down {
            self.started = Some(f.t.saturating_sub(10_000));
        }
        for pass in [false, true] {
            for &k in &self.keys {
                if virt[k] != self.was[k] && (depth.is_none() || virt[k] == pass) {
                    self.was[k] = virt[k];
                    let ms = (f.t / 1000) as u32;
                    if virt[k] {
                        self.cap.press_at(k, ms);
                    } else if let Some(b) = self.cap.release_at(k, ms)
                        && self.started.is_some()
                    {
                        self.strokes.push(b);
                    }
                }
            }
        }
        if touched {
            self.last_touch = Some(f.t);
        }
        let Some(start) = self.started else {
            return if f.t - shown >= IDLE_US {
                Step::Skipped
            } else {
                Step::Going
            };
        };
        if f.t - start >= IDLE_US {
            return Step::Done(start, f.t);
        }
        if touched {
            return Step::Going;
        }
        let quiet = f.t - self.last_touch.unwrap_or(start);
        if (self.strokes.len() >= want && quiet >= DONE_QUIET_US)
            || (!self.strokes.is_empty() && quiet >= SHORT_QUIET_US)
        {
            return Step::Done(start, f.t);
        }
        Step::Going
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crackfit::{crack_text, fit_crack, pair_motion};
    use steno_common::keytable::key_index;
    use steno_common::refs::DEFAULT_REFS;

    /// A recording at 1 kHz: each (keys, start ms, hold ms, peak) rises in 8 ms and falls in 8 ms; the board's keys down
    /// by `params`.
    fn synth(
        presses: &[(&[&str], u64, u64, u16)],
        total_ms: u64,
        params: &[KeyParams],
    ) -> Vec<Frame> {
        let cfg: Vec<_> = params.iter().map(KeyParams::to_rt).collect();
        let sc = scalers(params);
        let mut was = [false; NUM_KEYS];
        let mut out = Vec::new();
        for ms in 0..total_ms {
            let mut depth = [0u16; NUM_KEYS];
            for (keys, t0, hold, peak) in presses {
                let t = ms as f64 - *t0 as f64;
                let h = *hold as f64;
                let v = if t < 0.0 {
                    0.0
                } else if t < 8.0 {
                    t / 8.0
                } else if t < 8.0 + h {
                    1.0
                } else if t < 16.0 + h {
                    1.0 - (t - 8.0 - h) / 8.0
                } else {
                    0.0
                };
                for k in *keys {
                    let i = key_index(k).unwrap();
                    depth[i] = depth[i].max((v * f64::from(*peak)) as u16);
                }
            }
            let mut down = 0u128;
            for k in 0..NUM_KEYS {
                let d = sc[k].apply(depth[k]);
                was[k] = if was[k] {
                    d > cfg[k].reset_point()
                } else {
                    d >= cfg[k].actuation
                };
                if was[k] {
                    down |= 1 << k;
                }
            }
            out.push(Frame {
                t: 1_000_000 + ms * 1000,
                depth,
                down,
            });
        }
        out
    }

    type Press = (&'static [&'static str], u64, u64, u16);

    fn steno(act: u16, rel: u16) -> Vec<KeyParams> {
        let mut p = KeyParams::steno();
        p.actuation = act;
        p.release_point = rel;
        vec![p; NUM_KEYS]
    }

    fn bits(text: &str) -> u32 {
        layout().parse_stroke(text).unwrap()
    }

    fn attempt(kind: Kind, t0_ms: u64, t1_ms: u64, meant: &[&str]) -> Attempt {
        Attempt {
            kind,
            t0: 1_000_000 + t0_ms * 1000,
            t1: 1_000_000 + t1_ms * 1000,
            meant: meant.iter().map(|m| bits(m)).collect(),
        }
    }

    #[test]
    fn rounds_are_the_owners_words_repeated_then_in_runs() {
        let words: Vec<(String, u32)> = [
            ("the", "-T"),
            ("people", "PAOEPL"),
            ("and", "SKP"),
            ("of", "-F"),
            ("you", "KWRU"),
            ("this", "TH-S"),
            ("good", "TKPWAOD"),
            ("was", "WAZ"),
            ("work", "WORBG"),
            ("him", "HEUPL"),
            ("it", "T"),
        ]
        .iter()
        .map(|(w, o)| ((*w).to_owned(), bits(o)))
        .collect();
        let drill = drill_words(&words);
        let all = words.iter().fold(0, |a, w| a | w.1);
        assert_eq!(
            drill.iter().fold(0, |a, w| a | w.1),
            all,
            "every key the words have"
        );
        assert!(drill.len() <= 2 * DRILL_WORDS);
        let mut rng = Rng::new(7);
        for r in ROUNDS {
            let p = round_prompts(r, &words, &mut rng);
            assert!(!p.is_empty(), "{r:?}");
            assert!(
                p.iter()
                    .all(|x| !x.strokes.is_empty() && x.strokes.iter().all(|&b| b != 0))
            );
        }
        // a repeat is one word six times, shown with its outline
        let rep = round_prompts(Round::Words, &words, &mut rng);
        assert!(rep.iter().all(|x| x.kind == Kind::Repeat
            && x.strokes.len() == REPS
            && x.strokes.iter().all(|&s| s == x.strokes[0])));
        let more = round_prompts(Round::MoreWords, &words, &mut rng);
        assert!(
            rep.iter()
                .chain(&more)
                .any(|x| x.shown.contains("people PAOEPL")),
            "{rep:?}"
        );
        let pairs = round_prompts(Round::Pairs, &words, &mut rng);
        assert!(
            pairs
                .iter()
                .all(|x| x.strokes.len() == 6 && x.strokes[0] != x.strokes[1])
        );
        assert!(round_prompts(Round::Words, &[], &mut rng).is_empty());
    }

    #[test]
    fn words_take_the_first_dictionary_and_the_fewest_keys_and_one_stroke() {
        let dicts = vec![
            (
                "02-lyk-alternates.json".to_owned(),
                r#"{"THE": "the", "TP": "for"}"#.to_owned(),
            ),
            (
                "01-main.json".to_owned(),
                r#"{"-T": "the", "TK-T": "the", "PAOEPL/PAOEPL": "people", "KWR": "you"}"#
                    .to_owned(),
            ),
            ("bad.json".to_owned(), "not json".to_owned()),
        ];
        let got = word_outlines(&dicts, &["the", "for", "people", "you", "nothing"]);
        assert_eq!(
            got,
            vec![
                ("the".to_owned(), bits("-T")),
                ("for".to_owned(), bits("TP")),
                ("you".to_owned(), bits("KWR")),
            ]
        );
    }

    #[test]
    fn a_clean_recording_is_exact_on_every_rule() {
        let p = steno(600, 400);
        let presses: Vec<(&[&str], u64, u64, u16)> = vec![
            (&["R4C2", "R3C3"][..], 100, 60, 950),
            (&["R3C8"][..], 400, 50, 950),
        ];
        let frames = synth(&presses, 700, &p);
        let att = vec![
            attempt(Kind::Repeat, 50, 350, &["ST"]),
            attempt(Kind::Repeat, 380, 650, &["-F"]),
        ];
        for rule in [Rule::Board, Rule::Fixed(&p)] {
            let t = score(rule, &frames, &att);
            assert_eq!(
                (t.all.exact, t.errors(), t.phantoms),
                (2, 0, 0),
                "{rule:?} {t:?}"
            );
        }
    }

    /// `n` prompts of `main` (to 950) with `with` (to `peak`), and `n` of `alone` by itself (to 950), 300 ms apart.
    fn drills(
        n: u64,
        main: &'static str,
        with: &'static str,
        peak: u16,
        meant: &'static str,
        alone: &'static str,
        alone_meant: &'static str,
    ) -> (Vec<Press>, Vec<Attempt>) {
        let mains: &'static [&'static str] = Box::leak(Box::new([main]));
        let withs: &'static [&'static str] = Box::leak(Box::new([with]));
        let alones: &'static [&'static str] = Box::leak(Box::new([alone]));
        let mut presses = Vec::new();
        let mut att = Vec::new();
        for i in 0..n {
            let t = 100 + i * 300;
            presses.push((mains, t, 60, 950));
            presses.push((withs, t + 5, 50, peak));
            att.push(attempt(Kind::Repeat, t - 50, t + 250, &[meant]));
        }
        for i in 0..n {
            let t = 100 + (n + i) * 300;
            presses.push((alones, t, 60, 950));
            att.push(attempt(Kind::Repeat, t - 50, t + 250, &[alone_meant]));
        }
        (presses, att)
    }

    #[test]
    fn shallow_presses_are_missed_and_the_fit_lowers_that_keys_actuation_safely() {
        // the thumb (A, T1) goes to 56 % every time: 600 misses it
        let p = steno(600, 400);
        let (presses, att) = drills(8, "R4C2", "T1", 560, "SA", "T2", "O");
        let frames = synth(&presses, 100 + 16 * 300 + 300, &p);
        let t = score(Rule::Board, &frames, &att);
        assert_eq!((t.all.exact, t.all.dropped_keys), (8, 8), "{t:?}");
        let a = key_index("T1").unwrap();
        let d = diagnose(Rule::Board, &frames, &att);
        assert_eq!(d[a].missed.len(), 8);
        assert!(diag_text(&d, &p).contains("T1"));
        let m = motion(&frames, &att, &p);
        assert_eq!(m.keys[a].intended.len(), 8);
        assert!(!m.keys[a].brush.is_empty() && m.keys[a].brush.iter().all(|&b| b == 0));
        let f = fit(&frames, &att, &p, &DepthStrokeCfg::OFF, &DEFAULT_REFS);
        assert!(f.changed.contains(&a), "{}", fit_text(&f));
        // between its brushes (none) and its shallowest press, with the margins
        let p5 = quantile(&m.keys[a].intended, 0.05).unwrap();
        assert!(f.params[a].actuation + PRESS_MARGIN <= p5, "{f:?}");
        assert!(f.params[a].actuation >= ACT_MIN);
        assert!(f.params[a].release_point + GAP_MIN <= f.params[a].actuation);
        assert!(f.fixed_after < f.before);
        assert_eq!(score(Rule::Fixed(&f.params), &frames, &att).all.exact, 16);
        assert!(fit_text(&f).contains("T1") && fit_text(&f).contains("changed"));
        assert!(
            config_ron_text(&f.params, &f.changed, &DepthStrokeCfg::OFF)
                .contains("T1: (actuation: ")
        );
    }

    #[test]
    fn a_brushed_neighbour_gets_its_actuation_above_its_brushes() {
        // W (R3C3) is brushed to 62 % whenever K (R4C3) is pressed: an extra key; alone it is pressed fully
        let p = steno(600, 400);
        let (presses, att) = drills(8, "R4C3", "R3C3", 620, "K", "R3C3", "T");
        let frames = synth(&presses, 100 + 16 * 300 + 300, &p);
        let w = key_index("R3C3").unwrap();
        let d = diagnose(Rule::Board, &frames, &att);
        assert_eq!(d[w].extra.len(), 8);
        assert!(d[w].extra.iter().all(|e| e.1), "next to the meant key");
        let f = fit(&frames, &att, &p, &DepthStrokeCfg::OFF, &DEFAULT_REFS);
        let m = motion(&frames, &att, &p);
        let b99 = quantile(&m.keys[w].brush, 0.99).unwrap();
        assert!(
            f.params[w].actuation >= b99 + BRUSH_MARGIN,
            "{}",
            fit_text(&f)
        );
        assert_eq!(
            score(Rule::Fixed(&f.params), &frames, &att).all.exact,
            16,
            "{}",
            fit_text(&f)
        );
    }

    #[test]
    fn brushes_as_deep_as_the_presses_are_unsafe_and_left_alone() {
        let p = steno(600, 400);
        // K's neighbour W is brushed to 75 %, and pressed alone only to 76 %
        let mut presses: Vec<(&[&str], u64, u64, u16)> = Vec::new();
        let mut att = Vec::new();
        for i in 0..8u64 {
            let t = 100 + i * 300;
            presses.push((&["R4C3"][..], t, 60, 950));
            presses.push((&["R3C3"][..], t + 5, 50, 750));
            att.push(attempt(Kind::Repeat, t - 50, t + 250, &["K"]));
        }
        for i in 0..8u64 {
            let t = 100 + (8 + i) * 300;
            presses.push((&["R3C3"][..], t, 60, 760));
            att.push(attempt(Kind::Repeat, t - 50, t + 250, &["T"]));
        }
        let frames = synth(&presses, 100 + 16 * 300 + 300, &p);
        let w = key_index("R3C3").unwrap();
        let f = fit(&frames, &att, &p, &DepthStrokeCfg::OFF, &DEFAULT_REFS);
        assert!(
            f.verdicts
                .iter()
                .any(|(k, v)| *k == w && matches!(v, Verdict::Unsafe(_))),
            "{}",
            fit_text(&f)
        );
        assert_eq!(f.params[w], p[w]);
        assert!(fit_text(&f).contains("UNSAFE"));
    }

    #[test]
    fn a_chord_let_go_and_pressed_again_is_a_split() {
        let p = steno(600, 400);
        let presses: Vec<(&[&str], u64, u64, u16)> = vec![
            (&["R4C2", "R3C3"][..], 100, 40, 950),
            (&["R4C2", "R3C3"][..], 165, 40, 950),
        ];
        let frames = synth(&presses, 600, &p);
        let att = vec![attempt(Kind::Repeat, 50, 500, &["ST"])];
        let t = score(Rule::Board, &frames, &att);
        assert_eq!((t.all.splits, t.all.exact), (1, 1), "{t:?}");
        let d = diagnose(Rule::Board, &frames, &att);
        assert_eq!(d[key_index("R4C2").unwrap()].repressed, 1);
    }

    #[test]
    fn a_stroke_nobody_meant_is_a_phantom() {
        let p = steno(600, 400);
        let presses: Vec<(&[&str], u64, u64, u16)> =
            vec![(&["R3C8"][..], 100, 50, 950), (&["R4C2"][..], 250, 50, 950)];
        let frames = synth(&presses, 500, &p);
        let att = vec![attempt(Kind::Repeat, 50, 450, &["-F"])];
        let t = score(Rule::Board, &frames, &att);
        assert_eq!(
            (t.phantoms, t.all.extra_strokes, t.all.exact),
            (1, 1, 1),
            "{t:?}"
        );
    }

    #[test]
    fn the_kinematics_measure_settle_speed_and_chord_spread() {
        let p = steno(600, 400);
        let mut presses: Vec<(&[&str], u64, u64, u16)> = Vec::new();
        let mut att = Vec::new();
        for i in 0..6u64 {
            let t = 100 + i * 300;
            // T lands 20 ms after S and lets go 10 ms after it
            presses.push((&["R4C2"][..], t, 80, 950));
            presses.push((&["R3C3"][..], t + 20, 70, 950));
            att.push(attempt(Kind::Repeat, t - 50, t + 250, &["ST"]));
        }
        let frames = synth(&presses, 100 + 6 * 300 + 300, &p);
        let m = motion(&frames, &att, &p);
        let s = key_index("R4C2").unwrap();
        assert_eq!(m.keys[s].intended.len(), 6);
        assert_eq!(m.keys[s].settle.len(), 6);
        let down = quantile(&m.keys[s].down_ms, 0.5).unwrap();
        assert!((4.0..=6.0).contains(&down), "{down}");
        let onset = quantile(&m.onset_ms, 0.5).unwrap();
        assert!((19.0..=21.0).contains(&onset), "{onset}");
        let rel = quantile(&m.release_ms, 0.5).unwrap();
        assert!((9.0..=11.0).contains(&rel), "{rel}");
        assert!(motion_text(&m).contains("let go within"));
    }

    #[test]
    fn live_ends_a_prompt_after_its_strokes_and_a_pause() {
        let p = steno(600, 400);
        let presses: Vec<(&[&str], u64, u64, u16)> =
            vec![(&["R4C2"][..], 100, 50, 950), (&["R3C3"][..], 300, 50, 950)];
        let frames = synth(&presses, 1500, &p);
        let mut live = Live::new();
        let mut done = None;
        for f in &frames {
            if let Step::Done(a, b) = live.step(f, 2, None) {
                done = Some((a, b));
                break;
            }
        }
        let (a, b) = done.expect("done");
        assert_eq!(live.strokes, vec![bits("S"), bits("T")]);
        assert!(a < 1_100_000 && b >= 1_350_000 + DONE_QUIET_US, "{a} {b}");
        // the next prompt counts only once every key has been up a while: a key still held is not its stroke
        live.next();
        let held: Vec<(&[&str], u64, u64, u16)> =
            vec![(&["R4C2"][..], 0, 100, 950), (&["R3C3"][..], 400, 50, 950)];
        let frames = synth(&held, 1500, &p);
        let mut done = None;
        for f in &frames {
            if let Step::Done(..) = live.step(f, 1, None) {
                done = Some(live.strokes.clone());
                break;
            }
        }
        assert_eq!(done, Some(vec![bits("T")]));
        let mut live = Live::new();
        let mut cfg = DepthStrokeCfg::OFF;
        cfg.enabled = true;
        for f in &frames {
            if let Step::Done(..) = live.step(f, 2, Some((&cfg, &DEFAULT_REFS))) {
                break;
            }
        }
        assert_eq!(live.strokes, vec![bits("S"), bits("T")]);
    }

    #[test]
    fn a_recording_round_trips_privately_and_reports() {
        let p = steno(600, 400);
        let presses: Vec<(&[&str], u64, u64, u16)> = vec![(&["R4C2", "R3C3"][..], 100, 60, 950)];
        let frames = synth(&presses, 400, &p);
        let att = vec![attempt(Kind::Sentence, 50, 350, &["ST"])];
        let dir = std::env::temp_dir().join(format!("practice-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        save(&dir, &frames, &att, &p, &DepthStrokeCfg::OFF).unwrap();
        let (f2, a2, p2, depth) = load(&dir).unwrap();
        assert_eq!((f2.len(), &a2, depth), (frames.len(), &att, false));
        assert_eq!(p2[0].actuation, 600);
        assert!(
            f2.iter()
                .zip(&frames)
                .all(|(a, b)| a.t == b.t && a.depth == b.depth && a.down == b.down)
        );
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.join("capture.csv"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "owner only");
        let text = report(&dir, &DepthStrokeCfg::OFF, &DEFAULT_REFS).unwrap();
        assert!(text.contains("1 of 1 strokes exact"), "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `n` crack presses of P (R3C4, to 950) with W (R4C4, to `weak`), then `n` of each alone.
    fn crack_drill(n: u64, weak: u16) -> (Vec<Press>, Vec<Attempt>) {
        let (mut presses, mut att) = (Vec::new(), Vec::new());
        let mut at = |i: u64, keys: Vec<(&'static [&'static str], u64, u16)>, meant: &str| {
            let t = 100 + i * 300;
            for (k, lag, peak) in keys {
                presses.push((k, t + lag, 60, peak));
            }
            att.push(attempt(Kind::Repeat, t - 50, t + 250, &[meant]));
        };
        for i in 0..n {
            at(i, vec![(&["R3C4"], 0, 950), (&["R4C4"], 12, weak)], "PW");
            at(n + i, vec![(&["R3C4"], 0, 950)], "P");
            at(2 * n + i, vec![(&["R4C4"], 0, 950)], "W");
        }
        (presses, att)
    }

    #[test]
    fn a_short_key_on_the_crack_turns_that_pairs_assist_on() {
        let p = steno(600, 400);
        // W goes to 45 % on the crack; its thresholds are left alone (it is pressed 8 times in 16 as deep as that)
        let (presses, att) = crack_drill(8, 450);
        let frames = synth(&presses, 100 + 24 * 300 + 300, &p);
        let pairs = pair_motion(&frames, &att, &p);
        assert_eq!((pairs[1].crack.len(), pairs[1].short.len()), (8, 8));
        assert_eq!((pairs[1].alone[0].len(), pairs[1].alone[1].len()), (8, 8));
        assert!(pairs[1].partner.iter().all(|&d| d == 0));
        assert!(crack_text(&pairs).contains("PW"));
        assert_eq!(score(Rule::Fixed(&p), &frames, &att).all.dropped_keys, 8);
        let motion = motion(&frames, &att, &p);
        let cf = fit_crack(&frames, &att, &p, &crack::OFF, &motion);
        assert!(cf.levels[1] >= 40 && cf.levels[1] <= 60, "{cf:?}");
        assert!(cf.levels.iter().enumerate().all(|(i, &l)| i == 1 || l == 0));
        let t = score(Rule::Assist(&p, &cf.levels), &frames, &att);
        assert_eq!((t.all.exact, t.errors()), (24, 0), "{t:?}");
        // the live follower sees what the board would make with it
        let mut live = Live::new();
        live.set_assist(&p, &cf.levels);
        let one = synth(&presses[..2], 600, &p);
        for f in &one {
            if let Step::Done(..) = live.step(f, 1, None) {
                break;
            }
        }
        assert_eq!(live.strokes, vec![bits("PW")]);
    }

    #[test]
    fn a_pair_never_short_or_one_that_comes_along_stays_off() {
        let p = steno(600, 400);
        let (presses, att) = crack_drill(8, 950);
        let frames = synth(&presses, 100 + 24 * 300 + 300, &p);
        let m = motion(&frames, &att, &p);
        let cf = fit_crack(&frames, &att, &p, &crack::OFF, &m);
        assert!(crack::is_off(&cf.levels), "{cf:?}");
        // W is short on the crack, but also comes to 55 % when only P is meant: no level tells them apart
        let (mut presses, mut att) = crack_drill(8, 450);
        for i in 24..32 {
            let t = 100 + i * 300;
            presses.push((&["R3C4"], t, 60, 950));
            presses.push((&["R4C4"], t, 60, 560));
            att.push(attempt(Kind::Repeat, t - 50, t + 250, &["P"]));
        }
        let frames = synth(&presses, 100 + 32 * 300 + 300, &p);
        let m = motion(&frames, &att, &p);
        let cf = fit_crack(&frames, &att, &p, &crack::OFF, &m);
        assert_eq!(cf.levels[1], 0, "{cf:?}");
    }

    #[test]
    fn the_crack_rounds_have_every_pair_and_the_recording_keeps_the_levels() {
        let words: Vec<(String, u32)> = [("good", "TKPWAOD"), ("the", "-T"), ("work", "WORBG")]
            .iter()
            .map(|(w, o)| ((*w).to_owned(), bits(o)))
            .collect();
        assert!(crack_words(&words).iter().any(|w| w.0 == "good"));
        let mut rng = Rng::new(3);
        let chords = round_prompts(Round::CrackChords, &words, &mut rng);
        assert_eq!(chords.len(), crack::PAIRS);
        assert!(chords.iter().any(|c| c.strokes[0] == bits("PW")));
        assert!(chords.iter().all(|c| c.strokes[0].count_ones() == 2));
        let p = steno(600, 400);
        let presses: Vec<Press> = vec![(&["R4C2", "R3C3"][..], 100, 60, 950)];
        let frames = synth(&presses, 400, &p);
        let att = vec![attempt(Kind::Repeat, 50, 350, &["ST"])];
        let dir = std::env::temp_dir().join(format!("practice-crack-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut cfg = DepthStrokeCfg::OFF;
        cfg.crack[1] = 55;
        save(&dir, &frames, &att, &p, &cfg).unwrap();
        assert_eq!(load_crack(&dir), cfg.crack);
        assert!(load(&dir).is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(config_ron_text(&p, &[], &cfg).contains("PW: 55"));
    }

    #[test]
    fn neighbours_are_one_step_apart() {
        let k = |s| key_index(s).unwrap();
        assert!(neighbours(k("R4C3"), k("R3C3")) && neighbours(k("R4C3"), k("R4C4")));
        assert!(!neighbours(k("R4C3"), k("R3C4")) && !neighbours(k("R4C3"), k("R4C5")));
        assert!(neighbours(k("T1"), k("T2")) && !neighbours(k("T2"), k("T3")));
    }
}
