//! The ESP32-S3 brain's logic, chip-independent and tested on the host. The `brain` crate (esp-hal + embassy) adds
//! the SPI slave, the IRQ line, flash mapping and the partitions around it.
//!
//! - [`link`]: the brain's side of the SPI link.
//! - [`prompt`]: the add and lookup windows typed into the focused field when keymux is not there.
//! - [`crash`]: the last panic, kept across the restart that follows it, for the status.
//! - [`diag`]: the link's counters and pads for the brain's UART log.
//! - [`steno`]: strokes through keymux's translator and lyk's solver into what to type.
//! - [`update`]: A/B images and data partitions written from link chunks.
//! - [`ota`]: which app slot an image update writes and activates.
//! - [`partitions`]: the flash layout, and where each update may write.
//! - [`nor`]: the flash chip's commands by address (4-byte above 16 MB) and the read-back after a write.
//! - [`store`]: the partitions over the chip, as the updater and the overlay write them.
//! - [`overlay`]: the dictionary overlay: live edits over the packed dictionary (`docs/board-sync.md`).
//! - [`session`]: what the brain does with each frame that comes in (the loop of `brain/src/main.rs`).
//! - [`timing`]: how long solver strokes take on the chip, as percentiles for the status.
//! - [`turn`]: whose turn it is on the link: the brain's IRQ line as its ready line.
//! - [`phases`]: where a solver stroke's time goes (the solver, the engine around it, waits), a page of the status.

#![no_std]
#![forbid(unsafe_code)]
#![allow(
    clippy::cast_possible_truncation,
    clippy::missing_errors_doc,
    clippy::must_use_candidate,
    clippy::doc_markdown,
    clippy::too_long_first_doc_paragraph,
    // `Flash` is the brain glue's: what failed is in its log, the link only says "flash error"
    clippy::result_unit_err
)]

extern crate alloc;

pub mod crash;
pub mod diag;
pub mod link;
pub mod nor;
pub mod ota;
pub mod overlay;
pub mod partitions;
pub mod phases;
pub mod prompt;
pub mod session;
pub mod steno;
pub mod store;
pub mod timing;
pub mod turn;
pub mod update;

/// Capabilities the brain reports, from what it has loaded.
pub const fn caps(dictionary: bool, solver: bool) -> u32 {
    use steno_protocol::link::caps;
    // The solver race needs a model: keymux's answer is taken only when it read with the brain's own blob. The old
    // hold-and-wait offload (`caps::SOLVER_OFFLOAD`) is not offered any more
    let mut c = caps::IMAGE_UPDATE | caps::PART_UPDATE;
    if dictionary {
        c |= caps::ENGINE;
    }
    if solver {
        c |= caps::SOLVER | caps::SOLVER_RACE;
    }
    c
}
