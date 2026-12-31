//! The WASD fast path on the board (`steno_common::wasd`): the four movement keys read again when the scan is done, in
//! the timer's interrupt, and their report handed over from there.
//!
//! The interrupt's part is [`visit`] and what it calls: while `READING` is set it alone touches `FAST` outside a
//! critical section. The scan task's part is everything else: under one while `READING` is set (`with`: the pass's word
//! to the engine, a report of both halves; 1.5 to 3 us at most by the code's size), and with the interrupts running
//! while it is not (`unvisited`: arming and letting go, which copy the state). What the keymap has to go on saying is the
//! scan task's own copy (`BOUND`).
//!
//! **It falls back by itself.** Every pass asks [`usable`] before its engine runs: the switch, the timer's scan, the
//! lock on the host's frames, high speed, no suspend, no bench measuring, no failed conversion. When one is gone
//! ([`rapid_trigger`]), or the pass's own gate closes ([`close`]) or the keymap no longer has the keys as they were
//! ([`recheck`]),
//! the keys go back to the engine as they are, a held key held, and the ordinary scan has them from that pass on. It is
//! armed again when everything holds and the four keys are up.
//!
//! UNVERIFIED on hardware: all of it.

use core::cell::{Cell, RefCell};
use core::mem::MaybeUninit;
use core::ptr::addr_of_mut;
use core::sync::atomic::{
    AtomicBool, AtomicU8, AtomicU16, AtomicU32, Ordering::Relaxed, Ordering::SeqCst, compiler_fence,
};

use cortex_m::peripheral::DWT;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, ThreadModeRawMutex};
use embassy_sync::channel::Channel;
use steno_common::clocks::SYSCLK_HZ;
use steno_common::diag::{DiagMeter, DiagWasd, wasd_state};
use steno_common::engine::Engine;
use steno_common::gamepad::GamepadReport;
use steno_common::hid::NkroReport;
use steno_common::keymap::Reports;
use steno_common::keytable::SCAN_STEPS;
use steno_common::sampler::{CHAIN_NS, LAST_NS, STEP_NS};
use steno_common::timing::{MUX_SETTLE_NS, conversion_ns};
use steno_common::wasd::{self, Fast, flag};
use steno_common::wasd_meter::{Completion, Meter};

use crate::scan::VisitHw;
use crate::{Pass, Shared, hot, scan_shared};

const PER_US: u32 = SYSCLK_HZ / 1_000_000;
/// The report is in the FIFO this long before the host's token on average, unless the host tool sets another
/// (`wasd margin`): the spread of the interrupt's and the report task's work.
const MARGIN_US: u8 = 10;
/// From a scan's start to a fast report in the FIFO until one is timed: the scan, a visit of three stops, the report.
const WORK_NS: u32 = CHAIN_NS + 3 * (STEP_NS + MUX_SETTLE_NS + conversion_ns()) + 12_000;
/// The scan's period and the host's microframe.
const PERIOD_US: u32 = 125;
/// Passes between two tries at arming.
const TRY_EVERY: u32 = 8;

/// In SRAM (0.8 KB, the DTCM is at its limit), behind the data cache; written by [`init`] before anything reads it.
#[unsafe(link_section = ".sram")]
static mut FAST: MaybeUninit<Fast> = MaybeUninit::uninit();
/// What the keymap has to go on saying while it is armed: the scan task's own copy, asked with the visits running.
static BOUND: Mutex<ThreadModeRawMutex, Cell<Option<wasd::Bound>>> = Mutex::new(Cell::new(None));
/// The interrupt visits the keys.
static READING: AtomicBool = AtomicBool::new(false);
/// The four keys are the fast path's (the scan task's view; `READING` too unless a conversion failed).
static ARMED: AtomicBool = AtomicBool::new(false);
static HAS_PAD: AtomicBool = AtomicBool::new(false);
/// The keys go back before the next pass's engine: something they rely on has changed, but this pass's report is still
/// the fast path's (the engine has not seen a key's edge of the last few microseconds, and would take it back).
static CLOSING: AtomicBool = AtomicBool::new(false);
/// The keys go back before the next pass's engine, whatever this pass finds: it tells the engine of a last pair.
static LAST_WORD: AtomicBool = AtomicBool::new(false);
/// Passes with a switch on.
static PASSES: AtomicU32 = AtomicU32::new(0);
/// The switches (`wasd::flag`) and the margin, from the vendor command. RAM only.
static FLAGS: AtomicU8 = AtomicU8::new(0);
static MARGIN: AtomicU8 = AtomicU8::new(0);
/// 0, or 1 + the ADC whose conversion never finished: off until the next power-up.
static FAULT: AtomicU8 = AtomicU8::new(0);

