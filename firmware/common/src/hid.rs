//! HID usages, report descriptors and report builders (NKRO bitmap, 6KRO boot report, consumer control).

/// Keyboard/keypad page (0x07) usages used by the keymap. Source: USB HID Usage Tables 1.5, section 10.
pub mod key {
    pub const ERROR_ROLLOVER: u8 = 0x01;
    pub const A: u8 = 0x04;
    pub const B: u8 = 0x05;
    pub const C: u8 = 0x06;
    pub const D: u8 = 0x07;
    pub const E: u8 = 0x08;
    pub const F: u8 = 0x09;
    pub const G: u8 = 0x0A;
    pub const H: u8 = 0x0B;
    pub const I: u8 = 0x0C;
    pub const J: u8 = 0x0D;
    pub const K: u8 = 0x0E;
    pub const L: u8 = 0x0F;
    pub const M: u8 = 0x10;
    pub const N: u8 = 0x11;
    pub const O: u8 = 0x12;
    pub const P: u8 = 0x13;
    pub const Q: u8 = 0x14;
    pub const R: u8 = 0x15;
    pub const S: u8 = 0x16;
    pub const T: u8 = 0x17;
    pub const U: u8 = 0x18;
    pub const V: u8 = 0x19;
    pub const W: u8 = 0x1A;
    pub const X: u8 = 0x1B;
    pub const Y: u8 = 0x1C;
    pub const Z: u8 = 0x1D;
    pub const N1: u8 = 0x1E;
    pub const N2: u8 = 0x1F;
    pub const N3: u8 = 0x20;
    pub const N4: u8 = 0x21;
    pub const N5: u8 = 0x22;
    pub const N6: u8 = 0x23;
    pub const N7: u8 = 0x24;
    pub const N8: u8 = 0x25;
    pub const N9: u8 = 0x26;
    pub const N0: u8 = 0x27;
    pub const ENTER: u8 = 0x28;
    pub const ESC: u8 = 0x29;
    pub const BACKSPACE: u8 = 0x2A;
    pub const TAB: u8 = 0x2B;
    pub const SPACE: u8 = 0x2C;
    pub const MINUS: u8 = 0x2D;
    pub const EQUAL: u8 = 0x2E;
    pub const LBRACKET: u8 = 0x2F;
    pub const RBRACKET: u8 = 0x30;
    pub const BACKSLASH: u8 = 0x31;
    pub const SEMICOLON: u8 = 0x33;
    pub const QUOTE: u8 = 0x34;
    pub const GRAVE: u8 = 0x35;
    pub const COMMA: u8 = 0x36;
    pub const DOT: u8 = 0x37;
    pub const SLASH: u8 = 0x38;
    pub const CAPS_LOCK: u8 = 0x39;
    pub const F1: u8 = 0x3A;
    pub const F2: u8 = 0x3B;
    pub const F3: u8 = 0x3C;
    pub const F4: u8 = 0x3D;
    pub const F5: u8 = 0x3E;
    pub const F6: u8 = 0x3F;
    pub const F7: u8 = 0x40;
    pub const F8: u8 = 0x41;
    pub const F9: u8 = 0x42;
    pub const F10: u8 = 0x43;
    pub const F11: u8 = 0x44;
    pub const F12: u8 = 0x45;
    pub const PRINT_SCREEN: u8 = 0x46;
    pub const SCROLL_LOCK: u8 = 0x47;
    pub const PAUSE: u8 = 0x48;
    pub const INSERT: u8 = 0x49;
    pub const HOME: u8 = 0x4A;
    pub const PAGE_UP: u8 = 0x4B;
    pub const DELETE: u8 = 0x4C;
    pub const END: u8 = 0x4D;
    pub const PAGE_DOWN: u8 = 0x4E;
    pub const RIGHT: u8 = 0x4F;
    pub const LEFT: u8 = 0x50;
    pub const DOWN: u8 = 0x51;
    pub const UP: u8 = 0x52;
    pub const NUM_LOCK: u8 = 0x53;
    pub const APPLICATION: u8 = 0x65;
    pub const F13: u8 = 0x68;
    pub const F14: u8 = 0x69;
    pub const F15: u8 = 0x6A;
    pub const F16: u8 = 0x6B;
    pub const F17: u8 = 0x6C;
    pub const F18: u8 = 0x6D;
    pub const F19: u8 = 0x6E;
    pub const F20: u8 = 0x6F;
    pub const F21: u8 = 0x70;
    pub const F22: u8 = 0x71;
    pub const F23: u8 = 0x72;
    pub const F24: u8 = 0x73;
    pub const LCTRL: u8 = 0xE0;
    pub const LSHIFT: u8 = 0xE1;
    pub const LALT: u8 = 0xE2;
    pub const LGUI: u8 = 0xE3;
    pub const RCTRL: u8 = 0xE4;
    pub const RSHIFT: u8 = 0xE5;
    pub const RALT: u8 = 0xE6;
    pub const RGUI: u8 = 0xE7;

    pub const fn is_modifier(usage: u8) -> bool {
        usage >= LCTRL && usage <= RGUI
    }
}

