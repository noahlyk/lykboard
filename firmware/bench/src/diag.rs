//! The board's fault counters and SOF-lock state (`Request::Diag`) as a section of a measurement's summary.
//!
//! Read before and after a capture, so the counters shown are what happened *during* it. A firmware older than
//! protocol 7 does not answer; the section is then left out.

use steno_common::diag::{DiagBus, DiagFaults};
use steno_common::protocol::{Request, Response};

use crate::json::{J, i, n, obj, s};
use crate::link::Link;

pub type Pages = (DiagFaults, DiagBus);

pub fn read(link: &dyn Link) -> Option<Pages> {
    let Ok(Response::DiagFaults(faults)) = link.call(Request::Diag { page: 0 }) else {
        return None;
    };
    let Ok(Response::DiagBus(bus)) = link.call(Request::Diag { page: 1 }) else {
        return None;
    };
    Some((faults, bus))
}

/// `cpu_hz` converts the scan cycles and the SOF phase error to microseconds.
pub fn section(before: &Pages, after: &Pages, cpu_hz: f64) -> J {
    let (f0, b0) = before;
    let (f1, b1) = after;
    let d = |a: u32, b: u32| i(i64::from(b.wrapping_sub(a)));
    let us = |c: f64| c / cpu_hz * 1e6;
    let state = match b1.sof_state {
        2 => "locked",
        1 => "acquiring",
        _ => "free-running",
    };
    obj([
        (
            "faults_during_capture",
            obj([
                ("adc1_timeouts", d(f0.adc_timeouts[0], f1.adc_timeouts[0])),
                ("adc2_timeouts", d(f0.adc_timeouts[1], f1.adc_timeouts[1])),
                ("adc3_timeouts", d(f0.adc_timeouts[2], f1.adc_timeouts[2])),
                ("dma_restarts", d(f0.dma_restarts, f1.dma_restarts)),
                ("late_scans", d(f0.late_scans, f1.late_scans)),
                ("report_drops", d(f0.report_drops, f1.report_drops)),
            ]),
        ),
        (
            "max_scan_us_since_boot",
            n(us(f64::from(f1.max_scan_cycles))),
        ),
        (
            "sof_lock",
            obj([
                ("state", s(state)),
                ("sofs_during_capture", d(b0.sof_sofs, b1.sof_sofs)),
                ("locks_total", i(i64::from(b1.sof_locks))),
                ("losses_total", i(i64::from(b1.sof_losses))),
                ("phase_peak_us", n(us(f64::from(b1.sof_peak_err)))),
                (
                    "phase_mean_us",
                    n(us(f64::from(b1.sof_mean_err_q8) / 256.0)),
                ),
                ("host_vs_board_ppm", i(i64::from(b1.sof_ppm))),
            ]),
        ),
        (
            "bus",
            obj([
                (
                    "suspends",
                    d(u32::from(b0.suspends), u32::from(b1.suspends)),
                ),
                ("resumes", d(u32::from(b0.resumes), u32::from(b1.resumes))),
                (
                    "bus_resets",
                    d(u32::from(b0.bus_resets), u32::from(b1.bus_resets)),
                ),
            ]),
        ),
    ])
}

/// Adds the section to a summary object (anything else is returned as it was).
pub fn attach(summary: J, section: J) -> J {
    match summary {
        J::Obj(mut v) => {
            v.push(("board_diag".to_owned(), section));
            J::Obj(v)
        }
        other => other,
    }
}
