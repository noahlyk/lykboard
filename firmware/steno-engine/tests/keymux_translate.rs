//! keymux's translator tests (`keymux/src/steno/translate.rs`), the ones that need no plugin runtime, files,
//! threads or held runs, run against the port (extracted unchanged but for indentation). keymux's wasm test plugin
//! `SHOUT_PLUGIN` (the outline upper-cased, bit 23 a join key) is the [`Shout`] reader here. Key combinations are
//! compared as Plover writes them (keymux compares the key events they become).

#![allow(
    clippy::literal_string_with_formatting_args,
    clippy::too_many_lines,
    dead_code
)]

use steno_engine::dict::{Builder, PackedDict};
use steno_engine::formatter::{Op, Options};
use steno_engine::layout::{Layout, UNDO_STROKE};
use steno_engine::translate::{OutputOp, Reader, Translator, undo_or_combo};

type T = Translator<PackedDict<'static>, Shout>;

/// keymux's test plugins: `SHOUT_PLUGIN` reads any one-word run as its outline upper-cased (bit 23 joins),
/// `ECHO_CONTEXT` as `(TEXT BEFORE|OUTLINE)`; off, only the join key.
struct Shout {
    layout: Layout,
    on: bool,
    echo: bool,
}

impl Reader for Shout {
    fn joins(&self, stroke: u32) -> bool {
        stroke & (1 << 23) != 0
    }
    fn read(&self, strokes: &[u32], before: &str, _: Option<u32>) -> Option<String> {
        if self.echo {
            return Some(format!(
                "({before}|{})",
                self.layout.render_strokes(strokes)
            ));
        }
        self.on
            .then(|| self.layout.render_strokes(strokes).to_uppercase())
    }
}

fn render_stroke(bits: u32) -> String {
    Layout::plover().render_stroke(bits)
}

/// keymux's `with_context_plugin`: the dictionary, then a reader echoing the text before each outline.
fn with_context_plugin(json: &str, _name: &str) -> T {
    Translator::with_reader(
        packed(json, &Layout::plover(), &[]),
        Shout {
            layout: Layout::plover(),
            on: false,
            echo: true,
        },
        Options {
            start_attached: true,
            ..Options::default()
        },
    )
}

fn plus() -> Layout {
    Layout { extra: vec!['+'] }
}

fn stroke(text: &str) -> u32 {
    if text == "*" {
        return UNDO_STROKE;
    }
    Layout::plover()
        .parse_stroke(text)
        .unwrap_or_else(|| panic!("{text} is not a stroke"))
}

fn joined_stroke(text: &str) -> u32 {
    if text == "*" {
        return UNDO_STROKE;
    }
    plus()
        .parse_stroke(text)
        .unwrap_or_else(|| panic!("{text} is not a stroke"))
}

fn packed(json: &str, layout: &Layout, extra: &[(Vec<u32>, &str)]) -> PackedDict<'static> {
    let (mut entries, _) = steno_engine::dict::json::read(json, layout).unwrap();
    for (strokes, text) in extra {
        entries.push((strokes.clone(), (*text).to_string()));
    }
    let mut b = Builder::new();
    b.add_table(entries);
    let image: &'static [u8] = Box::leak(b.finish(0).into_boxed_slice());
    PackedDict::open(image, true).unwrap()
}

fn translator(json: &str) -> T {
    Translator::with_reader(
        packed(json, &Layout::plover(), &[]),
        Shout {
            layout: Layout::plover(),
            on: false,
            echo: false,
        },
        Options {
            start_attached: true,
            ..Options::default()
        },
    )
}

/// keymux's `class_translator`: the shout plugin after the dictionary, `+` its join key.
fn class_translator(json: &str, _name: &str) -> T {
    let mut t = Translator::with_reader(
        packed(json, &plus(), &[]),
        Shout {
            layout: plus(),
            on: true,
            echo: false,
        },
        Options {
            start_attached: true,
            ..Options::default()
        },
    );
    t.set_layout(plus());
    t
}

/// keymux's `join_dict_translator`: `KAT/+-G` is "catting", and a plugin that only declares the join key.
fn join_dict_translator() -> T {
    let kat = Layout::plover().parse_stroke("KAT").unwrap();
    let joined_g = Layout::plover().parse_stroke("-G").unwrap() | (1 << 23);
    Translator::with_reader(
        packed(
            r#"{"KAT": "cat", "-G": "ging"}"#,
            &Layout::plover(),
            &[(vec![kat, joined_g], "catting")],
        ),
        Shout {
            layout: Layout::plover(),
            on: false,
            echo: false,
        },
        Options {
            start_attached: true,
            ..Options::default()
        },
    )
}

fn type_strokes(json: &str, strokes: &[&str]) -> String {
    let mut t = translator(json);
    for s in strokes {
        t.stroke(stroke(s));
    }
    t.text().to_string()
}

fn run(t: &mut T, strokes: &[&str]) -> String {
    for s in strokes {
        t.stroke(joined_stroke(s));
    }
    t.text().to_string()
}

const fn history_len(t: &T) -> usize {
    t.history().state.translations.len()
}

fn commands_of(t: &mut T, stroke_text: &str) -> Vec<String> {
    t.stroke(stroke(stroke_text))
        .into_iter()
        .filter_map(|op| match op {
            OutputOp::Command(command) => Some(command),
            _ => None,
        })
        .collect()
}

/// The key combination one stroke sends, lower-cased: keymux compares the key events, and key names are not
/// case-sensitive there (`ctrl+backspace` and `Control_L(BackSpace)` press the same keys).
fn keys_of(t: &mut T, text: &str) -> String {
    t.stroke(joined_stroke(text))
        .into_iter()
        .find_map(|op| match op {
            OutputOp::Combo(c) => Some(c.to_lowercase()),
            _ => None,
        })
        .unwrap_or_default()
}

fn word_delete_keys() -> String {
    "control_l(backspace)".to_string()
}

const BACK_DICT: &str = r#"{"KAT": "cat", "TKOG": "dog", "SPW": "{:back}", "PW-FP": "{:back:3}"}"#;

const HISTORY_DICT: &str = r#"{
    "KAT": "cat", "TKOG": "dog", "-G": "{^ing}", "PWEUPBG": "big",
    "R*": "{:redo}", "A*": "=undo:2", "*U": "{:undo_word}", "KWR*": "{:again}", "S*": "{:swap}"
}"#;

const SPACE_DICT: &str = r#"{
    "H*EU": "hi", "KAT": "cat", "TKOG": "dog", "KAT/TKOG": "catdog",
    "SP*": "{*!}", "S-PD": "{*?}", "R*E": "{:redo}"
}"#;

