//! Phase controller that locks the scan to the USB start-of-frame (SOF).
//!
//! # Why
//!
//! The scan runs from the app's own 125 us ticker. At high speed the host sends a SOF every 125 us (one microframe) and
//! polls the keyboard's IN endpoint (bInterval 1) once per microframe, a few microseconds after the SOF. The two
//! clocks (the board's crystal, the host's controller) differ by up to about 100 ppm, so the phase between a scan and
//! the IN slot that carries its report drifts through the whole 125 us: the report is between 0 and one period older
//! than it needs to be, and the age wanders. Locking the scan period to the SOF fixes the phase, and the scan can be
//! placed so that it ends just before the token: the age at the token is then a few microseconds, always.
//!
//! # What it does
//!
//! - [`SofLock::on_sof`] takes the local timestamp of each SOF (the app stamps them from the cycle counter in the OTG
//!   interrupt). An alpha-beta tracker keeps the time of a reference SOF and the host's period in local ticks, with
//!   Q16 fractions. A missed SOF is a gap of two or more periods and is counted by rounding, so it costs nothing.
//! - [`SofLock::next_start`] answers "when does the next scan start" given when the last one was due. It is the
//!   nominal period plus a correction, clamped to +-`max_slew` ticks, so the period stays inside
//!   `nominal +- max_slew` always, no scan is skipped or doubled, and a phase error of up to half a microframe is
//!   absorbed over `62.5 us / max_slew` scans (50 scans at the default 1.25 us).
//! - States: `Free` (no SOF seen, or lost: the answer is exactly `prev + nominal`, i.e. the old free-running ticker),
//!   `Acquiring` (SOFs arrive and agree with the prediction, not trusted yet), `Locked`. The lock is lost when no SOF
//!   arrived for `loss_frames` periods (suspend, a cable pull, the interrupt held off) or when `outlier_limit` SOFs
//!   in a row disagree with the prediction (the host retimed). Losing the lock never moves the scan: it simply
//!   continues at the nominal period from where it was.
//!
//! The unit is the "tick", whatever the caller stamps with; the app uses CPU cycles (216 MHz: 125 us = 27000 ticks,
//! 4.6 ns). All times are `i64` ticks since some origin; [`TickExtender`] makes them from the 32-bit cycle counter.
//!
//! Host-simulated only (`common/tests/sof.rs`: both oscillators +-50 ppm, SOF jitter, missed bursts, suspend and
//! resume, retiming, acquisition time). Not run on hardware: `app` feature `sof_lock`, off by default.

/// Fraction bits of the tracker's time and period.
const FRAC: u32 = 16;
const ONE: i64 = 1 << FRAC;

/// Tuning, in ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// Ticks in one microframe (27000 at 216 MHz).
    pub nominal: u32,
    /// Largest correction per scan period, in ticks, either way.
    pub max_slew: u32,
    /// A SOF further than this from the prediction is not used once locked.
    pub reject: u32,
    /// While acquiring, a SOF further than this from the prediction restarts the acquisition.
    pub acquire_tol: u32,
    /// Consecutive agreeing SOFs needed to call it locked.
    pub acquire_count: u16,
    /// Periods without a SOF after which the lock is lost.
    pub loss_frames: u16,
    /// Consecutive rejected SOFs after which the lock is lost (the host's timing jumped).
    pub outlier_limit: u8,
    /// Phase gain 1 / 2^n.
    pub alpha_shift: u8,
    /// Period gain 1 / 2^n.
    pub beta_shift: u8,
    /// Scan start, in ticks after a SOF (the target phase).
    pub offset: u32,
}

