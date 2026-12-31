//! Fault visibility on the board side: the counters the scan and USB tasks keep, the boot readings, and the two
//! answers of `Request::Diag` (`steno_common::diag` decides what the numbers mean and is host-tested).
//!
//! The counters are relaxed atomics (a few dozen bytes of DTCM, counted in the budget). Nothing here runs in the scan
//! loop's hot path but the `fetch_add` / `fetch_max` of a fault or a maximum. UNVERIFIED on hardware: every register
//! read here (the reference-voltage address and sample time, the OTG core ID, the PHY registers, the stack symbols).

use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, Ordering::Relaxed};
use embassy_stm32::pac;
use steno_common::diag::{
    self, DiagBus, DiagEdge, DiagFaults, DiagFirst, DiagPass, DiagRest, DiagSampler, DiagScan,
    FIFO_HIST_US, FIRST_HIST_US, ResetCause, STACK_PAINT, SelfTest, SelfTestInput, StopReason,
    cpu_flags, edge_split, edge_stage, first_flags, latency, pass_phase, rest_part, sat16,
    scan_phase,
};
use steno_common::flash_layout::RESET_CAUSE_ADDR;

/// Steps that timed out, per ADC.
pub static ADC_TIMEOUTS: [AtomicU32; 3] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];
pub static DMA_RESTARTS: AtomicU32 = AtomicU32::new(0);
pub static LATE_SCANS: AtomicU32 = AtomicU32::new(0);
/// The scan loop's timing (`DiagScan`, page 4): passes, slots skipped, the period in force, the longest late start.
pub static SCANS: AtomicU32 = AtomicU32::new(0);
pub static MISSED_SLOTS: AtomicU32 = AtomicU32::new(0);
pub static PERIOD_US: AtomicU32 = AtomicU32::new(0);
pub static MAX_LATE_US: AtomicU32 = AtomicU32::new(0);
/// Flash sector erases since boot (`store`): each stalls the CPU for a few hundred ms, so the scan after one is late by
/// that; its lateness is left out of `MAX_LATE_US` (the saves line has the stall).
pub static ERASES: AtomicU32 = AtomicU32::new(0);
/// Per `scan_phase`: the longest, cycles, and an average over about the last 64 passes, cycles x 16.
static PHASE_MAX: [AtomicU32; scan_phase::COUNT] = [const { AtomicU32::new(0) }; scan_phase::COUNT];
static PHASE_AVG: [AtomicU32; scan_phase::COUNT] = [const { AtomicU32::new(0) }; scan_phase::COUNT];
/// Per `pass_phase`, as `PHASE_MAX` and `PHASE_AVG`.
static PASS_MAX: [AtomicU32; pass_phase::COUNT] = [const { AtomicU32::new(0) }; pass_phase::COUNT];
static PASS_AVG: [AtomicU32; pass_phase::COUNT] = [const { AtomicU32::new(0) }; pass_phase::COUNT];
/// Passes that rested and that ran in full (`steno_common::rest`).
pub static RESTED: AtomicU32 = AtomicU32::new(0);
pub static FULL: AtomicU32 = AtomicU32::new(0);
/// The cycle counter against the time driver: the pair read at a pass 4096 passes ago, and the rate between that one
/// and the next (cycles per millisecond).
static CLOCK_AT: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
static CYCLES_PER_MS: AtomicU32 = AtomicU32::new(0);
/// CCSIDR of the instruction and the data cache, read at boot.
static CCSIDR: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
pub static MAX_SCAN_CYCLES: AtomicU32 = AtomicU32::new(0);
pub static REPORT_DROPS: AtomicU32 = AtomicU32::new(0);
/// The keyboard report's way out, for `lykboard-calib typetest` (`steno_protocol::tagteam::TypeTest`): reports the
/// scan task handed over, reports the USB task wrote to the endpoint, writes that failed, reports the radio task
/// took. With `REPORT_DROPS` they add up at rest; a report in none of them was lost on the board.
pub static REPORTS_GIVEN: AtomicU32 = AtomicU32::new(0);
pub static REPORTS_SENT: AtomicU32 = AtomicU32::new(0);
pub static REPORT_WRITE_ERRORS: AtomicU32 = AtomicU32::new(0);
pub static REPORTS_RADIO: AtomicU32 = AtomicU32::new(0);
pub static BUS_RESETS: AtomicU16 = AtomicU16::new(0);
pub static REMOTE_WAKEUPS: AtomicU16 = AtomicU16::new(0);
pub static SUSPENDS: AtomicU16 = AtomicU16::new(0);
pub static RESUMES: AtomicU16 = AtomicU16::new(0);
pub static SAVE_LAST_US: AtomicU32 = AtomicU32::new(0);
pub static SAVE_MAX_US: AtomicU32 = AtomicU32::new(0);
pub static SAVES: AtomicU16 = AtomicU16::new(0);
/// `suspend::Policy` as a number (volatile, set by the vendor command), and whether the sensor rail is off now.
pub static SUSPEND_POLICY: AtomicU8 = AtomicU8::new(0);
pub static GATED: AtomicU8 = AtomicU8::new(0);