const COMMAND_JSON: &str =
    r#"{"KAT": "cat", "TKOG": "dog", "PHR*UP": "{:lookup}", "PHR*UP/TKOG": "lookdog"}"#;

#[allow(clippy::literal_string_with_formatting_args)] // markers, not formats
const CLASS_JSON: &str = r#"{
    "THAS": "thanks", "THAS/+EUFG": "thanksgiving", "TKOG": "dog", "KAT": "cat",
    "PHRUP": "{:lookup}", "STKPW": "{:transparent}{plover:focus}",
    "TKPWA": "{:transparent}ignored text",
    "SP": "{^ ^}", "*": "=undo", "R-R": "{#Return}", "HR-L": "{#Left}", "PWA*RG": "{:barrier}",
    "R*L": "{#Right}{:nobarrier}", "KA*PD": "{#Control_L(c)}", "RA*P": "{:back}"
}"#;

#[allow(clippy::literal_string_with_formatting_args)] // markers, not formats
const UNDO_OR_JSON: &str = r#"{
    "KAT": "cat", "TKOG": "dog", "PHRUP": "{:lookup}", "STKPW": "{:transparent}{plover:focus}",
    "HR-L": "{#Left}", "PWA*RG": "{:barrier}", "TKEL": "{#Control_L(BackSpace)}",
    "*U": "{:undo_or:Control_L(a)}", "*E": "{:undo_or:ctrl+backspace}",
    "*EU": "{:undo_or_ctrl+backspace}", "*P": "{:undo_or}", "*": "=undo", "R-R": "{:redo}"
}"#;

const CONTROL_JSON: &str = r#"{"KAT": "cat", "TKOG": "dog", "-G": "{^ing}",
    "SKWR": "{:overlay:toggle}", "SKWR*": "{:tape:clear}", "-FP": "{:lookup:toggle}",
    "-B": "{:tape:sideways}"}"#;

const CONTROL_CLASS_JSON: &str = r#"{
    "THAS": "thanks", "THAS/+EUFG": "thanksgiving", "KAT": "cat", "-G": "{^ing}",
    "SKWR": "{:overlay:toggle}", "SKWR*": "{:tape:clear}", "-FP": "{:lookup:toggle}"
}"#;

#[test]
fn back_erases_a_character_and_undo_types_it_again() {
    let mut t = translator(BACK_DICT);
    t.stroke(stroke("KAT"));
    t.stroke(stroke("TKOG"));
    assert_eq!(t.text(), "cat dog");
    t.stroke(stroke("SPW"));
    assert_eq!(t.text(), "cat do");
    // Undo puts the character back and sends nothing else
    let ops = t.stroke_ops(stroke("*"));
    assert_eq!(ops, vec![Op::Text("g".to_string())]);
    assert_eq!(t.text(), "cat dog");
    // The next undo takes the word as usual
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "cat");
}

#[test]
fn back_with_a_count_erases_that_many() {
    let mut t = translator(BACK_DICT);
    t.stroke(stroke("KAT"));
    t.stroke(stroke("TKOG"));
    t.stroke(stroke("PW-FP"));
    assert_eq!(t.text(), "cat ");
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "cat dog");
}

