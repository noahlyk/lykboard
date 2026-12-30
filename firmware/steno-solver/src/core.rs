// The solver's core: given a run of strokes that missed the dictionary, find the word (or the
// words and suffixes, joined) it most likely meant.
//
// This file is self-contained on purpose. lyk compiles it natively as `src/rules/solve/core.rs`
// (for `resolve`, `lookup`, the eval and the site data) and the plugin generator splices it,
// unchanged, into the keymux plugin's source: one decoder, never two copies that can drift. So:
// no `crate::`/`super::` paths, no dependencies outside `std`, no inner attributes.
//
// How it works (see `site/reference/fallback.json` for the rules a typist needs):
//
// - Every stroke is read back into *every* run of sounds its keys can write: each way to cover
//   the left bank with onset chords, the vowel keys as any vowel they write (heard, or as the
//   word spells it), each way to cover the right bank with coda chords, the star as a sound or
//   as a marker. Those readings form a small tree of sound tokens per stroke.
// - The lexicon is a trie over every word's pronunciation (and over a reading of its spelling),
//   with each vowel edge knowing which vowel letters spell it in that word.
// - A beam of trie positions is pushed through each stroke's tokens: a token that matches an edge
//   costs nothing, a sound the word has that the strokes skipped costs by what it is (an
//   unstressed vowel almost nothing, a stressed one a lot), a sound the strokes have that the
//   word does not costs more. At each stroke boundary a position that ends a word may emit that
//   word (costing more the rarer it is) and start the next piece. A suffix chord and a run of
//   strokes that is exactly a known word's outline are exact pieces.
// - The word typed just before the run (keymux's `context`), when there is one, re-ranks the
//   readings by how often each one's first word follows it on the web ([`previous_word`],
//   [`CONTEXT_WEIGHT_TENTHS`]).
// - The cheapest way through the whole run wins. Every loop is bounded by the run's length and
//   the beam's width: there is no input that makes it slow.

use alloc::borrow::{Cow, ToOwned};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use steno_pages::{Column, Mapped, Store, Txt};

pub const JOIN: u32 = 1 << 23;
pub const SPELL: u32 = 1 << 24;
/// The vowel key `ə`: the word starts with a vowel the stroke does not write (`əTAK`, *attack*).
/// Read as one vowel sound, any, before the stroke's own: the keys after it are the rest of the
/// word. keymux's second extra key; its bit in keymux is 24, but the run reaches the
/// solver as text, so only this layout's bit matters here.
pub const WEAK: u32 = 1 << 25;
/// The vowel keys' slot ([`vowel_index`]) the vowel key reads with: no vowel keys at all,
/// which no vowel entry uses, hearing every vowel sound.
const WEAK_VOWEL: u32 = 0;
pub const NUMBER: u32 = 1;
/// The number bar in keymux's own stroke bits (what `joins` and `history_stroke` carry; the
/// solver's own layout above puts it at bit 0).
pub const HOST_NUMBER: i64 = 1 << 22;

/// Key bits as keymux's stroke bits: its layout has no number bar first (`S` is its bit 0, the
/// number bar its bit 22), so every key one bit lower. The join and extra keys are not in a group.
#[allow(dead_code)] // used by the plugin interface, which is compiled apart from this crate
#[must_use]
pub const fn to_host(keys: u32) -> u32 {
    (keys & ((1 << 23) - 2)) >> 1
}

/// The plugin's memory of its last answer: keymux asks about the same run several times while it
/// searches for the longest match. The answer is the same only for the same run, the same text
/// before it and the same lane, so all three are the key: `#` then a run and the run alone never
/// share an answer.
#[allow(dead_code)] // used by the plugin interface, which is compiled apart from this crate
pub struct AnswerCache {
    outline: String,
    context: String,
    lane: bool,
    answer: Option<String>,
    full: bool,
}

#[allow(dead_code)]
impl AnswerCache {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            outline: String::new(),
            context: String::new(),
            lane: false,
            answer: None,
            full: false,
        }
    }

    /// The remembered answer when it is for exactly this run, context and lane.
    /// `Some(None)` is a remembered "no answer", `None` is not remembered.
    #[must_use]
    #[allow(clippy::option_option)]
    pub fn get(&self, outline: &str, context: &str, lane: bool) -> Option<Option<String>> {
        (self.full && self.lane == lane && self.outline == outline && self.context == context)
            .then(|| self.answer.clone())
    }

    pub fn put(&mut self, outline: &str, context: &str, lane: bool, answer: Option<String>) {
        outline.clone_into(&mut self.outline);
        context.clone_into(&mut self.context);
        self.lane = lane;
        self.answer = answer;
        self.full = true;
    }
}

