//! "Stay in DFU" request from the app to the bootloader, and why the app stopped itself.
//!
//! Both are carried across a software reset in the last 16 bytes of RAM, which neither linker script hands out. The
//! stop reason (`steno_common::diag::StopReason`) is for the next boot's diagnostics.

use steno_common::crash::{ResetCause, boot_requested};
use steno_common::diag::StopReason;
use steno_common::flash_layout::{BOOT_REQUEST_ADDR, BOOT_REQUEST_MAGIC, STOP_REASON_ADDR};

const fn word() -> *mut u32 {
    BOOT_REQUEST_ADDR as *mut u32
}

/// Records why the app is about to stop itself (overwrites an earlier reason). Call right before the reset.
pub fn note_stop(why: u8) {
    // SAFETY: STOP_REASON_ADDR is a word-aligned RAM word excluded from both memory.x files, used by this module only.
    unsafe { core::ptr::write_volatile(STOP_REASON_ADDR as *mut u32, StopReason(why).pack()) };
    cortex_m::asm::dsb();
}

/// [`note_stop`] with a detail byte (`StopReason::pack_detail`).
pub fn note_stop_detail(why: u8, detail: u8) {
    // SAFETY: as in `note_stop`.
    unsafe {
        core::ptr::write_volatile(
            STOP_REASON_ADDR as *mut u32,
            StopReason(why).pack_detail(detail),
        );
    }
    cortex_m::asm::dsb();
}

/// Reads and clears the reason the app last stopped itself and its detail byte (app, once at boot).
pub fn take_stop() -> (StopReason, u8) {
    // SAFETY: as in `note_stop`.
    unsafe {
        let w = core::ptr::read_volatile(STOP_REASON_ADDR as *const u32);
        core::ptr::write_volatile(STOP_REASON_ADDR as *mut u32, 0);
        StopReason::unpack_detail(w)
    }
}

/// Asks the bootloader to enter DFU mode and resets, recording `why` (`StopReason::BOOT_KEY`, `BOOT_COMMAND`,
/// `DFU_DETACH`). Never returns.
pub fn reboot_into_bootloader(why: u8) -> ! {
    note_stop(why);
    // SAFETY: BOOT_REQUEST_ADDR is word-aligned RAM excluded from both memory.x files, so nothing else uses it.
    unsafe { core::ptr::write_volatile(word(), BOOT_REQUEST_MAGIC) };
    cortex_m::asm::dsb();
    cortex_m::peripheral::SCB::sys_reset()
}

/// Withdraws any request (the app, before a reset that must start the app again).
pub fn clear() {
    // SAFETY: as above.
    unsafe { core::ptr::write_volatile(word(), 0) };
    cortex_m::asm::dsb();
}

/// Reads and clears the request (bootloader side). Never true after a power-on or brown-out reset
/// (`crash::boot_requested`).
pub fn take(cause: ResetCause) -> bool {
    // SAFETY: as above.
    let set = boot_requested(unsafe { core::ptr::read_volatile(word()) }, cause);
    clear();
    set
}
