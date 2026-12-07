//! Bootloader-entry key decision (key R1C1, read once on its mux output before anything else runs).
//!
//! With a valid calibration page the key counts as held past half its travel. Without one (or when the page has it
//! disabled) the bootloader cannot know the rest level or the direction, so it takes a large deviation from
//! mid-scale as "held". Either way the reading must be one a working sensor can give: an unfitted or dead sensor
//! reads at a rail and must not send every boot to the bootloader. The thresholds are guesses until the sensor
//! swing is measured (UNVERIFIED); SWD and the BOOT0 pads stay the recovery path.

use crate::calib::{ADC_MAX, CalPage, KeyCal};
use crate::keytable::BOOT_KEY;
use crate::settings::TRAVEL_FULL;

/// Travel at which the calibrated bootloader key counts as held.
pub const HELD_DISTANCE: u16 = TRAVEL_FULL / 2;
/// Uncalibrated: |raw - 2048| above this counts as held.
pub const FALLBACK_DELTA: u16 = 600;
/// A working sensor's output stays this far from both ADC rails (the SC4702 swings 0.2 to 3.1 V of 3.3 V), unless
/// its calibrated bottom-out is out there.
pub const LIVE_MARGIN: u16 = 100;

const fn live(raw: u16) -> bool {
    raw >= LIVE_MARGIN && raw <= ADC_MAX - LIVE_MARGIN
}

pub fn held(raw: u16, page_bytes: &[u8]) -> bool {
    key_held(raw, page_bytes, BOOT_KEY)
}

/// The same rule for any key (the recovery combo uses it).
pub fn key_held(raw: u16, page_bytes: &[u8], key: usize) -> bool {
    let calibrated: Option<KeyCal> = CalPage::deserialize(page_bytes)
        .ok()
        .and_then(|p| p.keys.get(key).copied())
        .filter(|k| !k.disabled());
    calibrated.map_or_else(
        || live(raw) && raw.abs_diff(2048) > FALLBACK_DELTA,
        |k| k.distance(raw) >= HELD_DISTANCE && (live(raw) || raw.abs_diff(k.bottom) < LIVE_MARGIN),
    )
}