impl Default for AnswerCache {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether the run about to be read is a name: the stroke struck just before it (keymux's
/// `history_stroke(0)`, -1 when there is none) was the number bar alone, `#`. No other stroke,
/// `#` held with other keys included, opens the lane.
#[must_use]
#[allow(dead_code)]
pub const fn in_name_lane(prev_stroke_bits: i64) -> bool {
    prev_stroke_bits == HOST_NUMBER
}
pub const LEFT: u32 = 0b1111_1110;
pub const VOWELS: u32 = (0b11 << 8) | (0b11 << 11);
pub const STAR: u32 = 1 << 10;
pub const RIGHT: u32 = 0b11_1111_1111 << 13;
const KEYS: &[u8; 23] = b"#STKPWHRAO*EUFRPBLGTSDZ";
const RIGHT_START: usize = 13;

/// A sound in the run that the word does not have.
pub const INSERT: u32 = 6;
/// A consonant read as its voiced or unvoiced twin (`-F` for V, `-S` for Z), beyond what the
/// chord tables already allow.
pub const SUB_CONSONANT: u32 = 4;
/// A vowel struck as a different vowel than the word has, heard or spelled.
pub const SWAP_VOWEL: u32 = 6;
/// A vowel struck as a letter the word does not spell that vowel with.
pub const SPELL_MISS: u32 = 5;
/// A vowel struck as the word spells it rather than as it is heard (`O` for the OY of *toilet*),
/// as the generator's own lattice prices it.
pub const SPELLED_VOWEL: u32 = 1;
/// The `-R` key standing for the vowel ER (`PHART`, *mat-er-*), as the rules fold it.
pub const R_FOR_ER: u32 = 1;
/// Every piece (word, suffix, known outline) after the first.
pub const PIECE: u32 = 10;
/// A suffix chord read as its suffix.
pub const SUFFIX: u32 = 1;
/// A plural folded on a stroke's `-S` or `-Z` ([`FOLD`]), read as the *-s* chord.
pub const FOLD_PLURAL: u32 = 1;
/// A known word's exact outline as a piece after the first.
pub const STEM_LATER: u32 = 2;
/// A stroke read as a known single-stroke outline one key away (a key too many or one missed): a
/// misstroke. 0 turns the reading off.
pub const SLIP: u32 = 5;
/// 1: every stroke of a run must match at least one sound of the word it is read into (or be a
/// suffix chord or a known outline), never be explained away as sounds the word does not have.
pub const MUST_USE: u32 = 1;
/// Joining two pieces that together spell a real word past the lexicon (*look* + *up*, *lookup*), in
/// place of [`PIECE`].
pub const COMPOUND_PIECE: u32 = 2;
/// A morpheme of `rules/morphemes.toml` (*anti-*, *-ization*) read as a piece, as a word's rarity.
pub const MORPHEME: u32 = 4;
/// Joining a morpheme on (a prefix before what follows it, a suffix after what it follows), in place
/// of [`PIECE`].
pub const MORPHEME_PIECE: u32 = 1;
/// What a morpheme counts as, at least, in the bound a half-matched path is charged ahead (the
/// cheapest word below it): cheaper, and a prefix's paths crowd a word out of the search (at 6,
/// *thinking* falls to *the* + *knocking*).
pub const MORPHEME_LOOKAHEAD: u32 = 8;
/// A reading built with morphemes, or a word and a plural *-s* ([`Model::built`]), that is no word
/// the lexicon has, in place of [`NONWORD`]: a word you know, read as well, still wins (*goodness*
/// over *goodnesses*).
/// 4 over 0: the backups' misses as without morphemes (3,470 to 3,497), giant words 80.8% to 84.2%.
pub const BUILT: u32 = 4;
/// A known outline carried on into a longer word by the strokes after it (`SKEL` *cancel*, then
/// `+EUPBG`: *canceling*).
pub const STEM_ENTER: u32 = 1;
/// A prefix chord (`KP` for *ex-*) read as the prefix's sounds, on a run's first stroke.
pub const PREFIX: u32 = 1;
/// A reading of several pieces whose text is not itself a word.
pub const NONWORD: u32 = 6;
/// The star down with nothing to write: the generator's homophone marker.
pub const MARKER: u32 = 1;
/// Two consonants of one stroke matched in the other order than the keys have them, per swap:
/// cheap for `R` and `L`, which the rules let land out of order, dearer for the rest.
pub const ORDER_LOOSE: u32 = 1;
pub const ORDER: u32 = 3;
/// A word's rarity: `RANK_WEIGHT * log2(rank + 2)`, in tenths: 0.5 a doubling, tuned on the eval.
pub const RANK_WEIGHT_TENTHS: u32 = 5;
/// The word before the run (keymux's `context`): a reading whose first word follows it more often
/// than chance in the web's bigram counts gains, and one that follows it less often loses,
/// `CONTEXT_WEIGHT_TENTHS` tenths of a point per bit of that (pointwise mutual information), to a
/// tenth of a point, at most [`CONTEXT_CAP`] points either way. Tuned on running text (`solve
/// --context`, the first half of each book): 2 to 4 tenths all gain about as much, 5 gains less, 8
/// gains nothing; the cap seldom binds.
pub const CONTEXT_WEIGHT_TENTHS: u32 = 3;
pub const CONTEXT_CAP: u32 = 4;
/// The context's longest stretch read, in bytes: keymux sends at most the last 256
pub const CONTEXT_BYTES: usize = 256;
/// A stroke's readings tried: those within this of its cheapest, at most this many.
pub const READING_SLACK: u32 = 4;
pub const MAX_READINGS: u32 = 40;
/// Ways to cover one bank's keys with chords, at most (the tables list bigger chords first).
const COVERS: usize = 48;
/// The readings of a first stroke with a prefix chord in it kept past the cap on readings.
const PREFIX_READINGS: usize = 3;
/// Positions kept per step, and how far behind the best a position may fall before it is dropped.
/// 512 over 256: +0.6 points for +1 ms a run (3 ms mean, 8 ms p99); 1024 adds 0.1 for 13 ms more.
const BEAM: usize = 512;
/// (Board) A consonant table's byte for "does not match" ([`Model::ctab`]).
const NO_MATCH: u8 = 0xFF;
const REL: u32 = 10;
/// (tuning) the beam threshold, natively overridable while tuning
const fn rel() -> u32 {
    REL
}
/// The most a word's skipped first sound may cost (an unstressed vowel, a weak `HH` or `Y`).
const ROOT_DROP: u32 = 2;
/// Skipped word sounds in a row, at most.
const MAX_DELETES: usize = 3;
/// Readings of the run's end kept (distinct texts), and words emitted per trie position.
const KEEP_ENDS: usize = 16;
/// The runs read last that a working memory keeps, to go on from.
const RUNS_KEPT: usize = 4;
const EMIT_PER_NODE: usize = 3;
/// The longest run the solver reads as one word (a giant word struck syllable by syllable is 12
/// at most): the strokes past it are read back as keys, never dropped.
pub const MAX_RUN: usize = 24;
/// Above this (plus the per-stroke allowance) the best reading is no reading: the plain
/// read-back is shown instead.
pub const THRESHOLD: u32 = 40;
pub const THRESHOLD_PER_STROKE: u32 = 6;

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
enum Tok {
    /// A consonant sound
    C(u8),
    /// The vowel keys: any vowel they write
    V(u32),
    /// One reading of a vowel: its sound and the letters it is spelled with (0: as heard)
    S(u8, u8),
}

/// One trie node, in sixteen bytes, with all a step reads about it: its first child (a node's
/// children are numbered together, breadth first, so they run to the next node's first child),
/// the cheapest word at or below it ([`Model::load`]), what ends at or below it ([`BELOW_WORD`] and
/// the rest), and the edge into it: which sounds that accepts (an index into [`Model::masks`],
/// since a handful of masks serve every edge), the vowel letters the word spells it with
/// (`a e i o u y`, one bit each), and what skipping it costs with, in the top bit, whether it is a
/// vowel. Children side by side, so stepping a position through them reads one stretch of memory.
///
/// (Board: only the packer builds this struct; the flat image holds what the beam reads of a node in one word,
/// [`Hot`], and how many children each has in count blocks, [`Model::kids`].)
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct Node {
    first: u32,
    lookahead: u32,
    class: u16,
    /// The least skipping into a child costs, its drop and its lookahead (at most `u16::MAX`)
    skip: u16,
    letters: u8,
    flags: u8,
    below: u8,
}

/// (Board) What the beam reads of a [`Node`], one word in the flat image (format 3; format 2 had twelve bytes a
/// node, all of them read for every child looked at):
///
/// ```text
/// bits 0-6   class (up to 128 edge masks)      bit 7       the edge is a vowel
/// bits 8-10  below                             bits 11-16  letters
/// bits 17-20 lookahead (at most 15)            bits 21-24  gap: skip - lookahead, 15 for 15 and more
/// bits 25-31 drop
/// ```
///
/// A node's children are the next node's too (`first`): how many it has is in the image's count blocks
/// ([`Model::kids`]), read once per position stepped, not per child. The gap is all the beam asks of `skip`: whether
/// skipping into any child stays within the beam's threshold, which is below 15 ([`REL`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Hot(pub u32);

/// (Board) [`Hot`]'s gap for "15 or more".
const GAP_MAX: u32 = 15;
/// (Board) Nodes per count block ([`Model::kids`]): the first node's first child, then a byte a node.
pub(crate) const COUNT_BLOCK: usize = 12;
/// (Board) A count byte that stands for "look it up" ([`Model::big`]): a node with this many children or more.
pub(crate) const COUNT_BIG: u32 = 0xFF;

impl Hot {
    /// The class and the vowel bit: the index of a consonant's table ([`Model::ctab`]).
    #[inline]
    const fn key(self) -> usize {
        (self.0 & 0xFF) as usize
    }
    #[inline]
    const fn class(self) -> usize {
        (self.0 & 0x7F) as usize
    }
    #[inline]
    const fn vowel(self) -> bool {
        self.0 & 0x80 != 0
    }
    #[inline]
    const fn below(self) -> u8 {
        ((self.0 >> 8) & 7) as u8
    }
    #[inline]
    const fn letters(self) -> u8 {
        ((self.0 >> 11) & 0x3F) as u8
    }
    #[inline]
    const fn lookahead(self) -> u32 {
        (self.0 >> 17) & 0xF
    }
    #[inline]
    const fn gap(self) -> u8 {
        ((self.0 >> 21) & 0xF) as u8
    }
    #[inline]
    const fn drop(self) -> u32 {
        self.0 >> 25
    }
}

impl Node {
    /// (Board) The node's [`Hot`] word, `None` when a field does not fit its width there.
    pub(crate) const fn hot(self) -> Option<u32> {
        if self.class > 0x7F
            || self.below > 7
            || self.letters > 0x3F
            || self.lookahead > 0xF
            || (self.skip as u32) < self.lookahead
        {
            return None;
        }
        let gap = self.skip as u32 - self.lookahead;
        let gap = if gap > GAP_MAX { GAP_MAX } else { gap };
        Some(
            self.class as u32
                | ((self.flags as u32 >> 7) << 7)
                | (self.below as u32) << 8
                | (self.letters as u32) << 11
                | self.lookahead << 17
                | gap << 21
                | ((self.flags & 0x7f) as u32) << 25,
        )
    }

    const fn drop(self) -> u32 {
        (self.flags & 0x7f) as u32
    }
    const fn vowel(self) -> bool {
        self.flags & 0x80 != 0
    }
}

#[derive(Clone, Copy)]
struct St {
    node: u32,
    cost: u32,
    back: u32,
    /// Whether the stroke being read has matched a sound of this word yet: a stroke that is
    /// struck is used, never explained away as sounds the word does not have
    used: bool,
    /// Which reading of each stroke got here, as an index into [`Scratch::trail`]: kept only
    /// while tracing ([`Model::groups_after`]), else [`NO_BACK`]
    trail: u32,
    /// (Board) The node's lookahead and gap ([`Hot`]), carried along so the beam does not read the node again
    look: u8,
    gap: u8,
}

#[derive(Clone, Copy)]
enum Piece {
    Word(u32),
    Suffix(u32),
    TwoSuffix(u32),
    Stem(u32),
    /// A known outline one key off the stroke struck: a guess at a misstroke, never a word
    /// struck on purpose, so it does not take a known outline's precedence
    Slip(u32),
    /// The text a lone `+` locked in: the run's first piece, fixed, that the rest adds to
    Locked,
    /// A prefix or suffix of `rules/morphemes.toml`, by its id among the words (after them all)
    Morpheme(u32),
}

/// What a piece may follow: nothing yet, a prefix morpheme, a suffix morpheme, a suffix chord, a
/// word too short for a morpheme ([`MORPHEME_WORD_LETTERS`]), or any other word.
#[derive(Clone, Copy, PartialEq, Eq)]
enum After {
    Start,
    Prefix,
    Suffix,
    Chord,
    Short,
    Other,
}

/// The word a morpheme joins, at least this many letters: shorter, and every short word with a
/// cheap morpheme on it reads as something (*a* + *less*, *are* + *ity*).
const MORPHEME_WORD_LETTERS: usize = 4;

/// What ends at or below a trie node: a word, a prefix, a suffix (one bit each).
const BELOW_WORD: u8 = 1;
const BELOW_PREFIX: u8 = 2;
const BELOW_SUFFIX: u8 = 4;

const NO_BACK: u32 = u32::MAX;

/// The mark ending a stroke's reading whose last sound, an S or Z of the `-S` or `-Z` key, is a
/// plural folded on: the word the sounds before it end takes *-s* (`STOP/+OEFRZ` *stopovers*).
const FOLD: Tok = Tok::C(u8::MAX);
/// The keys a plural is folded on with, `-S` and `-Z`.
const FOLD_KEYS: u32 = (1 << 20) | (1 << 22);

/// A way to have read an outline's strokes so far ([`Model::split_for`]): its cost, each stroke's
/// key groups, and whether another as cheap groups the keys otherwise.
type Way = (u32, Vec<Vec<u32>>, bool);

/// One reading of a stroke: its sounds, in order, and what reading them so costs.
type StrokeReading = (Vec<Tok>, u32);

/// A vowel chord's keys, the sound it writes, and the letters of the spelling it stands for (0:
/// as heard).
type VowelReading = (u32, u8, u8);

/// The costs above, as one decoder uses them: the constants, or (natively, while tuning) an
/// environment override of any of them, `LYK_SOLVE_<NAME>`. A plugin has no environment, so it
/// always runs on the constants.
#[derive(Clone, Copy, Debug)]
pub struct Costs {
    pub insert: u32,
    pub sub_consonant: u32,
    pub swap_vowel: u32,
    pub spell_miss: u32,
    pub spelled_vowel: u32,
    pub piece: u32,
    pub suffix: u32,
    pub fold_plural: u32,
    pub stem_later: u32,
    pub nonword: u32,
    pub marker: u32,
    pub r_for_er: u32,
    pub order_loose: u32,
    pub order: u32,
    pub reading_slack: u32,
    pub max_readings: u32,
    pub slip: u32,
    pub prefix: u32,
    pub stem_enter: u32,
    pub must_use: u32,
    pub compound_piece: u32,
    pub morpheme: u32,
    pub morpheme_piece: u32,
    pub morpheme_lookahead: u32,
    pub built: u32,
    /// [`RANK_WEIGHT_TENTHS`]
    pub rank_weight: u32,
    /// [`CONTEXT_WEIGHT_TENTHS`], [`CONTEXT_CAP`]
    pub context_weight: u32,
    pub context_cap: u32,
}

const fn tuned(_name: &str, default: u32) -> u32 {
    default
}

impl Costs {
    fn new() -> Self {
        Self {
            insert: tuned("INSERT", INSERT),
            sub_consonant: tuned("SUB_CONSONANT", SUB_CONSONANT),
            swap_vowel: tuned("SWAP_VOWEL", SWAP_VOWEL),
            spell_miss: tuned("SPELL_MISS", SPELL_MISS),
            spelled_vowel: tuned("SPELLED_VOWEL", SPELLED_VOWEL),
            piece: tuned("PIECE", PIECE),
            suffix: tuned("SUFFIX", SUFFIX),
            fold_plural: tuned("FOLD_PLURAL", FOLD_PLURAL),
            stem_later: tuned("STEM_LATER", STEM_LATER),
            nonword: tuned("NONWORD", NONWORD),
            marker: tuned("MARKER", MARKER),
            r_for_er: tuned("R_FOR_ER", R_FOR_ER),
            order_loose: tuned("ORDER_LOOSE", ORDER_LOOSE),
            order: tuned("ORDER", ORDER),
            reading_slack: tuned("READING_SLACK", READING_SLACK),
            max_readings: tuned("MAX_READINGS", MAX_READINGS),
            slip: tuned("SLIP", SLIP),
            prefix: tuned("PREFIX", PREFIX),
            stem_enter: tuned("STEM_ENTER", STEM_ENTER),
            must_use: tuned("MUST_USE", MUST_USE),
            compound_piece: tuned("COMPOUND_PIECE", COMPOUND_PIECE),
            morpheme: tuned("MORPHEME", MORPHEME),
            morpheme_piece: tuned("MORPHEME_PIECE", MORPHEME_PIECE),
            morpheme_lookahead: tuned("MORPHEME_LOOKAHEAD", MORPHEME_LOOKAHEAD),
            built: tuned("BUILT", BUILT),
            rank_weight: tuned("RANK", RANK_WEIGHT_TENTHS),
            context_weight: tuned("CONTEXT_WEIGHT", CONTEXT_WEIGHT_TENTHS),
            context_cap: tuned("CONTEXT_CAP", CONTEXT_CAP),
        }
    }
}

/// (Board) Node `$n`'s children, each with its [`Hot`] word, in order, through `$body` (`continue` goes on to the next
/// child): a plain slice's loop when the trie is in memory (the brain's copy in RAM, the host's image), a read a child
/// through the page window otherwise. A macro, so the body is part of the loop either way.
macro_rules! each_kid {
    ($model:expr, $n:expr, |$child:ident, $e:ident| $body:block) => {{
        let (first, end) = $model.kids($n);
        if let Some(kids) = $model.hot.mem(first as usize..end as usize) {
            let mut at = first;
            for &word in kids {
                let ($child, $e) = (at, Hot(word));
                at += 1;
                $body
            }
        } else {
            let kids = $model.hot.slice(first as usize..end as usize);
            for ($child, $e) in (first..end).zip(kids.iter().map(Hot)) $body
        }
    }};
}

enum Offer {
    New,
    Better,
    Worse,
}

/// One trie node's slot in the working memory: which beam it was last put in (`stamp`), and where
/// in that beam's list of positions it is.
#[derive(Clone, Copy, Default)]
struct Slot {
    stamp: u32,
    at: u32,
}

/// The decoder's working memory, one [`Slot`] per trie node, reused from run to run.
pub struct Scratch {
    slots: SlotMap,
    /// The beam being built: its cheapest candidate, its positions (each node once, in the order
    /// they came), the root's candidates, and room for the skips' rounds
    best: u32,
    beam: scratch::Spill,
    roots: Vec<St>,
    frontier: scratch::Spill,
    next: scratch::Spill,
    /// (Board) Lists not in use, kept to be used again ([`Scratch::list`]), and the two long lists a stroke is
    /// gathered in (what its readings reach, and that settled with what ends there)
    pool: Vec<Vec<St>>,
    gathered: Vec<St>,
    ends: Vec<St>,
    /// (Board) A reading cut short is not wanted ([`Scratch::set_drop_cut`])
    drop_cut: bool,
    /// (Board) Times the beam asked whether there is time left ([`Scratch::checks`])
    checks: u64,
    /// The runs read last, step by step, most recent first: keymux asks again on every stroke, and
    /// the next run usually is one of these and one stroke more (it also asks for the newest
    /// stroke alone, so one run kept is not enough)
    runs: Vec<Progress>,
    steps: usize,
    /// The positions a stroke's sounds reach before its folded plural ([`FOLD`])
    folded: Vec<St>,
    /// Tracing ([`Model::groups_after`]): which reading of which stroke each position came
    /// through (the position before, the stroke, the reading), and each stroke's readings
    trace: bool,
    trail: Vec<(u32, u32, u32)>,
    alts: Vec<Vec<StrokeReading>>,
    stroke_at: u32,
    /// The hard deadline ([`Deadline`]) and the step budget of the run being read, and whether either ran out
    deadline: Option<Deadline>,
    /// (board) A deadline still to start: a clock and how long after its first look ([`Scratch::set_budget`])
    budget: Option<(fn() -> u64, u64)>,
    step_budget: Option<u64>,
    expired: bool,
    /// How many strokes of the run last read were read ([`Model::solve_locked`]): all of them but when out of time
    done: usize,
    /// The names model's own working memory, made on first use
    names: Option<Box<Scratch>>,
    /// (board) Readings remembered by run ([`Scratch::remember_readings`])
    memo: Option<Box<scratch::Memo>>,
    /// (board) The walk of a stroke the deadline cut short, to go on from ([`Model::walk`])
    partial: Option<Box<Partial>>,
}

/// (Board) A call of lyk's recursive walk that is waiting: the readings `at..hi` of the stroke's still to go
/// through, `depth` tokens in, from `states`.
struct Frame {
    at: usize,
    hi: usize,
    depth: usize,
    states: Vec<St>,
}

/// (Board) A stroke's walk the deadline cut short ([`Model::walk`]): which stroke of which run (and lock and beam
/// width) it reads, the calls waiting, what it has put out so far, and what was worked out before it began (a
/// stroke of many keys has readings that take as long to list as a few steps do). It goes on only for that same
/// question: the beam before the stroke is then the same one. A traced walk's goes on only in the working memory
/// that cut it short, which holds its trail ([`Model::groups_in`]).
struct Partial {
    run: Vec<u32>,
    stroke: usize,
    locked: Option<String>,
    beam: usize,
    trace: bool,
    /// The stroke's readings, and the exact pieces ending with it (their arena entries, and where they arrive)
    alts: Vec<StrokeReading>,
    pieces: Vec<(u32, Piece)>,
    arrived: Vec<St>,
    stack: Vec<Frame>,
    out: Vec<St>,
    folded: Vec<St>,
}

impl Partial {
    fn fits(
        &self,
        run: &[u32],
        stroke: usize,
        locked: Option<&str>,
        beam: usize,
        trace: bool,
    ) -> bool {
        self.trace == trace
            && self.stroke == stroke
            && self.beam == beam
            && self.run == run
            && self.locked.as_deref() == locked
    }
}

/// (board) A reading remembered ([`Model::contenders`]): its text, own cost, kind and word id, as the ranking
/// reads them.
#[derive(Clone, Debug)]
pub(crate) struct Cand {
    text: String,
    cost: u32,
    kind: (bool, bool),
    id: u32,
}

/// Where reading a run stands after each of its strokes, to go on from.
#[derive(Default, Clone)]
struct Progress {
    run: Vec<u32>,
    /// (Board) The stroke after `run` in the run it was read for, when the deadline cut that one short: the same
    /// run asked again goes on without reading `run`'s last stroke again ([`Model::advance`])
    peek: Option<u32>,
    /// The text locked in ahead of the run (a lone `+`), which the run adds to
    locked: Option<String>,
    /// `before[i]`: the beam before stroke `i` (so `before[run.len()]` is the end)
    before: Vec<Vec<St>>,
    /// The pieces found so far, and how many there were before each stroke
    arena: Vec<(u32, Piece)>,
    arena_at: Vec<usize>,
    /// Whether each stroke is a hard suffix chord's, never read as sounds
    hard: Vec<bool>,
    hard_until_at: Vec<usize>,
}

impl Scratch {
    fn new(nodes: usize) -> Self {
        Self {
            slots: SlotMap::new(nodes),
            deadline: None,
            budget: None,
            step_budget: None,
            expired: false,
            done: 0,
            names: None,
            memo: None,
            partial: None,
            best: u32::MAX,
            beam: scratch::Spill::default(),
            roots: Vec::new(),
            frontier: scratch::Spill::default(),
            next: scratch::Spill::default(),
            pool: Vec::new(),
            gathered: Vec::new(),
            ends: Vec::new(),
            drop_cut: false,
            checks: 0,
            runs: Vec::new(),
            steps: 0,
            folded: Vec::new(),
            trace: false,
            trail: Vec::new(),
            alts: Vec::new(),
            stroke_at: 0,
        }
    }

    /// How many strokes this working memory has read in all (each stroke of each run once,
    /// except the ones read again because the run changed under them).
    #[cfg(test)]
    #[must_use]
    pub const fn steps_taken(&self) -> usize {
        self.steps
    }
    fn begin(&mut self) {
        // (Board) The beam's stamp is the slot table's own business
        self.slots.begin();
    }
    /// Start building a beam.
    fn begin_beam(&mut self) {
        self.begin();
        self.best = u32::MAX;
        self.beam.begin();
        self.roots.clear();
    }
    /// A candidate for the beam being built: the root's are kept apart, every other node once.
    #[inline]
    fn candidate(&mut self, s: St) {
        self.best = self.best.min(s.cost);
        if s.node == 0 {
            self.roots.push(s);
        } else {
            self.offer_new(s);
        }
    }
    /// (Board) [`Self::candidate`] for a position known not to be the root.
    // Part of the beam's inner loops: left to the compiler it stays a call there, 4 % more instructions a stroke
    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn candidate_below(&mut self, s: St) {
        self.best = self.best.min(s.cost);
        self.offer_new(s);
    }
    /// A state that has used the stroke beats one that has not at the same cost.
    // Part of the beam's inner loops: left to the compiler it stays a call there, 4 % more instructions a stroke
    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn offer_new(&mut self, s: St) -> Offer {
        let at = self.beam.len() as u32;
        let (held_at, new) = self.slots.find_or_insert(s.node, at);
        if new {
            self.beam.push(s);
            return Offer::New;
        }
        let held = &mut self.beam[held_at as usize];
        if s.cost < held.cost || (s.cost == held.cost && s.used && !held.used) {
            *held = s;
            Offer::Better
        } else {
            Offer::Worse
        }
    }
}

/// One reading of a run: its text, its cost and its pieces.
#[derive(Clone, Debug)]
pub struct Reading {
    pub text: String,
    pub cost: u32,
    pub pieces: Vec<String>,
    /// What the pieces' rarity added to the cost
    pub rarity: u32,
    /// A known outline followed by nothing but suffix chords: the word you know, with endings
    pub composed: bool,
    /// One known outline that is the whole run (the word it is, struck as taught), or one followed
    /// only by suffix chords of which one is hard (that word, the endings glued on)
    pub exact: bool,
    /// How many word pieces after the first were joined on, each at [`PIECE`]
    pub joins: u32,
    /// Built with morphemes (prefixes before one word, suffixes after it)
    pub morphemic: bool,
    /// Built as English builds a word ([`Model::built`]): priced at [`BUILT`], not [`NONWORD`]
    pub built: bool,
    /// Ends on a prefix: never the run's reading, only a way on to one
    pub open: bool,
    /// What the word before the run took off its cost in the ranking, in tenths of a point
    /// ([`Model::solve_in`]; negative: added); `cost` itself is unchanged
    pub context: i32,
    /// Where its strokes' readings are in the tracing scratch's trail ([`Model::groups_after`])
    trail: u32,
}

pub struct Model<'a, S: Store<'a> = Mapped> {
    sound_names: Vec<String>,
    sound_spelling: Vec<String>,
    /// Whether each sound is a vowel
    sound_vowel: Vec<bool>,
    loose: u64,
    confusable: Vec<u64>,
    onset: Vec<(u32, Vec<u8>)>,
    coda: Vec<(u32, Vec<u8>)>,
    /// What reading each chord costs: a chord the rules give a sound only for a spelling (`T.ed`
    /// on `-D`, `NG.ing` on `-G`) costs a little, since the trie does not know the spelling
    onset_cost: Vec<u32>,
    coda_cost: Vec<u32>,
    vowel_readings: Vec<(u32, u8, u8)>,
    /// Vowel entries whose keys reach into the right hand (`ER` is `UR`): keys, sound, letters
    vowel_right: Vec<(u32, u8, u8)>,
    /// `[[prefix]]` chords (`ex-` is `KP`), read on a run's first stroke: keys, and each way of
    /// saying the prefix as tokens
    prefixes: Vec<(u32, Vec<Vec<Tok>>)>,
    /// By the vowel keys ([`vowel_index`]): the sounds they write as heard, the sounds they
    /// write only as some spelling, and (by keys and sound) those spellings' letters
    heard: [u64; 16],
    spelled_any: [u64; 16],
    spelled: Vec<Vec<u8>>,
    vowel_coda: Vec<(u32, u8, u8, u8)>,
    /// Suffix chords and their text, and whether the chord is the hard one (the star on its
    /// first stroke, `+*-D`, the suffix sheet's own entry): always the suffix, never read as
    /// sounds. The plain chord (`+-D`) is one reading among the stroke's others.
    suffixes: Vec<(u32, String, bool)>,
    two_suffixes: Vec<(u32, u32, String, bool)>,
    spelling: Vec<(u32, String)>,
    /// The known outlines by their strokes (without the join key), each the first of its strokes
    stems: Table<'a, S>,
    stem_outlines: Lists<'a, S>,
    stem_text: Texts<'a, S>,
    /// A known outline's word's rarity, as a word's
    stem_cost: S::Col<u32>,
    /// Where a known outline's word's sounds end in the trie, to carry on into a longer word
    stem_nodes: Lists<'a, S>,
    max_stem: usize,
    /// `R` and `ER`: an R-coloured vowel is often struck as the `-R` key (`PHART`, *mat-er-*)
    r_sound: u8,
    er_sound: u8,
    words: Texts<'a, S>,
    word_cost: S::Col<u32>,
    /// Every word's text, to tell a reading of several pieces that spells a real word from one that does not
    known: Table<'a, S>,
    /// Real words past the lexicon, as `(spelling_hash, rank)` sorted (two columns): what pieces may spell
    spelling_hashes: S::Col<u64>,
    spelling_ranks: S::Col<u32>,
    /// Where each run of spellings by a hash's top [`SPELLING_BUCKET_BITS`] bits starts in
    /// `spellings` (and one past the last): a lookup searches a handful, not the whole table
    spelling_buckets: S::Col<u32>,
    /// The morphemes are `words[first_morpheme..]`, each a prefix or a suffix
    first_morpheme: u32,
    morpheme_prefix: Vec<bool>,
    /// Whether each suffix chord, and each two-stroke one, writes a suffix morpheme (*-ist*,
    /// *-ation*): what may follow it is what may follow that morpheme
    chord_morpheme: (Vec<bool>, Vec<bool>),
    /// The trie's nodes and one past the last, whose `first` ends the last node's children ([`Node`]);
    /// node `n`'s words are `ends[end_start[n]..end_start[n + 1]]`
    /// (Board) [`Hot`] words, one a node
    hot: S::Col<u32>,
    /// (Board) Count blocks: the first child of every [`COUNT_BLOCK`]th node, then a byte a node, how many children
    /// it has ([`COUNT_BIG`]: in `big`, sorted by node)
    cold: S::Col<[u32; 4]>,
    big: Vec<(u32, u32)>,
    /// (Board) The root's lookahead and gap
    root: (u8, u8),
    end_start: S::Col<u32>,
    /// (Board) The edge masks, in memory
    masks: Vec<u64>,
    /// (Board) What matching each consonant sound against an edge costs, by the edge's [`Hot::key`]: 256 bytes a
    /// sound ([`NO_MATCH`]: it does not match), worked out once at open. Empty when a cost does not fit a byte.
    ctab: Vec<u8>,
    /// What ends at each node, `(word, extra)` in two columns
    ends_word: S::Col<u32>,
    ends_extra: S::Col<u8>,
    context: Context<'a, S>,
    /// The name lane's model (`#/` then a name's outline): a model of its own over the names alone,
    /// never consulted for any other run
    names: Option<Box<Self>>,
    /// Names written other than first letter capital (`McDonald`), by lowercase key, sorted
    shown: Vec<(String, String)>,
    rel: u32,
    /// Positions kept per step ([`BEAM`] by default)
    beam: usize,
    c: Costs,
    /// (Board) The packer found no text a reading is made of that begins as a macro does ([`Model::plain`])
    plain: bool,
}

/// The web's bigram counts, as the context rule reads them: every word that is a pair's first or
/// second, with log2 of how often it is each (`left`, `right`, in quarter bits, 0 when never),
/// and each first word's pairs (`rows`, by the second word's id, sorted) with their pointwise
/// mutual information in quarter bits. Everything is worked out by the packer: the decoder adds
/// and compares whole numbers only, so a plugin answers exactly as lyk does.
struct Context<'a, S: Store<'a>> {
    words: Texts<'a, S>,
    table: Option<Table<'a, S>>,
    left: S::Col<u8>,
    right: S::Col<u8>,
    rows: S::Col<u32>,
    next: S::Col<u32>,
    pmi: S::Col<i8>,
    /// log2(the count taken for a pair the list lacks, times every pair's count), in quarter bits
    unseen: u32,
}

impl<'a, S: Store<'a>> Context<'a, S> {
    fn id(&self, word: &str) -> Option<u32> {
        self.table.as_ref()?.get(spelling_hash(word), |id| {
            *self.words.get(id as usize) == *word
        })
    }

    /// The pointwise mutual information of `prev` then `word`, in quarter bits: as listed, or for
    /// a pair the list lacks, what the count it fell short of gives, but never above 0. 0 when
    /// `word` is no pair's second word (too rare on the web to say).
    fn pmi(&self, prev: u32, word: &str) -> i32 {
        let Some(id) = self.id(word) else { return 0 };
        let right = self.right.get(id as usize);
        if right == 0 {
            return 0;
        }
        let row = self.rows.get(prev as usize) as usize..self.rows.get(prev as usize + 1) as usize;
        let unseen = || {
            (self.unseen.cast_signed() - i32::from(self.left.get(prev as usize)) - i32::from(right))
                .min(0)
        };
        self.next
            .slice(row.clone())
            .binary_search(&id)
            .map_or_else(|_| unseen(), |at| i32::from(self.pmi.get(row.start + at)))
    }
}

pub(crate) struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let bytes = self.b[self.at..self.at + N].try_into().unwrap_or([0; N]);
        self.at += N;
        bytes
    }
    const fn u8(&mut self) -> u8 {
        self.at += 1;
        self.b[self.at - 1]
    }
    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.take())
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take())
    }
    fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.take())
    }
    fn text(&mut self) -> Cow<'a, str> {
        let n = self.u16() as usize;
        self.at += n;
        String::from_utf8_lossy(&self.b[self.at - n..self.at])
    }
    fn str(&mut self) -> String {
        self.text().into_owned()
    }
    /// `n` rows of `size` bytes each: a table read in one go, not a field at a time.
    fn rows(&mut self, n: usize, size: usize) -> core::slice::ChunksExact<'a, u8> {
        self.at += n * size;
        self.b[self.at - n * size..self.at].chunks_exact(size)
    }
    fn bytes(&mut self) -> Vec<u8> {
        let n = self.u8() as usize;
        self.at += n;
        self.b[self.at - n..self.at].to_vec()
    }
}

