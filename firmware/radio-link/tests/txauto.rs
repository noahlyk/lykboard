//! The keyboard's automatic transmit power.

// A host-only test harness: the pedantic and nursery groups (set globally on this machine) are not worth the noise here.
#![allow(clippy::pedantic, clippy::nursery)]

use radio_link::txauto::TxAuto;
use radio_link::uart::TxPower;

/// `n` exchanges of which every `every`th fails (0: none), link up.
fn run(a: &mut TxAuto, n: u32, every: u32) {
    for i in 0..n {
        a.note(every == 0 || (i + 1) % every != 0, true);
    }
}

#[test]
fn a_clean_link_stays_at_the_configured_power() {
    for p in [
        TxPower::Minus8,
        TxPower::Dbm0,
        TxPower::Plus4,
        TxPower::Plus8,
    ] {
        let mut a = TxAuto::new();
        run(&mut a, 5000, 0);
        assert_eq!(a.power(p), p);
        run(&mut a, 5000, 50); // 2 % failures
        assert_eq!(a.power(p), p);
    }
}

#[test]
fn a_link_that_loses_a_fifth_of_its_exchanges_climbs_to_the_ceiling_and_stops() {
    let mut a = TxAuto::new();
    run(&mut a, 64, 5);
    assert_eq!(a.power(TxPower::Dbm0), TxPower::Plus4);
    run(&mut a, 64, 5);
    assert_eq!(a.power(TxPower::Dbm0), TxPower::Plus8);
    run(&mut a, 640, 5);
    assert_eq!(a.power(TxPower::Dbm0), TxPower::Plus8);
    // a configured power below is raised the same way, and never beyond +8
    let mut b = TxAuto::new();
    run(&mut b, 64 * 10, 5);
    assert_eq!(b.power(TxPower::Minus8), TxPower::Plus8);
    assert_eq!(b.power(TxPower::Plus8), TxPower::Plus8);
}

#[test]
fn it_comes_back_down_one_step_per_four_clean_windows() {
    let mut a = TxAuto::new();
    run(&mut a, 128, 5);
    assert_eq!(a.boost(), 2);
    run(&mut a, 64 * 3, 0);
    assert_eq!(a.boost(), 2, "three clean windows are not enough");
    run(&mut a, 64, 0);
    assert_eq!(a.boost(), 1);
    run(&mut a, 64 * 4, 0);
    assert_eq!(a.boost(), 0);
    assert_eq!(a.power(TxPower::Dbm0), TxPower::Dbm0);
}

#[test]
fn a_dead_link_is_not_a_power_problem() {
    let mut a = TxAuto::new();
    for _ in 0..10_000 {
        a.note(false, false);
    }
    assert_eq!(a.boost(), 0);
    // and a few failures at the start of a fade do not count as a window of their own
    run(&mut a, 30, 2);
    for _ in 0..1000 {
        a.note(false, false);
    }
    assert_eq!(a.boost(), 0);
}

#[test]
fn a_few_failures_in_a_window_are_not_enough() {
    let mut a = TxAuto::new();
    for _ in 0..50 {
        // 9 failures in 64 (14 %): below the threshold of 10
        for i in 0..64 {
            a.note(i >= 9, true);
        }
    }
    assert_eq!(a.boost(), 0);
}
