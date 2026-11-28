//! From ADC DMA buffers to per-key readings.
//!
//! The scanner leaves one buffer per ADC holding `SCAN_STEPS` blocks of that ADC's sequence: for select step `s`,
//! ADCn's conversions of its mux inputs (in `ADC_SEQ[n]` order) sit at `s * ADC_SEQ_LEN[n] + position`. These
//! functions turn that into a [mux][channel] grid and then into readings by key index, applying the optional
//! crosstalk correction against the channel read just before on the same mux.

use crate::filter::crosstalk_correct;
use crate::keytable::{
    ADC_SEQ, ADC_SEQ_LEN, MAX_ADC_SEQ, MUX_CHANNELS, NUM_KEYS, NUM_MUX, SCAN_MATRIX, SCAN_STEPS,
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
