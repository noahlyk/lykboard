//! The read-only measurement mode: recording, counters, rings, the wire format and "it never changes what keys do".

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
mod util;

use steno_common::debug::*;
use steno_common::engine::Engine;
use steno_common::keytable::NUM_KEYS;
use steno_common::profile::ProfileSet;
use steno_common::protocol::*;

const HZ: u32 = 216_000_000;
const PERIOD: u32 = 27_000; // 125 us

fn dbg() -> DebugState {
    DebugState::new(HZ, PERIOD)
}

const fn cfg(select: Select, decimate: u8, stamps: bool) -> Config {
    Config {
        enable: true,
        stamps,
        select,
        decimate,
    }
}

fn drain_samples(d: &mut DebugState) -> Vec<Sample> {
    let mut out = Vec::new();
    loop {
        match d.handle(&Request::DebugDrain {
            kind: DrainKind::Samples,
        }) {
            Some(Response::DebugSamples { count, items }) if count > 0 => {
                out.extend_from_slice(&items[..count as usize]);
            }
            Some(Response::DebugSamples { .. }) => return out,
            r => panic!("{r:?}"),
        }
    }
}

#[test]
fn disabled_records_nothing_and_changes_nothing() {
    let mut d = dbg();
    assert!(!d.enabled());
    for i in 0..1000u32 {
        d.on_scan(i * PERIOD, i * PERIOD + 8000, |_| {
            panic!("not read when off")
        });
        d.on_report_sent(i, 0, 0);
        d.on_report_overwritten();
    }
    assert_eq!(
        d.counters(),
        Counters {
            cpu_hz: HZ,
            ..Counters::default()
        }
    );
    assert_eq!(drain_samples(&mut d).len(), 0);
}

#[test]
fn one_key_samples_with_pressed_flag_and_decimation() {
    let mut d = dbg();
    d.configure(cfg(Select::One(5), 4, false)).unwrap();
    for i in 0..40u32 {
        let t = i * PERIOD;
        d.on_scan(t, t + 9000, |k| {
            assert_eq!(k, 5, "only the selected key is read");
            (1000 + i as u16, i >= 20)
        });
    }
    let s = drain_samples(&mut d);
    assert_eq!(s.len(), 10);
    assert_eq!(s[0].seq, 0);
    assert_eq!(s[1].seq, 4);
    assert!(s.iter().all(|x| x.key == 5));
    assert_eq!(s[3].reading(), 1012);
    assert!(!s[4].pressed());
    assert!(s[5].pressed());
    assert_eq!(s[5].reading(), 1020);
}

#[test]
fn all_keys_needs_a_slow_decimation_and_records_every_key() {
    let mut d = dbg();
    assert_eq!(
        d.configure(cfg(Select::All, 63, false)),
        Err(Status::BadArgument)
    );
    assert_eq!(
        d.configure(cfg(Select::All, 0, false)),
        Err(Status::BadArgument)
    );
    assert!(!d.enabled(), "a refused config changes nothing");
    d.configure(cfg(Select::All, 64, false)).unwrap();
    d.on_scan(0, 100, |k| (k as u16, k == 3));
    let s = [drain_samples(&mut d), drain_samples(&mut d)].concat();
    // the ring holds 256 samples: one snapshot of NUM_KEYS fits
    assert_eq!(s.len(), NUM_KEYS);
    assert_eq!(s[10].key, 10);
    assert_eq!(s[10].reading(), 10);
    assert!(s[3].pressed() && !s[4].pressed());
}

#[test]
fn bad_selection_is_refused() {
    let mut d = dbg();
    assert_eq!(
        d.configure(cfg(Select::One(NUM_KEYS as u8), 1, false)),
        Err(Status::BadKey)
    );
    assert_eq!(
        d.configure(cfg(Select::One(0), 0, false)),
        Err(Status::BadArgument)
    );
    assert!(d.configure(cfg(Select::None, 1, true)).is_ok());
}