/// The little-endian number in a row's bytes `at..at + N`.
fn le<const N: usize>(row: &[u8], at: usize) -> [u8; N] {
    row[at..at + N].try_into().unwrap_or([0; N])
}

/// Strings end to end in one buffer, each by its number: the words and the known outlines'
/// words, without a heap allocation apiece.
///
/// (Board: the pool is a `&str` when the image is mapped whole ([`Mapped`]), else read through a page window and a
/// text comes out as a [`Txt`], borrowed or copied, never a reference into a page.)
#[derive(Clone, Copy)]
struct Texts<'a, S: Store<'a>> {
    pool: S::Pool,
    ends: S::Col<u32>,
}

impl<'a, S: Store<'a>> Texts<'a, S> {
    fn len(&self) -> usize {
        self.ends.len()
    }
    /// The length of text `at`, in bytes.
    #[inline]
    fn len_of(&self, at: usize) -> usize {
        (self.ends.get(at) - at.checked_sub(1).map_or(0, |before| self.ends.get(before))) as usize
    }
    /// Text `at`.
    #[inline]
    fn get(&self, at: usize) -> S::Text {
        let start = at
            .checked_sub(1)
            .map_or(0, |before| self.ends.get(before) as usize);
        S::text(self.pool, start..self.ends.get(at) as usize)
    }
}

/// Lists end to end in one buffer, each by its number: the known outlines and where their words
/// end in the trie.
#[derive(Clone, Copy)]
struct Lists<'a, S: Store<'a>> {
    items: S::Col<u32>,
    ends: S::Col<u32>,
}

impl<'a, S: Store<'a>> Lists<'a, S> {
    #[inline]
    fn get(&self, at: usize) -> S::Col<u32> {
        let start = at
            .checked_sub(1)
            .map_or(0, |before| self.ends.get(before) as usize);
        self.items.slice(start..self.ends.get(at) as usize)
    }
}

/// A hash table of ids whose keys are kept elsewhere (a word's text, an outline's strokes): each
/// slot holds an id plus one (0 is empty), placed by the top bits of its key's hash and probed
/// on from there, and a lookup checks the key itself. Built once, never a heap allocation a key.
#[derive(Clone, Copy)]
struct Table<'a, S: Store<'a>> {
    slots: S::Col<u32>,
    shift: u32,
}

