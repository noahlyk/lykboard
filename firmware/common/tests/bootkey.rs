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
