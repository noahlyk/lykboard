//! EMA filter and crosstalk correction.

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
mod util;

use steno_common::filter::{Ema, crosstalk_correct};

#[test]
fn first_sample_passes_through() {
    let mut f = Ema::new();
    assert_eq!(f.update(1234, 3), 1234);
}

#[test]
fn shift_zero_is_identity() {
    let mut f = Ema::new();
    let mut rng = util::Rng::new(4);
    for _ in 0..1000 {
        let x = rng.range(0, 4095) as u16;
        assert_eq!(f.update(x, 0), x);
    }
}

#[test]
fn constant_input_settles_exactly_for_every_shift() {
    for shift in 0..=7u8 {
        for &start in &[0u16, 4095, 2048] {
            for &target in &[0u16, 1, 2047, 2048, 4094, 4095] {
                let mut f = Ema::new();
                f.update(start, shift);
                let mut out = 0;
                for _ in 0..(64 << shift) {
                    out = f.update(target, shift);
                }
                assert_eq!(out, target, "shift {shift} from {start} to {target}");
            }
        }
    }
}

#[test]
fn step_response_is_monotonic_and_bounded() {
    for shift in 1..=4u8 {
        let mut f = Ema::new();
        f.update(1000, shift);
        let mut last = 1000;
        for _ in 0..200 {
            let y = f.update(3000, shift);
            assert!(y >= last && y <= 3000);
            last = y;
        }
        // after one sample alpha = 1/2^shift of the step
        let mut f = Ema::new();
        f.update(1000, shift);
        assert_eq!(f.update(3000, shift), 1000 + 2000 / (1 << shift));
    }
}

#[test]
fn filter_reduces_noise() {
    let mut rng = util::Rng::new(8);
    let mut f = Ema::new();
    let (mut var_in, mut var_out) = (0f64, 0f64);
    f.update(2048, 2);
    for _ in 0..20000 {
        let x = (2048 + rng.range(-40, 40)) as u16;
        let y = f.update(x, 2);
        var_in += (x as f64 - 2048.0).powi(2);
        var_out += (y as f64 - 2048.0).powi(2);
    }
    // alpha = 1/4: white-noise variance ratio alpha / (2 - alpha) = 1/7
    let ratio = var_out / var_in;
    assert!(ratio < 0.2, "variance ratio {ratio}");
}

#[test]
fn reset_forgets_history() {
    let mut f = Ema::new();
    f.update(4000, 4);
    f.reset();
    assert_eq!(f.update(10, 4), 10);
}

#[test]
fn crosstalk_off_and_inverse_of_the_model() {
    assert_eq!(crosstalk_correct(1500, 3000, 0), 1500);
    // model: meas = (1 - k) v + k prev
    let k = 0.0027f64; // pcb/README.md 5.2 worst case, 0.27 %
    let k_q16 = (k * 65536.0).round() as u32;
    let mut rng = util::Rng::new(9);
    for _ in 0..1000 {
        let v = rng.range(0, 4095) as f64;
        let prev = rng.range(0, 4095) as f64;
        let meas = k.mul_add(prev, (1.0 - k) * v).round() as u16;
        let got = crosstalk_correct(meas, prev as u16, k_q16) as f64;
        assert!((got - v).abs() <= 1.5, "v {v} prev {prev} -> {got}");
    }
    assert_eq!(crosstalk_correct(0, 4095, 1 << 14), 0, "clamped at 0");
    assert_eq!(crosstalk_correct(4095, 0, 1 << 14), 4095, "clamped at 4095");
}
