//! The whole path of `swd-flash`: the host sender, the vendor report encoding, the F723's service with its gating, the
//! SWD host, and the bit-level nRF52840 model, over a link that can lose reports.

// A host-only test harness: the pedantic and nursery groups (set globally on this machine) are not worth the noise here.
#![allow(clippy::pedantic, clippy::nursery)]

use radio_link::swd::SwdPort;
use radio_link::swd_host::{self, HostError, Link, Lost, Plan, Progress, Segment};
use radio_link::swd_service::{Answer, Hooks, Mode, Request, Service, code, op};
use radio_link::vendor::{self, REPORT_LEN, result};
use radio_sim::nrf_swd::{Fault, SimNrf, test_image};
use radio_sim::rng::Rng;

#[derive(Default)]
struct Counts {
    enter: u32,
    leave: u32,
}

impl Hooks for Counts {
    fn enter(&mut self) {
        self.enter += 1;
    }
    fn leave(&mut self) {
        self.leave += 1;
    }
}

/// The F723 as the PC sees it: reports in, answers out, some lost.
struct Rig {
    svc: Service,
    sim: SimNrf,
    hooks: Counts,
    now_ms: u32,
    rng: Rng,
    /// Probability that a request / an answer is lost.
    lose_req: f64,
    lose_ans: f64,
    /// The hand arrives at this many `Enter` calls.
    hand_after: u32,
    enters: u32,
    /// Kills this many requests in a row starting at the call with this number.
    burst: Option<(u32, u32)>,
    calls: u32,
    confirms: u32,
}

impl Rig {
    fn new(sim: SimNrf) -> Self {
        Self {
            svc: Service::new(),
            sim,
            hooks: Counts::default(),
            now_ms: 1000,
            rng: Rng::new(1),
            lose_req: 0.0,
            lose_ans: 0.0,
            hand_after: 1,
            enters: 0,
            burst: None,
            calls: 0,
            confirms: 0,
        }
    }

    /// The firmware's side of one report, as `app::wireless::vendor_request` does it.
    fn firmware(&mut self, buf: &[u8; REPORT_LEN]) -> [u8; REPORT_LEN] {
        let Some(vendor::Request::Swd(r)) = vendor::Request::decode(buf) else {
            let mut a = [0u8; REPORT_LEN];
            a[0] = buf[0];
            a[1] = result::BAD_ARGUMENT;
            return a;
        };
        if r.is_enter() {
            self.enters += 1;
        }
        let hand = self.enters >= self.hand_after;
        let confirms = &mut self.confirms;
        let a = self
            .svc
            .handle(&mut self.sim, &mut self.hooks, self.now_ms, &r, || {
                *confirms += 1;
                hand
            });
        a.encode()
    }

    fn assert_parked(&self) {
        assert!(self.sim.parked, "SWD pins left driven");
        assert!(!self.sim.nreset_asserted, "nRESET left low");
        assert!(!self.svc.active(), "service still active");
        assert_eq!(
            self.hooks.enter, self.hooks.leave,
            "radio link not given back"
        );
        assert_eq!(self.sim.contention, 0);
        assert_eq!(self.sim.violations, 0);
    }
}

impl Link for Rig {
    fn call(&mut self, r: &Request) -> Result<Answer, Lost> {
        self.calls += 1;
        self.now_ms += 2;
        if let Some((from, n)) = self.burst
            && self.calls >= from
            && self.calls < from + n
        {
            return Err(Lost);
        }
        if self.rng.chance(self.lose_req) {
            return Err(Lost);
        }
        let ans = self.firmware(&r.encode());
        if self.rng.chance(self.lose_ans) {
            return Err(Lost);
        }
        Ok(Answer::decode(&ans))
    }

    fn pause(&mut self, ms: u32) {
        self.now_ms += ms;
        self.sim.delay_us(ms * 1000);
    }
}

fn quiet() -> (impl FnMut(Progress), impl FnMut()) {
    (|_p: Progress| {}, || {})
}

