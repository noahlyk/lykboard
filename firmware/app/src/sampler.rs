//! The timer-driven scan (`steno_common::sampler`): TIM8's compare interrupt runs the scan's steps, whole scans land
//! in a ring, the scan task consumes them.
//!
//! TIM8 counts the core clock (216 MHz) with a period of exactly one scan period (27,000 ticks = 125 us). Compare 1
//! fires at the start of every period and the handler starts a scan; each handler then moves the compare to where the
//! step it started will have converted, counted from that step's SWSTART (`sampler::next_compare`), so a scan is nine
//! short interrupts (about 1.7 us each, 1 us of that the mux settle time) instead of 50 us of polling in the scan
//! task, and lasts 8 x (settle + conversions + the interrupt's own work): about 46 us (`sampler::CHAIN_NS`). The handler has the highest
//! priority: every other interrupt is put one level below it (`init`), so no task's poll and no other handler delays
//! a sample; only code that masks interrupts does (the short critical sections of the executor and the drivers; a
//! flash erase stalls the whole chip, as before).
//!
//! The handler touches the mux selects, the ADCs' start bits, the DMA flags, the strobe and its own statics; nothing
//! the tasks hold. The scan task reads the ring (`key`) and the counters. While the timer runs the task must leave
//! the `Scanner` alone (`start` and `stop` take it), and the radio board's injected conversion on ADC1 may only
//! start in the quiet part of a period (`quiet`).
//!
//! While the WASD fast path is armed (`crate::wasd`) a scan's last interrupt goes on to read four keys again: about
//! 8 us more, on the injected channels, beside the scan's sequences and their DMA.
//!
//! **Fallback.** The scan task's loop is still there and is what runs when the timer does not: before the first scan,
//! on the cell's slower tiers, with the bench flag (`lykboard-calib diag sampler loop`), after a step of a timer scan
//! never finished or no sample came for 2 ms (then until the next power-up), and for the whole power-up after a
//! watchdog reset or a crash. UNVERIFIED on hardware: the timer, its interrupt and everything timed here.

use core::mem::MaybeUninit;
use core::ptr::{addr_of, addr_of_mut};
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, Ordering::Relaxed};

use embassy_stm32::interrupt;
use embassy_stm32::interrupt::{InterruptExt, Priority};
use embassy_stm32::pac;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use steno_common::diag::{DiagSampler, sampler_flags};
use steno_common::frontend::{Frontend, Stepped};
use steno_common::keytable::{NUM_KEYS, SCAN_STEPS};
use steno_common::sampler::{
    Chain, Next, PERIOD_TICKS, RING, WAKE_STEPS, next_compare, periods, slot_of,
};
use steno_common::scan::step_keys_of;
#[cfg(feature = "sof_follow")]
use steno_common::sof::Steer;

use crate::scan::{ChainHw, Scanner};

/// TIM8 (RM0431 memory map) and its registers' offsets, as `board/src/leds_tim.rs` writes TIM1's.
const TIM8: usize = 0x4001_0400;
const CR1: usize = 0x00;
const DIER: usize = 0x0C;
const SR: usize = 0x10;
const EGR: usize = 0x14;
const CCMR1: usize = 0x18;
const CCER: usize = 0x20;
const CNT: usize = 0x24;
const PSC: usize = 0x28;
const ARR: usize = 0x2C;
const CCR1: usize = 0x34;
const CR1_CEN: u32 = 1;
const DIER_CC1IE: u32 = 1 << 1;
const EGR_UG: u32 = 1;

/// NVIC priority bytes (ARMv7-M B3.4): one a line. The F723 has 104 lines; a byte past them reads as zero and
/// ignores writes.
const NVIC_IPR: *mut u8 = 0xE000_E400 as *mut u8;
const NVIC_LINES: usize = 104;
/// The level below the highest (4 priority bits, in the byte's high nibble).
const PRIORITY_BELOW: u8 = 1 << 4;