#[test]
fn counters_track_scan_time_period_and_missed_slots() {
    let mut d = dbg();
    d.configure(cfg(Select::None, 1, true)).unwrap();
    // scan lengths 8000..9000, periods nominal except one late scan (3 slots) and one slightly late (+20 %)
    let mut t = 1000u32;
    let mut lens = Vec::new();
    for i in 0..100u32 {
        let len = 8000 + (i % 5) * 250;
        lens.push(len);
        d.on_scan(t, t + len, |_| (0, false));
        t += match i {
            50 => 3 * PERIOD,
            60 => PERIOD + PERIOD / 5,
            _ => PERIOD,
        };
    }
    let c = d.counters();
    assert_eq!(c.scans, 100);
    assert_eq!(c.scan_min, 8000);
    assert_eq!(c.scan_max, 9000);
    assert_eq!(c.scan_sum, lens.iter().map(|&x| u64::from(x)).sum::<u64>());
    assert_eq!(c.period_min, PERIOD);
    assert_eq!(c.period_max, 3 * PERIOD);
    assert_eq!(
        c.period_sum,
        u64::from(97 * PERIOD + 3 * PERIOD + PERIOD + PERIOD / 5)
    );
    assert_eq!(
        c.missed_scans, 2,
        "only the 3-slot gap; +20 % is within tolerance"
    );
    assert_eq!(c.cpu_hz, HZ);
}

#[test]
fn cycle_counter_wraparound_is_handled() {
    let mut d = dbg();
    d.configure(cfg(Select::None, 1, false)).unwrap();
    let mut t = u32::MAX - 3 * PERIOD;
    for _ in 0..10 {
        d.on_scan(t, t.wrapping_add(8000), |_| (0, false));
        t = t.wrapping_add(PERIOD);
    }
    let c = d.counters();
    assert_eq!((c.period_min, c.period_max), (PERIOD, PERIOD));
    assert_eq!(c.scan_max, 8000);
    assert_eq!(c.missed_scans, 0);
}

#[test]
fn reports_and_overwrites_are_counted_and_stamped() {
    let mut d = dbg();
    d.configure(cfg(Select::None, 1, true)).unwrap();
    d.on_report_sent(7, 1000, 1500);
    d.on_report_sent(9, 2000, 2600);
    d.on_report_overwritten();
    let c = d.counters();
    assert_eq!((c.reports_sent, c.reports_overwritten), (2, 1));
    let Some(Response::DebugReports { count, items }) = d.handle(&Request::DebugDrain {
        kind: DrainKind::Reports,
    }) else {
        panic!()
    };
    assert_eq!(count, 2);
    assert_eq!(
        items[1],
        ReportStamp {
            scan_seq: 9,
            scan_end: 2000,
            sent: 2600
        }
    );
    // without stamps only the counter moves
    d.configure(cfg(Select::None, 1, false)).unwrap();
    d.on_report_sent(1, 1, 1);
    assert_eq!(
        d.counters().reports_sent,
        1,
        "re-enabling reset the counters"
    );
    let Some(Response::DebugReports { count, .. }) = d.handle(&Request::DebugDrain {
        kind: DrainKind::Reports,
    }) else {
        panic!()
    };
    assert_eq!(count, 0);
}

#[test]
fn full_rings_drop_the_newest_and_count_it() {
    let mut d = dbg();
    d.configure(cfg(Select::One(0), 1, true)).unwrap();
    for i in 0..(SAMPLE_RING as u32 + 50) {
        d.on_scan(i, i + 1, |_| (i as u16 & RAW_MASK, false));
    }
    let c = d.counters();
    assert_eq!(c.dropped_samples, 50);
    assert_eq!(
        c.dropped_stamps,
        SAMPLE_RING as u32 + 50 - STAMP_RING as u32,
        "the 64-entry stamp ring overflowed too"
    );
}

#[test]
fn drain_returns_records_in_order_and_empties_the_ring() {
    let mut d = dbg();
    d.configure(cfg(Select::One(2), 1, true)).unwrap();
    for i in 0..20u32 {
        d.on_scan(i * 10, i * 10 + 5, |_| (i as u16, false));
    }
    let s = drain_samples(&mut d);
    assert_eq!(s.len(), 20);
    assert!(s.windows(2).all(|w| w[1].seq == w[0].seq + 1));
    assert_eq!(drain_samples(&mut d).len(), 0);
    let mut stamps = Vec::new();
    loop {
        let Some(Response::DebugStamps { count, items }) = d.handle(&Request::DebugDrain {
            kind: DrainKind::Stamps,
        }) else {
            panic!()
        };
        if count == 0 {
            break;
        }
        stamps.extend_from_slice(&items[..count as usize]);
    }
    assert_eq!(stamps.len(), 20);
    assert_eq!(
        stamps[3],
        Stamp {
            seq: 3,
            start: 30,
            end: 35
        }
    );
}

