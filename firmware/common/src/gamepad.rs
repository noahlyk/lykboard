//! Gamepad interface: a standard two-stick pad the board shows next to the keyboard, so a game can read W A S D as
//! an analog left stick (`extras::WasdMode::Analog`).
//!
//! The interface is always enumerated; in digital mode it sends one all-zero report and then nothing. No report ID
//! (one report per interface), so the descriptor and the report are the same bytes on every host.
//!
//! Report, 10 bytes little endian: 16 button bits, then X, Y, Rx, Ry as signed 16 bit (-32767 ..= 32767). The board
//! drives X and Y (left stick) only; Rx and Ry stay 0, the buttons stay 0. Stick Y follows the usual pad convention:
//! up (W) is negative, down (S) is positive, as the Linux `ABS_Y` of every pad.

use crate::settings::TRAVEL_FULL;

/// Report length in bytes.
pub const GAMEPAD_REPORT_LEN: usize = 10;
/// Largest stick deflection (the descriptor's logical maximum; the minimum is its negative).
pub const AXIS_MAX: i16 = 32767;

/// Generic Desktop / Game Pad, 16 buttons, four 16-bit axes.
#[rustfmt::skip]
pub const GAMEPAD_REPORT_DESCRIPTOR: &[u8] = &[
    0x05, 0x01,       // Usage Page (Generic Desktop)
    0x09, 0x05,       // Usage (Game Pad)
    0xA1, 0x01,       // Collection (Application)
    0x05, 0x09,       //   Usage Page (Button)
    0x19, 0x01,       //   Usage Minimum (Button 1)
    0x29, 0x10,       //   Usage Maximum (Button 16)
    0x15, 0x00,       //   Logical Minimum (0)
    0x25, 0x01,       //   Logical Maximum (1)
    0x75, 0x01,       //   Report Size (1)
    0x95, 0x10,       //   Report Count (16)
    0x81, 0x02,       //   Input (Data, Variable, Absolute): buttons
    0x05, 0x01,       //   Usage Page (Generic Desktop)
    0x09, 0x30,       //   Usage (X)
    0x09, 0x31,       //   Usage (Y)
    0x09, 0x33,       //   Usage (Rx)
    0x09, 0x34,       //   Usage (Ry)
    0x16, 0x01, 0x80, //   Logical Minimum (-32767)
    0x26, 0xFF, 0x7F, //   Logical Maximum (32767)
    0x75, 0x10,       //   Report Size (16)
    0x95, 0x04,       //   Report Count (4)
    0x81, 0x02,       //   Input (Data, Variable, Absolute): sticks
    0xC0,             // End Collection
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GamepadReport {
    pub buttons: u16,
    pub x: i16,
    pub y: i16,
    pub rx: i16,
    pub ry: i16,
}

impl GamepadReport {
    pub const ZERO: Self = Self {
        buttons: 0,
        x: 0,
        y: 0,
        rx: 0,
        ry: 0,
    };

    pub const fn is_neutral(&self) -> bool {
        self.buttons == 0 && self.x == 0 && self.y == 0 && self.rx == 0 && self.ry == 0
    }

    pub fn to_bytes(&self) -> [u8; GAMEPAD_REPORT_LEN] {
        let mut b = [0u8; GAMEPAD_REPORT_LEN];
        b[0..2].copy_from_slice(&self.buttons.to_le_bytes());
        b[2..4].copy_from_slice(&self.x.to_le_bytes());
        b[4..6].copy_from_slice(&self.y.to_le_bytes());
        b[6..8].copy_from_slice(&self.rx.to_le_bytes());
        b[8..10].copy_from_slice(&self.ry.to_le_bytes());
        b
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        let b = b.get(..GAMEPAD_REPORT_LEN)?;
        let i16_at = |o: usize| i16::from_le_bytes([b[o], b[o + 1]]);
        Some(Self {
            buttons: u16::from_le_bytes([b[0], b[1]]),
            x: i16_at(2),
            y: i16_at(4),
            rx: i16_at(6),
            ry: i16_at(8),
        })
    }
}

/// Left stick from the four scaled depths (0..=`TRAVEL_FULL`, rapid trigger dead zones already removed):
/// X = right - left, Y = down - up.
///
/// A diagonal would be the corner of a square (1.41 times a full push) on its own; a real stick is a disc, so the
/// vector is pulled back to full deflection when it is longer than that. One integer square root, only in analog
/// mode.
pub fn left_stick(up: u16, left: u16, down: u16, right: u16) -> (i16, i16) {
    let axis = |neg: u16, pos: u16| {
        let d = i32::from(pos.min(TRAVEL_FULL)) - i32::from(neg.min(TRAVEL_FULL));
        d * i32::from(AXIS_MAX) / i32::from(TRAVEL_FULL)
    };
    let (x, y) = (axis(left, right), axis(up, down));
    // 32-bit throughout: |x|, |y| <= 32767, so x^2 + y^2 < 2^32 and x * max < 2^31. The board divides 32-bit
    // numbers in hardware; a 64-bit division would be a library call on every scan of a diagonal.
    let max = i32::from(AXIS_MAX);
    let len2 = x.unsigned_abs() * x.unsigned_abs() + y.unsigned_abs() * y.unsigned_abs();
    if len2 > (max * max) as u32 {
        let len = (len2.isqrt() + 1) as i32; // rounded up, so the result never pokes out of the disc
        return ((x * max / len) as i16, (y * max / len) as i16);
    }
    (x as i16, y as i16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptor_is_well_formed() {
        // Collections balance and the report is as long as the descriptor says: 16 bits + 4 x 16 bits.
        assert_eq!(GAMEPAD_REPORT_DESCRIPTOR.len(), 45);
        assert_eq!(GAMEPAD_REPORT_DESCRIPTOR.last(), Some(&0xC0));
        assert_eq!(GAMEPAD_REPORT_LEN, 2 + 4 * 2);
    }

    #[test]
    fn report_round_trips() {
        let r = GamepadReport {
            buttons: 0x8001,
            x: -32767,
            y: 32767,
            rx: 1,
            ry: -2,
        };
        assert_eq!(GamepadReport::from_bytes(&r.to_bytes()), Some(r));
        assert_eq!(GamepadReport::from_bytes(&[0; 9]), None);
        assert!(GamepadReport::ZERO.is_neutral());
        assert!(!r.is_neutral());
    }

    #[test]
    fn single_keys_are_proportional() {
        assert_eq!(left_stick(0, 0, 0, 0), (0, 0));
        assert_eq!(left_stick(0, 0, 0, 1000), (32767, 0));
        assert_eq!(left_stick(0, 1000, 0, 0), (-32767, 0));
        assert_eq!(left_stick(1000, 0, 0, 0), (0, -32767)); // W: up is negative
        assert_eq!(left_stick(0, 0, 1000, 0), (0, 32767));
        let (x, _) = left_stick(0, 0, 0, 500);
        assert!((i32::from(x) - 16383).abs() <= 1);
    }

    #[test]
    fn opposite_keys_cancel_and_partial_overlap_subtracts() {
        assert_eq!(left_stick(0, 700, 0, 700), (0, 0));
        let (x, _) = left_stick(0, 200, 0, 700);
        assert!((i32::from(x) - 16383).abs() <= 1, "700 - 200 = 500");
    }

    #[test]
    fn diagonal_stays_inside_the_disc() {
        let (x, y) = left_stick(1000, 0, 0, 1000); // W + D
        assert!(x > 0 && y < 0 && x == -y);
        let len2 = i64::from(x).pow(2) + i64::from(y).pow(2);
        assert!(len2 <= i64::from(AXIS_MAX).pow(2));
        // about 0.707 of full on each axis
        assert!((i32::from(x) - 23170).abs() <= 2, "x = {x}");
    }

    #[test]
    fn depths_beyond_travel_are_clamped() {
        assert_eq!(left_stick(0, 0, 0, 5000), (32767, 0));
    }
}
