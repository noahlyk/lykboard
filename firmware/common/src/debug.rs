//! Measurement support: a read-only debug mode, off by default, driven over the vendor HID channel.
//!
//! When enabled it records, without touching what any key does:
//!
//! - **samples**: the filtered ADC reading (the value the calibration and the engine see) of one key, or of every key
//!   every Nth scan, with the key's output state in bit 15;
//! - **stamps**: per scan, the hardware cycle counter at scan start and scan end; per report, the cycle counter when
//!   the keyboard report finished sending, with the end of the scan that produced it;
//! - **counters**: scans, reports sent, scan slots missed, reports overwritten before they were sent, min/max/sum of
//!   scan time and of the start-to-start period, and how many records were dropped because a ring was full.
//!
//! Rings are fixed-size and drop the NEWEST record when full (so what the host drains stays contiguous; `dropped_*`
//! says how many were lost). The host drains them with `DebugDrain`. The usable stream rate is limited by the 64-byte,
//! 1 ms vendor endpoint: at most 8 samples (or 5 stamps) per report, so one key at the full 8 kHz scan rate does
//! not fit; use `decimate`. Every counter reads the same unwrapped on the host: cycle values are `u32` that wrap
//! after about 20 s at 216 MHz, and the host unwraps them with wrapping subtraction.
//!
//! Cost. Disabled: one flag test per scan in the app (nothing else; the ring, the counters and the closure are not
//! touched). Enabled, per scan: the counter updates (about 12 integer operations), plus on every `decimate`-th scan
//! one ring push per recorded value (1 for one key, `NUM_KEYS` for all keys, which therefore requires
//! `decimate >= ALL_KEYS_MIN_DECIMATE`) and one stamp push.

use crate::keytable::NUM_KEYS;
use crate::protocol::{Request, Response, Status, cmd};

pub const SAMPLE_RING: usize = 256;
pub const STAMP_RING: usize = 64;
pub const REPORT_RING: usize = 32;
/// Bit 15 of `Sample::raw`: the key is down (after rapid trigger and SOCD).
pub const PRESSED_BIT: u16 = 0x8000;
pub const RAW_MASK: u16 = 0x0FFF;
/// Records per `DebugDrain` answer.
pub const SAMPLES_PER_DRAIN: usize = 8;
pub const STAMPS_PER_DRAIN: usize = 5;
pub const REPORTS_PER_DRAIN: usize = 5;
/// Slowest-allowed all-keys snapshot rate: every 64th scan (about 8 ms).
///
/// A snapshot of every key is 76 samples = 10 drain reports, and a drain takes at least 1 ms; over a real USB link use
/// 160 or more.
pub const ALL_KEYS_MIN_DECIMATE: u8 = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sample {
    /// Scan counter value of the scan this was read in.
    pub seq: u32,
    pub key: u8,
    /// Filtered 12-bit reading in bits 0-11, `PRESSED_BIT` in bit 15.
    pub raw: u16,
}

impl Sample {
    pub const fn reading(&self) -> u16 {
        self.raw & RAW_MASK
    }
    pub const fn pressed(&self) -> bool {
        self.raw & PRESSED_BIT != 0
    }
}

/// One scan: cycle counter at its start and at its end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stamp {
    pub seq: u32,
    pub start: u32,
    pub end: u32,
}

/// One keyboard report: the scan that produced it (number and end time) and when it finished sending.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReportStamp {
    pub scan_seq: u32,
    pub scan_end: u32,
    pub sent: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Select {
    None,
    One(u8),
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub enable: bool,
    /// Record scan and report timestamps.
    pub stamps: bool,
    pub select: Select,
    /// Record every Nth scan (samples and scan stamps). At least 1.
    pub decimate: u8,
}

impl Config {
    pub const OFF: Self = Self {
        enable: false,
        stamps: false,
        select: Select::None,
        decimate: 1,
    };

