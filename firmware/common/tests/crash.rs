//! The reset counter that keeps a crashing app from trapping the user: after repeated crashes the bootloader stays
//! in DFU mode.

use steno_common::crash::{CRASH_LIMIT, ResetCause, at_boot, count, record};

const POWER_ON: ResetCause = ResetCause {
    power_on: true,
    watchdog: false,
};
const SOFTWARE: ResetCause = ResetCause {
    power_on: false,
    watchdog: false,
};
const WATCHDOG: ResetCause = ResetCause {
    power_on: false,
    watchdog: true,
};

#[test]
fn ram_garbage_is_no_crash() {
    for word in [0, 0xFFFF_FFFF, 0xDEAD_BEEF, 0x1234_0005] {
        assert_eq!(count(word), 0, "{word:#x}");
        assert_eq!(count(record(word)), 1);
    }
}

#[test]
fn power_on_forgets_whatever_the_ram_holds() {
    let word = record(record(record(0)));
    assert_eq!(at_boot(word, POWER_ON), (0, false));
}

#[test]
fn repeated_panics_end_in_dfu_once_then_the_app_gets_another_go() {
    let mut word = 0;
    for n in 1..CRASH_LIMIT {
        word = record(word); // the app's panic or HardFault handler, then its reset
        let (w, dfu) = at_boot(word, SOFTWARE);
        assert!(!dfu, "crash {n}");
        word = w;
    }
    let (word, dfu) = at_boot(record(word), SOFTWARE);
    assert!(dfu);
    assert_eq!(count(word), 0);
}

#[test]
fn watchdog_resets_count_too() {
    let mut word = 0;
    for _ in 1..CRASH_LIMIT {
        let (w, dfu) = at_boot(word, WATCHDOG);
        assert!(!dfu);
        word = w;
    }
    assert!(at_boot(word, WATCHDOG).1);
}

#[test]
fn a_plain_reset_does_not_count() {
    let word = record(0);
    for _ in 0..10 {
        assert_eq!(at_boot(word, SOFTWARE), (word, false));
    }
}

#[test]
fn a_boot_request_counts_once_and_never_after_power_on() {
    use steno_common::crash::boot_requested;
    use steno_common::flash_layout::BOOT_REQUEST_MAGIC;
    assert!(boot_requested(BOOT_REQUEST_MAGIC, SOFTWARE));
    // the watchdog after a request (the bootloader cleared the word, so it is not seen twice either way)
    assert!(boot_requested(BOOT_REQUEST_MAGIC, WATCHDOG));
    // power-on or brown-out: the RAM may still hold the magic after a short dip, it is no request
    assert!(!boot_requested(BOOT_REQUEST_MAGIC, POWER_ON));
    for word in [0, 0xFFFF_FFFF, BOOT_REQUEST_MAGIC ^ 1, !BOOT_REQUEST_MAGIC] {
        assert!(!boot_requested(word, SOFTWARE), "{word:#x}");
    }
}
