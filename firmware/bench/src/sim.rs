//! A simulated board for `--selftest` and the tests: the REAL `DebugState` (the firmware's recorder) driven by
//! scripted scans, behind the same `Link` the hardware uses, on simulated time. Nothing here claims to model the
//! real sensor; it has known, exact ground truth so the analyses can be checked against it.
//!
//! Model: key `KEY` has rest reading 1000 and bottom reading 2800 (rising), white noise of `SIGMA` counts, a scan
//! every 125 us with +-2 us start jitter and 64..67 us of scan time. One request/answer round trip costs 1 ms of
//! simulated time. The scenarios (what the finger does) are in `Scenario`.

use std::cell::RefCell;
use std::time::Duration;

use steno_common::debug::DebugState;
use steno_common::protocol::{KeyStatus, Request, Response, flag};

use crate::json::{Analysis, J};
use crate::link::Link;

pub const KEY: usize = 10;
pub const REST: f64 = 1000.0;
pub const BOTTOM: f64 = 2800.0;
pub const SIGMA: f64 = 1.5;
pub const ACT_TRAVEL: f64 = 0.40;
pub const ACT_SIGMA: f64 = 0.01;
const CPU_HZ: u32 = 216_000_000;
const PERIOD_NS: u64 = 125_000;
/// Scan index of the scan that starts 300 us late in the `Scan` scenario.
pub const LATE_SCAN: u64 = 5001;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    /// Nobody touches the key.
    Rest,
    /// One slow press (1-3 s: down, 3-4 s: hold, 4-5 s: up) with a 4 % sine non-linearity.
    Sweep,
    /// A press every 250 ms from 0.5 s on, each actuating at 40 % +- 1 % of travel.
    Repeat,
    /// The `Repeat` motion, with a report sent 40..60 us after every press edge.
    Scan,
    /// `Scan` with one scan starting 300 us late (the scheduler stalled), to check the missed-scan counter.
    Late,
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
    fn uniform(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.next()
    }
    fn gauss(&mut self) -> f64 {
        let (a, b) = (self.next().max(1e-12), self.next());
        (-2.0 * a.ln()).sqrt() * (2.0 * std::f64::consts::PI * b).cos()
    }
}

struct Inner {
    scenario: Scenario,
    debug: DebugState,
    now_ns: u64,
    scan: u64,
    prev_end_ns: u64,
    rng: Rng,
    pressed: bool,
    threshold: f64,
    press_index: i64,
}

pub struct SimDevice(RefCell<Inner>);

fn cycles(ns: u64) -> u32 {
    (ns * u64::from(CPU_HZ) / 1_000_000_000) as u32
}

impl SimDevice {
    pub fn new(scenario: Scenario, seed: u64) -> Self {
        Self(RefCell::new(Inner {
            scenario,
            debug: DebugState::new(CPU_HZ, cycles(PERIOD_NS)),
            now_ns: 0,
            scan: 0,
            prev_end_ns: 0,
            rng: Rng(seed | 1),
            pressed: false,
            threshold: ACT_TRAVEL,
            press_index: -1,
        }))
    }
}

impl Inner {
    /// Travel 0..1 of the key at time `t` seconds.
    fn travel(&mut self, t: f64) -> f64 {
        match self.scenario {
            Scenario::Rest => 0.0,
            Scenario::Sweep => {
                let s = |x: f64| x + 0.04 * (2.0 * std::f64::consts::PI * x).sin();
                if t < 1.0 {
                    0.0
                } else if t < 3.0 {
                    s((t - 1.0) / 2.0)
                } else if t < 4.0 {
                    1.0
                } else if t < 5.0 {
                    s(1.0 - (t - 4.0))
                } else {
                    0.0
                }
            }
            Scenario::Repeat | Scenario::Scan | Scenario::Late => {
                if t < 0.5 {
                    return 0.0;
                }
                let n = ((t - 0.5) / 0.25).floor();
                let u = t - 0.5 - n * 0.25;
                if n as i64 != self.press_index {
                    self.press_index = n as i64;
                    self.threshold = ACT_TRAVEL + ACT_SIGMA * self.rng.gauss();
                }
                if u < 0.030 {
                    u / 0.030
                } else if u < 0.050 {
                    1.0
                } else if u < 0.080 {
                    1.0 - (u - 0.050) / 0.030
                } else {
                    0.0
                }
            }
        }
    }

