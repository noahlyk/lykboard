//! Packing a steno folder gives what keymux would read from it.

#![allow(clippy::literal_string_with_formatting_args)] // dictionary entries

use std::path::{Path, PathBuf};
use steno_brain_tools::{Options, expand, pack};
use steno_engine::dict::PackedDict;
use steno_engine::layout::Layout;
use steno_engine::translate::Dictionary;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::var_os("CARGO_TARGET_TMPDIR")
            .map_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")), PathBuf::from)
            .join(format!("pack-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn names(dir: &Path, files: &[PathBuf]) -> Vec<String> {
    files
        .iter()
        .map(|f| f.strip_prefix(dir).unwrap().display().to_string())
        .collect()
}

#[test]
fn a_folder_is_read_in_keymuxs_priority_order() {
    let dir = Dir::new("order");
    for name in [
        "zeta.json",
        "alpha/inner.json",
        "10-later.json",
        "2-sooner.json",
        "00-user.json",
        "3dprinting.json",
        "disabled_old.json",
        ".hidden.json",
    ] {
        dir.file(name, "{}");
    }
    assert_eq!(
        names(&dir.0, &expand(std::slice::from_ref(&dir.0))),
        [
            "00-user.json",
            "2-sooner.json",
            "10-later.json",
            "3dprinting.json",
            "zeta.json",
            "alpha/inner.json"
        ]
    );
}

fn open(image: Vec<u8>) -> PackedDict<'static> {
    PackedDict::open(Box::leak(image.into_boxed_slice()), true).unwrap()
}

fn get(dict: &PackedDict<'_>, outline: &str) -> Option<String> {
    let strokes = Layout::lyk().parse_strokes(outline).unwrap();
    dict.lookup(&strokes).map(|t| t.to_string())
}

#[test]
fn your_dictionary_wins_over_the_theorys_and_deletes_from_it() {
    let dir = Dir::new("layers");
    dir.file("00-user.json", r#"{"KAT": "kitten", "TKOG": "{:deleted}"}"#);
    dir.file(
        "02-theory.json",
        r##"{"KAT": "cat", "TKOG": "dog", "-T": "the", "#STKPWHR*F": "mine"}"##,
    );
    let packed = pack(std::slice::from_ref(&dir.0), &Options::default()).unwrap();
    let dict = open(packed.image);
    assert_eq!(get(&dict, "KAT").as_deref(), Some("kitten"));
    assert_eq!(get(&dict, "TKOG"), None);
    assert_eq!(get(&dict, "-T").as_deref(), Some("the"));
    // The board's strokes are below every file
    assert_eq!(get(&dict, "#STKPWHR*F").as_deref(), Some("mine"));
    assert_eq!(
        get(&dict, "#STKPWHR*P").as_deref(),
        Some("{:board:unicode:mac}")
    );
    assert_eq!(dict.longest_key(), 1);
}

#[test]
fn keys_spelled_in_the_theorys_notation_are_read_and_written_so() {
    let dir = Dir::new("notation");
    dir.file(
        "lyk/.keymux-notation.json",
        r#"{"number": "letters", "left": {"TPH": "N"}, "right": {"RB": "Š"},
            "middle": {"AOEU": "Ī"}, "ascii": {"Š": "SH"}, "spelled": "keys"}"#,
    );
    dir.file("lyk/02-words.json", r#"{"NĪT": "night", "NO": "no"}"#);
    dir.file("00-user.json", r#"{"TPHAOEUD": "nide"}"#);
    dir.file("american_english_words.txt", "night 5\n");
    dir.file("08-mine.rs", "");
    dir.file("06-lyk-sticky-plus.rs", "");
    let packed = pack(std::slice::from_ref(&dir.0), &Options::default()).unwrap();
    assert_eq!(packed.plugins_left_out, ["08-mine.rs"]);
    assert!(packed.words.is_some() && packed.notation.is_some());
    let dict = open(packed.image);
    assert_eq!(get(&dict, "TPHAOEUT").as_deref(), Some("night"));
    assert_eq!(get(&dict, "TPHO").as_deref(), Some("no"));
    assert_eq!(get(&dict, "TPHAOEUD").as_deref(), Some("nide"));
    assert_eq!(dict.word_count(), 1);
    let layout = Layout::lyk();
    let notation = dict.notation(layout.clone());
    let night = layout.parse_strokes("TPHAOEUT").unwrap();
    assert_eq!(notation.written(&night, &[], &[], &dict), "NĪT");
}

#[test]
fn rtf_dictionaries_are_read() {
    let dir = Dir::new("rtf");
    dir.file(
        "main.rtf",
        "{\\rtf1\\ansi{\\*\\cxrev100}\\cxdict\n{\\*\\cxs KAT}cat\n{\\*\\cxs TKOG}dog\n}",
    );
    let packed = pack(std::slice::from_ref(&dir.0), &Options::default()).unwrap();
    assert_eq!(get(&open(packed.image), "KAT").as_deref(), Some("cat"));
}

#[test]
fn session_options_are_packed() {
    let dir = Dir::new("options");
    dir.file("00-user.json", r#"{"KAT": "cat"}"#);
    let options = Options {
        session: Some((true, false, true)),
        ..Options::default()
    };
    let packed = pack(std::slice::from_ref(&dir.0), &options).unwrap();
    assert_eq!(
        open(packed.image).session_options(),
        Some((true, false, true))
    );
}
