//! The HID reports a link carries, and their wire form (`[kind][bytes]`).

use steno_common::gamepad::{GAMEPAD_REPORT_LEN, GamepadReport};
use steno_common::hid::{ConsumerReport, NKRO_REPORT_LEN, NkroReport};
use steno_common::mouse::{MOUSE_REPORT_LEN, MouseReport};

/// Report kinds on the wire; also the BLE report IDs (`ble`).
pub mod kind {
    pub const KEYBOARD: u8 = 1;
    pub const CONSUMER: u8 = 2;
    pub const MOUSE: u8 = 3;
    pub const GAMEPAD: u8 = 4;
}

/// The longest encoded report: a keyboard report and its kind.
pub const MAX_REPORT: usize = 1 + NKRO_REPORT_LEN;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Report {
    Keyboard(NkroReport),
    Consumer(ConsumerReport),
    Mouse(MouseReport),
    Gamepad(GamepadReport),
}

impl Report {
    /// Writes `[kind][bytes]` into `out`; returns the length. `out` must hold `MAX_REPORT`.
    pub fn encode(&self, out: &mut [u8]) -> usize {
        match self {
            Self::Keyboard(r) => put(out, kind::KEYBOARD, &r.0),
            Self::Consumer(r) => put(out, kind::CONSUMER, &r.0),
            Self::Mouse(r) => put(out, kind::MOUSE, &r.to_bytes()),
            Self::Gamepad(r) => put(out, kind::GAMEPAD, &r.to_bytes()),
        }
    }

    /// The inverse of `encode`; trailing bytes are ignored (the air frames are padded).
    pub fn decode(b: &[u8]) -> Option<Self> {
        let (&k, b) = b.split_first()?;
        Some(match k {
            kind::KEYBOARD => {
                let mut r = [0; NKRO_REPORT_LEN];
                r.copy_from_slice(b.get(..NKRO_REPORT_LEN)?);
                Self::Keyboard(NkroReport(r))
            }
            kind::CONSUMER => Self::Consumer(ConsumerReport([*b.first()?, *b.get(1)?])),
            kind::MOUSE => Self::Mouse(MouseReport::from_bytes(b.get(..MOUSE_REPORT_LEN)?)?),
            kind::GAMEPAD => {
                let g = b.get(..GAMEPAD_REPORT_LEN)?;
                let at = |i: usize| i16::from_le_bytes([g[i], g[i + 1]]);
                Self::Gamepad(GamepadReport {
                    buttons: u16::from_le_bytes([g[0], g[1]]),
                    x: at(2),
                    y: at(4),
                    rx: at(6),
                    ry: at(8),
                })
            }
            _ => return None,
        })
    }
}

/// One report of each kind with nothing down: for a receiver that does not know what its host still holds.
pub fn all_up() -> [Report; 4] {
    [
        Report::Keyboard(NkroReport::default()),
        Report::Consumer(ConsumerReport::default()),
        Report::Mouse(MouseReport::ZERO),
        Report::Gamepad(GamepadReport::ZERO),
    ]
}

fn put(out: &mut [u8], k: u8, b: &[u8]) -> usize {
    out[0] = k;
    out[1..=b.len()].copy_from_slice(b);
    1 + b.len()
}

/// Everything the keyboard is holding down, as the receiving side keeps it: what a lost link must release.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    keyboard: bool,
    consumer: bool,
    buttons: bool,
    stick: bool,
}

impl Held {
    pub fn note(&mut self, r: &Report) {
        match r {
            Report::Keyboard(r) => self.keyboard = r.0.iter().any(|&b| b != 0),
            Report::Consumer(r) => self.consumer = r.usage() != 0,
            Report::Mouse(r) => self.buttons = r.buttons != 0,
            Report::Gamepad(r) => self.stick = !r.is_neutral(),
        }
    }

    pub const fn any(&self) -> bool {
        self.keyboard || self.consumer || self.buttons || self.stick
    }

    /// The reports that let everything go, then forgets it.
    pub fn release(&mut self) -> impl Iterator<Item = Report> + use<> {
        let h = core::mem::take(self);
        [
            h.keyboard.then(|| Report::Keyboard(NkroReport::default())),
            h.consumer
                .then(|| Report::Consumer(ConsumerReport::default())),
            h.buttons.then_some(Report::Mouse(MouseReport::ZERO)),
            h.stick.then_some(Report::Gamepad(GamepadReport::ZERO)),
        ]
        .into_iter()
        .flatten()
    }
}
