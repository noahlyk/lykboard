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

use steno_common::diag::{
    DIAG_VERSION, DiagBus, DiagFaults, DiagLeds, DiagPass, DiagScan, DiagTasks, ResetCause,
    SLOW_WAKE_US, SelfTest, StopReason, TASK_SLOTS, cache_kb, cpu_flags, scan_phase, task,
};
use steno_common::protocol::{PROTOCOL_VERSION, Request, Response, Status, cmd};
use steno_common::suspend::Policy;

const fn faults() -> DiagFaults {
    DiagFaults {
        self_test: SelfTest(SelfTest::RAN | SelfTest::ALL),
        reset: ResetCause(ResetCause::POWER_ON | ResetCause::PIN),
        stop: StopReason(StopReason::BOOT_KEY),
        stop_detail: 0,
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

const fn leds() -> DiagLeds {
    DiagLeds {
        frames: 1_000_001,
        send_errors: 2,
        slow_sends: 3,
        max_send_us: 2_640,
        power_ons: 4,
        max_ma: 119,
        max_burst_nc: 27_500,
        capped: 70_000,
        burst_capped: 1_234,
        slow_wakes: 5_678,
        max_wake_us: 940,
    }
}

const fn scan() -> DiagScan {
    DiagScan {
        scans: 8_000_123,
        uptime_ms: 1_000_456,
        missed_slots: 70_000,
        late_starts: 12,
        period_us: 125,
        max_late_us: 341,
        max_us: [77, 310, 40, 430],
        mean_q4: [67 * 16, 250 * 16 + 3, 20 * 16, 337 * 16],
    }
}

const fn pass() -> DiagPass {
    DiagPass {
        rested: 7_900_000,
        full: 100_123,
        max_us: [14, 9, 4, 120, 90, 6, 31, 260],
        mean_q4: [
            9 * 16 + 5,
            4 * 16,
            2 * 16 + 1,
            70 * 16,
            60 * 16,
            3 * 16,
            17 * 16 + 8,
            190 * 16,
        ],
        cpu: cpu_flags::ICACHE | cpu_flags::DCACHE,
        flash_latency: 7,
        icache_kb: 8,
        dcache_kb: 8,
        hclk_mhz: 216,
        cycles_per_ms: 216_004,
        led_max_us: [41, 38, 44, 12, 0xFFFF],
    }
}

/// Page 8: the scan's timer and the report latency.
#[test]
fn the_sampler_page_round_trips_and_fits() {
    use steno_common::diag::{DiagSampler, latency, sampler_flags};
    let d = DiagSampler {
        flags: sampler_flags::RUNNING | sampler_flags::SWITCHED_OFF,
        fault_adc: 2,
        samples: 0x0102_0304,
        since_ms: 126_000,
        missed: 5,
        lost: 6,
        merged: 0x0A0B_0C0D,
        backlog_max: 17,
        jitter_max_q4: 40,
        chain_max_us: 61,
        chain_mean_q4: 870,
        handler_max_q4: 31,
        starts: 3,
        faults: 1,
        silences: 2,
        lat_reports: 99_000,
        lat_max_us: [400, 410, 530],
        lat_mean_q4: [1600, 1650, 2700],
    };
    let p = Response::DiagSampler(d);
    let b = p.encode();
    assert_eq!(b[3], 8);
    assert_eq!(Response::decode(cmd::DIAG, &b), Some(p));
    // the last field ends inside the report
    assert_eq!(&b[56..58], 2700u16.to_le_bytes());
    assert!(b[58..].iter().all(|&x| x == 0));
    assert_eq!(latency::NAMES.len(), latency::COUNT);
    assert_eq!(
        d.rate(),
        0x0102_0304u64.wrapping_mul(1000).wrapping_div(126_000) as u32
    );
    assert_eq!(DiagSampler { since_ms: 999, ..d }.rate(), 0);
    assert_eq!(
        Request::decode(&Request::Diag { page: 8 }.encode()),
        Some(Request::Diag { page: 8 })
    );
    assert!(Request::decode(&[cmd::DIAG, 13]).is_none());
}

/// Page 9: a key edge's stages, the latency's spread, the scan task's lateness.
#[test]
fn the_edge_page_round_trips_and_its_histogram_finds_the_median() {
    use steno_common::diag::{DiagEdge, FIFO_HIST_US, edge_stage, fifo_bucket};
    let d = DiagEdge {
        fifo_hist: [3, 40, 30, 20, 4, 2, 1, 0xFFFF],
        stage_max_us: [80, 60, 200, 221, 40],
        stage_mean_q4: [1040, 420, 1760, 1380, 300],
        age_max_us: 330,
        age_mean_q4: 1050,
        wake_max_us: 95,
        wake_mean_q4: 52,
        split_max_us: [90, 130],
        split_mean_q4: [700, 911],
    };
    let p = Response::DiagEdge(d);
    let b = p.encode();
    assert_eq!(b[3], 9);
    assert_eq!(Response::decode(cmd::DIAG, &b), Some(p));
    // what a host from before the splits reads is where it was; the splits follow it
    assert_eq!(&b[46..48], 52u16.to_le_bytes());
    assert_eq!(&b[48..50], 90u16.to_le_bytes());
    assert_eq!(&b[54..56], 911u16.to_le_bytes());
    assert!(b[56..].iter().all(|&x| x == 0));
    assert_eq!(edge_stage::NAMES.len(), edge_stage::COUNT);
    assert_eq!(
        Request::decode(&Request::Diag { page: 9 }.encode()),
        Some(Request::Diag { page: 9 })
    );
    // the buckets: below each edge, the last one from the last edge on
    assert_eq!(fifo_bucket(0), 0);
    assert_eq!(fifo_bucket(99), 0);
    assert_eq!(fifo_bucket(100), 1);
    assert_eq!(fifo_bucket(149), 1);
    assert_eq!(fifo_bucket(599), 6);
    assert_eq!(fifo_bucket(600), 7);
    assert_eq!(fifo_bucket(u32::MAX), FIFO_HIST_US.len());
    // the median of 100 reports spread 3 / 47 / 30 / 20: the 50th is the last of the second bucket
    let h = DiagEdge {
        fifo_hist: [3, 47, 30, 20, 0, 0, 0, 0],
        ..DiagEdge::default()
    };
    assert_eq!(h.reports(), 100);
    assert_eq!(h.median_bucket(), Some(1));
    assert_eq!(h.fraction_bucket(51, 100), Some(2));
    assert_eq!(h.fraction_bucket(1, 1), Some(3), "the slowest report");
    assert_eq!(DiagEdge::default().median_bucket(), None);
    let one = DiagEdge {
        fifo_hist: [0, 0, 0, 0, 0, 0, 0, 1],
        ..DiagEdge::default()
    };
    assert_eq!(one.median_bucket(), Some(7));
}

/// Page 7: a rest pass part by part, the ITCM, the scans filtered in steps.
#[test]
fn the_rest_page_round_trips_and_fits() {
    use steno_common::diag::{DiagRest, rest_part};
    let mut d = DiagRest {
        itcm_bytes: 4316,
        stepped: 0x0102_0304,
        ..DiagRest::default()
    };
    for n in 0..rest_part::COUNT {
        d.max_us[n] = 100 + n as u16;
        d.mean_q4[n] = 1000 + 7 * n as u16;
    }
    let p = Response::DiagRest(d);
    let b = p.encode();
    assert_eq!(b[3], 7);
    assert_eq!(Response::decode(cmd::DIAG, &b), Some(p));
    // 4 bytes of header, 4 a part, then the ITCM's bytes and the stepped scans: inside the report
    let at = 4 + 4 * rest_part::COUNT;
    assert!(at + 6 <= b.len());
    assert_eq!(&b[at..at + 6], [0xDC, 0x10, 4, 3, 2, 1]);
    assert_eq!(rest_part::NAMES.len(), rest_part::COUNT);
    assert_eq!(
        Request::decode(&Request::Diag { page: 7 }.encode()),
        Some(Request::Diag { page: 7 })
    );
}

#[test]
fn the_pass_page_round_trips_and_fits() {
    let p = Response::DiagPass(pass());
    let b = p.encode();
    assert_eq!(b[3], 6);
    assert_eq!(Response::decode(cmd::DIAG, &b), Some(p));
    // page 6 fills the report: the LED task's stretches are its last ten bytes
    assert_eq!(b.len(), 64);
    assert_eq!(&b[54..], [41, 0, 38, 0, 44, 0, 12, 0, 0xFF, 0xFF]);
    assert_eq!(
        Request::decode(&Request::Diag { page: 6 }.encode()),
        Some(Request::Diag { page: 6 })
    );
    let mut b = Request::Diag { page: 6 }.encode();
    b[1] = 13;
    assert_eq!(Request::decode(&b), None);
}

#[test]
fn cache_sizes_from_ccsidr() {
    // 8 KB, 2 ways, 32-byte lines, 128 sets (the F72x instruction cache) and 4 ways of 64 sets (its data cache)
    let ccsidr = |sets: u32, ways: u32, line_log2: u32| {
        ((sets - 1) << 13) | ((ways - 1) << 3) | (line_log2 - 4)
    };
    assert_eq!(cache_kb(ccsidr(128, 2, 5)), 8);
    assert_eq!(cache_kb(ccsidr(64, 4, 5)), 8);
    assert_eq!(cache_kb(ccsidr(256, 4, 5)), 32);
    assert_eq!(cache_kb(ccsidr(32768, 1024, 5)), 255);
}

fn tasks() -> DiagTasks {
    let mut t = DiagTasks::default();
    for n in 0..TASK_SLOTS {
        t.code[n] = n as u8 + 1;
        t.max_us[n] = 1000 + n as u16;
        t.long[n] = u16::MAX - n as u16;
    }
    t
}

#[test]
fn the_scan_rate_comes_from_the_count_and_the_uptime() {
    assert_eq!(scan().rate_hz(), 7_996);
    assert_eq!(DiagScan::default().rate_hz(), 0);
    let s = DiagScan {
        scans: 16_905,
        uptime_ms: 10_000,
        ..DiagScan::default()
    };
    assert_eq!(s.rate_hz(), 1_690);
}

#[test]
fn task_codes_have_names() {
    for c in 1..=task::DFU {
        assert!(!["?", "-"].contains(&task::name(c)), "{c}");
    }
    assert_eq!(task::name(task::NONE), "-");
    assert_eq!(task::name(200), "?");
    assert_eq!(scan_phase::NAMES.len(), scan_phase::COUNT);
}

#[test]
fn a_late_led_wake_up_is_one_past_a_scan_period() {
    // the scan task holds the executor for up to a period every period; only a wait past that is the executor's
    // fault
    assert_eq!(SLOW_WAKE_US, 175);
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
        Request::Diag { page: 2 },
        Request::Diag { page: 3 },
        Request::Diag { page: 4 },
        Request::Diag { page: 5 },
        Request::Diag { page: 6 },
        Request::Diag { page: 7 },
        Request::Diag { page: 8 },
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
    b[1] = 13;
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
    let l = Response::DiagLeds(leds());
    assert_eq!(Response::decode(cmd::DIAG, &l.encode()), Some(l));
    assert_eq!(l.encode()[3], 2);
    let p = Response::DiagPower(steno_common::diag::DiagPower {
        phase: 2,
        grant: 2,
        host: 1,
        flags: 7,
        budget_ma: 100,
        estimate_ma: 323,
        session: 1,
        brown_outs: 2,
        vdd_mv: 3291,
    });
    assert_eq!(Response::decode(cmd::DIAG, &p.encode()), Some(p));
    assert_eq!(p.encode()[3], 3);
    let s = Response::DiagScan(scan());
    assert_eq!(Response::decode(cmd::DIAG, &s.encode()), Some(s));
    assert_eq!(s.encode()[3], 4);
    let t = Response::DiagTasks(tasks());
    assert_eq!(Response::decode(cmd::DIAG, &t.encode()), Some(t));
    assert_eq!(t.encode()[3], 5);
    // the stop's detail byte (a brown-out with the LEDs at 118 mA)
    let mut d = faults();
    d.stop = StopReason(StopReason::BROWN_OUT);
    d.stop_detail = StopReason::led_detail(true, 118);
    let f = Response::DiagFaults(d);
    assert_eq!(Response::decode(cmd::DIAG, &f.encode()), Some(f));
}

/// The brown-out guard's record survives the reset word: the reason and the LED estimate, and a word from older
/// firmware (`0x570F_51xx`) still reads as its reason.
#[test]
fn the_stop_word_carries_a_brown_out_and_the_led_estimate() {
    for (powered, ma, back) in [
        (false, 0, None),
        (false, 300, None),
        (true, 0, Some(2)),
        (true, 1, Some(2)),
        (true, 76, Some(76)),
        (true, 151, Some(150)),
        (true, 2000, Some(508)),
    ] {
        let d = StopReason::led_detail(powered, ma);
        let w = StopReason(StopReason::BROWN_OUT).pack_detail(d);
        assert_eq!(
            StopReason::unpack_detail(w),
            (StopReason(StopReason::BROWN_OUT), d)
        );
        assert_eq!(StopReason::led_ma(d), back, "{powered} {ma}");
    }
    for r in 0..=StopReason::SWITCH {
        let old = 0x570F_5100 | u32::from(r);
        assert_eq!(StopReason::unpack(old), StopReason(r));
        assert_eq!(
            StopReason(r).pack(),
            old,
            "the words without a detail are unchanged"
        );
    }
    assert_ne!(StopReason(StopReason::BROWN_OUT).name(), "none recorded");
    // garbage is still nothing
    for w in [0u32, 0xFFFF_FFFF, 0x570E_5108, 0x570F_5109, 0x1234_5678] {
        assert_eq!(
            StopReason::unpack(w),
            StopReason(StopReason::NONE),
            "{w:#x}"
        );
    }
}

#[test]
fn a_page_with_another_layout_version_is_not_misread() {
    let mut b = Response::DiagFaults(faults()).encode();
    b[2] = DIAG_VERSION + 1;
    assert_eq!(Response::decode(cmd::DIAG, &b), None);
    let mut b = Response::DiagBus(bus()).encode();
    b[3] = 13;
    assert_eq!(Response::decode(cmd::DIAG, &b), None);
}

#[test]
fn pages_fit_in_the_report_with_room_to_grow() {
    // the last byte used: page 0 ends at 49 (the stop reason, byte 47, and its detail, byte 48, came after the first
    // layout: firmware without them sends 0 there, "none recorded"), page 1 at 45, page 2 at 44 of 64 (the wake-ups,
    // bytes 36-43, came after the first layout: firmware without them sends 0 there)
    let b = Response::DiagFaults(faults()).encode();
    assert_eq!(b[47], StopReason::BOOT_KEY);
    assert!(b[49..].iter().all(|&x| x == 0));
    let b = Response::DiagBus(bus()).encode();
    assert!(b[45..].iter().all(|&x| x == 0));
    let b = Response::DiagLeds(leds()).encode();
    assert!(b[44..].iter().all(|&x| x == 0));
    // page 4 ends at 40; page 5 fills the report (12 task slots)
    let b = Response::DiagScan(scan()).encode();
    assert!(b[40..].iter().all(|&x| x == 0));
    assert_eq!(Response::DiagTasks(tasks()).encode().len(), 64);
}

#[test]
fn negative_ppm_survives() {
    let mut d = bus();
    d.sof_ppm = i16::MIN;
    let r = Response::DiagBus(d);
    assert_eq!(Response::decode(cmd::DIAG, &r.encode()), Some(r));
}

/// Page 10: the reports that went first, the newest reading deciding, the scan's place in the host's microframe.
#[test]
fn the_first_page_round_trips_and_its_histogram_finds_the_fractions() {
    use steno_common::diag::{DiagFirst, FIRST_HIST_US, first_bucket, first_flags};
    let d = DiagFirst {
        flags: first_flags::FIRST | first_flags::LEAD | first_flags::SOF_LOCKED,
        first: 70_001,
        wrong: 3,
        given_max_us: 190,
        given_mean_q4: 16 * 118,
        own_max_us: 80,
        own_mean_q4: 16 * 31 + 4,
        fifo_hist: [1, 2, 30, 50, 10, 4, 2, 0xFFFF],
        lead_visits: 0x0102_0304,
        scan_at_us: 101,
        fifo_at_us: 97,
        taken_at_us: 124,
        sof_hz: 8000,
    };
    let p = Response::DiagFirst(d);
    let b = p.encode();
    assert_eq!((b[0], b[2], b[3]), (cmd::DIAG, DIAG_VERSION, 10));
    assert_eq!(Response::decode(cmd::DIAG, &b), Some(p));
    assert!(b[44..].iter().all(|&x| x == 0), "room left after byte 44");
    assert_eq!(
        Request::decode(&Request::Diag { page: 10 }.encode()),
        Some(Request::Diag { page: 10 })
    );
    // the buckets: below each edge, the last one from the last edge on
    assert_eq!(first_bucket(0), 0);
    assert_eq!(first_bucket(69), 0);
    assert_eq!(first_bucket(70), 1);
    assert_eq!(first_bucket(199), FIRST_HIST_US.len() - 1);
    assert_eq!(first_bucket(200), FIRST_HIST_US.len());
    let few = DiagFirst {
        fifo_hist: [0, 3, 5, 1, 0, 0, 1, 0],
        ..DiagFirst::default()
    };
    assert_eq!(few.reports(), 10);
    assert_eq!(few.fraction_bucket(1, 2), Some(2));
    assert_eq!(few.fraction_bucket(1, 1), Some(6));
    assert_eq!(DiagFirst::default().fraction_bucket(1, 2), None);
}

/// Pages 11 and 12: the WASD fast path and the latency meter.
#[test]
fn the_wasd_pages_round_trip() {
    use steno_common::diag::{DiagMeter, DiagWasd, wasd_state};
    use steno_common::wasd_meter::Timed;
    let w = Response::DiagWasd(DiagWasd {
        flags: 0x1F,
        state: wasd_state::ARMED | wasd_state::LOCKED,
        fault: 2,
        margin_us: 10,
        arms: 7,
        visits: 0x0102_0304,
        steps: 70_000,
        edges: 612,
        refuted: 3,
        reports: 700,
        taken: 690,
        late: 2,
        visit_max_q4: 16 * 21,
        visit_mean_q4: 16 * 8 + 3,
        work_us: 71,
        skipped: 4,
        off_q4: -9,
        healed: 1,
        behind: 6,
    });
    let timed = |n: u16, sum: i32, min: i16| Timed {
        n,
        sum,
        min,
        max: 900,
        hist: [1, 2, 3, 4, 5, 6, 7, 0xFFFF],
    };
    let m = Response::DiagMeter(DiagMeter {
        press: timed(300, -4_000, -61),
        release: timed(299, 80_000, 12),
        alone: 5,
        socd: 41,
    });
    for (page, p) in [(11, w), (12, m)] {
        let b = p.encode();
        assert_eq!((b[0], b[2], b[3]), (cmd::DIAG, DIAG_VERSION, page));
        assert_eq!(Response::decode(cmd::DIAG, &b), Some(p));
        assert_eq!(
            Request::decode(&Request::Diag { page }.encode()),
            Some(Request::Diag { page })
        );
    }
}
