//! DMA buffer -> grid -> key readings, and the bootloader key decision.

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
use steno_common::calib::{CalPage, KeyCal, PAGE_BYTES};
use steno_common::keytable::*;
use steno_common::scan::*;

/// Fill the DMA buffers the way the scanner does, from a function of (mux, channel).
fn dma_from(f: impl Fn(usize, usize) -> u16) -> DmaBuffers {
    let mut b = [[0xEEEEu16; DMA_LEN]; 3];
    for adc in 0..3 {
        let len = ADC_SEQ_LEN[adc];
        for step in 0..SCAN_STEPS {
            for pos in 0..len {
                b[adc][step * len + pos] = f(ADC_SEQ[adc][pos] as usize, step);
            }
        }
    }
    b
}

#[test]
fn grid_round_trip() {
    let code = |m: usize, c: usize| (m * 100 + c) as u16;
    let g = grid_from_dma(&dma_from(code));
    assert_eq!(g.len(), NUM_MUX);
    for (m, row) in g.iter().enumerate() {
        assert_eq!(row.len(), MUX_CHANNELS);
        for (c, v) in row.iter().enumerate() {
            assert_eq!(*v, code(m, c));
        }
    }
}

#[test]
fn keys_land_on_their_slot() {
    let code = |m: usize, c: usize| (m * 100 + c) as u16;
    let g = grid_from_dma(&dma_from(code));
    let mut keys = [0u16; NUM_KEYS];
    keys_from_grid(&g, 0, &mut keys);
    for k in 0..NUM_KEYS {
        let s = KEY_SLOTS[k];
        assert_eq!(
            keys[k],
            code(s.mux as usize, s.channel as usize),
            "{}",
            KEY_IDS[k]
        );
    }
    // the bootloader key is mux 0 channel 0 (PA0)
    assert_eq!(keys[BOOT_KEY], 0);
}

#[test]
fn crosstalk_uses_previous_channel_of_same_mux() {
    // every channel 2000 except a 4000 spike on mux 1 channel 3: only channel 4 of mux 1 is affected
    let g = grid_from_dma(&dma_from(|m, c| if (m, c) == (1, 3) { 4000 } else { 2000 }));
    let mut plain = [0u16; NUM_KEYS];
    let mut corr = [0u16; NUM_KEYS];
    keys_from_grid(&g, 0, &mut plain);
    keys_from_grid(&g, 655, &mut corr); // k = 1 %
    for k in 0..NUM_KEYS {
        let s = KEY_SLOTS[k];
        if (s.mux, s.channel) == (1, 4) {
            assert!(corr[k] < plain[k], "corrected down after the spike");
        } else if (s.mux, s.channel) != (1, 3) {
            assert_eq!(corr[k], plain[k]);
        }
    }
}

#[test]
fn bootloader_key_decision() {
    use steno_common::bootkey::*;
    let erased = [0xFFu8; PAGE_BYTES];
    // no calibration: never held, wherever the reading is (the rest level is unknown)
    for raw in [
        2048,
        2048 + FALLBACK_DELTA,
        2048 + FALLBACK_DELTA + 1,
        100,
        967,
    ] {
        assert!(!held(raw, &erased), "uncalibrated {raw}");
    }
    let mut keys = [KeyCal {
        rest: 1000,
        bottom: 1600,
        noise: 2,
        noise_bottom: 0,
    }; NUM_KEYS];
    keys[BOOT_KEY] = KeyCal {
        rest: 2500,
        bottom: 1500,
        noise: 2,
        noise_bottom: 0,
    };
    let page = CalPage { keys, radio: false }.serialize();
    assert!(!held(2500, &page));
    assert!(!held(2001, &page), "49.9 % of travel");
    assert!(held(2000, &page), "50 %");
    assert!(held(1400, &page));
    assert!(!held(3000, &page), "moving the wrong way is not a press");
}

#[test]
fn direct_lookup_equals_the_grid_path() {
    use steno_common::scan::{DMA_LEN, KEY_SRC, keys_from_dma};
    let mut bufs = [[0u16; DMA_LEN]; 3];
    let mut v = 1u16;
    for b in &mut bufs {
        for x in b.iter_mut() {
            *x = v; // every sample different, so a wrong index cannot hide
            v += 1;
        }
    }
    let mut via_grid = [0u16; NUM_KEYS];
    keys_from_grid(&grid_from_dma(&bufs), 0, &mut via_grid);
    let mut direct = [0u16; NUM_KEYS];
    keys_from_dma(&bufs, &mut direct);
    assert_eq!(direct, via_grid);
    // no two keys read the same sample
    let mut seen = std::collections::HashSet::new();
    assert!(KEY_SRC.iter().all(|s| seen.insert(*s)));
}

/// `STEP_KEYS`: every key in exactly one select step, the step its reading is converted in (its place in the DMA
/// buffers lies in that step's block), so a step's keys can be read as soon as the step is done.
#[test]
fn every_key_belongs_to_the_step_that_converts_it() {
    let mut seen = [false; NUM_KEYS];
    for step in 0..SCAN_STEPS {
        let keys = step_keys_of(step);
        assert!(keys.len() <= NUM_MUX);
        for &k in keys {
            let k = k as usize;
            assert!(!seen[k], "key {k} twice");
            seen[k] = true;
            let (adc, idx) = KEY_SRC[k];
            let len = ADC_SEQ_LEN[adc as usize];
            assert_eq!(idx as usize / len, step, "key {k}");
        }
    }
    assert!(seen.iter().all(|&s| s));
}