static SELF_TEST: AtomicU32 = AtomicU32::new(0);
static RESET: AtomicU8 = AtomicU8::new(0);
static STOP: AtomicU8 = AtomicU8::new(0);
static STOP_DETAIL: AtomicU8 = AtomicU8::new(0);
static VDDA_MV: AtomicU16 = AtomicU16::new(0);
static OTG_ID: AtomicU32 = AtomicU32::new(0);
static PHY: AtomicU8 = AtomicU8::new(0);
static SPEED: AtomicU8 = AtomicU8::new(0);
static BOOT_INPUT: [AtomicU32; 4] = [
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
];

unsafe extern "C" {
    /// End of the SRAM statics (memory.x) and the top of the stack.
    static __esram: u32;
    static _stack_start: u32;
}

/// Flash size (KB, 16 bit) and the reference voltage's factory reading (taken at 3.3 V): system memory of the F72x /
/// F73x, from the reference manual's "Device electronic signature" and ADC chapters (not in the repo's notes, so
/// UNVERIFIED: a wrong address shows as a failed `adc reference` / `flash map` self-test, not as a fault).
const FLASH_SIZE_REG: *const u16 = 0x1FF0_7A22 as *const u16;
const VREFINT_CAL_REG: *const u16 = 0x1FF0_7A2A as *const u16;

/// The reset cause the bootloader left, else RCC_CSR (a firmware started without the bootloader, e.g. by a probe).
fn reset_cause() -> ResetCause {
    // SAFETY: a reserved RAM word, written by the bootloader only (`board::watchdog`).
    let w = unsafe { core::ptr::read_volatile(RESET_CAUSE_ADDR as *const u32) };
    // consumed: a later reset that does not pass the bootloader must not report this one again
    // SAFETY: as above.
    unsafe { core::ptr::write_volatile(RESET_CAUSE_ADDR as *mut u32, 0) };
    diag::unpack_cause(w).unwrap_or_else(|| {
        let csr = pac::RCC.csr().read().0;
        pac::RCC.csr().modify(|r| r.set_rmvf(true));
        ResetCause::from_csr(csr)
    })
}

/// ADC1 reading of the internal reference, averaged over 8 conversions; 0 if it never completed. Runs before the
/// scanner configures the ADCs (which resets them again).
fn read_vrefint() -> u16 {
    use pac::adc::vals::SampleTime;
    use pac::adccommon::vals::Adcpre;
    pac::RCC.apb2enr().modify(|w| w.set_adc1en(true));
    cortex_m::asm::dsb();
    pac::ADC123_COMMON.ccr().modify(|w| {
        w.set_adcpre(Adcpre::DIV4);
        w.set_tsvrefe(true);
    });
    let a = pac::ADC1;
    a.cr2().write(|w| w.set_adon(true));
    lykboard_board::delay_us(5, steno_common::clocks::SYSCLK_HZ);
    a.cr1().write(|_| {});
    a.smpr1().modify(|w| w.set_smp(7, SampleTime::CYCLES480));
    a.sqr1().modify(|w| w.set_l(0));
    a.sqr3().modify(|w| w.set_sq(0, 17));
    let mut sum = 0u32;
    let mut n = 0u32;
    for _ in 0..8 {
        a.sr().write(|w| w.0 = 0);
        a.cr2().modify(|w| w.set_swstart(true));
        let mut spins = 0u32;
        while !a.sr().read().eoc() {
            spins += 1;
            if spins > 200_000 {
                break;
            }
        }
        if a.sr().read().eoc() {
            sum += a.dr().read().0 & 0xFFF;
            n += 1;
        }
    }
    a.cr2().write(|w| w.set_adon(false));
    pac::ADC123_COMMON.ccr().modify(|w| w.set_tsvrefe(false));
    (sum.checked_div(n).unwrap_or(0)) as u16
}

/// Boot readings: the reset cause, the self-test (the USB checks wait for `usb_started`), the stack paint. Call
/// early in `main`, after the clocks are up and before the scanner exists.
pub fn boot() {
    RESET.store(reset_cause().0, Relaxed);
    let (stop, detail) = lykboard_board::boot_request::take_stop();
    STOP.store(stop.0, Relaxed);
    STOP_DETAIL.store(detail, Relaxed);
    paint_stack();
    let cr = pac::RCC.cr().read().0;
    let cfgr = pac::RCC.cfgr().read().0;
    // SAFETY: system memory, always readable (word aligned half-words).
    let (flash_kb, cal) = unsafe {
        (
            core::ptr::read_volatile(FLASH_SIZE_REG),
            core::ptr::read_volatile(VREFINT_CAL_REG),
        )
    };
    let raw = read_vrefint();
    VDDA_MV.store(diag::vdda_mv(raw, cal), Relaxed);
    let input = SelfTestInput {
        rcc_cr: cr,
        rcc_cfgr: cfgr,
        flash_kb,
        vrefint_raw: raw,
        vrefint_cal: cal,
        ..SelfTestInput::default()
    };
    BOOT_INPUT[0].store(cr, Relaxed);
    BOOT_INPUT[1].store(cfgr, Relaxed);
    BOOT_INPUT[2].store(u32::from(flash_kb) | (u32::from(raw) << 16), Relaxed);
    BOOT_INPUT[3].store(u32::from(cal), Relaxed);
    SELF_TEST.store(diag::self_test(&input, false).0, Relaxed);
}

