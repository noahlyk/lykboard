//! Whose turn it is on the SPI link: the brain's IRQ line as the glue's loop drives it (`brain/src/main.rs`), without
//! the chip, so the host's link simulation runs the same rules (`tests/turn.rs`).
//!
//! The brain is the slave: a frame the F723 clocks while the slave is not armed is lost (the brain is reading the
//! frame before, or has not made the next one yet), and the F723 cannot see that from its side. So the brain's line
//! is also its ready line (`steno_protocol::link::caps::READY_LINE`):
//!
//! - It is **low only while the slave is armed**, and let go the moment the F723's select falls (it clocks): the
//!   line is high at the end of every transfer, so a low line never is an old request.
//! - It is pulled when the brain has a frame that wants out (`BrainLink::wants_irq`) **or the F723 asks**: its own
//!   line low with its select still high (a request). The F723 clocks a frame of its own only then.
//! - The brain does not go away from the link (a slice of a slow stroke) with the line low: the F723 gets
//!   [`ASK_FIRST_US`] to clock the frame that was asked for, once a frame; after that the line is let go for the
//!   slice and pulled again at the next look.
//!
//! An F723 from before pulls its line only together with its select: it is never seen asking, and the line works for
//! it as it did.

use crate::phases::Holds;
use steno_protocol::dict::Detail;

/// How long a slice of work waits for the F723 to clock a frame the line asks for (it does within 0.4 ms on
/// average), once for each frame armed.
pub const ASK_FIRST_US: u64 = 1_000;

/// The brain's IRQ line while a frame is armed.
#[derive(Clone, Copy, Debug, Default)]
pub struct Line {
    armed: bool,
    low: bool,
    clocking: bool,
    /// Since when the line has been low for the armed frame; whether work was put off for it (counted once), and
    /// whether that wait is over (it is not waited for twice)
    asked_at: Option<u64>,
    put_off_now: bool,
    waited: bool,
    /// The low line answers a request of the F723's (counted once)
    granting: bool,
    /// Requests of the F723's granted; slices of work put off for a frame asked for
    pub grants: u32,
    pub put_off: u32,
}

impl Line {
    pub const fn new() -> Self {
        Self {
            armed: false,
            low: false,
            clocking: false,
            asked_at: None,
            put_off_now: false,
            waited: false,
            granting: false,
            grants: 0,
            put_off: 0,
        }
    }

    /// The slave is armed with the next frame: the line may be pulled from the next look on.
    pub const fn armed(&mut self) {
        *self = Self {
            armed: true,
            grants: self.grants,
            put_off: self.put_off,
            ..Self::new()
        };
    }

    /// The transfer is over (or the slave could not be armed): the line is high until the slave is armed again.
    pub const fn done(&mut self) {
        *self = Self {
            grants: self.grants,
            put_off: self.put_off,
            ..Self::new()
        };
    }

    /// One look at the pads while a frame is armed, at `now_us`. `wants`: the link has something for the F723
    /// (`BrainLink::wants_irq`); `host_low`: the F723's line is low; `select_low`: its chip select is (it clocks).
    /// Returns the line's level: true is low (pulled).
    pub const fn look(
        &mut self,
        now_us: u64,
        wants: bool,
        host_low: bool,
        select_low: bool,
    ) -> bool {
        if !self.armed {
            return false;
        }
        if select_low {
            self.clocking = true;
        }
        // The F723 has begun to clock this frame: the line has done its work, and is not pulled again for this frame.
        // Still low when the transfer ends, it were an old request the F723 cannot tell from a new one
        if self.clocking {
            self.low = false;
            return false;
        }
        if wants || host_low {
            if !self.low {
                self.low = true;
                self.asked_at = Some(now_us);
            }
            if host_low && !self.granting {
                self.granting = true;
                self.grants = self.grants.saturating_add(1);
            }
        } else {
            self.low = false;
            self.asked_at = None;
        }
        self.low
    }

    /// The line's level as the last look left it: true is low.
    pub const fn low(&self) -> bool {
        self.low
    }

    /// The F723 has begun to clock the armed frame.
    pub const fn clocking(&self) -> bool {
        self.clocking
    }

    /// The loop is about to do work it cannot look at the link in (a slice of a stroke): whether it may now. False:
    /// the line asks and the F723 has had less than [`ASK_FIRST_US`] to clock, so the work waits a look more (the
    /// frame is a stroke's text, an ack the F723 waits for, the answer to its request). True: go, and the line is let
    /// go first (the caller drives it high), so a transfer that comes during the work does not end on a low line.
    pub fn may_work(&mut self, now_us: u64) -> bool {
        if self.low && !self.clocking {
            if !self.waited
                && self
                    .asked_at
                    .is_some_and(|at| now_us.saturating_sub(at) < ASK_FIRST_US)
            {
                if !self.put_off_now {
                    self.put_off_now = true;
                    self.put_off = self.put_off.saturating_add(1);
                }
                return false;
            }
            self.waited = true;
            self.low = false;
            self.asked_at = None;
            // The request is granted again at the next look (not counted twice)
        }
        true
    }