fn plan<'a>(segs: &'a [Segment<'a>]) -> Plan<'a> {
    Plan {
        khz: 1000,
        segments: segs,
        run_how: 0,
    }
}

fn flash_ok(rig: &mut Rig, segs: &[Segment<'_>]) -> swd_host::Report {
    let (mut say, mut wait) = quiet();
    swd_host::flash(rig, &plan(segs), &mut say, &mut wait).unwrap_or_else(|e| panic!("{e:?}"))
}

fn check_flash(sim: &SimNrf, segs: &[Segment<'_>]) {
    let mut expect = vec![0xFFu8; 0x10_0000];
    for s in segs {
        if s.addr < 0x10_0000 {
            expect[s.addr as usize..s.addr as usize + s.data.len()].copy_from_slice(s.data);
        }
    }
    assert!(sim.flash == expect, "flash differs from the plan");
}

#[test]
fn nothing_works_without_enter_and_the_pins_stay_parked() {
    let mut rig = Rig::new(SimNrf::new());
    let reqs = [
        Request::Connect,
        Request::EraseStart,
        Request::ErasePoll,
        Request::Segment { addr: 0x7000 },
        Request::write(0x7000, &[0; 8]).unwrap(),
        Request::Read { addr: 0, words: 1 },
        Request::Run { how: 0 },
    ];
    for r in reqs {
        let a = Answer::decode(&rig.firmware(&r.encode()));
        assert_eq!(a.code, code::NOT_IN_SERVICE, "{r:?}");
        assert_eq!(a.result, result::SWD);
    }
    assert_eq!(rig.sim.clocks, 0, "the line moved without a session");
    assert!(rig.sim.parked);
    assert_eq!(rig.hooks.enter, 0);
    // a thousand random reports (any command byte) never move a pin either
    let mut rng = Rng::new(9);
    for _ in 0..2000 {
        let mut b = [0u8; REPORT_LEN];
        for x in &mut b {
            *x = rng.next_u32() as u8;
        }
        b[0] = if rng.chance(0.8) {
            vendor::cmd::SWD
        } else {
            b[0]
        };
        // a stray Enter still needs the hand, which is not there
        rig.hand_after = u32::MAX;
        let _ = rig.firmware(&b);
    }
    assert_eq!(rig.sim.clocks, 0);
    assert!(rig.sim.parked);
    assert_eq!(rig.hooks.enter, 0, "a stray report started a session");
}

#[test]
fn enter_needs_the_hand_once_and_uses_it_up() {
    let mut rig = Rig::new(SimNrf::new());
    rig.hand_after = u32::MAX;
    let a = Answer::decode(
        &rig.firmware(
            &Request::Enter {
                armed: true,
                khz: 0,
            }
            .encode(),
        ),
    );
    assert_eq!(a.result, result::NEEDS_HAND);
    assert_eq!(rig.svc.mode(), Mode::Off);
    assert_eq!(rig.hooks.enter, 0);
    assert!(rig.sim.parked);
    rig.hand_after = 1;
    let a = Answer::decode(
        &rig.firmware(
            &Request::Enter {
                armed: true,
                khz: 0,
            }
            .encode(),
        ),
    );
    assert_eq!(a.result, result::OK);
    assert_eq!(rig.svc.mode(), Mode::Armed);
    assert_eq!(rig.hooks.enter, 1);
    assert_eq!(rig.sim.khz, 1000, "default clock");
    // asking again inside the session needs no hand
    let c = rig.confirms;
    rig.firmware(
        &Request::Enter {
            armed: true,
            khz: 0,
        }
        .encode(),
    );
    assert_eq!(rig.confirms, c);
    rig.firmware(&Request::Exit.encode());
    rig.assert_parked();
}

#[test]
fn a_read_only_session_cannot_change_the_chip() {
    let mut rig = Rig::new(SimNrf::new());
    rig.sim.poke_flash(0x7000, &[1, 2, 3, 4]);
    rig.firmware(
        &Request::Enter {
            armed: false,
            khz: 0,
        }
        .encode(),
    );
    assert_eq!(rig.svc.mode(), Mode::ReadOnly);
    for r in [
        Request::EraseStart,
        Request::ErasePoll,
        Request::Segment { addr: 0 },
        Request::write(0x7000, &[0; 8]).unwrap(),
        Request::Run { how: 0 },
    ] {
        let a = Answer::decode(&rig.firmware(&r.encode()));
        assert_eq!(a.code, code::NOT_ARMED, "{r:?}");
    }
    // reading works; and arming it needs the hand again
    let a = Answer::decode(&rig.firmware(&Request::Connect.encode()));
    assert_eq!(a.code, code::OK);
    rig.hand_after = u32::MAX;
    let a = Answer::decode(
        &rig.firmware(
            &Request::Enter {
                armed: true,
                khz: 0,
            }
            .encode(),
        ),
    );
    assert_eq!(a.result, result::NEEDS_HAND);
    assert_eq!(rig.svc.mode(), Mode::ReadOnly);
    assert_eq!(rig.sim.word(0x7000), 0x0403_0201);
    rig.firmware(&Request::Exit.encode());
    rig.assert_parked();
}

#[test]
fn writes_need_an_erase_a_segment_and_order() {
    let mut rig = Rig::new(SimNrf::new());
    rig.firmware(
        &Request::Enter {
            armed: true,
            khz: 0,
        }
        .encode(),
    );
    let w = |a: u32| Request::write(a, &[0x11; 8]).unwrap();
    let ask = |rig: &mut Rig, r: Request| Answer::decode(&rig.firmware(&r.encode()));
    assert_eq!(
        ask(&mut rig, Request::Segment { addr: 0x7000 }).code,
        code::NOT_ERASED
    );
    assert_eq!(ask(&mut rig, w(0x7000)).code, code::NOT_ERASED);
    ask(&mut rig, Request::Connect);
    ask(&mut rig, Request::EraseStart);
    while ask(&mut rig, Request::ErasePoll).info().busy {
        rig.sim.delay_us(5000);
    }
    assert_eq!(ask(&mut rig, w(0x7000)).code, code::NO_SEGMENT);
    assert_eq!(
        ask(&mut rig, Request::Segment { addr: 0x7002 }).code,
        code::RANGE
    );
    assert_eq!(
        ask(&mut rig, Request::Segment { addr: 0x1000_0100 }).code,
        code::RANGE
    );
    assert_eq!(
        ask(&mut rig, Request::Segment { addr: 0x2000_0000 }).code,
        code::RANGE
    );
    assert_eq!(
        ask(&mut rig, Request::Segment { addr: 0x7000 }).code,
        code::OK
    );
    // a gap is refused and says where the chip is
    let a = ask(&mut rig, w(0x7008));
    assert_eq!((a.code, a.detail), (code::BAD_OFFSET, 0x7000));
    assert_eq!(ask(&mut rig, w(0x7000)).code, code::OK);
    assert_eq!(rig.sim.word(0x7000), 0x1111_1111);
    // a repeat is accepted and not written again
    let a = ask(&mut rig, w(0x7000));
    assert_eq!((a.code, a.next()), (code::OK, 0x7008));
    assert_eq!(rig.sim.overwrites, 0);
    // reads only inside flash, UICR and FICR
    assert_eq!(
        ask(
            &mut rig,
            Request::Read {
                addr: 0x4000_0000,
                words: 1
            }
        )
        .code,
        code::RANGE
    );
    assert_eq!(
        ask(
            &mut rig,
            Request::Read {
                addr: 0x1000_0100,
                words: 1
            }
        )
        .code,
        code::OK
    );
    // a full erase again takes the write permission away until it is done
    ask(&mut rig, Request::EraseStart);
    assert_eq!(ask(&mut rig, w(0x7008)).code, code::NOT_ERASED);
    rig.firmware(&Request::Exit.encode());
    rig.assert_parked();
}

#[test]
fn an_idle_session_ends_by_itself_and_says_so_once() {
    let mut rig = Rig::new(SimNrf::new());
    rig.firmware(
        &Request::Enter {
            armed: true,
            khz: 0,
        }
        .encode(),
    );
    rig.firmware(&Request::Connect.encode());
    assert!(rig.svc.active());
    rig.svc
        .tick(&mut rig.sim, &mut rig.hooks, rig.now_ms + 59_000);
    assert!(rig.svc.active());
    rig.svc
        .tick(&mut rig.sim, &mut rig.hooks, rig.now_ms + 60_001);
    rig.assert_parked();
    let a = Answer::decode(&rig.firmware(&Request::Connect.encode()));
    assert_eq!(a.code, code::TIMED_OUT);
    let a = Answer::decode(&rig.firmware(&Request::Connect.encode()));
    assert_eq!(a.code, code::NOT_IN_SERVICE);
}

#[test]
fn a_dry_run_reads_and_writes_nothing() {
    let mut rig = Rig::new(SimNrf::new());
    let before = rig.sim.flash.clone();
    let mut say = |_p: Progress| {};
    let mut waited = 0;
    let (info, uicr, rep) =
        swd_host::dry_run(&mut rig, 1000, &mut say, &mut || waited += 1).unwrap();
    assert_eq!(
        (info.dpidr, info.part, info.flash_kb, info.ram_kb),
        (0x2BA0_1477, 0x52840, 1024, 256)
    );
    assert!(!info.locked);
    assert_eq!(uicr, [0xFFFF_FFFF; 2]);
    assert!(rep.clocks > 0);
    assert!(rig.sim.flash == before);
    rig.assert_parked();

    // a locked chip says so and shows no FICR
    let mut rig = Rig::new(SimNrf::locked());
    let (info, _, _) = swd_host::dry_run(&mut rig, 1000, &mut say, &mut || {}).unwrap();
    assert!(info.locked);
    assert_eq!(info.part, 0);
    rig.assert_parked();
}

#[test]
fn the_hand_is_waited_for_and_given_up_on() {
    let mut rig = Rig::new(SimNrf::new());
    rig.hand_after = 4;
    let mut asks = 0;
    swd_host::dry_run(&mut rig, 1000, &mut |_| {}, &mut || asks += 1).unwrap();
    assert_eq!(asks, 3);
    let mut rig = Rig::new(SimNrf::new());
    rig.hand_after = u32::MAX;
    let r = swd_host::dry_run(&mut rig, 1000, &mut |_| {}, &mut || {});
    assert_eq!(r.map(|_| ()), Err(HostError::NoHand));
    rig.assert_parked();
}

#[test]
fn a_chip_with_no_power_is_explained() {
    let mut sim = SimNrf::new();
    sim.power_off();
    let mut rig = Rig::new(sim);
    let r = swd_host::dry_run(&mut rig, 1000, &mut |_| {}, &mut || {});
    match r {
        Err(HostError::Refused { code: c, .. }) => {
            assert_eq!(c, code::NO_TARGET);
            assert!(swd_host::explain(c).contains("powered"));
        }
        other => panic!("{:?}", other.map(|_| ())),
    }
    rig.assert_parked();
}

#[test]
fn a_firmware_without_the_service_is_recognised() {
    struct Old;
    impl Link for Old {
        fn call(&mut self, _r: &Request) -> Result<Answer, Lost> {
            let mut b = [0u8; REPORT_LEN];
            b[0] = vendor::cmd::SWD;
            b[1] = result::BAD_ARGUMENT;
            Ok(Answer::decode(&b))
        }
        fn pause(&mut self, _ms: u32) {}
    }
    let r = swd_host::dry_run(&mut Old, 1000, &mut |_| {}, &mut || {});
    assert_eq!(r.map(|_| ()), Err(HostError::NotSupported));
}

#[test]
fn a_full_flash_lands_the_plan_and_runs_the_module() {
    let boot = test_image(3848, 1);
    let app = test_image(60_001 / 4 * 4, 2);
    let uicr = [18u32.to_le_bytes(), 18u32.to_le_bytes()].concat();
    let segs = [
        Segment {
            addr: 0,
            data: &boot,
        },
        Segment {
            addr: 0x7000,
            data: &app,
        },
        Segment {
            addr: 0x1000_1200,
            data: &uicr,
        },
    ];
    let mut rig = Rig::new(SimNrf::locked());
    rig.sim.poke_flash(0x9000, &[0u8; 64]); // old contents are erased, and a locked chip recovered
    let rep = flash_ok(&mut rig, &segs);
    let mut want = vec![0xFFu8; 0x10_0000];
    want[..boot.len()].copy_from_slice(&boot);
    want[0x7000..0x7000 + app.len()].copy_from_slice(&app);
    assert!(rig.sim.flash == want);
    assert_eq!(rig.sim.uicr_word(0x1000_1200), 18);
    assert_eq!(rig.sim.uicr_word(0x1000_1204), 18);
    assert_eq!(rig.sim.overwrites, 0);
    assert!(rig.sim.ran, "the module was not reset into the image");
    assert_eq!(rep.bytes as usize, boot.len() + app.len() + 8);
    rig.assert_parked();
}

#[test]
fn a_lossy_link_still_gives_the_exact_image() {
    let app = test_image(30_000, 4);
    let boot = test_image(2048, 5);
    let segs = [
        Segment {
            addr: 0,
            data: &boot,
        },
        Segment {
            addr: 0x7000,
            data: &app,
        },
    ];
    let mut resends = 0;
    for seed in 0..30u64 {
        let mut rig = Rig::new(SimNrf::new());
        rig.rng = Rng::new(seed);
        rig.lose_req = 0.04;
        rig.lose_ans = 0.04;
        let rep = flash_ok(&mut rig, &segs);
        check_flash(&rig.sim, &segs);
        assert_eq!(
            rig.sim.overwrites, 0,
            "seed {seed}: a word was written more than the chip allows"
        );
        rig.assert_parked();
        resends += rep.resends;
    }
    assert!(resends > 100, "the loss did not happen: {resends}");
}

#[test]
fn a_dropped_window_is_resumed_not_restarted() {
    let app = test_image(20_000, 6);
    let segs = [Segment {
        addr: 0x7000,
        data: &app,
    }];
    let mut quiet_rig = Rig::new(SimNrf::new());
    flash_ok(&mut quiet_rig, &segs);
    let base_calls = quiet_rig.calls;
    // kill 12 reports in a row in the middle of the writes (more than the retries of one report)
    let mut rig = Rig::new(SimNrf::new());
    rig.burst = Some((base_calls / 4, 12));
    let rep = flash_ok(&mut rig, &segs);
    check_flash(&rig.sim, &segs);
    assert!(rep.resyncs >= 1, "no resync happened");
    assert_eq!(rig.sim.overwrites, 0);
    // it did not start over: the extra calls are about the burst, not about a second image
    assert!(
        rig.calls < base_calls + 80,
        "{} calls against {base_calls}",
        rig.calls
    );
}

#[test]
fn the_service_forgetting_a_session_is_survived_or_reported() {
    // the idle timeout fires between two reports: the sender is told, not left writing to nothing
    let app = test_image(8000, 7);
    let segs = [Segment {
        addr: 0x7000,
        data: &app,
    }];
    let mut rig = Rig::new(SimNrf::new());
    let (mut say, mut wait) = quiet();
    rig.burst = None;
    // abort the service at the 50th call
    struct Cut<'a>(&'a mut Rig, u32);
    impl Link for Cut<'_> {
        fn call(&mut self, r: &Request) -> Result<Answer, Lost> {
            if self.0.calls == self.1 {
                let (s, h) = (&mut self.0.svc, &mut self.0.hooks);
                s.abort(&mut self.0.sim, h);
            }
            self.0.call(r)
        }
        fn pause(&mut self, ms: u32) {
            self.0.pause(ms);
        }
    }
    let r = swd_host::flash(&mut Cut(&mut rig, 50), &plan(&segs), &mut say, &mut wait);
    assert!(
        matches!(
            r,
            Err(HostError::Refused {
                code: code::NOT_IN_SERVICE | code::NOT_ERASED,
                ..
            })
        ),
        "{r:?}"
    );
    rig.assert_parked();
}

#[test]
fn a_flipped_bit_in_flash_is_reported_with_its_address() {
    let app = test_image(5000, 8);
    let segs = [Segment {
        addr: 0x7000,
        data: &app,
    }];
    let mut rig = Rig::new(SimNrf::new());
    // the model corrupts the word after it was written: a flash that does not hold
    struct Flip<'a>(&'a mut Rig, bool);
    impl Link for Flip<'_> {
        fn call(&mut self, r: &Request) -> Result<Answer, Lost> {
            if !self.1 && matches!(r, Request::Read { .. }) {
                self.1 = true;
                self.0.sim.flash[0x7000 + 1234] ^= 0x04;
            }
            self.0.call(r)
        }
        fn pause(&mut self, ms: u32) {
            self.0.pause(ms);
        }
    }
    let (mut say, mut wait) = quiet();
    let r = swd_host::flash(
        &mut Flip(&mut rig, false),
        &plan(&segs),
        &mut say,
        &mut wait,
    );
    match r {
        Err(HostError::Mismatch { addr, want, got }) => {
            assert_eq!(addr, 0x7000 + 1232);
            assert_eq!(want ^ got, 0x0004_0000);
        }
        other => panic!("{other:?}"),
    }
    rig.assert_parked();
}