/// The USB core has been configured by the host: its ID and PHY state, and the USB self-test checks.
pub fn usb_started() {
    // SAFETY: OTG_HS core ID register (offset 0x3C of the OTG_HS block), a read-only peripheral read.
    let id = unsafe {
        core::ptr::read_volatile((pac::USB_OTG_HS.as_ptr() as usize + 0x3C) as *const u32)
    };
    // SAFETY: USBPHYC LDO and PLL1 registers (`board::usb`), reads.
    let (ldo, pll) = unsafe {
        (
            core::ptr::read_volatile((0x4001_7C00usize + 0x18) as *const u32),
            core::ptr::read_volatile(0x4001_7C00usize as *const u32),
        )
    };
    OTG_ID.store(id, Relaxed);
    let hs = pac::USB_OTG_HS.dsts().read().enumspd().to_bits() == 0;
    PHY.store(
        DiagBus::phy_bits(ldo, pll) | if hs { diag::phy::HIGH_SPEED } else { 0 },
        Relaxed,
    );
    SPEED.store(if hs { 1 } else { 2 }, Relaxed);
    let bi = |i: usize| BOOT_INPUT[i].load(Relaxed);
    let input = SelfTestInput {
        rcc_cr: bi(0),
        rcc_cfgr: bi(1),
        flash_kb: bi(2) as u16,
        vrefint_raw: (bi(2) >> 16) as u16,
        vrefint_cal: bi(3) as u16,
        otg_id: id,
        phyc_ldo: ldo,
        phyc_pll1: pll,
    };
    SELF_TEST.store(diag::self_test(&input, true).0, Relaxed);
}

fn stack_bounds() -> (usize, usize) {
    // linker symbols: only their addresses are used
    (
        core::ptr::addr_of!(__esram) as usize,
        core::ptr::addr_of!(_stack_start) as usize,
    )
}

/// Fills the unused stack with a pattern (below the current stack pointer, with 1 KB to spare) so the high-water mark
/// can be found later. About 0.2 ms at boot.
fn paint_stack() {
    let (lo, _) = stack_bounds();
    let sp = cortex_m::register::msp::read() as usize;
    let hi = (sp.saturating_sub(1024)) & !3;
    let mut a = lo;
    while a < hi {
        // SAFETY: below the stack pointer there is only unused stack; nothing else lives between __esram and it.
        unsafe { core::ptr::write_volatile(a as *mut u32, STACK_PAINT) };
        a += 4;
    }
}

/// The stack's high-water mark found by the last [`measure_stack`], bytes (0 before the first).
static STACK_USED: AtomicU32 = AtomicU32::new(0);

/// Walks the painted words from the bottom for the stack's high-water mark (`faults` reports it). An untouched
/// stack is about 25 KB of words to read, which took one stretch of up to 0.5 ms (a late scan at every `diag`), so the
/// walk yields to the other tasks after every 2 KB. Words used while it waits are not seen until the next walk.
pub async fn measure_stack() {
    let (lo, top) = stack_bounds();
    let mut a = lo;
    let mut chunks = 0u32;
    while a < top {
        let mut chunk = [0u32; 64];
        let n = ((top - a) / 4).min(64);
        for (i, c) in chunk[..n].iter_mut().enumerate() {
            // SAFETY: inside the stack region (between __esram and _stack_start), word aligned.
            *c = unsafe { core::ptr::read_volatile((a + 4 * i) as *const u32) };
        }
        if diag::leading_paint(&chunk[..n]) < n {
            break;
        }
        a += 4 * n;
        chunks += 1;
        if chunks.is_multiple_of(8) {
            embassy_futures::yield_now().await;
        }
    }
    STACK_USED.store((top - a) as u32, Relaxed);
}

/// (used, total) bytes of stack: the high-water mark of the last [`measure_stack`].
fn stack_use() -> (u32, u32) {
    let (lo, top) = stack_bounds();
    (STACK_USED.load(Relaxed), (top - lo) as u32)
}

/// 3V3A measured at boot (mV; 0: not measured), the ADC's full scale.
/// Why the app stopped itself before this boot (taken in [`boot`]).
#[cfg_attr(not(feature = "wireless"), allow(dead_code))]
pub fn boot_stop() -> StopReason {
    StopReason(STOP.load(Relaxed))
}

