//! Mouse keys: a mouse interface next to the keyboard, driven by keys.
//!
//! The keys are analog, so the pointer is too: how deep a movement key is pressed sets how fast the pointer goes
//! (`speed`). A light press is fine control, bottoming out is fast, with no acceleration timers and nothing that
//! depends on how long a key has been held.
//!
//! Report, `MOUSE_REPORT_LEN` bytes little endian: 5 button bits (+3 padding), X and Y as signed 16 bit relative
//! counts, vertical wheel and horizontal pan as signed 8 bit notches. Y is positive downward and the wheel is
//! positive away from the user, as on every mouse.
//!
//! Speeds are in counts per second. One scan is 1/`SCAN_HZ` s, so most scans move a fraction of a count; the
//! remainder is carried (`MouseKeys`), which makes slow speeds exact: 40 counts/s is one count every 200 scans, not
//! zero. A report is only worth sending when something moved or a button changed (`MouseReport::is_idle`). Costs
//! nothing while no mouse key is held: the keymap counts them and skips this module.

use crate::settings::{
    MOUSE_MAX_SPEED, MOUSE_MIN_SPEED, MOUSE_SPEED_START, MOUSE_WHEEL_MAX, MOUSE_WHEEL_MIN, SCAN_HZ,
    TRAVEL_FULL,
};

pub const MOUSE_REPORT_LEN: usize = 7;
pub const BUTTONS: u8 = 5;

/// Generic Desktop / Mouse: 5 buttons, X, Y (16 bit), wheel, AC pan (8 bit), all relative.
#[rustfmt::skip]
pub const MOUSE_REPORT_DESCRIPTOR: &[u8] = &[
    0x05, 0x01,       // Usage Page (Generic Desktop)
    0x09, 0x02,       // Usage (Mouse)
    0xA1, 0x01,       // Collection (Application)
    0x09, 0x01,       //   Usage (Pointer)
    0xA1, 0x00,       //   Collection (Physical)
    0x05, 0x09,       //     Usage Page (Button)
    0x19, 0x01,       //     Usage Minimum (Button 1)
    0x29, 0x05,       //     Usage Maximum (Button 5)
    0x15, 0x00,       //     Logical Minimum (0)
    0x25, 0x01,       //     Logical Maximum (1)
    0x75, 0x01,       //     Report Size (1)
    0x95, 0x05,       //     Report Count (5)
    0x81, 0x02,       //     Input (Data, Variable, Absolute): buttons
    0x75, 0x03,       //     Report Size (3)
    0x95, 0x01,       //     Report Count (1)
    0x81, 0x01,       //     Input (Constant): padding
    0x05, 0x01,       //     Usage Page (Generic Desktop)
    0x09, 0x30,       //     Usage (X)
    0x09, 0x31,       //     Usage (Y)
    0x16, 0x01, 0x80, //     Logical Minimum (-32767)
    0x26, 0xFF, 0x7F, //     Logical Maximum (32767)
    0x75, 0x10,       //     Report Size (16)
    0x95, 0x02,       //     Report Count (2)
    0x81, 0x06,       //     Input (Data, Variable, Relative): X, Y
    0x09, 0x38,       //     Usage (Wheel)
    0x15, 0x81,       //     Logical Minimum (-127)
    0x25, 0x7F,       //     Logical Maximum (127)
    0x75, 0x08,       //     Report Size (8)
    0x95, 0x01,       //     Report Count (1)
    0x81, 0x06,       //     Input (Data, Variable, Relative): wheel
    0x05, 0x0C,       //     Usage Page (Consumer)
    0x0A, 0x38, 0x02, //     Usage (AC Pan)
    0x95, 0x01,       //     Report Count (1)
    0x81, 0x06,       //     Input (Data, Variable, Relative): pan
    0xC0,             //   End Collection
    0xC0,             // End Collection
];

