//! lykboard LED logic: 76 addressable RGB LEDs (SK6812MINI-E class) on one daisy chain, driven from one SPI MOSI line.
//!
//! No hardware here; everything is `no_std` and tested on the host. `docs: firmware/docs/leds.md`.
//!
//! - [`color`]: [`color::Rgb`], the [`color::Frame`] and the colour helpers.
//! - [`gamma`]: gamma table.
//! - [`encode`]: SPI bit encoder (4 SPI bits per LED bit, lead and latch), timing math from the APB2 clock.
//! - [`power`]: current estimate and the cap.
//! - [`dither`]: temporal dithering, 10-bit brightness from the LED's 8-bit PWM.
//! - [`config`]: settings, their stored page, defaults.
//! - [`fx`]: the ambient effects (wave, aurora, ripples) from each LED's position and the time, integer maths.
//! - [`steno_look`]: the steno slot's look (steno keys only, the stroke being built).
//! - [`knob_ui`]: the brightness meter on one row and the end-of-range blink.
//! - [`engine`]: effects and state, a pure function of time, key states and the keyboard's state.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::many_single_char_names,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::similar_names,
    clippy::return_self_not_must_use,
    clippy::too_long_first_doc_paragraph,
    clippy::useless_let_if_seq,
    clippy::too_many_lines,
    clippy::uninlined_format_args
)]

pub mod color;
pub mod config;
pub mod dither;
pub mod encode;
pub mod engine;
pub mod fx;
pub mod gamma;
pub mod knob_ui;
pub mod power;
pub mod steno_look;
/// LEDs on the chain (one per key).
pub const NUM_LEDS: usize = 76;
