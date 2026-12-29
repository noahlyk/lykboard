//! The data cache, with what another bus master or a reset must see kept out of it by the MPU.
//!
//! The M7's data cache was off: every load from SRAM1/SRAM2 (the stack, the steno state, the keymaps) and from flash
//! (constants, tables) went over the bus matrix without a cache, and the scan's work per pass is mostly such loads.
//! On, the default memory map makes SRAM write-back and flash write-through cacheable; three MPU regions keep out
//! what must not be cached:
//!
//! 1. `.dma` (memory.x, 4 KB at the start of SRAM): the ADC, LED and brain DMA buffers. A cached line would hide what a
//!    DMA wrote (stale ADC readings) or keep a write from a DMA that reads (a frame sent half old).
//! 2. The boot words at the top of RAM (`flash_layout::BOOT_REQUEST_ADDR`, 16 bytes, the region 32): a write-back line
//!    would be lost by the reset that the bootloader must read them after (DFU request, crash count, stop reason).
//! 3. The settings store's two flash sectors (`flash_layout::STORE`, 32 KB): a page read after an erase and a write must
//!    come from the flash, not from a line cached before.
//!
//! Everything else the DMAs touch is in `.dma` (memory.x says so; `app/src/scan.rs`, `leds.rs`, `steno.rs`); the USB
//! core works from its own FIFOs and the radio UART by interrupt. The DTCM is never cached. UNVERIFIED on hardware.

use core::ptr::addr_of;

use cortex_m::peripheral::{CPUID, MPU, SCB};
use steno_common::flash_layout::{BOOT_REQUEST_ADDR, STORE};

unsafe extern "C" {
    /// Start and end of `.dma` (memory.x).
    static __sdma: u32;
    static __edma: u32;
}

/// The `.dma` region's size (memory.x pads the section to it and checks it fits).
pub const DMA_REGION_SIZE: u32 = 4096;
const BOOT_WORDS: u32 = BOOT_REQUEST_ADDR & !31;

const _: () = assert!(STORE.size().is_power_of_two() && STORE.start.is_multiple_of(STORE.size()));
const _: () = assert!(BOOT_REQUEST_ADDR + 16 <= BOOT_WORDS + 32);

/// RASR fields (ARMv7-M MPU).
const XN: u32 = 1 << 28;
const AP_FULL: u32 = 0b011 << 24;
/// Normal memory, not cacheable (TEX 001, C 0, B 0).
const NORMAL_UNCACHED: u32 = 0b001 << 19;
const SHAREABLE: u32 = 1 << 18;
const RASR_ENABLE: u32 = 1;
/// MPU_CTRL: on, and the default memory map for every address no region covers.
const CTRL_ENABLE: u32 = 1;
const CTRL_PRIVDEFENA: u32 = 1 << 2;

const fn rasr(size: u32, attrs: u32) -> u32 {
    attrs | ((size.trailing_zeros() - 1) << 1) | RASR_ENABLE
}

/// The MPU regions above, then the data cache on (it is invalidated first). Call once, early in `main`, before any
/// DMA runs.
pub fn enable_dcache(mpu: &mut MPU, scb: &mut SCB, cpuid: &mut CPUID) {
    // linker symbols: only their addresses are used
    let (start, end) = (addr_of!(__sdma) as u32, addr_of!(__edma) as u32);
    // memory.x guarantees both; without them the region would leave a DMA buffer cached
    if !start.is_multiple_of(DMA_REGION_SIZE) || end - start > DMA_REGION_SIZE {
        return;
    }
    let regions = [
        (
            start,
            rasr(DMA_REGION_SIZE, XN | AP_FULL | NORMAL_UNCACHED | SHAREABLE),
        ),
        (
            BOOT_WORDS,
            rasr(32, XN | AP_FULL | NORMAL_UNCACHED | SHAREABLE),
        ),
        (
            STORE.start,
            rasr(STORE.size(), XN | AP_FULL | NORMAL_UNCACHED),
        ),
    ];
    cortex_m::asm::dmb();
    // SAFETY: the MPU is reprogrammed with interrupts running but nothing cached yet (the data cache is off until the
    // end), and every region only takes caching away; the default map stays for everything else (PRIVDEFENA).
    unsafe {
        mpu.ctrl.write(0);
        for (n, (base, attrs)) in regions.into_iter().enumerate() {
            mpu.rnr.write(n as u32);
            mpu.rbar.write(base);
            mpu.rasr.write(attrs);
        }
        mpu.ctrl.write(CTRL_ENABLE | CTRL_PRIVDEFENA);
    }
    cortex_m::asm::dsb();
    cortex_m::asm::isb();
    scb.enable_dcache(cpuid);
}
