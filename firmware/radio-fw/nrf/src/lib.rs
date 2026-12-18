//! nRF52840 pieces shared by the two radio firmwares. Compiled only, never run on a chip.

#![no_std]
// Same pedantic opt-outs as steno-common.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::range_plus_one,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self,
    // embassy tasks run on the single-core thread-mode executor; their futures never cross threads
    clippy::future_not_send
)]

pub mod boot;
pub mod phy;
pub mod store;