#[test]
fn a_plugin_is_told_the_text_typed_before_the_outline() {
    let mut t = with_context_plugin(r#"{"TKOG": "dog"}"#, "before");
    t.stroke(stroke("KAT"));
    assert_eq!(t.text(), "(|KAT)", "nothing before the first stroke");
    t.stroke(stroke("TKOG"));
    t.stroke(stroke("TOP"));
    assert_eq!(t.text(), "(|KAT) dog ((|KAT) dog|TOP)");
}

#[test]
fn a_run_is_told_the_text_before_its_first_stroke_never_its_own() {
    let mut t = with_context_plugin(r#"{"TKOG": "dog"}"#, "run");
    t.stroke(stroke("TKOG"));
    t.stroke(stroke("KAT"));
    assert_eq!(t.text(), "dog (dog|KAT)");
    // Bit 23 is the plugin's join key: the run KAT/TOP is one word, asked about whole
    t.stroke(stroke("TOP") | (1 << 23));
    assert_eq!(
        t.text(),
        "dog (dog|KAT/TOP)",
        "what the run typed so far is not part of what came before it"
    );
}

#[test]
fn a_wall_leaves_a_plugin_nothing_before_the_outline() {
    let mut t = with_context_plugin(r#"{"TKOG": "dog"}"#, "wall");
    t.stroke(stroke("TKOG"));
    // A key press, a window change: what is at the cursor is no longer known
    t.start_fresh();
    t.stroke(stroke("KAT"));
    assert_eq!(t.text(), "(|KAT)");
}

#[test]
fn a_stroke_that_moves_the_cursor_is_a_wall_too() {
    let mut t = with_context_plugin(r#"{"TKOG": "dog", "HREFT": "{#Left}"}"#, "barrier");
    t.stroke(stroke("TKOG"));
    t.stroke(stroke("HREFT"));
    t.stroke(stroke("KAT"));
    assert_eq!(
        t.text(),
        "dog (|KAT)",
        "the screen no longer says what is at the cursor"
    );
    t.stroke(stroke("TOP"));
    assert_eq!(
        t.text(),
        "dog (|KAT) ( (|KAT)|TOP)",
        "what was typed after it is known again"
    );
}

#[test]
fn the_text_before_is_cut_to_its_last_256_bytes_on_a_character_boundary() {
    // 401 bytes: the last 256 start inside an `é`, so the cut moves on past it
    let long = format!("{}x", "é".repeat(200));
    let mut t = with_context_plugin(&format!(r#"{{"TKOG": "{long}"}}"#), "cap");
    t.stroke(stroke("TKOG"));
    t.stroke(stroke("KAT"));
    let told = format!("{}x", "é".repeat(127));
    assert_eq!(told.len(), 255);
    assert_eq!(t.text(), format!("{long} ({told}|KAT)"));
}

#[test]
fn a_join_key_stroke_only_matches_glued_onto_what_came_before() {
    let joined_g = Layout::plover().parse_stroke("-G").unwrap() | (1 << 23);
    // The plain stroke on its own still means what it always did
    let mut t = join_dict_translator();
    t.stroke(stroke("KAT"));
    t.stroke(stroke("-G"));
    assert_eq!(t.text(), "cat ging");
    // With the join key down, the same keys glue onto "cat" instead
    let mut t = join_dict_translator();
    t.stroke(stroke("KAT"));
    t.stroke(joined_g);
    assert_eq!(t.text(), "catting");
}

#[test]
fn a_join_key_stroke_is_never_a_word_by_itself() {
    // Nothing comes before it to glue onto, and "-G" alone (without the join key) is a
    // different stroke, so this matches nothing: raw keys, not "ging"
    let joined_g = Layout::plover().parse_stroke("-G").unwrap() | (1 << 23);
    let mut t = join_dict_translator();
    t.stroke(joined_g);
    assert_eq!(t.text(), render_stroke(joined_g));
}

#[test]
fn back_with_nothing_typed_presses_backspace() {
    let mut t = translator(BACK_DICT);
    let ops = t.stroke_ops(stroke("SPW"));
    assert_eq!(ops, vec![Op::Combo("BackSpace".to_string())]);
}

#[test]
fn redo_puts_back_what_undo_took_back() {
    let mut t = translator(HISTORY_DICT);
    for s in ["KAT", "TKOG", "*", "*"] {
        t.stroke(stroke(s));
    }
    assert_eq!(t.text(), "");
    t.stroke(stroke("R*"));
    assert_eq!(t.text(), "cat");
    t.stroke(stroke("R*"));
    assert_eq!(t.text(), "cat dog");
    // Nothing more to redo
    t.stroke(stroke("R*"));
    assert_eq!(t.text(), "cat dog");
}

#[test]
fn new_input_empties_the_redo_history() {
    let mut t = translator(HISTORY_DICT);
    for s in ["KAT", "TKOG", "*", "PWEUPBG", "R*"] {
        t.stroke(stroke(s));
    }
    assert_eq!(t.text(), "cat big");
}

#[test]
#[allow(clippy::literal_string_with_formatting_args)] // a translation marker, not a format
fn redo_restores_a_longer_outline_that_replaced_earlier_strokes() {
    let mut t = translator(r#"{"KAT": "cat", "KAT/TKOG": "catalog", "R*": "{:redo}"}"#);
    for s in ["KAT", "TKOG", "*"] {
        t.stroke(stroke(s));
    }
    assert_eq!(t.text(), "cat");
    t.stroke(stroke("R*"));
    assert_eq!(t.text(), "catalog");
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "cat");
}

#[test]
fn undo_with_a_count_takes_back_that_many() {
    let mut t = translator(HISTORY_DICT);
    for s in ["KAT", "TKOG", "PWEUPBG", "A*"] {
        t.stroke(stroke(s));
    }
    assert_eq!(t.text(), "cat");
    t.stroke(stroke("R*"));
    assert_eq!(t.text(), "cat dog big");
}

#[test]
fn undo_word_takes_a_stem_and_its_suffix_together() {
    let mut t = translator(HISTORY_DICT);
    for s in ["KAT", "TKOG", "-G", "*U"] {
        t.stroke(stroke(s));
    }
    assert_eq!(t.text(), "cat");
}

#[test]
fn again_says_the_last_translation_once_more() {
    let mut t = translator(HISTORY_DICT);
    for s in ["KAT", "KWR*"] {
        t.stroke(stroke(s));
    }
    assert_eq!(t.text(), "cat cat");
}

#[test]
fn swap_exchanges_the_last_two_words() {
    let mut t = translator(HISTORY_DICT);
    for s in ["KAT", "TKOG", "S*"] {
        t.stroke(stroke(s));
    }
    assert_eq!(t.text(), "dog cat");
    // Undoing the swap's last word leaves the first
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "dog");
}

#[test]
fn a_fence_makes_the_next_word_start_fresh_and_nothing_undoable() {
    let mut t = translator(HISTORY_DICT);
    t.stroke(stroke("KAT"));
    t.start_fresh();
    let ops = t.stroke_ops(stroke("TKOG"));
    assert_eq!(ops, vec![Op::Text("dog".to_string())]);
}

#[test]
fn retro_insert_space_does_nothing_right_after_a_retro_delete_space_and_undo_is_the_way_back() {
    let mut t = translator(SPACE_DICT);
    for s in ["H*EU", "H*EU", "SP*"] {
        t.stroke(stroke(s));
    }
    assert_eq!(t.text(), "hihi");
    // As in Plover: insert space only splits a longer outline, it doesn't undo a join
    t.stroke(stroke("S-PD"));
    assert_eq!(t.text(), "hihi");
    // `*` puts the space back, and redo joins them again
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "hi hi");
    t.stroke(stroke("R*E"));
    assert_eq!(t.text(), "hihi");
}

#[test]
fn retro_insert_space_splits_a_longer_outline_into_its_words() {
    let mut t = translator(SPACE_DICT);
    for s in ["KAT", "TKOG"] {
        t.stroke(stroke(s));
    }
    assert_eq!(t.text(), "catdog");
    t.stroke(stroke("S-PD"));
    assert_eq!(t.text(), "cat dog");
}

#[test]
fn retro_delete_space_removes_only_the_space_before_the_last_word() {
    let mut t = translator(SPACE_DICT);
    for s in ["H*EU", "H*EU", "H*EU", "H*EU"] {
        t.stroke(stroke(s));
    }
    let ops = t.stroke_ops(stroke("SP*"));
    assert_eq!(ops, vec![Op::Backspaces(3), Op::Text("hi".to_string())]);
    assert_eq!(t.text(), "hi hi hihi");
}

#[test]
fn retro_delete_space_after_undo_joins_the_words_left() {
    // Type three words, undo the last one back, and retro-delete-space should join
    // whatever two words are now actually last, not get confused by the one taken back.
    let mut t = translator(SPACE_DICT);
    for s in ["H*EU", "H*EU", "H*EU"] {
        t.stroke(stroke(s));
    }
    assert_eq!(t.text(), "hi hi hi");
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "hi hi");
    t.stroke(stroke("SP*"));
    assert_eq!(t.text(), "hihi");
}

#[test]
fn retro_delete_space_can_be_redone_and_then_undone_and_redone_again() {
    // Join, undo the join back into two words, redo the join, undo it again: the join
    // and its two words round-trip cleanly however many times undo/redo alternate.
    let mut t = translator(SPACE_DICT);
    for s in ["H*EU", "H*EU"] {
        t.stroke(stroke(s));
    }
    t.stroke(stroke("SP*"));
    assert_eq!(t.text(), "hihi");
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "hi hi");
    t.stroke(stroke("SP*"));
    assert_eq!(t.text(), "hihi");
}

#[test]
fn a_retro_delete_space_that_does_nothing_does_not_clear_what_redo_would_restore() {
    // Undo leaves one word. Retro-delete-space then has nothing to join (fewer than two
    // words) and silently does nothing, as it should; that no-op must not also throw away
    // the redo history undo left behind, or the next undo becomes unrecoverable.
    let mut t = translator(SPACE_DICT);
    for s in ["H*EU", "H*EU"] {
        t.stroke(stroke(s));
    }
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "hi");
    t.stroke(stroke("SP*"));
    assert_eq!(
        t.text(),
        "hi",
        "a no-op retro must not type or delete anything"
    );
    t.stroke(stroke("R*E"));
    assert_eq!(
        t.text(),
        "hi hi",
        "redo must still restore the word undo took back, even after a no-op retro attempt"
    );
}

#[test]
fn a_retro_delete_space_blocked_by_chaining_does_not_clear_the_redo_history_either() {
    // Four words; retro-join the last two (3rd+4th), then type a 5th word, then undo just
    // that 5th word back. The last two translations are now [word2, the join], and the
    // join is itself a retrospective command, so retro-delete-space refuses to chain
    // another join onto it (as Plover does too) and silently does nothing. That refusal
    // must not clear the redo entry undoing word 5 left behind.
    let mut t = translator(SPACE_DICT);
    for s in ["H*EU", "H*EU", "H*EU"] {
        t.stroke(stroke(s));
    }
    t.stroke(stroke("SP*")); // joins word2+word3
    assert_eq!(t.text(), "hi hihi");
    t.stroke(stroke("H*EU")); // a 4th word
    assert_eq!(t.text(), "hi hihi hi");
    t.stroke(stroke("*")); // undo just the 4th word
    assert_eq!(t.text(), "hi hihi");
    // Blocked: chaining a join onto the existing join is refused, so this is a no-op.
    t.stroke(stroke("SP*"));
    assert_eq!(
        t.text(),
        "hi hihi",
        "chaining a retro join onto a join must stay blocked"
    );
    // Redo must still restore the 4th word that undo took back, since the blocked retro
    // attempt just above did nothing and so must not have cleared the redo history.
    t.stroke(stroke("R*E"));
    assert_eq!(
        t.text(),
        "hi hihi hi",
        "redo must still restore the undone word after a chaining-blocked retro attempt"
    );
}

#[test]
fn a_stroke_types_its_translation() {
    assert_eq!(type_strokes(r#"{"KAT": "cat"}"#, &["KAT"]), "cat");
}

#[test]
fn words_are_spaced_and_suffixes_attach() {
    let json = r#"{"KAT": "cat", "-S": "{^s}", "TKOG": "dog"}"#;
    assert_eq!(type_strokes(json, &["KAT", "TKOG"]), "cat dog");
    assert_eq!(type_strokes(json, &["KAT", "-S"]), "cats");
}

#[test]
fn a_longer_entry_replaces_what_it_covers_and_undo_restores_it() {
    let json = r#"{"PER": "per", "TPEBGT": "effect", "PER/TPEBGT": "perfect"}"#;
    assert_eq!(type_strokes(json, &["PER", "TPEBGT"]), "perfect");
    assert_eq!(type_strokes(json, &["PER", "TPEBGT", "*"]), "per");
    assert_eq!(type_strokes(json, &["PER", "TPEBGT", "*", "*"]), "");
}

#[test]
fn a_stroke_with_no_entry_types_its_keys_and_can_be_undone() {
    let json = r#"{"KAT": "cat"}"#;
    assert_eq!(type_strokes(json, &["TPHEUFR"]), "TPH-EUFR");
    assert_eq!(type_strokes(json, &["TPHEUFR", "*"]), "");
    let mut t = translator(json);
    t.stroke(stroke("TPHEUFR"));
    assert!(t.was_unmatched());
}

#[test]
fn a_stroke_that_starts_a_longer_entry_is_typed_as_its_keys_until_it_is_completed() {
    let json = r#"{"KPA/TKAOEU": "example"}"#;
    assert_eq!(type_strokes(json, &["KPA"]), "KPA-");
    assert_eq!(type_strokes(json, &["KPA", "TKAOEU"]), "example");
    assert_eq!(type_strokes(json, &["KPA", "TKAOEU", "*"]), "KPA-");
}

#[test]
fn a_suffix_key_is_folded_into_a_stroke_with_no_entry() {
    let json = r#"{"KAT": "cat", "-S": "{^s}"}"#;
    assert_eq!(type_strokes(json, &["KATS"]), "cats");
}

#[test]
fn a_word_boundary_entry_is_used_when_the_word_before_is_finished() {
    let json = r#"{"S": "word", "/S": "{prefix^}", "KOPB": "{con^}"}"#;
    assert_eq!(type_strokes(json, &["S"]), "prefix");
    // After an unfinished word, the plain entry is used, and it attaches
    assert_eq!(type_strokes(json, &["KOPB", "S"]), "conword");
}

#[test]
fn a_command_stroke_runs_when_struck() {
    let mut t = translator(COMMAND_JSON);
    assert_eq!(commands_of(&mut t, "PHR*UP"), ["lookup"]);
}

#[test]
fn striking_a_command_stroke_again_runs_it_again() {
    let mut t = translator(COMMAND_JSON);
    assert_eq!(commands_of(&mut t, "PHR*UP"), ["lookup"]);
    assert_eq!(commands_of(&mut t, "PHR*UP"), ["lookup"]);
}

#[test]
fn undoing_a_longer_entry_never_puts_back_the_commands_it_replaced() {
    // PHR*UP then TKOG becomes the one entry "lookdog", replacing the command's translation;
    // undoing "lookdog" puts that translation back, which must not run the command again
    for strokes in [
        vec!["PHR*UP", "TKOG", "*"],
        vec!["KAT", "PHR*UP", "TKOG", "*"],
    ] {
        let mut t = translator(COMMAND_JSON);
        let mut last = Vec::new();
        for s in &strokes {
            last = commands_of(&mut t, s);
        }
        assert!(last.is_empty(), "{strokes:?}: undo ran {last:?}");
    }
}

#[test]
fn undo_after_a_command_takes_back_the_word_before_it_and_runs_nothing() {
    let mut t = translator(COMMAND_JSON);
    commands_of(&mut t, "KAT");
    commands_of(&mut t, "PHR*UP");
    assert!(commands_of(&mut t, "*").is_empty(), "expected none");
    assert_eq!(t.text(), "");
}

#[test]
fn a_lookup_in_the_middle_of_a_join_changes_nothing() {
    // The reported bug: THAS / lookup / +EUFG must be THAS / +EUFG
    let mut plain = class_translator(CLASS_JSON, "lookup-plain");
    assert_eq!(run(&mut plain, &["THAS", "+EUFG"]), "thanksgiving");
    let mut t = class_translator(CLASS_JSON, "lookup-mid");
    assert_eq!(run(&mut t, &["THAS", "PHRUP", "+EUFG"]), "thanksgiving");
}

#[test]
fn a_lookup_in_the_middle_breaks_the_join_when_the_classes_are_off() {
    let mut t = class_translator(CLASS_JSON, "lookup-off");
    t.set_stroke_classes(false);
    assert_ne!(run(&mut t, &["THAS", "PHRUP", "+EUFG"]), "thanksgiving");
}

#[test]
fn transparent_strokes_at_the_start_the_end_and_in_a_row_leave_no_trace() {
    let mut t = class_translator(CLASS_JSON, "transparent-row");
    let text = run(
        &mut t,
        &[
            "PHRUP", "STKPW", "THAS", "PHRUP", "PHRUP", "STKPW", "+EUFG", "PHRUP",
        ],
    );
    assert_eq!(text, "thanksgiving");
    assert_eq!(history_len(&t), 1);
}

#[test]
fn a_transparent_stroke_does_not_disturb_capitals_or_attachment() {
    let json =
        r#"{"KAT": "cat", "TKOG": "dog", "KP*": "{-|}", "STKPW": "{:transparent}{plover:focus}"}"#;
    let mut t = class_translator(json, "transparent-caps");
    assert_eq!(run(&mut t, &["KAT", "KP*", "STKPW", "TKOG"]), "cat Dog");
}

#[test]
fn a_space_between_separates_a_continuation() {
    let mut t = class_translator(CLASS_JSON, "space");
    let text = run(&mut t, &["THAS", "SP", "+EUFG"]);
    assert!(!text.contains("thanksgiving"), "{text:?}");
    assert!(text.starts_with("thanks "), "{text:?}");
}

#[test]
fn a_cursor_key_is_a_barrier_a_continuation_does_not_cross() {
    for key in ["HR-L", "PWA*RG", "RA*P"] {
        let mut t = class_translator(
            CLASS_JSON,
            &format!("barrier-{}", key.len() + key.as_bytes()[0] as usize),
        );
        run(&mut t, &["THAS", key, "+EUFG"]);
        let text = t.text();
        assert!(!text.contains("thanksgiving"), "{key}: {text:?}");
    }
}

#[test]
fn barriers_do_nothing_when_the_classes_are_off() {
    let mut t = class_translator(CLASS_JSON, "barrier-off");
    t.set_stroke_classes(false);
    run(&mut t, &["KAT", "HR-L", "TKOG"]);
    assert_eq!(run(&mut t, &["*"]).trim(), "cat");
}

#[test]
fn undo_stops_at_a_barrier_by_default() {
    for (name, barrier) in [("arrow", "HR-L"), ("word", "TKEL"), ("marked", "PWA*RG")] {
        let mut t = class_translator(UNDO_OR_JSON, &format!("undo-barrier-{name}"));
        run(&mut t, &["KAT", barrier, "TKOG"]);
        // The word after the barrier goes
        run(&mut t, &["*"]);
        assert_eq!(t.text(), "cat", "{name}");
        // The next undo meets the barrier and goes no further: it does what undo does with
        // nothing to take back (deletes a word with the keys that do it), the barrier is
        // used up and what was before it is forgotten, so "cat" is never taken back
        let keys = keys_of(&mut t, "*");
        assert_eq!(keys, word_delete_keys(), "{name}");
        assert_eq!(history_len(&t), 0, "{name}");
    }
}

#[test]
fn undo_right_after_a_barrier_is_blocked_too() {
    let mut t = class_translator(UNDO_OR_JSON, "undo-barrier-direct");
    run(&mut t, &["KAT", "HR-L"]);
    assert_eq!(keys_of(&mut t, "*"), word_delete_keys());
    assert_eq!(history_len(&t), 0);
}

#[test]
fn undo_reaches_back_past_a_barrier_when_the_setting_is_off_as_plover_does() {
    for barrier in ["HR-L", "TKEL", "PWA*RG"] {
        let mut t = class_translator(UNDO_OR_JSON, "undo-barrier-off");
        t.set_undo_stops_at_barrier(false);
        run(&mut t, &["KAT", barrier, "TKOG"]);
        run(&mut t, &["*"]);
        assert_eq!(run(&mut t, &["*"]), "", "{barrier}");
    }
}

#[test]
fn undo_or_undoes_when_it_can() {
    for key in ["*U", "*E", "*EU", "*P"] {
        let mut t = class_translator(UNDO_OR_JSON, "undo-or-can");
        run(&mut t, &["KAT", "TKOG"]);
        assert_eq!(run(&mut t, &[key]), "cat", "{key}");
        assert_eq!(history_len(&t), 1, "{key}");
        // Taking back keeps what redo can put back
        assert_eq!(run(&mut t, &["R-R"]), "cat dog", "{key}");
    }
}

#[test]
fn undo_or_blocked_empties_redo_but_undoing_keeps_it() {
    let mut t = class_translator(UNDO_OR_JSON, "undo-or-redo");
    run(&mut t, &["KAT", "HR-L", "TKOG", "*U"]);
    // Blocked: the combination is new input, so what was undone cannot come back
    keys_of(&mut t, "*U");
    assert_eq!(run(&mut t, &["R-R"]), "cat");
}

#[test]
fn undo_or_with_nothing_to_undo_sends_its_combination() {
    let mut t = class_translator(UNDO_OR_JSON, "undo-or-empty");
    assert_eq!(keys_of(&mut t, "*E"), word_delete_keys());
    // Again and again: it stays a key press each time
    assert_eq!(keys_of(&mut t, "*E"), word_delete_keys());
    assert_eq!(history_len(&t), 0);
}

#[test]
fn undo_or_repeated_undoes_each_word_then_sends_the_combination() {
    let mut t = class_translator(UNDO_OR_JSON, "undo-or-repeat");
    run(&mut t, &["KAT", "TKOG"]);
    assert_eq!(run(&mut t, &["*E"]), "cat");
    assert_eq!(run(&mut t, &["*E"]), "");
    assert_eq!(keys_of(&mut t, "*E"), word_delete_keys());
}

#[test]
fn undo_or_skips_transparent_strokes_like_undo() {
    let mut t = class_translator(UNDO_OR_JSON, "undo-or-transparent");
    run(&mut t, &["KAT", "TKOG", "PHRUP", "STKPW"]);
    assert_eq!(
        run(&mut t, &["*E"]),
        "cat",
        "the transparent strokes are not in the way"
    );
    let mut t = class_translator(UNDO_OR_JSON, "undo-or-transparent-blocked");
    run(&mut t, &["KAT", "HR-L", "PHRUP", "STKPW"]);
    assert_eq!(
        keys_of(&mut t, "*E"),
        word_delete_keys(),
        "and do not hide a barrier"
    );
}

#[test]
fn undo_or_off_reaches_past_a_barrier_before_falling_back() {
    let mut t = class_translator(UNDO_OR_JSON, "undo-or-off");
    t.set_undo_stops_at_barrier(false);
    run(&mut t, &["KAT", "HR-L"]);
    assert_eq!(run(&mut t, &["*E"]), "");
    assert_eq!(keys_of(&mut t, "*E"), word_delete_keys());
}

#[test]
fn undo_or_combination_shorthand() {
    assert_eq!(undo_or_combo("ctrl+backspace"), "Control_L(backspace)");
    assert_eq!(undo_or_combo("Ctrl+Shift+z"), "Control_L(Shift_L(z))");
    assert_eq!(
        undo_or_combo("Control_L(BackSpace)"),
        "Control_L(BackSpace)"
    );
    assert_eq!(undo_or_combo("Left"), "Left");
    assert_eq!(undo_or_combo(""), "");
}

#[test]
fn mixed_classes_in_a_row_keep_each_rule() {
    let mut t = class_translator(CLASS_JSON, "mixed");
    let text = run(&mut t, &["THAS", "PHRUP", "SP", "PHRUP", "+EUFG"]);
    assert!(!text.contains("thanksgiving"), "{text:?}");
    let text = run(&mut t, &["SP", "THAS", "STKPW", "PHRUP", "+EUFG"]);
    assert!(text.ends_with("thanksgiving"), "{text:?}");
}

#[test]
fn a_control_in_the_middle_of_a_join_changes_nothing() {
    for (name, control) in [("toggle", "SKWR"), ("clear", "SKWR*"), ("lookup", "-FP")] {
        let mut t = class_translator(CONTROL_CLASS_JSON, &format!("control-mid-{name}"));
        assert_eq!(
            run(&mut t, &["THAS", control, "+EUFG"]),
            "thanksgiving",
            "{control}"
        );
        assert_eq!(history_len(&t), 1);
    }
}

#[test]
fn a_join_carries_across_several_controls() {
    let mut t = class_translator(CONTROL_CLASS_JSON, "control-several");
    let text = run(&mut t, &["THAS", "SKWR", "SKWR*", "-FP", "+EUFG"]);
    assert_eq!(text, "thanksgiving");
}

#[test]
fn a_control_breaks_the_join_only_when_the_classes_are_off() {
    let mut t = class_translator(CONTROL_CLASS_JSON, "control-off");
    t.set_stroke_classes(false);
    assert_ne!(run(&mut t, &["THAS", "SKWR", "+EUFG"]), "thanksgiving");
    assert!(!t.was_transparent());
}

// --- Held runs, text typed by hand, first-up markers, {:retro_join} ---

const RETRO_JOIN_CHARS: usize = 100;

/// Type text on a plain layer: the translator is told afterwards, as the keyboard does.
fn type_by_hand(t: &mut T, text: &str) {
    for ch in text.chars() {
        t.history_mut().typed(ch);
    }
}

/// Tap `outline`, then hold it for `repeats` repeats, as the engine strikes them.
fn hold(t: &mut T, outline: &str, repeats: usize) {
    t.stroke(stroke(outline));
    for _ in 0..repeats {
        t.repeat_stroke(stroke(outline));
    }
}

const JOIN_JSON: &str = r#"{"KAT": "cat", "TKOG": "dog", "-G": "{^ing}", "TK*": "{&d}",
    "PW*": "{&b}", "SP-LS": "{:retro_join}", "R-R": "{^\n^}", "HR-L": "{#Left}", "*": "=undo"}"#;

#[test]
fn one_undo_takes_back_a_held_run_and_the_tap_before_it() {
    let mut t = translator(HISTORY_DICT);
    t.stroke(stroke("TKOG"));
    hold(&mut t, "KAT", 4);
    assert_eq!(t.text(), "dog cat cat cat cat cat");
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "dog");
    // The next undo goes on to the stroke before the run
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "");
}