/// What a mouse key does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAction {
    Left,
    Right,
    Up,
    Down,
    WheelUp,
    WheelDown,
    PanLeft,
    PanRight,
    /// Button 1..=`BUTTONS` (1 left, 2 right, 3 middle, 4 back, 5 forward).
    Button(u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MouseReport {
    pub buttons: u8,
    pub dx: i16,
    pub dy: i16,
    pub wheel: i8,
    pub pan: i8,
}

impl MouseReport {
    pub const ZERO: Self = Self {
        buttons: 0,
        dx: 0,
        dy: 0,
        wheel: 0,
        pan: 0,
    };

    /// Nothing moves (the buttons may still be held).
    pub const fn is_still(&self) -> bool {
        self.dx == 0 && self.dy == 0 && self.wheel == 0 && self.pan == 0
    }

    pub fn to_bytes(&self) -> [u8; MOUSE_REPORT_LEN] {
        let mut b = [0u8; MOUSE_REPORT_LEN];
        b[0] = self.buttons;
        b[1..3].copy_from_slice(&self.dx.to_le_bytes());
        b[3..5].copy_from_slice(&self.dy.to_le_bytes());
        b[5] = self.wheel as u8;
        b[6] = self.pan as u8;
        b
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        let b = b.get(..MOUSE_REPORT_LEN)?;
        Some(Self {
            buttons: b[0],
            dx: i16::from_le_bytes([b[1], b[2]]),
            dy: i16::from_le_bytes([b[3], b[4]]),
            wheel: b[5] as i8,
            pan: b[6] as i8,
        })
    }
}

/// Speed for a key at scaled depth `depth`: `min` up to `MOUSE_SPEED_START`, then growing with the square of the
/// depth to `max` at the bottom.
pub const fn speed(depth: u16, min: u32, max: u32) -> u32 {
    let d = if depth > TRAVEL_FULL {
        TRAVEL_FULL
    } else {
        depth
    };
    if d <= MOUSE_SPEED_START {
        return min;
    }
    // t = how far into the range, Q16; the division is by a constant (a multiply on the board), the rest are
    // 32x32 -> 64 multiplies: no 64-bit division on a path that runs every scan while a mouse key is held.
    let range = (TRAVEL_FULL - MOUSE_SPEED_START) as u32;
    let t = ((d - MOUSE_SPEED_START) as u32 * 65536) / range;
    let t2 = (t as u64 * t as u64) >> 16;
    min + (((max - min) as u64 * t2) >> 16) as u32
}

/// What the held mouse keys ask for this scan: buttons and signed speeds (counts or notches per second).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MouseInput {
    pub buttons: u8,
    pub x: i32,
    pub y: i32,
    pub wheel: i32,
    pub pan: i32,
}

impl MouseInput {
    /// Adds one held key at scaled depth `depth`. Opposite keys subtract.
    pub const fn add(&mut self, action: MouseAction, depth: u16) {
        let v = speed(depth, MOUSE_MIN_SPEED, MOUSE_MAX_SPEED) as i32;
        let w = speed(depth, MOUSE_WHEEL_MIN, MOUSE_WHEEL_MAX) as i32;
        match action {
            MouseAction::Left => self.x -= v,
            MouseAction::Right => self.x += v,
            MouseAction::Up => self.y -= v,
            MouseAction::Down => self.y += v,
            MouseAction::WheelUp => self.wheel += w,
            MouseAction::WheelDown => self.wheel -= w,
            MouseAction::PanLeft => self.pan -= w,
            MouseAction::PanRight => self.pan += w,
            MouseAction::Button(n) => {
                if n >= 1 && n <= BUTTONS {
                    self.buttons |= 1 << (n - 1);
                }
            }
        }
    }
}

/// Carries the fractions of a count between scans.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MouseKeys {
    x: i32,
    y: i32,
    wheel: i32,
    pan: i32,
}

/// Whole counts out of an accumulator in units of 1/`SCAN_HZ` count; the remainder stays. A stopped axis forgets
/// its remainder, so a later nudge the other way starts from zero.
const fn take(acc: &mut i32, speed: i32, limit: i32) -> i32 {
    if speed == 0 {
        *acc = 0;
        return 0;
    }
    *acc += speed;
    let hz = SCAN_HZ as i32;
    if *acc > -hz && *acc < hz {
        return 0; // the common case: no division
    }
    let mut n = *acc / hz;
    if n > limit {
        n = limit;
    } else if n < -limit {
        n = -limit;
    }
    *acc -= n * hz;
    n
}

impl MouseKeys {
    pub const fn new() -> Self {
        Self {
            x: 0,
            y: 0,
            wheel: 0,
            pan: 0,
        }
    }

    /// One scan with these keys held.
    pub const fn step(&mut self, input: &MouseInput) -> MouseReport {
        MouseReport {
            buttons: input.buttons,
            dx: take(&mut self.x, input.x, 32767) as i16,
            dy: take(&mut self.y, input.y, 32767) as i16,
            wheel: take(&mut self.wheel, input.wheel, 127) as i8,
            pan: take(&mut self.pan, input.pan, 127) as i8,
        }
    }

    /// One scan that stands for `scans` of the `SCAN_HZ` ones (the board scans slower on battery).
    pub const fn step_for(&mut self, input: &MouseInput, scans: i32) -> MouseReport {
        let scaled = MouseInput {
            buttons: input.buttons,
            x: input.x * scans,
            y: input.y * scans,
            wheel: input.wheel * scans,
            pan: input.pan * scans,
        };
        self.step(&scaled)
    }

    /// No mouse key is held: forget the remainders.
    pub const fn reset(&mut self) {
        *self = Self::new();
    }
}

const _: () = {
    assert!(MOUSE_MIN_SPEED <= MOUSE_MAX_SPEED && MOUSE_WHEEL_MIN <= MOUSE_WHEEL_MAX);
    assert!(MOUSE_SPEED_START < TRAVEL_FULL);
    // two keys of one axis at full speed fit the accumulator and one scan's report
    assert!(MOUSE_MAX_SPEED <= 1_000_000);
};

#[cfg(test)]
mod tests {
    use super::*;