    fn run_scans(&mut self, until_ns: u64) {
        loop {
            let grid = self.scan * PERIOD_NS;
            let mut start = (grid as f64 + self.rng.uniform(-2000.0, 2000.0)).max(0.0) as u64;
            if self.scenario == Scenario::Late && self.scan == LATE_SCAN {
                start += 300_000;
            }
            // a late task catches up straight after the previous scan
            start = start.max(self.prev_end_ns + 1000);
            if start > until_ns {
                return;
            }
            let len = (self.rng.uniform(64_000.0, 67_000.0)) as u64;
            let end = start + len;
            let t = start as f64 * 1e-9;
            let travel = self.travel(t);
            let noise = SIGMA * self.rng.gauss();
            let reading = (REST + (BOTTOM - REST) * travel + noise)
                .round()
                .clamp(0.0, 4095.0) as u16;
            let was = self.pressed;
            if matches!(
                self.scenario,
                Scenario::Repeat | Scenario::Scan | Scenario::Late
            ) {
                if !self.pressed && travel >= self.threshold && travel > 0.0 {
                    self.pressed = true;
                } else if self.pressed && travel <= 0.35 {
                    self.pressed = false;
                }
            }
            let down = self.pressed;
            let seq = self.debug.on_scan(cycles(start), cycles(end), |k| {
                if k == KEY {
                    (reading, down)
                } else {
                    (2000, false)
                }
            });
            if down != was {
                let sent = end + self.rng.uniform(40_000.0, 60_000.0) as u64;
                self.debug.on_report_sent(seq, cycles(end), cycles(sent));
            }
            self.prev_end_ns = end;
            self.scan += 1;
        }
    }
}

impl Link for SimDevice {
    fn call(&self, req: Request) -> Result<Response, String> {
        let mut d = self.0.borrow_mut();
        d.now_ns += 1_000_000;
        let now = d.now_ns;
        d.run_scans(now);
        if let Some(r) = d.debug.handle(&req) {
            return Ok(r);
        }
        match req {
            Request::KeyStatus { first } if first as usize == KEY => {
                let mut keys = [KeyStatus::default(); steno_common::protocol::KEYS_PER_STATUS];
                keys[0] = KeyStatus {
                    rest: REST as u16,
                    bottom: BOTTOM as u16,
                    flags: flag::CALIBRATED,
                    ..KeyStatus::default()
                };
                Ok(Response::KeyStatus {
                    first,
                    count: 1,
                    keys,
                })
            }
            Request::Diag { page: 0 } => Ok(Response::DiagFaults(steno_common::diag::DiagFaults {
                max_scan_cycles: 14_000,
                ..Default::default()
            })),
            Request::Diag { page: 1 } => Ok(Response::DiagBus(steno_common::diag::DiagBus {
                sof_state: 2,
                sof_sofs: (now / 125_000) as u32,
                sof_locks: 1,
                sof_peak_err: 108,
                sof_mean_err_q8: 128,
                sof_ppm: 40,
                ..Default::default()
            })),
            other => Err(format!("the simulated board does not answer {other:?}")),
        }
    }

    fn now(&self) -> Duration {
        Duration::from_nanos(self.0.borrow().now_ns)
    }

    fn pause(&self, dur: Duration) {
        self.0.borrow_mut().now_ns += dur.as_nanos() as u64;
    }
}

/// Event timestamps of an ideal 8 kHz stream with +-3 us jitter, for the simulated `rate`.
pub struct SimEvents {
    left: u64,
    t: u64,
    rng: Rng,
}

impl SimEvents {
    pub const fn new(count: u64) -> Self {
        Self {
            left: count,
            t: 0,
            rng: Rng(0x1234_5679),
        }
    }
}

impl crate::rate::Events for SimEvents {
    fn next(&mut self, _deadline: std::time::Instant) -> Result<Option<u64>, String> {
        if self.left == 0 {
            return Ok(None);
        }
        self.left -= 1;
        self.t += (PERIOD_NS as f64 + self.rng.uniform(-3000.0, 3000.0)) as u64;
        Ok(Some(self.t))
    }
}

// ---- self-test -----------------------------------------------------------------------------------------------

fn num(a: &Analysis, path: &[&str]) -> Result<f64, String> {
    let mut j: &J = &a.summary;
    for p in path {
        j = j
            .get(p)
            .ok_or_else(|| format!("missing {p} in the result"))?;
    }
    j.as_f64()
        .ok_or_else(|| format!("{path:?} is not a number"))
}

fn within(name: &str, got: f64, lo: f64, hi: f64) -> Result<(), String> {
    if (lo..=hi).contains(&got) {
        Ok(())
    } else {
        Err(format!("{name} = {got:.4}, expected {lo}..{hi}"))
    }
}