#[allow(unsafe_code)]
fn reg_write(off: usize, v: u32) {
    // SAFETY: a TIM8 register; the timer is this module's alone (`init` takes the peripheral).
    unsafe { ((TIM8 + off) as *mut u32).write_volatile(v) }
}

#[allow(unsafe_code)]
fn reg_read(off: usize) -> u32 {
    // SAFETY: as `reg_write`.
    unsafe { ((TIM8 + off) as *const u32).read_volatile() }
}

/// The ring: a row a scan, readings by key index. Written by the handler (the row of the scan in flight), read by the
/// scan task (rows of whole scans, and the steps of the one in flight that `STEPS` says are in). In SRAM, not the
/// DTCM (4.9 KB; `sram.rs`): only the CPU touches it, so the data cache is right for it. Not initialised by the
/// loader: `init` zeroes it.
#[unsafe(link_section = ".sram")]
static mut RING_BUF: MaybeUninit<[[u16; NUM_KEYS]; RING]> = MaybeUninit::uninit();
/// The cycle counter at each scan's first interrupt, by row.
static STARTS: [AtomicU32; RING] = [const { AtomicU32::new(0) }; RING];
static mut CHAIN: Chain = Chain::new();
/// Whole scans since `start` (wrapping), and the steps of the next one that are in its row.
static DONE: AtomicU32 = AtomicU32::new(0);
static STEPS: AtomicU8 = AtomicU8::new(0);
/// A scan is between its first interrupt and its last.
static IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);
/// 0, or 1 + the ADC whose step never finished (the handler stopped the timer).
static FAULT: AtomicU8 = AtomicU8::new(0);
static WAKE: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// `sampler_flags` that keep the timer off (`SWITCHED_OFF` is the bench flag's, read where it lives).
static OFF: AtomicU8 = AtomicU8::new(sampler_flags::AFTER_RESET);
static FAULT_ADC: AtomicU8 = AtomicU8::new(0);
static STARTS_N: AtomicU16 = AtomicU16::new(0);
static FAULTS: AtomicU16 = AtomicU16::new(0);
static SILENCES: AtomicU16 = AtomicU16::new(0);
static SINCE_MS: AtomicU32 = AtomicU32::new(0);
static MISSED: AtomicU32 = AtomicU32::new(0);
static LOST: AtomicU32 = AtomicU32::new(0);
static MERGED: AtomicU32 = AtomicU32::new(0);
static BACKLOG_MAX: AtomicU32 = AtomicU32::new(0);
/// Cycles.
static JITTER_MAX: AtomicU32 = AtomicU32::new(0);
static CHAIN_MAX: AtomicU32 = AtomicU32::new(0);
static CHAIN_AVG: AtomicU32 = AtomicU32::new(0);
static HANDLER_MAX: AtomicU32 = AtomicU32::new(0);
/// The cycle counter at the last scan's first interrupt, and whether there was one since `start`.
static LAST_START: AtomicU32 = AtomicU32::new(0);
/// The scan's start is steered (`steer`; `STEER` is the interrupt's, and the scan task's with interrupts masked).
#[cfg(feature = "sof_follow")]
static STEERING: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "sof_follow")]
static mut STEER: Steer = Steer::new();
static STARTED: AtomicBool = AtomicBool::new(false);
/// The cycle counter at the last scan's last interrupt.
static LAST_END: AtomicU32 = AtomicU32::new(0);
/// The cycle counter at the entry of the interrupt that last woke the scan task (`WAKE`).
static WORD_AT: AtomicU32 = AtomicU32::new(0);

/// TIM8's compare interrupt. The vector points into the ITCM: no stub in flash and no long call between the
/// compare match and the handler (two cache lines of flash that every one of a scan's nine interrupts fetched, each
/// a line fill at 7 wait states whenever another task had pushed them out of the 8 KB instruction cache).
#[interrupt]
#[unsafe(link_section = ".itcm.scan")]
#[allow(unsafe_code)]
unsafe fn TIM8_CC() {
    on_compare();
}

