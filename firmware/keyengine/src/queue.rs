//! Ordered keyboard output on a state-based HID report.
//!
//! keymux writes key events one by one to a virtual keyboard. The board instead sends a report of which usages are
//! down, once per scan (125 us), so two events in the same scan would collapse into one report: a press and release
//! of the same usage would vanish, and two presses would reach the host in report-bit order, not in the order they
//! happened (a mod-tap resolved to `S` by a roll onto `A` must type "sa", but bit order gives "as").
//!
//! `OutQueue` keeps the events in order and shows them a *step* (one report) at a time. A step takes events in
//! order until one would break that order: a usage already changed in this step, a second non-modifier press when
//! either press was made up by the engine (real presses of one scan share a report, as they always have), or an
//! event that asks for a gap (the release of a tap). The first step is shown at once; each later one waits at least one scan,
//! a tap's release `tap_scans` scans. Modifiers and releases share a step with what follows them, which the host
//! handles in the right order (hosts process the modifier byte before the key array, as for `LSFT(KC_A)` in QMK).
//!
//! Usages are counted, so two sources holding the same modifier release it only when both let go.

use crate::buf::Buf;
use crate::is_modifier;

pub const QUEUE_LEN: usize = 32;
/// A tap stays down this many scans by default (8 x 125 us = 1 ms: one full-speed frame, eight high-speed ones).
pub const DEFAULT_TAP_SCANS: u8 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ev {
    usage: u8,
    down: bool,
    /// Scans to wait after the previous step before this event may be shown.
    gap: u8,
    /// Made up by the engine: no other key press may share its report.
    ordered: bool,
}

type Bits = [u32; 8];

const fn bit(m: &Bits, u: u8) -> bool {
    m[(u / 32) as usize] & (1 << (u % 32)) != 0
}

const fn set_bit(m: &mut Bits, u: u8, on: bool) {
    if on {
        m[(u / 32) as usize] |= 1 << (u % 32);
    } else {
        m[(u / 32) as usize] &= !(1 << (u % 32));
    }
}

#[derive(Clone, Debug)]
pub struct OutQueue {
    counts: [u8; 256],
    /// Usages down in what the host is shown.
    bits: Bits,
    pending: Buf<Ev, QUEUE_LEN>,
    /// Scans before the next step may start.
    wait: u8,
    tap_scans: u8,
    /// Usages changed in this scan's step, and those changed by engine-made events.
    touched: Bits,
    touched_ordered: Bits,
    /// A non-modifier went down in this scan's step ...
    key_pressed: bool,
    /// ... and one of those was made up by the engine.
    ordered_pressed: bool,
}

impl Default for OutQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl OutQueue {
    pub const fn new() -> Self {
        Self {
            counts: [0; 256],
            bits: [0; 8],
            pending: Buf::new(),
            wait: 0,
            tap_scans: DEFAULT_TAP_SCANS,
            touched: [0; 8],
            touched_ordered: [0; 8],
            key_pressed: false,
            ordered_pressed: false,
        }
    }

    pub const fn set_tap_scans(&mut self, n: u8) {
        self.tap_scans = if n == 0 { 1 } else { n };
    }

