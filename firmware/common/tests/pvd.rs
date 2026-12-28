//! The brown-out guard: the PVD level sits above the flash minimum and below the 3V3 rail, the register value, and
//! the wait before the reset.

use steno_common::pvd::{
    CR1_PLS_MASK, CR1_PVDE, FLASH_MIN_MV, LEVEL, LEVELS, RAIL_MARGIN_MV, RAIL_MIN_MV, Recovery,
    STEADY_MS, TRIP_MARGIN_MV, arm, choose, cr1_with,
};

#[test]
fn the_table_is_the_datasheets_shape() {
    for (i, l) in LEVELS.iter().enumerate() {
        assert_eq!(l.pls as usize, i);
        assert!(l.falling_min_mv < l.falling_max_mv && l.rising_min_mv < l.rising_max_mv);
        // hysteresis: rising above falling at both ends of the spread
        assert!(l.rising_min_mv > l.falling_min_mv && l.rising_max_mv > l.falling_max_mv);
    }
    assert!(
        LEVELS
            .windows(2)
            .all(|w| w[0].falling_min_mv < w[1].falling_min_mv)
    );
}

#[test]
fn the_level_trips_before_the_flash_minimum_and_never_in_normal_running() {
    assert_eq!(LEVEL.pls, 6);
    // (the margins themselves are compile-time checks in steno_common::pvd)
    let l = LEVELS[LEVEL.pls as usize];
    assert!(l.falling_min_mv >= FLASH_MIN_MV + TRIP_MARGIN_MV);
    assert!(l.rising_max_mv + RAIL_MARGIN_MV <= RAIL_MIN_MV);
    // and it is the lowest such level: the one below trips too close to 2.7 V
    let below = LEVELS[LEVEL.pls as usize - 1];
    assert!(below.falling_min_mv < FLASH_MIN_MV + TRIP_MARGIN_MV);
}

#[test]
fn no_level_when_the_window_is_empty() {
    // a 3.0 V rail leaves no room above 2.8 V
    assert_eq!(
        choose(FLASH_MIN_MV, TRIP_MARGIN_MV, 3000, RAIL_MARGIN_MV),
        None
    );
    // no margin at all: the lowest level at or above 2.7 V worst case
    assert_eq!(choose(FLASH_MIN_MV, 0, 3600, 0).map(|l| l.pls), Some(5));
}

#[test]
fn cr1_sets_pls_and_pvde_and_keeps_the_rest() {
    // DBP, over-drive and the Stop-mode bits must survive
    let others = (1 << 8) | (1 << 16) | (1 << 17) | 0b11;
    let v = cr1_with(others | CR1_PLS_MASK, LEVEL);
    assert_eq!(v & !(CR1_PLS_MASK | CR1_PVDE), others);
    assert_eq!((v & CR1_PLS_MASK) >> 5, 6);
    assert_ne!(v & CR1_PVDE, 0);
    assert_eq!(cr1_with(0, LEVELS[0]), CR1_PVDE);
}

#[test]
fn a_detector_low_at_boot_is_not_armed() {
    assert!(arm(false));
    assert!(!arm(true));
}

#[test]
fn reset_only_after_the_supply_is_steady_again() {
    let mut r = Recovery::new();
    // still low: wait for ever
    for _ in 0..10_000 {
        assert!(!r.step(true, 1000));
    }
    // good for just under the steady time
    for _ in 0..STEADY_MS - 1 {
        assert!(!r.step(false, 1000));
    }
    // a dip starts the count again
    assert!(!r.step(true, 1000));
    for _ in 0..STEADY_MS - 1 {
        assert!(!r.step(false, 1000));
    }
    assert!(r.step(false, 1000));
}

#[test]
fn recovery_does_not_overflow() {
    let mut r = Recovery::new();
    assert!(r.step(false, u32::MAX));
    assert!(r.step(false, u32::MAX));
}
