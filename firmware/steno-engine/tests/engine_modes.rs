//! keymux's engine-mode tests (`keymux/src/steno/outline_follow_tests.rs`), through [`Engine`] over a packed
//! dictionary: the `{:outline:...}` commands and modes, the wrap mode, `{:normal}`. keymux's wasm reader and its
//! `07-lyk-outline-join` mod are the [`Run`] reader here (`+` joins, and so continues an outline).

#![allow(clippy::literal_string_with_formatting_args)]

use steno_engine::dict::{Builder, PackedDict};
use steno_engine::engine::{Engine, Repeat};
use steno_engine::formatter::Options;
use steno_engine::layout::{Layout, UNDO_STROKE};
use steno_engine::translate::{Reader, Translator};

/// Reads the one joined run `TPHAT/+STKPWAEUGS`; `+` joins when asked.
struct Run {
    joins: bool,
}

impl Reader for Run {
    fn joins(&self, stroke: u32) -> bool {
        self.joins && stroke & (1 << 23) != 0
    }
    fn read(&self, strokes: &[u32], _: &str, _: Option<u32>) -> Option<String> {
        (plus().render_strokes(strokes) == "TPHAT/+STKPWAEUGS")
            .then(|| "internationalization".to_string())
    }
}

fn plus() -> Layout {
    Layout { extra: vec!['+'] }
}

type E = Engine<PackedDict<'static>, Run>;

/// What keymux's test rig has in its folder.
const RIG: &str = r#"{"KAT": "cat", "TKOG": "dog"}"#;

/// An engine over [`DICT`] and `files` (JSON texts in priority order after it), with `notation` when given.
fn engine(joins: bool, files: &[&str], notation: Option<&str>) -> E {
    let layout = plus();
    let mut b = Builder::new();
    for text in [DICT, RIG].iter().chain(files) {
        b.add_table(steno_engine::dict::json::read(text, &layout).unwrap().0);
    }
    if let Some(file) = notation {
        b.set_notation(&layout, file, std::iter::once(&DICT).chain(files).copied())
            .unwrap();
    }
    let image: &'static [u8] = Box::leak(b.finish(0).into_boxed_slice());
    let dict = PackedDict::open(image, true).unwrap();
    let notation = dict.notation(layout.clone());
    let mut t = Translator::with_reader(
        dict,
        Run { joins },
        Options {
            start_attached: true,
            ..Options::default()
        },
    );
    t.set_layout(layout);
    Engine::new(t, notation)
}

fn bits(text: &str) -> u32 {
    if text == "*" {
        return UNDO_STROKE;
    }
    plus()
        .parse_stroke(text)
        .unwrap_or_else(|| panic!("{text} is not a stroke"))
}

fn typed(engine: &mut E, strokes: &str) -> String {
    for text in strokes.split_whitespace() {
        engine.stroke(bits(text), Repeat::No);
    }
    engine.translator.text().to_string()
}

fn joined_engine(_: &str) -> ((), E) {
    ((), engine(true, &[], None))
}

fn notation_engine(_: &str) -> ((), E) {
    ((), engine(false, &[], Some(NOTATION)))
}

fn controls_engine(_: &str) -> ((), E) {
    ((), engine(false, &[CONTROLS], None))
}

fn modal_engine(_: &str) -> ((), E) {
    ((), engine(false, &[MODAL], None))
}

#[allow(clippy::literal_string_with_formatting_args)] // dictionary entries, not formats
const DICT: &str = r##"{
    "PHRO*PBT": "{:outline:next}", "PHRO*EPBT": "{:outline:explain}",
    "PHRO*PBTS": "{:outline:next:keys}", "PHRO*EPBTS": "{:outline:explain:keys}",
    "PHRO*RPBS": "{:outline:last:keys}", "PHRO*RPB": "{:outline:last}",
    "PHRO*RBGS": "{:outline:raw}", "PHRO*RBGZ": "{:outline:raw:keys}", "*": "=undo",
    "TPHAT": "national", "KPA": "{-|}", "TKAOEU": "die", "KPA/TKAOEU": "today",
    "#TR-RL": "{:surround:next:`}", "+-Z": "{^ize}"
}"##;

/// A stand-in for a theory's notation file: `TPH` is `N`, `-PL` is `M`, number strokes in letters.
const NOTATION: &str = r#"{"number": "letters", "left": {"TPH": "N"}, "right": {"PL": "M"}}"#;

