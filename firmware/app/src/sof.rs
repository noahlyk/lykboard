//! The scan's link to the USB start-of-frame: `steno_common::sof` does the phase maths, this feeds it the SOF stamps
//! (cycle counter, taken in the OTG interrupt by `board::usb`, feature `sof`) and waits for the time it returns.
//!
//! Compiled in all builds for its status snapshot (zeros when the feature `sof_lock` is off); the scheduling needs the
//! feature. The wait is a coarse timer sleep followed by a spin on the cycle counter of at most a few microseconds,
//! so the scan starts within a few cycles of its target (a plain `Timer::at` has 1 us granularity and a thread-mode
//! wake-up jitter on top). UNVERIFIED: all of it. The default stays the free-running ticker.

use core::sync::atomic::{AtomicU8, AtomicU16, AtomicU32, Ordering::Relaxed};
use steno_common::sof::State;

static STATE: AtomicU8 = AtomicU8::new(0);
static SOFS: AtomicU32 = AtomicU32::new(0);
static LOCKS: AtomicU32 = AtomicU32::new(0);
static LOSSES: AtomicU32 = AtomicU32::new(0);
static PEAK: AtomicU32 = AtomicU32::new(0);
static MEAN_Q8: AtomicU32 = AtomicU32::new(0);
static PPM: AtomicU16 = AtomicU16::new(0);

/// What `Diag` reports about the lock.
#[derive(Clone, Copy, Debug, Default)]
pub struct Snapshot {
    pub state: State,
    pub sofs: u32,
    pub locks: u32,
    pub losses: u32,
    pub peak_err: u32,
    pub mean_err_q8: u32,
    pub ppm: i16,
}

pub fn snapshot() -> Snapshot {
    Snapshot {
        state: State::from_u8(STATE.load(Relaxed)),
        sofs: SOFS.load(Relaxed),
        locks: LOCKS.load(Relaxed),
        losses: LOSSES.load(Relaxed),
        peak_err: PEAK.load(Relaxed),
        mean_err_q8: MEAN_Q8.load(Relaxed),
        ppm: PPM.load(Relaxed) as i16,
    }
}

#[cfg(feature = "sof_lock")]
pub use sched::Sched;

#[cfg(feature = "sof_lock")]
mod sched {
    use super::{LOCKS, LOSSES, MEAN_Q8, PEAK, PPM, SOFS, STATE};
    use core::sync::atomic::Ordering::Relaxed;
    use cortex_m::peripheral::DWT;
    use embassy_time::Timer;
    use steno_common::clocks::SYSCLK_HZ;
    use steno_common::sof::{Config, SofLock, TickExtender, stamp_to_time, ticks};

    /// Where the IN token comes after its SOF (a host controller schedules periodic transfers at the start of the
    /// microframe): assumed 0, the safe side (the report is then ready a little earlier than needed). The bench
    /// measures it (`docs/bringup.md` B9a).
    pub const TOKEN_DELAY_NS: u32 = 0;
    /// Slack between the report being handed to the USB task and the token.
    pub const MARGIN_NS: u32 = 8_000;
    /// Scan and processing time before the first measurement.
    const FIRST_WORK_NS: u32 = 60_000;

    pub struct Sched {
        lock: SofLock,
        ext: TickExtender,
        fed: u32,
        target: i64,
        work_max: u32,
        n: u32,
        started: bool,
    }

    impl Sched {
        pub const fn new() -> Self {
            let lead = FIRST_WORK_NS + MARGIN_NS - TOKEN_DELAY_NS;
            Self {
                lock: SofLock::new(Config::for_clock(SYSCLK_HZ, lead)),
                ext: TickExtender::new(),
                fed: 0,
                target: 0,
                work_max: 0,
                n: 0,
                started: false,
            }
        }

        /// Waits for the next scan's time and returns it. The USB interrupt's SOF stamps are fed first.
        pub async fn wait(&mut self) -> i64 {
            lykboard_board::usb::arm_sof();
            let now_raw = DWT::cycle_count();
            let now = self.ext.extend(now_raw);
            let (count, stamp) = lykboard_board::usb::sof_latest();
            if count != self.fed {
                self.fed = count;
                self.lock.on_sof(stamp_to_time(now, now_raw, stamp));
            }
            self.lock.poll(now);
            if !self.started {
                self.started = true;
                self.target = now;
            }
            let target = self.lock.next_start(self.target, now);
            self.target = target;
            // coarse: a timer sleep until about 6 us before, then spin on the cycle counter
            let per_us = i64::from(SYSCLK_HZ / 1_000_000);
            let ahead = (target - now) / per_us;
            if ahead > 12 {
                Timer::after_micros((ahead - 6) as u64).await;
            }
            while (target - self.ext.extend(DWT::cycle_count())) > 0 {}
            // begun more than half a period after its time (a long stall)
            if self.ext.extend(DWT::cycle_count()) - target
                > i64::from(self.lock.config().nominal / 2)
            {
                crate::diag::LATE_SCANS.fetch_add(1, Relaxed);
            }
            target
        }

        /// The time the report took from the scan's start to the USB hand-over (cycles): the target phase follows the
        /// slowest of the last 256, plus the margin.
        pub fn work(&mut self, cycles: u32) {
            self.work_max = self.work_max.max(cycles);
            self.n += 1;
            if self.n.is_multiple_of(256) {
                let lead = u64::from(self.work_max) * 1_000_000_000 / u64::from(SYSCLK_HZ);
                let lead = lead as u32 + MARGIN_NS - TOKEN_DELAY_NS;
                self.lock.set_offset(Config::offset_for(
                    self.lock.config().nominal,
                    ticks(SYSCLK_HZ, lead),
                ));
                self.work_max = 0;
                self.publish();
            }
        }

        fn publish(&self) {
            let st = self.lock.stats();
            let nom = i64::from(self.lock.config().nominal) << 16;
            let ppm = ((self.lock.period_q16() - nom) * 1_000_000 / nom) as i16;
            STATE.store(self.lock.state() as u8, Relaxed);
            SOFS.store(st.sofs, Relaxed);
            LOCKS.store(st.locks, Relaxed);
            LOSSES.store(st.losses, Relaxed);
            PEAK.store(st.peak_err, Relaxed);
            MEAN_Q8.store(st.mean_err_q8, Relaxed);
            PPM.store(ppm as u16, Relaxed);
        }
    }
}