/// The reset cause of this boot (read in [`boot`]).
#[cfg_attr(not(feature = "wireless"), allow(dead_code))]
pub fn boot_reset() -> ResetCause {
    ResetCause(RESET.load(Relaxed))
}

pub fn vdda_mv() -> u16 {
    VDDA_MV.load(Relaxed)
}

/// The fault page.
pub fn faults() -> DiagFaults {
    let (used, total) = stack_use();
    DiagFaults {
        self_test: SelfTest(SELF_TEST.load(Relaxed)),
        reset: ResetCause(RESET.load(Relaxed)),
        stop: StopReason(STOP.load(Relaxed)),
        stop_detail: STOP_DETAIL.load(Relaxed),
        vdda_mv: VDDA_MV.load(Relaxed),
        adc_timeouts: [
            ADC_TIMEOUTS[0].load(Relaxed),
            ADC_TIMEOUTS[1].load(Relaxed),
            ADC_TIMEOUTS[2].load(Relaxed),
        ],
        dma_restarts: DMA_RESTARTS.load(Relaxed),
        late_scans: LATE_SCANS.load(Relaxed),
        max_scan_cycles: MAX_SCAN_CYCLES.load(Relaxed),
        report_drops: REPORT_DROPS.load(Relaxed),
        stack_used: used,
        stack_total: total,
    }
}

/// The bus page.
pub fn bus() -> DiagBus {
    let sof = crate::sof::snapshot();
    DiagBus {
        otg_id: OTG_ID.load(Relaxed),
        phy: PHY.load(Relaxed),
        speed: SPEED.load(Relaxed),
        suspend_policy: SUSPEND_POLICY.load(Relaxed),
        suspend_flags: (if crate::SUSPENDED.load(Relaxed) {
            steno_common::suspend::flags::SUSPENDED
        } else {
            0
        }) | (if GATED.load(Relaxed) != 0 {
            steno_common::suspend::flags::GATED
        } else {
            0
        }),
        suspends: SUSPENDS.load(Relaxed),
        resumes: RESUMES.load(Relaxed),
        bus_resets: BUS_RESETS.load(Relaxed),
        remote_wakeups: REMOTE_WAKEUPS.load(Relaxed),
        sof_state: sof.state as u8,
        sof_sofs: sof.sofs,
        sof_locks: sat16(sof.locks),
        sof_losses: sat16(sof.losses),
        sof_peak_err: sat16(sof.peak_err),
        sof_mean_err_q8: sat16(sof.mean_err_q8),
        sof_ppm: sof.ppm,
        save_last_us: SAVE_LAST_US.load(Relaxed),
        save_max_us: SAVE_MAX_US.load(Relaxed),
        saves: SAVES.load(Relaxed),
    }
}

/// One scan pass's phases, cycles (`scan_phase` order). A few adds and shifts: no division in the scan loop.
#[inline]
pub fn record_phases(cycles: [u32; scan_phase::COUNT]) {
    for ((c, max), avg) in cycles.iter().zip(&PHASE_MAX).zip(&PHASE_AVG) {
        max.fetch_max(*c, Relaxed);
        average(avg, *c);
    }
}

pub fn average(avg: &AtomicU32, cycles: u32) {
    // exponential average, 1/64 of the step: x16 so that it keeps a fraction of a cycle's resolution
    let x = cycles.saturating_mul(16);
    let a = avg.load(Relaxed);
    avg.store(
        if x >= a {
            a + ((x - a) >> 6)
        } else {
            a - ((a - x) >> 6)
        },
        Relaxed,
    );
}

/// Per `rest_part`, over the passes that rested (as `PHASE_MAX` and `PHASE_AVG`), and the scans filtered in steps.
static REST_MAX: [AtomicU32; rest_part::COUNT] = [const { AtomicU32::new(0) }; rest_part::COUNT];
static REST_AVG: [AtomicU32; rest_part::COUNT] = [const { AtomicU32::new(0) }; rest_part::COUNT];
pub static STEPPED: AtomicU32 = AtomicU32::new(0);

/// A pass that rested: the cycle counter at each of its marks, `rest_part::COUNT + 1` of them (a part is the
/// stretch between two; the ADC scan lies between the first part's end and the second's start, so that one takes
/// its own pair). A few adds and shifts, as [`record_phases`].
#[inline]
pub fn record_rest(top: u32, marks: &[u32; rest_part::COUNT]) {
    REST_MAX[0].fetch_max(top, Relaxed);
    average(&REST_AVG[0], top);
    for n in 1..rest_part::COUNT {
        let c = marks[n].wrapping_sub(marks[n - 1]);
        REST_MAX[n].fetch_max(c, Relaxed);
        average(&REST_AVG[n], c);
    }
}

