//! Channel rendezvous and interference, flooding bounds and the host side of a suspended PC.

// A host-only test harness: the pedantic and nursery groups (set globally on this machine) are not worth the noise here.
#![allow(clippy::pedantic, clippy::nursery)]

use radio_link::queue::DEPTH;
use radio_link::report::Report;
use radio_sim::airmodel::{AirConfig, Fade, Interferer};
use radio_sim::metrics::analyze;
use radio_sim::rng::Rng;
use radio_sim::sim::{Action, Config, World};
use radio_sim::workload::{Workload, kb};

const S: u64 = 1_000_000;

fn world(cfg: Config, w: &Workload, secs: u64, script: Vec<(u64, Action)>) -> World {
    let mut rng = Rng::new(cfg.seed ^ 0xABCD);
    let work = w.generate(secs * 1000, &mut rng);
    World::new(cfg, work, script)
}

fn steno() -> Workload {
    Workload::Chords {
        rate_hz: 5.0,
        stagger_ms: 18,
        hold_ms: (30, 90),
        release_ms: 8,
    }
}

#[test]
fn a_cold_start_finds_the_dongle_within_a_few_exchanges() {
    let mut worst = 0u64;
    for seed in 0..60u64 {
        let mut cfg = Config::new(700 + seed);
        cfg.clock_offset_ms = (seed * 7919) as u32;
        let work = vec![(500_000, kb(&[0x04])), (600_000, kb(&[]))];
        let mut w = World::new(cfg, work, vec![]);
        w.run_until(2 * S);
        let up = w.link_log.iter().find(|e| e.1).expect("connected").0;
        worst = worst.max(up);
    }
    // the keyboard idles from t = 0, so "up" includes waiting for the first keepalive (100 ms) at most
    println!(
        "cold start: worst time to a connected link {} ms",
        worst / 1000
    );
    assert!(worst < 300_000, "{worst} us");
}

#[test]
fn wifi_on_the_dongles_channel_is_worked_around_by_the_keyboard_hopping_up_to_a_point() {
    // The dongle sits on RF channel 5, which Wi-Fi channel 1 covers; it does not move (no channel adaptation), so the
    // keyboard has to hit that one channel while it sweeps. Characterised, with the bound each load has to meet.
    for (duty, max_ms, max_loss) in [(0.2, 50.0, 0.0), (0.4, 250.0, 0.0), (0.6, f64::MAX, 0.05)] {
        let mut cfg = Config::new(61);
        cfg.air.interferers = vec![Interferer::wifi("wifi-ch1", 12, duty)];
        let mut w = world(cfg, &steno(), 30, vec![]);
        w.run_until(32 * S);
        let o = analyze(&w);
        println!(
            "wifi 1 at {duty}: p50 {:.2} p99 {:.1} max {:.1} ms, {:.1} % unanswered, {} of {} states lost",
            o.latency.p50, o.latency.p99, o.latency.max, o.retransmit_pct, o.undelivered, o.sent
        );
        assert!(o.loss <= max_loss, "duty {duty}: loss {}", o.loss);
        assert!(o.final_consistent);
        assert!(o.latency.max < max_ms, "duty {duty}: {} ms", o.latency.max);
    }
}

#[test]
fn the_keyboard_sweeps_every_candidate_while_nobody_answers_and_visits_its_map_most() {
    let mut cfg = Config::new(62);
    cfg.dongle_present = false;
    let mut w = world(
        cfg,
        &Workload::Held {
            at_ms: 100,
            hold_ms: 300,
        },
        6,
        vec![],
    );
    w.run_until(6 * S);
    let used: Vec<(usize, u64)> = w
        .tx_by_channel
        .iter()
        .copied()
        .enumerate()
        .filter(|&(_, n)| n > 0)
        .collect();
    println!("packets per channel with nobody listening: {used:?}");
    // every candidate (even channels 2 to 80), and nothing else
    assert_eq!(used.len(), radio_link::channels::CANDIDATES, "{used:?}");
    assert!(
        used.iter()
            .all(|&(c, _)| c % 2 == 0 && (2..=80).contains(&c))
    );
    // the default map's channels are visited far more than the rest
    let map: u64 = radio_link::channels::DEFAULT_MAP
        .iter()
        .map(|&c| w.tx_by_channel[usize::from(c)])
        .sum();
    let total: u64 = w.tx_by_channel.iter().sum();
    assert!(map * 3 >= total, "{map} of {total}");
}

