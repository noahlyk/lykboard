//! The independent watchdog and the crash counter (`steno_common::crash`).
//!
//! The watchdog runs from its own LSI clock and, once started, stops only at a reset, so the bootloader (which is
//! always entered through a reset) never runs with it.

use embassy_stm32::pac;
use embassy_stm32::peripherals::IWDG;
use embassy_stm32::wdg::IndependentWatchdog;
use steno_common::crash::{self, ResetCause, WATCHDOG_TIMEOUT_US};
use steno_common::diag::pack_cause;
use steno_common::flash_layout::{CRASH_COUNT_ADDR, RESET_CAUSE_ADDR};

const fn word() -> *mut u32 {
    CRASH_COUNT_ADDR as *mut u32
}

fn read() -> u32 {
    // SAFETY: a word-aligned RAM word excluded from both memory.x files, used by this module only.
    unsafe { core::ptr::read_volatile(word()) }
}

fn write(v: u32) {
    // SAFETY: as in `read`.
    unsafe { core::ptr::write_volatile(word(), v) };
    cortex_m::asm::dsb();
}

/// Starts the watchdog (app). It stands still while a debugger halts the core.
pub fn start(iwdg: embassy_stm32::Peri<'static, IWDG>) {
    pac::DBGMCU.apb1fzr().modify(|w| w.set_iwdg(true));
    IndependentWatchdog::new(iwdg, WATCHDOG_TIMEOUT_US).unleash();
}

/// Feeds the watchdog (does nothing when it was never started).
pub fn pet() {
    pac::IWDG
        .kr()
        .write(|w| w.set_key(pac::iwdg::vals::Key::RESET));
}

/// A panic or a fault (`why`: `StopReason::PANIC` or `FAULT`): count it, record it and reset. Never returns.
pub fn crash_reset(why: u8) -> ! {
    // the LED supply goes off first (the reset would do it too)
    crate::leds::force_off();
    write(crash::record(read()));
    crate::boot_request::note_stop(why);
    cortex_m::peripheral::SCB::sys_reset()
}

/// The app has run long enough: earlier crashes no longer add up.
pub fn healthy() {
    write(0);
}

/// Bootloader, once per reset, first: reads and clears the reset flags and leaves them for the app (`diag`).
pub fn reset_cause_at_boot() -> ResetCause {
    let csr = pac::RCC.csr().read();
    pac::RCC.csr().modify(|w| w.set_rmvf(true));
    // the app reads the flags from here (`diag`); the word is in the RAM kept out of both memory.x files
    // SAFETY: a word-aligned reserved RAM word (flash_layout::RESET_CAUSE_ADDR), written here only.
    unsafe { core::ptr::write_volatile(RESET_CAUSE_ADDR as *mut u32, pack_cause(csr.0)) };
    ResetCause {
        power_on: csr.porrstf() || csr.borrstf(),
        watchdog: csr.wdgrstf(),
    }
}

/// Bootloader, once per reset: true when the app has crashed so often that the bootloader should stay in DFU mode.
pub fn crash_loop_at_boot(cause: ResetCause) -> bool {
    let (next, stay) = crash::at_boot(read(), cause);
    write(next);
    stay
}