/// The rest page: a rest pass part by part, the ITCM, the scans filtered in steps.
pub fn rest() -> DiagRest {
    let per_us = (lykboard_board::leds::hclk_hz() / 1_000_000).max(1);
    let sat = |v: u32| v.min(u32::from(u16::MAX)) as u16;
    DiagRest {
        max_us: core::array::from_fn(|n| sat(REST_MAX[n].load(Relaxed) / per_us)),
        mean_q4: core::array::from_fn(|n| sat(REST_AVG[n].load(Relaxed) / per_us)),
        itcm_bytes: sat(crate::itcm::used()),
        stepped: STEPPED.load(Relaxed),
    }
}

/// One part of a pass's engine phase (`pass_phase`), cycles.
#[inline]
pub fn record_part(part: usize, cycles: u32) {
    PASS_MAX[part].fetch_max(cycles, Relaxed);
    average(&PASS_AVG[part], cycles);
}

/// Once per pass, with the cycle counter and the time driver's microseconds read together at its start: every 4096th
/// pass gives the counter's real rate (a division then, about one in half a second at 8 kHz).
#[inline]
pub fn clock_sample(scans: u32, cycles: u32, micros: u32) {
    if scans & 0xFFF != 0 {
        return;
    }
    let (c0, t0) = (
        CLOCK_AT[0].swap(cycles, Relaxed),
        CLOCK_AT[1].swap(micros, Relaxed),
    );
    let (dc, dt) = (cycles.wrapping_sub(c0), micros.wrapping_sub(t0));
    // the counter wraps every 19.9 s at 216 MHz: only a stretch well inside that is a measurement
    if (1000..10_000_000).contains(&dt) && scans != 0 {
        CYCLES_PER_MS.store((u64::from(dc) * 1000 / u64::from(dt)) as u32, Relaxed);
    }
}

/// The caches' size registers, read once the caches are set up (`main`).
pub fn cpu_boot() {
    const CCSIDR_REG: *const u32 = 0xE000_ED80 as *const u32;
    const CSSELR_REG: *mut u32 = 0xE000_ED84 as *mut u32;
    for (sel, slot) in [(1u32, 0usize), (0, 1)] {
        // SAFETY: the Cortex-M7's cache size selection and ID registers (ARMv7-M B3.2): a write that selects which
        // cache CCSIDR describes (level 1, bit 0: instruction), and a read. Nothing else uses the selection.
        let v = unsafe {
            core::ptr::write_volatile(CSSELR_REG, sel);
            cortex_m::asm::isb();
            core::ptr::read_volatile(CCSIDR_REG)
        };
        CCSIDR[slot].store(v, Relaxed);
    }
}

/// The pass page: the engine phase's parts, the passes that rested, what the CPU runs on.
pub fn pass() -> DiagPass {
    const CCR_REG: *const u32 = 0xE000_ED14 as *const u32;
    let hclk = lykboard_board::leds::hclk_hz();
    let per_us = (hclk / 1_000_000).max(1);
    let sat = |v: u32| v.min(u32::from(u16::MAX)) as u16;
    // SAFETY: SCB_CCR, a read (bit 17 IC, bit 16 DC: the caches are on).
    let ccr = unsafe { core::ptr::read_volatile(CCR_REG) };
    let acr = pac::FLASH.acr().read();
    let mut cpu = 0;
    for (on, bit) in [
        (ccr & (1 << 17) != 0, cpu_flags::ICACHE),
        (ccr & (1 << 16) != 0, cpu_flags::DCACHE),
        (acr.prften(), cpu_flags::PREFETCH),
        (acr.arten(), cpu_flags::ART),
        (crate::rest_off(), cpu_flags::REST_OFF),
    ] {
        if on {
            cpu |= bit;
        }
    }
    DiagPass {
        rested: RESTED.load(Relaxed),
        full: FULL.load(Relaxed),
        max_us: core::array::from_fn(|n| sat(PASS_MAX[n].load(Relaxed) / per_us)),
        mean_q4: core::array::from_fn(|n| sat(PASS_AVG[n].load(Relaxed) / per_us)),
        cpu,
        flash_latency: acr.latency().to_bits(),
        icache_kb: diag::cache_kb(CCSIDR[0].load(Relaxed)),
        dcache_kb: diag::cache_kb(CCSIDR[1].load(Relaxed)),
        hclk_mhz: sat(hclk / 1_000_000),
        cycles_per_ms: CYCLES_PER_MS.load(Relaxed),
        led_max_us: crate::leds::parts_us(),
    }
}

/// The scan timing page. Cycles become microseconds at the core clock now (half of it in the low-power stage).
pub fn scan() -> DiagScan {
    let per_us = (lykboard_board::leds::hclk_hz() / 1_000_000).max(1);
    let sat = |v: u32| v.min(u32::from(u16::MAX)) as u16;
    DiagScan {
        scans: SCANS.load(Relaxed),
        uptime_ms: crate::now_ms(),
        // the loop's skipped slots, and the periods in which the timer took no scan (`crate::sampler`)
        missed_slots: MISSED_SLOTS
            .load(Relaxed)
            .wrapping_add(crate::sampler::missed()),
        late_starts: LATE_SCANS.load(Relaxed),
        period_us: sat(PERIOD_US.load(Relaxed)),
        max_late_us: sat(MAX_LATE_US.load(Relaxed)),
        max_us: core::array::from_fn(|n| sat(PHASE_MAX[n].load(Relaxed) / per_us)),
        mean_q4: core::array::from_fn(|n| sat(PHASE_AVG[n].load(Relaxed) / per_us)),
    }
}

