//! Bootloader-entry key decision (key R1C1, read on its mux output before anything else runs).
//!
//! With a valid calibration page the key counts as held past half its travel, and the reading must be one a working
//! sensor can give (an unfitted or dead sensor reads at a rail and must not send every boot to the bootloader).
//! Without a calibration for the key (no page, the key disabled, or marked as having no switch) it never counts as
//! held: the rest level is not known, and a resting magnet can sit far from mid-scale (the first board's R1C1 rests at about 967 counts, 1081
//! from mid-scale), which the old "far from mid-scale = held" rule took for a press and so stopped at the bootloader
//! on most plug-ins (2026-12-23). An uncalibrated board reaches the bootloader through DFU detach from the running
//! image (`cargo fw-flash`), the crash-loop rule, SWD or the BOOT0 pads.
//!
//! The bootloader does not trust one reading ([`held_confirmed`]): it switches the sensor rail on, waits
//! [`RAIL_SETTLE_MS`], and needs [`CONFIRM_READS`] readings [`CONFIRM_GAP_MS`] apart, every one held and all within
//! [`MAX_WANDER`] of each other. A sensor whose supply is still coming up reads low, and R1C1 rests above its bottom,
//! so a low reading looks like a press: the old single reading about 1 ms after a reset sent switch cycles on USB to
//! the bootloader (2026-12-29: the switch's off on USB is a Stop-mode wait and a system reset, after which the rail
//! took about 10 ms to come up through its soft start). The first reading that is not held ends the check, so a
//! normal boot costs one reading.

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
/// Wait after the bootloader drives SENS_OFF low.
///
/// The sensor rail (Q703 through R713, well under a millisecond), the sensors' own start-up and the key's 2.2 k /
/// 22 nF filter (48 us) are all done long before this.
pub const RAIL_SETTLE_MS: u32 = 20;
/// Readings a hold needs ([`held_confirmed`]), [`CONFIRM_GAP_MS`] apart: the first and the last 100 ms apart.
pub const CONFIRM_READS: u32 = 6;
pub const CONFIRM_GAP_MS: u32 = 20;
/// Largest spread of the confirming readings, in travel (of `TRAVEL_FULL`).
///
/// A finger holding the key moves it far less in 100 ms; a supply still ramping moves it across the whole travel in a few milliseconds.
pub const MAX_WANDER: u16 = TRAVEL_FULL / 4;

const fn live(raw: u16) -> bool {
    raw >= LIVE_MARGIN && raw <= ADC_MAX - LIVE_MARGIN
}

fn calibration(page_bytes: &[u8], key: usize) -> Option<KeyCal> {
    CalPage::deserialize(page_bytes)
        .ok()
        .and_then(|p| p.keys.get(key).copied())
        .filter(|k| !k.disabled() && !k.no_switch())
}

fn cal_held(k: KeyCal, raw: u16) -> bool {
    k.distance(raw) >= HELD_DISTANCE && (live(raw) || raw.abs_diff(k.bottom) < LIVE_MARGIN)
}

/// One reading of the bootloader key (the rule of each reading in [`held_confirmed`]).
pub fn held(raw: u16, page_bytes: &[u8]) -> bool {
    key_held(raw, page_bytes, BOOT_KEY)
}

/// The same rule for any key (the recovery combo uses it).
pub fn key_held(raw: u16, page_bytes: &[u8], key: usize) -> bool {
    calibration(page_bytes, key).is_some_and(|k| cal_held(k, raw))
}

/// The bootloader's decision on the key.
///
/// `read(n)` gives reading `n` (0 first): before reading 0 it switches the sensor rail on and waits
/// [`RAIL_SETTLE_MS`], before each later one it waits [`CONFIRM_GAP_MS`]. Held when [`CONFIRM_READS`] readings are
/// each held and spread over at most [`MAX_WANDER`] of travel. Stops at the first reading that says otherwise; never
/// calls `read` without a calibration for the key (it can never count as held then).
pub fn held_confirmed(page_bytes: &[u8], mut read: impl FnMut(u32) -> u16) -> bool {
    let Some(k) = calibration(page_bytes, BOOT_KEY) else {
        return false;
    };
    let (mut near, mut far) = (u16::MAX, 0);
    for n in 0..CONFIRM_READS {
        let raw = read(n);
        if !cal_held(k, raw) {
            return false;
        }
        let d = k.distance(raw);
        (near, far) = (near.min(d), far.max(d));
        if far - near > MAX_WANDER {
            return false;
        }
    }
    true
}