// For the page
static VISITS: AtomicU32 = AtomicU32::new(0);
static ARMS: AtomicU16 = AtomicU16::new(0);
static VISIT_MAX: AtomicU32 = AtomicU32::new(0);
static STILL_AVG: AtomicU32 = AtomicU32::new(0);
static REPORTS: AtomicU32 = AtomicU32::new(0);
/// From a scan's start to its fast report in the FIFO (mean, as `diag::average`), fast reports the host took and
/// those of them it took more than half a microframe after they were in.
static FIFO: AtomicU32 = AtomicU32::new(0);
static TAKEN: AtomicU32 = AtomicU32::new(0);
static LATE: AtomicU32 = AtomicU32::new(0);
/// Reports sent again because the endpoint had another (`heal`).
static HEALED: AtomicU16 = AtomicU16::new(0);

#[allow(unsafe_code)]
fn with<R>(f: impl FnOnce(&mut Fast) -> R) -> R {
    // SAFETY: with every interrupt masked neither the visit nor another thread-mode user runs; the reference ends
    // with `f`, which calls nothing that takes another.
    critical_section::with(|_| f(unsafe { &mut *addr_of_mut!(FAST).cast::<Fast>() }))
}

/// The state without masking an interrupt: only while `READING` is false, when the visits leave it alone. (It is
/// copied whole when the keys change hands.)
#[allow(unsafe_code)]
fn unvisited<R>(f: impl FnOnce(&mut Fast) -> R) -> R {
    debug_assert!(!READING.load(Relaxed));
    compiler_fence(SeqCst);
    // SAFETY: `READING` is false, so no visit touches it, and this runs in thread mode like every other user: none cuts
    // another short. The reference ends with `f`, which calls nothing that takes another.
    let r = f(unsafe { &mut *addr_of_mut!(FAST).cast::<Fast>() });
    compiler_fence(SeqCst);
    r
}

/// The scan's last interrupt, when the scan is in the ring: the four keys again. Off, a load and a branch.
#[allow(clippy::inline_always)]
#[inline(always)]
pub fn visit() {
    if READING.load(Relaxed) {
        visit_keys();
    }
}

/// In the ITCM like the interrupt, but a function of its own: compiled into it, its registers were saved and restored
/// by each of a scan's nine interrupts, fast path or not.
#[allow(unsafe_code)]
#[unsafe(link_section = ".itcm.scan")]
#[inline(never)]
fn visit_keys() {
    let t = DWT::cycle_count();
    // SAFETY: the timer's interrupt is the highest there is, and every other use masks it (`with`).
    let fast = unsafe { &mut *addr_of_mut!(FAST).cast::<Fast>() };
    let mut hw = VisitHw::new(t);
    if let Ok(x) = wasd::sample(fast.visit_plan(), &mut hw) {
        let busy = fast.still(&x);
        if busy != 0 {
            moving(fast, &x, busy, &mut hw);
        }
    }
    hw.look();
    if let Some(adc) = hw.hung() {
        failed(adc);
    }
    visited(t);
}

/// A key that moves, or is not where nothing can happen. In flash: the still keys, nearly every visit, never come
/// here.
#[inline(never)]
fn moving(fast: &mut Fast, x: &[u16; wasd::KEYS], busy: u8, hw: &mut VisitHw) {
    let out = fast.moving(x, busy, |visit, slot| wasd::sample_one(visit, slot, hw));
    if let Some(r) = out.keyboard {
        REPORTS.store(REPORTS.load(Relaxed).wrapping_add(1), Relaxed);
        crate::fast_report(r);
    }
    if let Some(p) = out.pad {
        crate::GAMEPAD.signal(p);
    }
}