#[test]
fn an_untranslated_stroke_types_its_keys_and_repeats_and_undoes_whole() {
    // keymux's `raw_to_actions`: the keys as typed (`render_raw_stroke`: left hand, `-`, star, right hand), spaced
    // like a word, never capitalised or attached by the rules
    let mut t = translator(HISTORY_DICT);
    for (outline, text) in [
        ("A", "A-"),
        ("O", "O-"),
        ("AO", "AO-"),
        ("E", "-E"),
        ("U", "-U"),
        ("AOEU", "AO-EU"),
        ("A*", "A-*"),
    ] {
        let mut fresh = translator(r#"{"*": "=undo"}"#);
        fresh.stroke(stroke(outline));
        assert_eq!(fresh.text(), text, "{outline}");
    }
    t.stroke(stroke("TKOG"));
    hold(&mut t, "A", 4);
    assert_eq!(
        t.text(),
        "dog A- A- A- A- A-",
        "each repeat is the whole stroke"
    );
    // One undo takes back the tap and its repeats, character for character
    let ops = t.stroke(stroke("*"));
    assert_eq!(ops, vec![OutputOp::Backspaces(15)]);
    assert_eq!(t.text(), "dog");
}

#[test]
fn a_stroke_after_a_held_run_ends_it() {
    let mut t = translator(HISTORY_DICT);
    hold(&mut t, "KAT", 3);
    t.stroke(stroke("TKOG"));
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "cat cat cat cat");
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "");
    // Tapping the stroke again after a run is a stroke of its own, and holding it again
    // makes a new run
    hold(&mut t, "KAT", 2);
    t.stroke(stroke("KAT"));
    hold(&mut t, "KAT", 1);
    assert_eq!(t.text(), "cat cat cat cat cat cat");
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "cat cat cat cat");
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "cat cat cat");
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "");
}

