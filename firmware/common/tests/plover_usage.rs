//! The Plover HID key table against the stroke map printed in `docs/USAGE.md` ("Stroke map (lyk)"): every key that
//! page names for a steno key has the protocol key of the same steno key, and no other key has one.

use steno_common::keymap::{legend, resolve};
use steno_common::keytable::{KEY_IDS, NUM_KEYS, key_index};
use steno_common::plover::{BIT_NAMES, MAP, bit_of};

const USAGE: &str = include_str!("../../../docs/USAGE.md");

/// (legend on the key, steno key as USAGE.md writes it) from the code block under "Stroke map (lyk)".
fn usage_map() -> Vec<(String, String)> {
    let after = USAGE
        .split("### Stroke map (lyk)")
        .nth(1)
        .expect("the stroke map section");
    let block = after.split("```").nth(1).expect("its code block");
    let mut out = Vec::new();
    for line in block.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(rest) = line.strip_prefix("1..0 = ") {
            for d in "1234567890".chars() {
                out.push((d.to_string(), rest.trim().to_string()));
            }
        } else if let Some(rest) = line.strip_prefix("thumbs:") {
            let t: Vec<&str> = rest.split_whitespace().filter(|t| *t != "|").collect();
            assert_eq!(t.len() % 2, 0, "{line}");
            for p in t.chunks(2) {
                out.push((p[0].to_string(), p[1].to_string()));
            }
        } else {
            let t: Vec<&str> = line.split_whitespace().collect();
            assert_eq!(t.len() % 2, 0, "{line}");
            for p in t.chunks(2) {
                out.push((p[0].to_string(), p[1].to_string()));
            }
        }
    }
    out
}

/// The steno key a protocol key stands for, written as USAGE.md writes it.
fn steno_key(protocol: &str) -> &str {
    match protocol {
        "S1-" | "S2-" => "S-",
        "*1" | "*2" => "*",
        "X1" | "X2" => "+",
        "X3" => "ə",
        // the page writes the vowels bare
        "A-" => "A",
        "O-" => "O",
        "-E" => "E",
        "-U" => "U",
        n if n.starts_with('#') => "#",
        n => n,
    }
}

#[test]
fn the_table_is_the_usage_stroke_map() {
    let usage = usage_map();
    assert_eq!(usage.len(), 37, "{usage:?}");
    let mut covered = [false; NUM_KEYS];
    for (label, stroke) in &usage {
        // the key(s) whose base-layer legend is this label and that are in the table
        let keys: Vec<usize> = (0..NUM_KEYS)
            .filter(|&k| legend(resolve(k, false)) == label.as_str() && bit_of(k).is_some())
            .collect();
        assert_eq!(keys.len(), 1, "{label} {stroke}: {keys:?}");
        let k = keys[0];
        assert!(!covered[k], "{label} twice");
        covered[k] = true;
        let name = BIT_NAMES[usize::from(bit_of(k).unwrap())];
        assert_eq!(
            steno_key(name),
            stroke,
            "{label} is {name}, USAGE.md says {stroke}"
        );
    }
    // and no key of the table is missing from the page
    for k in 0..NUM_KEYS {
        assert_eq!(covered[k], bit_of(k).is_some(), "{}", KEY_IDS[k]);
    }
}

#[test]
fn the_two_keys_of_one_steno_key_take_its_two_protocol_keys() {
    let bit = |id: &str| BIT_NAMES[usize::from(bit_of(key_index(id).unwrap()).unwrap())];
    // S- is A alone (S1-); Q is lyk's vowel key ə (X3)
    assert_eq!((bit("R4C2"), bit("R3C2")), ("S1-", "X3"));
    // the star on Y is *1, on H is *2
    assert_eq!((bit("R3C7"), bit("R4C7")), ("*1", "*2"));
    // the join keys: T is X1, G is X2
    assert_eq!((bit("R3C6"), bit("R4C6")), ("X1", "X2"));
    // number row: 1 is #1, 2 .. 9 are #2 .. #9, 0 is #A
    let names: Vec<&str> = (2..=11).map(|c| bit(&format!("R2C{c}"))).collect();
    assert_eq!(
        names,
        ["#1", "#2", "#3", "#4", "#5", "#6", "#7", "#8", "#9", "#A"]
    );
    // and Z is #B
    assert_eq!(bit("R5C2"), "#B");
    // thumbs A O | E U
    assert_eq!(["T1", "T2", "T3", "T4"].map(bit), ["A-", "O-", "-E", "-U"]);
    assert_eq!(MAP.len(), 37);
}
