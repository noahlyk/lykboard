//! English spelling rules for attaching a suffix to a word: `make` + `ing` is `making`, and `carry` + `s` is
//! `carries`.
//!
//! Plover's English Stenotype orthography, ported from `keymux/src/steno/orthography.rs`: the same ordered rules,
//! tried the same way against a word list. A rule's result counts as a word if it is in the list, and the most
//! common one wins; failing that, the first rule that matches decides, and failing that the two are simply joined.
//! Without a word list only the last two steps happen.
//!
//! One rule has a look-behind (`(?<![gin]a)r` before `ch` + `s`), which `regex-automata` lacks: the pattern drops
//! it and [`blocked_by_look_behind`] applies it to the match, which is the same thing for that rule.

use crate::regex::Regex;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// How suffixes are spelled: the formatter asks this.
pub trait Orthography {
    /// `suffix` attached to `word` the way English spells it. Anything after a space in `suffix` is kept as it is.
    fn add_suffix(&self, word: &str, suffix: &str) -> String;
}

/// A word list: each word's rank, the lower the commoner.
pub trait WordRank {
    fn rank(&self, word: &str) -> Option<u32>;
    /// Whether any word is listed.
    fn has_words(&self) -> bool;
}

impl WordRank for alloc::collections::BTreeMap<String, u32> {
    fn rank(&self, word: &str) -> Option<u32> {
        self.get(word).copied()
    }
    fn has_words(&self) -> bool {
        !self.is_empty()
    }
}

/// No word list: the rules alone.
#[derive(Clone, Copy, Debug, Default)]
pub struct Rules;

impl WordRank for Rules {
    fn rank(&self, _: &str) -> Option<u32> {
        None
    }
    fn has_words(&self) -> bool {
        false
    }
}

impl Orthography for Rules {
    fn add_suffix(&self, word: &str, suffix: &str) -> String {
        add_suffix(self, word, suffix)
    }
}

/// The rules and a word list.
#[derive(Clone, Copy, Debug)]
pub struct WithWords<W>(pub W);

impl<W: WordRank> Orthography for WithWords<W> {
    fn add_suffix(&self, word: &str, suffix: &str) -> String {
        add_suffix(&self.0, word, suffix)
    }
}

/// Read a word list as Plover does: whitespace-separated words, each followed by its rank.
pub fn parse_wordlist(text: &str) -> alloc::collections::BTreeMap<String, u32> {
    let mut fields = text.split_whitespace();
    let mut words = alloc::collections::BTreeMap::new();
    while let (Some(word), Some(rank)) = (fields.next(), fields.next()) {
        if let Ok(rank) = rank.parse() {
            words.insert(String::from(word), rank);
        }
    }
    words
}