/// The keyboard report's latency (`steno_common::diag::latency`): reports timed, the scan start (cycle counter) of the
/// last report handed over, and per stretch the longest and the recent mean (as `PHASE_MAX` and `PHASE_AVG`).
static LAT_REPORTS: AtomicU32 = AtomicU32::new(0);
static LAT_T0: AtomicU32 = AtomicU32::new(0);
static LAT_MAX: [AtomicU32; latency::COUNT] = [const { AtomicU32::new(0) }; latency::COUNT];
static LAT_AVG: [AtomicU32; latency::COUNT] = [const { AtomicU32::new(0) }; latency::COUNT];

/// The report last handed over came from a pass that ran in full (a key edge, or the keymap's own timing): only
/// those are timed. A report the typer made on a rest pass (text typed for the brain) has no scan that saw its key.
static LAT_KEYED: AtomicBool = AtomicBool::new(false);
/// Page 9 (`steno_common::diag::DiagEdge`): a full pass that handed a keyboard report over, stage by stage (as
/// `PHASE_MAX` and `PHASE_AVG`); the reports by their latency into the FIFO; a timer scan's age when its pass
/// begins; the scan task's wake after the timer's word.
static EDGE_MAX: [AtomicU32; edge_stage::COUNT] = [const { AtomicU32::new(0) }; edge_stage::COUNT];
static EDGE_AVG: [AtomicU32; edge_stage::COUNT] = [const { AtomicU32::new(0) }; edge_stage::COUNT];
static FIFO_HIST: [AtomicU16; FIFO_HIST_US.len() + 1] =
    [const { AtomicU16::new(0) }; FIFO_HIST_US.len() + 1];
static SPLIT_MAX: [AtomicU32; edge_split::COUNT] = [const { AtomicU32::new(0) }; edge_split::COUNT];
static SPLIT_AVG: [AtomicU32; edge_split::COUNT] = [const { AtomicU32::new(0) }; edge_split::COUNT];
static AGE: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
/// Page 10 (`steno_common::diag::DiagFirst`): the reports that went first (`steno_common::early`): how many, how
/// many the walk replaced, from the scan's start and from the gate to the hand-over (longest, mean), and their
/// latency into the FIFO by bucket. `LAT_FIRST`: the report last handed over was one of them.
static FIRST_N: AtomicU32 = AtomicU32::new(0);
static FIRST_WRONG: AtomicU32 = AtomicU32::new(0);
static FIRST_GIVEN: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
static FIRST_OWN: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
static FIRST_HIST: [AtomicU16; FIRST_HIST_US.len() + 1] =
    [const { AtomicU16::new(0) }; FIRST_HIST_US.len() + 1];
static LAT_FIRST: AtomicBool = AtomicBool::new(false);
/// ... or one of the WASD fast path's (`crate::wasd`).
static LAT_FAST: AtomicBool = AtomicBool::new(false);
/// From a scan's start to its report that went first in the FIFO: the recent mean (as `PHASE_AVG`), and whether
/// one was timed.
static FIRST_FIFO: AtomicU32 = AtomicU32::new(0);
static WOKE: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];

/// What the report task reads of a pass's report as it takes it, set just before the report goes; the arguments as
/// [`report_given`]'s. Returns the cycle counter then.
pub fn stamp_given(t0: u32, marks: &[u32; 5]) -> u32 {
    LAT_T0.store(t0, Relaxed);
    LAT_KEYED.store(marks[2] != marks[0], Relaxed);
    LAT_FIRST.store(false, Relaxed);
    LAT_FAST.store(false, Relaxed);
    cortex_m::peripheral::DWT::cycle_count()
}

/// [`stamp_given`] for a report that goes first.
pub fn stamp_first(t0: u32) -> u32 {
    LAT_T0.store(t0, Relaxed);
    LAT_KEYED.store(true, Relaxed);
    LAT_FIRST.store(true, Relaxed);
    LAT_FAST.store(false, Relaxed);
    cortex_m::peripheral::DWT::cycle_count()
}