#[test]
fn enabling_resets_and_disabling_stops() {
    let mut d = dbg();
    d.configure(cfg(Select::One(0), 1, true)).unwrap();
    d.on_scan(0, 10, |_| (1, false));
    d.configure(cfg(Select::One(0), 1, true)).unwrap();
    assert_eq!(d.counters().scans, 0);
    assert_eq!(drain_samples(&mut d).len(), 0);
    d.on_scan(0, 10, |_| (1, false));
    d.configure(Config::OFF).unwrap();
    assert!(!d.enabled());
    d.on_scan(10, 20, |_| (1, false));
    assert_eq!(d.counters().scans, 1, "off: nothing counted");
    assert_eq!(
        drain_samples(&mut d).len(),
        1,
        "what was recorded stays drainable"
    );
}

/// Debug mode only reads: the engine's output is identical with and without it, scan by scan, including the
/// recording of every key.
#[test]
fn recording_never_changes_what_keys_do() {
    let mut rng = util::Rng::new(42);
    let mut plain = Engine::new(ProfileSet::defaults());
    let mut observed = Engine::new(ProfileSet::defaults());
    let mut d = dbg();
    d.configure(cfg(Select::All, 64, true)).unwrap();
    let mut depth = [0u16; NUM_KEYS];
    for i in 0..20_000u32 {
        for x in &mut depth[..6] {
            *x = (i64::from(*x) + rng.range(-70, 70)).clamp(0, 1000) as u16;
        }
        let a = *plain.process(&depth);
        let b = *observed.process(&depth);
        d.on_scan(i * PERIOD, i * PERIOD + 9000, |k| (depth[k], b[k]));
        d.on_report_sent(i, i, i);
        if i % 5 == 0 {
            let _ = drain_samples(&mut d);
        }
        assert_eq!(a, b, "scan {i}");
    }
}

// ---- wire format ---------------------------------------------------------------------------------------------

#[test]
fn requests_round_trip_and_exact_bytes() {
    for r in [
        Request::DebugConfig(cfg(Select::One(75), 1, true)),
        Request::DebugConfig(cfg(Select::All, 64, false)),
        Request::DebugConfig(cfg(Select::None, 200, true)),
        Request::DebugConfig(Config::OFF),
        Request::DebugStatus,
        Request::DebugDrain {
            kind: DrainKind::Samples,
        },
        Request::DebugDrain {
            kind: DrainKind::Reports,
        },
    ] {
        assert_eq!(Request::decode_checked(&r.encode()), Ok(r), "{r:?}");
    }
    let b = Request::DebugConfig(cfg(Select::One(12), 4, true)).encode();
    assert_eq!(&b[..5], &[0x50, 0b11, 1, 12, 4]);
    let b = Request::DebugConfig(cfg(Select::All, 64, false)).encode();
    assert_eq!(&b[..5], &[0x50, 0b01, 2, 0, 64]);
    assert_eq!(&Request::DebugStatus.encode()[..2], &[0x51, 0]);
    let b = Request::DebugDrain {
        kind: DrainKind::Stamps,
    }
    .encode();
    assert_eq!(&b[..2], &[0x52, 1]);
}

#[test]
fn malformed_debug_requests_get_status_codes() {
    let bad = |b: &[u8]| Request::decode_checked(b);
    assert_eq!(
        bad(&[0x50, 0b100, 0, 0, 1]),
        Err(Status::BadArgument),
        "flag"
    );
    assert_eq!(bad(&[0x50, 1, 3, 0, 1]), Err(Status::BadArgument), "select");
    assert_eq!(bad(&[0x50, 1, 1, 76, 1]), Err(Status::BadKey));
    assert_eq!(bad(&[0x50, 1, 1, 255, 1]), Err(Status::BadKey));
    assert_eq!(
        bad(&[0x50, 1, 0, 0, 0]),
        Err(Status::BadArgument),
        "decimate 0"
    );
    assert_eq!(
        bad(&[0x50, 1, 2, 0, 63]),
        Err(Status::BadArgument),
        "all keys too fast"
    );
    assert_eq!(bad(&[0x50, 1]), Err(Status::BadArgument), "truncated");
    assert_eq!(bad(&[0x52, 3]), Err(Status::BadArgument), "drain kind");
    assert_eq!(bad(&[0x52]), Err(Status::BadArgument));
}