/// One compare interrupt: a step of the chain. In the ITCM with the chain's steps inlined into it.
#[allow(clippy::inline_always, unsafe_code)] // compiled into the vector's function, which is linked into the ITCM
#[inline(always)]
fn on_compare() {
    reg_write(SR, 0);
    let t = cortex_m::peripheral::DWT::cycle_count();
    let done = DONE.load(Relaxed);
    let row = slot_of(done);
    // SAFETY: `CHAIN` is this handler's alone while the timer runs (`start` writes it with the timer off). The row
    // of the scan in flight is written here only; the scan task reads from it the keys of steps already counted in
    // `STEPS`, which this handler does not write again.
    let (chain, slot) = unsafe {
        (
            &mut *addr_of_mut!(CHAIN),
            &mut *addr_of_mut!(RING_BUF).cast::<[u16; NUM_KEYS]>().add(row),
        )
    };
    let first = !chain.in_flight();
    // SAFETY: this is the chain's handler (`ChainHw::new`).
    let mut hw = unsafe { ChainHw::new() };
    match chain.on_compare(&mut hw, slot) {
        Next::Step { taken } => {
            // from the step's SWSTART, not from here: the copy above ran while the step converts
            reg_write(CCR1, next_compare(hw.started(), reg_read(CNT)));
            if first {
                // the scan's bookkeeping (in flash), while its first step converts: nothing waits for it
                scan_started(t, row);
            }
            STEPS.store(taken, Relaxed);
            if taken == WAKE_STEPS {
                WORD_AT.store(t, Relaxed);
                WAKE.signal(());
            }
        }
        Next::Done => {
            reg_write(CCR1, 0);
            DONE.store(done.wrapping_add(1), Relaxed);
            STEPS.store(0, Relaxed);
            IN_FLIGHT.store(false, Relaxed);
            LAST_END.store(cortex_m::peripheral::DWT::cycle_count(), Relaxed);
            WORD_AT.store(t, Relaxed);
            WAKE.signal(());
            // the scan is whole and the ADCs are free: the movement keys once more (`crate::wasd`)
            crate::wasd::visit();
        }
        Next::Fault(adc) => stopped_on(adc),
    }
    HANDLER_MAX.fetch_max(
        cortex_m::peripheral::DWT::cycle_count().wrapping_sub(t),
        Relaxed,
    );
}

/// A scan's first interrupt, at `t` (cycle counter), for the ring's row `row`: the period's grid (scans start a whole
/// number of periods apart, or periods went without one), and the length of the scan before. In flash: once a scan,
/// at its start, where nothing waits for the handler (the ITCM is full).
#[inline(never)]
fn scan_started(t: u32, row: usize) {
    let period = PERIOD_TICKS * (steno_common::clocks::SYSCLK_HZ / steno_common::sampler::TIMER_HZ);
    if STARTED.swap(true, Relaxed) {
        let last = LAST_START.load(Relaxed);
        let (n, off) = periods(t.wrapping_sub(last), period);
        if n > 1 {
            MISSED.store(MISSED.load(Relaxed).wrapping_add(n - 1), Relaxed);
        }
        JITTER_MAX.fetch_max(off, Relaxed);
        let whole = LAST_END.load(Relaxed).wrapping_sub(last);
        CHAIN_MAX.fetch_max(whole, Relaxed);
        crate::diag::average(&CHAIN_AVG, whole);
    }
    LAST_START.store(t, Relaxed);
    STARTS[row].store(t, Relaxed);
    IN_FLIGHT.store(true, Relaxed);
    // this period's length: the counter has only just begun it, however long the passes are (unless the interrupt
    // itself was held off for most of the period: then the period stays as long as the one before)
    #[cfg(feature = "sof_follow")]
    if STEERING.load(Relaxed) && Steer::in_time(reg_read(CNT), PERIOD_TICKS) {
        #[allow(unsafe_code)]
        // SAFETY: the interrupt has it to itself (every other use masks the interrupt).
        let more = unsafe { (*addr_of_mut!(STEER)).take(DONE.load(Relaxed), SLEW) };
        reg_write(ARR, (PERIOD_TICKS as i32 - 1 + more) as u32);
    }
}