impl Config {
    /// The defaults for a tick rate: 1.25 us slew (1 %), 4 us reject, 3 us acquisition tolerance, 32 SOFs to lock (4 ms),
    /// lock lost after 16 silent frames (2 ms) or 8 rejected SOFs in a row, alpha 1/8, beta 1/128. The scan starts
    /// `lead_ns` before the SOF that follows (see [`offset_for`](Self::offset_for)).
    pub const fn for_clock(hz: u32, lead_ns: u32) -> Self {
        let nominal = ticks(hz, 125_000);
        Self {
            nominal,
            max_slew: ticks(hz, 1_250),
            reject: ticks(hz, 4_000),
            acquire_tol: ticks(hz, 3_000),
            acquire_count: 32,
            loss_frames: 16,
            outlier_limit: 8,
            alpha_shift: 3,
            beta_shift: 7,
            offset: Self::offset_for(nominal, ticks(hz, lead_ns)),
        }
    }

    /// Scan start after the SOF, so that the scan starts `lead` ticks before the next SOF (clamped to one period).
    /// The lead is the scan time plus the processing up to the moment the report is handed to the USB core, plus a
    /// margin, minus the time the host's IN token comes after its SOF.
    pub const fn offset_for(nominal: u32, lead: u32) -> u32 {
        nominal.saturating_sub(lead)
    }
}

/// Nanoseconds to ticks at `hz`, rounded to nearest.
pub const fn ticks(hz: u32, ns: u32) -> u32 {
    ((hz as u64 * ns as u64 + 500_000_000) / 1_000_000_000) as u32
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum State {
    /// No SOF seen or the lock was lost: the scan period is the nominal one.
    #[default]
    Free = 0,
    Acquiring = 1,
    Locked = 2,
}

impl State {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Acquiring,
            2 => Self::Locked,
            _ => Self::Free,
        }
    }
}

/// What the controller has seen since the last [`SofLock::reset_stats`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// SOFs fed in.
    pub sofs: u32,
    /// Times the state became `Locked`.
    pub locks: u32,
    /// Times a lock was lost (silence or a timing jump).
    pub losses: u32,
    /// SOFs not used because they disagreed with the prediction while locked.
    pub rejected: u32,
    /// SOFs counted as missing (gaps of more than one period that were bridged).
    pub missed: u32,
    /// Largest |phase error| of a used SOF while locked, in ticks.
    pub peak_err: u32,
    /// Smoothed |phase error| while locked, in 1/256 ticks.
    pub mean_err_q8: u32,
    /// Largest correction the scheduler applied, in ticks.
    pub peak_slew: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct SofLock {
    cfg: Config,
    state: State,
    /// Reference SOF time: whole ticks plus a Q16 fraction (kept in `0..ONE`).
    ref_i: i64,
    ref_frac: i64,
    /// Host period in ticks, Q16.
    period_q: i64,
    good: u16,
    outliers: u8,
    last_sof: i64,
    stats: Stats,
}

/// Rounded division, to nearest, ties away from zero (`b > 0`).
const fn div_round(a: i64, b: i64) -> i64 {
    if a >= 0 {
        (a + b / 2) / b
    } else {
        -((-a + b / 2) / b)
    }
}

impl SofLock {
    pub const fn new(cfg: Config) -> Self {
        Self {
            cfg,
            state: State::Free,
            ref_i: 0,
            ref_frac: 0,
            period_q: (cfg.nominal as i64) << FRAC,
            good: 0,
            outliers: 0,
            last_sof: 0,
            stats: Stats {
                sofs: 0,
                locks: 0,
                losses: 0,
                rejected: 0,
                missed: 0,
                peak_err: 0,
                mean_err_q8: 0,
                peak_slew: 0,
            },
        }
    }

    pub const fn state(&self) -> State {
        self.state
    }

    pub const fn locked(&self) -> bool {
        matches!(self.state, State::Locked)
    }

    pub const fn stats(&self) -> Stats {
        self.stats
    }

    pub const fn config(&self) -> Config {
        self.cfg
    }

    pub const fn reset_stats(&mut self) {
        self.stats = Stats {
            sofs: 0,
            locks: 0,
            losses: 0,
            rejected: 0,
            missed: 0,
            peak_err: 0,
            mean_err_q8: 0,
            peak_slew: 0,
        };
    }

