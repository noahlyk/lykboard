//! Gamepad interface: a standard two-stick, two-trigger pad the board shows next to the keyboard.
//!
//! A game reads W A S D on it as an analog left stick or as the triggers (`extras::WasdMode::Analog`,
//! `extras::WasdMap`).
//!
//! The interface is always enumerated; in digital mode it sends one all-zero report and then nothing. No report ID
//! (one report per interface), so the descriptor and the report are the same bytes on every host.
//!
//! Report, 14 bytes little endian: 16 button bits, then X, Y, Rx, Ry as signed 16 bit (-32767 ..= 32767), then Z and
//! Rz as 0 ..= 32767. The board drives X and Y (left stick) and the triggers; Rx and Ry stay 0, the buttons stay 0.
//! Stick Y follows the usual pad convention: up (W) is negative, down (S) is positive, as the Linux `ABS_Y` of every
//! pad.
//!
//! The triggers are where an Xbox pad has them on Linux and in SDL: Z is the left trigger, Rz the right one (Linux
//! `hid-generic` makes them `ABS_Z` and `ABS_RZ`; with `ABS_RX`/`ABS_RY` present, SDL's automatic mapping of an
//! unknown pad takes `ABS_Z`/`ABS_RZ` as `lefttrigger`/`righttrigger`, "the de facto standard for Xbox 360 and
//! Playstation gamepads", and the Game Pad application gives the buttons `BTN_SOUTH` ... so SDL counts it as a
//! gamepad). At rest a trigger is 0, the logical minimum, which SDL reads as released. Windows DirectInput shows them
//! as the Z axis and the Z rotation. The new axes come after the old ones, so the first 10 bytes are the report as
//! it was (a receiver or a host that reads 10 bytes still gets the sticks).

use crate::settings::TRAVEL_FULL;

/// Report length in bytes.
pub const GAMEPAD_REPORT_LEN: usize = 14;
/// The report before the triggers (buttons and the four stick axes).
pub const GAMEPAD_REPORT_LEN_STICKS: usize = 10;
/// Largest stick deflection (the descriptor's logical maximum; the minimum is its negative).
pub const AXIS_MAX: i16 = 32767;
/// A trigger pulled all the way (the triggers' logical maximum; released is 0).
pub const TRIGGER_MAX: u16 = 32767;

/// Generic Desktop / Game Pad, 16 buttons, four 16-bit stick axes, two 16-bit triggers.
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
    0x09, 0x32,       //   Usage (Z): left trigger
    0x09, 0x35,       //   Usage (Rz): right trigger
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x7F, //   Logical Maximum (32767)
    0x75, 0x10,       //   Report Size (16)
    0x95, 0x02,       //   Report Count (2)
    0x81, 0x02,       //   Input (Data, Variable, Absolute): triggers
    0xC0,             // End Collection
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GamepadReport {
    pub buttons: u16,
    pub x: i16,
    pub y: i16,
    pub rx: i16,
    pub ry: i16,
    /// Left trigger (HID Z), 0 ..= `TRIGGER_MAX`.
    pub lt: u16,
    /// Right trigger (HID Rz), 0 ..= `TRIGGER_MAX`.
    pub rt: u16,
}

impl GamepadReport {
    pub const ZERO: Self = Self {
        buttons: 0,
        x: 0,
        y: 0,
        rx: 0,
        ry: 0,
        lt: 0,
        rt: 0,
    };

    pub const fn is_neutral(&self) -> bool {
        self.buttons == 0
            && self.x == 0
            && self.y == 0
            && self.rx == 0
            && self.ry == 0
            && self.lt == 0
            && self.rt == 0
    }

    pub fn to_bytes(&self) -> [u8; GAMEPAD_REPORT_LEN] {
        let mut b = [0u8; GAMEPAD_REPORT_LEN];
        b[0..2].copy_from_slice(&self.buttons.to_le_bytes());
        b[2..4].copy_from_slice(&self.x.to_le_bytes());
        b[4..6].copy_from_slice(&self.y.to_le_bytes());
        b[6..8].copy_from_slice(&self.rx.to_le_bytes());
        b[8..10].copy_from_slice(&self.ry.to_le_bytes());
        b[10..12].copy_from_slice(&self.lt.to_le_bytes());
        b[12..14].copy_from_slice(&self.rt.to_le_bytes());
        b
    }

    /// The whole report, or the 10 bytes of one from before the triggers (read with the triggers released).
    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        let s = b.get(..GAMEPAD_REPORT_LEN_STICKS)?;
        let i16_at = |o: usize| i16::from_le_bytes([s[o], s[o + 1]]);
        let trigger_at = |o: usize| {
            b.get(o..o + 2)
                .map_or(0, |v| u16::from_le_bytes([v[0], v[1]]))
        };
        Some(Self {
            buttons: u16::from_le_bytes([s[0], s[1]]),
            x: i16_at(2),
            y: i16_at(4),
            rx: i16_at(6),
            ry: i16_at(8),
            lt: trigger_at(10),
            rt: trigger_at(12),
        })
    }
}

