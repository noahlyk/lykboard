//! What the bootloader tells `dfu-util` about itself, and when it restarts after a download.
//!
//! The device must be `MANIFESTATION_TOLERANT`: otherwise embassy-usb answers the GETSTATUS that follows the last
//! block by resetting the chip before the answer is sent, and `dfu-util` exits 74 after a download that worked.
//! Tolerant, it answers dfuIDLE; the bootloader then restarts on its own timer (`tests/dfu.rs`).

/// `bmAttributes`: `WILL_DETACH` (bit 3), `MANIFESTATION_TOLERANT` (bit 2), `CAN_DOWNLOAD` (bit 0).
pub const ATTRIBUTES: u8 = 0b1101;
/// After the image is written and checked: time for `dfu-util` to ask for the status (it does so at once) before
/// the board leaves the bus.
pub const RESET_AFTER_MS: u64 = 100;
