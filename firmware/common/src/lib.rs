//! Board-independent logic of the lykboard firmware.
//!
//! Everything here is `no_std`, free of hardware access and unit-tested on the host (`cargo test` in `firmware/`).
//! The `app` and `bootloader` crates add the STM32F723 side.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
// Pedantic lints (on through the user's RUSTFLAGS) opted out of one by one, as in keymux: integer casts (ADC and
// timing arithmetic), documentation shape and style churn. Everything else in pedantic and nursery stays on.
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

pub mod blanking;
pub mod bootkey;
pub mod calib;
pub mod clocks;
pub mod crash;
pub mod crc;
pub mod debug;
pub mod dfu;
pub mod diag;
pub mod engine;
pub mod extras;
pub mod filter;
pub mod flash_layout;
pub mod frontend;
pub mod gamepad;
pub mod health;
pub mod hid;
pub mod keymap;
pub mod keymaps;
pub mod keytable;
pub mod knob;
pub mod ledmap;
pub mod ledsvc;
pub mod modes;
pub mod mouse;
pub mod noisefloor;
pub mod plover;
pub mod power;
pub mod profile;
pub mod protocol;
pub mod protocol_keymap;
pub mod protocol_knob;
pub mod protocol_led;
pub mod rawgesture;
pub mod recovery;
pub mod refs;
pub mod rt;
pub mod scan;
pub mod service;
pub mod settings;
pub mod socd;
pub mod sof;
pub mod store;
pub mod stream;
pub mod strokecfg;
pub mod suspend;
pub mod switch;
pub mod timing;
pub mod usbfs;

/// USB identity. 0x1209 is pid.codes; 0x0001-0x0003 are pid.codes test PIDs (fine on one's own desk, not for
/// distribution). Get a real PID from pid.codes before sharing the firmware.
pub mod usb_ids {
    pub const VID: u16 = 0x1209;
    pub const PID_APP: u16 = 0x0001;
    pub const PID_BOOTLOADER: u16 = 0x0002;
    /// The wireless revision's 2.4 GHz dongle.
    pub const PID_RECEIVER: u16 = 0x0003;
    pub const MANUFACTURER: &str = "lykboard";
    pub const PRODUCT_APP: &str = "lykboard";
    pub const PRODUCT_BOOTLOADER: &str = "lykboard DFU";
    pub const PRODUCT_RECEIVER: &str = "lykboard receiver";
    /// USB interface numbers of the app, in the order the app registers them.
    pub const IF_KEYBOARD: u8 = 0;
    pub const IF_CONSUMER: u8 = 1;
    pub const IF_VENDOR: u8 = 2;
    pub const IF_DFU_RUNTIME: u8 = 3;
    /// Registered after the DFU runtime interface so the older numbers stay put.
    pub const IF_GAMEPAD: u8 = 4;
    pub const IF_STREAM: u8 = 5;
    pub const IF_MOUSE: u8 = 6;
    /// Plover HID (`plover`): the steno keys that are down.
    pub const IF_PLOVER: u8 = 7;
}
