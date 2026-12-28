//! Bootloader-entry key decision (key R1C1, read once on its mux output before anything else runs).
//!
//! With a valid calibration page the key counts as held past half its travel, and the reading must be one a working
//! sensor can give (an unfitted or dead sensor reads at a rail and must not send every boot to the bootloader).
//! Without a calibration for the key (no page, the key disabled, or marked as having no switch) it never counts as held: the rest level is not
//! known, and a resting magnet can sit far from mid-scale (the first board's R1C1 rests at about 967 counts, 1081
//! from mid-scale), which the old "far from mid-scale = held" rule took for a press and so stopped at the bootloader
//! on most plug-ins (2026-12-23). An uncalibrated board reaches the bootloader through DFU detach from the running
//! image (`cargo fw-flash`), the crash-loop rule, SWD or the BOOT0 pads.

use crate::calib::{ADC_MAX, CalPage, KeyCal};
use crate::keytable::BOOT_KEY;
use crate::settings::TRAVEL_FULL;

/// Travel at which the calibrated bootloader key counts as held.
pub const HELD_DISTANCE: u16 = TRAVEL_FULL / 2;
/// |raw - 2048| above this: far from mid-scale. No longer a "held" rule (an uncalibrated key never counts as held);
/// kept as the plausibility band of an unknown rest level (`learn`, `frontend`).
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
        .filter(|k| !k.disabled() && !k.no_switch());
    calibrated.is_some_and(|k| {
        k.distance(raw) >= HELD_DISTANCE && (live(raw) || raw.abs_diff(k.bottom) < LIVE_MARGIN)
    })
}
