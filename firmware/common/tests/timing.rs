//! Scan timing budget and clock tree arithmetic.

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
use steno_common::clocks::*;
use steno_common::keytable::{ADC_SEQ_LEN, HSE_HZ, SCAN_STEPS};
use steno_common::timing::*;

#[test]
fn clock_tree() {
    assert_eq!(HSE_HZ, 25_000_000);
    assert_eq!((PLL_M, PLL_N, PLL_P, PLL_Q), (25, 432, 2, 9));
    assert_eq!(SYSCLK_HZ, 216_000_000);
    assert_eq!(PLL48_HZ, 48_000_000);
    assert_eq!(PCLK1_HZ, 54_000_000);
    assert_eq!(PCLK2_HZ, 108_000_000);
    assert_eq!(ADC_HZ, 27_000_000);
    assert_eq!(usb_phyc_pllsel(25_000_000), Some(5));
    assert_eq!(
        usb_phyc_pllsel(26_000_000),
        None,
        "26 MHz crystal would not work for the HS PHY"
    );
}

#[test]
fn conversion_time() {
    // 15 + 12 = 27 cycles at 27 MHz = 1.000 us
    assert_eq!(conversion_ns(), 1000);
}

#[test]
fn full_scan_fits_in_one_report_period() {
    let longest = *ADC_SEQ_LEN.iter().max().unwrap() as u32;
    assert_eq!(longest, 4);
    assert_eq!(SCAN_STEPS, 8);
    // 8 x (1 us settle + 4 x 1 us + 1 us overhead) = 48 us (pcb/HISTORY.md section 3 has the old 3 us settle, 64 us)
    assert_eq!(step_ns(), 6_000);
    assert_eq!(full_scan_ns(), 48_000);
    assert!(full_scan_ns() < REPORT_PERIOD_NS);
    let margin = 100 * (REPORT_PERIOD_NS - full_scan_ns()) / REPORT_PERIOD_NS;
    assert_eq!(margin, 61, "percent of the 125 us period left over");
}

#[test]
fn three_adcs_beat_one() {
    assert_eq!(single_adc_scan_ns(), 8 * (1_000 + 10 * 1_000 + 1_000));
    assert!(single_adc_scan_ns() > full_scan_ns());
}

#[test]
fn worst_case_budget_still_fits() {
    // If the settle time has to double and the overhead triples, does the scan still fit? (bench tuning room)
    let step = 2 * MUX_SETTLE_NS + max_seq_len() * conversion_ns() + 3 * STEP_OVERHEAD_NS;
    assert!(
        SCAN_STEPS as u32 * step < REPORT_PERIOD_NS,
        "{} ns",
        SCAN_STEPS as u32 * step
    );
}

#[test]
fn settle_cycles_at_216_mhz() {
    assert_eq!(settle_cycles(SYSCLK_HZ), 216);
}

#[test]
fn adc_source_impedance_limit() {
    // DS11853 Equation 1 (as quoted in pcb/README.md 5.2): RAIN = (k - 0.5) / (fADC * CADC * ln(2^(N+2))) - RADC
    let k = SAMPLE_CYCLES as f64;
    let rain = (k - 0.5) / (ADC_HZ as f64 * 7e-12 * (2f64.powi(14)).ln());
    assert!((rain - 7906.0).abs() < 50.0, "{rain}");
    let radc_max = 6000.0;
    let mux_ron = 190.0;
    assert!(
        rain - radc_max > mux_ron,
        "the 22 nF bucket behind the mux Ron is within the sampling limit"
    );
}

#[test]
fn settle_covers_the_computed_minimum_with_margin() {
    // select-to-output 40 ns + 9 time constants of Ron 190 ohm x 50 pF
    let need_ns = (9.0f64 * 190.0).mul_add(50e-12 * 1e9, 40.0);
    assert!(need_ns < 150.0, "{need_ns}");
    assert!(
        f64::from(MUX_SETTLE_NS) >= 5.0 * need_ns,
        "less than 5x margin"
    );
}

#[test]
fn the_ms_clock_is_the_division_at_every_reading() {
    let mut x = 0x9E37_79B9u64;
    let mut rnd = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    // a scan's readings: a few a pass, 125 us apart, with stalls, sleeps of minutes, days, and the odd step back
    for start in [
        0u64,
        999,
        1000,
        4_294_967_000,
        4_294_967_296_000 - 1,
        u64::MAX / 2,
    ] {
        let mut clock = MsClock::new();
        let mut us = start;
        for n in 0..400_000u32 {
            assert_eq!(clock.ms(us), (us / 1000) as u32, "at {us} (reading {n})");
            let r = rnd();
            us = match r % 1000 {
                0 => us.saturating_sub(r >> 40),
                1 => us + (r >> 30),
                2 => us + 3_000_000_000 + (r >> 34),
                3 => us + 5_000_000_000,
                4..=40 => us + (r >> 50),
                41..=60 => us,
                _ => us + (r >> 57),
            };
        }
    }
}
