//! The keyboard radio module's bootloader (`lykboard-boot`): swap what the app staged, start the app. Compiled only,
//! never run on a chip.
//!
//! No USB here (the module's USB pins are not wired): the staging happens in the app over the F723 link
//! (`radio_link::update`). A blank or broken active image with nothing staged leaves the module parked until the SWD
//! probe flashes it (`radio-fw/README.md`).

#![no_std]
#![no_main]
// Same pedantic opt-outs as steno-common.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::missing_panics_doc,
    clippy::must_use_candidate
)]

mod boot;

#[cortex_m_rt::entry]
fn main() -> ! {
    let flash = boot::flash();
    // a failed prepare (state unreadable) still starts the active image when it looks valid
    let _ = boot::prepare(&flash);
    if boot::active_valid() {
        boot::jump()
    }
    boot::park()
}
