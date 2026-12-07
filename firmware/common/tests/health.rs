//! The scan loop's pacing: it must always give the other tasks (USB) their turn.

use steno_common::health::{FAULT_AFTER, FAULT_RETRY_US, ScanHealth, ScanStep};

const PERIOD: u64 = 125;

#[test]
fn on_time_scans_keep_their_phase() {
    let h = ScanHealth::new();
    assert_eq!(h.next_deadline(1000, 1040, PERIOD), 1125);
}

#[test]
fn after_a_stall_there_is_no_burst_of_scans_that_never_yields() {
    // A flash erase held the CPU for 400 ms: a deadline in the past would not yield at all
    let h = ScanHealth::new();
    let next = h.next_deadline(1000, 401_000, PERIOD);
    assert_eq!(next, 401_000 + PERIOD);
    assert_eq!(h.next_deadline(next, next + 40, PERIOD), next + PERIOD);
}

#[test]
fn a_single_glitch_keeps_the_keys() {
    let mut h = ScanHealth::new();
    assert_eq!(h.on_scan(false), ScanStep::Skip);
    assert_eq!(h.on_scan(true), ScanStep::Use);
}

#[test]
fn a_persistent_failure_releases_the_keys_once_and_backs_off() {
    let mut h = ScanHealth::new();
    for _ in 1..FAULT_AFTER {
        assert_eq!(h.on_scan(false), ScanStep::Skip);
    }
    assert_eq!(h.on_scan(false), ScanStep::ReleaseAll);
    for _ in 0..1000 {
        assert_eq!(h.on_scan(false), ScanStep::Skip);
    }
    // Each failed scan takes about 2 ms of polling: USB gets the time between the retries
    assert_eq!(h.next_deadline(1000, 3000, PERIOD), 3000 + FAULT_RETRY_US);
    assert_eq!(h.on_scan(true), ScanStep::Use);
    assert_eq!(h.next_deadline(1000, 1040, PERIOD), 1125);
}