/// Controls for the mode tests: pass one stroke through, the grave wrap mode, `{:normal}`.
#[allow(clippy::literal_string_with_formatting_args)] // dictionary entries, not formats
const CONTROLS: &str = r#"{
    "PHRO*Z": "{:transparent}{:normal:next}",
    "TKR*": "{:transparent}{:surround:each:`}",
    "PHRO*": "{:transparent}{:normal}"
}"#;

/// The modal outline strokes, one of them with the backtick wrap as lyk writes it.
#[allow(clippy::literal_string_with_formatting_args)] // dictionary entries, not formats
const MODAL: &str = r##"{
    "#PHRO*EPBT": "{:transparent}{:outline:explain:each}{:surround:each:`}",
    "#PHRO*PBT": "{:transparent}{:outline:next:each}",
    "PHRO*PBTD": "{:transparent}{:surround:once:`}{:outline:next}",
    "PHRO*RPBD": "{:transparent}{:surround:once:`}{:outline:last}",
    "PHRO*": "{:transparent}{:normal}"
}"##;

/// A strict stand-in for lyk's notation: `TPH` is `N`, `-GS` is `ŠN`, `-PL` is `M`, and only
/// the outlines in `agree` have a known split (any other stroke is written a key each).
const STRICT: &str = r#"{"number": "letters", "left": {"TPH": "N"},
    "right": {"GS": "ŠN", "PL": "M"}, "agree": ["TPH-GS", "TPHAT", "+-PL"]}"#;

#[test]
fn explain_follows_a_joined_run_and_retypes_it_whole() {
    let (_rig, mut e) = joined_engine("outline-explain-run");
    assert_eq!(typed(&mut e, "PHRO*EPBT TPHAT"), "TPHAT -> national");
    assert_eq!(
        typed(&mut e, "+STKPWAEUGS"),
        "TPHAT/+STKPWAEUGS -> internationalization"
    );
    // A stroke that starts a translation of its own ends it, and translates as ever
    assert_eq!(
        typed(&mut e, "KAT"),
        "TPHAT/+STKPWAEUGS -> internationalization cat"
    );
}

#[test]
fn next_follows_a_joined_run() {
    let (_rig, mut e) = joined_engine("outline-next-run");
    assert_eq!(typed(&mut e, "PHRO*PBT TPHAT"), "TPHAT");
    assert_eq!(typed(&mut e, "+STKPWAEUGS"), "TPHAT/+STKPWAEUGS");
    assert_eq!(typed(&mut e, "TKOG"), "TPHAT/+STKPWAEUGS dog");
}

#[test]
fn explain_follows_a_multi_stroke_entry() {
    let (_rig, mut e) = joined_engine("outline-explain-entry");
    assert_eq!(typed(&mut e, "PHRO*EPBT KPA"), "KPA -> {-|}");
    assert_eq!(typed(&mut e, "TKAOEU"), "KPA/TKAOEU -> today");
    let (_rig, mut e) = joined_engine("outline-next-entry");
    assert_eq!(typed(&mut e, "PHRO*PBT KPA TKAOEU KAT"), "KPA/TKAOEU cat");
}

#[test]
fn a_pending_surround_wraps_the_explanation_each_time_it_is_typed() {
    let (_rig, mut e) = joined_engine("outline-surround");
    assert_eq!(
        typed(&mut e, "#TR-RL PHRO*EPBT TPHAT"),
        "`TPHAT -> national`"
    );
    assert_eq!(
        typed(&mut e, "+STKPWAEUGS"),
        "`TPHAT/+STKPWAEUGS -> internationalization`"
    );
    // Used up: the next word is not wrapped
    assert_eq!(
        typed(&mut e, "KAT"),
        "`TPHAT/+STKPWAEUGS -> internationalization` cat"
    );
}

#[test]
fn undo_takes_back_the_whole_explanation() {
    let (_rig, mut e) = joined_engine("outline-undo");
    assert_eq!(
        typed(&mut e, "KAT PHRO*EPBT TPHAT +STKPWAEUGS *"),
        "cat",
        "the explanation goes as one, the shorter one is not put back"
    );
    assert_eq!(typed(&mut e, "*"), "");
    // Undo in the middle of an entry too, and following has ended
    assert_eq!(typed(&mut e, "PHRO*PBT KPA *"), "");
    assert_eq!(typed(&mut e, "TKAOEU"), "die");
}

