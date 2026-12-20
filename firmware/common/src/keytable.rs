//! Key table generated at build time from `pcb/kicad/libhmk-analog.json` and `pcb/layout.json`.
//!
//! Key index = key number - 1 = position in `layout.json`. Nothing here is hand-written pin data: change the board,
//! rebuild, and these constants follow (see `build.rs` and `keygen.rs` for the checks).

/// A mux channel: mux index (= mux input / ADC pin index) and select state 0..=7.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MuxSlot {
    pub mux: u8,
    pub channel: u8,
}

/// A GPIO pin: port letter as ASCII (`b'A'`) and pin number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpioPin {
    pub port: u8,
    pub pin: u8,
}

impl GpioPin {
    /// Port index, A = 0.
    pub const fn port_index(&self) -> usize {
        (self.port - b'A') as usize
    }
}

/// A mux output pin and the ADC channel that reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdcInput {
    pub pin: GpioPin,
    /// 1, 2 or 3
    pub adc: u8,
    pub channel: u8,
}

include!(concat!(env!("OUT_DIR"), "/keytable.rs"));

/// Number of mux select states in one full scan.
pub const SCAN_STEPS: usize = MUX_CHANNELS;

pub const fn str_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Key index of a key id such as `"R4C7"`, usable in const context.
pub const fn key_index(id: &str) -> Option<usize> {
    let mut i = 0;
    while i < NUM_KEYS {
        if str_eq(KEY_IDS[i], id) {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Position of a mux input inside its ADC's conversion sequence.
pub const fn seq_position(mux: usize) -> usize {
    let adc = (MUX_INPUTS[mux].adc - 1) as usize;
    let mut i = 0;
    while i < ADC_SEQ_LEN[adc] {
        if ADC_SEQ[adc][i] as usize == mux {
            return i;
        }
        i += 1;
    }
    panic!("mux missing from its ADC sequence");
}

// Build-time sanity that the generator cannot express as data.
const _: () = {
    assert!(ADC_SEQ_LEN[0] + ADC_SEQ_LEN[1] + ADC_SEQ_LEN[2] == NUM_MUX);
    assert!(NUM_MUX * MUX_CHANNELS == NUM_KEYS + SPARE_SLOTS.len());
    assert!(KEY_SLOTS[BOOT_KEY].channel == 0);
};
