//! The port against Plover, with keymux's own reference data (`keymux/src/steno/testdata`, made by running Plover's
//! translator and formatter, `keymux/tools/plover-golden`): the same dictionaries and strokes, and the text on
//! screen after every stroke and the key combinations and commands sent must be the same. keymux's
//! `plover_tests.rs` runs the same cases against keymux, so passing here is behaving as keymux does.
//!
//! The dictionaries go through the packed image (`dict::Builder` then `PackedDict::open`), so the packer and the
//! zero-copy reader are checked by every case too.

use serde_json::Value;
use steno_engine::dict::{Builder, PackedDict};
use steno_engine::formatter::{Op, Options};
use steno_engine::layout::{Layout, UNDO_STROKE};
use steno_engine::orthography::{self, Orthography, WordRank};
use steno_engine::translate::Translator;
use steno_pages::{MemMapper, Window};

fn stroke(text: &str) -> u32 {
    if text == "*" {
        return UNDO_STROKE;
    }
    Layout::plover()
        .parse_stroke(text)
        .unwrap_or_else(|| panic!("{text} is not a stroke"))
}

/// The dictionaries of a set, highest priority first, packed.
fn packed(tables: &Value) -> Vec<u8> {
    let layout = Layout::plover();
    let mut builder = Builder::new();
    for table in tables.as_array().unwrap() {
        let (entries, invalid) =
            steno_engine::dict::json::read(&table.to_string(), &layout).unwrap();
        assert_eq!(invalid, 0);
        builder.add_table(entries);
    }
    builder.set_words(orthography::parse_wordlist(include_str!(
        "data/plover_golden_words.txt"
    )));
    builder.finish(1)
}

fn options(config: &Value) -> Options {
    let flag = |name: &str| config[name].as_bool().unwrap();
    Options {
        start_attached: flag("start_attached"),
        start_capitalized: flag("start_capitalized"),
        spaces_after: flag("spaces_after"),
        ..Options::default()
    }
}

fn events(ops: &[Op]) -> Vec<Value> {
    ops.iter()
        .filter_map(|op| match op {
            Op::Combo(combo) => Some(serde_json::json!(["combo", combo])),
            Op::Command(command) => Some(serde_json::json!(["command", command])),
            _ => None,
        })
        .collect()
}

#[test]
fn every_reference_case_types_what_plover_types() {
    let data: Value = serde_json::from_str(include_str!("data/plover_golden.json")).unwrap();
    let images: std::collections::HashMap<String, Vec<u8>> = data["sets"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, tables)| (name.clone(), packed(tables)))
        .collect();
    // Every case twice: the image mapped whole, and read through a two-page window (as the brain reads a
    // dictionary bigger than it can map)
    let windows: std::collections::HashMap<&String, Window<MemMapper<'_>>> = images
        .iter()
        .map(|(name, image)| (name, Window::new(MemMapper::new(image, 2))))
        .collect();
    let mut failures = Vec::new();
    let cases = data["cases"].as_array().unwrap();
    for (case, paged) in cases.iter().flat_map(|c| [(c, false), (c, true)]) {
        let name = case["name"].as_str().unwrap();
        let set = case["set"].as_str().unwrap();
        let dict = if paged {
            PackedDict::open_pages(&windows[&set.to_string()], true).unwrap()
        } else {
            PackedDict::open(&images[set], true).unwrap()
        };
        let mut translator = Translator::with_reader(
            dict,
            steno_engine::translate::NoReader,
            options(&case["config"]),
        );
        // As keymux's test: Plover has no stroke classes, and its `*` reaches back past a cursor move
        translator.set_stroke_classes(false);
        translator.set_undo_stops_at_barrier(false);
        let strokes = case["strokes"].as_array().unwrap();
        for (step, stroke_text) in strokes.iter().enumerate() {
            let ops = translator.stroke_ops(stroke(stroke_text.as_str().unwrap()));
            let want_text = case["texts"][step].as_str().unwrap();
            let want_events = case["events"][step].as_array().unwrap();
            if translator.text() != want_text || events(&ops) != *want_events {
                let typed: Vec<&str> = strokes.iter().map(|s| s.as_str().unwrap()).collect();
                failures.push(format!(
                    "{name} (paged {paged}): after stroke {} of {}\n    plover {want_text:?} {want_events:?}\n    port   {:?} {:?}",
                    step + 1,
                    typed.join(" "),
                    translator.text(),
                    events(&ops)
                ));
                break;
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases differ from Plover. The first ones:\n{}",
        failures.len(),
        cases.len(),
        failures
            .iter()
            .take(12)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert_eq!(cases.len(), 4437);
    let steps: usize = cases
        .iter()
        .map(|c| c["strokes"].as_array().unwrap().len())
        .sum();
    assert_eq!(steps, 18_881);
}

/// keymux's `orthography::plover_tests`: Plover's own answers for 7,800 words and suffixes.
#[test]
fn suffixes_attach_exactly_as_plover_does() {
    let words = orthography::parse_wordlist(include_str!("data/orthography_words.txt"));
    assert!(words.has_words());
    let ortho = orthography::WithWords(words);
    let cases: Vec<(String, String, String)> =
        serde_json::from_str(include_str!("data/orthography_golden.json")).unwrap();
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|(word, suffix, expected)| {
            let got = ortho.add_suffix(word, suffix);
            (&got != expected)
                .then(|| format!("{word} + {suffix}: Plover {expected:?}, port {got:?}"))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "{} of {} differ from Plover:\n{}",
        wrong.len(),
        cases.len(),
        wrong[..wrong.len().min(25)].join("\n")
    );
}

/// The same with the word list read from a packed image.
#[test]
fn the_packed_word_list_spells_as_the_plain_one() {
    let words = orthography::parse_wordlist(include_str!("data/orthography_words.txt"));
    let mut builder = Builder::new();
    builder.set_words(words.clone());
    let image = builder.finish(0);
    let dict = PackedDict::open(&image, true).unwrap();
    assert_eq!(dict.word_count(), words.len());
    for (word, rank) in &words {
        assert_eq!(dict.rank(word), Some(*rank), "{word}");
    }
    assert_eq!(dict.rank("notaword-xyz"), None);
    // Through a one-page window: the same ranks (`paged_dict.rs` has images of many pages)
    let window = Window::new(MemMapper::new(&image, 1));
    let paged = PackedDict::open_pages(&window, true).unwrap();
    for (word, rank) in &words {
        assert_eq!(paged.rank(word), Some(*rank), "{word}");
    }
    assert_eq!(paged.rank("notaword-xyz"), None);
    let cases: Vec<(String, String, String)> =
        serde_json::from_str(include_str!("data/orthography_golden.json")).unwrap();
    for (word, suffix, expected) in cases.iter().step_by(7) {
        assert_eq!(&dict.add_suffix(word, suffix), expected);
    }
}

#[test]
fn without_a_word_list_the_first_matching_rule_decides() {
    let rules = orthography::Rules;
    assert_eq!(rules.add_suffix("carry", "s"), "carries");
    assert_eq!(rules.add_suffix("die", "ing"), "dying");
    assert_eq!(rules.add_suffix("cat", "s"), "cats");
    assert_eq!(rules.add_suffix("make", "ing the"), "making the");
    // The look-behind rule written out by hand: `(?<![gin]a)r` + `ch` + `s`
    assert_eq!(rules.add_suffix("search", "s"), "searches");
    assert_eq!(rules.add_suffix("church", "s"), "churches");
}
