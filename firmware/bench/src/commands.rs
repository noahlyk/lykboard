//! The device-driven subcommands: choose what the board records, capture it, analyse it.

use std::time::Duration;

use steno_common::debug::{ALL_KEYS_MIN_DECIMATE, Config, Select};

use crate::analyze;
use crate::capture::{Capture, Plan, key_cal, period_s, run};
use crate::json::{Analysis, J};
use crate::link::Link;

/// Nominal scan period, for sizing time limits only (the analyses use the board's own counters).
const NOMINAL_S: f64 = 125e-6;

const fn cfg(select: Select, decimate: u8, stamps: bool) -> Config {
    Config {
        enable: true,
        stamps,
        select,
        decimate,
    }
}

/// Adds how many samples the board had to drop because the host drained too slowly (edges inside a gap are lost).
fn with_drops(mut a: Analysis, cap: &Capture) -> Analysis {
    if let J::Obj(f) = &mut a.summary {
        f.push((
            "board_dropped_samples".to_owned(),
            J::Int(i64::from(cap.counters.dropped_samples)),
        ));
    }
    a
}

fn limit(scans: f64) -> Duration {
    Duration::from_secs_f64(scans * NOMINAL_S * 2.0 + 10.0)
}

/// Rest noise of `key` over `samples` readings, one every `decimate` scans.
pub fn noise(
    link: &dyn Link,
    key: usize,
    samples: usize,
    decimate: u8,
) -> Result<Analysis, String> {
    let cal = key_cal(link, key).ok().filter(|c| c.2).map(|c| (c.0, c.1));
    let plan = Plan {
        cfg: cfg(Select::One(key as u8), decimate, false),
        samples: true,
        stamps: false,
        reports: false,
        max: limit(samples as f64 * f64::from(decimate)),
    };
    let cap = run(link, &plan, |c| c.samples.len() >= samples)?;
    if cap.samples.len() < samples {
        return Err(format!(
            "timed out with {} of {samples} samples",
            cap.samples.len()
        ));
    }
    analyze::noise(&cap.samples, key, period_s(&cap.counters), cal).map(|a| with_drops(a, &cap))
}

/// Records for `seconds` while the key (or any key) is pressed slowly, then fits the downstroke.
pub fn sweep(
    link: &dyn Link,
    key: Option<usize>,
    seconds: f64,
    decimate: u8,
) -> Result<Analysis, String> {
    let (select, decimate) = match key {
        Some(k) => (Select::One(k as u8), decimate),
        None => (Select::All, decimate.max(ALL_KEYS_MIN_DECIMATE)),
    };
    let plan = Plan {
        cfg: cfg(select, decimate, false),
        samples: true,
        stamps: false,
        reports: false,
        max: Duration::from_secs_f64(seconds),
    };
    let cap = run(link, &plan, |_| false)?;
    analyze::sweep(&cap.samples, key, period_s(&cap.counters)).map(|a| with_drops(a, &cap))
}

/// Records until `presses` presses of `key` were seen (or `seconds` ran out).
pub fn repeat(
    link: &dyn Link,
    key: usize,
    presses: usize,
    seconds: f64,
    decimate: u8,
) -> Result<Analysis, String> {
    let cal = key_cal(link, key).ok().filter(|c| c.2).map(|c| (c.0, c.1));
    let plan = Plan {
        cfg: cfg(Select::One(key as u8), decimate, false),
        samples: true,
        stamps: false,
        reports: false,
        max: Duration::from_secs_f64(seconds),
    };
    let (mut seen, mut prev, mut count) = (0usize, false, 0usize);
    let cap = run(link, &plan, |c: &Capture| {
        for x in &c.samples[seen..] {
            count += usize::from(x.pressed() && !prev);
            prev = x.pressed();
        }
        seen = c.samples.len();
        count >= presses
    })?;
    analyze::repeat(&cap.samples, key, decimate, cal).map(|a| with_drops(a, &cap))
}

/// Scan time, jitter and report latency over `seconds`.
pub fn scan(link: &dyn Link, seconds: f64, decimate: u8) -> Result<Analysis, String> {
    let plan = Plan {
        cfg: cfg(Select::None, decimate, true),
        samples: false,
        stamps: true,
        reports: true,
        max: Duration::from_secs_f64(seconds),
    };
    let before = crate::diag::read(link);
    let cap = run(link, &plan, |_| false)?;
    let after = crate::diag::read(link);
    let mut a = analyze::scan(&cap)?;
    if let (Some(b), Some(e)) = (before, after) {
        // the cycle counter runs at the CPU clock, which the counters carry
        let hz = f64::from(crate::capture::counters(link).map_or(216_000_000, |c| c.cpu_hz));
        a.summary = crate::diag::attach(a.summary, crate::diag::section(&b, &e, hz));
    }
    Ok(a)
}