/// The most a period is made longer or shorter: 1 %, 1.25 us.
#[cfg(feature = "sof_follow")]
const SLEW: i32 = PERIOD_TICKS as i32 / 100;

#[cfg(feature = "sof_follow")]
#[allow(unsafe_code)]
fn with_steer<R>(f: impl FnOnce(&mut Steer) -> R) -> R {
    // SAFETY: with every interrupt masked the handler does not run, and the scan task is the only other user.
    critical_section::with(|_| f(unsafe { &mut *addr_of_mut!(STEER) }))
}

/// Scan `seq` started `off` cycles too early for its place in the host's microframe (`crate::sof::follow`): the periods
/// from the next one on make up for it (`steno_common::sof::Steer`). False: that scan is too long ago.
#[cfg(feature = "sof_follow")]
pub fn steer(seq: u32, off: i32) -> bool {
    let per_tick = (steno_common::clocks::SYSCLK_HZ / steno_common::sampler::TIMER_HZ) as i32;
    let ok = with_steer(|s| s.aim(seq, off / per_tick));
    STEERING.store(true, Relaxed);
    ok
}

/// Nothing to steer towards: the timer's own grid from the next period on.
#[cfg(feature = "sof_follow")]
pub fn no_steer() {
    if STEERING.load(Relaxed) {
        with_steer(Steer::stop);
    }
}

/// The steering is measured and applied (`Steer::active`).
#[cfg(feature = "sof_follow")]
pub fn steered() -> bool {
    STEERING.load(Relaxed) && with_steer(|s| s.active())
}

/// A step never finished on ADC `adc`: the timer off, the scan task takes it from here (`faulted`, `give_up`).
#[cold]
#[inline(never)]
fn stopped_on(adc: usize) {
    reg_write(DIER, 0);
    reg_write(CR1, 0);
    IN_FLIGHT.store(false, Relaxed);
    FAULT.store(1 + adc as u8, Relaxed);
    WAKE.signal(());
}

/// Takes the timer and puts its interrupt above every other. `after_reset`: this power-up followed a watchdog reset
/// or a crash, and the timer stays off for it (whatever hung may have been this).
#[allow(unsafe_code)]
pub fn init(
    _tim: embassy_stm32::Peri<'static, embassy_stm32::peripherals::TIM8>,
    after_reset: bool,
) {
    // SAFETY: nothing reads or writes the ring yet (the timer is off until `start`); all-zero is a valid value.
    unsafe {
        addr_of_mut!(RING_BUF)
            .cast::<[[u16; NUM_KEYS]; RING]>()
            .write([[0; NUM_KEYS]; RING]);
    };
    pac::RCC.apb2enr().modify(|w| w.set_tim8en(true));
    cortex_m::asm::dsb();
    reg_write(CR1, 0);
    reg_write(DIER, 0);
    // Every other interrupt one level down (all start at the highest, so none preempted another: that stays so among
    // them). The brown-out guard keeps the top level with this one (`lykboard_board::pvd`): it never returns.
    let keep = [
        pac::Interrupt::TIM8_CC as usize,
        pac::Interrupt::PVD as usize,
    ];
    for line in (0..NVIC_LINES).filter(|l| !keep.contains(l)) {
        // SAFETY: the NVIC's priority byte of an interrupt line; a handler's priority may change at any time.
        unsafe { NVIC_IPR.add(line).write_volatile(PRIORITY_BELOW) };
    }
    interrupt::TIM8_CC.set_priority(Priority::P0);
    OFF.store(
        if after_reset {
            sampler_flags::AFTER_RESET
        } else {
            0
        },
        Relaxed,
    );
}