/// One named check of the whole chain (simulated board, drain, analysis) against the model's known truth.
pub type Check = (&'static str, fn() -> Result<(), String>);

fn check_noise() -> Result<(), String> {
    let dev = SimDevice::new(Scenario::Rest, 1);
    let a = crate::commands::noise(&dev, KEY, 20_000, 4)?;
    let r = |k: &str| num(&a, &["result", k]);
    within("mean", r("mean_counts")?, 999.8, 1000.2)?;
    // quantisation (1/12) adds to the 1.5-count noise: sqrt(1.5^2 + 1/12) = 1.52
    within("rms", r("rms_counts")?, 1.45, 1.6)?;
    within("peak to peak", r("peak_to_peak_counts")?, 8.0, 14.0)?;
    within("effective bits", r("effective_bits_rms")?, 9.5, 9.8)?;
    within("samples", r("samples")?, 20_000.0, 20_000.0)?;
    within("gaps", r("seq_gaps")?, 0.0, 0.0)
}

fn check_sweep() -> Result<(), String> {
    let dev = SimDevice::new(Scenario::Sweep, 2);
    let a = crate::commands::sweep(&dev, Some(KEY), 6.0, 8)?;
    let Some(J::Arr(keys)) = a.summary.get("keys") else {
        return Err("no keys in the result".into());
    };
    let k = |name: &str| {
        keys[0]
            .get(name)
            .and_then(J::as_f64)
            .ok_or_else(|| format!("missing {name}"))
    };
    within("span", k("span_counts")?, 1790.0, 1810.0)?;
    within("r2", k("r2")?, 0.99, 1.0)?;
    // 4 % sine on the travel: the best line leaves 2..5 % of the span
    within("max deviation %", k("max_deviation_pct_of_span")?, 1.5, 5.0)?;
    within("duration", k("duration_s")?, 1.5, 2.0)
}

fn check_repeat() -> Result<(), String> {
    let dev = SimDevice::new(Scenario::Repeat, 3);
    let a = crate::commands::repeat(&dev, KEY, 60, 60.0, 1)?;
    let st = |k: &str| num(&a, &["actuation_travel_permille", k]);
    within("presses", num(&a, &["presses"])?, 60.0, 62.0)?;
    // the reading is taken up to one scan after the threshold, about 2 permille on this ramp
    within("mean travel", st("mean")?, 398.0, 410.0)?;
    within("std travel", st("std")?, 6.0, 14.0)?;
    within("min <= mean", st("min")?, 340.0, 400.0)?;
    within("range", st("range")?, 20.0, 80.0)
}

fn check_scan() -> Result<(), String> {
    let dev = SimDevice::new(Scenario::Scan, 4);
    let a = crate::commands::scan(&dev, 4.0, 8)?;
    within(
        "mean scan us",
        num(&a, &["scan_time_us", "mean"])?,
        64.0,
        67.0,
    )?;
    within(
        "max scan us",
        num(&a, &["scan_time_us", "max"])?,
        66.0,
        67.1,
    )?;
    within(
        "mean period us",
        num(&a, &["period_us", "mean"])?,
        124.9,
        125.1,
    )?;
    // start jitter: uniform +-2 us -> rms 1.15 us on the recorded scans
    within(
        "jitter rms us",
        num(&a, &["start_jitter_us", "rms"])?,
        0.9,
        1.5,
    )?;
    within(
        "jitter peak us",
        num(&a, &["start_jitter_us", "peak"])?,
        1.5,
        4.5,
    )?;
    within("load %", num(&a, &["load_pct"])?, 51.0, 54.0)?;
    within("no late scan", num(&a, &["missed_scans"])?, 0.0, 0.0)?;
    within("reports", num(&a, &["reports_sent"])?, 10.0, 100.0)?;
    within(
        "report latency us",
        num(&a, &["report_latency_us", "mean"])?,
        45.0,
        55.0,
    )?;
    // the board's own fault counters come with the capture (SOF lock at half a microsecond mean, 108 cycles peak)
    within(
        "sof peak us",
        num(&a, &["board_diag", "sof_lock", "phase_peak_us"])?,
        0.4,
        0.6,
    )?;
    within(
        "sof ppm",
        num(&a, &["board_diag", "sof_lock", "host_vs_board_ppm"])?,
        40.0,
        40.0,
    )?;
    within(
        "dma restarts",
        num(&a, &["board_diag", "faults_during_capture", "dma_restarts"])?,
        0.0,
        0.0,
    )?;
    // one scan 300 us late is a period of 425 us (3.4 slots: 2 missed), then a catch-up scan right behind it
    let late = crate::commands::scan(&SimDevice::new(Scenario::Late, 4), 2.0, 8)?;
    within("missed", num(&late, &["missed_scans"])?, 2.0, 2.0)?;
    within(
        "period max us",
        num(&late, &["period_us", "max"])?,
        424.0,
        430.0,
    )
}

fn check_rate() -> Result<(), String> {
    use crate::rate::GapStats;
    let mut g = GapStats::new();
    let mut t = 0u64;
    let mut x = 7u64;
    for k in 0..500_000u64 {
        // 8 kHz with +-3 us jitter, one 4 ms stall
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        t += 125_000 - 3000 + x % 6001;
        if k == 250_000 {
            t += 4_000_000;
        }
        g.push(t);
    }
    let a = g.analysis("simulated")?;
    within("mean gap us", num(&a, &["mean_gap_us"])?, 125.0, 127.0)?;
    within("worst gap us", num(&a, &["worst_gap_us"])?, 4100.0, 4200.0)?;
    within("std us", num(&a, &["std_gap_us"])?, 5.0, 25.0)?;
    within("events", num(&a, &["events"])?, 500_000.0, 500_000.0)
}

pub const CHECKS: [Check; 5] = [
    ("noise", check_noise),
    ("sweep", check_sweep),
    ("repeat", check_repeat),
    ("scan", check_scan),
    ("rate", check_rate),
];

/// Runs every check; returns (name, result).
pub fn selftest() -> Vec<(&'static str, Result<(), String>)> {
    CHECKS.iter().map(|(n, f)| (*n, f())).collect()
}