/// A keyboard report is handed to the USB task by the pass of the scan that started at `t0` (cycle counter).
/// `t_adc`: the scan's last key through the filter; `marks`: the gate, the end of the stages before the keymap, the
/// end of the keymap's (all three the gate's on a pass that rested: the report is the typer's, and is not timed);
/// then the two marks inside those stages (`edge_split`): the gestures done, the reports built.
/// `now`: when it went ([`stamp_given`]).
#[inline(never)]
pub fn report_given(t0: u32, t_adc: u32, marks: &[u32; 5], now: u32) {
    if marks[2] == marks[0] {
        return;
    }
    LAT_REPORTS.store(LAT_REPORTS.load(Relaxed).wrapping_add(1), Relaxed);
    report_at(latency::GIVEN, t0, now);
    let ends = [t_adc, marks[0], marks[1], marks[2], now];
    let mut from = t0;
    for (n, end) in ends.into_iter().enumerate() {
        let c = end.wrapping_sub(from);
        EDGE_MAX[n].fetch_max(c, Relaxed);
        average(&EDGE_AVG[n], c);
        from = end;
    }
    let splits = [
        marks[3].wrapping_sub(marks[0]),
        marks[4].wrapping_sub(marks[1]),
    ];
    for (n, c) in splits.into_iter().enumerate() {
        SPLIT_MAX[n].fetch_max(c, Relaxed);
        average(&SPLIT_AVG[n], c);
    }
}

/// A keyboard report goes first (`steno_common::early`), handed to the USB task now by the pass of the scan that
/// started at `t0`, before the pass's other stages. `t_adc`: the scan's last key through the filter; `t_gate`: the
/// gate. Timed like any report of a pass in full (the latency page, the edge page's histogram and its first two
/// stages), and on its own page.
/// `now`: when it went ([`stamp_first`]).
pub fn report_first(t0: u32, t_adc: u32, t_gate: u32, now: u32) {
    LAT_REPORTS.store(LAT_REPORTS.load(Relaxed).wrapping_add(1), Relaxed);
    FIRST_N.store(FIRST_N.load(Relaxed).wrapping_add(1), Relaxed);
    report_at(latency::GIVEN, t0, now);
    for (n, c) in [t_adc.wrapping_sub(t0), t_gate.wrapping_sub(t_adc)]
        .into_iter()
        .enumerate()
    {
        EDGE_MAX[n].fetch_max(c, Relaxed);
        average(&EDGE_AVG[n], c);
    }
    for (stat, c) in [
        (&FIRST_GIVEN, now.wrapping_sub(t0)),
        (&FIRST_OWN, now.wrapping_sub(t_gate)),
    ] {
        stat[0].fetch_max(c, Relaxed);
        average(&stat[1], c);
    }
}

/// The walk of a pass built another report than the one that went first: counted, and the pass's end sends the
/// walk's.
pub fn first_wrong() {
    FIRST_WRONG.store(FIRST_WRONG.load(Relaxed).wrapping_add(1), Relaxed);
}

/// A keyboard report is handed over that no scan's pass made (every key released after scans kept failing): not
/// timed.
pub fn report_untimed() {
    LAT_KEYED.store(false, Relaxed);
    LAT_FAST.store(false, Relaxed);
}

/// A keyboard report of the WASD fast path is handed over, from the interrupt that ends the scan that started at `t0`:
/// timed from there on the latency page like any other. (Plain stores: the interrupt cannot be cut short by the pass.
/// A pass that was in the middle of its own hand-over loses its report's time, not the report.)
#[cfg_attr(
    not(all(feature = "sof_follow", feature = "wireless")),
    allow(dead_code)
)]
pub fn report_from_visit(t0: u32) {
    LAT_T0.store(t0, Relaxed);
    LAT_KEYED.store(true, Relaxed);
    LAT_FIRST.store(false, Relaxed);
    LAT_FAST.store(true, Relaxed);
}

/// The report last handed over is the WASD fast path's.
pub fn report_fast() -> bool {
    LAT_FAST.load(Relaxed)
}

/// The scan start of the report last handed over, when it is timed (the USB task reads it as it takes the report).
pub fn report_t0() -> Option<u32> {
    LAT_KEYED.load(Relaxed).then(|| LAT_T0.load(Relaxed))
}

/// The report of the scan that started at `t0` reached `stretch`'s end at `now` (both the cycle counter).
pub fn report_at(stretch: usize, t0: u32, now: u32) {
    let c = now.wrapping_sub(t0);
    LAT_MAX[stretch].fetch_max(c, Relaxed);
    average(&LAT_AVG[stretch], c);
    if stretch == latency::FIFO {
        let us = c / (lykboard_board::leds::hclk_hz() / 1_000_000).max(1);
        let went_first = LAT_FIRST.load(Relaxed);
        if went_first {
            if FIRST_FIFO.load(Relaxed) == 0 {
                FIRST_FIFO.store(c.saturating_mul(16), Relaxed);
            }
            average(&FIRST_FIFO, c);
            #[cfg(feature = "sof_follow")]
            crate::sof::follow::first_in_fifo(now);
        }
        let first = &FIRST_HIST[diag::first_bucket(us)];
        for bucket in
            core::iter::once(&FIFO_HIST[diag::fifo_bucket(us)]).chain(went_first.then_some(first))
        {
            let n = bucket.load(Relaxed);
            if n != u16::MAX {
                bucket.store(n + 1, Relaxed);
            }
        }
    }
}