#[cold]
#[inline(never)]
fn failed(adc: u8) {
    READING.store(false, Relaxed);
    FAULT.store(1 + adc, Relaxed);
}

/// The visit's count and time (in flash: nothing waits for it).
#[inline(never)]
fn visited(t: u32) {
    let now = DWT::cycle_count();
    lykboard_board::usb::held_until(now);
    let c = now.wrapping_sub(t);
    VISITS.store(VISITS.load(Relaxed).wrapping_add(1), Relaxed);
    VISIT_MAX.fetch_max(c, Relaxed);
    crate::diag::average(&STILL_AVG, c);
}

/// The switch is on (whether it runs or not): the scan follows the host's frames.
pub fn switched_on() -> bool {
    FLAGS.load(Relaxed) & flag::FAST != 0
}

pub fn metering() -> bool {
    FLAGS.load(Relaxed) & flag::METER != 0
}

/// Any switch: the pass has [`end_of_pass`] to run.
#[inline]
pub fn any() -> bool {
    FLAGS.load(Relaxed) != 0
}

#[inline]
pub fn armed() -> bool {
    ARMED.load(Relaxed)
}

/// The gamepad report is the fast path's.
#[inline]
pub fn has_pad() -> bool {
    HAS_PAD.load(Relaxed)
}

/// `(flags, margin in microseconds)` as the vendor command set them.
pub fn switches() -> (u8, u8) {
    (FLAGS.load(Relaxed), MARGIN.load(Relaxed))
}

/// The vendor command: the switches and the margin (0: the default), the page's counts from nothing.
pub fn set_switches(flags: u8, margin: u8) {
    FLAGS.store(flags & flag::ALL, Relaxed);
    MARGIN.store(margin, Relaxed);
    with(|f| {
        f.set_flags(flags);
        (f.steps, f.edges, f.refuted) = (0, 0, 0);
    });
    // (the work from the scan to the FIFO is timed anew: the scan is steered by it)
    for c in [
        &VISITS, &VISIT_MAX, &STILL_AVG, &REPORTS, &FIFO, &TAKEN, &LATE,
    ] {
        c.store(0, Relaxed);
    }
    ARMS.store(0, Relaxed);
    METER.lock(|m| {
        if let Some(m) = m.borrow_mut().as_deref_mut() {
            m.clear();
        }
    });
}

/// Everything outside the pass that the fast path relies on.
fn usable() -> bool {
    switched_on()
        && FAULT.load(Relaxed) == 0
        && crate::sampler::running()
        && crate::sof::follow::held()
        && lykboard_board::usb::high_speed()
        && !crate::SUSPENDED.load(Relaxed)
        && !crate::DEBUG_ON.load(Relaxed)
}

/// Cycles from a scan's start to its report in the FIFO, and the margin before the token: where the scan is to be in
/// the host's microframe while the fast path runs (`sof::follow`). `None`: it does not.
pub fn aim() -> Option<(u32, u32)> {
    if !armed() {
        return None;
    }
    let work = match FIFO.load(Relaxed) / 16 {
        0 => steno_common::sof::ticks(SYSCLK_HZ, WORK_NS),
        c => c,
    };
    let margin = match MARGIN.load(Relaxed) {
        0 => MARGIN_US,
        m => m,
    };
    Some((work, u32::from(margin) * PER_US))
}

/// The rapid-trigger engine's pass while the fast path has the four keys. Falls back when something it relies on is
/// gone: then this very pass is the ordinary one again, or the next one when two opposing keys have just gone down and
/// the engine has still to hear of them in their order (`Fast::last_word`).
///
/// `open`: nothing the pass knows already keeps its report from being the keymap's alone. With the steno side's word
/// (the typer about to type) that is asked here, before the engine: an edge the pass has not told the engine yet goes
/// back with the keys and is not taken back and made again.
#[cold]
#[inline(never)]
pub fn rapid_trigger(s: &mut Shared, open: bool, last: &mut Reports, last_pad: &mut GamepadReport) {
    heal();
    let engine = &mut s.profiles.engine;
    let said = (open
        && !CLOSING.load(Relaxed)
        && usable()
        && engine.settled()
        && crate::steno::report_is_the_keys())
    .then(|| with(|f| f.follow(engine, &s.front).then(|| (f.lanes(), f.tell()))))
    .flatten();
    let last_word = if open && said.is_none() {
        with(|f| f.last_word().map(|w| (f.lanes(), w)))
    } else {
        None
    };
    LAST_WORD.store(last_word.is_some(), Relaxed);
    if let Some((lanes, said)) = said.or(last_word) {
        let led = wasd::feed(
            engine,
            &lanes,
            &said,
            s.front.leads(),
            &s.distance,
            hot::rapid_trigger,
        );
        s.front.led(led);
    } else {
        release(engine, last, last_pad);
        crate::led_rapid_trigger(s);
    }
}