/// Consumer page (0x0C) usages. Source: USB HID Usage Tables 1.5, section 15.
pub mod consumer {
    pub const BRIGHTNESS_UP: u16 = 0x006F;
    pub const BRIGHTNESS_DOWN: u16 = 0x0070;
    pub const NEXT_TRACK: u16 = 0x00B5;
    pub const PREV_TRACK: u16 = 0x00B6;
    pub const PLAY_PAUSE: u16 = 0x00CD;
    pub const MUTE: u16 = 0x00E2;
    pub const VOLUME_UP: u16 = 0x00E9;
    pub const VOLUME_DOWN: u16 = 0x00EA;
    pub const AL_EMAIL: u16 = 0x018A;
    pub const AL_CALCULATOR: u16 = 0x0192;
    pub const AL_FILE_BROWSER: u16 = 0x0194; // "AL Local Machine Browser"
    pub const AL_LOCK: u16 = 0x019E; // "AL Terminal Lock/Screensaver"
    pub const AC_HOME: u16 = 0x0223; // browser home
    // Transport keys with no other way to type them.
    pub const RECORD: u16 = 0x00B2;
    pub const FAST_FORWARD: u16 = 0x00B3;
    pub const REWIND: u16 = 0x00B4;
    pub const STOP: u16 = 0x00B7;
    pub const EJECT: u16 = 0x00B8;
    // Application launch usage (Linux: KEY_TASKMANAGER).
    pub const AL_TASK_MANAGER: u16 = 0x018F; // "AL Task/Project Manager"
    // Browser (application control) usages.
    pub const AC_SEARCH: u16 = 0x0221;
    pub const AC_BACK: u16 = 0x0224;
    pub const AC_FORWARD: u16 = 0x0225;
    pub const AC_REFRESH: u16 = 0x0227;
    pub const AC_ZOOM_IN: u16 = 0x022D;
    pub const AC_ZOOM_OUT: u16 = 0x022E;
}

/// Bytes in the NKRO input report: one modifier byte plus a bitmap of usages 0x00..=0xDF.
pub const NKRO_BITMAP_BYTES: usize = 28;
pub const NKRO_REPORT_LEN: usize = 1 + NKRO_BITMAP_BYTES;
/// Highest usage the NKRO bitmap can carry.
pub const NKRO_MAX_USAGE: u8 = (NKRO_BITMAP_BYTES * 8 - 1) as u8;
pub const BOOT_REPORT_LEN: usize = 8;
pub const CONSUMER_REPORT_LEN: usize = 2;
/// Vendor (calibration) interface report size, both directions.
pub const VENDOR_REPORT_LEN: usize = 64;

/// Keyboard interface, report protocol: modifier bits, LED output report, 224-bit key bitmap.
///
/// No report ID, so the interface can also run the boot protocol (it is declared with the boot subclass; after
/// SET_PROTOCOL(boot) the host expects a `BootReport`, see `NkroReport::to_boot`).
#[rustfmt::skip]
pub const NKRO_REPORT_DESCRIPTOR: &[u8] = &[
    0x05, 0x01,       // Usage Page (Generic Desktop)
    0x09, 0x06,       // Usage (Keyboard)
    0xA1, 0x01,       // Collection (Application)
    0x05, 0x07,       //   Usage Page (Keyboard/Keypad)
    0x19, 0xE0,       //   Usage Minimum (Left Control)
    0x29, 0xE7,       //   Usage Maximum (Right GUI)
    0x15, 0x00,       //   Logical Minimum (0)
    0x25, 0x01,       //   Logical Maximum (1)
    0x75, 0x01,       //   Report Size (1)
    0x95, 0x08,       //   Report Count (8)
    0x81, 0x02,       //   Input (Data, Variable, Absolute): modifiers
    0x05, 0x08,       //   Usage Page (LEDs)
    0x19, 0x01,       //   Usage Minimum (Num Lock)
    0x29, 0x05,       //   Usage Maximum (Kana)
    0x95, 0x05,       //   Report Count (5)
    0x75, 0x01,       //   Report Size (1)
    0x91, 0x02,       //   Output (Data, Variable, Absolute): LEDs (accepted, unused: the board has none)
    0x95, 0x01,       //   Report Count (1)
    0x75, 0x03,       //   Report Size (3)
    0x91, 0x01,       //   Output (Constant): padding
    0x05, 0x07,       //   Usage Page (Keyboard/Keypad)
    0x19, 0x00,       //   Usage Minimum (0)
    0x29, NKRO_MAX_USAGE, // Usage Maximum (0xDF)
    0x15, 0x00,       //   Logical Minimum (0)
    0x25, 0x01,       //   Logical Maximum (1)
    0x75, 0x01,       //   Report Size (1)
    0x95, (NKRO_BITMAP_BYTES * 8) as u8, // Report Count (224)
    0x81, 0x02,       //   Input (Data, Variable, Absolute): key bitmap
    0xC0,             // End Collection
];