    /// The host's period in ticks as the tracker has it now (nominal while not locked): for reporting. 1 ppm is
    /// `nominal / 1e6` ticks, so the drift is `(period - nominal) / nominal`.
    pub const fn period_q16(&self) -> i64 {
        self.period_q
    }

    /// Changes the target phase (the scan time changed); takes effect through the slew limit.
    pub const fn set_offset(&mut self, offset: u32) {
        self.cfg.offset = offset;
    }

    /// Back to `Free` without counting a loss (the USB core was reset on purpose).
    pub const fn reset(&mut self) {
        self.state = State::Free;
        self.good = 0;
        self.outliers = 0;
    }

    const fn lose(&mut self) {
        if matches!(self.state, State::Locked) {
            self.stats.losses += 1;
        }
        self.reset();
        self.period_q = (self.cfg.nominal as i64) << FRAC;
    }

    const fn restart(&mut self, t: i64) {
        self.state = State::Acquiring;
        self.ref_i = t;
        self.ref_frac = 0;
        self.good = 1;
        self.outliers = 0;
        self.last_sof = t;
    }

    /// A SOF arrived at local time `t`.
    pub const fn on_sof(&mut self, t: i64) {
        self.stats.sofs = self.stats.sofs.wrapping_add(1);
        if matches!(self.state, State::Free) {
            self.period_q = (self.cfg.nominal as i64) << FRAC;
            self.restart(t);
            return;
        }
        let period = self.period_q;
        let dt_q = ((t - self.ref_i) << FRAC) - self.ref_frac;
        let n = div_round(dt_q, period);
        if n < 1 {
            // not after the reference (a duplicate, or the clock stepped back): not a usable sample
            self.stats.rejected += 1;
            return;
        }
        if n > self.cfg.loss_frames as i64 {
            // a long gap that `poll` has not seen (the caller was busy): the phase is no longer known
            self.lose();
            self.restart(t);
            return;
        }
        let err_q = dt_q - n * period;
        let limit = (if matches!(self.state, State::Locked) {
            self.cfg.reject
        } else {
            self.cfg.acquire_tol
        } as i64)
            << FRAC;
        if err_q > limit || err_q < -limit {
            if matches!(self.state, State::Locked) {
                self.outliers += 1;
                self.stats.rejected += 1;
                if self.outliers >= self.cfg.outlier_limit {
                    self.lose();
                    self.restart(t);
                }
            } else {
                self.period_q = (self.cfg.nominal as i64) << FRAC;
                self.restart(t);
            }
            return;
        }
        self.outliers = 0;
        if n > 1 {
            self.stats.missed += (n - 1) as u32;
        }
        // alpha-beta update: the reference moves to the predicted time plus alpha of the error, the period by
        // beta of the error per elapsed frame
        let rel = self.ref_frac + n * period + (err_q >> self.cfg.alpha_shift);
        self.ref_i += rel >> FRAC;
        self.ref_frac = rel & (ONE - 1);
        let nom = (self.cfg.nominal as i64) << FRAC;
        // never more than 1000 ppm from nominal (USB allows 500)
        let span = nom / 1000;
        let p = period + ((err_q / n) >> self.cfg.beta_shift);
        self.period_q = if p > nom + span {
            nom + span
        } else if p < nom - span {
            nom - span
        } else {
            p
        };
        self.last_sof = t;
        if matches!(self.state, State::Locked) {
            let e = (err_q.abs() >> FRAC) as u32;
            if e > self.stats.peak_err {
                self.stats.peak_err = e;
            }
            let q8 = (err_q.abs() >> (FRAC - 8)) as u32;
            self.stats.mean_err_q8 =
                self.stats.mean_err_q8 - (self.stats.mean_err_q8 >> 5) + (q8 >> 5);
        } else {
            self.good += 1;
            if self.good >= self.cfg.acquire_count {
                self.state = State::Locked;
                self.stats.locks += 1;
            }
        }
    }

