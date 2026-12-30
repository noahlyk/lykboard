//! The scan's hot code in the ITCM RAM (16 KB at 0x0000_0000: CPU only, no wait states, not behind the instruction
//! cache).
//!
//! The app runs from flash at 7 wait states through an 8 KB instruction cache that every task shares. What the scan
//! runs on every pass, whoever ran before it, sits in section `.itcm` instead (`memory.x`): linked for the ITCM,
//! stored in flash after `.rodata`, copied by [`load`] at boot. In it: the stepped ADC scan with the filter of each
//! step's keys (`scan::Scanner::scan_stepped` and its callback), the rapid-trigger engine (`crate::hot`) and
//! everything a pass does after its scan (`crate::scan_pass`), the scan timer's interrupt and the filter of its scans
//! (`crate::sampler`), except the stages of a pass that does not rest and a
//! few rare branches, which are functions of their own in flash so that the rest fits (`firmware/README.md`, round
//! four). The linker makes the long calls between the two (veneers).
//!
//! Nothing in `.itcm` may be called before [`load`]; `main` calls it first thing. UNVERIFIED on hardware.

use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};

unsafe extern "C" {
    /// `.itcm` where it runs (start, end) and where it is stored in flash (`memory.x`).
    static mut __sitcm: u32;
    static __eitcm: u32;
    static __siitcm: u32;
}

/// CM7_ITCMCR (ARMv7-M implementation defined, Cortex-M7 TRM): bit 0 enables the ITCM. The STM32F7 comes out of
/// reset with both TCMs on (the DTCM is the RAM this very code's statics are in); set all the same.
const ITCMCR: *mut u32 = 0xE000_EF90 as *mut u32;

/// Bytes of the ITCM in use.
pub fn used() -> u32 {
    addr_of!(__eitcm) as u32 - addr_of!(__sitcm) as u32
}

/// Copies `.itcm` from flash and reads it back. Panics (a counted crash, the bootloader's business after that) when
/// the copy does not read back: running on would jump into whatever the ITCM holds.
#[allow(unsafe_code)]
pub fn load() {
    let words = used() as usize / 4;
    // SAFETY: the linker symbols bound a region of the ITCM that nothing else uses (memory.x: only `.itcm` is
    // placed there, from 0x20 up, so no address here is 0) and its image in flash; word aligned (ALIGN(4)). No code
    // in it runs before this returns.
    unsafe {
        write_volatile(ITCMCR, read_volatile(ITCMCR) | 1);
        cortex_m::asm::dsb();
        cortex_m::asm::isb();
        let (dst, src) = (addr_of_mut!(__sitcm), addr_of!(__siitcm));
        for i in 0..words {
            write_volatile(dst.add(i), read_volatile(src.add(i)));
        }
        cortex_m::asm::dsb();
        cortex_m::asm::isb();
        for i in 0..words {
            assert!(
                read_volatile(dst.add(i)) == read_volatile(src.add(i)),
                "the ITCM does not hold the code copied to it"
            );
        }
    }
}