impl<'a, S: Store<'a>> Table<'a, S> {
    /// The slot of the id whose key `same` says it is, or the empty one where it would go.
    fn find(&self, hash: u64, same: impl Fn(u32) -> bool) -> usize {
        // Mixed first (SplitMix64's finish), so every bit of the hash moves the slot
        let mut mixed = (hash ^ (hash >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        let mut at = ((mixed ^ (mixed >> 31)) >> self.shift) as usize;
        loop {
            match self.slots.get(at) {
                0 => return at,
                id if same(id - 1) => return at,
                _ => at = (at + 1) & (self.slots.len() - 1),
            }
        }
    }
    fn get(&self, hash: u64, same: impl Fn(u32) -> bool) -> Option<u32> {
        self.slots.get(self.find(hash, same)).checked_sub(1)
    }
}

/// An outline's key in the table of known outlines (FNV-1a over its strokes).
fn outline_hash(strokes: impl Iterator<Item = u32>) -> u64 {
    strokes.fold(0xcbf2_9ce4_8422_2325, |h, s| {
        (h ^ u64::from(s)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The table of spellings is searched by the top this many bits of a spelling's hash first.
const SPELLING_BUCKET_BITS: u32 = 16;

/// The blob's first bytes and format version: `pack.rs` writes what `Model::load` reads.
pub const MAGIC: &[u8; 4] = b"LYKS";
pub const VERSION: u32 = 12;

/// The word a context ends on, as the bigram table keys it: lowercase, `<s>` at a sentence's
/// start. `None` when nothing in the context says what came just before:
///
/// - an empty context (keymux's wall: the text before is unknown), or one of nothing but spaces;
/// - after other punctuation (`,` `;` `:` `-` `(` and the rest): the bigram counts hold words only;
/// - a word that runs back to the start of a full context ([`CONTEXT_BYTES`]): it may be cut.
///
/// After `.`, `!` or `?` (closing quotes and brackets after it skipped) it is `<s>`. A word is the
/// letters, digits and apostrophes before the end (spaces skipped); with an apostrophe, the part
/// after the last one (the web counts split *don't* as *don* *t*), or before it when nothing
/// follows (*dogs'*).
pub fn previous_word(context: &str) -> Option<String> {
    let text = context.trim_end();
    let text = text.trim_end_matches(['"', '\'', '\u{201d}', '\u{2019}', ')', ']', '}']);
    if text.ends_with(['.', '!', '?']) {
        return Some("<s>".to_owned());
    }
    let text = context.trim_end();
    let is_word = |c: char| c.is_alphanumeric() || c == '\'' || c == '\u{2019}';
    let start = text.rfind(|c: char| !is_word(c)).map_or(0, |at| {
        at + text[at..].chars().next().map_or(1, char::len_utf8)
    });
    let word = &text[start..];
    if word.is_empty() || (start == 0 && context.len() >= CONTEXT_BYTES) {
        return None;
    }
    let word = word.trim_matches(['\'', '\u{2019}']);
    let word = word.rsplit(['\'', '\u{2019}']).next().unwrap_or(word);
    (!word.is_empty()).then(|| word.to_lowercase())
}

/// `run` with each `+*` (the join key and the star alone) put on the stroke before it as its star:
/// the star struck late, `+-T` then `+*` is `+*T`.
fn late_stars(run: &[u32]) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::with_capacity(run.len());
    for &stroke in run {
        match out.last_mut() {
            Some(before) if stroke == JOIN | STAR => *before |= STAR,
            _ => out.push(stroke),
        }
    }
    out
}

/// Where the last lone `+` (the join key alone) is in `run`, after its first stroke: it locks in
/// what the strokes before it type, and the strokes after it add to that.
fn last_lock(run: &[u32]) -> Option<usize> {
    run.iter()
        .skip(1)
        .rposition(|&s| s == JOIN)
        .map(|at| at + 1)
}

/// A spelling's key in the table of real words past the lexicon (FNV-1a, 64 bits): the packer and
/// the decoder hash alike, natively and in wasm.
#[must_use]
pub fn spelling_hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

impl<'a, S: Store<'a>> Model<'a, S> {
    /// Whether word id `w` is a morpheme, and if so whether a prefix.
    fn morpheme(&self, w: u32) -> Option<bool> {
        w.checked_sub(self.first_morpheme)
            .map(|m| self.morpheme_prefix[m as usize])
    }

    /// What the piece at `back` (in `arena`) lets follow it.
    #[inline]
    fn after(&self, arena: &[(u32, Piece)], back: u32) -> After {
        let short = |len: usize| {
            if len < MORPHEME_WORD_LETTERS {
                After::Short
            } else {
                After::Other
            }
        };
        match arena.get(back as usize) {
            None => After::Start,
            Some(&(_, Piece::Morpheme(w))) => {
                if self.morpheme(w) == Some(true) {
                    After::Prefix
                } else {
                    After::Suffix
                }
            }
            Some(&(_, Piece::Suffix(s))) => {
                if self.chord_morpheme.0[s as usize] {
                    After::Suffix
                } else {
                    After::Chord
                }
            }
            Some(&(_, Piece::TwoSuffix(s))) => {
                if self.chord_morpheme.1[s as usize] {
                    After::Suffix
                } else {
                    After::Chord
                }
            }
            Some(&(_, Piece::Word(w))) => short(self.words.len_of(w as usize)),
            Some(&(_, Piece::Stem(s) | Piece::Slip(s))) => short(self.stem_text.len_of(s as usize)),
            Some((_, Piece::Locked)) => After::Other,
        }
    }

    /// The kinds of piece ([`BELOW_WORD`] and the rest) that may come after the piece at `back`: a
    /// path into the trie only goes where one of them ends.
    #[inline]
    fn may_follow(&self, arena: &[(u32, Piece)], back: u32) -> u8 {
        match self.after(arena, back) {
            After::Start | After::Prefix => BELOW_WORD | BELOW_PREFIX,
            After::Suffix | After::Other => BELOW_WORD | BELOW_SUFFIX,
            After::Chord | After::Short => BELOW_WORD,
        }
    }

    /// [`Self::may_follow`], remembering the last piece asked about in `seen`: a beam's positions
    /// mostly come in runs after the same piece.
    #[inline]
    fn may_follow_seen(
        &self,
        arena: &[(u32, Piece)],
        back: u32,
        seen: &mut Option<(u32, u8)>,
    ) -> u8 {
        match *seen {
            Some((last, may)) if last == back => may,
            _ => {
                let may = self.may_follow(arena, back);
                *seen = Some((back, may));
                may
            }
        }
    }

    /// What joining `text` (a word or a known outline's) on costs: nothing first, a morpheme's join
    /// after a prefix, a piece's after anything else. `None`: after a prefix, too short a word.
    fn join_cost(&self, after: After, text: &str) -> Option<u32> {
        match after {
            After::Start => Some(0),
            After::Prefix => (text.len() >= MORPHEME_WORD_LETTERS).then_some(self.c.morpheme_piece),
            _ => Some(self.c.piece),
        }
    }

    /// What joining morpheme `w` on costs, `None` where it may not go: a prefix starts the run or
    /// follows a prefix, a suffix follows a word long enough or another suffix morpheme.
    const fn morpheme_cost(&self, after: After, prefix: bool) -> Option<u32> {
        match (prefix, after) {
            (true, After::Start) => Some(0),
            (true, After::Prefix) | (false, After::Other | After::Suffix) => {
                Some(self.c.morpheme_piece)
            }
            _ => None,
        }
    }

    /// The word whose text is `text`, if the lexicon has it.
    fn known(&self, text: &str) -> Option<u32> {
        self.known.get(spelling_hash(text), |id| {
            *self.words.get(id as usize) == *text
        })
    }

    /// The known outline whose strokes (without the join key) are `strokes`, if there is one.
    fn stem(&self, strokes: &(impl Iterator<Item = u32> + Clone)) -> Option<u32> {
        self.stems.get(outline_hash(strokes.clone()), |id| {
            self.stem_outlines
                .get(id as usize)
                .iter()
                .eq(strokes.clone())
        })
    }

    /// A real word past the lexicon's rank, when `text` is one (the table of spellings).
    fn spelled_rank(&self, text: &str) -> Option<u32> {
        let hash = spelling_hash(text);
        let bucket = (hash >> (64 - SPELLING_BUCKET_BITS)) as usize;
        let start = self.spelling_buckets.get(bucket) as usize;
        let run = self
            .spelling_hashes
            .slice(start..self.spelling_buckets.get(bucket + 1) as usize);
        run.binary_search(&hash)
            .ok()
            .map(|at| self.spelling_ranks.get(start + at))
    }
}

/// A word's rarity by its rank, `weight` ([`RANK_WEIGHT_TENTHS`]) tenths of a point a doubling.
fn rank_cost(rank: u32, weight: u32) -> u32 {
    let log2 = libm::log2(f64::from(rank + 2));
    libm::round(log2 * f64::from(weight) / 10.0) as u32
}

impl<'a, S: Store<'a>> Model<'a, S> {
    /// The small tables at the start of a LYKS blob (sounds, chord tables, vowels, suffixes, spelling, prefixes),
    /// read as `Model::load` reads them; `r.at` ends where the known outlines start.
    pub(crate) fn small(r: &mut Reader<'_>, c: Costs) -> Option<Small> {
        let n = r.u16() as usize;
        let mut sound_names = Vec::with_capacity(n);
        let mut sound_spelling = Vec::with_capacity(n);
        let mut sound_vowel = Vec::with_capacity(n);
        for _ in 0..n {
            sound_names.push(r.str());
            sound_spelling.push(r.str());
            sound_vowel.push(r.u8() != 0);
        }
        let loose = r.u64();
        let r_sound = r.u8();
        let er_sound = r.u8();
        let confusable = (0..n).map(|_| r.u64()).collect();
        let chords = |r: &mut Reader| -> (Vec<(u32, Vec<u8>)>, Vec<u32>) {
            let n = r.u32() as usize;
            (0..n)
                .map(|_| ((r.u32(), r.bytes()), u32::from(r.u8())))
                .unzip()
        };
        let (onset, onset_cost) = chords(r);
        let (coda, coda_cost) = chords(r);
        let n = r.u32() as usize;
        let (vowel_right, vowel_readings): (Vec<VowelReading>, Vec<VowelReading>) = (0..n)
            .map(|_| (r.u32(), r.u8(), r.u8()))
            .partition(|v| v.0 & (RIGHT | STAR) != 0);
        let mut heard = [0u64; 16];
        let mut spelled_any = [0u64; 16];
        let mut spelled = vec![Vec::new(); 16 * 64];
        for &(keys, sound, letters) in &vowel_readings {
            let k = vowel_index(keys);
            if letters == 0 {
                heard[k] |= 1 << sound;
            } else {
                spelled_any[k] |= 1 << sound;
                spelled[k * 64 + sound as usize].push(letters);
            }
        }
        // The weak-vowel key's slot hears every vowel sound
        heard[vowel_index(WEAK_VOWEL)] = sound_vowel
            .iter()
            .enumerate()
            .filter(|(_, v)| **v)
            .fold(0, |m, (s, _)| m | (1u64 << s));
        let n = r.u32() as usize;
        let vowel_coda = (0..n).map(|_| (r.u32(), r.u8(), r.u8(), r.u8())).collect();
        let n = r.u32() as usize;
        let suffixes: Vec<(u32, String, bool)> =
            (0..n).map(|_| (r.u32(), r.str(), r.u8() != 0)).collect();
        let n = r.u32() as usize;
        let two_suffixes: Vec<(u32, u32, String, bool)> = (0..n)
            .map(|_| (r.u32(), r.u32(), r.str(), r.u8() != 0))
            .collect();
        let n = r.u32() as usize;
        let spelling = (0..n).map(|_| (r.u32(), r.str())).collect();
        let n = r.u32() as usize;
        let prefixes = (0..n)
            .map(|_| {
                let keys = r.u32();
                let ways = (0..r.u8())
                    .map(|_| {
                        (0..r.u8())
                            .map(|_| (r.u8(), r.u8()))
                            .map(|(sound, vowel)| {
                                if vowel != 0 {
                                    Tok::S(sound, 0)
                                } else {
                                    Tok::C(sound)
                                }
                            })
                            .collect()
                    })
                    .collect();
                (keys, ways)
            })
            .collect();
        let _ = c;
        (r.at <= r.b.len()).then_some(Small {
            sound_names,
            sound_spelling,
            sound_vowel,
            loose,
            confusable,
            onset,
            coda,
            onset_cost,
            coda_cost,
            vowel_readings,
            vowel_right,
            prefixes,
            heard,
            spelled_any,
            spelled,
            vowel_coda,
            suffixes,
            two_suffixes,
            spelling,
            r_sound,
            er_sound,
        })
    }

    /// (Board) Whether every answer is plain text: nothing a reading is made of (a word, a known outline's text, a
    /// suffix, a sound's or a key's spelling, a name; the name lane's too) begins with `=`, `{:` or `{*`, so no
    /// answer is one of a dictionary's macros (keymux's `mapping_to_macro`). The packer looked at every text (the
    /// image's header flag).
    pub const fn plain(&self) -> bool {
        self.plain
    }

    pub const fn word_count(&self) -> usize {
        self.first_morpheme as usize
    }
    pub fn node_count(&self) -> usize {
        self.hot.len()
    }
    /// A trie's edges, one into each node but the root.
    pub fn edge_count(&self) -> usize {
        self.hot.len() - 1
    }

    // --- Reading strokes ---

    /// Every way to cover `bits` exactly with chords from `table`, each as the chords used in key
    /// order (a chord's place is its lowest key that is not the star).
    fn covers(bits: u32, table: &[(u32, Vec<u8>)], cap: usize) -> Vec<Vec<usize>> {
        fn go(
            bits: u32,
            table: &[(u32, Vec<u8>)],
            cur: &mut Vec<usize>,
            out: &mut Vec<Vec<usize>>,
            cap: usize,
        ) {
            if out.len() >= cap {
                return;
            }
            if bits == 0 {
                out.push(cur.clone());
                return;
            }
            let low = 1u32 << bits.trailing_zeros();
            for (i, (keys, _)) in table.iter().enumerate() {
                if *keys != 0 && keys & low != 0 && keys & !bits == 0 {
                    cur.push(i);
                    go(bits & !keys, table, cur, out, cap);
                    cur.pop();
                }
            }
        }
        let mut out = Vec::new();
        go(bits, table, &mut Vec::new(), &mut out, cap);
        for cover in &mut out {
            cover.sort_by_key(|&i| {
                let k = table[i].0 & !STAR;
                if k == 0 { 0 } else { k.trailing_zeros() }
            });
        }
        out
    }

    fn vowel_letters_of(&self, vowel_bits: u32) -> bool {
        self.vowel_readings.iter().any(|&(k, _, _)| k == vowel_bits)
    }

    /// The right bank's readings (vowel and coda), each a token list and its cost.
    fn right_readings(&self, vowel_bits: u32, right_all: u32) -> Vec<(Vec<Tok>, u32)> {
        self.right_readings_grouped(vowel_bits, right_all, None)
    }

    /// [`Self::right_readings`], and with `groups` each reading's key groups beside it (the vowel
    /// keys and each chord of two keys or more, the star left out): only when tracing.
    fn right_readings_grouped(
        &self,
        vowel_bits: u32,
        right_all: u32,
        mut groups: Option<&mut Vec<Vec<u32>>>,
    ) -> Vec<(Vec<Tok>, u32)> {
        let mut out = Vec::new();
        let star = right_all & STAR != 0;
        let mut group = |chords: &mut dyn Iterator<Item = u32>| {
            if let Some(groups) = groups.as_deref_mut() {
                let mut found: Vec<u32> = core::iter::once(vowel_bits)
                    .chain(chords)
                    .map(|k| k & !STAR)
                    .filter(|k| k.count_ones() >= 2)
                    .collect();
                found.dedup();
                groups.push(found);
            }
        };
        for (right, extra) in [(right_all, 0), (right_all & !STAR, self.c.marker)] {
            if extra > 0 && !star {
                continue;
            }
            // A vowel and the consonant after it on the keys together (`AR`, `OPBG`)
            for &(combo, v, letters, c) in &self.vowel_coda {
                let combo_right = combo & (RIGHT | STAR);
                if combo & VOWELS == vowel_bits
                    && vowel_bits != 0
                    && right & combo_right == combo_right
                {
                    for cover in Self::covers(right & !combo_right, &self.coda, COVERS) {
                        let cost: u32 = cover.iter().map(|&i| self.coda_cost[i]).sum();
                        let mut placed: Vec<(u32, Vec<u8>)> = cover
                            .iter()
                            .map(|&i| (place(self.coda[i].0), self.coda[i].1.clone()))
                            .collect();
                        placed.push((place(combo_right), vec![c]));
                        placed.sort_by_key(|p| p.0);
                        let coda: Vec<u8> = placed.into_iter().flat_map(|p| p.1).collect();
                        let mut toks = vec![Tok::S(v, letters)];
                        toks.extend(coda.iter().map(|&s| Tok::C(s)));
                        out.push((toks, extra + cost));
                        group(&mut cover.iter().map(|&i| self.coda[i].0).chain([combo_right]));
                    }
                }
            }
            // A vowel whose own keys reach into the right hand (`UR` for ER)
            for &(combo, v, letters) in &self.vowel_right {
                let combo_right = combo & (RIGHT | STAR);
                if combo & VOWELS == vowel_bits && right & combo_right == combo_right {
                    for cover in Self::covers(right & !combo_right, &self.coda, COVERS) {
                        let cost: u32 = cover.iter().map(|&i| self.coda_cost[i]).sum();
                        let mut toks = vec![Tok::S(v, letters)];
                        toks.extend(
                            cover
                                .iter()
                                .flat_map(|&i| self.coda[i].1.iter().map(|&s| Tok::C(s))),
                        );
                        out.push((toks, extra + cost));
                        group(&mut cover.iter().map(|&i| self.coda[i].0).chain([combo_right]));
                    }
                }
            }
            if vowel_bits != 0 && !self.vowel_letters_of(vowel_bits) {
                continue;
            }
            for cover in Self::covers(right, &self.coda, COVERS) {
                let cost: u32 = cover.iter().map(|&i| self.coda_cost[i]).sum();
                let coda: Vec<u8> = cover
                    .iter()
                    .flat_map(|&i| self.coda[i].1.iter().copied())
                    .collect();
                let mut toks = Vec::new();
                if vowel_bits != 0 {
                    toks.push(Tok::V(vowel_bits));
                }
                toks.extend(coda.iter().map(|&s| Tok::C(s)));
                out.push((toks, extra + cost));
                group(&mut cover.iter().map(|&i| self.coda[i].0));
            }
        }
        out
    }

    /// The key groups of the reading `toks` of `stroke` (a stroke's readings as [`Self::readings`]
    /// lists them, `first` whether it starts the run): each chord of two keys or more that wrote
    /// one sound, and the vowel keys, as the decoder read them. `None` if no way of reading the
    /// stroke gives exactly those sounds.
    fn groups_of(&self, stroke: u32, first: bool, toks: &[Tok]) -> Option<Vec<u32>> {
        // The vowel key's vowel is no group of keys
        let toks = if stroke & WEAK != 0 {
            toks.strip_prefix(&[Tok::V(WEAK_VOWEL)]).unwrap_or(toks)
        } else {
            toks
        };
        let bits = stroke & !(JOIN | SPELL | WEAK | NUMBER);
        let left = bits & LEFT;
        let toks: Vec<Tok> = toks.iter().copied().filter(|&t| t != FOLD).collect();
        let sorted = |t: &[Tok]| {
            let mut t = t.to_vec();
            t.sort();
            t
        };
        // Each way of covering the left bank: its sounds and its chords, a prefix chord first
        let mut onsets: Vec<(Vec<Tok>, Vec<u32>)> = Vec::new();
        let cover_of = |left: u32| -> Vec<(Vec<Tok>, Vec<u32>)> {
            Self::covers(left, &self.onset, COVERS)
                .into_iter()
                .map(|cover| {
                    (
                        cover
                            .iter()
                            .flat_map(|&i| self.onset[i].1.iter().map(|&s| Tok::C(s)))
                            .collect(),
                        cover.iter().map(|&i| self.onset[i].0).collect(),
                    )
                })
                .collect()
        };
        onsets.extend(cover_of(left));
        if first {
            for (keys, ways) in &self.prefixes {
                if left & keys == *keys {
                    for (rest, chords) in cover_of(left & !keys) {
                        for way in ways {
                            let mut t = way.clone();
                            t.extend_from_slice(&rest);
                            onsets.push((
                                t,
                                core::iter::once(*keys)
                                    .chain(chords.iter().copied())
                                    .collect(),
                            ));
                        }
                    }
                }
            }
        }
        let mut rights = Vec::new();
        let right_toks =
            self.right_readings_grouped(bits & VOWELS, bits & (RIGHT | STAR), Some(&mut rights));
        // The consonants of a left-hand stroke after the first are in any order, the coda's too
        let loose = !first && bits & VOWELS == 0 && bits & (RIGHT | STAR) == 0;
        for (onset, chords) in &onsets {
            let n = onset.len();
            if n > toks.len()
                || (if loose {
                    sorted(&toks[..n]) != sorted(onset)
                } else {
                    toks[..n] != onset[..]
                })
            {
                continue;
            }
            for ((right, _), right_groups) in right_toks.iter().zip(&rights) {
                if sorted(&toks[n..]) == sorted(right) {
                    let mut out: Vec<u32> = chords
                        .iter()
                        .map(|k| k & !STAR)
                        .filter(|k| k.count_ones() >= 2)
                        .collect();
                    out.extend(right_groups.iter().copied());
                    return Some(out);
                }
            }
        }
        None
    }

    /// Every reading of one stroke as sound tokens, with what each costs, cheapest first.
    fn readings(&self, stroke: u32, first: bool) -> Vec<(Vec<Tok>, u32)> {
        self.readings_kept(stroke, first).0
    }

    /// [`Self::readings`], and the few with a prefix chord that are kept past the cap on them.
    fn readings_kept(&self, stroke: u32, first: bool) -> (Vec<StrokeReading>, Vec<StrokeReading>) {
        let (onsets, plain_onsets, rights) = self.reading_parts(stroke, first);
        let mut out: Vec<(Vec<Tok>, u32)> = Vec::new();
        let mut with_prefix: Vec<(Vec<Tok>, u32)> = Vec::new();
        for (i, (onset, onset_cost)) in onsets.iter().enumerate() {
            for (right, cost) in &rights {
                // The consonants after the vowel in every order, a swap costing what the rules
                // say it does: the keys are in steno order, the sounds need not be
                let at = right
                    .iter()
                    .position(|t| !matches!(t, Tok::C(_)))
                    .map_or(0, |p| p + 1);
                for (coda, order_cost) in self.orders(&right[at..]) {
                    let mut toks: Vec<Tok> = onset.clone();
                    toks.extend_from_slice(&right[..at]);
                    toks.extend(coda);
                    if !toks.is_empty() {
                        let into = if i < plain_onsets {
                            &mut out
                        } else {
                            &mut with_prefix
                        };
                        into.push((toks, cost + order_cost + onset_cost));
                    }
                }
            }
        }
        Self::order_readings(&mut with_prefix);
        // The prefix chord's best readings are kept past the cap on readings: a stroke with dozens
        // of free readings (`STKPAOER`) would otherwise cut *dis-* altogether
        let kept: Vec<(Vec<Tok>, u32)> =
            with_prefix.iter().take(PREFIX_READINGS).cloned().collect();
        out.extend(with_prefix);
        Self::order_readings(&mut out);
        (weak_first(stroke, out), weak_first(stroke, kept))
    }

    /// Cheapest first, and of equal cost the fewest sounds: a big chord read as its plainest
    /// (`STKPWHR` Z L before J DH P), so the cap on readings keeps those
    fn order_readings(v: &mut Vec<(Vec<Tok>, u32)>) {
        v.sort();
        v.dedup_by(|a, b| a.0 == b.0);
        v.sort_by_key(|a| (a.1, a.0.len()));
    }

    /// (Board) [`Self::readings_kept`] as a stroke of a run is read: of the readings only the first `cap` of those
    /// within `slack` of the cheapest, which are all that are tried, in the same order; the kept ones the same.
    /// Listing every reading to throw most away is what a stroke of many keys cannot afford on the brain: each is
    /// a list of its own on the heap, a stroke of thirteen keys has tens of thousands (megabytes, where the brain
    /// has two for everything: an allocation that finds no room is a panic), and listing and sorting them took
    /// longer than reading the stroke. Here every reading's cost and length are worked out first (numbers added,
    /// nothing made), and a reading is made only when it would be among the first `cap` so far.
    fn readings_near(
        &self,
        stroke: u32,
        first: bool,
        slack: u32,
        cap: usize,
    ) -> (Vec<StrokeReading>, Vec<StrokeReading>) {
        let (onsets, plain_onsets, rights) = self.reading_parts(stroke, first);
        // Each right-hand reading's consonants after the vowel in every order, once (not once an onset)
        let codas: Vec<(usize, Vec<StrokeReading>)> = rights
            .iter()
            .map(|(right, _)| {
                let at = right
                    .iter()
                    .position(|t| !matches!(t, Tok::C(_)))
                    .map_or(0, |p| p + 1);
                (at, self.orders(&right[at..]))
            })
            .collect();
        // The first `cap` readings in [`Self::order_readings`]'s order (cost, then length, then the tokens; a
        // reading that comes about in two ways counts at its cheaper) of those from onset `from` on that cost
        // `within` at most
        let select = |from: usize, within: u32, cap: usize| -> Vec<(Vec<Tok>, u32)> {
            let mut best: Vec<(Vec<Tok>, u32)> = Vec::new();
            if cap == 0 {
                return best;
            }
            for (onset, onset_cost) in onsets.iter().skip(from) {
                for (r, (right, cost)) in rights.iter().enumerate() {
                    let len = onset.len() + right.len();
                    if len == 0 {
                        continue;
                    }
                    let (at, orders) = &codas[r];
                    for (coda, order_cost) in orders {
                        let cost = cost + order_cost + onset_cost;
                        if cost > within {
                            continue;
                        }
                        // Not among the first `cap` whatever its tokens are: not made
                        if best.len() == cap
                            && best
                                .last()
                                .is_some_and(|last| (cost, len) > (last.1, last.0.len()))
                        {
                            continue;
                        }
                        let mut toks: Vec<Tok> = Vec::with_capacity(len);
                        toks.extend_from_slice(onset);
                        toks.extend_from_slice(&right[..*at]);
                        toks.extend_from_slice(coda);
                        if let Some(same) = best.iter().position(|b| b.0 == toks) {
                            if best[same].1 <= cost {
                                continue;
                            }
                            best.remove(same);
                        }
                        let place =
                            best.partition_point(|b| (b.1, b.0.len(), &b.0) < (cost, len, &toks));
                        if place < cap {
                            best.insert(place, (toks, cost));
                            best.truncate(cap);
                        }
                    }
                }
            }
            best
        };
        // The cheapest of all: nothing is made for it
        let mut cheapest = u32::MAX;
        for (onset, onset_cost) in &onsets {
            for (r, (right, cost)) in rights.iter().enumerate() {
                if onset.is_empty() && right.is_empty() {
                    continue;
                }
                for (_, order_cost) in &codas[r].1 {
                    cheapest = cheapest.min(cost + order_cost + onset_cost);
                }
            }
        }
        if cheapest == u32::MAX {
            return (Vec::new(), Vec::new());
        }
        // The prefix chord's best readings are kept past the cap on readings ([`Self::readings_kept`])
        let kept = select(plain_onsets, u32::MAX, PREFIX_READINGS);
        let out = select(0, cheapest.saturating_add(slack), cap);
        (weak_first(stroke, out), weak_first(stroke, kept))
    }

    /// (Board) Whether [`Self::readings_near`] gives `stroke` the readings [`Self::readings_kept`] gives it once
    /// those beyond the slack and the cap are dropped, and the same kept ones: for the bench, which asks it of every
    /// stroke of its sample and of strokes of many keys.
    #[doc(hidden)]
    pub fn readings_agree(&self, stroke: u32, first: bool) -> bool {
        let (slack, cap) = (self.c.reading_slack, self.c.max_readings as usize);
        let (mut all, kept) = self.readings_kept(stroke, first);
        let cheapest = all.first().map_or(0, |a| a.1);
        all.retain(|a| a.1 <= cheapest + slack);
        all.truncate(cap);
        (all, kept) == self.readings_near(stroke, first, slack, cap)
    }

    /// What a stroke's readings are made of: the left bank's (the first `.1` of them without a prefix chord), and
    /// the right bank's.
    fn reading_parts(
        &self,
        stroke: u32,
        first: bool,
    ) -> (Vec<StrokeReading>, usize, Vec<StrokeReading>) {
        let bits = stroke & !(JOIN | SPELL | WEAK | NUMBER);
        let left = bits & LEFT;
        let vowel_bits = bits & VOWELS;
        let right_all = bits & (RIGHT | STAR);
        let onset_of = |left: u32| -> Vec<(Vec<Tok>, u32)> {
            Self::covers(left, &self.onset, COVERS)
                .into_iter()
                .map(|cover| {
                    let cost = cover.iter().map(|&i| self.onset_cost[i]).sum();
                    (
                        cover
                            .iter()
                            .flat_map(|&i| self.onset[i].1.iter().map(|&s| Tok::C(s)))
                            .collect(),
                        cost,
                    )
                })
                .collect()
        };
        let mut onsets = onset_of(left);
        let plain_onsets = onsets.len();
        // A prefix chord in the first stroke of a run, its sounds before the rest of the onset
        if first {
            for (keys, ways) in &self.prefixes {
                if left & keys == *keys {
                    for (rest, cost) in onset_of(left & !keys) {
                        for way in ways {
                            let mut toks = way.clone();
                            toks.extend_from_slice(&rest);
                            onsets.push((toks, cost + self.c.prefix));
                        }
                    }
                }
            }
        }
        // A left-hand stroke alone after the first goes on with the word's consonants, which the
        // left bank can strike in steno order only (`STKPWHR`, Z then L, for *curls*' L Z): any
        // order, free, since the keys' order says nothing there
        if !first && vowel_bits == 0 && right_all == 0 {
            onsets = onsets
                .iter()
                .flat_map(|(toks, cost)| {
                    self.orders(toks).into_iter().map(move |(t, _)| (t, *cost))
                })
                .collect();
        }
        let plain_onsets = if first { plain_onsets } else { onsets.len() };
        let rights = self.right_readings(vowel_bits, right_all);
        (onsets, plain_onsets, rights)
    }

    /// `coda` as struck, and (for three consonants or fewer) in every other order with what the
    /// swaps cost.
    fn orders(&self, coda: &[Tok]) -> Vec<(Vec<Tok>, u32)> {
        let mut out = vec![(coda.to_vec(), 0)];
        if coda.len() < 2 || coda.len() > 3 {
            return out;
        }
        let n = coda.len();
        let perms: &[&[usize]] = if n == 2 {
            &[&[1, 0]]
        } else {
            &[&[0, 2, 1], &[1, 0, 2], &[1, 2, 0], &[2, 0, 1], &[2, 1, 0]]
        };
        for p in perms {
            let mut cost = 0;
            for i in 0..n {
                for j in i + 1..n {
                    if p[i] > p[j] {
                        let loose = |t: Tok| matches!(t, Tok::C(s) if self.loose & (1 << s) != 0);
                        cost += if loose(coda[p[i]]) || loose(coda[p[j]]) {
                            self.c.order_loose
                        } else {
                            self.c.order
                        };
                    }
                }
            }
            out.push((p.iter().map(|&i| coda[i]).collect(), cost));
        }
        out
    }

    // --- Matching ---

    fn match_cost(&self, tok: Tok, e: Hot) -> Option<u32> {
        match tok {
            Tok::C(s) => {
                let mask = self.masks[e.class()];
                if e.vowel() {
                    (s == self.r_sound && mask & (1 << self.er_sound) != 0)
                        .then_some(self.c.r_for_er)
                } else if mask & (1 << s) != 0 {
                    Some(0)
                } else if mask & self.confusable[s as usize] != 0 {
                    Some(self.c.sub_consonant)
                } else {
                    None
                }
            }
            Tok::S(s, letters) => e.vowel().then(|| self.vowel_cost(s, letters, e)),
            Tok::V(keys) => {
                if !e.vowel() {
                    return None;
                }
                let mask = self.masks[e.class()];
                let k = vowel_index(keys);
                if mask & self.heard[k] != 0 {
                    return Some(0);
                }
                let mut best = self.c.swap_vowel;
                let mut sounds = mask & self.spelled_any[k];
                while sounds != 0 {
                    let s = sounds.trailing_zeros() as usize;
                    for &letters in &self.spelled[k * 64 + s] {
                        best = best.min(self.vowel_cost(s as u8, letters, e));
                    }
                    sounds &= sounds - 1;
                }
                Some(best)
            }
        }
    }

    fn vowel_cost(&self, sound: u8, letters: u8, e: Hot) -> u32 {
        if self.masks[e.class()] & (1 << sound) == 0 {
            self.c.swap_vowel
        } else if letters == 0 {
            0
        } else if if letters.is_power_of_two() {
            letters == e.letters()
        } else {
            letters & !e.letters() == 0
        } {
            // A single vowel letter only reads a vowel the word spells with that letter alone, as
            // the generator's own letter reading does (`said`'s `ai` is not an `i`)
            self.c.spelled_vowel
        } else {
            self.c.spell_miss
        }
    }

    // --- The beam ---

    /// (Board) Node `n`'s children: the first, and one past the last. One count block read: the first child of the
    /// block's first node, and the counts of the nodes up to `n` in it.
    #[inline]
    fn kids(&self, n: u32) -> (u32, u32) {
        /// The four bytes of a word, each below 128, added up.
        #[inline]
        const fn sum4(w: u32) -> u32 {
            let pairs = (w & 0x00FF_00FF) + ((w >> 8) & 0x00FF_00FF);
            (pairs + (pairs >> 16)) & 0xFFFF
        }
        let block = self.cold.get(n as usize / COUNT_BLOCK);
        let k = n as usize % COUNT_BLOCK;
        // The usual block, no count of 128 or more in it: the counts before `n`'s are added up a word at a time
        // (the loop below takes a step a node, six and a half on average, for every position a step expands)
        if (block[1] | block[2] | block[3]) & 0x8080_8080 == 0 {
            let shift = 8 * (k % 4) as u32;
            let word = block[1 + k / 4];
            let mut first = block[0] + sum4(word & ((1u32 << shift) - 1));
            if k >= 4 {
                first += sum4(block[1]);
            }
            if k >= 8 {
                first += sum4(block[2]);
            }
            return (first, first + ((word >> shift) & 0xFF));
        }
        self.kids_counted(block, n, k)
    }

    /// (Board) [`Self::kids`] a count at a time: a block with a count of 128 or more, or one looked up.
    #[cold]
    #[inline(never)]
    fn kids_counted(&self, block: [u32; 4], n: u32, k: usize) -> (u32, u32) {
        let mut first = block[0];
        let mut count = 0;
        for j in 0..=k {
            first += count;
            count = (block[1 + j / 4] >> (8 * (j % 4))) & 0xFF;
            if count == COUNT_BIG {
                count = self.big_count(n - (k - j) as u32);
            }
        }
        (first, first + count)
    }

    /// (Board) How many children a node with [`COUNT_BIG`] or more has.
    #[cold]
    fn big_count(&self, node: u32) -> u32 {
        self.big
            .binary_search_by_key(&node, |b| b.0)
            .map_or(0, |at| self.big[at].1)
    }

    /// (Board) The root's lookahead and gap, as every position at the root carries them.
    pub(crate) fn root_look_gap(&self) -> (u8, u8) {
        let root = Hot(self.hot.get(0));
        (root.lookahead() as u8, root.gap())
    }

    /// (Board) A consonant sound's table ([`Self::ctab`]), if there is one.
    #[inline]
    fn consonant_table(&self, tok: Tok) -> Option<&[u8; 256]> {
        match tok {
            Tok::C(s) => self
                .ctab
                .get(usize::from(s) * 256..usize::from(s) * 256 + 256)
                .and_then(|table| table.try_into().ok()),
            _ => None,
        }
    }

    /// (Board) [`Self::ctab`]: [`Self::match_cost`] of every consonant sound against every class of edge, vowel
    /// and not. Empty (the beam then asks `match_cost`) when a cost does not fit a byte.
    pub(crate) fn consonant_tables(&self) -> Vec<u8> {
        let mut tab = Vec::new();
        for s in 0..self.confusable.len().min(64) {
            for key in 0..256u32 {
                let cost = if (key & 0x7F) as usize >= self.masks.len() {
                    None
                } else {
                    self.match_cost(Tok::C(s as u8), Hot(key))
                };
                match cost {
                    None => tab.push(NO_MATCH),
                    Some(c) if c < u32::from(NO_MATCH) => tab.push(c as u8),
                    Some(_) => return Vec::new(),
                }
            }
        }
        tab
    }

    /// The candidates as a beam: each trie position once, at its cheapest (the root keeps several,
    /// since each is a different text so far), every sound of the word then skippable up to
    /// [`MAX_DELETES`] in a row (when `skips`),
    /// and only the [`BEAM`] best within [`REL`] of the leader. No sorting: a stamp per trie node
    /// says whether it is in the beam being built.
    fn settle(
        &self,
        sc: &mut Scratch,
        arena: &[(u32, Piece)],
        cands: &[St],
        skips: bool,
    ) -> Vec<St> {
        sc.begin_beam();
        for c in cands {
            sc.candidate(*c);
        }
        self.settle_built(sc, arena, skips)
    }

    /// [`Self::settle`] of the candidates put in `sc` since [`Scratch::begin_beam`].
    fn settle_built(&self, sc: &mut Scratch, arena: &[(u32, Piece)], skips: bool) -> Vec<St> {
        let best = sc.best;
        if best == u32::MAX {
            return Vec::new();
        }
        let mut roots = core::mem::take(&mut sc.roots);
        let mut frontier = core::mem::take(&mut sc.frontier);
        let mut next = core::mem::take(&mut sc.next);
        // Stable: equal-cost roots stay in the order they were found, a fixed order, never the
        // sort's own
        roots.sort_by_key(|r| r.cost);
        roots.truncate(KEEP_ENDS);
        let limit = best + self.rel;
        if skips {
            // (Board) The first round's list is the root's candidates and the beam as they are now, as lyk's copy of
            // them is, but only the positions the round does not pass over (one in seven): what it asks of each as
            // it comes to it, cost and gap against the limit, is asked here, before anything is copied
            frontier.begin();
            for s in roots.iter().chain(sc.beam.iter()) {
                if s.cost <= limit && u32::from(s.gap) <= limit - s.cost {
                    frontier.push(*s);
                }
            }
            let mut seen = None;
            for round in 0..MAX_DELETES {
                next.begin();
                for s in frontier.iter() {
                    if s.cost > limit {
                        continue;
                    }
                    // A word starts with at most one weak sound skipped (the `a-` of *about*):
                    // anything more from the root would be every word's every beginning at once
                    if s.node == 0 && round > 0 {
                        continue;
                    }
                    // No child to skip into within the limit (board: the node's gap is its skip less its
                    // lookahead, exact below 15, and the limit is never 15 above a position: `open` checks)
                    if u32::from(s.gap) > limit - s.cost {
                        continue;
                    }
                    let here = u32::from(s.look);
                    let may = self.may_follow_seen(arena, s.back, &mut seen);
                    each_kid!(self, s.node, |child, e| {
                        if (s.node == 0 && e.drop() > ROOT_DROP) || e.below() & may == 0 {
                            continue;
                        }
                        let cost = s.cost + e.drop() + e.lookahead() - here;
                        if cost <= limit {
                            let skipped = St {
                                node: child,
                                cost,
                                look: e.lookahead() as u8,
                                gap: e.gap(),
                                ..*s
                            };
                            if !matches!(sc.offer_new(skipped), Offer::Worse) {
                                next.push(skipped);
                            }
                        }
                    });
                }
                if next.is_empty() {
                    break;
                }
                core::mem::swap(&mut frontier, &mut next);
            }
        }
        // (Board) The positions within the limit, in the beam's order, in a list of the working memory's own (the
        // skips are done with it); the same choice among them as lyk's, then a list kept for it ([`Scratch::list`])
        // Counted first: two beams of three fit the width as they are and go straight into their list
        let within = sc.beam.iter().filter(|s| s.cost <= limit).count();
        let mut out = sc.list();
        if within <= self.beam {
            out.extend(sc.beam.iter().filter(|s| s.cost <= limit));
        } else {
            frontier.begin();
            for s in sc.beam.iter().filter(|s| s.cost <= limit) {
                frontier.push(*s);
            }
            frontier.select_nth_unstable_by_key(self.beam - 1, |s| s.cost);
            frontier.truncate(self.beam);
            out.extend_from_slice(&frontier);
        }
        // Finished readings are measured against each other, not against half-matched words that
        // may never finish
        let best_root = roots.first().map_or(0, |r| r.cost);
        out.extend(roots.iter().filter(|r| r.cost <= best_root + self.rel));
        (sc.roots, sc.frontier, sc.next) = (roots, frontier, next);
        out
    }

    fn step(&self, sc: &mut Scratch, arena: &[(u32, Piece)], states: &[St], tok: Tok) -> Vec<St> {
        // (Board) Whether there is time left is the walk's question, before it calls this
        sc.begin_beam();
        let table = self.consonant_table(tok);
        let mut seen = None;
        let insert = self.c.insert;
        for s in states {
            // A sound the word does not have; never before any word has started, or a stroke
            // could be skipped outright
            if s.node != 0 {
                sc.candidate_below(St {
                    cost: s.cost + insert,
                    ..*s
                });
            }
            let here = u32::from(s.look);
            let may = self.may_follow_seen(arena, s.back, &mut seen);
            each_kid!(self, s.node, |child, e| {
                if e.below() & may == 0 {
                    continue;
                }
                // (Board) A consonant's cost is its table's, by the edge's class
                let c = match table {
                    Some(table) => {
                        let c = table[e.key()];
                        if c == NO_MATCH {
                            continue;
                        }
                        u32::from(c)
                    }
                    None => match self.match_cost(tok, e) {
                        Some(c) => c,
                        None => continue,
                    },
                };
                // (a child is never the root)
                sc.candidate_below(St {
                    node: child,
                    cost: s.cost + c + e.lookahead() - here,
                    back: s.back,
                    used: true,
                    trail: s.trail,
                    look: e.lookahead() as u8,
                    gap: e.gap(),
                });
            });
        }
        self.settle_built(sc, arena, true)
    }

    /// Push `states` through every reading of a stroke at once: readings that share a first few
    /// tokens share the work of matching them.
    ///
    /// (Board) lyk's walk calls itself for each group of readings that go on with the same token; here the calls
    /// waiting are a list (`stack`), each with the readings it covers (`lo..hi` of `alts`), how many tokens deep it
    /// is and the positions it starts from, so a walk the deadline cuts short stops between two steps with
    /// everything it has done kept ([`Partial`]) and goes on from there when the same run is asked again. The
    /// order of the steps, and of what they put in `out` and `sc.folded`, is the recursion's.
    fn walk(
        &self,
        sc: &mut Scratch,
        arena: &[(u32, Piece)],
        alts: &[(Vec<Tok>, u32)],
        stack: &mut Vec<Frame>,
        out: &mut Vec<St>,
        mut resumed: bool,
    ) -> bool {
        // (Board) Whether a step was taken: what [`Self::read_stroke`] looks at the clock again for
        let mut stepped = false;
        while let Some(top) = stack.last_mut() {
            let (i, depth) = (top.at, top.depth);
            if i >= top.hi {
                if let Some(done) = stack.pop() {
                    sc.recycle(done.states);
                }
                continue;
            }
            if alts[i].0.len() == depth {
                let cost = alts[i].1;
                if sc.trace {
                    for s in &top.states {
                        sc.trail.push((s.trail, sc.stroke_at, i as u32));
                        out.push(St {
                            cost: s.cost + cost,
                            trail: (sc.trail.len() - 1) as u32,
                            ..*s
                        });
                    }
                } else {
                    out.extend(top.states.iter().map(|s| St {
                        cost: s.cost + cost,
                        ..*s
                    }));
                }
                top.at = i + 1;
                continue;
            }
            let tok = alts[i].0[depth];
            let mut j = i;
            while j < top.hi && alts[j].0.len() > depth && alts[j].0[depth] == tok {
                j += 1;
            }
            if tok == FOLD {
                // The stroke's sounds before a folded plural: the words that end here take it
                for (k, alt) in alts[i..j].iter().enumerate() {
                    for s in &top.states {
                        let trail = if sc.trace {
                            sc.trail.push((s.trail, sc.stroke_at, (i + k) as u32));
                            (sc.trail.len() - 1) as u32
                        } else {
                            s.trail
                        };
                        sc.folded.push(St {
                            cost: s.cost + alt.1,
                            trail,
                            ..*s
                        });
                    }
                }
                top.at = j;
                continue;
            }
            // Out of time: the walk stops here, before this step, and `read_stroke` keeps it to go on from. The
            // first step of a walk gone on with is taken whatever the clock says, so every call gets further
            if !core::mem::take(&mut resumed) && sc.out_of_time() {
                return stepped;
            }
            stepped = true;
            let next = self.step(sc, arena, &top.states, tok);
            top.at = j;
            if next.is_empty() {
                sc.recycle(next);
            } else {
                stack.push(Frame {
                    at: i,
                    hi: j,
                    depth: depth + 1,
                    states: next,
                });
            }
        }
        stepped
    }

    fn emit(&self, states: &[St], arena: &mut Vec<(u32, Piece)>, out: &mut Vec<St>) {
        for s in states {
            let n = s.node as usize;
            let ends = self.end_start.get(n) as usize..self.end_start.get(n + 1) as usize;
            let after = self.after(arena, s.back);
            // The commonest words that end here, and every morpheme (they sort after the words)
            let words = ends
                .clone()
                .filter(|&e| self.ends_word.get(e) < self.first_morpheme)
                .take(EMIT_PER_NODE);
            for e in words.chain(ends.filter(|&e| self.ends_word.get(e) >= self.first_morpheme)) {
                let (word, extra) = (self.ends_word.get(e), self.ends_extra.get(e));
                let piece = self.morpheme(word).map_or_else(
                    || self.join_cost(after, &self.words.get(word as usize)),
                    |prefix| self.morpheme_cost(after, prefix),
                );
                let Some(piece) = piece else { continue };
                arena.push((
                    s.back,
                    self.morpheme(word)
                        .map_or(Piece::Word(word), |_| Piece::Morpheme(word)),
                ));
                out.push(St {
                    node: 0,
                    look: self.root.0,
                    gap: self.root.1,
                    cost: s.cost + piece + self.word_cost.get(word as usize) + u32::from(extra)
                        - u32::from(s.look),
                    back: (arena.len() - 1) as u32,
                    used: true,
                    trail: s.trail,
                });
            }
        }
    }

    /// Working memory for [`Self::solve_with`].
    pub fn scratch(&self) -> Scratch {
        Scratch::new(self.node_count())
    }

    /// [`Self::solve`] with the caller's own working memory.
    pub fn solve_with(&self, sc: &mut Scratch, run: &[u32], keep: usize) -> Vec<Reading> {
        self.solve_in(sc, run, keep, "", false)
    }

    /// [`Self::solve_with`] after `context`, the text typed just before the run (keymux's
    /// `context`; empty when unknown): its last word re-ranks the readings ([`previous_word`],
    /// [`CONTEXT_WEIGHT_TENTHS`]). An empty context changes nothing. With `lane` set the run is a
    /// name, read by the names model alone and capitalized ([`in_name_lane`]); the run holds the
    /// name's strokes only, not the `#` before it.
    pub fn solve_in(
        &self,
        sc: &mut Scratch,
        run: &[u32],
        keep: usize,
        context: &str,
        lane: bool,
    ) -> Vec<Reading> {
        if lane {
            let Some(names) = self.names.as_deref() else {
                return Vec::new();
            };
            let mut readings = names.solve_in(sc.names_scratch(), run, keep, context, false);
            for r in &mut readings {
                r.text = self.name_text(&r.text);
            }
            return readings;
        }
        let prev = self.context_word(context);
        let run = late_stars(run);
        let Some(at) = last_lock(&run) else {
            return self.solve_locked(sc, &run, keep, None, prev);
        };
        let Some(locked) = self.answer_run(sc, &run[..at], prev) else {
            return Vec::new();
        };
        let tail = &run[at + 1..];
        if tail.is_empty() {
            let pieces = vec![locked.clone()];
            return vec![Reading {
                text: locked,
                cost: 0,
                pieces,
                rarity: 0,
                composed: false,
                exact: false,
                joins: 0,
                morphemic: false,
                built: false,
                open: false,
                context: 0,
                trail: NO_BACK,
            }];
        }
        self.solve_locked(sc, tail, keep, Some(&locked), prev)
    }

    /// A name as it is written: its own spelling when the list has one (`McDonald`), else with a
    /// capital first letter.
    fn name_text(&self, text: &str) -> String {
        let lower = text.to_lowercase();
        if let Ok(at) = self
            .shown
            .binary_search_by(|(key, _)| key.as_str().cmp(lower.as_str()))
        {
            return self.shown[at].1.clone();
        }
        let mut letters = text.chars();
        // (board: `map_or_else(String::new, ..)` for `map_or_default`, which needs Rust 1.98; the workspace is 1.90)
        letters
            .next()
            .map_or_else(String::new, |c| c.to_uppercase().chain(letters).collect())
    }

    /// The id in the bigram table of the word `context` ends on ([`previous_word`]), when it is
    /// some pair's first word: else no context.
    fn context_word(&self, context: &str) -> Option<u32> {
        let id = self.context.id(&previous_word(context)?)?;
        (self.context.left.get(id as usize) != 0).then_some(id)
    }

    /// What the word before the run takes off a reading's cost, in tenths of a point (a negative
    /// number adds to it): the pointwise mutual information of it and the reading's first word,
    /// [`CONTEXT_WEIGHT_TENTHS`] tenths of a point a bit, rounded, at most [`CONTEXT_CAP`] points
    /// either way. The first word is the text up to a space, up to an apostrophe (the web counts
    /// split *don't*), without what ends it that is no letter or digit (*mr.*), lowercase.
    fn context_points(&self, prev: Option<u32>, text: &str) -> i32 {
        let Some(prev) = prev else { return 0 };
        let first = text.split(' ').next().unwrap_or(text);
        let first = first.split(['\'', '\u{2019}']).next().unwrap_or(first);
        let first = first
            .trim_end_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase();
        // Quarter bits times tenths of a point a bit: fortieths of a point, rounded to tenths
        let scaled = self.context.pmi(prev, &first) * self.c.context_weight.cast_signed();
        let tenths = (scaled + scaled.signum() * 2) / 4;
        let cap = 10 * self.c.context_cap.cast_signed();
        tenths.clamp(-cap, cap)
    }

    /// [`Self::solve_with`] for a run with no lock or late star in it, after `locked` (the text a
    /// lone `+` kept), if any.
    fn solve_locked(
        &self,
        sc: &mut Scratch,
        run: &[u32],
        keep: usize,
        locked: Option<&str>,
        prev: Option<u32>,
    ) -> Vec<Reading> {
        // (board) split in two: the readings, which do not depend on the word before, and their ranking, which does
        let mut out = self.candidates_locked(sc, run, locked);
        self.rank(&mut out, prev);
        out.truncate(keep);
        out
    }

    /// (board) [`Self::solve_locked`]'s readings before the ranking, in the order they were found: the same for the
    /// same run and lock whatever comes before them (only the ranking reads the word before).
    fn candidates_locked(
        &self,
        sc: &mut Scratch,
        run: &[u32],
        locked: Option<&str>,
    ) -> Vec<Reading> {
        let k = run.len().min(MAX_RUN);
        let run = &run[..k];
        if k == 0 {
            return Vec::new();
        }
        self.advance(sc, run, locked);
        // Short of `k` only when the deadline ran out ([`Scratch::set_deadline`])
        let k = sc.done;
        // (Board) A run cut short that is asked again (a traced one always is): nothing is made of what was read
        if k == 0 || ((sc.trace || sc.drop_cut) && sc.expired) {
            return Vec::new();
        }
        let arena = &sc.runs[0].arena;
        let ends: Vec<St> = sc.runs[0].before[k]
            .iter()
            .filter(|s| s.node == 0 && s.back != NO_BACK)
            .copied()
            .collect();
        let mut out: Vec<Reading> = Vec::new();
        for s in ends {
            let mut reading = self.reading(arena, s, locked);
            if reading.open {
                continue;
            }
            // Pieces that do not add up to a word are a guess at one the lexicon lacks: allowed,
            // but only when nothing that is a word reads as well
            // Pieces that do add up to a word are that word, and as rare as it is: `part` + `s` is
            // *parts*, no commoner than the word *parts* itself
            if reading.pieces.len() > 1 && !reading.exact {
                match self.known(&reading.text.to_lowercase()) {
                    Some(word) => {
                        reading.cost = reading.cost.saturating_sub(reading.rarity)
                            + self.word_cost.get(word as usize).max(reading.rarity);
                    }
                    // Words joined that spell a real word the lexicon lacks: that word, its joins
                    // cheap. Only words joined to words (*look* + *up*): a stem and suffix chords
                    // must spell a lexicon word, since the list's long tail holds misspellings
                    // (*regreting*)
                    None => match self
                        .spelled_rank(&reading.text.to_lowercase())
                        .filter(|_| reading.joins > 0)
                    {
                        Some(rank) => {
                            let refund =
                                reading.joins * self.c.piece.saturating_sub(self.c.compound_piece);
                            reading.cost = (reading.cost.saturating_sub(reading.rarity)
                                + rank_cost(rank, self.c.rank_weight).max(reading.rarity))
                            .saturating_sub(refund);
                        }
                        // Prefixes, one word, suffixes: a word built as English builds them
                        None if reading.built => reading.cost += self.c.built,
                        // Built, but on a stem and chords that spell no word: both
                        None if reading.morphemic && reading.joins == 0 => {
                            reading.cost += self.c.built + self.c.nonword;
                        }
                        None => reading.cost += self.c.nonword,
                    },
                }
            }
            match out.iter_mut().find(|r| r.text == reading.text) {
                Some(seen) => {
                    seen.cost = seen.cost.min(reading.cost);
                    seen.exact |= reading.exact;
                }
                None => out.push(reading),
            }
        }
        out
    }

    /// (board) The ranking of [`Self::solve_locked`] (lyk's, as it was there):     /// Precedence, not only cost: an outline a word is known or taught by, the whole run, is that
    /// word (`WAUT/+-R` *water*); then a word you know followed by ending chords, when they
    /// spell a real word, is that word (`PROB/+-BL` *probable*); only then the cheapest reading.
    /// A tie goes to the commoner word (ids run most common first): rarity is rounded to whole
    /// points, so *eight* and *ate* cost the same
    /// The word before the run moves a reading within its kind only, by what it takes off the
    /// cost: never past a whole-run outline or a known word with endings
    ///
    /// Each reading's key is worked out once (lyk worked it out at every comparison; the order is the same, the sort
    /// stable either way).
    fn rank(&self, out: &mut [Reading], prev: Option<u32>) {
        for r in out.iter_mut() {
            r.context = self.context_points(prev, &r.text);
        }
        out.sort_by_cached_key(|r| {
            let id = self.known(&r.text.to_lowercase());
            (
                !r.exact,
                !(r.composed && id.is_some()),
                10 * i64::from(r.cost) - i64::from(r.context),
                id.unwrap_or(u32::MAX),
            )
        });
    }

    /// Read `run` into `sc`'s progress stroke by stroke, going on from the run read before as far
    /// as the two agree: keymux asks again on every stroke, so most calls read one stroke. After
    /// it, `sc.progress.before[run.len()]` is the beam at the run's end.
    fn advance(&self, sc: &mut Scratch, run: &[u32], locked: Option<&str>) {
        let shared = |p: &Progress| {
            if p.locked.as_deref() == locked {
                p.run.iter().zip(run).take_while(|(a, b)| a == b).count()
            } else {
                0
            }
        };
        // The kept run that goes furthest along this one, the most recent of those that tie
        let best = (0..sc.runs.len())
            .rev()
            .max_by_key(|&at| shared(&sc.runs[at]))
            .filter(|&at| shared(&sc.runs[at]) > 0);
        // Taken when this run goes on from all of it; copied when it parts from it partway, so the
        // run kept is still there to go back to
        let mut p = match best {
            Some(at) if shared(&sc.runs[at]) == sc.runs[at].run.len() => sc.runs.remove(at),
            Some(at) => sc.runs[at].clone(),
            None => Progress::default(),
        };
        let same = shared(&p);
        // (Board) A run cut short by the deadline and asked again: its last stroke read was read with this same
        // stroke after it, so it stands (reading it again would also drop the walk kept for the stroke after it)
        // (and so does the last stroke of this very run read to its end before: nothing after it has changed)
        let stands = same == p.run.len()
            && (p.peek.is_some() && p.peek == run.get(same).copied()
                || p.peek.is_none() && same == run.len());
        // The last stroke both share is read again only when it may start a hard two-stroke
        // suffix: that depends on the stroke after it, which has changed
        let from = match same.checked_sub(1) {
            Some(last)
                if !stands
                    && self
                        .two_suffixes
                        .iter()
                        .any(|&(a, _, _, hard)| hard && a == run[last]) =>
            {
                last
            }
            _ => same,
        };
        if from == 0 || p.before.is_empty() {
            p = Progress {
                locked: locked.map(str::to_owned),
                ..Progress::default()
            };
            // A locked text is the run's first piece already: what follows goes on from it
            let back = if locked.is_some() {
                p.arena.push((NO_BACK, Piece::Locked));
                0
            } else {
                NO_BACK
            };
            let first = self.settle(
                sc,
                &p.arena,
                &[St {
                    node: 0,
                    look: self.root.0,
                    gap: self.root.1,
                    cost: 0,
                    back,
                    used: true,
                    trail: NO_BACK,
                }],
                true,
            );
            // (Board) Kept at its own length; the list it was made in is used again
            p.before.push(first.as_slice().to_vec());
            sc.recycle(first);
            p.arena_at.push(p.arena.len());
            p.hard_until_at.push(0);
        } else {
            p.before.truncate(from + 1);
            p.arena.truncate(p.arena_at[from]);
            p.arena_at.truncate(from + 1);
            p.hard.truncate(from);
            p.hard_until_at.truncate(from + 1);
        }
        let mut done = run.len();
        for i in p.hard.len()..run.len() {
            self.read_stroke(sc, &mut p, run, i);
            if sc.expired {
                // Out of time inside stroke `i`: its half-read beam is dropped, the strokes before it stay read,
                // and the next call goes on from there
                p.before.truncate(i + 1);
                p.arena.truncate(p.arena_at[i]);
                p.arena_at.truncate(i + 1);
                p.hard.truncate(i);
                p.hard_until_at.truncate(i + 1);
                done = i;
                break;
            }
            sc.steps += 1;
            // (Board) The stroke is read and kept. What comes now (the next stroke's readings listed, or this run's
            // made into text) is another stretch with no look at the clock in it, as long as a few steps: one look
            // here, and out of time the call ends with this stroke done; asked again, it goes on from here
            if sc.out_of_time() {
                done = i + 1;
                break;
            }
        }
        p.run = run[..done].to_vec();
        p.peek = run.get(done).copied();
        sc.done = done;
        sc.runs.insert(0, p);
        sc.runs.truncate(RUNS_KEPT);
    }

    /// Read stroke `i` of `run`: the beam before it is `p.before[i]`, the one after it is pushed.
    fn read_stroke(&self, sc: &mut Scratch, p: &mut Progress, run: &[u32], i: usize) {
        // A hard suffix chord is only ever its suffix: the strokes it covers are not read as sounds
        let mut hard_until = p.hard_until_at[i];
        if i > 0 && run[i] & JOIN != 0 && i >= hard_until {
            // The longest chord, as keymux's dictionary match: `+*R/+AOE` (*ary*) is one chord, not
            // `+*R` (*er*) and a stroke after it
            if self.hard_pair_at(run, i) {
                hard_until = i + 2;
            } else if self
                .suffixes
                .iter()
                .any(|&(s, _, hard)| hard && s == run[i])
            {
                hard_until = i + 1;
            }
        }
        let hard = i < hard_until;
        p.hard.push(hard);
        p.hard_until_at.push(hard_until);
        // (Board) A walk of this very stroke the deadline cut short goes on from where it stopped (one of another
        // stroke stays kept: it is that stroke's to take), with what was worked out before it: the stroke's
        // readings and the pieces ending with it
        let fits = !sc.expired
            && sc
                .partial
                .as_ref()
                .is_some_and(|part| part.fits(run, i, p.locked.as_deref(), self.beam, sc.trace));
        let mut partial = if fits { sc.partial.take() } else { None };
        // Exact pieces that end with this stroke, each from the positions that had just finished
        // a piece where it starts
        let mut arrived = Vec::new();
        match partial.as_mut() {
            Some(part) => {
                p.arena.append(&mut part.pieces);
                arrived = core::mem::take(&mut part.arrived);
            }
            None => self.pieces_ending(run, i, p, &mut arrived),
        }
        let next = if Self::is_marker(run, i) {
            // A stroke of the star alone is the star ladder's marker (`+*`): it only tells a word
            // from one that sounds the same, so it is used, at a marker's cost, and reads as nothing
            let mut next: Vec<St> = p.before[i]
                .iter()
                .map(|s| St {
                    cost: s.cost + self.c.marker,
                    ..*s
                })
                .collect();
            next.append(&mut arrived);
            next
        } else {
            // (Board) Out of time already (an earlier part of the same question ran out): nothing is read, and the
            // walk kept is left for its own run
            if sc.expired {
                return;
            }
            let resumed = partial.is_some();
            let (alts, mut stack, mut next) = if let Some(part) = partial {
                sc.folded = part.folded;
                (part.alts, part.stack, part.out)
            } else {
                // A word's first stroke, unless a locked text came first
                let (mut alts, kept) = self.readings_near(
                    run[i],
                    i == 0 && p.locked.is_none(),
                    self.c.reading_slack,
                    self.c.max_readings as usize,
                );
                // Only the readings near the stroke's plainest: the rest never win
                let cheapest = alts.first().map_or(0, |a| a.1);
                alts.retain(|a| a.1 <= cheapest + self.c.reading_slack);
                alts.truncate(self.c.max_readings as usize);
                for k in kept {
                    if !alts.contains(&k) {
                        alts.push(k);
                    }
                }
                self.add_folds(run[i], &mut alts);
                alts.sort();
                if hard {
                    alts.clear();
                }
                sc.folded.clear();
                // Each stroke must match at least one sound of the word it is read into
                let mut starting = sc.list();
                starting.extend(p.before[i].iter().map(|s| St { used: false, ..*s }));
                let first = Frame {
                    at: 0,
                    hi: alts.len(),
                    depth: 0,
                    states: starting,
                };
                // (Board) What the readings reach is gathered in the working memory's own long list
                let mut gathered = core::mem::take(&mut sc.gathered);
                gathered.clear();
                (alts, alloc::vec![first], gathered)
            };
            if sc.trace {
                sc.alts.resize(i + 1, Vec::new());
                sc.alts[i].clone_from(&alts);
                sc.stroke_at = i as u32;
            }
            let stepped = self.walk(sc, &p.arena, &alts, &mut stack, &mut next, resumed);
            // (Board) The walk is through, and what comes now (the stroke's beam settled, what ends here, the
            // readings made into text) is a quarter of a stroke's time with no look at the clock in it: one look
            // here, and out of time the walk is kept as one cut short, with no call waiting, so the next call does
            // only this. Never in a call whose walk took no step (the one that comes back for it): every call gets
            // further
            if stepped && !sc.expired {
                sc.out_of_time();
            }
            if sc.expired {
                // (Board) Cut short: what the walk has done is kept for the same run asked again (a traced walk's
                // too: its trail stays in this working memory, which is the one that goes on with it,
                // `Model::groups_in`), and `advance` drops the stroke
                sc.partial = Some(Box::new(Partial {
                    run: run.to_vec(),
                    stroke: i,
                    locked: p.locked.clone(),
                    beam: self.beam,
                    trace: sc.trace,
                    alts,
                    pieces: p.arena.split_off(p.arena_at[i]),
                    arrived,
                    stack,
                    out: next,
                    folded: core::mem::take(&mut sc.folded),
                }));
                return;
            }
            if self.c.must_use > 0 {
                next.retain(|s| s.used);
            }
            let mut folded = core::mem::take(&mut sc.folded);
            let settled = self.settle(sc, &p.arena, &next, false);
            // (Board) The long list goes back for the next stroke, and what was settled goes on in the other one
            // (it grows by what ends here; the list it was settled in stays as long as it is, to be used again)
            if next.capacity() >= sc.gathered.capacity() {
                next.clear();
                sc.gathered = next;
            }
            let mut next = core::mem::take(&mut sc.ends);
            next.clear();
            next.extend_from_slice(&settled);
            let mut emitted = Vec::new();
            self.emit(&settled, &mut p.arena, &mut emitted);
            sc.recycle(settled);
            next.extend(emitted);
            if !folded.is_empty() {
                self.fold_plurals(sc, &mut p.arena, &mut folded, &mut next);
            }
            sc.folded = folded;
            next.append(&mut arrived);
            next
        };
        let mut next = next;
        self.keep_ends(&p.arena, &mut next, p.locked.as_deref());
        let settled = self.settle(sc, &p.arena, &next, true);
        // (Board) Kept at its own length; the lists it was made in are used again
        p.before.push(settled.as_slice().to_vec());
        sc.recycle(settled);
        if next.capacity() >= sc.ends.capacity() {
            next.clear();
            sc.ends = next;
        }
        p.arena_at.push(p.arena.len());
    }

    /// A stroke struck with `-S` or `-Z` may fold a plural on: each of its readings that ends on
    /// that key's S or Z, after other sounds, is read too as the sounds before it and [`FOLD`]. A Z
    /// only after a voiced sound, as the plural is said (*stopovers*, but `SHAEPZ` is no *shapes*).
    fn add_folds(&self, stroke: u32, alts: &mut Vec<StrokeReading>) {
        if stroke & FOLD_KEYS == 0 {
            return;
        }
        let name = |t: Option<&Tok>| match t {
            Some(&Tok::C(s)) => self.sound_names[s as usize].as_str(),
            Some(_) => "vowel",
            None => "",
        };
        let plural = |toks: &[Tok]| match name(toks.last()) {
            "S" => true,
            "Z" => !matches!(
                name(toks.get(toks.len().wrapping_sub(2))),
                "P" | "T" | "K" | "F" | "TH" | "S" | "SH" | "CH"
            ),
            _ => false,
        };
        let folds: Vec<StrokeReading> = alts
            .iter()
            .filter(|(toks, _)| toks.len() >= 2 && plural(toks))
            .map(|(toks, cost)| {
                (
                    toks[..toks.len() - 1]
                        .iter()
                        .copied()
                        .chain([FOLD])
                        .collect(),
                    *cost,
                )
            })
            .collect();
        for fold in folds {
            if !alts.contains(&fold) {
                alts.push(fold);
            }
        }
    }

    /// The words that end where a stroke's folded plural starts, each with *-s* on (a suffix chord's
    /// piece, as `+-S` struck on its own is): a lexicon word's, never a morpheme's (a suffix
    /// morpheme has its plural its own).
    fn fold_plurals(
        &self,
        sc: &mut Scratch,
        arena: &mut Vec<(u32, Piece)>,
        folded: &mut Vec<St>,
        next: &mut Vec<St>,
    ) {
        let Some(plural) = self
            .suffixes
            .iter()
            .position(|(_, text, hard)| text == "s" && !hard)
        else {
            return;
        };
        if self.c.must_use > 0 {
            folded.retain(|s| s.used);
        }
        let settled = self.settle(sc, arena, folded, false);
        let mut ends = Vec::new();
        self.emit(&settled, arena, &mut ends);
        sc.recycle(settled);
        for e in ends {
            if matches!(self.after(arena, e.back), After::Short | After::Other) {
                arena.push((e.back, Piece::Suffix(plural as u32)));
                next.push(St {
                    node: 0,
                    look: self.root.0,
                    gap: self.root.1,
                    cost: e.cost + self.c.fold_plural,
                    back: (arena.len() - 1) as u32,
                    used: true,
                    trail: e.trail,
                });
            }
        }
    }

    /// Whether stroke `i` is the star ladder's marker, a stroke of the star alone after the first.
    const fn is_marker(run: &[u32], i: usize) -> bool {
        i > 0 && run[i] & !JOIN == STAR
    }

    /// Whether strokes `i` and `i + 1` of `run` are a hard two-stroke suffix chord (`+*R/+AOE`).
    fn hard_pair_at(&self, run: &[u32], i: usize) -> bool {
        run.get(i + 1).is_some_and(|&next| {
            self.two_suffixes
                .iter()
                .any(|&(a, b, _, hard)| hard && a == run[i] && b == next)
        })
    }

    /// The exact pieces that end with stroke `j`: a suffix chord, a two-stroke suffix, a known
    /// outline of one stroke or several joined, a misstroke of a one-stroke one. Each starts where
    /// a piece had just finished, never on a marker, and a known outline never on a hard suffix's
    /// stroke.
    fn pieces_ending(&self, run: &[u32], j: usize, p: &mut Progress, out: &mut Vec<St>) {
        let roots =
            |before: &[St]| -> Vec<St> { before.iter().filter(|s| s.node == 0).copied().collect() };
        // A suffix chord, and a two-stroke suffix ending here
        for (start, two) in [(Some(j), false), (j.checked_sub(1), true)] {
            let Some(start) = start else { continue };
            if Self::is_marker(run, start) || run[start] & JOIN == 0 {
                continue;
            }
            for root in roots(&p.before[start]) {
                // Nor after a morpheme: a suffix morpheme has its plural its own (*-nesses*), and a
                // prefix wants a word
                if root.back == NO_BACK
                    || matches!(p.arena[root.back as usize].1, Piece::Morpheme(_))
                {
                    continue;
                }
                let found = if two {
                    self.two_suffixes
                        .iter()
                        .position(|(a, b, _, _)| *a == run[start] && *b == run[j])
                        .map(|at| (Piece::TwoSuffix(at as u32), self.two_suffixes[at].3))
                } else {
                    // Not the first stroke of a hard two-stroke chord that the run goes on to strike
                    self.suffixes
                        .iter()
                        .position(|(s, _, hard)| {
                            *s == run[start] && !(*hard && self.hard_pair_at(run, start))
                        })
                        .map(|at| (Piece::Suffix(at as u32), self.suffixes[at].2))
                };
                if let Some((piece, hard)) = found {
                    p.arena.push((root.back, piece));
                    // A hard suffix is fixed text; on a known outline (the stem the writer struck as
                    // it is) it is free, on a word read from sounds a unit dearer, so `run` + `ing`
                    // is *runing*, not the near-sounding *raining*
                    let cost = if hard {
                        u32::from(!matches!(
                            p.arena[root.back as usize].1,
                            Piece::Stem(_) | Piece::Suffix(_) | Piece::TwoSuffix(_)
                        ))
                    } else {
                        self.c.suffix
                    };
                    out.push(St {
                        node: 0,
                        look: self.root.0,
                        gap: self.root.1,
                        cost: root.cost + cost,
                        back: (p.arena.len() - 1) as u32,
                        used: true,
                        trail: root.trail,
                    });
                }
            }
        }
        // A known outline: one stroke, or several joined, ending here
        for start in (j + 1).saturating_sub(self.max_stem)..=j {
            if p.hard[start]
                || Self::is_marker(run, start)
                || run[start + 1..=j].iter().any(|s| s & JOIN == 0)
            {
                continue;
            }
            let Some(stem) = self.stem(&run[start..=j].iter().map(|s| s & !JOIN)) else {
                continue;
            };
            for root in roots(&p.before[start]) {
                let first = root.back == NO_BACK;
                let Some(piece) = self.join_cost(
                    self.after(&p.arena, root.back),
                    &self.stem_text.get(stem as usize),
                ) else {
                    continue;
                };
                let later = if first { 0 } else { self.c.stem_later };
                p.arena.push((root.back, Piece::Stem(stem)));
                out.push(St {
                    node: 0,
                    look: self.root.0,
                    gap: self.root.1,
                    cost: root.cost + piece + self.stem_cost.get(stem as usize) + later,
                    back: (p.arena.len() - 1) as u32,
                    used: true,
                    trail: root.trail,
                });
                // The same word's sounds, for the strokes after to carry on into a longer word:
                // its rarity and its piece are charged when that word ends
                for node in self.stem_nodes.get(stem as usize).iter() {
                    let at = Hot(self.hot.get(node as usize));
                    out.push(St {
                        node,
                        cost: root.cost + later + self.c.stem_enter + at.lookahead(),
                        back: root.back,
                        used: true,
                        trail: root.trail,
                        look: at.lookahead() as u8,
                        gap: at.gap(),
                    });
                }
            }
        }
        // A misstroke: one key more or fewer than a known single-stroke outline
        if self.c.slip > 0 && !p.hard[j] && !Self::is_marker(run, j) {
            let bits = run[j] & !JOIN;
            let near: Vec<u32> = (0..23)
                .map(|key| bits ^ (1 << key))
                .filter(|near| near & !(SPELL | NUMBER) != 0)
                .filter_map(|near| self.stem(&core::iter::once(near)))
                .collect();
            for root in roots(&p.before[j]) {
                let first = root.back == NO_BACK;
                let piece = if first { 0 } else { self.c.piece };
                for &stem in &near {
                    p.arena.push((root.back, Piece::Slip(stem)));
                    let cost = root.cost
                        + piece
                        + self.c.slip
                        + self.stem_cost.get(stem as usize)
                        + if first { 0 } else { self.c.stem_later };
                    out.push(St {
                        node: 0,
                        look: self.root.0,
                        gap: self.root.1,
                        cost,
                        back: (p.arena.len() - 1) as u32,
                        used: true,
                        trail: root.trail,
                    });
                }
            }
        }
    }

    /// The finished readings worth carrying on, at most [`KEEP_ENDS`], ranked as the end will rank
    /// them: pieces that spell no word cost [`NONWORD`] more there, so a heap of cheap nonsense
    /// (*pro* + *able*, *from* + *able*) must not crowd a real word (*probable*) out before then.
    fn keep_ends(&self, arena: &[(u32, Piece)], states: &mut Vec<St>, locked: Option<&str>) {
        // (Board) Few enough to keep them all: none is weighed (its text written out and looked up, in tables the
        // brain reads from flash), since nothing would be done with the weights
        let ends = states
            .iter()
            .filter(|s| s.node == 0 && s.back != NO_BACK)
            .count();
        if ends <= KEEP_ENDS {
            return;
        }
        let mut pieces = Vec::new();
        let mut text = String::new();
        let mut core = String::new();
        let mut ends: Vec<(u32, St)> = states
            .iter()
            .filter(|s| s.node == 0 && s.back != NO_BACK)
            .map(|&s| {
                Self::chain(arena, s.back, &mut pieces);
                let morphemic = pieces.iter().any(|p| matches!(p, Piece::Morpheme(_)));
                if (pieces.len() < 2 && !morphemic) || self.fixed(&pieces) {
                    return (s.cost, s);
                }
                self.write_text(&pieces, locked, &mut text);
                if text.is_ascii() {
                    text.make_ascii_lowercase();
                } else {
                    text = text.to_lowercase();
                }
                let joins = self.joins(&pieces);
                let built = self.built(&pieces, locked, &mut core);
                let nonsense = pieces.len() > 1
                    && !built
                    && self.known(&text).is_none()
                    && (joins == 0 || self.spelled_rank(&text).is_none());
                let unknown_built = built && self.known(&text).is_none();
                let loose_built = nonsense && morphemic && joins == 0;
                (
                    s.cost
                        + if loose_built {
                            self.c.nonword + self.c.built
                        } else if nonsense {
                            self.c.nonword
                        } else if unknown_built {
                            self.c.built
                        } else {
                            0
                        },
                    s,
                )
            })
            .collect();
        if ends.len() <= KEEP_ENDS {
            return;
        }
        ends.sort_by_key(|e| e.0);
        ends.truncate(KEEP_ENDS);
        states.retain(|s| s.node != 0 || s.back == NO_BACK);
        states.extend(ends.into_iter().map(|e| e.1));
    }

    /// The pieces of the reading that ends at arena entry `back`, first to last, into `pieces`.
    fn chain(arena: &[(u32, Piece)], back: u32, pieces: &mut Vec<Piece>) {
        pieces.clear();
        let mut at = back;
        while at != NO_BACK {
            let (back, piece) = arena[at as usize];
            pieces.push(piece);
            at = back;
        }
        pieces.reverse();
    }

    /// A piece's text.
    fn piece_text<'b>(&'b self, piece: Piece, locked: Option<&'b str>) -> Txt<'b> {
        match piece {
            Piece::Word(w) | Piece::Morpheme(w) => S::txt(self.words.get(w as usize)),
            Piece::Suffix(s) => Txt::Borrowed(&self.suffixes[s as usize].1),
            Piece::TwoSuffix(s) => Txt::Borrowed(&self.two_suffixes[s as usize].2),
            Piece::Stem(s) | Piece::Slip(s) => S::txt(self.stem_text.get(s as usize)),
            Piece::Locked => Txt::Borrowed(locked.unwrap_or_default()),
        }
    }

    /// What `pieces` spell together, into `text`: English's spelling at each plain suffix
    /// ([`join_suffix`]); a hard suffix (the starred chord) is glued on exactly.
    fn write_text(&self, pieces: &[Piece], locked: Option<&str>, text: &mut String) {
        text.clear();
        let suffix_morpheme =
            |p: &Piece| matches!(p, &Piece::Morpheme(w) if self.morpheme(w) == Some(false));
        for (i, &piece) in pieces.iter().enumerate() {
            text.push_str(&self.piece_text(piece, locked));
            match pieces.get(i + 1) {
                // A hard (starred) suffix chord is exact: its ending is glued on as it is, no spelling
                Some(&Piece::Suffix(s)) if self.suffixes[s as usize].2 => {}
                Some(&Piece::TwoSuffix(s)) if self.two_suffixes[s as usize].3 => {}
                Some(&next @ (Piece::Suffix(_) | Piece::TwoSuffix(_))) => {
                    join_suffix(text, &self.piece_text(next, locked));
                }
                Some(&next) if suffix_morpheme(&next) => {
                    join_suffix(text, &self.piece_text(next, locked));
                }
                _ => {}
            }
        }
        if text == "i" {
            "I".clone_into(text);
        }
    }

    /// Whether `p` is a prefix morpheme.
    fn is_prefix(&self, p: Piece) -> bool {
        matches!(p, Piece::Morpheme(w) if self.morpheme(w) == Some(true))
    }

    /// Each word piece after the first was charged a piece's join, but after a prefix.
    fn joins(&self, pieces: &[Piece]) -> u32 {
        pieces
            .windows(2)
            .filter(|w| {
                !self.is_prefix(w[0])
                    && !matches!(
                        w[1],
                        Piece::Suffix(_) | Piece::TwoSuffix(_) | Piece::Morpheme(_)
                    )
            })
            .count() as u32
    }

    /// Whether `pieces` build a word as English does: prefixes, one word, suffixes, nothing else
    /// joined on, and the word with any suffix chords on it a word the lexicon has (*anti* +
    /// *conventional*, never *anti* + *convention* + *ly*: the stem and its chords are held to what a
    /// run of them alone is held to). `core` is working space.
    fn built(&self, pieces: &[Piece], locked: Option<&str>, core: &mut String) -> bool {
        // A plural *-s* ending it is English's own suffix too, on a word or a built one
        let (pieces, plural) = match pieces.split_last() {
            Some((&Piece::Suffix(s), rest))
                if self.suffixes[s as usize].1 == "s" && !rest.is_empty() =>
            {
                (rest, true)
            }
            _ => (pieces, false),
        };
        // A chord that writes a suffix morpheme (`+EUFT`, *-ist*) is that morpheme here
        let morpheme = |p: &Piece| match *p {
            Piece::Morpheme(_) => true,
            Piece::Suffix(s) => self.chord_morpheme.0[s as usize],
            Piece::TwoSuffix(s) => self.chord_morpheme.1[s as usize],
            _ => false,
        };
        if !(plural || pieces.iter().any(morpheme)) || self.joins(pieces) != 0 {
            return false;
        }
        let start = pieces
            .iter()
            .position(|&p| !self.is_prefix(p))
            .unwrap_or(pieces.len());
        let end = pieces[start..]
            .iter()
            .position(morpheme)
            .map_or(pieces.len(), |at| start + at);
        // After the word's suffixes, nothing but suffixes (*-ation* + *-est* builds nothing)
        if !pieces[end..].iter().all(morpheme) {
            return false;
        }
        if end <= start + 1 {
            return true;
        }
        self.write_text(&pieces[start..end], locked, core);
        self.known(&core.to_lowercase()).is_some()
    }

    /// Whether `pieces` are fixed text all through: one known outline, or the text a lock kept, with
    /// nothing after it but suffix chords, one of them at least a hard (starred) one, an entry of its
    /// own that glues on exactly and is never read as sounds. Nothing about such a reading is a
    /// guess, so nothing prices it as one: a plain chord after a hard one is spelled at its seam,
    /// as always.
    fn fixed(&self, pieces: &[Piece]) -> bool {
        let hard = |p: &Piece| match *p {
            Piece::Suffix(s) => self.suffixes[s as usize].2,
            Piece::TwoSuffix(s) => self.two_suffixes[s as usize].3,
            _ => false,
        };
        match pieces {
            [Piece::Stem(_)] => true,
            [Piece::Stem(_) | Piece::Locked, rest @ ..] => {
                rest.iter()
                    .all(|p| matches!(p, Piece::Suffix(_) | Piece::TwoSuffix(_)))
                    && rest.iter().any(hard)
            }
            _ => false,
        }
    }

    fn reading(&self, arena: &[(u32, Piece)], end: St, locked: Option<&str>) -> Reading {
        let mut pieces = Vec::new();
        Self::chain(arena, end.back, &mut pieces);
        let rarity = pieces
            .iter()
            .map(|&piece| match piece {
                Piece::Word(w) | Piece::Morpheme(w) => self.word_cost.get(w as usize),
                Piece::Stem(s) | Piece::Slip(s) => self.stem_cost.get(s as usize),
                Piece::Suffix(_) | Piece::TwoSuffix(_) | Piece::Locked => 0,
            })
            .sum();
        let mut text = String::new();
        self.write_text(&pieces, locked, &mut text);
        let composed = pieces.len() > 1
            && matches!(pieces[0], Piece::Stem(_) | Piece::Locked)
            && pieces[1..]
                .iter()
                .all(|p| matches!(p, Piece::Suffix(_) | Piece::TwoSuffix(_)));
        let exact = self.fixed(&pieces);
        let joins = self.joins(&pieces);
        let morphemic = pieces.iter().any(|p| matches!(p, Piece::Morpheme(_)));
        let built = self.built(&pieces, locked, &mut String::new());
        // A prefix with nothing after it is no word yet
        let open = pieces.last().is_some_and(|&p| self.is_prefix(p));
        let pieces = pieces
            .iter()
            .map(|&p| (*self.piece_text(p, locked)).to_owned())
            .collect();
        Reading {
            text,
            cost: end.cost,
            pieces,
            rarity,
            composed,
            exact,
            joins,
            morphemic,
            built,
            open,
            context: 0,
            trail: end.trail,
        }
    }

    // --- What the plugin answers ---

    /// [`Self::answer`] with the caller's own working memory.
    pub fn answer_with(&self, sc: &mut Scratch, outline: &str) -> Option<String> {
        self.answer_in(sc, outline, "", false)
    }

    /// [`Self::answer_with`] after `context`, the text typed just before the run ([`Self::solve_in`]).
    pub fn answer_in(
        &self,
        sc: &mut Scratch,
        outline: &str,
        context: &str,
        lane: bool,
    ) -> Option<String> {
        let run: Vec<u32> = outline
            .split('/')
            .map(parse_stroke)
            .collect::<Option<_>>()?;
        self.answer_bits(sc, &run, context, lane)
    }

    /// (board) [`Self::answer_in`] for a run already in stroke bits (the solver's, [`crate::from_host`]): what the
    /// brain asks, without writing the outline out and parsing it back.
    pub fn answer_bits(
        &self,
        sc: &mut Scratch,
        run: &[u32],
        context: &str,
        lane: bool,
    ) -> Option<String> {
        let run = run.to_vec();
        if lane {
            let names = self.names.as_deref()?;
            let prev = names.context_word(context);
            return names
                .answer_run(sc.names_scratch(), &run, prev)
                .map(|text| self.name_text(&text));
        }
        if run.first().is_some_and(|s| s & SPELL != 0) {
            return self.spelled(&run);
        }
        self.answer_run(sc, &run, self.context_word(context))
    }

    /// What a run types: its late stars put on the strokes before them, each lone `+` locking in
    /// what came before it.
    fn answer_run(&self, sc: &mut Scratch, run: &[u32], prev: Option<u32>) -> Option<String> {
        let run = late_stars(run);
        let Some(at) = last_lock(&run) else {
            return self.answer_locked(sc, &run, None, prev);
        };
        let locked = self.answer_run(sc, &run[..at], prev)?;
        let tail = &run[at + 1..];
        if tail.is_empty() {
            return Some(locked);
        }
        self.answer_locked(sc, tail, Some(&locked), prev)
    }

    /// (board) The best reading of `run` after `locked` and the word before (`prev`), and its own cost:
    /// [`Self::solve_locked`]'s first, from the working memory's remembered readings when it has them for this run
    /// and lock ([`Scratch::remember_readings`]: the readings do not depend on the word before, only their ranking
    /// does, so the answer is the same as reading the run again).
    fn best_locked(
        &self,
        sc: &mut Scratch,
        run: &[u32],
        locked: Option<&str>,
        prev: Option<u32>,
    ) -> Option<(String, u32)> {
        if let Some(cands) = sc.memo.as_mut().and_then(|m| m.get(run, locked)) {
            return self.best_of(&cands, prev);
        }
        let mut out = self.candidates_locked(sc, run, locked);
        if sc.memo.is_some() && !sc.expired && sc.done == run.len() {
            let cands = self.contenders(&out);
            if let Some(m) = sc.memo.as_mut() {
                m.put(run, locked, cands);
            }
        }
        self.rank(&mut out, prev);
        out.into_iter().next().map(|r| (r.text, r.cost))
    }

    /// (board) The readings of [`Self::candidates_locked`]'s list that some word before could put first: those of
    /// the best kind (exact, composed of a known word) whose cost is within twice the context's cap of the cheapest of
    /// that kind (the word before moves a reading by at most the cap either way), in their order.
    fn contenders(&self, out: &[Reading]) -> Vec<Cand> {
        let all: Vec<Cand> = out
            .iter()
            .map(|r| {
                let id = self.known(&r.text.to_lowercase());
                Cand {
                    text: r.text.clone(),
                    cost: r.cost,
                    kind: (!r.exact, !(r.composed && id.is_some())),
                    id: id.unwrap_or(u32::MAX),
                }
            })
            .collect();
        let Some(kind) = all.iter().map(|c| c.kind).min() else {
            return Vec::new();
        };
        let cheapest = all
            .iter()
            .filter(|c| c.kind == kind)
            .map(|c| c.cost)
            .min()
            .unwrap_or(0);
        let reach = 2 * self.c.context_cap;
        all.into_iter()
            .filter(|c| c.kind == kind && c.cost <= cheapest.saturating_add(reach))
            .collect()
    }

    /// (board) The first of remembered contenders after the word before, as [`Self::rank`] orders them.
    fn best_of(&self, cands: &[Cand], prev: Option<u32>) -> Option<(String, u32)> {
        cands
            .iter()
            .enumerate()
            .min_by_key(|&(i, c)| {
                (
                    c.kind,
                    10 * i64::from(c.cost) - i64::from(self.context_points(prev, &c.text)),
                    c.id,
                    i,
                )
            })
            .map(|(_, c)| (c.text.clone(), c.cost))
    }

    /// What a run with no lock or late star in it types after `locked`.
    fn answer_locked(
        &self,
        sc: &mut Scratch,
        run: &[u32],
        locked: Option<&str>,
        prev: Option<u32>,
    ) -> Option<String> {
        // A run past the solver's reach: its first [`MAX_RUN`] strokes read, the rest read back,
        // never dropped
        let (head, tail) = run.split_at(run.len().min(MAX_RUN));
        sc.done = head.len();
        let best = self.best_locked(sc, head, locked, prev);
        // (Board) Cut short, and the caller reads the run again: nothing is made of what was read so far
        if sc.drop_cut && sc.expired {
            return None;
        }
        // Out of time: the strokes read so far as their best reading, the rest read back ([`Scratch::set_deadline`])
        let (head, cut) = head.split_at(sc.done.min(head.len()));
        let limit = THRESHOLD + THRESHOLD_PER_STROKE * head.len() as u32;
        // Whether a reading is close enough goes by its own cost: the word before only reorders
        let mut text = match best {
            Some((best, cost)) if cost <= limit && !head.is_empty() => best,
            _ if head.is_empty() => format!("{}{}", locked.unwrap_or(""), self.read_back(cut)?),
            _ => format!("{}{}", locked.unwrap_or(""), self.read_back(head)?),
        };
        if !head.is_empty() && !cut.is_empty() {
            text.push_str(&self.read_back(cut)?);
        }
        if !tail.is_empty() {
            text.push_str(&self.read_back(tail)?);
        }
        Some(text)
    }

    /// Every reading of one stroke as sound tokens, each with its key groups (each chord of two
    /// keys or more that wrote one sound, and the vowel keys): [`Self::readings`] with the chords
    /// kept, consonants after the vowel in steno order.
    fn readings_grouped(&self, stroke: u32, first: bool) -> Vec<(Vec<Tok>, Vec<u32>)> {
        let bits = stroke & !(JOIN | SPELL | WEAK | NUMBER);
        let left = bits & LEFT;
        let big = |k: &u32| (k & !STAR).count_ones() >= 2;
        let cover_of = |left: u32| -> Vec<(Vec<Tok>, Vec<u32>)> {
            Self::covers(left, &self.onset, COVERS)
                .into_iter()
                .map(|cover| {
                    (
                        cover
                            .iter()
                            .flat_map(|&i| self.onset[i].1.iter().map(|&s| Tok::C(s)))
                            .collect(),
                        cover
                            .iter()
                            .map(|&i| self.onset[i].0 & !STAR)
                            .filter(big)
                            .collect(),
                    )
                })
                .collect()
        };
        let mut onsets = cover_of(left);
        if first {
            for (keys, ways) in &self.prefixes {
                if left & keys == *keys {
                    for (rest, chords) in cover_of(left & !keys) {
                        for way in ways {
                            let mut t = way.clone();
                            t.extend_from_slice(&rest);
                            onsets.push((
                                t,
                                core::iter::once(*keys)
                                    .filter(big)
                                    .chain(chords.iter().copied())
                                    .collect(),
                            ));
                        }
                    }
                }
            }
        }
        let mut groups = Vec::new();
        let rights =
            self.right_readings_grouped(bits & VOWELS, bits & (RIGHT | STAR), Some(&mut groups));
        let mut out = Vec::new();
        for (onset, onset_groups) in &onsets {
            for ((right, _), right_groups) in rights.iter().zip(&groups) {
                let mut toks = onset.clone();
                toks.extend_from_slice(right);
                if !toks.is_empty() {
                    out.push((
                        toks,
                        onset_groups.iter().chain(right_groups).copied().collect(),
                    ));
                }
            }
        }
        if stroke & WEAK != 0 {
            for (toks, _) in &mut out {
                toks.insert(0, Tok::V(WEAK_VOWEL));
            }
        }
        out
    }

    /// How `run`, an outline of the word whose sounds are `sounds` (`CMUdict` names, stress and
    /// spelling labels allowed: `N`, `EY1`, `T.ed`), splits its keys into those sounds: for each
    /// stroke, its chords of two keys or more and its vowel chord. Each stroke's sounds are matched
    /// in order against the word's (consonants after the vowel in any order), sounds the strokes
    /// leave out skipped (a vowel cheaply, a consonant dearly); a suffix chord after the first
    /// stroke may stand for the rest of the word, the star ladder's marker for nothing. The cheapest
    /// way wins; `None` when no way reads every stroke, or two equally cheap ways split the keys
    /// differently.
    #[must_use]
    #[allow(clippy::many_single_char_names)]
    pub fn split_for(&self, run: &[u32], sounds: &[String]) -> Option<Vec<Vec<u32>>> {
        let ids: Vec<u8> = sounds
            .iter()
            .map(|s| {
                let base: String = s
                    .split('.')
                    .next()
                    .unwrap_or(s)
                    .chars()
                    .filter(char::is_ascii_alphabetic)
                    .collect();
                self.sound_names
                    .iter()
                    .position(|n| *n == base)
                    .and_then(|i| u8::try_from(i).ok())
            })
            .collect::<Option<_>>()?;
        let n = ids.len();
        let vowel = |s: u8| self.sound_vowel.get(s as usize).copied().unwrap_or(false);
        let skip = |s: u8| if vowel(s) { 1u32 } else { 4 };
        let matches = |tok: Tok, s: u8| match tok {
            Tok::C(c) => c == s || (c == self.r_sound && s == self.er_sound),
            Tok::V(keys) => {
                vowel(s)
                    && (self.heard[vowel_index(keys)] | self.spelled_any[vowel_index(keys)])
                        & (1 << s)
                        != 0
            }
            Tok::S(v, _) => v == s,
        };
        // The cheapest way to match `toks` from `from`: in order up to the vowel, the rest in any
        // order (at most a few), each sound once; the end and the skips' cost
        let fit = |toks: &[Tok], from: usize| -> Option<(usize, u32)> {
            let head = toks
                .iter()
                .position(|t| !matches!(t, Tok::C(_)))
                .map_or(toks.len(), |p| p + 1);
            let mut at = from;
            let mut cost = 0;
            for &tok in &toks[..head] {
                let found = (at..n).find(|&j| matches(tok, ids[j]))?;
                cost += ids[at..found].iter().map(|&s| skip(s)).sum::<u32>();
                at = found + 1;
            }
            let tail = &toks[head..];
            if tail.is_empty() {
                return Some((at, cost));
            }
            if tail.len() > 4 {
                return None;
            }
            // The tail's sounds as a run right after: each a distinct later sound, the run's
            // skipped sounds paid for
            let mut best: Option<(usize, u32)> = None;
            let mut order: Vec<usize> = (0..tail.len()).collect();
            loop {
                let mut a = at;
                let mut c = cost;
                let mut ok = true;
                for &k in &order {
                    let Some(found) = (a..n).find(|&j| matches(tail[k], ids[j])) else {
                        ok = false;
                        break;
                    };
                    c += ids[a..found].iter().map(|&s| skip(s)).sum::<u32>();
                    a = found + 1;
                }
                if ok && best.is_none_or(|(_, b)| c < b) {
                    best = Some((a, c));
                }
                // The next permutation
                let Some(i) = (1..order.len()).rev().find(|&i| order[i - 1] < order[i]) else {
                    break;
                };
                let j = (i..order.len())
                    .rev()
                    .find(|&j| order[j] > order[i - 1])
                    .unwrap_or(i);
                order.swap(i - 1, j);
                order[i..].reverse();
            }
            best
        };
        // best[j]: the cheapest way to have read the strokes so far ending at sound j (a `Way`)
        let mut best: Vec<Option<Way>> = vec![None; n + 1];
        best[0] = Some((0, Vec::new(), false));
        let offer =
            |slot: &mut Option<Way>, cost: u32, groups: &Vec<Vec<u32>>, tie: bool| match slot {
                Some((c, g, t)) if *c == cost => {
                    *t |= tie || g != groups;
                }
                Some((c, _, _)) if *c < cost => {}
                _ => *slot = Some((cost, groups.clone(), tie)),
            };
        for (i, &stroke) in run.iter().enumerate() {
            let mut next: Vec<Option<Way>> = vec![None; n + 1];
            let alts = self.readings_grouped(stroke, i == 0);
            let suffix =
                i > 0 && stroke & JOIN != 0 && self.suffixes.iter().any(|&(s, _, _)| s == stroke);
            for (j, way) in best.iter().enumerate() {
                let Some((cost, groups, tie)) = way else {
                    continue;
                };
                if Self::is_marker(run, i) {
                    let mut g = groups.clone();
                    g.push(Vec::new());
                    offer(&mut next[j], *cost, &g, *tie);
                    continue;
                }
                for (toks, chords) in &alts {
                    if let Some((end, c)) = fit(toks, j) {
                        let mut g = groups.clone();
                        g.push(chords.clone());
                        offer(&mut next[end], cost + c, &g, *tie);
                    }
                }
                if suffix {
                    // The chord stands for an ending: whatever sounds are left from here on
                    let keys = stroke & RIGHT & !STAR;
                    let mut g = groups.clone();
                    g.push(if keys.count_ones() >= 2 {
                        vec![keys]
                    } else {
                        Vec::new()
                    });
                    for slot in &mut next[j..=n] {
                        offer(slot, cost + 2, &g, *tie);
                    }
                }
            }
            best = next;
        }
        let mut done: Option<Way> = None;
        for (j, way) in best.into_iter().enumerate() {
            let Some((cost, groups, tie)) = way else {
                continue;
            };
            let rest: u32 = ids[j..].iter().map(|&s| skip(s)).sum();
            offer(&mut done, cost + rest, &groups, tie);
        }
        let (_, groups, tie) = done?;
        (!tie).then_some(groups)
    }

    /// How the reading [`Self::answer_after`] gives `outline` split each stroke's keys into sounds:
    /// for each stroke, the key groups (two keys or more) that wrote one sound, and the vowel keys.
    /// A stroke the reading took whole (a known outline, a suffix chord, a misstroke of one) has
    /// none of its own: where it has two keys or more of a hand or of the vowels, which keymux would
    /// otherwise write a key each, nothing is reported for the run, so keymux writes it as an
    /// outline nothing splits (lyk's notation file: as the table reads its keys, `TKPWR-P` read
    /// as *group* is `GR-P`). `None` too when nothing is known: no reading close enough (the keys read back), a name, a
    /// spelled run, a run with a lock or a late star in it. The run is read again, tracing which
    /// reading of each stroke the winner came through, so it costs nothing unless asked.
    pub fn groups_after(&self, outline: &str, context: &str, lane: bool) -> Option<Vec<Vec<u32>>> {
        self.groups_in(&mut self.tracing(), outline, context, lane)
    }

    /// (Board) Working memory for [`Self::groups_in`]: one that traces.
    pub fn tracing(&self) -> Scratch {
        let mut sc = Scratch::new(self.node_count());
        sc.trace = true;
        sc
    }

    /// (Board) [`Self::groups_after`] in the caller's tracing working memory ([`Self::tracing`]), which may have a
    /// deadline ([`Scratch::set_deadline`]): the run is read again from its first stroke, as long as a run of the
    /// solver's takes, and the brain's loop cannot be away for that. Cut short ([`Scratch::expired`]) the answer is
    /// `None` and means nothing; asked again **for the same run in the same working memory** it goes on where it
    /// stopped (the strokes read, the walk of the one it was in), and gives what one call without a deadline
    /// gives. A working memory is for one run: its trail and its strokes' readings are that run's.
    pub fn groups_in(
        &self,
        sc: &mut Scratch,
        outline: &str,
        context: &str,
        lane: bool,
    ) -> Option<Vec<Vec<u32>>> {
        let run: Vec<u32> = outline
            .split('/')
            .map(parse_stroke)
            .collect::<Option<_>>()?;
        if lane
            || run.first().is_some_and(|s| s & SPELL != 0)
            || late_stars(&run) != run
            || last_lock(&run).is_some()
            || run.len() > MAX_RUN
        {
            return None;
        }
        debug_assert!(sc.trace, "a working memory that traces (Model::tracing)");
        sc.done = run.len();
        let limit = THRESHOLD + THRESHOLD_PER_STROKE * run.len() as u32;
        let best = self
            .solve_locked(sc, &run, 1, None, self.context_word(context))
            .into_iter()
            .next();
        // (Board) Cut short: nothing is known yet
        if sc.expired() {
            return None;
        }
        let best = best.filter(|r| r.cost <= limit)?;
        let mut groups = vec![Vec::new(); run.len()];
        let mut traced = vec![false; run.len()];
        let mut at = best.trail;
        while at != NO_BACK {
            let (back, stroke, alt) = sc.trail[at as usize];
            let toks = &sc.alts[stroke as usize][alt as usize].0;
            groups[stroke as usize] = self.groups_of(run[stroke as usize], stroke == 0, toks)?;
            traced[stroke as usize] = true;
            at = back;
        }
        // A stroke taken whole whose keys a table could group: its split is not known
        let groupable = |s: u32| {
            [LEFT, VOWELS, RIGHT]
                .iter()
                .any(|&part| (s & part).count_ones() >= 2)
        };
        if run.iter().zip(&traced).any(|(&s, &t)| !t && groupable(s)) {
            return None;
        }
        Some(groups)
    }

    /// A spelling-mode run, one letter a stroke.
    pub fn spelled(&self, run: &[u32]) -> Option<String> {
        let mut text = String::new();
        for &stroke in run {
            let bits = stroke & !(JOIN | SPELL | WEAK);
            text.push_str(&self.spelling.iter().find(|(b, _)| *b == bits)?.1);
        }
        Some(text)
    }

    /// The run's keys read back as plain sounds, the floor when no word is close.
    pub fn read_back(&self, run: &[u32]) -> Option<String> {
        let mut text = String::new();
        for (i, &stroke) in run.iter().enumerate() {
            if let Some((_, suffix, _)) = self
                .suffixes
                .iter()
                .find(|(s, _, _)| i > 0 && stroke & JOIN != 0 && *s == stroke)
            {
                text.push_str(suffix);
                continue;
            }
            let (toks, _) = self.readings(stroke, false).into_iter().next()?;
            for tok in toks {
                let sound = match tok {
                    Tok::C(s) | Tok::S(s, _) => s,
                    // The vowel key reads back as the commonest weak vowel's letter
                    Tok::V(WEAK_VOWEL) => {
                        text.push('a');
                        continue;
                    }
                    Tok::V(keys) => {
                        self.vowel_readings
                            .iter()
                            .find(|r| r.0 == keys && r.2 == 0)
                            .or_else(|| self.vowel_readings.iter().find(|r| r.0 == keys))?
                            .1
                    }
                };
                text.push_str(&self.sound_spelling[sound as usize]);
            }
        }
        (!text.is_empty()).then_some(text)
    }

    /// A stroke's readings, written out: what the solver thinks its keys can say.
    pub fn describe(&self, stroke: u32) -> Vec<String> {
        self.readings(stroke, true)
            .into_iter()
            .map(|(toks, cost)| {
                let names: Vec<String> = toks
                    .iter()
                    .map(|t| match *t {
                        Tok::C(s) => self.sound_names[s as usize].clone(),
                        Tok::V(k) => format!("V{k:x}"),
                        Tok::S(s, l) => format!("{}.{l}", self.sound_names[s as usize]),
                    })
                    .collect();
                format!("{} ({cost})", names.join(" "))
            })
            .collect()
    }
}

/// A stroke's readings with the vowel key's vowel first in each, when the key is down.
fn weak_first(stroke: u32, mut readings: Vec<(Vec<Tok>, u32)>) -> Vec<(Vec<Tok>, u32)> {
    if stroke & WEAK != 0 {
        for (toks, _) in &mut readings {
            toks.insert(0, Tok::V(WEAK_VOWEL));
        }
    }
    readings
}

/// The four vowel keys (`A O E U`) as a number 0..16.
const fn vowel_index(keys: u32) -> usize {
    (((keys >> 8) & 3) | (((keys >> 11) & 3) << 2)) as usize
}

/// A chord's place in key order: its lowest key that is not the star.
const fn place(keys: u32) -> u32 {
    let k = keys & !STAR;
    if k == 0 { 0 } else { k.trailing_zeros() }
}

/// English's spelling at a suffix, applied to `text` before `next` is added: *-s* is *-es* after
/// `s x z ch sh` (*climaxes*); *-logy* takes its *o* after anything but an `o` (*accidentology*);
/// `-ic` and *-ly* is *-ically* (*basically*); a consonant and `le` become `ly` with *-ly*
/// (`probable` + `ly`, *probably*; `simple`, *simply*) and `-ble` becomes `-bil` before *-ity*
/// (*probability*); a silent `e` drops before a vowel (`make` + `ing`); a `y` after a consonant
/// turns to `i` before anything but `i` and *-ship* (`happy` + `ness`, but *secretaryship*).
fn join_suffix(text: &mut String, next: &str) {
    let b = text.as_bytes();
    let n = b.len();
    let vowel = |c: u8| matches!(c, b'a' | b'e' | b'i' | b'o' | b'u');
    let next_vowel = next.starts_with(['a', 'e', 'i', 'o', 'u', 'y']);
    let next_i = next.starts_with('i');
    if next == "s"
        && (text.ends_with(['s', 'x', 'z']) || text.ends_with("ch") || text.ends_with("sh"))
    {
        // `climax` + `s` is *climaxes*
        text.push('e');
    } else if next == "logy" && n > 0 && b[n - 1] != b'o' {
        // `accident` + `logy` is *accidentology*: the joining *o* of *-ology*
        text.push('o');
    } else if text.ends_with("ic") && next == "ly" {
        // `basic` + `ly` is *basically*
        text.push_str("al");
    } else if n > 2 && text.ends_with("le") && !vowel(b[n - 3]) && next == "ly" {
        text.truncate(n - 2);
    } else if text.ends_with("ble") && next.starts_with("ity") {
        text.truncate(n - 2);
        text.push_str("il");
    } else if n > 1 && next_vowel && b[n - 1] == b'e' && !vowel(b[n - 2]) {
        text.pop();
    } else if n > 1 && !next_i && next != "ship" && b[n - 1] == b'y' && !vowel(b[n - 2]) {
        // `fly` + `s` is *flies*, `happy` + `ness` is *happiness*
        text.pop();
        text.push_str(if next == "s" { "ie" } else { "i" });
    }
}

/// One stroke's notation (`KAT`, `-T`, `+AO`, `~S`, `əTAK`, `#KOPL`) as its bits. The vowel key
/// is `ə` (or `'`), before every key but `#` (keymux writes it before `#`, lyk after).
pub fn parse_stroke(text: &str) -> Option<u32> {
    let (mut bits, text) = text
        .strip_prefix('+')
        .map(|rest| (JOIN, rest))
        .or_else(|| text.strip_prefix('~').map(|rest| (SPELL, rest)))
        .unwrap_or((0, text));
    let mut cursor = 0usize;
    for c in text.chars() {
        if c == 'ə' || c == '\'' {
            if bits & WEAK != 0 || cursor > 1 {
                return None;
            }
            bits |= WEAK;
            continue;
        }
        if c == '-' {
            cursor = cursor.max(RIGHT_START);
            continue;
        }
        let c = u8::try_from(c).ok()?;
        let at = KEYS[cursor..].iter().position(|&k| k == c)? + cursor;
        bits |= 1 << at;
        cursor = at + 1;
    }
    // No keys is no stroke, but for the join key alone: the lone `+` that locks a run's text in
    (bits & !(JOIN | SPELL | WEAK) != 0 || bits == JOIN || (bits == WEAK && text == "ə"))
        .then_some(bits)
}

// --- The board's additions (lykboard `firmware/steno-solver`): the flat image read in place, a working memory
// without a slot per trie node, and a hard deadline. ---

mod flat;
#[cfg(feature = "std")]
pub(crate) mod pack;
mod scratch;

pub use flat::{FLAT_MAGIC, FLAT_VERSION, FlatError, HOT_SECTIONS, header_reads, pin_plan};
pub use scratch::Deadline;
pub(crate) use scratch::SlotMap;

/// The small tables of a model, decoded into RAM at open (a few KB).
pub(crate) struct Small {
    sound_names: Vec<String>,
    sound_spelling: Vec<String>,
    sound_vowel: Vec<bool>,
    loose: u64,
    confusable: Vec<u64>,
    onset: Vec<(u32, Vec<u8>)>,
    coda: Vec<(u32, Vec<u8>)>,
    onset_cost: Vec<u32>,
    coda_cost: Vec<u32>,
    vowel_readings: Vec<(u32, u8, u8)>,
    vowel_right: Vec<(u32, u8, u8)>,
    prefixes: Vec<(u32, Vec<Vec<Tok>>)>,
    heard: [u64; 16],
    spelled_any: [u64; 16],
    spelled: Vec<Vec<u8>>,
    vowel_coda: Vec<(u32, u8, u8, u8)>,
    suffixes: Vec<(u32, String, bool)>,
    two_suffixes: Vec<(u32, u32, String, bool)>,
    spelling: Vec<(u32, String)>,
    r_sound: u8,
    er_sound: u8,
}
