//! A deterministic host simulation of the whole wireless chain around the real `radio-link` logic.
//!
//! See `sim` for what is real and what is modelled, and `docs/wireless-sim-report.md` for the results and every
//! assumption. Same seed, same run.

#![forbid(unsafe_code)]
// A host-only test harness: the pedantic and nursery groups (set globally on this machine) are not worth the noise here.
#![allow(clippy::pedantic, clippy::nursery)]
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::struct_excessive_bools
)]

pub mod airmodel;
pub mod fakeflash;
pub mod metrics;
pub mod nrf_swd;
pub mod rng;
pub mod scenarios;
pub mod sim;
pub mod usb;
pub mod workload;
