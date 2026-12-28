//! Brown-out guard on the programmable voltage detector, no option bytes (`steno_common::pvd` has the level and the
//! rules).
//!
//! `enable` turns the detector on at `pvd::LEVEL` and arms its interrupt at the highest priority. On a trip the
//! handler never returns: flash locked, core on the HSI, LED supply off, the stop reason `BROWN_OUT` recorded (with the
//! LED estimate on the wire, `leds::ON_WIRE`), then a reset once VDD has been back above the level for
//! `pvd::STEADY_MS` (the watchdog fed meanwhile). If VDD keeps falling the power-down reset ends it.

use embassy_stm32::interrupt::Priority;
use embassy_stm32::interrupt::typelevel::{Binding, Handler, Interrupt, PVD};
use embassy_stm32::pac;
use steno_common::clocks::SYSCLK_HZ;
use steno_common::pvd::{self, Recovery};

/// HSI: what the core runs on while it waits.
const HSI_HZ: u32 = 16_000_000;
/// One look at the detector every millisecond while waiting.
const POLL_US: u32 = 1000;

/// Bind with `bind_interrupts!(struct Irqs { PVD => lykboard_board::pvd::InterruptHandler; })`.
pub struct InterruptHandler;

impl Handler<PVD> for InterruptHandler {
    unsafe fn on_interrupt() {
        safe_state()
    }
}

/// Turns the detector on and arms it. False (and not armed) when VDD already reads below the level once it has
/// settled (`pvd::arm`): the next boot checks again.
pub fn enable(_irq: impl Binding<PVD, InterruptHandler>) -> bool {
    pac::RCC.apb1enr().modify(|w| w.set_pwren(true));
    pac::PWR
        .cr1()
        .modify(|w| w.0 = pvd::cr1_with(w.0, pvd::LEVEL));
    // at most SYSCLK; the battery clock is slower, so this only waits longer
    crate::delay_us(pvd::SETTLE_US, SYSCLK_HZ);
    if !pvd::arm(pac::PWR.csr1().read().pvdo()) {
        return false;
    }
    // EXTI line 16 = the PVD output, rising edge = VDD falling through the level
    pac::EXTI
        .rtsr(0)
        .modify(|w| w.set_line(pvd::EXTI_LINE, true));
    pac::EXTI
        .ftsr(0)
        .modify(|w| w.set_line(pvd::EXTI_LINE, false));
    pac::EXTI.pr(0).write(|w| w.set_line(pvd::EXTI_LINE, true));
    pac::EXTI
        .imr(0)
        .modify(|w| w.set_line(pvd::EXTI_LINE, true));
    PVD::unpend();
    PVD::set_priority(Priority::P0);
    // SAFETY: the handler is bound (`_irq`) and touches no state shared with other code; it never returns.
    unsafe { PVD::enable() };
    // a dip during the set-up: the edge may have come before the line was unmasked
    if pac::PWR.csr1().read().pvdo() {
        safe_state();
    }
    true
}

/// VDD is below the level: stop everything that is out of spec there and wait for a good supply. Never returns.
fn safe_state() -> ! {
    cortex_m::interrupt::disable();
    // No more flash writes: a locked controller ignores program and erase until it is unlocked with its keys, which
    // nothing does from here. A program or erase already running cannot be stopped.
    pac::FLASH.cr().modify(|w| w.set_lock(true));
    // 16 MHz from the HSI: within spec down to 1.7 V with the wait states already set for 216 MHz (more is fine).
    pac::RCC.cr().modify(|w| w.set_hsion(true));
    while !pac::RCC.cr().read().hsirdy() {}
    pac::RCC
        .cfgr()
        .modify(|w| w.set_sw(pac::rcc::vals::Sw::HSI));
    while pac::RCC.cfgr().read().sws() != pac::rcc::vals::Sw::HSI {}
    // the biggest load off the rail (the reset would do it too)
    crate::leds::force_off();
    // the next boot's diagnostics: a brown-out, and how much the LEDs were asked to draw then
    crate::boot_request::note_stop_detail(
        steno_common::diag::StopReason::BROWN_OUT,
        crate::leds::ON_WIRE.load(core::sync::atomic::Ordering::Relaxed),
    );
    pac::EXTI.pr(0).write(|w| w.set_line(pvd::EXTI_LINE, true));
    let mut recovery = Recovery::new();
    loop {
        crate::watchdog::pet();
        crate::delay_us(POLL_US, HSI_HZ);
        if recovery.step(pac::PWR.csr1().read().pvdo(), POLL_US) {
            cortex_m::peripheral::SCB::sys_reset();
        }
    }
}