#[test]
fn redo_puts_a_held_run_back_whole() {
    let mut t = translator(HISTORY_DICT);
    t.stroke(stroke("TKOG"));
    hold(&mut t, "KAT", 2);
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "dog");
    t.stroke(stroke("R*"));
    assert_eq!(t.text(), "dog cat cat cat");
    // Still one run: undo takes it back as one again
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "dog");
}

#[test]
fn a_counted_undo_counts_a_held_run_once() {
    let mut t = translator(HISTORY_DICT);
    t.stroke(stroke("TKOG"));
    t.stroke(stroke("PWEUPBG"));
    hold(&mut t, "KAT", 3);
    // `A*` is `=undo:2`: the run, then "big"
    t.stroke(stroke("A*"));
    assert_eq!(t.text(), "dog");
}

#[test]
fn a_held_suffix_run_is_undone_as_one_and_undo_word_takes_the_word_with_it() {
    let mut t = translator(HISTORY_DICT);
    t.stroke(stroke("TKOG"));
    hold(&mut t, "-G", 2);
    assert_eq!(t.text(), "dogginginging");
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "dog");
    t.stroke(stroke("R*"));
    t.stroke(stroke("*U"));
    assert_eq!(t.text(), "");
}

#[test]
fn a_run_that_makes_a_longer_outline_is_undone_whole() {
    // KAT/KAT is an entry: the first repeat replaces the tap's "cat", the second starts
    // over; undoing puts the tap back and takes it too
    let mut t = translator(r#"{"KAT": "cat", "KAT/KAT": "kitty", "TKOG": "dog"}"#);
    t.stroke(stroke("TKOG"));
    hold(&mut t, "KAT", 3);
    let held = t.text().to_string();
    assert_ne!(held, "dog");
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "dog", "after {held:?}");
}

