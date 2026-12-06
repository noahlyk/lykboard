//! Bootloader-entry key decision (key R1C1, read once on its mux output before anything else runs).
//!
//! With a valid calibration page the key counts as held past half its travel. Without one the bootloader cannot
//! know the rest level or the direction, so it takes a large deviation from mid-scale as "held". Both thresholds are
//! guesses until the sensor swing is measured (UNVERIFIED); SWD and the BOOT0 pads stay the recovery path.

use crate::calib::CalPage;
use crate::keytable::BOOT_KEY;
use crate::settings::TRAVEL_FULL;

/// Travel at which the calibrated bootloader key counts as held.
pub const HELD_DISTANCE: u16 = TRAVEL_FULL / 2;
/// Uncalibrated: |raw - 2048| above this counts as held.
pub const FALLBACK_DELTA: u16 = 600;

pub fn held(raw: u16, page_bytes: &[u8]) -> bool {
    key_held(raw, page_bytes, BOOT_KEY)
}

/// The same rule for any key (the recovery combo uses it).
pub fn key_held(raw: u16, page_bytes: &[u8], key: usize) -> bool {
    CalPage::deserialize(page_bytes).map_or_else(
        |_| raw.abs_diff(2048) > FALLBACK_DELTA,
        |p| {
            p.keys
                .get(key)
                .is_some_and(|k| k.distance(raw) >= HELD_DISTANCE)
        },
    )
}
