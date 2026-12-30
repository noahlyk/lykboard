//! Scan timing budget, computed from the same constants the app programs into the ADCs.
//!
//! One scan = 8 select steps. Per step: write PE7-PE9, wait `MUX_SETTLE_NS`, then ADC1, ADC2 and ADC3 convert their
//! inputs in parallel, so a step lasts as long as the longest ADC sequence. pcb/README.md section 5.2 has the
//! derivation (27 cycles = 1.0 us per conversion at 27 MHz, settle 1 us, about 1 us overhead, 48 us per scan). All of
//! it is arithmetic: the real scan time has to be measured on the scan strobe pin (PE10) on hardware.

use crate::clocks::ADC_HZ;
use crate::keytable::{ADC_SEQ_LEN, SCAN_STEPS};

/// ADC sampling time in ADC clock cycles (SMPR = 15 cycles).
pub const SAMPLE_CYCLES: u32 = 15;
/// Successive approximation cycles at 12-bit resolution (RM0431: Tconv = sampling time + 12 cycles).
pub const CONVERSION_EXTRA_CYCLES: u32 = 12;
/// Wait after changing the mux selects before converting.
///
/// Needed: select-to-output delay (12 ns typ, assume 40 ns max)
/// plus the COM node following the new channel through Ron <= 190 ohm into 33-50 pF, 9 time constants for 12 bits
/// (9 x 190 x 50 pF = 86 ns), plus charge injection of the select edge settling into the 22 nF (same time constant):
/// about 150 ns. 1 us is six times that; it was 3 us. Not limited by the per-key 22 nF capacitor (pcb/README.md
/// section 5.2). Tune on the bench with the scan strobe (PE10) and the rest-noise measurement.
pub const MUX_SETTLE_NS: u32 = 1_000;
/// Per-step software/DMA overhead (start the three ADCs, poll DMA). Estimate, UNVERIFIED.
pub const STEP_OVERHEAD_NS: u32 = 1_000;
/// USB HS interrupt polling period with bInterval = 1: one microframe.
pub const REPORT_PERIOD_NS: u32 = 125_000;

pub const fn max_seq_len() -> u32 {
    let mut m = 0;
    let mut i = 0;
    while i < 3 {
        if ADC_SEQ_LEN[i] > m {
            m = ADC_SEQ_LEN[i];
        }
        i += 1;
    }
    m as u32
}

/// One conversion, rounded up to whole nanoseconds.
pub const fn conversion_ns() -> u32 {
    let cycles = (SAMPLE_CYCLES + CONVERSION_EXTRA_CYCLES) as u64;
    ((cycles * 1_000_000_000).div_ceil(ADC_HZ as u64)) as u32
}

pub const fn step_ns() -> u32 {
    MUX_SETTLE_NS + max_seq_len() * conversion_ns() + STEP_OVERHEAD_NS
}

pub const fn full_scan_ns() -> u32 {
    SCAN_STEPS as u32 * step_ns()
}

/// What the same scan would take with every input on one ADC (why the inputs are spread over three).
pub const fn single_adc_scan_ns() -> u32 {
    let inputs = (ADC_SEQ_LEN[0] + ADC_SEQ_LEN[1] + ADC_SEQ_LEN[2]) as u32;
    SCAN_STEPS as u32 * (MUX_SETTLE_NS + inputs * conversion_ns() + STEP_OVERHEAD_NS)
}

/// CPU cycles to busy-wait for the mux settle time at a given core clock.
pub const fn settle_cycles(sysclk_hz: u32) -> u32 {
    ((MUX_SETTLE_NS as u64 * sysclk_hz as u64).div_ceil(1_000_000_000)) as u32
}

/// Milliseconds of a microsecond clock, `(us / 1000) as u32`, without a 64-bit division at every reading.
///
/// The Cortex-M7 has none in hardware: a library call, and the scan read its clock that way twice a pass. This keeps
/// the last whole millisecond and steps on from it with a 32-bit division; a reading from before the last one, or
/// more than 71 minutes after it, takes the long way and is as right.
#[derive(Clone, Copy, Debug, Default)]
pub struct MsClock {
    /// A whole millisecond not after the last reading, in microseconds, and its number.
    base_us: u64,
    base_ms: u32,
}

impl MsClock {
    pub const fn new() -> Self {
        Self {
            base_us: 0,
            base_ms: 0,
        }
    }

    /// `(us / 1000) as u32`.
    pub const fn ms(&mut self, us: u64) -> u32 {
        let ahead = us.wrapping_sub(self.base_us);
        if ahead < 1000 {
            return self.base_ms;
        }
        if ahead <= u32::MAX as u64 {
            let whole = ahead as u32 / 1000;
            self.base_ms = self.base_ms.wrapping_add(whole);
            self.base_us += whole as u64 * 1000;
        } else {
            self.base_ms = (us / 1000) as u32;
            self.base_us = us - us % 1000;
        }
        self.base_ms
    }
}

const _: () = assert!(
    full_scan_ns() < REPORT_PERIOD_NS,
    "a full scan does not fit in one 125 us report period"
);