#[test]
fn holding_undo_takes_back_one_run_or_translation_per_repeat() {
    let mut t = translator(HISTORY_DICT);
    t.stroke(stroke("TKOG"));
    t.stroke(stroke("PWEUPBG"));
    hold(&mut t, "KAT", 3);
    t.stroke(stroke("TKOG"));
    // Holding `*`: the tap takes back "dog", each repeat one thing more
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "dog big cat cat cat cat");
    t.repeat_stroke(stroke("*"));
    assert_eq!(t.text(), "dog big");
    t.repeat_stroke(stroke("*"));
    assert_eq!(t.text(), "dog");
    t.repeat_stroke(stroke("*"));
    assert_eq!(t.text(), "");
}

#[test]
fn text_typed_by_hand_is_known_and_told() {
    let mut t = with_context_plugin(r#"{"TKOG": "dog"}"#, "by-hand");
    type_by_hand(&mut t, "hi ");
    t.stroke(stroke("KAT"));
    assert_eq!(t.text(), "hi (hi |KAT)");
}

#[test]
fn steno_carries_on_from_text_typed_by_hand_and_undo_walks_back_through_it() {
    let mut t = translator(HISTORY_DICT);
    type_by_hand(&mut t, "hello world");
    t.stroke(stroke("KAT"));
    assert_eq!(t.text(), "hello world cat");
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "hello world");
    // The word typed by hand goes as one piece
    let ops = t.stroke_ops(stroke("*"));
    assert_eq!(ops, vec![Op::Backspaces(5)]);
    assert_eq!(t.text(), "hello ");
}