/// Consumer control interface: one 16-bit usage (array).
#[rustfmt::skip]
pub const CONSUMER_REPORT_DESCRIPTOR: &[u8] = &[
    0x05, 0x0C,       // Usage Page (Consumer)
    0x09, 0x01,       // Usage (Consumer Control)
    0xA1, 0x01,       // Collection (Application)
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x03, //   Logical Maximum (0x3FF)
    0x19, 0x00,       //   Usage Minimum (0)
    0x2A, 0xFF, 0x03, //   Usage Maximum (0x3FF)
    0x75, 0x10,       //   Report Size (16)
    0x95, 0x01,       //   Report Count (1)
    0x81, 0x00,       //   Input (Data, Array, Absolute)
    0xC0,             // End Collection
];

/// Vendor interface for the calibration tool: 64-byte input and output reports, usage page 0xFF00.
#[rustfmt::skip]
pub const VENDOR_REPORT_DESCRIPTOR: &[u8] = &[
    0x06, 0x00, 0xFF, // Usage Page (Vendor Defined 0xFF00)
    0x09, 0x01,       // Usage (1)
    0xA1, 0x01,       // Collection (Application)
    0x09, 0x02,       //   Usage (2)
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x00, //   Logical Maximum (255)
    0x75, 0x08,       //   Report Size (8)
    0x95, VENDOR_REPORT_LEN as u8, // Report Count (64)
    0x81, 0x02,       //   Input (Data, Variable, Absolute)
    0x09, 0x03,       //   Usage (3)
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x00, //   Logical Maximum (255)
    0x75, 0x08,       //   Report Size (8)
    0x95, VENDOR_REPORT_LEN as u8, // Report Count (64)
    0x91, 0x02,       //   Output (Data, Variable, Absolute)
    0xC0,             // End Collection
];

/// NKRO report: byte 0 modifiers (bit n = usage 0xE0 + n), bytes 1.. bitmap (bit u = usage u).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NkroReport(pub [u8; NKRO_REPORT_LEN]);

impl Default for NkroReport {
    fn default() -> Self {
        Self([0; NKRO_REPORT_LEN])
    }
}

impl NkroReport {
    /// Sets a keyboard-page usage. Returns false if the usage cannot be represented (reserved 0x00-0x03 or above
    /// `NKRO_MAX_USAGE` and not a modifier).
    pub fn set(&mut self, usage: u8) -> bool {
        if key::is_modifier(usage) {
            self.0[0] |= 1 << (usage - key::LCTRL);
            true
        } else if (key::A..=NKRO_MAX_USAGE).contains(&usage) {
            self.0[1 + (usage as usize >> 3)] |= 1 << (usage & 7);
            true
        } else {
            false
        }
    }

    /// Takes a usage out again.
    pub const fn clear(&mut self, usage: u8) {
        if key::is_modifier(usage) {
            self.0[0] &= !(1 << (usage - key::LCTRL));
        } else if usage <= NKRO_MAX_USAGE {
            self.0[1 + (usage as usize >> 3)] &= !(1 << (usage & 7));
        }
    }

    pub const fn contains(&self, usage: u8) -> bool {
        if key::is_modifier(usage) {
            self.0[0] & (1 << (usage - key::LCTRL)) != 0
        } else if usage <= NKRO_MAX_USAGE {
            self.0[1 + (usage as usize >> 3)] & (1 << (usage & 7)) != 0
        } else {
            false
        }
    }

    /// All usages set, modifiers first, then ascending.
    pub fn usages(&self) -> impl Iterator<Item = u8> + '_ {
        (key::LCTRL..=key::RGUI)
            .chain(0..=NKRO_MAX_USAGE)
            .filter(move |&u| self.contains(u))
    }

    /// Adds every usage set in `other` (the depth binds' taps go into the keyboard report this way).
    pub fn merge(&mut self, other: &Self) {
        for (a, b) in self.0.iter_mut().zip(&other.0) {
            *a |= b;
        }
    }

    pub const fn modifiers(&self) -> u8 {
        self.0[0]
    }

    /// The equivalent boot-protocol report: modifiers plus the first six non-modifier keys; seven or more keys give
    /// ErrorRollOver in all six slots (HID 1.11 appendix C).
    pub fn to_boot(&self) -> BootReport {
        let mut r = [0u8; BOOT_REPORT_LEN];
        r[0] = self.modifiers();
        for (n, u) in (key::A..=NKRO_MAX_USAGE)
            .filter(|&u| self.contains(u))
            .enumerate()
        {
            if n == 6 {
                r[2..].fill(key::ERROR_ROLLOVER);
                return BootReport(r);
            }
            r[2 + n] = u;
        }
        BootReport(r)
    }
}

/// Boot keyboard report: modifiers, reserved, six key slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct BootReport(pub [u8; BOOT_REPORT_LEN]);

/// Consumer report: one usage, little endian, 0 = none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ConsumerReport(pub [u8; CONSUMER_REPORT_LEN]);

impl ConsumerReport {
    pub const fn new(usage: u16) -> Self {
        Self(usage.to_le_bytes())
    }
    pub const fn usage(&self) -> u16 {
        u16::from_le_bytes(self.0)
    }
}