/// A timer scan was `cycles` old (from its first interrupt) when its last key was through the filter.
pub fn sample_age(cycles: u32) {
    AGE[0].fetch_max(cycles, Relaxed);
    average(&AGE[1], cycles);
}

/// The scan task ran `cycles` after the entry of the interrupt that woke it.
pub fn woke_after(cycles: u32) {
    WOKE[0].fetch_max(cycles, Relaxed);
    average(&WOKE[1], cycles);
}

/// The edge page: a key edge's pass stage by stage, the latency's spread, the scan task's lateness.
pub fn edge() -> DiagEdge {
    let per_us = (lykboard_board::leds::hclk_hz() / 1_000_000).max(1);
    let sat = |v: u32| v.min(u32::from(u16::MAX)) as u16;
    DiagEdge {
        fifo_hist: core::array::from_fn(|n| FIFO_HIST[n].load(Relaxed)),
        stage_max_us: core::array::from_fn(|n| sat(EDGE_MAX[n].load(Relaxed) / per_us)),
        stage_mean_q4: core::array::from_fn(|n| sat(EDGE_AVG[n].load(Relaxed) / per_us)),
        age_max_us: sat(AGE[0].load(Relaxed) / per_us),
        age_mean_q4: sat(AGE[1].load(Relaxed) / per_us),
        wake_max_us: sat(WOKE[0].load(Relaxed) / per_us),
        wake_mean_q4: sat(WOKE[1].load(Relaxed) / per_us),
        split_max_us: core::array::from_fn(|n| sat(SPLIT_MAX[n].load(Relaxed) / per_us)),
        split_mean_q4: core::array::from_fn(|n| sat(SPLIT_AVG[n].load(Relaxed) / per_us)),
    }
}

/// The recent mean of the cycles from a scan's start to its report that went first in the FIFO; `None` before the
/// first one.
#[cfg(feature = "sof_follow")]
pub fn first_fifo_cycles() -> Option<u32> {
    Some(FIRST_FIFO.load(Relaxed) / 16).filter(|&c| c != 0)
}

/// The first page: the reports that went first and the newest reading deciding. `lead`: `Frontend::lead` and
/// `lead_visits`.
pub fn first(lead: (bool, u32)) -> DiagFirst {
    let per_us = (lykboard_board::leds::hclk_hz() / 1_000_000).max(1);
    let sat = |v: u32| v.min(u32::from(u16::MAX)) as u16;
    let mut flags = 0;
    if !crate::early_off() {
        flags |= first_flags::FIRST;
    }
    if lead.0 {
        flags |= first_flags::LEAD;
    }
    #[cfg(feature = "sof_follow")]
    let (at, sof_hz) = {
        let (on, locked, at, hz) = crate::sof::follow::status();
        if on {
            flags |= first_flags::SOF_ON;
        }
        if locked {
            flags |= first_flags::SOF_LOCKED;
        }
        (at, hz)
    };
    #[cfg(not(feature = "sof_follow"))]
    let (at, sof_hz) = ([0; 3], 0);
    DiagFirst {
        flags,
        scan_at_us: at[0],
        fifo_at_us: at[1],
        taken_at_us: at[2],
        sof_hz,
        first: FIRST_N.load(Relaxed),
        wrong: sat(FIRST_WRONG.load(Relaxed)),
        given_max_us: sat(FIRST_GIVEN[0].load(Relaxed) / per_us),
        given_mean_q4: sat(FIRST_GIVEN[1].load(Relaxed) / per_us),
        own_max_us: sat(FIRST_OWN[0].load(Relaxed) / per_us),
        own_mean_q4: sat(FIRST_OWN[1].load(Relaxed) / per_us),
        fifo_hist: core::array::from_fn(|n| FIRST_HIST[n].load(Relaxed)),
        lead_visits: lead.1,
    }
}

/// The sampler page: the timer-driven scan's counters and the report latency.
pub fn sampler() -> DiagSampler {
    let per_us = (lykboard_board::leds::hclk_hz() / 1_000_000).max(1);
    let sat = |v: u32| v.min(u32::from(u16::MAX)) as u16;
    DiagSampler {
        lat_reports: LAT_REPORTS.load(Relaxed),
        lat_max_us: core::array::from_fn(|n| sat(LAT_MAX[n].load(Relaxed) / per_us)),
        lat_mean_q4: core::array::from_fn(|n| sat(LAT_AVG[n].load(Relaxed) / per_us)),
        ..crate::sampler::diag(crate::now_ms(), crate::loop_scan())
    }
}

/// Times a flash save (cycles at `sysclk`): the stall of an erase and write, for `Diag` and `docs/bringup.md` B11.
pub fn record_save(cycles: u32) {
    let us = (u64::from(cycles) * 1_000_000 / u64::from(steno_common::clocks::SYSCLK_HZ)) as u32;
    SAVE_LAST_US.store(us, Relaxed);
    SAVE_MAX_US.fetch_max(us, Relaxed);
    SAVES.fetch_add(1, Relaxed);
}
