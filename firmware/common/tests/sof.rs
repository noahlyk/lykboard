//! Simulations of the SOF phase controller (`steno_common::sof`): oscillator drift, SOF jitter, missed SOFs,
//! suspend and resume, retiming of the host, acquisition time, and what it buys in report age.

// Same pedantic opt-outs as common/src/lib.rs, plus float arithmetic in the simulation.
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
    clippy::unused_self,
    clippy::suboptimal_flops,
    clippy::missing_const_for_fn,
    clippy::too_many_arguments,
    clippy::cognitive_complexity
)]

use steno_common::sof::{Config, SofLock, State, Steer, Token, midway, report_age, ticks};

const HZ: u32 = 216_000_000;
const NOM: i64 = 27_000;

/// Small deterministic generator (xorshift64*), so the runs repeat.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// Uniform in -1..1.
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 52) as f64 - 1.0
    }
    /// Roughly normal, sd 1 (sum of 4 uniforms).
    fn normal(&mut self) -> f64 {
        (self.unit() + self.unit() + self.unit() + self.unit()) * (3.0f64).sqrt() / 2.0
    }
}

#[derive(Clone)]
struct Scenario {
    /// Host clock error (positive: the host's microframe is longer) and local clock error, in ppm.
    host_ppm: f64,
    local_ppm: f64,
    /// SOF timestamp jitter, standard deviation in ns (interrupt latency etc.).
    jitter_ns: f64,
    /// Chance per SOF of a late interrupt (+3 us).
    late_prob: f64,
    /// Frame index ranges (start, end) with no SOF: suspend, or missed bursts.
    silence: Vec<(u64, u64)>,
    /// From this frame on the host grid moves by this many ticks (a retimed host), 0 = never.
    jump_at: u64,
    jump_ticks: i64,
    /// Where the first SOF is, in ticks after the scan clock's origin.
    phase0: i64,
    seed: u64,
}

impl Default for Scenario {
    fn default() -> Self {
        Self {
            host_ppm: 0.0,
            local_ppm: 0.0,
            jitter_ns: 0.0,
            late_prob: 0.0,
            silence: vec![],
            jump_at: 0,
            jump_ticks: 0,
            phase0: 9_000,
            seed: 1,
        }
    }
}

struct Run {
    /// Per scan: (scheduled start, state, phase error in ticks vs the ideal host grid, interval to the previous).
    scans: Vec<(i64, State, f64, i64)>,
    lock: SofLock,
    /// Scan index at which the state first became Locked.
    locked_at: Option<usize>,
}

/// Host period in local ticks.
fn host_period(s: &Scenario) -> f64 {
    NOM as f64 * (1.0 + s.host_ppm * 1e-6) / (1.0 + s.local_ppm * 1e-6)
}

fn ideal_sof(s: &Scenario, k: u64) -> f64 {
    let base = s.phase0 as f64 + k as f64 * host_period(s);
    if s.jump_at != 0 && k >= s.jump_at {
        base + s.jump_ticks as f64
    } else {
        base
    }
}