#[test]
fn the_arming_stroke_struck_twice_types_itself_once() {
    let (_rig, mut e) = joined_engine("outline-double");
    assert_eq!(typed(&mut e, "PHRO*PBT PHRO*PBT"), "PHRO*PBT");
    assert_eq!(typed(&mut e, "KAT"), "PHRO*PBT cat");
    let (_rig, mut e) = joined_engine("outline-double-explain");
    assert_eq!(
        typed(&mut e, "PHRO*EPBT PHRO*EPBT KAT"),
        "PHRO*EPBT -> {:outline:explain} cat"
    );
    // Struck again while following: following ends and it arms again
    let (_rig, mut e) = joined_engine("outline-rearm");
    assert_eq!(
        typed(&mut e, "PHRO*EPBT TPHAT PHRO*EPBT KAT"),
        "TPHAT -> national KAT -> cat"
    );
}

#[test]
fn the_keys_forms_write_every_key_where_the_notation_has_aliases() {
    let (_rig, mut e) = notation_engine("outline-keys");
    assert_eq!(typed(&mut e, "PHRO*PBT TPHAT"), "NAT");
    assert_eq!(typed(&mut e, "PHRO*PBTS TPHAT"), "NAT TPHAT");
    let (_rig, mut e) = notation_engine("outline-keys-explain");
    assert_eq!(
        typed(&mut e, "PHRO*EPBTS KPA TKAOEU"),
        "KPA/TKAOEU -> today"
    );
    let (_rig, mut e) = notation_engine("outline-keys-last");
    assert_eq!(typed(&mut e, "TPHAT PHRO*RPB"), "national NAT");
    assert_eq!(typed(&mut e, "PHRO*RPBS"), "national NAT TPHAT");
}

#[test]
fn raw_mode_types_each_stroke_as_notation_until_the_same_stroke_ends_it() {
    let (_rig, mut e) = notation_engine("outline-raw");
    assert_eq!(typed(&mut e, "PHRO*RBGS"), "");
    assert_eq!(typed(&mut e, "TPHAT KAT"), "NAT KAT");
    // Undo still works, taking the last stroke's text back
    assert_eq!(typed(&mut e, "*"), "NAT");
    assert_eq!(typed(&mut e, "PHRO*RBGS"), "NAT");
    assert_eq!(typed(&mut e, "TPHAT"), "NAT national");
}

#[test]
fn raw_keys_mode_writes_keys_and_either_toggle_switches_style() {
    let (_rig, mut e) = notation_engine("outline-raw-keys");
    assert_eq!(typed(&mut e, "PHRO*RBGZ TPHAT"), "TPHAT");
    // The other style switches over instead of ending the mode
    assert_eq!(typed(&mut e, "PHRO*RBGS TPHAT"), "TPHAT NAT");
    assert_eq!(typed(&mut e, "PHRO*RBGS TPHAT"), "TPHAT NAT national");
}

#[test]
fn normal_lets_go_of_raw_mode_and_what_is_armed() {
    let (_rig, mut e) = notation_engine("outline-normal");
    assert_eq!(typed(&mut e, "PHRO*RBGS TPHAT"), "NAT");
    e.normal();
    assert_eq!(typed(&mut e, "TPHAT"), "NAT national");
    // An armed outline is let go too
    e.stroke(bits("PHRO*PBT"), Repeat::No);
    e.normal();
    assert_eq!(typed(&mut e, "KAT"), "NAT national cat");
    // A wrap armed before is let go
    assert_eq!(typed(&mut e, "#TR-RL"), "NAT national cat");
    e.normal();
    assert_eq!(typed(&mut e, "KAT"), "NAT national cat cat");
}

#[test]
fn raw_mode_survives_leaving_and_entering_the_layer_and_what_is_armed_does_not() {
    let (_rig, mut e) = notation_engine("outline-raw-sticky");
    typed(&mut e, "PHRO*RBGS");
    e.enter();
    assert_eq!(typed(&mut e, "TPHAT"), "NAT");
    let (_rig, mut e) = notation_engine("outline-armed-drops");
    typed(&mut e, "PHRO*PBT");
    e.enter();
    assert_eq!(typed(&mut e, "TPHAT"), "national");
}

#[test]
fn raw_mode_types_other_outline_commands_as_their_outline() {
    let (_rig, mut e) = controls_engine("raw-types-commands");
    assert_eq!(
        typed(&mut e, "PHRO*RBGS PHRO*PBT PHRO*EPBT #TR-RL"),
        "PHRO*PBT PHRO*EPBT 2R-R8"
    );
    // Raw mode is still on: nothing was armed
    assert_eq!(typed(&mut e, "TPHAT"), "PHRO*PBT PHRO*EPBT 2R-R8 TPHAT");
}

