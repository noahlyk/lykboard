//! Key engine shared by the firmware (and, later, keymux): the keymux processors for layers, mod-tap, tap-dance,
//! one-shot modifiers and tap statistics, ported to `no_std` with fixed-size state.
//!
//! Everything here is independent of the board: keys are indices (`u8`, below `N`), outputs are HID keyboard
//! usages (`u8`, modifiers 0xE0-0xE7), times are milliseconds on a wrapping `u32` clock (`Ms`). The firmware's
//! keymap (`steno_common::keymap`) decides which action a key has and drives these processors; keymux's
//! `KeymapProcessor` does the same on the PC.
//!
//! Ported from keymux `src/event_processor` (layer_stack.rs, actions/{layer,mt,dt,osm}.rs, adaptive.rs). Where the
//! firmware differs it says so at the item. Tests in `tests/` are keymux's, translated.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::float_cmp,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::struct_excessive_bools,
    clippy::too_long_first_doc_paragraph,
    clippy::option_if_let_else
)]

pub mod buf;
pub mod dt;
pub mod engine;
pub mod layers;
pub mod mt;
pub mod osm;
pub mod queue;
pub mod stats;

/// Milliseconds on a free-running clock that wraps (49 days). Durations are `now.wrapping_sub(then)`.
pub type Ms = u32;

/// Time from `then` to `now` on the wrapping clock (0 if `now` is before `then` by less than half the range).
pub const fn elapsed(now: Ms, then: Ms) -> u32 {
    let d = now.wrapping_sub(then);
    if d > u32::MAX / 2 { 0 } else { d }
}

/// Which hand a key is under (cross-hand unwrap, roll and chord detection).
///
/// keymux assigns hands by the output keycode (a QWERTY table); the board assigns them by physical key position,
/// which is what the rules mean and does not change with the layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Hand {
    Left,
    Right,
    #[default]
    Unknown,
}

/// HID keyboard modifier usages (Left Ctrl 0xE0 .. Right GUI 0xE7).
pub const fn is_modifier(usage: u8) -> bool {
    usage >= 0xE0 && usage <= 0xE7
}

/// A mod-tap whose hold is a layer instead of a modifier (a layer-tap): the hold usage `LAYER_HOLD | layer`, in the
/// range HID leaves unused. Every mod-tap rule applies to it.
pub const LAYER_HOLD: u8 = 0xF0;

pub const fn layer_hold(layer: u8) -> u8 {
    LAYER_HOLD | layer
}

/// The layer a mod-tap's hold names, if it names one.
pub const fn held_layer(usage: u8) -> Option<u8> {
    if usage >= LAYER_HOLD {
        Some(usage - LAYER_HOLD)
    } else {
        None
    }
}