#[test]
fn a_space_typed_by_hand_attaches_the_next_word_and_a_full_stop_capitalises_it() {
    let mut t = translator(HISTORY_DICT);
    type_by_hand(&mut t, "Hi. ");
    t.stroke(stroke("KAT"));
    assert_eq!(t.text(), "Hi. Cat");
}

#[test]
fn redo_works_for_text_typed_by_hand() {
    let mut t = translator(HISTORY_DICT);
    type_by_hand(&mut t, "hello world");
    t.stroke(stroke("*"));
    assert_eq!(t.text(), "hello ");
    t.stroke(stroke("R*"));
    assert_eq!(t.text(), "hello world");
}

#[test]
fn swap_exchanges_words_typed_by_hand() {
    let mut t = translator(HISTORY_DICT);
    type_by_hand(&mut t, "hello world");
    t.stroke(stroke("S*"));
    assert_eq!(t.text(), "world hello");
}

#[test]
fn a_backspace_by_hand_over_a_stroke_is_put_back_by_undo() {
    let mut t = translator(HISTORY_DICT);
    t.stroke(stroke("KAT"));
    t.stroke(stroke("TKOG"));
    assert!(t.history_mut().backspace());
    assert_eq!(t.text(), "cat do");
    let ops = t.stroke_ops(stroke("*"));
    assert_eq!(ops, vec![Op::Text("g".to_string())]);
    assert_eq!(t.text(), "cat dog");
}

