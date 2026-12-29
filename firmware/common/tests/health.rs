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
    assert!(next > 401_000 && next <= 401_000 + PERIOD);
    assert_eq!((next - 1000) % PERIOD, 0, "on the grid of the old deadline");
    assert_eq!(h.next_deadline(next, next + 40, PERIOD), next + PERIOD);
}

#[test]
fn an_overrun_waits_for_the_next_slot_only() {
    // The scan's work ran 30 us past its next slot: the scan after it starts at the slot after that, 95 us from
    // now, not a whole period from now (which made a loop of 465 us of work run every 590 us)
    let h = ScanHealth::new();
    let next = h.next_deadline(1000, 1155, PERIOD);
    assert_eq!(next, 1250);
    assert_eq!(h.missed_slots(1000, next, PERIOD), 1);
    // exactly on the next slot: that slot is passed, the one after it is taken
    assert_eq!(h.next_deadline(1000, 1125, PERIOD), 1250);
    // a 465 us overrun: three slots missed, the fourth taken
    let next = h.next_deadline(1000, 1465, PERIOD);
    assert_eq!(next, 1500);
    assert_eq!(h.missed_slots(1000, next, PERIOD), 3);
}

#[test]
fn on_time_scans_miss_nothing() {
    let h = ScanHealth::new();
    let next = h.next_deadline(1000, 1040, PERIOD);
    assert_eq!(h.missed_slots(1000, next, PERIOD), 0);
}

#[test]
fn every_deadline_is_ahead_and_on_the_grid() {
    let h = ScanHealth::new();
    for prev in [0u64, 7, 1000, 123_456] {
        for late in 0..2000u64 {
            let now = prev + late;
            let next = h.next_deadline(prev, now, PERIOD);
            assert!(next > now, "a deadline that has passed never yields");
            assert!(next <= now + PERIOD, "never more than a period of waiting");
            assert_eq!((next - prev) % PERIOD, 0);
        }
    }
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