#[test]
fn recover_unlocks_and_leaves_a_blank_chip() {
    let mut rig = Rig::new(SimNrf::locked());
    rig.sim.poke_flash(0, &[0u8; 128]);
    let (mut say, mut wait) = quiet();
    let (info, _) = swd_host::recover(&mut rig, 1000, &mut say, &mut wait).unwrap();
    assert!(!info.locked);
    assert_eq!(info.part, 0x52840);
    assert!(rig.sim.flash.iter().all(|b| *b == 0xFF));
    rig.assert_parked();
}

#[test]
fn faults_on_the_wire_during_a_whole_flash_are_survived() {
    let app = test_image(12_000, 12);
    let segs = [Segment {
        addr: 0x7000,
        data: &app,
    }];
    for seed in 0..12u64 {
        let mut rig = Rig::new(SimNrf::new());
        let mut rng = Rng::new(seed);
        let kinds = [
            Fault::Fault,
            Fault::NoAck,
            Fault::Wait(20),
            Fault::BadReadParity,
            Fault::FlipRequestBit(2),
        ];
        for _ in 0..6 {
            rig.sim
                .schedule(rng.range(10, 2500), kinds[rng.range(0, 4) as usize]);
        }
        flash_ok(&mut rig, &segs);
        check_flash(&rig.sim, &segs);
        assert_eq!(rig.sim.overwrites, 0, "seed {seed}");
        rig.assert_parked();
    }
}

