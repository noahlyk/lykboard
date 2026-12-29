//! The bootloader key (R1C1) and the recovery combo: a real hold counts, a dead or unfitted sensor does not.

use steno_common::bootkey::held;
use steno_common::calib::{CalPage, KeyCal, PAGE_BYTES};
use steno_common::keytable::{BOOT_KEY, NUM_KEYS};

const ERASED: [u8; PAGE_BYTES] = [0xFF; PAGE_BYTES];

fn page(boot_key: KeyCal) -> [u8; PAGE_BYTES] {
    let mut keys = [KeyCal {
        rest: 2100,
        bottom: 450,
        noise: 4,
        noise_bottom: 0,
    }; NUM_KEYS];
    keys[BOOT_KEY] = boot_key;
    CalPage { keys, radio: false }.serialize()
}

const fn cal(rest: u16, bottom: u16) -> KeyCal {
    KeyCal {
        rest,
        bottom,
        noise: 4,
        noise_bottom: 0,
    }
}

#[test]
fn an_unfitted_sensor_does_not_force_the_bootloader() {
    for raw in [0, 3, 60, 4040, 4095] {
        assert!(!held(raw, &ERASED), "uncalibrated, reading {raw}");
        assert!(
            !held(raw, &page(KeyCal::DISABLED)),
            "disabled, reading {raw}"
        );
    }
    // calibrated, then the sensor died
    for raw in [0, 3] {
        assert!(!held(raw, &page(cal(2100, 450))), "falling, reading {raw}");
    }
    for raw in [4095, 4090] {
        assert!(!held(raw, &page(cal(2000, 3700))), "rising, reading {raw}");
    }
}

#[test]
fn a_real_hold_still_counts() {
    // SC4702 swing: about 1700 codes either way from mid-scale, whichever the magnet's polarity; needs a calibration
    for raw in [450, 3800] {
        assert!(!held(raw, &ERASED), "uncalibrated never counts");
        assert!(!held(raw, &page(KeyCal::DISABLED)), "disabled never counts");
    }
    assert!(held(450, &page(cal(2100, 450))));
    assert!(
        held(300, &page(cal(2100, 450))),
        "pushed past the calibrated bottom"
    );
    assert!(held(3700, &page(cal(2000, 3700))));
    // a sensor that clips at the rail at bottom-out
    assert!(held(2, &page(cal(2100, 20))));
    assert!(held(4095, &page(cal(2000, 4090))));
    assert!(!held(2100, &page(cal(2100, 450))), "at rest");
}

