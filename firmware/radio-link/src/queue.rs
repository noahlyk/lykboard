//! Reports waiting for a link that is slower than the scan (BLE: 7.5 to 15 ms an interval).
//!
//! - Keyboard and consumer reports keep their order, so a tap that began and ended while the link was busy still
//!   reaches the host. A report equal to the last one queued is dropped.
//! - Mouse motion adds up; the gamepad is a state, only the newest counts.
//! - A new connection gets the short history (a tap made while connecting arrives), then whatever is still down.
//! - When the link is gone for longer than `STALE_MS`, or the queue is full, the history collapses to the newest
//!   state: the host never gets seconds of old typing in one burst.

use steno_common::gamepad::GamepadReport;
use steno_common::hid::{ConsumerReport, NkroReport};
use steno_common::mouse::MouseReport;

use crate::report::Report;

/// Ordered keyboard and consumer states kept at most.
pub const DEPTH: usize = 32;
/// Queued states older than this are dropped (the newest state stays).
pub const STALE_MS: u32 = 1000;

#[derive(Clone, Copy, Debug)]
pub struct ReportQueue {
    ring: [(u32, Report); DEPTH],
    head: usize,
    len: usize,
    /// The newest keyboard and consumer states ever pushed.
    keyboard: NkroReport,
    consumer: ConsumerReport,
    mouse: Option<MouseReport>,
    gamepad: Option<GamepadReport>,
    /// The newest mouse buttons and gamepad state ever pushed.
    buttons: u8,
    pad: GamepadReport,
}

impl Default for ReportQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl ReportQueue {
    pub const fn new() -> Self {
        Self {
            ring: [(0, Report::Mouse(MouseReport::ZERO)); DEPTH],
            head: 0,
            len: 0,
            keyboard: NkroReport([0; steno_common::hid::NKRO_REPORT_LEN]),
            consumer: ConsumerReport::new(0),
            mouse: None,
            gamepad: None,
            buttons: 0,
            pad: GamepadReport::ZERO,
        }
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0 && self.mouse.is_none() && self.gamepad.is_none()
    }

    /// Not just a held state said again.
    pub fn is_news(&self, r: &Report) -> bool {
        match *r {
            Report::Keyboard(k) => k != self.keyboard,
            Report::Consumer(c) => c != self.consumer,
            Report::Mouse(m) => m.buttons != self.buttons || !m.is_still(),
            Report::Gamepad(g) => g != self.pad,
        }
    }

    pub fn push(&mut self, r: Report, now: u32) {
        match r {
            Report::Keyboard(k) => {
                if k != self.keyboard {
                    self.keyboard = k;
                    self.append(r, now);
                }
            }
            Report::Consumer(c) => {
                if c != self.consumer {
                    self.consumer = c;
                    self.append(r, now);
                }
            }
            Report::Mouse(m) => {
                self.buttons = m.buttons;
                let q = self.mouse.unwrap_or(MouseReport::ZERO);
                self.mouse = Some(MouseReport {
                    buttons: m.buttons,
                    dx: q.dx.saturating_add(m.dx),
                    dy: q.dy.saturating_add(m.dy),
                    wheel: q.wheel.saturating_add(m.wheel),
                    pan: q.pan.saturating_add(m.pan),
                });
            }
            Report::Gamepad(g) => {
                self.pad = g;
                self.gamepad = Some(g);
            }
        }
    }

    const fn append(&mut self, r: Report, now: u32) {
        if self.len == DEPTH {
            self.collapse(now);
            return;
        }
        self.ring[(self.head + self.len) % DEPTH] = (now, r);
        self.len += 1;
    }

    /// Forgets the history and queues the newest keyboard and consumer states.
    const fn collapse(&mut self, now: u32) {
        self.head = 0;
        self.ring[0] = (now, Report::Keyboard(self.keyboard));
        self.ring[1] = (now, Report::Consumer(self.consumer));
        self.len = 2;
    }

    /// The next report to send.
    pub fn pop(&mut self, now: u32) -> Option<Report> {
        if self.len > 0 && now.wrapping_sub(self.ring[self.head].0) > STALE_MS {
            self.collapse(now);
            self.mouse = None;
        }
        if self.len > 0 {
            let r = self.ring[self.head].1;
            self.head = (self.head + 1) % DEPTH;
            self.len -= 1;
            return Some(r);
        }
        if let Some(m) = self.mouse.take() {
            return Some(Report::Mouse(m));
        }
        self.gamepad.take().map(Report::Gamepad)
    }

    /// Drops the history: only what is down gets said.
    pub fn resync(&mut self, now: u32) {
        self.head = 0;
        self.len = 0;
        self.mouse = None;
        self.reconnect(now);
    }

    /// A new connection: the host knows nothing. The history stays (`pop` drops it when stale); a state that is not
    /// "all up" and not in it is queued behind.
    pub fn reconnect(&mut self, now: u32) {
        let queued = |keyboard: bool| {
            (0..self.len).any(|i| {
                matches!(
                    (self.ring[(self.head + i) % DEPTH].1, keyboard),
                    (Report::Keyboard(_), true) | (Report::Consumer(_), false)
                )
            })
        };
        let (keyboard, consumer) = (queued(true), queued(false));
        if !keyboard && self.keyboard != NkroReport::default() {
            self.append(Report::Keyboard(self.keyboard), now);
        }
        if !consumer && self.consumer.usage() != 0 {
            self.append(Report::Consumer(self.consumer), now);
        }
        if self.buttons != 0 && self.mouse.is_none() {
            self.mouse = Some(MouseReport {
                buttons: self.buttons,
                ..MouseReport::ZERO
            });
        }
        if !self.pad.is_neutral() {
            self.gamepad = Some(self.pad);
        }
    }

    /// Puts back a report `pop` gave that never arrived.
    pub fn requeue(&mut self, r: Report, now: u32) {
        match r {
            Report::Keyboard(_) | Report::Consumer(_) if self.len < DEPTH => {
                self.head = (self.head + DEPTH - 1) % DEPTH;
                self.ring[self.head] = (now, r);
                self.len += 1;
            }
            Report::Gamepad(g) => {
                self.gamepad.get_or_insert(g);
            }
            // a full queue has newer states; lost mouse motion stays lost
            _ => {}
        }
    }

    /// The newest keyboard state (the 2.4 GHz keepalive repeats it).
    pub const fn keyboard(&self) -> NkroReport {
        self.keyboard
    }
}
