//! STM32F723 support shared by the app and the bootloader.
//!
//! - `clocks`: the embassy RCC configuration built from `steno_common::clocks`.
//! - `usb`: an embassy-usb driver for OTG_HS with the F723's internal UTMI PHY, including the PHY controller set-up
//!   that embassy-stm32 0.6 does not do for this chip.
//! - `bootkey`: reads the bootloader key once, straight after reset, before any HAL set-up.
//! - `leds`: the LED chain's SPI1 data line and the LED_EN load switch.
//! - `pins`: unused pins to analog mode.
//! - `pvd`: the brown-out guard on the programmable voltage detector (no option bytes).
//! - `cache`: the data cache, with the DMA buffers, the boot words and the settings store kept out of it (MPU).
//! - `boot_request`: the RAM word that asks the bootloader to stay in DFU mode after a reset.
//! - `watchdog`: the independent watchdog and the crash counter.
//! - `swd` (feature `wireless`): the SWD port to the radio module, for flashing it from the F723.
//! - `wireless` (feature `wireless`): the wireless revision's pins, ADC extras, backup word and Stop mode.
//! - `tasktime` (feature `tasktime`): per-task executor poll times (the executor's trace hooks).

#![no_std]
// Same pedantic opt-outs as common/src/lib.rs.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::float_cmp,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::map_unwrap_or,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::redundant_closure_for_method_calls,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self
)]

pub mod boot_request;
pub mod bootkey;
pub mod brain_link;
pub mod cache;
pub mod clocks;
pub mod leds;
#[cfg(feature = "led-stb")]
pub mod leds_tim;
pub mod pins;
pub mod pvd;
#[cfg(feature = "wireless")]
pub mod swd;
#[cfg(feature = "tasktime")]
pub mod tasktime;
pub mod usb;
pub mod watchdog;
#[cfg(feature = "wireless")]
pub mod wireless;

/// Busy-waits `us` microseconds at `cpu_hz` (approximate: cortex_m::asm::delay counts at least that many cycles).
pub fn delay_us(us: u32, cpu_hz: u32) {
    cortex_m::asm::delay((cpu_hz / 1_000_000).max(1) * us);
}