/// Nothing keeps the timer off for this power-up (the bench flag and the board's state are the scan task's to ask).
pub fn allowed() -> bool {
    OFF.load(Relaxed) == 0
}

pub fn running() -> bool {
    RUNNING.load(Relaxed)
}

/// Starts the timer: the first scan begins one period from now. `&mut Scanner`: the task gives the ADCs over.
#[allow(unsafe_code)]
pub fn start(scanner: &mut Scanner, now_ms: u32) {
    if !scanner.aligned() {
        scanner.recover();
    }
    reg_write(CR1, 0);
    reg_write(DIER, 0);
    // SAFETY: the timer and its interrupt are off: nothing else reads or writes the chain.
    unsafe { addr_of_mut!(CHAIN).write(Chain::new()) };
    DONE.store(0, Relaxed);
    STEPS.store(0, Relaxed);
    IN_FLIGHT.store(false, Relaxed);
    FAULT.store(0, Relaxed);
    STARTED.store(false, Relaxed);
    #[cfg(feature = "sof_follow")]
    {
        STEERING.store(false, Relaxed);
        with_steer(|s| *s = Steer::new());
    }
    // this run's own numbers; the periods without a scan, the scans lost and merged count on since power-up
    for c in [&JITTER_MAX, &CHAIN_MAX, &CHAIN_AVG, &HANDLER_MAX] {
        c.store(0, Relaxed);
    }
    SINCE_MS.store(now_ms, Relaxed);
    STARTS_N.store(STARTS_N.load(Relaxed).wrapping_add(1), Relaxed);
    WAKE.reset();
    // Up-counter on the timer clock, no prescaler, one scan period; compare 1 frozen (no pin), not preloaded
    reg_write(PSC, 0);
    reg_write(ARR, PERIOD_TICKS - 1);
    reg_write(CCMR1, 0);
    reg_write(CCER, 0);
    reg_write(CCR1, 0);
    reg_write(EGR, EGR_UG);
    reg_write(CNT, 1);
    reg_write(SR, 0);
    interrupt::TIM8_CC.unpend();
    RUNNING.store(true, Relaxed);
    reg_write(DIER, DIER_CC1IE);
    // SAFETY: the handler is this module's (`TIM8_CC`) and its state was set up above.
    unsafe { interrupt::TIM8_CC.enable() };
    reg_write(CR1, CR1_CEN);
}

/// Stops the timer between two scans (a scan in flight is let finish: the ADCs' DMA streams must end on a scan's
/// boundary for the loop). The `Scanner` is the task's again.
pub fn stop(scanner: &mut Scanner) {
    if !RUNNING.swap(false, Relaxed) {
        return;
    }
    // a scan is at most a few handlers from its end; give up after about a millisecond of polls
    for _ in 0..20_000 {
        let stopped = critical_section::with(|_| {
            if IN_FLIGHT.load(Relaxed) {
                return false;
            }
            reg_write(DIER, 0);
            reg_write(CR1, 0);
            true
        });
        if stopped {
            break;
        }
    }
    reg_write(DIER, 0);
    reg_write(CR1, 0);
    interrupt::TIM8_CC.disable();
    interrupt::TIM8_CC.unpend();
    IN_FLIGHT.store(false, Relaxed);
    if !scanner.aligned() {
        scanner.recover();
    }
}

/// The timer gave up or went silent: off until the next power-up, the loop takes over.
pub fn give_up(scanner: &mut Scanner, silent: bool) {
    let adc = FAULT.load(Relaxed);
    if silent && adc == 0 {
        SILENCES.store(SILENCES.load(Relaxed).wrapping_add(1), Relaxed);
        OFF.fetch_or(sampler_flags::SILENT, Relaxed);
    } else {
        FAULTS.store(FAULTS.load(Relaxed).wrapping_add(1), Relaxed);
        FAULT_ADC.store(adc.saturating_sub(1), Relaxed);
        crate::diag::ADC_TIMEOUTS[usize::from(adc.saturating_sub(1)).min(2)].fetch_add(1, Relaxed);
        OFF.fetch_or(sampler_flags::FAULT, Relaxed);
    }
    stop(scanner);
    scanner.recover();
}

