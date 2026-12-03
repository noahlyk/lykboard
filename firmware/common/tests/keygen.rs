//! Key table generation: the real board files, a sample table, and every rejection rule.

// Same pedantic opt-outs as common/src/lib.rs.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::float_cmp,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::map_unwrap_or,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::redundant_closure_for_method_calls,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self
)]
#[path = "../keygen.rs"]
mod keygen;
mod util;

use serde_json::{Value, json};
use steno_common::keytable::*;

fn real_files() -> (String, String) {
    (
        util::read(util::repo_file("pcb/kicad/libhmk-analog.json")),
        util::read(util::repo_file("pcb/layout.json")),
    )
}

/// A small self-made board: 2 muxes on PA0 (ADC1_IN0) and PC4 (ADC2_IN14), 10 keys, bootloader key K1.
fn sample() -> (Value, Value) {
    let analog = json!({
        "mux": {
            "select": ["E7", "E8", "E9"],
            "input": ["A0", "C4"],
            "adc": ["ADC1_IN0", "ADC2_IN14"],
            "matrix": [[1, 2, 3, 4, 5, 0, 0, 0], [6, 7, 8, 9, 10, 0, 0, 0]]
        },
        "mcu": "STM32F723VET6",
        "hse_hz": 25000000,
        "bootloader_key": {"id": "K1", "mux": 0, "channel": 0, "input": "PA0"}
    });
    let keys: Vec<Value> = (1..=10)
        .map(|i| json!({"id": format!("K{i}"), "base": format!("b{i}"), "fn": ""}))
        .collect();
    let layout = json!({"count": 10, "keys": keys});
    (analog, layout)
}

fn parse(a: &Value, l: &Value) -> Result<keygen::Table, String> {
    keygen::parse(&a.to_string(), &l.to_string())
}

fn expect_err(a: &Value, l: &Value, needle: &str) {
    match parse(a, l) {
        Ok(_) => panic!("expected an error containing {needle:?}"),
        Err(e) => assert!(
            e.contains(needle),
            "error {e:?} does not contain {needle:?}"
        ),
    }
}

#[test]
fn real_board_parses_and_matches_compiled_table() {
    let (a, l) = real_files();
    let t = keygen::parse(&a, &l).expect("real board files must parse");
    assert_eq!(t.key_ids.len(), NUM_KEYS);
    assert_eq!(NUM_KEYS, 76);
    assert_eq!(t.inputs.len(), NUM_MUX);
    for (i, id) in t.key_ids.iter().enumerate() {
        assert_eq!(KEY_IDS[i], id);
        assert_eq!(
            KEY_SLOTS[i],
            MuxSlot {
                mux: t.slots[i].0,
                channel: t.slots[i].1
            }
        );
    }
    assert_eq!(keygen::table_hash(&t), TABLE_HASH);
    assert_eq!(KEY_IDS[BOOT_KEY], "R1C1");
    assert_eq!(HSE_HZ, 25_000_000);
}

#[test]
fn compiled_matrix_is_inverse_of_slots() {
    let mut seen = [false; NUM_KEYS];
    for (m, row) in SCAN_MATRIX.iter().enumerate() {
        for (c, cell) in row.iter().enumerate() {
            if let Some(k) = cell {
                let k = *k as usize;
                assert!(!seen[k], "key {k} twice");
                seen[k] = true;
                assert_eq!(
                    KEY_SLOTS[k],
                    MuxSlot {
                        mux: m as u8,
                        channel: c as u8
                    }
                );
            } else {
                assert!(SPARE_SLOTS.contains(&MuxSlot {
                    mux: m as u8,
                    channel: c as u8
                }));
            }
        }
    }
    assert!(seen.iter().all(|&s| s), "every key is scanned");
    assert_eq!(SPARE_SLOTS.len() + NUM_KEYS, NUM_MUX * MUX_CHANNELS);
}

#[test]
fn compiled_adc_sequences_cover_every_mux_once() {
    let mut seen = [0u8; NUM_MUX];
    for adc in 0..3 {
        let (used, unused) = ADC_SEQ[adc].split_at(ADC_SEQ_LEN[adc]);
        for (i, &m) in used.iter().enumerate() {
            let m = m as usize;
            seen[m] += 1;
            assert_eq!(MUX_INPUTS[m].adc as usize, adc + 1);
            assert_eq!(seq_position(m), i);
        }
        assert_eq!(used.len() + unused.len(), MAX_ADC_SEQ);
        assert!(unused.iter().all(|&m| m == 0xFF));
    }
    assert!(seen.iter().all(|&n| n == 1));
    // The board spreads 10 inputs over the 3 ADCs as 4/3/3 (pcb/README.md 5.1; phase 4c in pcb/HISTORY.md).
    assert_eq!(ADC_SEQ_LEN, [4, 3, 3]);
}

#[test]
fn select_pins_are_pe7_to_pe9_and_boot_key_on_pa0() {
    assert_eq!(
        SELECT_PINS.map(|p| (p.port, p.pin)),
        [(b'E', 7), (b'E', 8), (b'E', 9)]
    );
    let bk = MUX_INPUTS[KEY_SLOTS[BOOT_KEY].mux as usize];
    assert_eq!(
        (bk.pin.port, bk.pin.pin, bk.adc, bk.channel),
        (b'A', 0, 1, 0)
    );
}

#[test]
fn key_index_lookup() {
    assert_eq!(key_index("R1C1"), Some(0));
    assert_eq!(key_index("T4"), Some(75));
    assert_eq!(key_index("R9C9"), None);
    assert_eq!(key_index(""), None);
}

