//! Crash counting across resets, so that an app that keeps crashing cannot trap the user in a reset loop.
//!
//! One word of RAM that no linker script hands out (`flash_layout::CRASH_COUNT_ADDR`) survives a reset but not a
//! power cycle. The app's panic and HardFault handlers add one before they reset ([`record`]); a watchdog reset
//! cannot run code, so the bootloader adds it from the reset flags ([`at_boot`]). At [`CRASH_LIMIT`] the
//! bootloader stays in DFU mode, once: the next reset or replug tries the app again. The app clears the word after
//! [`HEALTHY_MS`] of running, so only crashes in quick succession add up.

/// Crashes in a row after which the bootloader stays in DFU mode.
pub const CRASH_LIMIT: u16 = 3;
/// The app counts as healthy after running this long.
pub const HEALTHY_MS: u32 = 10_000;
/// Independent watchdog period at the nominal 32 kHz LSI.
///
/// The LSI runs 17 to 47 kHz, so the real period is 2.7 to
/// 7.5 s: longer than any flash sector erase (the CPU stalls through it) with the watchdog fed just before.
pub const WATCHDOG_TIMEOUT_US: u32 = 4_000_000;

const TAG: u32 = 0xC4A5_0000;

/// What the reset flags (RCC_CSR) say about the reset that just happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResetCause {
    /// Power-on or brown-out: the RAM word is garbage.
    pub power_on: bool,
    /// The independent watchdog fired.
    pub watchdog: bool,
}

/// Crashes recorded in `word` (0 for anything this module did not write).
pub const fn count(word: u32) -> u16 {
    if word & 0xFFFF_0000 == TAG {
        word as u16
    } else {
        0
    }
}

/// The word with one more crash.
pub const fn record(word: u32) -> u32 {
    TAG | count(word).saturating_add(1) as u32
}

/// The bootloader's reading of the app's "stay in DFU" word (`flash_layout::BOOT_REQUEST_ADDR`).
///
/// Set by DFU DETACH, Fn+B or `lykboard-calib bootloader` right before a software reset. It counts only across a reset with the supply
/// up: after a power-on or brown-out the RAM holds garbage, or after a short dip whatever it held before, so it never
/// counts then. The bootloader clears the word at every boot, so a request is used once.
pub const fn boot_requested(word: u32, cause: ResetCause) -> bool {
    !cause.power_on && word == crate::flash_layout::BOOT_REQUEST_MAGIC
}

/// The bootloader's decision: the word to leave behind, and whether to stay in DFU mode.
pub const fn at_boot(word: u32, cause: ResetCause) -> (u32, bool) {
    if cause.power_on {
        return (0, false);
    }
    let word = if cause.watchdog { record(word) } else { word };
    if count(word) >= CRASH_LIMIT {
        (0, true)
    } else {
        (word, false)
    }
}
