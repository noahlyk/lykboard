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

/// The timer's scan follows the host's start of frame (`steno_common::sof`), so that a key's report is written to
/// the endpoint a set margin before the host's IN token instead of anywhere in the microframe (62 us of waiting on
/// average, `firmware/README.md` round eight). Off unless the bench flag asks (`lykboard-calib diag sof on`):
/// host-simulated only (`common/tests/sof.rs` is the controller's), never run on a board.
///
/// Once a pass, in thread mode: the SOF stamps of the OTG interrupt feed the tracker; once it is locked, the place
/// in the microframe where the host took the last keyboard report (the endpoint's transfer-complete stamp) is the
/// token's, and the scan's start is steered to `token - transfer - margin - work`, `work` being the mean time from
/// a scan's start to a report that went first reaching the FIFO (`steno_common::early`; 130 us until one is
/// timed). This measures how far the scan was from its place and tells the timer (`sampler::steer`), whose interrupt
/// makes the periods from the next scan's start on up to 1 % (1.25 us) longer or shorter until that is made up
/// (`steno_common::sof::Steer`): a pass that ends late, or runs over several scans, steers all the same. Without a
/// lock, without a token seen since, or with the flag off the timer runs on its own clock, as before.
#[cfg(feature = "sof_follow")]
pub mod follow {
    use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, Ordering::Relaxed};
    use cortex_m::peripheral::DWT;
    use lykboard_board::usb;
    use steno_common::clocks::SYSCLK_HZ;
    use steno_common::sof::{Config, SofLock, TickExtender, Token, stamp_to_time, ticks};

    /// The report is in the FIFO this long before the token, on average: what the spread of a key edge's pass needs
    /// (a report that misses its token waits a whole microframe).
    const MARGIN_NS: u32 = 20_000;
    /// From the IN token to the transfer-complete stamp: the token, the data packet, the handshake and the
    /// interrupt's entry.
    const XFER_NS: u32 = 4_000;
    /// A scan's start to its report in the FIFO, until one has been timed.
    const WORK_NS: u32 = 130_000;

    static ON: AtomicBool = AtomicBool::new(false);
    static LOCKED: AtomicBool = AtomicBool::new(false);
    /// Places in the microframe, timer ticks after the start of frame, +1 (0: not known): the scan's start, a
    /// report that went first reaching the FIFO, the host having taken a report.
    static SCAN_AT: AtomicU16 = AtomicU16::new(0);
    static FIFO_AT: AtomicU16 = AtomicU16::new(0);
    static TAKEN_AT: AtomicU16 = AtomicU16::new(0);
    static SOF_HZ: AtomicU16 = AtomicU16::new(0);
    static SKIPPED: AtomicU16 = AtomicU16::new(0);
    static OFF: AtomicU16 = AtomicU16::new(0);
    /// The cycle counter when a report that went first was written to the FIFO, and how many were (`hid_task`).
    static FIFO_STAMP: AtomicU32 = AtomicU32::new(0);
    static FIFO_N: AtomicU32 = AtomicU32::new(0);

    /// A report that went first is in the FIFO, at `now` (the cycle counter).
    pub fn first_in_fifo(now: u32) {
        FIFO_STAMP.store(now, Relaxed);
        FIFO_N.store(FIFO_N.load(Relaxed).wrapping_add(1), Relaxed);
    }

    /// The scan is held to its place: in lock with the host's frames, the token's place in them known since (a report
    /// has been taken), and steered.
    pub fn held() -> bool {
        LOCKED.load(Relaxed) && TAKEN_AT.load(Relaxed) != 0 && crate::sampler::steered()
    }

    /// For `diag`: measurements that came too late to steer by, and how far the last scan measured was from its place,
    /// 1/16 us (positive: too early).
    pub fn steering() -> (u16, i16) {
        (SKIPPED.load(Relaxed), OFF.load(Relaxed) as i16)
    }

    /// For `diag`: on, locked; microseconds after the start of frame of the scan's start, of a first report in the
    /// FIFO and of the host's taking one (0: not known; a place in the first microsecond reads 1); SOFs a second.
    pub fn status() -> (bool, bool, [u8; 3], u16) {
        let per_us = (SYSCLK_HZ / 1_000_000) as u16;
        let us = |a: &AtomicU16| match a.load(Relaxed) {
            0 => 0,
            t => ((t - 1) / per_us).max(1) as u8,
        };
        (
            ON.load(Relaxed),
            LOCKED.load(Relaxed),
            [us(&SCAN_AT), us(&FIFO_AT), us(&TAKEN_AT)],
            SOF_HZ.load(Relaxed),
        )
    }

    pub struct Follow {
        lock: SofLock,
        ext: TickExtender,
        fed: u32,
        fifo: u32,
        token: Token,
        /// SOFs and passes since the rate was last told.
        rate_from: u32,
        passes: u16,
    }

    impl Follow {
        pub const fn new() -> Self {
            Self {
                lock: SofLock::new(Config::for_clock(SYSCLK_HZ, 0)),
                ext: TickExtender::new(),
                fed: 0,
                fifo: 0,
                token: Token::new(),
                rate_from: 0,
                passes: 0,
            }
        }

        /// After the pass of the timer scan `seq`, which started at `start` (the cycle counter). `on`: the bench flag.
        /// `work`: the mean cycles from a scan's start to a first report in the FIFO, when one was timed.
        /// `visit`: while the WASD fast path runs, its own work and margin (`crate::wasd::aim`): the scan is placed
        /// for its reports, and the other keys' then have a whole microframe less that work to make the next token.
        #[cold]
        #[inline(never)]
        pub fn step(
            &mut self,
            on: bool,
            (seq, start): (u32, u32),
            work: Option<u32>,
            visit: Option<(u32, u32)>,
        ) {
            if !on {
                if ON.swap(false, Relaxed) {
                    crate::sampler::no_steer();
                    usb::disarm_sof();
                    self.lock.reset();
                    LOCKED.store(false, Relaxed);
                    for a in [&SCAN_AT, &FIFO_AT, &TAKEN_AT, &SOF_HZ] {
                        a.store(0, Relaxed);
                    }
                }
                return;
            }
            ON.store(true, Relaxed);
            usb::arm_sof();
            let now_raw = DWT::cycle_count();
            let now = self.ext.extend(now_raw);
            let (count, stamp) = usb::sof_latest();
            if count != self.fed {
                self.fed = count;
                self.lock.on_sof(stamp_to_time(now, now_raw, stamp));
            }
            self.lock.poll(now);
            // SOFs a second, told every 8,000 passes
            self.passes += 1;
            if self.passes == 8000 {
                self.passes = 0;
                SOF_HZ.store(
                    count.wrapping_sub(self.rate_from).min(0xFFFF) as u16,
                    Relaxed,
                );
                self.rate_from = count;
            }
            let locked = self.lock.locked();
            LOCKED.store(locked, Relaxed);
            if !locked {
                // (the places below mean nothing without the host's grid; the token is looked for again)
                self.token.forget(usb::keyboard_sent().0);
                self.fifo = FIFO_N.load(Relaxed);
                TAKEN_AT.store(0, Relaxed);
                crate::sampler::no_steer();
                return;
            }
            let nominal = self.lock.config().nominal;
            let place = |lock: &SofLock, raw: u32| {
                (lock.phase_of(stamp_to_time(now, now_raw, raw)) as u32).min(nominal - 1)
            };
            let (n, at) = usb::keyboard_sent();
            self.token.taken(
                n,
                || usb::keyboard_sent_sure().then(|| place(&self.lock, at)),
                nominal,
            );
            TAKEN_AT.store(self.token.place().map_or(0, |t| t as u16 + 1), Relaxed);
            let fifo = FIFO_N.load(Relaxed);
            if fifo != self.fifo {
                self.fifo = fifo;
                FIFO_AT.store(
                    place(&self.lock, FIFO_STAMP.load(Relaxed)) as u16 + 1,
                    Relaxed,
                );
            }
            SCAN_AT.store(place(&self.lock, start) as u16 + 1, Relaxed);
            let Some(token) = self.token.place() else {
                crate::sampler::no_steer();
                return;
            };
            let (work, margin) = visit.unwrap_or_else(|| {
                (
                    work.unwrap_or(ticks(SYSCLK_HZ, WORK_NS)),
                    ticks(SYSCLK_HZ, MARGIN_NS),
                )
            });
            let lead = work + margin + ticks(SYSCLK_HZ, XFER_NS);
            let offset = (i64::from(token) - i64::from(lead)).rem_euclid(i64::from(nominal));
            self.lock.set_offset(offset as u32);
            let off = self.lock.off_by(stamp_to_time(now, now_raw, start));
            OFF.store(
                (off * 16 / (SYSCLK_HZ / 1_000_000) as i32) as i16 as u16,
                Relaxed,
            );
            if !crate::sampler::steer(seq, off) {
                SKIPPED.store(SKIPPED.load(Relaxed).wrapping_add(1), Relaxed);
            }
        }
    }
}