/// The four keys go back to the engine as they are, and the pass learns what the host was sent last.
fn release(engine: &mut Engine, last: &mut Reports, last_pad: &mut GamepadReport) {
    READING.store(false, Relaxed);
    ARMED.store(false, Relaxed);
    HAS_PAD.store(false, Relaxed);
    LAST_WORD.store(false, Relaxed);
    let Some(back) = unvisited(Fast::disarm) else {
        return;
    };
    back.hand_back(engine);
    // (what the endpoint has, when that is known: a report lost on the way is not taken for sent)
    last.keyboard = crate::endpoint_has().unwrap_or(back.keyboard);
    if let Some(p) = back.pad {
        *last_pad = p;
    }
}

/// The typer has text that came up in this pass (a stroke's, a macro's) while the fast path has the four keys: its turn
/// waits a pass, before whose engine the keys go back. Its letters would lose W, A, S and D otherwise, which are the
/// fast path's in every report it has a half of.
#[inline]
pub fn holds_typer() -> bool {
    armed() && !crate::steno::report_is_the_keys()
}

/// The pass found, after its engine, that its report is not the keymap's alone (a text window that opened): the keys go
/// back now, before that report is made. The rest is found before the engine ([`rapid_trigger`]), which may have asked for
/// this one pass more.
#[cold]
#[inline(never)]
pub fn close(s: &mut Shared, last: &mut Reports, last_pad: &mut GamepadReport) {
    if !LAST_WORD.load(Relaxed) {
        release(&mut s.profiles.engine, last, last_pad);
    }
}

/// After a pass that ran in full: the keymap may no longer have the four keys type what they did.
#[cold]
#[inline(never)]
pub fn recheck(s: &Shared) {
    let holds = BOUND.lock(Cell::get).is_some_and(|b| {
        b.holds(
            &s.kb,
            s.profiles.keymap_for(false),
            s.profiles.modes.raw(),
            s.profiles.keymap_gen(),
        )
    });
    if !holds {
        CLOSING.store(true, Relaxed);
    }
}

/// The scans failed and every key was released (`release_all`): the four keys too.
pub fn drop_keys() {
    READING.store(false, Relaxed);
    ARMED.store(false, Relaxed);
    HAS_PAD.store(false, Relaxed);
    unvisited(Fast::disarm);
}

/// The pass's report `r`, with the four keys' half as it is now, handed to the report task when it is not the one sent
/// last. `stamp` runs just before that. Made and handed over in one piece, with the visits kept out: a visit between
/// the two would have its newer report overtaken by this one, and its key stuck. Returns whether one went.
///
/// The bootloader key's report goes as it is, and the visits end with it: the board is about to restart.
pub fn give(r: &Reports, stamp: impl FnOnce()) -> bool {
    if r.bootloader {
        READING.store(false, Relaxed);
        CLOSING.store(true, Relaxed);
        stamp();
        crate::signal_report(*r);
        return true;
    }
    with(|f| {
        f.give(&r.keyboard, |keyboard| {
            stamp();
            crate::signal_report(Reports { keyboard, ..*r });
        })
    })
}

/// Every so many passes: the report sent last goes again when it is not what the endpoint has.
fn heal() {
    if !PASSES.load(Relaxed).is_multiple_of(TRY_EVERY) {
        return;
    }
    with(|f| {
        if let Some(host) = crate::endpoint_has()
            && let Some(keyboard) = f.heal(&host)
        {
            HEALED.store(HEALED.load(Relaxed).wrapping_add(1), Relaxed);
            crate::diag::report_untimed();
            crate::signal_report(Reports {
                keyboard,
                ..Reports::default()
            });
        }
    });
}