#[test]
fn normal_next_lets_one_stroke_act_and_the_mode_carries_on() {
    let (_rig, mut e) = controls_engine("raw-pass-next");
    assert_eq!(
        typed(&mut e, "PHRO*RBGS TPHAT PHRO*Z TPHAT"),
        "TPHAT national"
    );
    assert_eq!(typed(&mut e, "TPHAT"), "TPHAT national TPHAT");
}

#[test]
fn the_wrap_mode_wraps_every_word_until_normal() {
    let (_rig, mut e) = controls_engine("wrap-each");
    assert_eq!(typed(&mut e, "KAT TKR* TPHAT KAT"), "cat `national` `cat`");
    assert_eq!(typed(&mut e, "PHRO* KAT"), "cat `national` `cat` cat");
}

#[test]
fn the_wrap_mode_wraps_each_outline_in_raw_mode_and_only_normal_ends_it() {
    let (_rig, mut e) = controls_engine("wrap-each-raw");
    assert_eq!(typed(&mut e, "PHRO*RBGS TKR* TPHAT KAT"), "`TPHAT` `KAT`");
    assert_eq!(typed(&mut e, "TKR* TPHAT"), "`TPHAT` `KAT` `TPHAT`");
    assert_eq!(
        typed(&mut e, "PHRO* TPHAT"),
        "`TPHAT` `KAT` `TPHAT` national"
    );
}

#[test]
fn modal_explain_writes_word_after_word_each_in_backticks() {
    let (_rig, mut e) = modal_engine("modal-explain");
    assert_eq!(
        typed(&mut e, "#PHRO*EPBT TPHAT KAT"),
        "`TPHAT -> national` `KAT -> cat`"
    );
    // A multi-stroke word is one outline, typed again in place as it grows
    assert_eq!(
        typed(&mut e, "KPA TKAOEU"),
        "`TPHAT -> national` `KAT -> cat` `KPA/TKAOEU -> today`"
    );
    // Undo takes the last outline back, and the mode carries on
    assert_eq!(typed(&mut e, "*"), "`TPHAT -> national` `KAT -> cat`");
    assert_eq!(
        typed(&mut e, "TPHAT"),
        "`TPHAT -> national` `KAT -> cat` `TPHAT -> national`"
    );
    // Striking it again changes nothing: normal ends it, and the wrap with it
    assert_eq!(
        typed(&mut e, "#PHRO*EPBT KAT"),
        "`TPHAT -> national` `KAT -> cat` `TPHAT -> national` `KAT -> cat`"
    );
    assert_eq!(
        typed(&mut e, "PHRO* KAT"),
        "`TPHAT -> national` `KAT -> cat` `TPHAT -> national` `KAT -> cat` cat"
    );
}

#[test]
fn modal_next_writes_outlines_until_normal() {
    let (_rig, mut e) = modal_engine("modal-next");
    assert_eq!(
        typed(&mut e, "#PHRO*PBT TPHAT KPA TKAOEU"),
        "TPHAT KPA/TKAOEU"
    );
    assert_eq!(typed(&mut e, "PHRO* KAT"), "TPHAT KPA/TKAOEU cat");
}

#[test]
fn the_modal_form_survives_leaving_and_entering_the_layer() {
    let (_rig, mut e) = modal_engine("modal-enter");
    typed(&mut e, "#PHRO*PBT TPHAT");
    e.enter();
    assert_eq!(typed(&mut e, "KAT"), "TPHAT KAT");
}

#[test]
fn a_one_shot_outline_in_backticks_wraps_that_outline_only() {
    let (_rig, mut e) = modal_engine("once-ticks");
    assert_eq!(typed(&mut e, "PHRO*PBTD KPA TKAOEU"), "`KPA/TKAOEU`");
    assert_eq!(typed(&mut e, "KAT"), "`KPA/TKAOEU` cat");
    assert_eq!(typed(&mut e, "PHRO*RPBD"), "`KPA/TKAOEU` cat `KAT`");
}

#[test]
fn a_modal_stroke_without_backticks_drops_the_backticks_of_the_one_before() {
    let (_rig, mut e) = modal_engine("modal-switch");
    assert_eq!(typed(&mut e, "#PHRO*EPBT TPHAT"), "`TPHAT -> national`");
    assert_eq!(typed(&mut e, "#PHRO*PBT KAT"), "`TPHAT -> national` KAT");
}