    /// Call with the time now before scheduling (every scan): silence for `loss_frames` periods drops the lock.
    pub const fn poll(&mut self, now: i64) {
        if !matches!(self.state, State::Free)
            && now - self.last_sof > (self.cfg.loss_frames as i64) * (self.cfg.nominal as i64)
        {
            self.lose();
        }
    }

    /// When the next scan starts, given when the previous one was due (`prev`, not when it actually ran) and the
    /// time `now`. Never in the past: behind schedule (a stall) it is one nominal period from now, like
    /// `health::ScanHealth::next_deadline`.
    ///
    /// Not locked: exactly `prev + nominal`. Locked: that plus the correction towards the target phase, clamped to
    /// +-`max_slew`, so the interval is always within `nominal +- max_slew`.
    pub fn next_start(&mut self, prev: i64, now: i64) -> i64 {
        let nominal = self.cfg.nominal as i64;
        let base = prev + nominal;
        let next = if self.locked() {
            let off = self.cfg.offset as i64;
            // time of `base - offset` since the reference, then the whole number of host periods nearest to it
            let rel = ((base - off - self.ref_i) << FRAC) - self.ref_frac;
            let k = div_round(rel, self.period_q);
            let ideal = self.ref_i
                + ((k * self.period_q + self.ref_frac + (off << FRAC) + ONE / 2) >> FRAC);
            let slew = self.cfg.max_slew as i64;
            let delta = (ideal - base).clamp(-slew, slew);
            let used = delta.unsigned_abs() as u32;
            if used > self.stats.peak_slew {
                self.stats.peak_slew = used;
            }
            base + delta
        } else {
            base
        };
        if next > now { next } else { now + nominal }
    }

    /// How much later than `t` the target phase is, the shorter way round (negative: it is before `t`), in ticks. For a
    /// scan that started at `t` ([`Steer`]); meaningful while locked.
    pub const fn off_by(&self, t: i64) -> i32 {
        let nominal = self.cfg.nominal as i64;
        let d = self.cfg.offset as i64 - self.phase_of(t);
        ((d + nominal / 2).rem_euclid(nominal) - nominal / 2) as i32
    }

    /// Phase of local time `t` in the host's microframe grid, in ticks after the nearest earlier SOF (meaningful
    /// while locked): used by the self-measurement in `lykboard-bench` and by the tests.
    pub const fn phase_of(&self, t: i64) -> i64 {
        let rel = ((t - self.ref_i) << FRAC) - self.ref_frac;
        let k = rel.div_euclid(self.period_q);
        (rel - k * self.period_q) >> FRAC
    }
}

/// The timer's scan steered towards its place in the microframe, a little every period (`app/src/sampler.rs`).
///
/// Two sides that do not wait for each other. The scan task measures: how far a scan's start was from its place
/// ([`SofLock::off_by`]), whenever its pass gets round to it, late in that scan's period or periods after it
/// ([`Self::aim`]). The timer's interrupt steers: at each scan's first interrupt it makes the period that begins there
/// up to `slew` ticks longer or shorter ([`Self::take`]), out of what is left to do. The counter is near 0 then, so the
/// write is never too late for its period, however long the passes are.
///
/// What was steered since a scan is not in that scan's measurement, so `aim` takes it off: nothing is done twice.
/// Units: timer ticks, positive later. Scans are numbered as the ring numbers them (wrapping).
#[derive(Clone, Copy, Debug)]
pub struct Steer {
    /// Still to do, and all that was done (wrapping).
    left: i32,
    done: i32,
    /// `done` before each of the last scans' own periods, by scan number.
    before: [i32; Self::KEPT],
    /// The scan last begun, and scans begun since `aim` was last told anything.
    scan: u32,
    since: u16,
}