#[test]
fn sample_table_generates() {
    let (a, l) = sample();
    let t = parse(&a, &l).unwrap();
    assert_eq!(t.key_ids.len(), 10);
    assert_eq!(t.slots[0], (0, 0));
    assert_eq!(t.slots[9], (1, 4));
    assert_eq!(t.spares.len(), 6);
    assert_eq!(keygen::adc_sequences(&t), [vec![0], vec![1], vec![]]);
    let code = keygen::render(&t);
    assert!(code.contains("pub const NUM_KEYS: usize = 10;"));
    assert!(code.contains("pub const ADC_SEQ_LEN: [usize; 3] = [1, 1, 0];"));
    assert!(code.contains("SELECT_PINS: [GpioPin; 3] = [GpioPin { port: b'E', pin: 7 }"));
    assert!(code.contains("[Some(0), Some(1), Some(2), Some(3), Some(4), None, None, None]"));
}

#[test]
fn table_hash_tracks_the_mapping() {
    let (a, l) = sample();
    let h1 = keygen::table_hash(&parse(&a, &l).unwrap());
    assert_eq!(
        h1,
        keygen::table_hash(&parse(&a, &l).unwrap()),
        "deterministic"
    );
    let mut a2 = a;
    a2["mux"]["matrix"][0][0] = json!(2);
    a2["mux"]["matrix"][0][1] = json!(1);
    a2["bootloader_key"]["id"] = json!("K2");
    let h2 = keygen::table_hash(&parse(&a2, &l).unwrap());
    assert_ne!(h1, h2, "swapping two keys changes the hash");
}

#[test]
fn rejects_duplicate_key_in_matrix() {
    let (mut a, l) = sample();
    a["mux"]["matrix"][1][4] = json!(1);
    expect_err(&a, &l, "appears twice");
}

#[test]
fn rejects_missing_key() {
    let (mut a, l) = sample();
    a["mux"]["matrix"][1][4] = json!(0);
    expect_err(&a, &l, "not in the mux matrix");
}

#[test]
fn rejects_key_number_out_of_range() {
    let (mut a, l) = sample();
    a["mux"]["matrix"][1][5] = json!(11);
    expect_err(&a, &l, "layout.json has 10 keys");
}

#[test]
fn rejects_wrong_adc_channel_for_pin() {
    let (mut a, l) = sample();
    a["mux"]["adc"][0] = json!("ADC1_IN1");
    expect_err(&a, &l, "is ADC channel 0");
}

#[test]
fn rejects_adc3_on_adc12_only_pin() {
    let (mut a, l) = sample();
    a["mux"]["adc"][1] = json!("ADC3_IN14");
    expect_err(&a, &l, "ADC3 cannot reach PC4");
}

#[test]
fn rejects_non_adc_pin() {
    let (mut a, l) = sample();
    a["mux"]["input"][1] = json!("D3");
    expect_err(&a, &l, "is not an ADC pin");
}

#[test]
fn rejects_select_pins_on_two_ports() {
    let (mut a, l) = sample();
    a["mux"]["select"][2] = json!("D9");
    expect_err(&a, &l, "share one GPIO port");
}

#[test]
fn rejects_boot_key_off_channel_0() {
    let (mut a, l) = sample();
    a["bootloader_key"] = json!({"id": "K2", "mux": 0, "channel": 1, "input": "PA0"});
    expect_err(&a, &l, "channel 0");
}

#[test]
fn rejects_boot_key_inconsistent_with_matrix() {
    let (mut a, l) = sample();
    a["bootloader_key"]["mux"] = json!(1);
    expect_err(&a, &l, "disagree");
}

#[test]
fn rejects_length_mismatch() {
    let (mut a, l) = sample();
    a["mux"]["adc"] = json!(["ADC1_IN0"]);
    expect_err(&a, &l, "same length");
}

#[test]
fn rejects_duplicate_layout_id_and_bad_count() {
    let (a, mut l) = sample();
    l["keys"][1]["id"] = json!("K1");
    expect_err(&a, &l, "duplicate key id");
    let (a, mut l) = sample();
    l["count"] = json!(11);
    expect_err(&a, &l, "count 11");
}

#[test]
fn rejects_other_mcu() {
    let (mut a, l) = sample();
    a["mcu"] = json!("AT32F405RCT7");
    expect_err(&a, &l, "STM32F723");
}

#[test]
fn rejects_shared_adc_channel() {
    let (mut a, l) = sample();
    a["mux"]["input"][1] = json!("A0");
    a["mux"]["adc"][1] = json!("ADC1_IN0");
    expect_err(&a, &l, "share");
}

#[test]
fn pin_and_adc_name_parsing() {
    assert_eq!(
        keygen::parse_pin("PA6").unwrap(),
        keygen::Pin { port: b'A', pin: 6 }
    );
    assert_eq!(
        keygen::parse_pin("E9").unwrap(),
        keygen::Pin { port: b'E', pin: 9 }
    );
    assert_eq!(
        keygen::parse_pin("PC5-MUX3").unwrap(),
        keygen::Pin { port: b'C', pin: 5 }
    );
    assert!(keygen::parse_pin("A16").is_err());
    assert!(keygen::parse_pin("").is_err());
    assert_eq!(keygen::parse_adc("ADC3_IN2").unwrap(), (3, 2));
    assert!(keygen::parse_adc("ADC4_IN2").is_err());
    assert!(keygen::parse_adc("ADC1-IN2").is_err());
}
