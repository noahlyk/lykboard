//! BLE: when pairing is open, the HID report map and the report bytes behind each report ID (`report::kind`).
//!
//! The keyboard report is cut to 19 bytes (modifiers and usages 0x00-0x8F) so that it fits a notification at the
//! default ATT MTU of 23; every usage in the keymap is below that (tested). Consumer, mouse and gamepad are as on USB.

use steno_common::gamepad::GAMEPAD_REPORT_DESCRIPTOR;
use steno_common::hid::{CONSUMER_REPORT_DESCRIPTOR, NkroReport};
use steno_common::mouse::MOUSE_REPORT_DESCRIPTOR;

use crate::report::kind;
use crate::uart::LinkState;

/// Pairing stays open this long after the keyboard asked for it.
pub const PAIR_WINDOW_MS: u32 = 60_000;

/// The one way into pairing: the F723 asking (its keys, or a program after the gesture). Selecting Bluetooth with no
/// bonded host does not open it.
#[derive(Clone, Copy, Debug, Default)]
pub struct PairWindow(Option<u32>);

impl PairWindow {
    pub const fn open(&mut self, now: u32) {
        self.0 = Some(now);
    }

    pub const fn close(&mut self) {
        self.0 = None;
    }

    /// Milliseconds left, `None` when shut.
    pub fn left(&mut self, now: u32) -> Option<u32> {
        let left = PAIR_WINDOW_MS.checked_sub(now.wrapping_sub(self.0?));
        let left = left.filter(|&l| l > 0);
        if left.is_none() {
            self.0 = None;
        }
        left
    }
}

/// Whether to advertise, and what to call it.
pub const fn advertising(bonded: bool, window: Option<u32>) -> Option<LinkState> {
    if bonded {
        Some(LinkState::Searching)
    } else if window.is_some() {
        Some(LinkState::Pairing)
    } else {
        None
    }
}

pub const KEYBOARD_BITMAP: usize = 18;
pub const KEYBOARD_LEN: usize = 1 + KEYBOARD_BITMAP;

/// The keyboard collection (report ID 1) with the LED output report.
#[rustfmt::skip]
const KEYBOARD: &[u8] = &[
    0x05, 0x01, 0x09, 0x06, 0xA1, 0x01,
    0x85, kind::KEYBOARD,
    0x05, 0x07, 0x19, 0xE0, 0x29, 0xE7, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x08, 0x81, 0x02,
    0x05, 0x08, 0x19, 0x01, 0x29, 0x05, 0x95, 0x05, 0x75, 0x01, 0x91, 0x02, 0x95, 0x01, 0x75, 0x03, 0x91, 0x01,
    0x05, 0x07, 0x19, 0x00, 0x29, (KEYBOARD_BITMAP * 8 - 1) as u8, 0x15, 0x00, 0x25, 0x01,
    0x75, 0x01, 0x95, (KEYBOARD_BITMAP * 8) as u8, 0x81, 0x02,
    0xC0,
];

/// `descriptor` (usage page, usage, collection application, ...) with `85 id` put after the collection opens.
const fn with_id<const N: usize>(
    out: &mut [u8; N],
    mut at: usize,
    descriptor: &[u8],
    id: u8,
) -> usize {
    let mut i = 0;
    while i < descriptor.len() {
        out[at] = descriptor[i];
        at += 1;
        // the first collection is the 6th byte: A1 01
        if i == 5 {
            out[at] = 0x85;
            out[at + 1] = id;
            at += 2;
        }
        i += 1;
    }
    at
}

pub const REPORT_MAP_LEN: usize = KEYBOARD.len()
    + CONSUMER_REPORT_DESCRIPTOR.len()
    + MOUSE_REPORT_DESCRIPTOR.len()
    + GAMEPAD_REPORT_DESCRIPTOR.len()
    + 6;

/// The whole HID report map.
pub const REPORT_MAP: [u8; REPORT_MAP_LEN] = {
    let mut out = [0; REPORT_MAP_LEN];
    let mut at = 0;
    while at < KEYBOARD.len() {
        out[at] = KEYBOARD[at];
        at += 1;
    }
    at = with_id(&mut out, at, CONSUMER_REPORT_DESCRIPTOR, kind::CONSUMER);
    at = with_id(&mut out, at, MOUSE_REPORT_DESCRIPTOR, kind::MOUSE);
    at = with_id(&mut out, at, GAMEPAD_REPORT_DESCRIPTOR, kind::GAMEPAD);
    assert!(at == REPORT_MAP_LEN);
    out
};

/// The BLE form of a keyboard report.
pub fn keyboard(r: &NkroReport) -> [u8; KEYBOARD_LEN] {
    let mut b = [0; KEYBOARD_LEN];
    b.copy_from_slice(&r.0[..KEYBOARD_LEN]);
    b
}
