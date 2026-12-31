//! State placed in SRAM1/SRAM2 (section `.sram`, memory.x) instead of the DTCM.
//!
//! The DTCM (64 KB, CPU only, no wait states) is for what the scan loop touches every 125 us: the scan buffers' users,
//! the filter and calibration (`Frontend`), the rapid-trigger engine, the keyboard. Everything else (the keymaps of the
//! six slots, the measurement mode, the steno link, the LED state, the USB descriptors, the vendor and fault counters)
//! sits here: SRAM is reached over the bus matrix with wait states, behind the 8 KB data cache
//! (`lykboard_board::cache`), which is fine for state touched a few times per scan or per request. Not the DMA buffers:
//! those are `.dma`, ahead of this section and kept out of the cache (see `scan.rs`). Interrupts may use these statics
//! like any other RAM.

/// `place!(NAME: Type = init)`: a `'static` in `.sram`, written once here, as `&'static mut Type`. Each use site may
/// run once (the second run would alias the first reference), which `main` guarantees.
macro_rules! place {
    ($name:ident : $t:ty = $init:expr) => {{
        #[unsafe(link_section = ".sram")]
        static mut $name: core::mem::MaybeUninit<$t> = core::mem::MaybeUninit::uninit();
        // SAFETY: the macro is expanded once, in code that runs once at boot, so this is the only reference to the
        // static; `.sram` is NOLOAD (not initialised by the loader), hence the write before the reference is used.
        #[allow(unsafe_code)]
        unsafe {
            (*core::ptr::addr_of_mut!($name)).write($init)
        }
    }};
}
pub(crate) use place;
