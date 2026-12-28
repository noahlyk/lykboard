//! Flash map, linker scripts and the bootloader's write guard.

// Same pedantic opt-outs as common/src/lib.rs.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::float_cmp,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::map_unwrap_or,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::redundant_closure_for_method_calls,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self
)]

use steno_common::diag::{DIAG_VERSION, DiagBus, DiagFaults, ResetCause, SelfTest, StopReason};
use steno_common::protocol::{PROTOCOL_VERSION, Request, Response, Status, cmd};
use steno_common::suspend::Policy;

const fn faults() -> DiagFaults {
    DiagFaults {
        self_test: SelfTest(SelfTest::RAN | SelfTest::ALL),
        reset: ResetCause(ResetCause::POWER_ON | ResetCause::PIN),
        stop: StopReason(StopReason::BOOT_KEY),
        vdda_mv: 3291,
        adc_timeouts: [1, 22, 333],
        dma_restarts: 4,
        late_scans: 5,
        max_scan_cycles: 10_345,
        report_drops: 6,
        stack_used: 20_480,
        stack_total: 153_000,
    }
}

const fn bus() -> DiagBus {
    DiagBus {
        otg_id: 0x0000_2000,
        phy: 0x83,
        speed: 1,
        suspend_policy: 1,
        suspend_flags: 3,
        suspends: 2,
        resumes: 2,
        bus_resets: 7,
        remote_wakeups: 1,
        sof_state: 2,
        sof_sofs: 1_234_567,
        sof_locks: 3,
        sof_losses: 2,
        sof_peak_err: 300,
        sof_mean_err_q8: 1500,
        sof_ppm: -42,
        save_last_us: 180_000,
        save_max_us: 250_000,
        saves: 9,
    }
}

#[test]
fn protocol_is_version_10() {
    assert_eq!(PROTOCOL_VERSION, 10);
}

#[test]
fn diag_requests_round_trip() {
    for r in [
        Request::Diag { page: 0 },
        Request::Diag { page: 1 },
        Request::SuspendPolicy { policy: None },
        Request::SuspendPolicy {
            policy: Some(Policy::KeepSensors),
        },
        Request::SuspendPolicy {
            policy: Some(Policy::GateSensors),
        },
    ] {
        assert_eq!(Request::decode(&r.encode()), Some(r));
    }
    assert_eq!(Request::Diag { page: 0 }.encode()[0], cmd::DIAG);
    let mut b = Request::Diag { page: 0 }.encode();
    b[1] = 2;
    assert_eq!(Request::decode_checked(&b), Err(Status::BadArgument));
    let mut b = Request::SuspendPolicy { policy: None }.encode();
    b[1] = 7;
    assert_eq!(Request::decode_checked(&b), Err(Status::BadArgument));
}

#[test]
fn diag_pages_round_trip_exactly() {
    let f = Response::DiagFaults(faults());
    assert_eq!(Response::decode(cmd::DIAG, &f.encode()), Some(f));
    let u = Response::DiagBus(bus());
    assert_eq!(Response::decode(cmd::DIAG, &u.encode()), Some(u));
    // the pages say which they are and carry the layout version
    let b = f.encode();
    assert_eq!((b[0], b[1], b[2], b[3]), (cmd::DIAG, 0, DIAG_VERSION, 0));
    assert_eq!(u.encode()[3], 1);
}

#[test]
fn a_page_with_another_layout_version_is_not_misread() {
    let mut b = Response::DiagFaults(faults()).encode();
    b[2] = DIAG_VERSION + 1;
    assert_eq!(Response::decode(cmd::DIAG, &b), None);
    let mut b = Response::DiagBus(bus()).encode();
    b[3] = 9;
    assert_eq!(Response::decode(cmd::DIAG, &b), None);
}

#[test]
fn pages_fit_in_the_report_with_room_to_grow() {
    // the last byte used: page 0 ends at 48 (the stop reason, byte 47, came after the first layout: firmware without
    // it sends 0 there, "none recorded"), page 1 at 45 of 64
    let b = Response::DiagFaults(faults()).encode();
    assert_eq!(b[47], StopReason::BOOT_KEY);
    assert!(b[48..].iter().all(|&x| x == 0));
    let b = Response::DiagBus(bus()).encode();
    assert!(b[45..].iter().all(|&x| x == 0));
}

#[test]
fn negative_ppm_survives() {
    let mut d = bus();
    d.sof_ppm = i16::MIN;
    let r = Response::DiagBus(d);
    assert_eq!(Response::decode(cmd::DIAG, &r.encode()), Some(r));
}