impl Default for Steer {
    fn default() -> Self {
        Self::new()
    }
}

impl Steer {
    /// Scans a measurement may be late by. A power of two: a scan's place is its number modulo this across the wrap.
    pub const KEPT: usize = 8;
    /// Without a measurement for so many scans (4 ms) the scan is not steered any more, whatever is left.
    pub const STALE: u16 = 32;

    pub const fn new() -> Self {
        Self {
            left: 0,
            done: 0,
            before: [0; Self::KEPT],
            scan: 0,
            since: Self::STALE,
        }
    }

    /// Scan `scan` begins: how much longer its period is to be, within `slew` either way.
    ///
    /// A scan whose period was left as it was (its interrupt came too late, [`in_time`](Self::in_time)) is not told;
    /// it is noted here, with the next one.
    pub const fn take(&mut self, scan: u32, slew: i32) -> i32 {
        let mut n = scan.wrapping_sub(self.scan);
        if n > Self::KEPT as u32 {
            n = Self::KEPT as u32;
        }
        while n > 0 {
            n -= 1;
            self.before[scan.wrapping_sub(n) as usize % Self::KEPT] = self.done;
        }
        self.scan = scan;
        self.before[scan as usize % Self::KEPT] = self.done;
        if self.since >= Self::STALE {
            self.left = 0;
            return 0;
        }
        self.since += 1;
        let now = if self.left > slew {
            slew
        } else if self.left < -slew {
            -slew
        } else {
            self.left
        };
        self.left -= now;
        self.done = self.done.wrapping_add(now);
        now
    }

    /// The timer's counter `count` leaves room to write the length of the period that runs: the write lands well before
    /// the shortest period's end. Behind it, the counter would miss its reload and run on to its 16 bits.
    pub const fn in_time(count: u32, period: u32) -> bool {
        count < period / 4 * 3
    }

    /// Scan `scan` started `off` ticks too early for its place (negative: too late). False: too long ago to say what
    /// was steered since, nothing is changed.
    pub const fn aim(&mut self, scan: u32, off: i32) -> bool {
        if self.scan.wrapping_sub(scan) >= Self::KEPT as u32 {
            return false;
        }
        let since = self
            .done
            .wrapping_sub(self.before[scan as usize % Self::KEPT]);
        self.left = off - since;
        self.since = 0;
        true
    }

    /// Nothing more to steer towards.
    pub const fn stop(&mut self) {
        self.left = 0;
        self.since = Self::STALE;
    }

    /// Measurements arrive and are acted on.
    pub const fn active(&self) -> bool {
        self.since < Self::STALE
    }
}

/// The host's IN token's place in its microframe.
///
/// Where it took the last keyboard reports, ticks after the start of frame, a running mean round the microframe. Known only from a report taken since the lock: an older one's stamp
/// says nothing in the grid of a new lock.
#[derive(Clone, Copy, Debug, Default)]
pub struct Token {
    /// The host's count of reports at the last one looked at.
    count: u32,
    place: Option<u32>,
}

impl Token {
    pub const fn new() -> Self {
        Self {
            count: 0,
            place: None,
        }
    }

    pub const fn place(&self) -> Option<u32> {
        self.place
    }

    /// No lock: nothing is known, and the reports taken up to now (`count`) will say nothing later either.
    pub const fn forget(&mut self, count: u32) {
        *self = Self { count, place: None };
    }

    /// The host has taken `count` reports, the last of them at `place` in the microframe (`None`: its stamp is not to
    /// be trusted). A new one moves the mean an eighth of the way, the shorter way round.
    pub fn taken(&mut self, count: u32, place: impl FnOnce() -> Option<u32>, nominal: u32) {
        if count == self.count {
            return;
        }
        self.count = count;
        let Some(p) = place() else {
            return;
        };
        self.place = Some(self.place.map_or(p, |t| {
            let half = (nominal / 2) as i32;
            let d = (p as i32 - t as i32 + half).rem_euclid(nominal as i32) - half;
            (t as i32 + d / 8).rem_euclid(nominal as i32) as u32
        }));
    }
}