/// Plover's `ORTHOGRAPHY_RULES`, in order: a pattern over `word ^ suffix` and what it becomes.
/// All are matched ignoring case.
const RULES: &[(&str, &str)] = &[
    // == +ly ==
    // artistic + ly = artistically
    (r"^(.*[aeiou]c) \^ ly$", r"\1ally"),
    // humble + ly = humbly (*humblely)
    // questionable +ly = questionably
    // triple +ly = triply
    (r"^(.+[aeioubmnp])le \^ ly$", r"\1ly"),
    // == +ry ==
    // statute + ry = statutory
    (r"^(.*t)e \^ (ry|ary)$", r"\1ory"),
    // confirm +tory = confirmatory (*confirmtory)
    (r"^(.+)m \^ tor(y|ily)$", r"\1mator\2"),
    // supervise +ary = supervisory (*supervisary)
    (r"^(.+)se \^ ar(y|ies)$", r"\1sor\2"),
    // == t +cy ==
    // frequent + cy = frequency (tcy/tecy removal)
    (r"^(.*[naeiou])te? \^ cy$", r"\1cy"),
    // == +s ==
    // establish + s = establishes (sibilant pluralization)
    (r"^(.*(?:s|sh|x|z|zh)) \^ s$", r"\1es"),
    // speech + s = speeches (soft ch pluralization)
    (r"^(.*(?:oa|ea|i|ee|oo|au|ou|l|n|r|t)ch) \^ s$", r"\1es"),
    // cherry + s = cherries (consonant + y pluralization)
    (r"^(.+[bcdfghjklmnpqrstvwxz])y \^ s$", r"\1ies"),
    // == y ==
    // die+ing = dying
    (r"^(.+)ie \^ ing$", r"\1ying"),
    // metallurgy + ist = metallurgist
    (r"^(.+[cdfghlmnpr])y \^ ist$", r"\1ist"),
    // beauty + ful = beautiful (y -> i)
    (r"^(.+[bcdfghjklmnpqrstvwxz])y \^ ([a-hj-xz].*)$", r"\1i\2"),
    // == +en ==
    // write + en = written
    (r"^(.+)te \^ en$", r"\1tten"),
    // Minessota +en = Minessotan (*Minessotaen)
    (r"^(.+[ae]) \^ e(n|ns)$", r"\1\2"),
    // == +ial ==
    // ceremony +ial = ceremonial (*ceremonyial)
    (r"^(.+)y \^ (ial|ially)$", r"\1\2"),
    // == +if ==
    // spaghetti +ification = spaghettification (*spaghettiification)
    // pretty +ify = prettify (*prettyify)
    (r"^(.+i) \^ if(y|ying|ied|ies|ication|ications)$", r"\1f\2"),
    (
        r"^(.*[^aeiou])y \^ if(y|ying|ied|ies|ication|ications)$",
        r"\1if\2",
    ),
    // == +ical ==
    // fantastic +ical = fantastical (*fantasticcal)
    (r"^(.+)ic \^ (ical|ically)$", r"\1\2"),
    // epistomology +ical = epistomological
    (r"^(.+)ology \^ ic(al|ally)$", r"\1ologic\2"),
    // oratory +ical = oratorical (*oratoryical)
    (r"^(.*)ry \^ ica(l|lly|lity)$", r"\1rica\2"),
    // == +ist ==
    // radical +ist = radicalist (*radicallist)
    (r"^(.*[l]) \^ is(t|ts)$", r"\1is\2"),
    // == +ity ==
    // complementary +ity = complementarity (*complementaryity)
    (r"^(.*)ry \^ ity$", r"\1rity"),
    // disproportional +ity = disproportionality (*disproportionallity)
    (r"^(.*)l \^ ity$", r"\1lity"),
    // == +ive, +tive ==
    // perform +tive = performative (*performtive)
    (r"^(.+)rm \^ tiv(e|ity|ities)$", r"\1rmativ\2"),
    // restore +tive = restorative
    (r"^(.+)e \^ tiv(e|ity|ities)$", r"\1ativ\2"),
    // == +ize ==
    // token +ize = tokenize (*tokennize)
    // token +ise = tokenise (*tokennise)
    (
        r"^(.+)y \^ iz(e|es|ing|ed|er|ers|ation|ations|able|ability)$",
        r"\1iz\2",
    ),
    (
        r"^(.+)y \^ is(e|es|ing|ed|er|ers|ation|ations|able|ability)$",
        r"\1is\2",
    ),
    // conditional +ize = conditionalize (*conditionallize)
    (
        r"^(.+)al \^ iz(e|ed|es|ing|er|ers|ation|ations|m|ms|able|ability|abilities)$",
        r"\1aliz\2",
    ),
    (
        r"^(.+)al \^ is(e|ed|es|ing|er|ers|ation|ations|m|ms|able|ability|abilities)$",
        r"\1alis\2",
    ),
    // spectacular +ization = spectacularization (*spectacularrization)
    (
        r"^(.+)ar \^ iz(e|ed|es|ing|er|ers|ation|ations|m|ms)$",
        r"\1ariz\2",
    ),
    (
        r"^(.+)ar \^ is(e|ed|es|ing|er|ers|ation|ations|m|ms)$",
        r"\1aris\2",
    ),
    // category +ize/+ise = categorize/categorise (*categoryize/*categoryise)
    // custom +izable/+isable = customizable/customisable (*custommizable/*custommisable)
    // fantasy +ize = fantasize (*fantasyize)
    (
        r"^(.*[lmnty]) \^ iz(e|es|ing|ed|er|ers|ation|ations|m|ms|able|ability|abilities)$",
        r"\1iz\2",
    ),
    (
        r"^(.*[lmnty]) \^ is(e|es|ing|ed|er|ers|ation|ations|m|ms|able|ability|abilities)$",
        r"\1is\2",
    ),
    // == +olog ==
    // criminal + ology = criminology
    // criminal + ologist = criminalogist (*criminallologist)
    (r"^(.+)al \^ olog(y|ist|ists|ical|ically)$", r"\1olog\2"),
    // == +ish ==
    // similar +ish = similarish (*similarrish)
    (r"^(.+)(ar|er|or) \^ ish$", r"\1\2ish"),
    // free + ed = freed
    (r"^(.+e)e \^ (e.+)$", r"\1\2"),
    // narrate + ing = narrating (silent e)
    (r"^(.+[bcdfghjklmnpqrstuvwxz])e \^ ([aeiouy].*)$", r"\1\2"),
    // == misc ==
    // defer + ed = deferred (consonant doubling)   XXX monitor(stress not on last syllable)
    (
        r"^(.*(?:[bcdfghjklmnprstvwxyz]|qu)[aeiou])([bcdfgklmnprtvz]) \^ ([aeiouy].*)$",
        r"\1\2\2\3",
    ),
];

