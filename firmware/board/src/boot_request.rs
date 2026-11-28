//! "Stay in DFU" request from the app to the bootloader, carried across a software reset in the last 16 bytes of
//! RAM, which neither linker script hands out.

use steno_common::flash_layout::{BOOT_REQUEST_ADDR, BOOT_REQUEST_MAGIC};

const fn word() -> *mut u32 {
    BOOT_REQUEST_ADDR as *mut u32
}

/// Asks the bootloader to enter DFU mode and resets. Never returns.
pub fn reboot_into_bootloader() -> ! {
    // SAFETY: BOOT_REQUEST_ADDR is word-aligned RAM excluded from both memory.x files, so nothing else uses it.
    unsafe { core::ptr::write_volatile(word(), BOOT_REQUEST_MAGIC) };
    cortex_m::asm::dsb();
    cortex_m::peripheral::SCB::sys_reset()
}

/// Reads and clears the request (bootloader side).
pub fn take() -> bool {
    // SAFETY: as above.
    unsafe {
        let set = core::ptr::read_volatile(word()) == BOOT_REQUEST_MAGIC;
        core::ptr::write_volatile(word(), 0);
        set
    }
}