/// A fast report of the scan that started `c` cycles ago is in the FIFO.
pub fn in_fifo(c: u32) {
    // over a period: it waited in the endpoint for a host that was not asking, which is not the board's work
    if c > PERIOD_US * PER_US {
        return;
    }
    if FIFO.load(Relaxed) == 0 {
        FIFO.store(c.saturating_mul(16), Relaxed);
    }
    crate::diag::average(&FIFO, c);
}

/// The host took a fast report `waited` cycles after it was in the FIFO.
pub fn taken(waited: u32) {
    TAKEN.store(TAKEN.load(Relaxed).wrapping_add(1), Relaxed);
    if waited > PERIOD_US * PER_US / 2 {
        LATE.store(LATE.load(Relaxed).wrapping_add(1), Relaxed);
    }
}

/// The end of a pass while a switch is on: arms the fast path when it can be, and feeds the meter. `open`: the pass's
/// own part of the gate. `t0`: the scan's start.
#[cold]
#[inline(never)]
pub fn end_of_pass(p: &Pass, open: bool, t0: u32) {
    let passes = PASSES.load(Relaxed).wrapping_add(1);
    PASSES.store(passes, Relaxed);
    let try_now = passes.is_multiple_of(TRY_EVERY);
    if open && try_now && !armed() && usable() {
        scan_shared(|s| {
            let Some(plan) = plan(s) else {
                return;
            };
            let flags = FLAGS.load(Relaxed);
            READING.store(false, Relaxed);
            unvisited(|f| f.arm(&plan, flags, p.last.keyboard, p.last_pad));
            BOUND.lock(|b| b.set(Some(plan.bound())));
            CLOSING.store(false, Relaxed);
            HAS_PAD.store(plan.has_pad(), Relaxed);
            ARMED.store(true, Relaxed);
            ARMS.store(ARMS.load(Relaxed).wrapping_add(1), Relaxed);
            READING.store(true, Relaxed);
        });
    }
    if metering() {
        METER.lock(|m| {
            if let Some(m) = m.borrow_mut().as_deref_mut() {
                scan_shared(|s| measure(m, s, p, try_now, t0));
            }
        });
    }
}

fn plan(s: &Shared) -> Option<wasd::Plan> {
    wasd::plan(
        &s.profiles.engine,
        &s.front,
        &s.kb,
        s.profiles.keymap_for(false),
        s.profiles.modes.raw(),
        s.profiles.keymap_gen(),
    )
}

// ---------------------------------------------------------------------------------------------------------------
// The meter

/// In SRAM: only the scan task and the vendor task touch it, and it is off but for a measurement.
#[unsafe(link_section = ".sram")]
static mut METER_MEM: MaybeUninit<Meter> = MaybeUninit::uninit();
static METER: Mutex<ThreadModeRawMutex, RefCell<Option<&'static mut Meter>>> =
    Mutex::new(RefCell::new(None));
/// The usages of the four keys the meter times.
static USAGES: [AtomicU8; wasd::KEYS] = [const { AtomicU8::new(0) }; wasd::KEYS];
/// The reports written to the endpoint while it is on: the four keys' bits and the host's count before it.
static WRITTEN: Channel<CriticalSectionRawMutex, (u8, u32), 8> = Channel::new();
/// In `WRITTEN`'s bits: the report waited for the one before it, whose completion could be taken for its own.
const UNTIMED: u8 = 1 << 7;
/// The one that is still in the endpoint, + 1 << 8 (0: none), and its count.
static WAITING: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

/// Once, before the scan task starts.
#[allow(unsafe_code)]
pub fn init() {
    // SAFETY: called once, before the scan starts: nothing else touches either yet (`READING` is false), and
    // `METER_MEM` has no other name.
    let m = unsafe {
        (*addr_of_mut!(FAST)).write(Fast::new());
        (*addr_of_mut!(METER_MEM)).write(Meter::new(PER_US))
    };
    METER.lock(|c| *c.borrow_mut() = Some(m));
}

