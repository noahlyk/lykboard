//! Messages of the two-chip lykboard (ARCHITECTURE.md 5 and 6.4).
//!
//! - [`link`]: the SPI frames between the STM32F723 ("hands") and the ESP32-S3 ("brain"): strokes in, text and
//!   backspaces out, status, heartbeat, versions and capabilities, A/B image and partition updates.
//! - [`tagteam`]: the vendor HID reports between the board and keymux: handshake, heartbeat, `CMD` ids, profile
//!   events, Unicode requests, solver offload, brain updates and ROM-loader recovery.
//! - [`dict`]: board sync (tag-team version 3): the brain's dictionary overlay, the settings fingerprint, stroke
//!   handoff (`docs/board-sync.md`).
//! - [`esp_rom`]: the ESP32-S3 ROM loader's serial protocol (SLIP, sync, flash begin / data / end), which the host
//!   speaks to the brain through the F723's UART for recovery.
//!
//! `no_std`, no allocation, no dependencies: both chips and the host tools build it.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![allow(
    clippy::cast_possible_truncation,
    clippy::missing_errors_doc,
    clippy::must_use_candidate,
    clippy::doc_markdown,
    clippy::too_long_first_doc_paragraph,
    clippy::too_many_lines
)]

pub mod crc;
pub mod dict;
pub mod esp_rom;
pub mod link;
pub mod tagteam;