    /// Something is waiting to be shown.
    pub const fn busy(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Nothing waits to be shown, no step is being counted out and nothing was shown since the last `tick` (no marks
    /// of this scan's step to clear): a `tick` does nothing.
    pub fn settled(&self) -> bool {
        self.pending.is_empty()
            && self.wait == 0
            && !self.key_pressed
            && !self.ordered_pressed
            && self.touched == [0; 8]
            && self.touched_ordered == [0; 8]
    }

    /// Usage `u` is down in what the host is shown.
    pub const fn is_down(&self, u: u8) -> bool {
        bit(&self.bits, u)
    }

    /// Every usage down now, in usage order.
    ///
    /// Word by word and set bit by set bit: a report is built on every key edge, on the way to the host, and a walk
    /// over all 256 usages was half of that stage's instructions.
    pub fn down(&self) -> impl Iterator<Item = u8> + '_ {
        self.bits.iter().enumerate().flat_map(|(w, &word)| {
            let mut left = word;
            core::iter::from_fn(move || {
                (left != 0).then(|| {
                    let b = left.trailing_zeros();
                    left &= left - 1;
                    (w as u32 * 32 + b) as u8
                })
            })
        })
    }

    /// Nothing down and nothing pending.
    pub fn is_idle(&self) -> bool {
        self.pending.is_empty() && self.bits.iter().all(|&b| b == 0)
    }

    /// A key's own press: may share a report with other real presses of the same scan.
    pub fn press(&mut self, usage: u8) {
        self.event(usage, true, false);
    }

    pub fn release(&mut self, usage: u8) {
        self.event(usage, false, false);
    }

    /// A usage down or up; `ordered` for events the engine made up (no other key press shares their report).
    pub fn event(&mut self, usage: u8, down: bool, ordered: bool) {
        self.push(Ev {
            usage,
            down,
            gap: 0,
            ordered,
        });
    }

    /// Down, then up `tap_scans` scans later (made up by the engine).
    pub fn tap(&mut self, usage: u8) {
        self.event(usage, true, true);
        let gap = self.tap_scans;
        self.push(Ev {
            usage,
            down: false,
            gap,
            ordered: true,
        });
    }

    fn push(&mut self, ev: Ev) {
        // Never lose an event: if the queue is full, show the oldest now (order may suffer, nothing is dropped).
        while self.pending.is_full() {
            if let Some(e) = self.pending.remove(0) {
                self.apply(e);
            }
        }
        self.pending.push(ev);
        if self.wait == 0 {
            self.drain();
        }
    }

    /// Once per scan, before the scan's events: a new report, so a new step.
    pub fn tick(&mut self) {
        self.touched = [0; 8];
        self.touched_ordered = [0; 8];
        self.key_pressed = false;
        self.ordered_pressed = false;
        if self.wait > 0 {
            self.wait -= 1;
        }
        if self.wait == 0 {
            self.drain();
        }
    }

    /// Shows everything at once (a reset).
    pub fn flush(&mut self) {
        while let Some(e) = self.pending.remove(0) {
            self.apply(e);
        }
        self.wait = 0;
    }

    /// Everything up, nothing pending.
    pub const fn clear(&mut self) {
        *self = Self {
            tap_scans: self.tap_scans,
            ..Self::new()
        };
    }

    /// Shows pending events in order while they fit this scan's step.
    fn drain(&mut self) {
        while let Some(&ev) = self.pending.first() {
            let fresh = self.touched.iter().all(|&w| w == 0);
            // A usage changed twice in one report would vanish. Real key edges never do that (one edge per key per
            // scan), so only engine-made events are checked against it.
            let twice = if ev.ordered {
                bit(&self.touched, ev.usage)
            } else {
                bit(&self.touched_ordered, ev.usage)
            };
            let overtakes = ev.down
                && !is_modifier(ev.usage)
                && self.key_pressed
                && (ev.ordered || self.ordered_pressed);
            if (!fresh && ev.gap > 0) || twice || overtakes {
                self.wait = ev.gap.max(1);
                return;
            }
            self.pending.remove(0);
            self.apply(ev);
            set_bit(&mut self.touched, ev.usage, true);
            if ev.ordered {
                set_bit(&mut self.touched_ordered, ev.usage, true);
            }
            if ev.down && !is_modifier(ev.usage) {
                self.key_pressed = true;
                self.ordered_pressed |= ev.ordered;
            }
        }
    }

    const fn apply(&mut self, ev: Ev) {
        let c = &mut self.counts[ev.usage as usize];
        *c = if ev.down {
            c.saturating_add(1)
        } else {
            c.saturating_sub(1)
        };
        let on = *c > 0;
        set_bit(&mut self.bits, ev.usage, on);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `down` is every usage that `is_down`, in usage order: none, each one alone, and random sets.
    #[test]
    fn down_lists_what_is_down_in_usage_order() {
        let mut q = OutQueue::new();
        assert_eq!(q.down().count(), 0);
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        for round in 0..2000u32 {
            let mut q = OutQueue::new();
            if round < 256 {
                q.press(round as u8);
            } else {
                for _ in 0..(round % 40) {
                    seed = seed
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1_442_695_040_888_963_407);
                    q.press((seed >> 40) as u8);
                }
            }
            q.flush();
            let want: Vec<u8> = (0..=255u8).filter(|&u| q.is_down(u)).collect();
            assert_eq!(q.down().collect::<Vec<u8>>(), want, "round {round}");
        }
        q.press(255);
        q.press(0);
        q.flush();
        assert_eq!(q.down().collect::<Vec<u8>>(), [0, 255]);
    }
}