    fn held(keys: &[(MouseAction, u16)]) -> MouseInput {
        let mut i = MouseInput::default();
        for &(a, d) in keys {
            i.add(a, d);
        }
        i
    }

    /// Runs `scans` scans and sums what was reported.
    fn run(m: &mut MouseKeys, input: &MouseInput, scans: u32) -> (i32, i32, i32, i32) {
        let mut sum = (0, 0, 0, 0);
        for _ in 0..scans {
            let r = m.step(input);
            sum.0 += i32::from(r.dx);
            sum.1 += i32::from(r.dy);
            sum.2 += i32::from(r.wheel);
            sum.3 += i32::from(r.pan);
        }
        sum
    }

    #[test]
    fn descriptor_and_report_agree() {
        assert_eq!(MOUSE_REPORT_DESCRIPTOR.len(), 73);
        assert_eq!(
            &MOUSE_REPORT_DESCRIPTOR[MOUSE_REPORT_DESCRIPTOR.len() - 2..],
            &[0xC0, 0xC0]
        );
        // 5 + 3 bits, 2 x 16, 2 x 8
        assert_eq!(MOUSE_REPORT_LEN * 8, 8 + 32 + 16);
        let r = MouseReport {
            buttons: 0b10101,
            dx: -300,
            dy: 32767,
            wheel: -1,
            pan: 127,
        };
        assert_eq!(MouseReport::from_bytes(&r.to_bytes()), Some(r));
        assert_eq!(MouseReport::from_bytes(&[0; 6]), None);
        assert!(MouseReport::ZERO.is_still());
    }

    #[test]
    fn speed_grows_with_depth() {
        assert_eq!(speed(0, 40, 2400), 40);
        assert_eq!(speed(MOUSE_SPEED_START, 40, 2400), 40);
        assert_eq!(speed(TRAVEL_FULL, 40, 2400), 2400);
        assert_eq!(speed(5000, 40, 2400), 2400);
        let mut last = 0;
        for d in 0..=TRAVEL_FULL {
            let s = speed(d, 40, 2400);
            assert!(s >= last);
            last = s;
        }
        // half way through the range is a quarter of the way up: fine control near the top
        let mid = speed(u16::midpoint(MOUSE_SPEED_START, TRAVEL_FULL), 0, 2400);
        assert_eq!(mid, 600);
    }

    #[test]
    fn one_second_at_a_speed_moves_that_many_counts() {
        let mut m = MouseKeys::new();
        let slow = held(&[(MouseAction::Right, 0)]);
        assert_eq!(run(&mut m, &slow, SCAN_HZ).0, MOUSE_MIN_SPEED as i32);
        let fast = held(&[(MouseAction::Up, TRAVEL_FULL)]);
        assert_eq!(run(&mut m, &fast, SCAN_HZ).1, -(MOUSE_MAX_SPEED as i32));
        let wheel = held(&[
            (MouseAction::WheelDown, TRAVEL_FULL),
            (MouseAction::PanRight, 0),
        ]);
        let s = run(&mut m, &wheel, SCAN_HZ);
        assert_eq!(
            (s.2, s.3),
            (-(MOUSE_WHEEL_MAX as i32), MOUSE_WHEEL_MIN as i32)
        );
    }

    #[test]
    fn slow_speeds_are_spread_evenly() {
        let mut m = MouseKeys::new();
        let slow = held(&[(MouseAction::Right, 0)]);
        let gap = SCAN_HZ / MOUSE_MIN_SPEED;
        let mut since = 0;
        let mut moves = 0;
        for _ in 0..SCAN_HZ {
            since += 1;
            let r = m.step(&slow);
            assert!(r.dx == 0 || r.dx == 1);
            if r.dx == 1 {
                assert_eq!(since, gap);
                since = 0;
                moves += 1;
            }
        }
        assert_eq!(moves, MOUSE_MIN_SPEED);
    }

    #[test]
    fn opposite_keys_cancel_and_buttons_combine() {
        let i = held(&[
            (MouseAction::Left, 700),
            (MouseAction::Right, 700),
            (MouseAction::Button(1), 500),
            (MouseAction::Button(5), 500),
            (MouseAction::Button(9), 500),
        ]);
        assert_eq!(i.x, 0);
        assert_eq!(i.buttons, 0b10001);
        let mut m = MouseKeys::new();
        let r = m.step(&i);
        assert!(r.is_still());
        assert_eq!(r.buttons, 0b10001);
    }

    #[test]
    fn a_stopped_axis_forgets_its_remainder() {
        let mut m = MouseKeys::new();
        let right = held(&[(MouseAction::Right, 0)]);
        run(&mut m, &right, SCAN_HZ / MOUSE_MIN_SPEED - 1); // one scan short of a count
        m.step(&MouseInput::default());
        let left = held(&[(MouseAction::Left, 0)]);
        // a full gap again before the first count the other way
        assert_eq!(run(&mut m, &left, SCAN_HZ / MOUSE_MIN_SPEED - 1).0, 0);
        assert_eq!(m.step(&left).dx, -1);
    }
}