    pub const fn validate(&self) -> Result<(), Status> {
        if self.decimate == 0 {
            return Err(Status::BadArgument);
        }
        match self.select {
            Select::None => {}
            Select::One(k) if (k as usize) >= NUM_KEYS => return Err(Status::BadKey),
            Select::One(_) => {}
            Select::All if self.decimate < ALL_KEYS_MIN_DECIMATE => {
                return Err(Status::BadArgument);
            }
            Select::All => {}
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    pub scans: u32,
    pub reports_sent: u32,
    /// Scan slots that did not run: the start-to-start period was longer than 1.5 nominal periods, counted as
    /// `round(period / nominal) - 1` per late scan.
    pub missed_scans: u32,
    /// A report was replaced by a newer one before the USB task sent it.
    pub reports_overwritten: u32,
    pub dropped_samples: u32,
    pub dropped_stamps: u32,
    /// Scan time in cycles (scan start to end).
    pub scan_min: u32,
    pub scan_max: u32,
    pub scan_sum: u64,
    /// Start-to-start period in cycles (`scans - 1` of them).
    pub period_min: u32,
    pub period_max: u32,
    pub period_sum: u64,
    /// Cycle counter frequency, to convert cycles to seconds.
    pub cpu_hz: u32,
}

/// Fixed-size FIFO that drops the newest element when full.
#[derive(Clone, Debug)]
struct Ring<T: Copy + Default, const N: usize> {
    buf: [T; N],
    head: usize,
    len: usize,
    dropped: u32,
}

impl<T: Copy + Default, const N: usize> Ring<T, N> {
    fn new() -> Self {
        Self {
            buf: [T::default(); N],
            head: 0,
            len: 0,
            dropped: 0,
        }
    }

    const fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
        self.dropped = 0;
    }

    const fn push(&mut self, v: T) {
        if self.len == N {
            self.dropped = self.dropped.wrapping_add(1);
            return;
        }
        self.buf[(self.head + self.len) % N] = v;
        self.len += 1;
    }

    const fn pop(&mut self) -> Option<T> {
        if self.len == 0 {
            return None;
        }
        let v = self.buf[self.head];
        self.head = (self.head + 1) % N;
        self.len -= 1;
        Some(v)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrainKind {
    Samples = 0,
    Stamps = 1,
    Reports = 2,
}

impl DrainKind {
    pub const fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::Samples,
            1 => Self::Stamps,
            2 => Self::Reports,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug)]
pub struct DebugState {
    cfg: Config,
    cnt: Counters,
    prev_start: Option<u32>,
    nominal_period: u32,
    samples: Ring<Sample, SAMPLE_RING>,
    stamps: Ring<Stamp, STAMP_RING>,
    reports: Ring<ReportStamp, REPORT_RING>,
}

impl DebugState {
    /// `cpu_hz`: cycle counter frequency; `nominal_period`: the scan period in cycles (125 us).
    pub fn new(cpu_hz: u32, nominal_period: u32) -> Self {
        Self {
            cfg: Config::OFF,
            cnt: Counters {
                cpu_hz,
                ..Counters::default()
            },
            prev_start: None,
            nominal_period: nominal_period.max(1),
            samples: Ring::new(),
            stamps: Ring::new(),
            reports: Ring::new(),
        }
    }

    pub const fn enabled(&self) -> bool {
        self.cfg.enable
    }

    pub const fn config(&self) -> Config {
        self.cfg
    }

    /// Applies a configuration. Enabling (also re-enabling) clears the rings and the counters.
    pub fn configure(&mut self, cfg: Config) -> Result<(), Status> {
        cfg.validate()?;
        self.cfg = cfg;
        if cfg.enable {
            self.samples.clear();
            self.stamps.clear();
            self.reports.clear();
            self.prev_start = None;
            self.cnt = Counters {
                cpu_hz: self.cnt.cpu_hz,
                ..Counters::default()
            };
        }
        Ok(())
    }

    pub const fn counters(&self) -> Counters {
        Counters {
            dropped_samples: self.samples.dropped,
            dropped_stamps: self.stamps.dropped.wrapping_add(self.reports.dropped),
            ..self.cnt
        }
    }

    /// Called once per scan, after the engine ran, only when `enabled()`. `reading(i)` gives key `i`'s filtered
    /// reading and whether its output is down; it is only called for recorded keys. Returns this scan's number.
    pub fn on_scan(&mut self, start: u32, end: u32, reading: impl Fn(usize) -> (u16, bool)) -> u32 {
        if !self.cfg.enable {
            return self.cnt.scans;
        }
        let seq = self.cnt.scans;
        self.cnt.scans = seq.wrapping_add(1);
        let scan = end.wrapping_sub(start);
        if seq == 0 {
            self.cnt.scan_min = scan;
            self.cnt.scan_max = scan;
        } else {
            self.cnt.scan_min = self.cnt.scan_min.min(scan);
            self.cnt.scan_max = self.cnt.scan_max.max(scan);
        }
        self.cnt.scan_sum += u64::from(scan);
        if let Some(prev) = self.prev_start {
            let period = start.wrapping_sub(prev);
            if self.cnt.scans == 2 {
                self.cnt.period_min = period;
                self.cnt.period_max = period;
            } else {
                self.cnt.period_min = self.cnt.period_min.min(period);
                self.cnt.period_max = self.cnt.period_max.max(period);
            }
            self.cnt.period_sum += u64::from(period);
            if period > self.nominal_period + self.nominal_period / 2 {
                let slots = (period + self.nominal_period / 2) / self.nominal_period;
                self.cnt.missed_scans = self.cnt.missed_scans.wrapping_add(slots - 1);
            }
        }
        self.prev_start = Some(start);

        if !seq.is_multiple_of(u32::from(self.cfg.decimate)) {
            return seq;
        }
        let mut push = |key: usize| {
            let (r, down) = reading(key);
            self.samples.push(Sample {
                seq,
                key: key as u8,
                raw: (r & RAW_MASK) | if down { PRESSED_BIT } else { 0 },
            });
        };
        match self.cfg.select {
            Select::None => {}
            Select::One(k) => push(k as usize),
            Select::All => (0..NUM_KEYS).for_each(push),
        }
        if self.cfg.stamps {
            self.stamps.push(Stamp { seq, start, end });
        }
        seq
    }

    /// A keyboard report finished sending; `scan_seq` / `scan_end` identify the scan that produced it.
    pub const fn on_report_sent(&mut self, scan_seq: u32, scan_end: u32, sent: u32) {
        if !self.cfg.enable {
            return;
        }
        self.cnt.reports_sent = self.cnt.reports_sent.wrapping_add(1);
        if self.cfg.stamps {
            self.reports.push(ReportStamp {
                scan_seq,
                scan_end,
                sent,
            });
        }
    }

    /// A report was replaced by a newer one before it was sent.
    pub const fn on_report_overwritten(&mut self) {
        if self.cfg.enable {
            self.cnt.reports_overwritten = self.cnt.reports_overwritten.wrapping_add(1);
        }
    }

    /// The debug commands. `None` if `req` is not one.
    pub fn handle(&mut self, req: &Request) -> Option<Response> {
        Some(match *req {
            Request::DebugConfig(c) => match self.configure(c) {
                Ok(()) => Response::Ack {
                    cmd: cmd::DEBUG_CONFIG,
                    status: Status::Ok,
                    detail: 0,
                },
                Err(status) => Response::Ack {
                    cmd: cmd::DEBUG_CONFIG,
                    status,
                    detail: 0,
                },
            },
            Request::DebugStatus => Response::DebugCounters(self.counters()),
            Request::DebugDrain { kind } => match kind {
                DrainKind::Samples => {
                    let mut items = [Sample::default(); SAMPLES_PER_DRAIN];
                    let mut n = 0;
                    while n < SAMPLES_PER_DRAIN
                        && let Some(s) = self.samples.pop()
                    {
                        items[n] = s;
                        n += 1;
                    }
                    Response::DebugSamples {
                        count: n as u8,
                        items,
                    }
                }
                DrainKind::Stamps => {
                    let mut items = [Stamp::default(); STAMPS_PER_DRAIN];
                    let mut n = 0;
                    while n < STAMPS_PER_DRAIN
                        && let Some(s) = self.stamps.pop()
                    {
                        items[n] = s;
                        n += 1;
                    }
                    Response::DebugStamps {
                        count: n as u8,
                        items,
                    }
                }
                DrainKind::Reports => {
                    let mut items = [ReportStamp::default(); REPORTS_PER_DRAIN];
                    let mut n = 0;
                    while n < REPORTS_PER_DRAIN
                        && let Some(s) = self.reports.pop()
                    {
                        items[n] = s;
                        n += 1;
                    }
                    Response::DebugReports {
                        count: n as u8,
                        items,
                    }
                }
            },
            _ => return None,
        })
    }
}