#[test]
fn responses_round_trip_and_exact_bytes() {
    let c = Counters {
        scans: 1,
        reports_sent: 2,
        missed_scans: 3,
        reports_overwritten: 4,
        dropped_samples: 5,
        dropped_stamps: 6,
        scan_min: 7,
        scan_max: 8,
        scan_sum: 0x0102_0304_0506_0708,
        period_min: 9,
        period_max: 10,
        period_sum: u64::MAX - 5,
        cpu_hz: HZ,
    };
    let r = Response::DebugCounters(c);
    let b = r.encode();
    assert_eq!(Response::decode(cmd::DEBUG_STATUS, &b), Some(r));
    assert_eq!(&b[..6], &[0x51, 0, 1, 0, 0, 0]);
    assert_eq!(&b[34..42], &0x0102_0304_0506_0708u64.to_le_bytes());
    assert_eq!(&b[58..62], &HZ.to_le_bytes());

    let mut items = [Sample::default(); SAMPLES_PER_DRAIN];
    items[0] = Sample {
        seq: 0x0102_0304,
        key: 9,
        raw: 0x8ABC,
    };
    items[7] = Sample {
        seq: 77,
        key: 75,
        raw: 4095,
    };
    let r = Response::DebugSamples { count: 8, items };
    let b = r.encode();
    assert_eq!(Response::decode(cmd::DEBUG_DRAIN, &b), Some(r));
    assert_eq!(&b[..11], &[0x52, 0, 0, 8, 4, 3, 2, 1, 9, 0xBC, 0x8A]);

    let mut items = [Stamp::default(); STAMPS_PER_DRAIN];
    items[4] = Stamp {
        seq: 1,
        start: 2,
        end: 3,
    };
    let r = Response::DebugStamps { count: 5, items };
    assert_eq!(Response::decode(cmd::DEBUG_DRAIN, &r.encode()), Some(r));
    let mut items = [ReportStamp::default(); REPORTS_PER_DRAIN];
    items[0] = ReportStamp {
        scan_seq: 10,
        scan_end: 20,
        sent: 30,
    };
    let r = Response::DebugReports { count: 1, items };
    assert_eq!(Response::decode(cmd::DEBUG_DRAIN, &r.encode()), Some(r));
}

#[test]
fn malformed_debug_responses_are_rejected() {
    let good = Response::DebugSamples {
        count: 1,
        items: [Sample::default(); SAMPLES_PER_DRAIN],
    }
    .encode();
    let mut b = good;
    b[3] = SAMPLES_PER_DRAIN as u8 + 1;
    assert_eq!(Response::decode(cmd::DEBUG_DRAIN, &b), None);
    let mut b = good;
    b[2] = 9;
    assert_eq!(Response::decode(cmd::DEBUG_DRAIN, &b), None);
    assert_eq!(Response::decode(cmd::DEBUG_DRAIN, &good[..30]), None);
    let mut b = Response::DebugStamps {
        count: 0,
        items: [Stamp::default(); STAMPS_PER_DRAIN],
    }
    .encode();
    b[3] = 6;
    assert_eq!(Response::decode(cmd::DEBUG_DRAIN, &b), None);
}

#[test]
fn random_bytes_never_panic() {
    let mut rng = util::Rng::new(5);
    for _ in 0..100_000 {
        let len = rng.range(0, 70) as usize;
        let mut b: Vec<u8> = (0..len).map(|_| rng.range(0, 255) as u8).collect();
        if !b.is_empty() {
            b[0] = [0x50, 0x51, 0x52][rng.range(0, 2) as usize];
        }
        if let Ok(r) = Request::decode_checked(&b) {
            assert_eq!(Request::decode_checked(&r.encode()), Ok(r));
            let mut d = dbg();
            let _ = d.handle(&r);
        }
        let mut bb = b.clone();
        if bb.len() > 1 {
            bb[1] = 0;
        }
        for c in [cmd::DEBUG_STATUS, cmd::DEBUG_DRAIN] {
            let _ = Response::decode(c, &bb);
        }
    }
}

#[test]
fn handle_ignores_other_commands() {
    let mut d = dbg();
    assert_eq!(d.handle(&Request::Info), None);
    assert_eq!(d.handle(&Request::ProfileInfo), None);
}