/// The first board (2026-12-23): no calibration, R1C1's magnet at rest reads about 967 (1081 from mid-scale). The old
/// "far from mid-scale" rule sent most plug-ins to the bootloader.
#[test]
fn an_uncalibrated_key_at_rest_far_from_mid_scale_does_not_stop_at_the_bootloader() {
    for raw in [967, 950, 980, 1500, 2600, 3100] {
        assert!(!held(raw, &ERASED), "reading {raw}");
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Several readings (held_confirmed): a supply still coming up must not count as a hold

use steno_common::bootkey::{CONFIRM_READS, MAX_WANDER, held_confirmed};
use steno_common::settings::TRAVEL_FULL;

/// The first board's R1C1 (2026-12-29): rest 1945, bottom 412.
fn board_page() -> [u8; PAGE_BYTES] {
    page(cal(1945, 412))
}

/// Runs the check over `readings` (the last one repeats); returns the verdict and how many were read.
fn confirm(page_bytes: &[u8], readings: &[u16]) -> (bool, usize) {
    let mut n = 0;
    let held = held_confirmed(page_bytes, |i| {
        assert_eq!(i as usize, n, "readings in order");
        n += 1;
        readings[(i as usize).min(readings.len() - 1)]
    });
    (held, n)
}

#[test]
fn a_real_hold_needs_every_reading() {
    let p = board_page();
    // bottomed out, a few counts of noise
    let (h, n) = confirm(&p, &[412, 415, 409, 413, 411, 414]);
    assert!(h);
    assert_eq!(n, CONFIRM_READS as usize);
    // held past half travel, the finger moving a little
    assert!(confirm(&p, &[700, 760, 650, 720, 690, 740]).0);
    // pushed past the calibrated bottom
    assert!(confirm(&p, &[330, 340, 325, 335, 330, 338]).0);
}

#[test]
fn a_key_at_rest_costs_one_reading() {
    let p = board_page();
    for rest in [1945, 1930, 1960, 1500] {
        assert_eq!(confirm(&p, &[rest]), (false, 1), "reading {rest}");
    }
}

#[test]
fn no_calibration_reads_nothing() {
    for p in [ERASED, page(KeyCal::DISABLED)] {
        assert_eq!(confirm(&p, &[412]), (false, 0));
    }
}

#[test]
fn a_hold_let_go_during_the_window_does_not_count() {
    let p = board_page();
    let (h, n) = confirm(&p, &[412, 412, 412, 1945]);
    assert!(!h);
    assert_eq!(n, 4);
}

#[test]
fn a_reading_that_wanders_is_no_hold() {
    let p = board_page();
    // every reading past half travel, but moving over more than MAX_WANDER: not a finger on a key
    let span = 1945 - 412;
    let step = u16::try_from(u32::from(MAX_WANDER) * span / u32::from(TRAVEL_FULL)).unwrap() + 20;
    let r: Vec<u16> = (0..u16::try_from(CONFIRM_READS).unwrap())
        .map(|i| if i % 2 == 0 { 420 } else { 420 + step })
        .collect();
    assert!(r.iter().all(|&x| held(x, &p)), "{r:?} each held alone");
    assert!(!confirm(&p, &r).0, "{r:?}");
}

/// The rail model behind the bug: the reading of a sensor whose supply is at `mv` (of 3300) is its rest scaled down
/// (ratiometric output), 0 below about 300 mV (no output yet).
fn underpowered(rest: u16, mv: u32) -> u16 {
    if mv < 300 {
        0
    } else {
        u16::try_from(u32::from(rest) * mv.min(3300) / 3300).unwrap()
    }
}

/// A switch cycle on USB: `SENS_OFF` floats after the reset, R714 pulls the gate against C704 and the rail ramps up
/// over about 10 ms (0.33 V/ms) from what was left of it (0 to 1.5 V after an off of a second or so).
fn rail_after_reset(left_mv: u32, us: u32) -> u32 {
    (left_mv + us * 33 / 100).min(3300)
}

#[test]
fn the_old_single_reading_on_a_ramping_rail_was_a_press() {
    // documents the 2026-12-29 fault: one reading about 1 ms after the reset
    let p = board_page();
    let pressed = [400, 800, 1200, 1500]
        .into_iter()
        .filter(|&left| held(underpowered(1945, rail_after_reset(left, 1000)), &p))
        .count();
    assert!(pressed > 0, "the model shows the fault");
}

#[test]
fn a_ramping_rail_is_no_hold() {
    let p = board_page();
    // even if the rail were still ramping at the first reading (no drive on SENS_OFF), the readings climb
    for left in [0, 400, 800, 1200, 1500] {
        for first_us in [500, 1000, 2000, 5000] {
            let h = held_confirmed(&p, |i| {
                let t = first_us + i * 20_000;
                underpowered(1945, rail_after_reset(left, t))
            });
            assert!(!h, "rail left at {left} mV, first reading at {first_us} us");
        }
    }
}

#[test]
fn a_noisy_rest_is_no_hold() {
    let p = board_page();
    // rest noise and an occasional spike to half way: never all six held
    let (h, _) = confirm(&p, &[1100, 1950, 1940, 1100, 1945, 1100]);
    assert!(!h);
}