/// Suffixes that stand for another before the rules are tried: `able` is also tried as `ible`.
const ALIASES: &[(&str, &str)] = &[("able", "ible"), ("ability", "ibility")];

/// The rule whose look-behind [`blocked_by_look_behind`] applies.
const SOFT_CH_RULE: usize = 7;

static COMPILED: once_cell::race::OnceBox<Vec<Regex>> = once_cell::race::OnceBox::new();

fn rules() -> &'static [Regex] {
    COMPILED.get_or_init(|| {
        alloc::boxed::Box::new(
            RULES
                .iter()
                .map(|(pattern, _)| {
                    Regex::new(&format!("(?i){pattern}"))
                        .unwrap_or_else(|| panic!("orthography rule {pattern}"))
                })
                .collect(),
        )
    })
}

/// `(?<![gin]a)r` in the soft-ch rule: the `r` before `ch` must not follow `[gin]a` (ignoring case). Only the `r`
/// alternative can end the stem in `rch`, so a stem ending `rch` matched through it.
fn blocked_by_look_behind(stem: &str) -> bool {
    let chars: Vec<char> = stem.chars().flat_map(char::to_lowercase).collect();
    let n = chars.len();
    n >= 5
        && chars[n - 3..] == ['r', 'c', 'h']
        && chars[n - 4] == 'a'
        && matches!(chars[n - 5], 'g' | 'i' | 'n')
}

/// What `\1` and `\2` in a rule's replacement stand for.
fn expand(template: &str, captures: &[Option<&str>]) -> String {
    let mut out = String::new();
    let mut chars = template.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(digit) = chars.clone().next().and_then(|d| d.to_digit(10)) {
                chars.next();
                out.push_str(
                    captures
                        .get(digit as usize)
                        .copied()
                        .flatten()
                        .unwrap_or(""),
                );
                continue;
            }
        }
        out.push(c);
    }
    out
}

/// The results of the rules that match `word ^ suffix`, and that pass `check`, in rule order.
fn candidates(word: &str, suffix: &str, check: &dyn Fn(&str) -> bool) -> Vec<String> {
    let text = format!("{word} ^ {suffix}");
    rules()
        .iter()
        .zip(RULES)
        .enumerate()
        .filter_map(|(i, (regex, (_, replacement)))| {
            let captures = regex.captures(&text)?;
            if i == SOFT_CH_RULE
                && blocked_by_look_behind(captures.get(1).copied().flatten().unwrap_or(""))
            {
                return None;
            }
            let expanded = expand(replacement, &captures);
            check(&expanded).then_some(expanded)
        })
        .collect()
}

fn add_suffix_to_word(words: &dyn WordRank, word: &str, suffix: &str) -> String {
    let in_list = |candidate: &str| words.rank(candidate).is_some();
    let mut found = Vec::new();
    if let Some((_, alias)) = ALIASES.iter().find(|(from, _)| *from == suffix) {
        found.extend(candidates(word, alias, &in_list));
    }
    // A plain join, if that is a word
    let simple = format!("{word}{suffix}");
    if in_list(&simple) {
        found.push(simple.clone());
    }
    found.extend(candidates(word, suffix, &in_list));
    // The commonest word wins, and of equally common ones the earlier
    if !found.is_empty() {
        found.sort_by_key(|candidate| words.rank(candidate).unwrap_or(u32::MAX));
        return found.swap_remove(0);
    }
    // No word to go by: the first rule that matches
    candidates(word, suffix, &|_| true)
        .into_iter()
        .next()
        .unwrap_or(simple)
}

/// `suffix` attached to `word` the way English spells it, by `words`. Anything after a space in `suffix` is kept
/// as it is.
pub fn add_suffix(words: &dyn WordRank, word: &str, suffix: &str) -> String {
    let (head, rest) = suffix
        .split_once(' ')
        .map_or((suffix, None), |(h, r)| (h, Some(r)));
    let mut out = add_suffix_to_word(words, word, head);
    if let Some(rest) = rest {
        out.push(' ');
        out.push_str(rest);
    }
    out
}