/// `hid_task` wrote `r` to the endpoint; the host had taken `before` reports when it was asked to, `after` when it was done.
pub fn written(r: &NkroReport, before: u32, after: u32) {
    let mut bits = 0;
    for (n, u) in USAGES.iter().enumerate() {
        let u = u.load(Relaxed);
        if u != 0 && r.contains(u) {
            bits |= 1 << n;
        }
    }
    if after != before {
        bits |= UNTIMED;
    }
    let _ = WRITTEN.try_send((bits, before));
}

fn measure(m: &mut Meter, s: &Shared, p: &Pass, try_now: bool, t0: u32) {
    let (stamp, keymap_gen) = (s.profiles.engine.steps_stamp(), s.profiles.keymap_gen());
    if !m.fits(stamp, keymap_gen) {
        if try_now && let Some(plan) = plan(s) {
            m.set(plan);
            for (to, from) in USAGES.iter().zip(m.usages()) {
                to.store(from, Relaxed);
            }
        }
        return;
    }
    // when each select state's inputs were sampled, from the scan's start (the chain's own arithmetic)
    const EVERY_NS: u32 = (CHAIN_NS - LAST_NS) / SCAN_STEPS as u32;
    m.scan(&p.keys, &s.front, |state| {
        let ns = STEP_NS + MUX_SETTLE_NS + u32::from(state) * EVERY_NS;
        t0.wrapping_add(steno_common::sof::ticks(SYSCLK_HZ, ns))
    });
    // the reports the host has taken since
    let (count, at) = lykboard_board::usb::keyboard_sent();
    loop {
        let (bits, before) = match WAITING[0].load(Relaxed) {
            0 => {
                let Ok(w) = WRITTEN.try_receive() else {
                    break;
                };
                w
            }
            w => (w as u8, WAITING[1].load(Relaxed)),
        };
        let after = before.wrapping_add(u32::from(bits & UNTIMED != 0));
        let bits = bits & !UNTIMED;
        match Completion::of(before, after, count) {
            Completion::Waiting => {
                WAITING[0].store(u32::from(bits) | 1 << 8, Relaxed);
                WAITING[1].store(before, Relaxed);
                break;
            }
            Completion::Last => m.taken(bits, at),
            Completion::Unknown => m.missed(bits),
        }
        WAITING[0].store(0, Relaxed);
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The pages

pub fn diag() -> DiagWasd {
    let sat = |v: u32| v.min(u32::from(u16::MAX)) as u16;
    let (steps, edges, refuted) = with(|f| (f.steps, f.edges, f.refuted));
    let mut state = 0;
    for (on, bit) in [
        (armed(), wasd_state::ARMED),
        (has_pad(), wasd_state::PAD),
        (crate::sampler::running(), wasd_state::TIMER),
        (crate::sof::follow::held(), wasd_state::LOCKED),
        (lykboard_board::usb::high_speed(), wasd_state::HIGH_SPEED),
    ] {
        if on {
            state |= bit;
        }
    }
    let (work, margin) = aim().unwrap_or((0, 0));
    let (skipped, off_q4) = crate::sof::follow::steering();
    DiagWasd {
        flags: FLAGS.load(Relaxed),
        state,
        fault: FAULT.load(Relaxed),
        margin_us: (margin / PER_US) as u8,
        arms: ARMS.load(Relaxed),
        visits: VISITS.load(Relaxed),
        steps,
        edges,
        refuted: sat(refuted),
        reports: REPORTS.load(Relaxed),
        taken: TAKEN.load(Relaxed),
        late: LATE.load(Relaxed),
        visit_max_q4: sat(VISIT_MAX.load(Relaxed).saturating_mul(16) / PER_US),
        visit_mean_q4: sat(STILL_AVG.load(Relaxed) / PER_US),
        work_us: sat(work / PER_US),
        skipped,
        off_q4,
        healed: HEALED.load(Relaxed),
        behind: sat(lykboard_board::usb::sof_behind()),
    }
}

pub fn meter() -> DiagMeter {
    METER.lock(|m| {
        m.borrow()
            .as_deref()
            .map_or_else(DiagMeter::default, |m| DiagMeter {
                press: m.press,
                release: m.release,
                alone: m.alone,
                socd: m.socd,
            })
    })
}