    /// The turn page of the status (`steno_protocol::dict::detail::turn`), the brain's half: `unarmed` is the
    /// glue's count of transfers the F723 began while the slave was not armed.
    pub fn page(&self, holds: &Holds, unarmed: u32) -> Detail {
        use steno_protocol::dict::detail::turn as at;
        let mut d = Detail::new(at::PAGE);
        d.set(at::GRANTS, u64::from(self.grants));
        d.set(at::UNARMED, u64::from(unarmed));
        d.set(at::PUT_OFF, u64::from(self.put_off));
        for (i, &held) in holds.fine_ms.iter().enumerate() {
            d.set(at::HOLD_HELLO + i, u64::from(held));
        }
        d.set(at::HOLD_CAUSE, u64::from(holds.fine_cause));
        d.set(at::HOLD_AT_S, u64::from(holds.at_s));
        d.set(at::READY_LINE, 1);
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_is_low_only_while_armed_and_never_at_a_transfers_end() {
        let mut l = Line::new();
        // Not armed: high, whatever is wanted
        assert!(!l.look(0, true, true, false));
        l.armed();
        assert!(l.look(10, true, false, false));
        // The F723 clocks: let go at once, and not pulled again for this frame
        assert!(!l.look(60, true, true, true));
        assert!(l.clocking());
        assert!(!l.look(110, true, false, false));
        l.done();
        assert!(!l.look(160, true, false, false));
        assert_eq!(l.grants, 0);
    }

    #[test]
    fn a_request_of_the_f723s_is_granted_once_the_slave_is_armed() {
        let mut l = Line::new();
        // The F723 asks while the brain reads the frame before: nothing
        assert!(!l.look(0, false, true, false));
        l.armed();
        // Nothing to send, nobody asks: high
        assert!(!l.look(50, false, false, false));
        // The F723's line falls, its select still high: granted, counted once
        assert!(l.look(100, false, true, false));
        assert!(l.look(150, false, true, false));
        assert_eq!(l.grants, 1);
        // It clocks
        assert!(!l.look(200, false, true, true));
        l.done();
        // An F723 from before: line and select fall together, never a request
        l.armed();
        assert!(!l.look(300, false, true, true));
        assert_eq!(l.grants, 1);
    }

    #[test]
    fn work_waits_once_for_a_frame_that_is_asked_for_and_lets_the_line_go() {
        let mut l = Line::new();
        l.armed();
        // Nothing asked: work at once
        assert!(l.may_work(0));
        assert!(l.look(100, true, false, false));
        // Asked 100 us ago: the F723 first
        assert!(!l.may_work(200));
        assert!(!l.may_work(1_000));
        assert!(l.low());
        assert_eq!(l.put_off, 1);
        // A millisecond and no transfer: the slice goes, the line let go for it
        assert!(l.may_work(1_100));
        assert!(!l.low());
        assert_eq!(l.put_off, 1);
        // Pulled again after the slice; the next slice does not wait again for this frame
        assert!(l.look(5_000, true, false, false));
        assert!(l.may_work(5_050));
        assert!(!l.low());
        assert_eq!(l.put_off, 1);
        // While the F723 clocks nothing waits
        assert!(!l.look(9_000, true, true, true));
        assert!(l.may_work(9_010));
    }

    #[test]
    fn the_page_carries_the_finer_causes() {
        use steno_protocol::dict::detail::turn as at;
        let mut holds = Holds::default();
        holds.record(Holds::STROKE, 12, 1_000);
        holds.record(Holds::HELLO, 174, 61_500);
        holds.record(Holds::LOG, 9, 70_000);
        holds.record(Holds::ARM, 2, 80_000);
        // The engine page's fifth cause is the longest of the finer ones
        assert_eq!(holds.longest_ms, [12, 0, 0, 0, 174]);
        assert_eq!(
            (holds.cause, holds.fine_cause, holds.at_s),
            (Holds::OTHER, Holds::HELLO, 61)
        );
        let mut l = Line::new();
        l.grants = 7;
        let d = l.page(&holds, 3);
        assert_eq!(
            [d.get(at::GRANTS), d.get(at::UNARMED), d.get(at::READY_LINE)],
            [7, 3, 1]
        );
        assert_eq!(
            [
                d.get(at::HOLD_HELLO),
                d.get(at::HOLD_LOG),
                d.get(at::HOLD_ARM)
            ],
            [174, 9, 2]
        );
        assert_eq!(
            at::CAUSES[usize::from(d.get(at::HOLD_CAUSE))],
            "a hello (the session started again)"
        );
        assert_eq!(d.get(at::HOLD_AT_S), 61);
        let mut text = alloc::string::String::new();
        steno_protocol::dict::detail::write_turn(&d, &mut text).unwrap();
        assert!(text.contains("174 ms by a hello"), "{text}");
        assert!(text.contains("61 s after the brain started"), "{text}");
    }
}