/// The handler stopped the timer on a step that never finished.
pub fn faulted() -> bool {
    FAULT.load(Relaxed) != 0
}

/// Whole scans so far and the steps of the next one in the ring, read together.
#[allow(clippy::inline_always)] // compiled into `filter_scan`, which is linked into the ITCM
#[inline(always)]
pub fn progress() -> (u32, u8) {
    loop {
        let done = DONE.load(Relaxed);
        let steps = STEPS.load(Relaxed);
        if DONE.load(Relaxed) == done {
            return (done, steps);
        }
    }
}

/// Waits for the handler's next word (steps enough to start on, a whole scan, a fault).
pub async fn wait() {
    WAKE.wait().await;
}

/// After a pass (`steno_common::sampler::Reader::must_wait`): the handler's next word, and never back before the
/// executor has had the task out of its run queue. A word that came during the pass is dropped (the consumer reads
/// the counters, not the words), and one that comes between that and the first poll only moves the wait to the word
/// after it (two a period): the task is woken by the interrupt, so every task that is ready is polled before it.
/// Not `yield_now`: the run queue is a stack, and a task that wakes itself is polled before the USB task it has
/// just woken with a report.
pub async fn next_word() {
    use core::future::Future;
    use core::task::Poll;
    WAKE.reset();
    let mut left = false;
    core::future::poll_fn(|cx| {
        let word = core::pin::pin!(WAKE.wait()).poll(cx).is_ready();
        if word && left {
            return Poll::Ready(());
        }
        // taken before the task ever left: wait on (this registers the waker; words are microseconds apart)
        while word && core::pin::pin!(WAKE.wait()).poll(cx).is_ready() {}
        left = true;
        Poll::Pending
    })
    .await;
}

/// TIM8's counter (the chain's clock: `steno_common::sampler::next_compare`).
#[allow(clippy::inline_always)] // compiled into the chain's handler, which is linked into the ITCM
#[inline(always)]
pub fn count() -> u32 {
    reg_read(CNT)
}

/// A scan, its first interrupt to the end of its last, in cycles: the recent mean and the longest of the timer's
/// run (0 before its second scan). The ADC scan itself, whatever the scan task was doing (`lykboard-calib info`,
/// "scan ... measured"; the faults page's longest scan).
pub fn scan_cycles() -> (u32, u32) {
    (CHAIN_AVG.load(Relaxed) / 16, CHAIN_MAX.load(Relaxed))
}

/// The cycle counter at the entry of the interrupt that last woke the scan task.
pub fn word_at() -> u32 {
    WORD_AT.load(Relaxed)
}

/// The cycle counter at the first interrupt of the scan last started.
pub fn last_started() -> u32 {
    LAST_START.load(Relaxed)
}

/// The cycle counter at scan `seq`'s first interrupt.
pub fn started(seq: u32) -> u32 {
    STARTS[slot_of(seq)].load(Relaxed)
}

/// ADC1 may be used for something else now (`steno_common::sampler::quiet`): always while the timer is off.
#[cfg_attr(not(feature = "wireless"), allow(dead_code))]
pub fn quiet() -> bool {
    !running() || steno_common::sampler::quiet(IN_FLIGHT.load(Relaxed), reg_read(CNT))
}

/// The reading of `key` in scan `seq`'s row.
#[allow(clippy::inline_always, unsafe_code)]
#[inline(always)]
fn key(seq: u32, key: usize) -> u16 {
    // SAFETY: inside the ring (both indices are reduced). The handler writes a row's key once a scan and the caller
    // reads keys it has been told are in (`progress`); volatile, because the handler writes other entries meanwhile.
    unsafe {
        addr_of!(RING_BUF)
            .cast::<u16>()
            .add(slot_of(seq) * NUM_KEYS + key % NUM_KEYS)
            .read_volatile()
    }
}

