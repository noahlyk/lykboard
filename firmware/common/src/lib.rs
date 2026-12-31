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
pub mod crack;
pub mod crash;
pub mod crc;
pub mod debug;
pub mod dfu;
pub mod diag;
pub mod dry;
pub mod early;
pub mod engine;
pub mod extras;
pub mod filter;
pub mod flash_layout;
pub mod fnlight;
pub mod frontend;
pub mod gamepad;
pub mod gametune;
pub mod health;
pub mod hid;
pub mod keymap;
pub mod keymaps;
pub mod keytable;
pub mod knob;
pub mod learn;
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
pub mod pvd;
pub mod rawgesture;
pub mod recovery;
pub mod refs;
pub mod rest;
pub mod rt;
pub mod rtauto;
pub mod sampler;
pub mod scan;
pub mod service;
pub mod settings;
pub mod socd;
pub mod sof;
pub mod stick;
pub mod store;
pub mod stream;
pub mod strokecfg;
pub mod suspend;
pub mod switch;
pub mod timing;
pub mod usbctl;
pub mod usbfs;
pub mod usbkbd;
pub mod usbpower;
pub mod vbus;
pub mod wasd;
pub mod wasd_meter;
pub mod winusb;

/// USB identity. 0x1209 is pid.codes; 0x0001-0x0003 are pid.codes test PIDs (fine on one's own desk, not for
/// distribution). Get a real PID from pid.codes before sharing the firmware.
pub mod usb_ids {
    pub const VID: u16 = 0x1209;
    pub const PID_APP: u16 = 0x0001;
    pub const PID_BOOTLOADER: u16 = 0x0002;
    /// The wireless revision's 2.4 GHz dongle.
    pub const PID_RECEIVER: u16 = 0x0003;
    pub const MANUFACTURER: &str = "lykboard";
    /// The product name every OS shows: the same for the app, the PoC image and the bootloader.
    pub const PRODUCT_APP: &str = "lykboard";
    pub const PRODUCT_BOOTLOADER: &str = "lykboard";
    /// The bootloader's DFU interface string (`dfu-util -l`), so the two modes stay tellable apart.
    ///
    /// The bootloader adds its version after a space (`lykboard bootloader 0.1.0+gabcdef0`): its only place to show it.
    pub const IF_NAME_BOOTLOADER: &str = "lykboard bootloader";
    /// USB serial number (app, PoC image and bootloader alike): `LYK-` and the chip's unique ID in hex.
    ///
    /// The STM32's 96-bit unique ID as 24 upper-case hex digits, bytes in memory order (RM0431 "Unique device ID register", 0x1FF0_7A10 on the F72x).
    /// Fixed in the chip, so one board keeps its serial across every firmware version and every board has its own;
    /// keymux keys its back-off and sync state by it (`docs/board-sync.md`). The firmware version is in `calib info`
    /// (vendor interface), not here.
    pub const SERIAL_PREFIX: &[u8; 4] = b"LYK-";
    pub const SERIAL_LEN: usize = SERIAL_PREFIX.len() + 24;

    /// The serial number of the chip with unique ID `uid` (ASCII).
    pub const fn serial(uid: [u8; 12]) -> [u8; SERIAL_LEN] {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let mut s = [0u8; SERIAL_LEN];
        let mut i = 0;
        while i < SERIAL_PREFIX.len() {
            s[i] = SERIAL_PREFIX[i];
            i += 1;
        }
        let mut b = 0;
        while b < uid.len() {
            s[SERIAL_PREFIX.len() + 2 * b] = HEX[(uid[b] >> 4) as usize];
            s[SERIAL_PREFIX.len() + 2 * b + 1] = HEX[(uid[b] & 0x0F) as usize];
            b += 1;
        }
        s
    }

    /// `serial` as text (always ASCII, so the fallback never shows).
    pub fn serial_str(s: &[u8; SERIAL_LEN]) -> &str {
        core::str::from_utf8(s).unwrap_or("LYK-")
    }
    /// bcdDevice, new for the Microsoft OS descriptors (`winusb`).
    ///
    /// Windows remembers per VID, PID and bcdDevice whether a device has Microsoft OS descriptors (registry `usbflags`) and does not ask again; builds without them were plugged into Windows at the old 0x0010.
    /// A new bcdDevice is a new device to Windows, which then reads the descriptors (`winusb`). Change these again
    /// if the MS OS descriptors ever change shape. Nothing on the host parses them.
    ///
    /// The app: 0x0111 since it has one configuration again (`usbpower`). At 0x0110 it had two, and Windows loaded no
    /// driver for it; the new number makes Windows look again from scratch.
    pub const RELEASE_APP: u16 = 0x0111;
    pub const RELEASE_POC: u16 = 0x0120;
    pub const RELEASE_BOOTLOADER: u16 = 0x0110;
    // Device interface GUIDs WinUSB registers for the DFU interfaces (`winusb`), one per mode, generated once with
    // `uuidgen` on 2026-12-22. Never change them: host software may look the board up by them.
    /// DFU runtime interface (app and PoC image, PID_APP).
    pub const GUID_DFU_RUNTIME: &str = "{FA0A45A7-ACB0-4DAD-9EE8-32E8D1E43715}";
    /// DFU mode interface (bootloader, PID_BOOTLOADER).
    pub const GUID_DFU_MODE: &str = "{DBFC941C-3E2B-41DD-8D1F-E2DB9A028BFB}";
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