fn run(s: &Scenario, cfg: Config, frames: u64) -> Run {
    let mut rng = Rng(s.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut lock = SofLock::new(cfg);
    // SOF events: (arrival time for ordering, stamp)
    let mut sofs = Vec::new();
    for k in 0..frames {
        if s.silence.iter().any(|&(a, b)| k >= a && k < b) {
            continue;
        }
        let t = ideal_sof(s, k);
        let mut st = t + rng.normal() * s.jitter_ns * 0.216;
        if s.late_prob > 0.0 && f64::midpoint(rng.unit(), 1.0) < s.late_prob {
            st += 3_000.0 * 0.216;
        }
        sofs.push((t.round() as i64, st.round() as i64, k));
    }
    let end = (frames as f64 * host_period(s)) as i64;
    let mut scans = Vec::new();
    let mut at = 0usize;
    let mut prev = 0i64;
    let mut locked_at = None;
    let mut next_sof = 0usize;
    let mut last_interval_base = prev;
    loop {
        let now = prev; // the scan runs at its scheduled time
        // SOFs that have come by `now`
        while next_sof < sofs.len() && sofs[next_sof].0 <= now {
            lock.on_sof(sofs[next_sof].1.max(1));
            next_sof += 1;
        }
        lock.poll(now);
        if locked_at.is_none() && lock.locked() {
            locked_at = Some(at);
        }
        // phase error vs the ideal grid of the frame that precedes the scan, expected offset after it
        let k = ((now as f64 - s.phase0 as f64) / host_period(s))
            .floor()
            .max(0.0) as u64;
        let grid = ideal_sof(s, k);
        let phase = now as f64 - grid;
        let mut err = phase - cfg.offset as f64;
        let p = host_period(s);
        err = (err + p / 2.0).rem_euclid(p) - p / 2.0;
        scans.push((now, lock.state(), err, now - last_interval_base));
        last_interval_base = now;
        let next = lock.next_start(prev, now);
        prev = next;
        at += 1;
        if prev > end {
            break;
        }
    }
    Run {
        scans,
        lock,
        locked_at,
    }
}

fn cfg() -> Config {
    // scan starts 50 us before the next SOF
    Config::for_clock(HZ, 50_000)
}

fn rms(v: &[f64]) -> f64 {
    (v.iter().map(|x| x * x).sum::<f64>() / v.len() as f64).sqrt()
}

fn peak(v: &[f64]) -> f64 {
    v.iter().fold(0.0f64, |m, x| m.max(x.abs()))
}

fn errs_after(r: &Run, from_scan: usize) -> Vec<f64> {
    r.scans[from_scan..].iter().map(|s| s.2).collect()
}

const US: f64 = 216.0; // ticks per microsecond

#[test]
fn locks_and_holds_with_ideal_clocks() {
    let r = run(&Scenario::default(), cfg(), 4_000);
    assert!(r.lock.locked());
    let e = errs_after(&r, 400);
    assert!(peak(&e) < 0.05 * US, "peak {} us", peak(&e) / US);
    assert_eq!(r.lock.stats().losses, 0);
}

#[test]
fn acquisition_time_from_every_phase() {
    // from any starting phase: locked within 6 ms of the first SOF, phase inside 0.5 us within 15 ms
    for phase0 in (0..NOM).step_by(1_700) {
        let s = Scenario {
            phase0,
            jitter_ns: 200.0,
            seed: phase0 as u64 + 3,
            ..Scenario::default()
        };
        let r = run(&s, cfg(), 600);
        let first = r.locked_at.expect("locked");
        let ms = first as f64 * 0.125;
        assert!(ms < 6.0, "phase {phase0}: locked after {ms} ms");
        // 15 ms = 120 scans; the slew needs up to 50 scans for half a period
        let settled = errs_after(&r, 160);
        assert!(
            peak(&settled) < 0.5 * US,
            "phase {phase0}: peak {} us",
            peak(&settled) / US
        );
    }
}

#[test]
fn oscillators_plus_minus_50_ppm_all_corners() {
    for (h, l) in [
        (50.0, 50.0),
        (50.0, -50.0),
        (-50.0, 50.0),
        (-50.0, -50.0),
        (50.0, 0.0),
        (0.0, -50.0),
    ] {
        let s = Scenario {
            host_ppm: h,
            local_ppm: l,
            jitter_ns: 300.0,
            seed: 7,
            ..Scenario::default()
        };
        let r = run(&s, cfg(), 16_000); // 2 s
        let e = errs_after(&r, 400);
        assert_eq!(r.lock.stats().losses, 0, "host {h} local {l}");
        assert!(
            rms(&e) < 0.25 * US,
            "host {h} local {l}: rms {} us",
            rms(&e) / US
        );
        assert!(
            peak(&e) < 1.0 * US,
            "host {h} local {l}: peak {} us",
            peak(&e) / US
        );
        // the tracker's period is the real one to within 15 ppm (the jitter makes it breathe; the drift here is up to 100)
        let ppm = (r.lock.period_q16() as f64 / 65_536.0 / NOM as f64 - 1.0) * 1e6;
        let want = (1.0 + h * 1e-6) / (1.0 + l * 1e-6) * 1e6 - 1e6;
        assert!(
            (ppm - want).abs() < 15.0,
            "host {h} local {l}: period {ppm} ppm, real {want}"
        );
    }
}

#[test]
fn large_clock_error_still_locks() {
    // USB allows 500 ppm on the host; the controller is good for 1000
    let s = Scenario {
        host_ppm: 400.0,
        local_ppm: -50.0,
        jitter_ns: 300.0,
        seed: 9,
        ..Scenario::default()
    };
    let r = run(&s, cfg(), 8_000);
    assert_eq!(r.lock.stats().losses, 0);
    let e = errs_after(&r, 800);
    assert!(peak(&e) < 1.5 * US, "peak {} us", peak(&e) / US);
}

#[test]
fn period_is_always_within_the_slew_bound_and_no_scan_is_skipped() {
    let c = cfg();
    let s = Scenario {
        host_ppm: 80.0,
        local_ppm: -30.0,
        jitter_ns: 500.0,
        late_prob: 0.01,
        silence: vec![(2_000, 2_300), (3_000, 3_004)],
        seed: 11,
        ..Scenario::default()
    };
    let r = run(&s, c, 8_000);
    let lo = NOM - i64::from(c.max_slew);
    let hi = NOM + i64::from(c.max_slew);
    for w in r.scans.iter().skip(1) {
        assert!(
            (lo..=hi).contains(&w.3),
            "interval {} outside {lo}..{hi}",
            w.3
        );
    }
    // one scan per period: the count follows the elapsed time to within the host/local drift
    let span = r.scans.last().unwrap().0 - r.scans[0].0;
    let expect = span as f64 / NOM as f64;
    assert!(
        (r.scans.len() as f64 - 1.0 - expect).abs() < 3.0,
        "{} scans for {expect}",
        r.scans.len()
    );
}

#[test]
fn jitter_and_late_interrupts_do_not_break_the_lock() {
    let s = Scenario {
        jitter_ns: 400.0,
        late_prob: 0.02,
        seed: 13,
        host_ppm: 30.0,
        local_ppm: -20.0,
        ..Scenario::default()
    };
    let r = run(&s, cfg(), 16_000);
    assert_eq!(r.lock.stats().losses, 0);
    let e = errs_after(&r, 400);
    assert!(rms(&e) < 0.4 * US, "rms {} us", rms(&e) / US);
    assert!(peak(&e) < 2.0 * US, "peak {} us", peak(&e) / US);
}

#[test]
fn missed_sof_bursts_up_to_eight_frames_cost_nothing() {
    // every 100 frames 1..=8 SOFs are missing (interrupt held off)
    let mut silence = vec![];
    for i in 0..60u64 {
        let start = 500 + i * 100;
        silence.push((start, start + 1 + i % 8));
    }
    let s = Scenario {
        silence,
        jitter_ns: 300.0,
        host_ppm: 40.0,
        local_ppm: -40.0,
        seed: 17,
        ..Scenario::default()
    };
    let r = run(&s, cfg(), 7_000);
    let st = r.lock.stats();
    assert_eq!(st.losses, 0, "{st:?}");
    assert!(st.missed >= 60, "{st:?}");
    let e = errs_after(&r, 400);
    assert!(peak(&e) < 1.5 * US, "peak {} us", peak(&e) / US);
}

#[test]
fn suspend_and_resume_falls_back_then_relocks() {
    let c = cfg();
    // locked, then 20 ms (160 frames) of bus suspend, then the host comes back with another phase
    let s = Scenario {
        silence: vec![(1_000, 1_160)],
        jitter_ns: 300.0,
        host_ppm: 25.0,
        seed: 19,
        ..Scenario::default()
    };
    let r = run(&s, c, 3_000);
    let st = r.lock.stats();
    assert_eq!(st.losses, 1, "{st:?}");
    assert_eq!(st.locks, 2, "{st:?}");
    // during the silence the scan period is exactly nominal (free-running) once the lock is lost
    let free: Vec<_> = r
        .scans
        .iter()
        .filter(|s| s.1 == State::Free && s.0 > 1_000 * NOM)
        .collect();
    assert!(free.len() > 100, "{}", free.len());
    assert!(free.iter().skip(2).all(|s| s.3 == NOM));
    // relocked and settled again by the end
    assert!(r.lock.locked());
    let tail = errs_after(&r, r.scans.len() - 300);
    assert!(peak(&tail) < 0.8 * US, "peak {} us", peak(&tail) / US);
}

#[test]
fn lock_is_lost_within_the_set_time_of_the_last_sof() {
    let c = cfg();
    let s = Scenario {
        silence: vec![(1_000, 3_000)],
        seed: 23,
        ..Scenario::default()
    };
    let r = run(&s, c, 2_000);
    // the first scan reported Free after the last SOF (frame 999 at about 999 * NOM): within loss_frames + 2 periods
    let last_sof = 999 * NOM + 9_000;
    let first_free = r
        .scans
        .iter()
        .find(|s| s.0 > last_sof && s.1 == State::Free)
        .expect("lost");
    let frames = (first_free.0 - last_sof) / NOM;
    assert!(
        frames <= i64::from(c.loss_frames) + 2,
        "lost after {frames} frames"
    );
    assert!(
        frames >= i64::from(c.loss_frames),
        "lost too early: {frames}"
    );
}

#[test]
fn a_retimed_host_is_followed_after_a_relock() {
    // the host grid jumps by 40 us (a hub re-sync): the SOFs are rejected, the lock is dropped, a new one is made
    let s = Scenario {
        jump_at: 2_000,
        jump_ticks: 40 * 216,
        jitter_ns: 300.0,
        seed: 29,
        ..Scenario::default()
    };
    let r = run(&s, cfg(), 4_000);
    let st = r.lock.stats();
    assert_eq!(st.losses, 1, "{st:?}");
    assert!(st.locks >= 2, "{st:?}");
    let tail = errs_after(&r, r.scans.len() - 400);
    assert!(peak(&tail) < 0.8 * US, "peak {} us", peak(&tail) / US);
}

#[test]
fn small_phase_steps_are_followed_without_loss() {
    // 1.5 us step: inside the reject window, the tracker walks over to it
    let s = Scenario {
        jump_at: 2_000,
        jump_ticks: (1.5 * US) as i64,
        jitter_ns: 200.0,
        seed: 31,
        ..Scenario::default()
    };
    let r = run(&s, cfg(), 4_000);
    assert_eq!(r.lock.stats().losses, 0);
    let tail = errs_after(&r, r.scans.len() - 400);
    assert!(peak(&tail) < 0.5 * US);
}

#[test]
fn locked_reports_are_fresh_and_free_running_ones_are_not() {
    // report ready `work` after the scan start; the IN token comes 10 us after the SOF
    let c = Config::for_clock(HZ, 50_000);
    let work = ticks(HZ, 40_000) as i64;
    let token = ticks(HZ, 10_000) as i64;
    let s = Scenario {
        host_ppm: 40.0,
        local_ppm: -35.0,
        jitter_ns: 300.0,
        seed: 37,
        ..Scenario::default()
    };
    let r = run(&s, c, 16_000);
    let p = host_period(&s).round() as i64;
    let ages: Vec<f64> = r.scans[800..]
        .iter()
        .map(|sc| report_age(sc.0, work, s.phase0, p, token) as f64 / US)
        .collect();
    let mean = ages.iter().sum::<f64>() / ages.len() as f64;
    let max = ages.iter().fold(0.0f64, |m, &a| m.max(a));
    // locked: the report waits (50 - 40 + 10) = about 20 us for its token at the worst, with +-1 us wobble
    assert!(mean < 22.0 && max < 24.0, "locked: mean {mean} max {max}");

    // the old free-running ticker, same clocks
    let free = Scenario {
        host_ppm: 40.0,
        local_ppm: -35.0,
        seed: 37,
        ..Scenario::default()
    };
    let mut t = 0i64;
    let mut ages = Vec::new();
    let mut f = SofLock::new(c); // never fed: Free
    for _ in 0..16_000 {
        t = f.next_start(t, t);
        ages.push(
            report_age(
                t,
                work,
                free.phase0,
                host_period(&free).round() as i64,
                token,
            ) as f64
                / US,
        );
    }
    let mean_free = ages.iter().sum::<f64>() / ages.len() as f64;
    // walks through the whole period: mean about half of it, worst case close to all of it
    assert!(
        mean_free > 50.0 && mean_free < 75.0,
        "free: mean {mean_free}"
    );
    let max_free = ages.iter().fold(0.0f64, |m, &a| m.max(a));
    assert!(max_free > 110.0, "free: max {max_free}");
}

#[test]
fn stats_report_the_loop() {
    let s = Scenario {
        jitter_ns: 300.0,
        seed: 41,
        ..Scenario::default()
    };
    let r = run(&s, cfg(), 3_000);
    let st = r.lock.stats();
    assert!(st.sofs >= 2_900);
    assert!(st.peak_slew <= cfg().max_slew);
    assert!(st.mean_err_q8 / 256 < 100, "{st:?}");
}

/// The timer's scan steered through [`Steer`] as the firmware does it, at the times a pass really takes: a rest pass ends
/// about 100 us after its scan's start with the fast path on, one in twenty is a full pass of 330 us (the scans under
/// it get no pass), now and then 700 us. Host 60 ppm fast, the board 40 ppm slow. `late`: how much later than the
/// frame's start the interrupt takes the stamp, by the scan's own time (us).
fn steered(late: impl Fn(f64) -> f64, passes: &[f64], places: [u32; 2]) -> (f64, f64, bool, u32) {
    let mut rng = Rng(77);
    let mut lock = SofLock::new(Config {
        offset: places[0],
        ..cfg()
    });
    let mut steer = Steer::new();
    let host = NOM as f64 * (1.0 - 100e-6);
    // starts of all scans so far
    let mut starts = vec![20_000i64];
    let mut next_sof = 1234.5f64;
    let mut stamp = None::<i64>;
    let (mut free_at, mut pass) = (0f64, None::<(usize, f64)>);
    let (mut worst, mut settled, mut skipped, mut n) = (0f64, 0f64, 0u32, 0usize);
    // half way the reports' work changes and with it the place
    for scan in 0..60_000usize {
        if scan == 30_000 {
            lock.set_offset(places[1]);
        }
        let start = starts[scan];
        let period = NOM + i64::from(steer.take(scan as u32, 270));
        let end = start + period;
        // events in this period in time order: SOF stamps, the end of a pass
        loop {
            let pass_end = pass.map_or(f64::INFINITY, |p| p.1);
            if next_sof < pass_end.min(end as f64) {
                let into = (next_sof - start as f64) / US;
                stamp = Some((next_sof + (late(into) + rng.unit() * 0.2) * US) as i64);
                next_sof += host;
                continue;
            }
            if pass_end < end as f64 {
                let (of, at) = pass.take().unwrap();
                if let Some(s) = stamp.take() {
                    lock.on_sof(s);
                }
                lock.poll(at as i64);
                if lock.locked() {
                    skipped += u32::from(!steer.aim(of as u32, lock.off_by(starts[of])));
                } else {
                    steer.stop();
                }
                free_at = at;
                continue;
            }
            if pass.is_none() && free_at <= start as f64 + 35.0 * US {
                // (the pass begins once most of the scan is in)
                n += 1;
                pass = Some((scan, start as f64 + passes[n % passes.len()] * US));
                continue;
            }
            break;
        }
        starts.push(end);
        let last_sof = next_sof - host;
        let place = (start as f64 - last_sof).rem_euclid(host);
        let want = f64::from(places[usize::from(scan >= 30_000)]);
        let err = ((place - want + host / 2.0).rem_euclid(host) - host / 2.0).abs();
        if (2_000..30_000).contains(&scan) || scan > 30_200 {
            worst = worst.max(err);
        }
        if scan >= 30_000 && err > US {
            settled = (scan - 30_000) as f64;
        }
    }
    (
        worst / US,
        settled,
        lock.locked() && steer.active(),
        skipped,
    )
}

const PLACES: [u32; 2] = [9_000, 21_000];
const REAL: [f64; 20] = [
    100.0, 97.0, 104.0, 99.0, 330.0, 100.0, 98.0, 101.0, 112.0, 100.0, 100.0, 95.0, 700.0, 100.0,
    101.0, 250.0, 100.0, 100.0, 99.0, 102.0,
];

#[test]
fn the_timer_is_steered_at_the_times_a_pass_really_ends() {
    let (worst, settled, active, skipped) = steered(|_| 0.0, &REAL, PLACES);
    eprintln!("worst {worst:.2} us, a new place reached in {settled} periods, {skipped} skipped");
    assert!(active && skipped == 0);
    assert!(worst <= 1.0, "the scan was {worst:.2} us off its place");
    // 55 us at 1.25 us a period
    assert!(settled < 60.0, "{settled} periods");
    // passes that never end within the time their scan is remembered steer nothing and say so
    let (.., active, skipped) = steered(|_| 0.0, &[1_300.0], PLACES);
    assert!(!active && skipped > 1_000, "{active} {skipped}");
}

/// The visit of the WASD fast path, 46 to 54 us into a scan, holds the start-of-frame interrupt off. Stamped when that
/// gets its turn, a frame that starts in it is up to 8 us late, and the lock takes the host's timing for jumped as the
/// scan is steered through there. Stamped by the visit's own looks for it, 2.7 us apart and at its end, it holds, also
/// when the scan's place has every frame start in the visit.
#[test]
fn a_frame_start_behind_a_visit_is_stamped_by_the_visit() {
    let (from, to) = (46.0, 54.0);
    let behind = |into: f64| {
        if (from..to).contains(&into) {
            to - into
        } else {
            0.0
        }
    };
    let looked = |into: f64| {
        if !(from..to).contains(&into) {
            return 0.0;
        }
        let every = 2.7;
        let n = ((into - from) / every).floor();
        let (a, b) = (from + n * every, (from + (n + 1.0) * every).min(to));
        let us = |t: f64| (t * US) as u32;
        f64::from(midway(us(a), us(b))) / US - into
    };
    let losses = |late: &dyn Fn(f64) -> f64| {
        let mut lock = SofLock::new(cfg());
        // the frame's start 60 us into the scan, moving to 40 us in half the most a period is steered, and back
        let mut t = 0f64;
        for n in 0..3_200u32 {
            let k = f64::from(n % 32);
            let into = if n / 32 % 2 == 0 {
                60.0 - 0.625 * k
            } else {
                40.0 + 0.625 * k
            };
            let l = if n > 100 { late(into) } else { 0.0 };
            lock.on_sof((t + l * US) as i64);
            t += NOM as f64;
            lock.poll(t as i64);
        }
        lock.stats().losses
    };
    let (late, seen) = (losses(&behind), losses(&looked));
    eprintln!("lock lost {late} times stamping behind the visit, {seen} with the visit's looks");
    assert!(late > 0, "the late stamps did no harm: nothing is tested");
    assert_eq!(seen, 0);
    // with the steering in the loop: a place that passes the frame's start through the visit, and one that keeps it
    // there (50 us into the scan)
    for places in [PLACES, [9_000, 16_200]] {
        let (worst, _, active, _) = steered(looked, &REAL, places);
        eprintln!("places {places:?}: worst {worst:.2} us");
        assert!(active && worst <= 2.5, "{worst:.2} us");
    }
}

/// An interrupt so late that the period's length can no longer be written leaves that period alone: nothing is lost from
/// the count of what was steered, and a write is never made behind the counter.
#[test]
fn a_period_that_is_not_steered_is_accounted_for() {
    assert!(Steer::in_time(400, 27_000) && !Steer::in_time(26_700, 27_000));
    let mut s = Steer::new();
    assert_eq!(s.take(0, 270), 0);
    assert!(s.aim(0, 1_000));
    assert_eq!((s.take(1, 270), s.take(2, 270)), (270, 270));
    // scan 3 was not told; a measurement of it finds the two periods before it done, and only them
    assert!(!s.aim(3, 460), "scan 3 has not been told of yet");
    assert_eq!(s.take(4, 270), 270);
    assert!(s.aim(3, 460));
    assert_eq!((s.take(5, 270), s.take(6, 270)), (190, 0));
    // no measurement for 32 scans: not steered, and said so
    for n in 7..45 {
        s.take(n, 270);
    }
    assert!(!s.active());
}

#[test]
fn the_tokens_place_is_not_known_from_a_report_before_the_lock() {
    let mut t = Token::new();
    t.taken(3, || Some(20_000), 27_000);
    assert_eq!(t.place(), Some(20_000));
    // the lock goes; two reports are taken without one
    t.forget(5);
    t.taken(5, || Some(1), 27_000);
    assert_eq!(t.place(), None);
    // a stamp that is not to be trusted says nothing, the next one does; then the mean, round the microframe's end
    t.taken(6, || None, 27_000);
    assert_eq!(t.place(), None);
    t.taken(7, || Some(26_900), 27_000);
    t.taken(8, || Some(700), 27_000);
    assert_eq!(t.place(), Some(0));
}