#[test]
#[allow(clippy::literal_string_with_formatting_args)] // translation markers, not formats
fn the_first_up_marker_types_nothing_and_changes_nothing_around_it() {
    let json = r#"{"KAT": "cat{:firstup}", "TKOG": "{:firstup}dog", "-S": "{^s}{:firstup}", "H-L": "{:firstup}{^}"}"#;
    assert_eq!(type_strokes(json, &["KAT", "TKOG"]), "cat dog");
    assert_eq!(type_strokes(json, &["KAT", "-S"]), "cats");
    assert_eq!(type_strokes(json, &["KAT", "H-L", "TKOG"]), "catdog");
    let t = translator(json);
    assert_eq!(t.first_up_exempt(stroke("KAT")), Some(0));
    assert_eq!(t.first_up_exempt(stroke("TKOG")), Some(0));
    assert_eq!(
        translator(r#"{"KAT": "cat"}"#).first_up_exempt(stroke("KAT")),
        None
    );
}

#[test]
#[allow(clippy::literal_string_with_formatting_args)] // translation markers, not formats
fn the_first_up_exception_list_parses_with_or_without_a_hyphen_and_types_nothing() {
    let json = r#"{"KAT": "{:firstup:except=T}cat{^}", "TKOG": "{:firstup:except=-FRPBLGTS}{^}dog", "-S": "{:firstup:except=}s", "H-L": "{:firstup:except=QQ}hl", "A": "{:firstupx}a"}"#;
    let t = translator(json);
    assert_eq!(t.first_up_exempt(stroke("KAT")), Some(stroke("T")));
    assert_eq!(t.first_up_exempt(stroke("TKOG")), Some(stroke("-FRPBLGTS")));
    assert_eq!(stroke("-FRPBLGTS"), stroke("FRPBLGTS"));
    // Malformed lists are plain `{:firstup}`; a near-miss name is no marker
    assert_eq!(t.first_up_exempt(stroke("-S")), Some(0));
    assert_eq!(t.first_up_exempt(stroke("H-L")), Some(0));
    assert_eq!(t.first_up_exempt(stroke("A")), None);
    assert_eq!(type_strokes(json, &["KAT", "TKOG"]), "catdog");
}

#[test]
#[allow(clippy::literal_string_with_formatting_args)] // a command, not a format
fn engine_commands_are_told_from_other_entries() {
    // `{PLOVER:lookup}` is the legacy alias of `{:lookup}`, kept for other people's dictionaries
    let t = translator(r#"{"KAT": "cat", "TKOG": "{plover:toggle}", "H-L": "{PLOVER:lookup}"}"#);
    assert!(!t.is_command(stroke("KAT")));
    assert!(t.is_command(stroke("TKOG")));
    assert!(t.is_command(stroke("H-L")));
}

#[test]
fn retro_join_takes_the_nearest_space_each_time_and_undo_puts_it_back() {
    let mut t = class_translator(JOIN_JSON, "retro-join");
    run(&mut t, &["KAT", "TK*", "PW*"]);
    assert_eq!(t.text(), "cat db");
    run(&mut t, &["SP-LS"]);
    assert_eq!(
        t.text(),
        "catdb",
        "fingerspelled letters were glued already"
    );
    run(&mut t, &["SP-LS"]);
    assert_eq!(t.text(), "catdb", "no space left");
    run(&mut t, &["TKOG", "KAT", "SP-LS", "SP-LS"]);
    assert_eq!(t.text(), "catdbdogcat");
    run(&mut t, &["*"]);
    assert_eq!(t.text(), "catdb dogcat");
    run(&mut t, &["*", "*"]);
    assert_eq!(t.text(), "catdb dog");
    run(&mut t, &["SP-LS", "-G"]);
    assert_eq!(t.text(), "catdbdogging");
}

const SPACE_JSON: &str = r#"{"KAT": "cat", "TKOG": "dog", "SP-S": "{^^}", "SP-LS": "{:retro_space}",
    "R-R": "{^\n^}", "*": "=undo"}"#;

/// keymux d04a0d9 (`{:retro_space}`), its test unchanged.
#[test]
fn retro_space_puts_a_space_before_the_last_word_each_time_and_undo_takes_it_back() {
    let mut t = class_translator(SPACE_JSON, "retro-space");
    run(&mut t, &["KAT", "SP-S", "TKOG"]);
    assert_eq!(t.text(), "catdog");
    run(&mut t, &["SP-LS"]);
    assert_eq!(t.text(), "cat dog");
    run(&mut t, &["SP-LS", "SP-LS", "SP-LS", "SP-LS"]);
    assert_eq!(t.text(), "cat     dog", "five spaces in all");
    run(&mut t, &["*"]);
    assert_eq!(t.text(), "cat    dog");
    run(&mut t, &["TKOG"]);
    assert_eq!(t.text(), "cat    dog dog");
}

/// keymux d04a0d9, its test unchanged.
#[test]
fn retro_space_stays_on_its_line() {
    let mut t = class_translator(SPACE_JSON, "retro-space-line");
    run(&mut t, &["KAT", "R-R", "SP-S", "TKOG", "SP-LS"]);
    assert_eq!(t.text(), "cat\n dog");
    let mut t = class_translator(SPACE_JSON, "retro-space-none");
    run(&mut t, &["SP-LS"]);
    assert_eq!(t.text(), "");
}

/// keymux's `history_window`: text a `{:retro_join}` or `{:retro_space}` typed again ends the outline a later stroke may
/// grow, so `SP-LS/TKOG` is not looked up across it.
#[test]
fn an_outline_does_not_grow_across_a_retro_join_or_retro_space() {
    for meta in ["{:retro_join}", "{:retro_space}"] {
        let json = format!(
            r#"{{"KAT": "cat", "TKOG": "dog", "SP-S": "{{^^}}", "SP-LS": "{meta}", "SP-LS/TKOG": "never",
                "KAT/SP-LS/TKOG": "never"}}"#
        );
        let mut t = class_translator(&json, "retro-window");
        run(&mut t, &["TKOG", "KAT", "SP-LS", "TKOG"]);
        assert!(!t.text().contains("never"), "{meta}: {:?}", t.text());
        assert!(t.text().ends_with(" dog"), "{meta}: {:?}", t.text());
    }
}

/// `{:add_translation}` (keymux 4947f54): an engine command for keymux's add window, and a transparent stroke.
#[test]
fn add_translation_is_a_command_for_keymux_and_types_nothing() {
    let mut t = class_translator(
        r#"{"KAT": "cat", "PHRO*D": "{:add_translation}", "TPHRO*D": "{PLOVER:ADD_TRANSLATION}",
            "PHRO*LT": "{:tape:peek}"}"#,
        "add-translation",
    );
    run(&mut t, &["KAT"]);
    let before = history_len(&t);
    assert_eq!(commands_of(&mut t, "PHRO*D"), ["add_translation"]);
    assert_eq!(history_len(&t), before, "transparent: not in the history");
    // the legacy spelling keeps its case; keymux's engine reads commands in any case
    assert_eq!(commands_of(&mut t, "TPHRO*D"), ["ADD_TRANSLATION"]);
    assert_eq!(
        commands_of(&mut t, "PHRO*LT"),
        ["overlay_control:tape:peek"]
    );
    assert_eq!(t.text(), "cat");
}

#[test]
fn retro_join_reaches_hand_typed_text_but_nothing_it_cannot_rely_on() {
    let typed = type_by_hand;
    let mut t = class_translator(JOIN_JSON, "retro-join-typed");
    typed(&mut t, "proton ");
    run(&mut t, &["SP-LS", "TKOG"]);
    assert_eq!(t.text(), "protondog");
    typed(&mut t, " db");
    run(&mut t, &["SP-LS"]);
    assert_eq!(t.text(), "protondogdb");

    // A new line is not crossed
    let mut t = class_translator(JOIN_JSON, "retro-join-line");
    run(&mut t, &["KAT", "TKOG", "R-R", "KAT", "SP-LS"]);
    assert_eq!(t.text(), "cat dog\ncat");

    // A cursor key, a click or a held key: only what came after
    let mut t = class_translator(JOIN_JSON, "retro-join-left");
    run(&mut t, &["KAT", "TKOG", "HR-L", "SP-LS"]);
    assert_eq!(t.text(), "cat dog");
    let mut t = class_translator(JOIN_JSON, "retro-join-click");
    run(&mut t, &["KAT", "TKOG"]);
    t.history_mut().distrust();
    run(&mut t, &["SP-LS"]);
    assert_eq!(t.text(), "cat dog");
    run(&mut t, &["KAT", "TKOG", "SP-LS", "SP-LS", "SP-LS"]);
    assert_eq!(
        t.text(),
        "cat dogcatdog",
        "what was typed after the click can be joined, its leading space too"
    );

    // Nor a whole paragraph
    let mut t = class_translator(JOIN_JSON, "retro-join-far");
    typed(&mut t, &format!("a {}", "b".repeat(RETRO_JOIN_CHARS)));
    run(&mut t, &["SP-LS"]);
    assert!(t.text().starts_with("a b"));
}
