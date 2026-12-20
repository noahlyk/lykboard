//! The wireless lykboard's links, without the chips (`no_std`, host-tested).
//!
//! ```text
//! F723 (keys) --uart--> keyboard radio --air (2.4 GHz, encrypted)--> dongle --USB HID--> PC
//!                                      \--BLE HID-----------------------------------> host
//! ```
//!
//! - `report`: the HID reports that cross either link.
//! - `uart`: framing and messages between the F723 and the keyboard radio.
//! - `air`: the 2.4 GHz protocol: sessions, encryption, replay protection, stuck-key release, channel hopping.
//! - `queue`: reports waiting for a link, in order, without a stale backlog.
//! - `settings`: what the radio chips keep in flash.
//! - `ble`: the BLE HID report map, and when pairing is open.
//! - `hosts`: several Bluetooth hosts (slots), the state machine behind switching, held keys across a switch.
//! - `hostkeys`: the key chords that select a host or pair a slot.
//! - `gesture`: the key hold that lets a program write the pair key or open pairing.
//! - `vendor`: the wireless vendor HID commands (keyboard and dongle, `lykboard-calib radio`).
//! - `layout`, `image`, `update`: the flash map, the signed update image, and updating the radio module over the F723.
//! - `swd`, `swd_nrf`, `swd_service`: flashing the radio module from the F723 over SWD (`firmware/docs/swd-flash.md`).
//! - `pins`: the pin map (placeholders until the board exists).

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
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
    clippy::uninlined_format_args
)]

pub mod air;
pub mod ble;
pub mod channels;
pub mod gesture;
pub mod hostkeys;
pub mod hosts;
pub mod image;
pub mod layout;
pub mod pins;
pub mod queue;
pub mod report;
pub mod settings;
pub mod swd;
pub mod swd_host;
pub mod swd_nrf;
pub mod swd_service;
pub mod txauto;
pub mod uart;
pub mod update;
pub mod vendor;