/// Makes a monotonic `i64` time from a free-running 32-bit counter that wraps (the CPU cycle counter: 19.9 s at
/// 216 MHz). Must be called at least once per wrap; the app calls it every scan.
#[derive(Clone, Copy, Debug, Default)]
pub struct TickExtender {
    last: u32,
    t: i64,
}

impl TickExtender {
    pub const fn new() -> Self {
        Self { last: 0, t: 0 }
    }

    pub const fn extend(&mut self, raw: u32) -> i64 {
        self.t += raw.wrapping_sub(self.last) as i64;
        self.last = raw;
        self.t
    }
}

/// The stamp of an event found pending at `now` that was not there at `from` (the 32-bit counter): half way, so wrong by
/// half the time between the two looks at most.
pub const fn midway(from: u32, now: u32) -> u32 {
    now.wrapping_sub(now.wrapping_sub(from) / 2)
}

/// Time of a stamp taken `age = now_raw - stamp_raw` ticks ago (the stamp must be less than one counter wrap old).
pub const fn stamp_to_time(now: i64, now_raw: u32, stamp_raw: u32) -> i64 {
    now - now_raw.wrapping_sub(stamp_raw) as i64
}

/// Age at the IN token of the report from a scan that started at `start`.
///
/// All in ticks: the token is `token_delay`
/// after the next SOF at or after `start + work`. For the simulations and for `docs/bringup.md`'s arithmetic.
pub const fn report_age(
    start: i64,
    work: i64,
    sof_first: i64,
    period: i64,
    token_delay: i64,
) -> i64 {
    // the first token at or after the report is ready
    let ready = start + work;
    let mut k = (ready - sof_first - token_delay).div_euclid(period);
    if sof_first + token_delay + k * period < ready {
        k += 1;
    }
    sof_first + token_delay + k * period - ready
}

#[cfg(test)]
mod tests {
    use super::*;

    const HZ: u32 = 216_000_000;

    #[test]
    fn ticks_round() {
        assert_eq!(ticks(HZ, 125_000), 27_000);
        assert_eq!(ticks(HZ, 1_250), 270);
        assert_eq!(ticks(HZ, 0), 0);
    }

    #[test]
    fn offset_is_period_minus_lead() {
        assert_eq!(Config::offset_for(27_000, 10_800), 16_200);
        assert_eq!(Config::offset_for(27_000, 27_000), 0);
        assert_eq!(Config::offset_for(27_000, 99_000), 0);
    }

    #[test]
    fn extender_survives_wraps() {
        let mut e = TickExtender::new();
        assert_eq!(e.extend(100), 100);
        assert_eq!(e.extend(u32::MAX - 5), (i64::from(u32::MAX) - 5));
        assert_eq!(e.extend(10), i64::from(u32::MAX) + 11);
        assert_eq!(stamp_to_time(1_000_000, 5, u32::MAX), 1_000_000 - 6);
    }

    #[test]
    fn free_is_exactly_nominal() {
        let mut c = SofLock::new(Config::for_clock(HZ, 40_000));
        let mut t = 1_000;
        for _ in 0..100 {
            let n = c.next_start(t, t - 5);
            assert_eq!(n, t + 27_000);
            t = n;
        }
    }

    #[test]
    fn never_in_the_past() {
        let mut c = SofLock::new(Config::for_clock(HZ, 40_000));
        assert_eq!(c.next_start(0, 100_000), 127_000);
    }

    #[test]
    fn report_age_cases() {
        // ready 10 ticks before the token of the same period
        assert_eq!(report_age(0, 90, 0, 1000, 100), 10);
        // ready just after the token: waits a whole period minus 5
        assert_eq!(report_age(0, 105, 0, 1000, 100), 995);
    }
}