#[test]
fn a_join_stroke_continues_the_outline_past_the_engines_grouping() {
    let mut e = engine(false, &[], None);
    assert_eq!(typed(&mut e, "PHRO*EPBT TPHAT +-Z"), "TPHAT -> nationalize");
    let mut e = engine(true, &[], None);
    assert_eq!(
        typed(&mut e, "PHRO*EPBT TPHAT +-Z"),
        "TPHAT/+-Z -> national {^ize}"
    );
    assert_eq!(typed(&mut e, "KAT"), "TPHAT/+-Z -> national {^ize} cat");
    assert_eq!(
        typed(&mut e, "TPHAT +-Z"),
        "TPHAT/+-Z -> national {^ize} cat nationalize"
    );
}

#[test]
fn the_outline_commands_write_the_theorys_notation() {
    let mut e = engine(false, &[], Some(NOTATION));
    assert_eq!(typed(&mut e, "PHRO*PBT TPHAT"), "NAT");
    assert_eq!(
        typed(&mut e, "PHRO*EPBT KPA TKAOEU"),
        "NAT KPA/TKAOEU -> today"
    );
    let mut e = engine(false, &[], Some(NOTATION));
    assert_eq!(
        typed(&mut e, "PHRO*EPBT #TR-RL"),
        "#TR-RL -> {:surround:next:`}"
    );
    let mut e = engine(false, &[], None);
    assert_eq!(typed(&mut e, "PHRO*PBT TPHAT"), "TPHAT");
    assert_eq!(typed(&mut e, "PHRO*PBT #TR-RL"), "TPHAT 2R-R8");
}

#[test]
fn a_strict_notation_groups_only_known_splits() {
    let words = r#"{"TPH-GS": "nation", "+-PL": "{^ism}", "HRAFT": "{:outline:last}"}"#;
    let mut e = engine(true, &[words], Some(STRICT));
    assert_eq!(typed(&mut e, "PHRO*PBT TPH-GS"), "N-\u{160}N");
    assert_eq!(
        typed(&mut e, "TPH-GS HRAFT"),
        "N-\u{160}N nation N-\u{160}N"
    );
    let mut e = engine(true, &[words], Some(STRICT));
    assert_eq!(typed(&mut e, "PHRO*PBT TPH-PL"), "TPH-PL");
    // `TPHAT/+-PL` is not known whole: each translation is written as its own outline is
    let mut e = engine(true, &[words], Some(STRICT));
    assert_eq!(
        typed(&mut e, "PHRO*EPBT TPHAT +-PL"),
        "NAT/+-M -> national {^ism}"
    );
}

#[test]
fn a_held_command_runs_once_and_a_held_word_is_one_run() {
    let mut e = engine(
        false,
        &[r#"{"SKWR*": "{:transparent}{:outline:last}"}"#],
        None,
    );
    typed(&mut e, "KAT");
    for repeat in [Repeat::First, Repeat::Again, Repeat::Again] {
        e.stroke(bits("SKWR*"), repeat);
    }
    assert_eq!(e.translator.text(), "cat KAT");
    let mut e = engine(false, &[], None);
    typed(&mut e, "KAT TPHAT");
    e.stroke(bits("TPHAT"), Repeat::First);
    e.stroke(bits("TPHAT"), Repeat::Again);
    assert_eq!(e.translator.text(), "cat national national national");
    assert_eq!(typed(&mut e, "*"), "cat");
}

#[test]
fn first_up_sends_when_a_key_outside_the_exceptions_comes_up() {
    let e = engine(
        false,
        &[r#"{"KA*T": "cat{:firstup}", "TKO*G": "{:firstup:except=TK}dog", "KO*G": "cog"}"#],
        None,
    );
    let k = bits("K");
    assert!(e.sends_early(k, bits("KA*T")));
    assert!(!e.sends_early(bits("TK"), bits("TKO*G")));
    assert!(e.sends_early(bits("-G"), bits("TKO*G")));
    assert!(!e.sends_early(k, bits("KO*G")));
}

/// keymux 366571b: a one-shot wrap is not in the history, so undoing the word it wrapped drops it instead of
/// arming it again for the next word (keymux's test unchanged).
#[test]
#[allow(clippy::literal_string_with_formatting_args)] // commands, not formats
fn undoing_what_a_one_shot_wrap_wrapped_drops_the_wrap() {
    let mut e = engine(
        false,
        &[r#"{"WR*P": "{:transparent}{:surround:once:`}"}"#],
        None,
    );
    assert_eq!(typed(&mut e, "KAT WR*P TKOG"), "cat `dog`");
    assert_eq!(typed(&mut e, "*"), "cat");
    assert_eq!(typed(&mut e, "TKOG"), "cat dog");
}