/// A trigger from one scaled depth (0..=`TRAVEL_FULL`): the same straight line as one stick direction.
pub fn trigger(depth: u16) -> u16 {
    (u32::from(depth.min(TRAVEL_FULL)) * u32::from(TRIGGER_MAX) / u32::from(TRAVEL_FULL)) as u16
}

/// Left stick from the four scaled depths (0..=`TRAVEL_FULL`, dead zones removed): X = right - left, Y = down - up.
///
/// That is `stick::StickSocd::Classic`; the other rules make the axes with `stick::AxisState` and go through
/// `stick_from_axes`.
pub fn left_stick(up: u16, left: u16, down: u16, right: u16) -> (i16, i16) {
    let axis =
        |neg: u16, pos: u16| i32::from(pos.min(TRAVEL_FULL)) - i32::from(neg.min(TRAVEL_FULL));
    stick_from_axes(axis(left, right), axis(up, down))
}

/// Left stick from its two axes in thousandths of travel (-`TRAVEL_FULL`..=`TRAVEL_FULL`, clamped).
///
/// A diagonal would be the corner of a square (1.41 times a full push) on its own; a real stick is a disc, so the
/// vector is pulled back to full deflection when it is longer than that. One integer square root, only in analog
/// mode.
pub fn stick_from_axes(x: i32, y: i32) -> (i16, i16) {
    let full = i32::from(TRAVEL_FULL);
    let scale = |a: i32| a.clamp(-full, full) * i32::from(AXIS_MAX) / full;
    let (x, y) = (scale(x), scale(y));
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
        // Collections balance and the report is as long as the descriptor says: 16 bits + 4 x 16 bits + 2 x 16 bits.
        assert_eq!(GAMEPAD_REPORT_DESCRIPTOR.len(), 60);
        assert_eq!(GAMEPAD_REPORT_DESCRIPTOR.last(), Some(&0xC0));
        assert_eq!(GAMEPAD_REPORT_LEN, 2 + 4 * 2 + 2 * 2);
        // the old report is the head of the new one (the triggers were appended)
        assert_eq!(GAMEPAD_REPORT_LEN_STICKS, 10);
        let tail = &GAMEPAD_REPORT_DESCRIPTOR[44..59];
        assert_eq!(
            &tail[..4],
            &[0x09, 0x32, 0x09, 0x35],
            "Z then Rz: left trigger, right trigger"
        );
    }

    #[test]
    fn report_round_trips() {
        let r = GamepadReport {
            buttons: 0x8001,
            x: -32767,
            y: 32767,
            rx: 1,
            ry: -2,
            lt: 32767,
            rt: 3,
        };
        assert_eq!(GamepadReport::from_bytes(&r.to_bytes()), Some(r));
        assert_eq!(GamepadReport::from_bytes(&[0; 9]), None);
        // a 10-byte report from before the triggers: triggers released
        let old = GamepadReport::from_bytes(&r.to_bytes()[..10]).unwrap();
        assert_eq!((old.x, old.ry, old.lt, old.rt), (r.x, r.ry, 0, 0));
        assert!(
            !GamepadReport {
                rt: 1,
                ..GamepadReport::ZERO
            }
            .is_neutral()
        );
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
        assert_eq!(trigger(5000), TRIGGER_MAX);
    }

    #[test]
    fn axes_are_the_same_curve_as_the_depths() {
        assert_eq!(stick_from_axes(1000, 0), (32767, 0));
        assert_eq!(stick_from_axes(-1000, 0), (-32767, 0));
        assert_eq!(stick_from_axes(0, -5000), (0, -32767), "clamped");
        for d in [0u16, 1, 333, 500, 999, 1000] {
            assert_eq!(stick_from_axes(i32::from(d), 0), left_stick(0, 0, 0, d));
            assert_eq!(stick_from_axes(0, -i32::from(d)), left_stick(d, 0, 0, 0));
        }
        assert_eq!(stick_from_axes(1000, -1000), left_stick(1000, 0, 0, 1000));
    }

    #[test]
    fn trigger_is_the_stick_curve() {
        assert_eq!(trigger(0), 0);
        assert_eq!(trigger(1000), 32767);
        for d in [1, 250, 500, 999] {
            let (x, _) = left_stick(0, 0, 0, d);
            assert_eq!(i32::from(trigger(d)), i32::from(x), "depth {d}");
        }
    }
}
