//! Pacing of the scan loop, and what a failing scan means.
//!
//! The scan shares one cooperative executor with USB. A periodic timer that is behind fires at once without
//! yielding, so catching up after a stall (a flash erase holds the CPU for hundreds of ms) or looping on a scan
//! that times out would starve the USB task. [`ScanHealth::next_deadline`] therefore never returns a time that has
//! passed. A scan that keeps failing releases every key (a held key must not stay held on readings that no longer
//! exist) and is retried slowly until it works again.

/// Failed scans in a row after which the keys are released (1 ms at the full rate).
pub const FAULT_AFTER: u32 = 8;
/// Pause between retries of a failing scan. A failed scan itself polls for about 2 ms.
pub const FAULT_RETRY_US: u64 = 10_000;

/// What to do with a scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanStep {
    /// Good readings.
    Use,
    /// No readings; keys stay as they are.
    Skip,
    /// The scan has just become faulty: release everything.
    ReleaseAll,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ScanHealth {
    failed: u32,
}

impl ScanHealth {
    pub const fn new() -> Self {
        Self { failed: 0 }
    }

    pub const fn faulty(&self) -> bool {
        self.failed >= FAULT_AFTER
    }

    pub const fn on_scan(&mut self, ok: bool) -> ScanStep {
        if ok {
            self.failed = 0;
            return ScanStep::Use;
        }
        self.failed = self.failed.saturating_add(1);
        if self.failed == FAULT_AFTER {
            ScanStep::ReleaseAll
        } else {
            ScanStep::Skip
        }
    }

    /// When to start the next scan, given the last deadline and the time now (any unit; the retry pause is in
    /// microseconds).
    ///
    /// Behind schedule (the last scan's work, or another task, ran past the next slot) the next scan takes the first
    /// slot of the `period` grid still ahead: never a time that has passed (the scan task yields every time), and
    /// never a whole period of waiting on top of the overrun (it used to wait `now + period`, which added up to one
    /// period to every scan of a loop that runs longer than a period). [`Self::missed_slots`] counts what was skipped.
    pub const fn next_deadline(&self, prev: u64, now: u64, period: u64) -> u64 {
        if self.faulty() {
            return now + FAULT_RETRY_US;
        }
        let next = prev + period;
        if next > now || period == 0 {
            next
        } else {
            // the first slot after `now` on the grid of `prev`
            prev + ((now - prev) / period + 1) * period
        }
    }

    /// The slots of the `period` grid between two deadlines that had no scan (0 when the scans ran on time). After a
    /// fault pause the grid starts over, so it is not counted.
    pub const fn missed_slots(&self, prev: u64, next: u64, period: u64) -> u64 {
        if self.faulty() || period == 0 || next <= prev + period {
            0
        } else {
            (next - prev) / period - 1
        }
    }
}
