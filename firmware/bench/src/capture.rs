//! Running the board's measurement mode: switch it on, drain the rings until the analysis has enough, switch it off.

use std::time::Duration;

use steno_common::debug::{Config, Counters, DrainKind, ReportStamp, Sample, Stamp};
use steno_common::protocol::{Request, Response, Status};

use crate::link::Link;

#[derive(Clone, Debug, Default)]
pub struct Capture {
    pub samples: Vec<Sample>,
    pub stamps: Vec<Stamp>,
    pub reports: Vec<ReportStamp>,
    pub counters: Counters,
    pub elapsed: Duration,
}

pub struct Plan {
    pub cfg: Config,
    pub samples: bool,
    pub stamps: bool,
    pub reports: bool,
    /// Give up after this long (the analysis may stop earlier through `done`).
    pub max: Duration,
}

pub fn configure(link: &dyn Link, cfg: Config) -> Result<(), String> {
    match link.call(Request::DebugConfig(cfg))? {
        Response::Ack {
            status: Status::Ok, ..
        } => Ok(()),
        Response::Ack { status, .. } => Err(format!(
            "board refused the measurement mode: {status:?} (firmware older than protocol 3?)"
        )),
        other => Err(format!("unexpected answer {other:?}")),
    }
}

pub fn counters(link: &dyn Link) -> Result<Counters, String> {
    match link.call(Request::DebugStatus)? {
        Response::DebugCounters(c) => Ok(c),
        Response::Ack { status, .. } => Err(format!("board refused: {status:?}")),
        other => Err(format!("unexpected answer {other:?}")),
    }
}

/// (rest, bottom, calibrated) of a key, from the existing `KeyStatus` command.
pub fn key_cal(link: &dyn Link, key: usize) -> Result<(u16, u16, bool), String> {
    use steno_common::protocol::flag;
    match link.call(Request::KeyStatus { first: key as u8 })? {
        Response::KeyStatus { keys, count, .. } if count > 0 => {
            let k = keys[0];
            Ok((k.rest, k.bottom, k.flags & flag::CALIBRATED != 0))
        }
        other => Err(format!("unexpected answer {other:?}")),
    }
}

/// How many calls to spend on one ring before looking at the others.
const DRAIN_BURST: usize = 16;

fn drain_once(link: &dyn Link, cap: &mut Capture, plan: &Plan) -> Result<usize, String> {
    let mut got = 0;
    for _ in 0..DRAIN_BURST {
        let before = got;
        if plan.samples
            && let Response::DebugSamples { count, items } = link.call(Request::DebugDrain {
                kind: DrainKind::Samples,
            })?
        {
            cap.samples.extend_from_slice(&items[..count as usize]);
            got += count as usize;
        }
        if plan.stamps
            && let Response::DebugStamps { count, items } = link.call(Request::DebugDrain {
                kind: DrainKind::Stamps,
            })?
        {
            cap.stamps.extend_from_slice(&items[..count as usize]);
            got += count as usize;
        }
        if plan.reports
            && let Response::DebugReports { count, items } = link.call(Request::DebugDrain {
                kind: DrainKind::Reports,
            })?
        {
            cap.reports.extend_from_slice(&items[..count as usize]);
            got += count as usize;
        }
        if got == before {
            break;
        }
    }
    Ok(got)
}

/// Enables the mode with `plan.cfg`, drains until `done` says stop or `plan.max` has passed, reads the counters and
/// switches the mode off again (also when something failed on the way).
pub fn run(
    link: &dyn Link,
    plan: &Plan,
    mut done: impl FnMut(&Capture) -> bool,
) -> Result<Capture, String> {
    configure(link, plan.cfg)?;
    let t0 = link.now();
    let mut cap = Capture::default();
    let body = (|| -> Result<(), String> {
        loop {
            let got = drain_once(link, &mut cap, plan)?;
            cap.elapsed = link.now().saturating_sub(t0);
            if done(&cap) || cap.elapsed >= plan.max {
                break;
            }
            if got == 0 {
                link.pause(Duration::from_millis(2));
            }
        }
        cap.counters = counters(link)?;
        Ok(())
    })();
    let off = configure(link, Config::OFF);
    body?;
    off?;
    Ok(cap)
}

/// Seconds between two scans, from the board's own counters (falls back to the nominal 125 us).
pub fn period_s(c: &Counters) -> f64 {
    if c.scans > 1 && c.cpu_hz > 0 {
        c.period_sum as f64 / f64::from(c.scans - 1) / f64::from(c.cpu_hz)
    } else {
        125e-6
    }
}
