//! How long each executor task holds the CPU per poll, for `Diag` page 5 (`steno_common::diag::DiagTasks`).
//!
//! Every task of the app but one shares one cooperative thread-mode executor, so one task's long poll is the next
//! scan's late start (and the LED task's late wake-up); the keyboard report's task is polled in an interrupt and is
//! not timed here (`thread_mode`). embassy-executor's `trace` feature calls the hooks below around every
//! poll; these time the poll with the cycle counter and keep, per named task, the longest one and how many reached
//! `LONG_POLL_US`. Interrupts that run during a poll count in it.
//!
//! Cost: two cycle-counter reads, a lookup among at most `TASK_SLOTS` ids and a compare per poll; nothing for a task
//! that was not named. The app names its tasks by their spawn tokens' ids ([`name`]) before it spawns them.
//! The bootloader links these too (its executor is built with the same features when both are built together) and
//! names nothing, so there they do nothing but the lookup.

use core::sync::atomic::{AtomicU8, AtomicU16, AtomicU32, Ordering::Relaxed};

// The dependency is here to turn on its `trace` feature, which calls the hooks below.
use embassy_executor as _;

use steno_common::diag::{DiagTasks, LONG_POLL_US, TASK_SLOTS};

const NO_SLOT: u8 = 0xFF;

static IDS: [AtomicU32; TASK_SLOTS] = [const { AtomicU32::new(0) }; TASK_SLOTS];
static CODES: [AtomicU8; TASK_SLOTS] = [const { AtomicU8::new(0) }; TASK_SLOTS];
/// Longest poll per slot, cycles.
static MAX: [AtomicU32; TASK_SLOTS] = [const { AtomicU32::new(0) }; TASK_SLOTS];
static LONG: [AtomicU16; TASK_SLOTS] = [const { AtomicU16::new(0) }; TASK_SLOTS];
/// The slot being polled and when its poll began.
static CURRENT: AtomicU8 = AtomicU8::new(NO_SLOT);
static START: AtomicU32 = AtomicU32::new(0);
/// `LONG_POLL_US` in cycles at the clock [`set_clock`] was given (never long until then).
static LONG_CYCLES: AtomicU32 = AtomicU32::new(u32::MAX);

/// The core clock, for what counts as a long poll. Call once the cycle counter runs.
pub fn set_clock(hz: u32) {
    LONG_CYCLES.store(LONG_POLL_US * (hz / 1_000_000), Relaxed);
}

/// Names the task whose spawn token has `id` (`SpawnToken::id`) with a `steno_common::diag::task` code; call
/// before spawning it. Ignored once every slot is taken.
pub fn name(id: u32, code: u8) {
    for (i, c) in IDS.iter().zip(&CODES) {
        if i.load(Relaxed) == 0 {
            c.store(code, Relaxed);
            i.store(id, Relaxed);
            return;
        }
    }
}

/// The poll is the thread-mode executor's. A task polled in an interrupt (the app's keyboard report task, on an
/// executor of its own) preempts a thread-mode poll: timing it here would lose the poll it interrupted, and its time
/// counts in that poll like any interrupt's.
fn thread_mode() -> bool {
    matches!(
        cortex_m::peripheral::SCB::vect_active(),
        cortex_m::peripheral::scb::VectActive::ThreadMode
    )
}

fn slot(task: u32) -> u8 {
    for (n, i) in IDS.iter().enumerate() {
        let v = i.load(Relaxed);
        if v == task {
            return n as u8;
        }
        if v == 0 {
            break;
        }
    }
    NO_SLOT
}

/// The page: the longest poll and the long ones per named task, microseconds at `hz` (the clock now).
pub fn snapshot(hz: u32) -> DiagTasks {
    let per_us = (hz / 1_000_000).max(1);
    let mut d = DiagTasks::default();
    for n in 0..TASK_SLOTS {
        d.code[n] = CODES[n].load(Relaxed);
        d.max_us[n] = (MAX[n].load(Relaxed) / per_us).min(u32::from(u16::MAX)) as u16;
        d.long[n] = LONG[n].load(Relaxed);
    }
    d
}

#[unsafe(no_mangle)]
extern "Rust" fn _embassy_trace_task_exec_begin(_executor_id: u32, task_id: u32) {
    if !thread_mode() {
        return;
    }
    let s = slot(task_id);
    CURRENT.store(s, Relaxed);
    if s != NO_SLOT {
        START.store(cortex_m::peripheral::DWT::cycle_count(), Relaxed);
    }
}

#[unsafe(no_mangle)]
extern "Rust" fn _embassy_trace_task_exec_end(_executor_id: u32, _task_id: u32) {
    if !thread_mode() {
        return;
    }
    let s = CURRENT.swap(NO_SLOT, Relaxed);
    if s == NO_SLOT {
        return;
    }
    let s = s as usize;
    let dt = cortex_m::peripheral::DWT::cycle_count().wrapping_sub(START.load(Relaxed));
    MAX[s].fetch_max(dt, Relaxed);
    if dt >= LONG_CYCLES.load(Relaxed) {
        // thread mode only: no other writer between the load and the store
        let n = LONG[s].load(Relaxed);
        LONG[s].store(n.saturating_add(1), Relaxed);
    }
}

#[unsafe(no_mangle)]
const extern "Rust" fn _embassy_trace_poll_start(_executor_id: u32) {}

#[unsafe(no_mangle)]
const extern "Rust" fn _embassy_trace_task_new(_executor_id: u32, _task_id: u32) {}

#[unsafe(no_mangle)]
const extern "Rust" fn _embassy_trace_task_end(_executor_id: u32, _task_id: u32) {}

#[unsafe(no_mangle)]
const extern "Rust" fn _embassy_trace_task_ready_begin(_executor_id: u32, _task_id: u32) {}

#[unsafe(no_mangle)]
const extern "Rust" fn _embassy_trace_executor_idle(_executor_id: u32) {}