#[test]
fn the_estimate_for_250_and_500_kilobytes() {
    // numbers for docs: model time of a whole flash (erase, write, verify, run) at two clocks and two READY periods
    for (kb, khz, every) in [
        (250usize, 1000u16, 16u16),
        (500, 1000, 16),
        (500, 4000, 16),
        (500, 1000, 1),
    ] {
        let app = test_image(kb * 1000 / 4 * 4, 3);
        let segs = [Segment {
            addr: 0x7000,
            data: &app,
        }];
        let mut rig = Rig::new(SimNrf::new());
        rig.svc = Service::with_config(
            radio_link::swd::SwdConfig::default(),
            radio_link::swd_nrf::NrfConfig {
                ready_every_words: every,
                ..radio_link::swd_nrf::NrfConfig::default()
            },
        );
        let p = Plan {
            khz,
            segments: &segs,
            run_how: 0,
        };
        let rep = swd_host::flash(&mut rig, &p, &mut |_| {}, &mut || {}).unwrap();
        eprintln!(
            "ESTIMATE {kb} KB at {khz} kHz, READY every {every}: {:.1} s of SWD ({} Mclocks, {} reports, erase 0.3 s)",
            rig.sim.time_ms() / 1000.0,
            rep.clocks / 1_000_000,
            rig.calls
        );
        assert!(rig.sim.time_ms() > 300.0);
        let _ = op::STATUS;
    }
}

