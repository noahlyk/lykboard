//! From ADC DMA buffers to per-key readings.
//!
//! The scanner leaves one buffer per ADC holding `SCAN_STEPS` blocks of that ADC's sequence: for select step `s`,
//! ADCn's conversions of its mux inputs (in `ADC_SEQ[n]` order) sit at `s * ADC_SEQ_LEN[n] + position`. These
//! functions turn that into a [mux][channel] grid and then into readings by key index, applying the optional
//! crosstalk correction against the channel read just before on the same mux.

use crate::filter::crosstalk_correct;
use crate::keytable::{
    ADC_SEQ, ADC_SEQ_LEN, KEY_SLOTS, MAX_ADC_SEQ, MUX_CHANNELS, MUX_INPUTS, NUM_KEYS, NUM_MUX,
    SCAN_MATRIX, SCAN_STEPS, seq_position,
};

/// DMA buffer length per ADC (u16 samples).
pub const DMA_LEN: usize = SCAN_STEPS * MAX_ADC_SEQ;
pub type DmaBuffers = [[u16; DMA_LEN]; 3];
/// [mux][channel] readings of one scan; channel = select state.
pub type Grid = [[u16; MUX_CHANNELS]; NUM_MUX];

/// Rearranges the three DMA buffers into a [mux][channel] grid.
pub fn grid_from_dma(bufs: &DmaBuffers) -> Grid {
    let mut g = [[0u16; MUX_CHANNELS]; NUM_MUX];
    for adc in 0..3 {
        let len = ADC_SEQ_LEN[adc];
        for pos in 0..len {
            let mux = ADC_SEQ[adc][pos] as usize;
            for (step, cell) in g[mux].iter_mut().enumerate() {
                *cell = bufs[adc][step * len + pos];
            }
        }
    }
    g
}

/// Readings by key index. Channel 0 is corrected against channel 7 of the same scan (the channel the mux showed
/// just before it, at the end of the previous scan, which the same pass approximates).
pub fn keys_from_grid(g: &Grid, crosstalk_k_q16: u32, out: &mut [u16; NUM_KEYS]) {
    for (mux, row) in SCAN_MATRIX.iter().enumerate() {
        for (ch, key) in row.iter().enumerate() {
            if let Some(k) = key {
                let prev = g[mux][(ch + MUX_CHANNELS - 1) % MUX_CHANNELS];
                out[*k as usize] = crosstalk_correct(g[mux][ch], prev, crosstalk_k_q16);
            }
        }
    }
}

/// Where each key's reading sits in the DMA buffers: (ADC index, sample index), worked out at build time.
pub const KEY_SRC: [(u8, u16); NUM_KEYS] = {
    let mut t = [(0u8, 0u16); NUM_KEYS];
    let mut i = 0;
    while i < NUM_KEYS {
        let mux = KEY_SLOTS[i].mux as usize;
        let adc = (MUX_INPUTS[mux].adc - 1) as usize;
        let idx = KEY_SLOTS[i].channel as usize * ADC_SEQ_LEN[adc] + seq_position(mux);
        assert!(idx < DMA_LEN);
        t[i] = (adc as u8, idx as u16);
        i += 1;
    }
    t
};

/// The keys each select step reads: `STEP_KEYS[step][..STEP_LEN[step]]`, ascending.
///
/// A key's reading is in the buffers once its step's conversions are. Every key is in exactly one step
/// (`common/tests/scan.rs`).
pub const STEP_KEYS: [[u8; NUM_MUX]; SCAN_STEPS] = step_keys().0;
pub const STEP_LEN: [u8; SCAN_STEPS] = step_keys().1;

const fn step_keys() -> ([[u8; NUM_MUX]; SCAN_STEPS], [u8; SCAN_STEPS]) {
    let mut keys = [[0u8; NUM_MUX]; SCAN_STEPS];
    let mut len = [0u8; SCAN_STEPS];
    let mut i = 0;
    while i < NUM_KEYS {
        let step = KEY_SLOTS[i].channel as usize;
        keys[step][len[step] as usize] = i as u8;
        len[step] += 1;
        i += 1;
    }
    (keys, len)
}

/// The keys of select step `step`.
#[inline]
pub fn step_keys_of(step: usize) -> &'static [u8] {
    &STEP_KEYS[step][..STEP_LEN[step] as usize]
}

/// Readings by key index straight from the DMA buffers.
///
/// One table lookup per key, no grid in between. The same
/// result as `grid_from_dma` + `keys_from_grid` without crosstalk correction (which needs the grid).
#[inline]
pub fn keys_from_dma(bufs: &DmaBuffers, out: &mut [u16; NUM_KEYS]) {
    for (o, &(adc, idx)) in out.iter_mut().zip(&KEY_SRC) {
        *o = bufs[adc as usize][idx as usize];
    }
}