#[test]
fn the_link_comes_back_after_a_total_blackout() {
    let mut times = Vec::new();
    for seed in 0..30u64 {
        let mut cfg = Config::new(800 + seed);
        cfg.air.fades = vec![Fade {
            from_us: 5 * S,
            to_us: 8 * S,
            db: 120.0,
        }];
        let mut w = world(cfg, &steno(), 20, vec![]);
        w.run_until(21 * S);
        let up = w
            .link_log
            .iter()
            .find(|e| e.1 && e.0 > 8 * S)
            .map(|e| e.0)
            .expect("back");
        times.push((up - 8 * S) as f64 / 1000.0);
        assert!(analyze(&w).final_consistent);
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!(
        "back after a 3 s blackout: median {:.0} ms, worst {:.0} ms",
        times[15], times[29]
    );
    // the keyboard is in its slow bursts (pauses up to 2 s) when the air clears
    assert!(times[29] < 2500.0, "{} ms", times[29]);
}

#[test]
fn a_flood_of_reports_while_nobody_listens_stays_inside_the_queue() {
    let mut cfg = Config::new(63);
    cfg.dongle_present = false;
    let mut rng = Rng::new(1);
    // 8 000 state changes in 4 s (2 kHz): far more than a scan could produce
    let work: Vec<(u64, Report)> = (0..8000u64)
        .map(|i| (200_000 + i * 500, kb(&[0x04 + (rng.range(0, 20) as u8)])))
        .collect();
    let mut w = World::new(cfg, work, vec![]);
    w.run_until(6 * S);
    let mut n = 0;
    while w.kb.queue.pop(w.ms(w.t)).is_some() {
        n += 1;
        assert!(n <= DEPTH + 2, "the queue held more than its depth");
    }
}

#[test]
fn a_pc_that_stays_suspended_costs_the_dongle_its_oldest_reports_and_nothing_else() {
    let mut cfg = Config::new(64);
    cfg.usb.remote_wakeup = false;
    let work = Workload::Roll {
        rate_hz: 14.0,
        hold_ms: (60, 140),
    };
    let script = vec![
        (5 * S, Action::Suspend(true)),
        (15 * S, Action::Suspend(false)),
    ];
    let mut w = world(cfg, &work, 25, script);
    w.run_until(26 * S);
    assert!(w.usb.max_depth <= 16, "{}", w.usb.max_depth);
    assert!(w.usb.dropped > 0);
    // the host ends with the right state, and what came in at the wake-up is the dongle's last 16 states
    let o = analyze(&w);
    assert!(o.final_consistent);
    let burst = w
        .usb
        .stream
        .iter()
        .filter(|(t, r)| *t >= 15 * S && *t < 15 * S + 20_000 && matches!(r, Report::Keyboard(_)))
        .count();
    assert!(burst <= 18, "{burst}");
}

#[test]
fn the_interferer_model_hits_the_channels_it_should() {
    // Wi-Fi 1, 6 and 11 leave RF channel 79 clear, as the doc says of the four channels
    let mut cfg = AirConfig::clean();
    cfg.interferers = vec![
        Interferer::wifi("a", 12, 1.0),
        Interferer::wifi("b", 37, 1.0),
        Interferer::wifi("c", 62, 1.0),
    ];
    let mut air = radio_sim::airmodel::AirModel::new(cfg, Rng::new(1), 1);
    let mut got = std::collections::BTreeMap::new();
    for ch in [5u8, 31, 55, 79] {
        let mut ok = 0;
        for i in 0..2000u64 {
            if matches!(
                air.pass(i * 3333, ch, 0.0, &[0; 53]),
                radio_sim::airmodel::Delivery::Ok(_)
            ) {
                ok += 1;
            }
        }
        got.insert(ch, ok);
    }
    assert!(got[&5] < 400 && got[&31] < 400 && got[&55] < 400, "{got:?}");
    assert_eq!(got[&79], 2000, "{got:?}");
}