#[test]
fn newer_silicon_gets_its_access_port_kept_open_and_older_does_not_need_it() {
    let app = test_image(6000, 33);
    let segs = [Segment {
        addr: 0x7000,
        data: &app,
    }];
    for improved in [false, true] {
        let mut sim = SimNrf::locked();
        sim.improved_approtect = improved;
        let mut rig = Rig::new(sim);
        flash_ok(&mut rig, &segs);
        check_flash(&rig.sim, &segs);
        // the module was reset into the image: on newer silicon the port would be closed now without the UICR word
        assert!(
            !rig.sim.approtect,
            "improved {improved}: the access port is closed after the reset"
        );
        assert_eq!(
            rig.sim.uicr_word(0x1000_1208),
            if improved { 0x5A } else { 0xFFFF_FFFF },
            "improved {improved}"
        );
        assert!(rig.sim.resets >= 2);
        rig.assert_parked();
        // and a second flash of the same chip works again
        flash_ok(&mut rig, &segs);
        check_flash(&rig.sim, &segs);
    }
}

#[test]
fn newer_silicon_without_the_uicr_word_closes_at_the_reset() {
    // the model's own rule, so that the test above means something
    let mut sim = SimNrf::new();
    sim.improved_approtect = true;
    let mut rig = Rig::new(sim);
    let (mut say, mut wait) = quiet();
    swd_host::recover(&mut rig, 1000, &mut say, &mut wait).unwrap();
    // recover leaves the chip erased and open; the next reset closes it
    rig.sim.nreset(true);
    rig.sim.nreset(false);
    assert!(rig.sim.approtect);
}
