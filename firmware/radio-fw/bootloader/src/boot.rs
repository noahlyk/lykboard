//! What both bootloaders do first: look at the swap state, finish a swap that a power cut interrupted, and decide
//! whether the active image can be started.
//!
//! embassy-boot's swap exchanges ACTIVE and DFU page by page, recording progress in STATE after every page, so a
//! power cut at any moment resumes on the next reset. After a swap the new image runs once: unless the app calls
//! `mark_booted` (both apps do after a few seconds of healthy running) the next reset swaps back (trial boot).

use core::cell::RefCell;

use embassy_boot::{AlignedBuffer, BootLoader, BootLoaderConfig, State};
use embassy_nrf::nvmc::{Nvmc, PAGE_SIZE};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use radio_link::layout::{ACTIVE_LEN, ACTIVE_START};

pub type Flash = Mutex<NoopRawMutex, RefCell<Nvmc<'static>>>;

/// The flash controller, without `embassy_nrf::init`: that sets up the time driver and interrupts, which must not be
/// left running when the app starts. (The USB build calls `init` itself, after it has decided to stay, and resets
/// instead of jumping.)
pub fn flash() -> Flash {
    // SAFETY: nothing else in the bootloader uses NVMC, and the app has not started.
    let p = unsafe { embassy_nrf::Peripherals::steal() };
    Mutex::new(RefCell::new(Nvmc::new(p.NVMC)))
}

/// Swaps if asked (or resumes a swap), returns the state. `Err`: the state could not be read or a swap failed; the
/// caller still starts the active image if it looks valid.
pub fn prepare(flash: &Flash) -> Result<State, embassy_boot::BootError> {
    let config = BootLoaderConfig::from_linkerfile_blocking(flash, flash, flash);
    let mut boot = BootLoader::new(config);
    let mut buf = AlignedBuffer([0; PAGE_SIZE]);
    boot.prepare_boot(buf.as_mut())
}

fn word(at: u32) -> u32 {
    // SAFETY: inside the 1 MB flash, which is memory mapped and always readable.
    unsafe { core::ptr::read_volatile(at as *const u32) }
}

/// The active image's first two vector table words look like a stack pointer in RAM and a reset handler in the
/// active partition (a blank or half-written partition fails this).
pub fn active_valid() -> bool {
    let (sp, reset) = (word(ACTIVE_START), word(ACTIVE_START + 4));
    (0x2000_0000..=0x2004_0000).contains(&sp)
        && reset & 1 == 1
        && (ACTIVE_START..ACTIVE_START + ACTIVE_LEN).contains(&(reset & !1))
}

/// Starts the active image.
pub fn jump() -> ! {
    // SAFETY: `active_valid` was checked; no peripheral or interrupt was set up.
    unsafe { embassy_boot_nrf::BootLoader::<PAGE_SIZE>.load(ACTIVE_START) }
}

#[cfg_attr(feature = "usb", allow(dead_code))]
/// Nothing to start and nothing to do: wait for a reset (power cycle, the SWD probe).
pub fn park() -> ! {
    loop {
        cortex_m::asm::wfi();
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    cortex_m::peripheral::SCB::sys_reset()
}

#[cortex_m_rt::exception]
unsafe fn HardFault(_: &cortex_m_rt::ExceptionFrame) -> ! {
    cortex_m::peripheral::SCB::sys_reset()
}