/// Polls of [`progress`] before a step of the scan in flight is given up on (a step is a few hundred at most).
const LIVE_SPINS: u32 = 100_000;

/// Scan `seq` through the filter and the depth (`Frontend::step`, every key, a select step at a time), from the
/// ring. `live`: the scan may still be converting, and each step is waited for (the chain publishes them; a few
/// microseconds at most, as the loop's stepped scan waited). False: a step never came (the timer faulted); the
/// front end is as it was before (`Frontend::undo`). `Frontend::finish` is the caller's.
///
/// In the ITCM with the filter inlined into it, like `Scanner::scan_stepped`, whose work this is in timer mode.
#[unsafe(link_section = ".itcm.hot")]
#[inline(never)]
pub fn filter_scan(
    front: &mut Frontend,
    seq: u32,
    live: bool,
    keys: &mut [u16; NUM_KEYS],
    depths: &mut [u16; NUM_KEYS],
    stepped: &mut Stepped,
) -> bool {
    stepped.begin();
    for step in 0..SCAN_STEPS {
        if live {
            let mut spins = 0;
            loop {
                let (done, steps) = progress();
                if done != seq || usize::from(steps) > step {
                    break;
                }
                spins += 1;
                if spins > LIVE_SPINS || faulted() {
                    front.undo(stepped, depths);
                    return false;
                }
            }
        }
        front.step(step_keys_of(step), |k| key(seq, k), keys, depths, stepped);
    }
    true
}

/// The consumer's counts for the page: scans lost in the ring, scans merged, the scans found waiting.
pub fn consumed(lost: u32, merged: u32, waiting: u32) {
    if lost != 0 {
        LOST.store(LOST.load(Relaxed).wrapping_add(lost), Relaxed);
    }
    if merged != 0 {
        MERGED.store(MERGED.load(Relaxed).wrapping_add(merged), Relaxed);
    }
    BACKLOG_MAX.fetch_max(waiting, Relaxed);
}

/// Periods without a scan in all the timer's runs since power-up (for the scan page's missed slots).
pub fn missed() -> u32 {
    MISSED.load(Relaxed)
}

/// Page 8 but its latency fields (`diag::sampler` adds them). `switched_off`: the bench flag.
pub fn diag(now_ms: u32, switched_off: bool) -> DiagSampler {
    let per_us = (lykboard_board::leds::hclk_hz() / 1_000_000).max(1);
    let sat = |v: u32| v.min(u32::from(u16::MAX)) as u16;
    let run = running();
    DiagSampler {
        flags: OFF.load(Relaxed)
            | if run { sampler_flags::RUNNING } else { 0 }
            | if switched_off {
                sampler_flags::SWITCHED_OFF
            } else {
                0
            },
        fault_adc: FAULT_ADC.load(Relaxed),
        samples: DONE.load(Relaxed),
        since_ms: if run {
            now_ms.wrapping_sub(SINCE_MS.load(Relaxed))
        } else {
            0
        },
        missed: MISSED.load(Relaxed),
        lost: LOST.load(Relaxed),
        merged: MERGED.load(Relaxed),
        backlog_max: sat(BACKLOG_MAX.load(Relaxed)),
        jitter_max_q4: sat(JITTER_MAX.load(Relaxed).saturating_mul(16) / per_us),
        chain_max_us: sat(CHAIN_MAX.load(Relaxed) / per_us),
        chain_mean_q4: sat(CHAIN_AVG.load(Relaxed) / per_us),
        handler_max_q4: sat(HANDLER_MAX.load(Relaxed).saturating_mul(16) / per_us),
        starts: STARTS_N.load(Relaxed),
        faults: FAULTS.load(Relaxed),
        silences: SILENCES.load(Relaxed),
        ..DiagSampler::default()
    }
}
