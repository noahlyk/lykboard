//! The WASD fast path (`wasd.rs`) in a build without the lock on the host's frames or without the vendor commands that
//! switch it: never on.

use crate::{Pass, Shared};
use steno_common::diag::{DiagMeter, DiagWasd};
use steno_common::gamepad::GamepadReport;
use steno_common::hid::NkroReport;
use steno_common::keymap::Reports;

pub const fn init() {}
pub const fn visit() {}
pub const fn any() -> bool {
    false
}
pub const fn armed() -> bool {
    false
}
pub const fn has_pad() -> bool {
    false
}
pub const fn metering() -> bool {
    false
}
#[cfg(feature = "sof_follow")]
pub const fn switched_on() -> bool {
    false
}
#[cfg(feature = "sof_follow")]
pub const fn aim() -> Option<(u32, u32)> {
    None
}
pub const fn holds_typer() -> bool {
    false
}
pub const fn rapid_trigger(_: &mut Shared, _: bool, _: &mut Reports, _: &mut GamepadReport) {}
pub const fn close(_: &mut Shared, _: &mut Reports, _: &mut GamepadReport) {}
pub const fn recheck(_: &Shared) {}
pub const fn drop_keys() {}
pub fn give(_: &Reports, _: impl FnOnce()) -> bool {
    false
}
pub const fn in_fifo(_: u32) {}
pub const fn taken(_: u32) {}
pub const fn written(_: &NkroReport, _: u32, _: u32) {}
pub const fn end_of_pass(_: &Pass, _: bool, _: u32) {}
pub fn diag() -> DiagWasd {
    DiagWasd::default()
}
pub fn meter() -> DiagMeter {
    DiagMeter::default()
}
