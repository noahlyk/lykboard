//! Channel adaptation in the whole chain: the numbers the report's before/after tables are about, as bounds.

// A host-only test harness: the pedantic and nursery groups (set globally on this machine) are not worth the noise here.
#![allow(clippy::pedantic, clippy::nursery)]

use radio_link::channels::{DEFAULT_MAP, candidate_index};
use radio_sim::airmodel::Interferer;
use radio_sim::metrics::analyze;
use radio_sim::rng::Rng;
use radio_sim::scenarios;
use radio_sim::sim::{Action, Config, World};
use radio_sim::workload::Workload;

const S: u64 = 1_000_000;

fn steno() -> Workload {
    Workload::Chords {
        rate_hz: 5.0,
        stagger_ms: 18,
        hold_ms: (30, 90),
        release_ms: 8,
    }
}

fn world(cfg: Config, w: &Workload, secs: u64, script: Vec<(u64, Action)>) -> World {
    let mut rng = Rng::new(cfg.seed ^ 0xABCD);
    let work = w.generate(secs * 1000, &mut rng);
    World::new(cfg, work, script)
}

#[test]
fn one_wifi_network_on_any_of_1_6_11_at_any_load_no_longer_touches_the_link() {
    for ch in [1u8, 6, 11] {
        for duty in [30u32, 60, 90] {
            let name = format!("wifi{ch}-{duty}");
            let r = scenarios::get(&name).unwrap().run(None);
            let o = &r.outcome;
            println!(
                "{name}: p50 {:.2} p99 {:.2} max {:.2} lost {} retransmits {:.1} % {:.2} mA",
                o.latency.p50,
                o.latency.p99,
                o.latency.max,
                o.undelivered,
                o.retransmit_pct,
                o.avg_ma
            );
            assert!(o.latency.p50 < 2.0, "{name}: p50 {}", o.latency.p50);
            assert!(o.latency.p99 < 5.0, "{name}: p99 {}", o.latency.p99);
            assert!(o.latency.max < 8.0, "{name}: max {}", o.latency.max);
            assert_eq!(o.undelivered, 0, "{name}");
            assert!(o.retransmit_pct < 1.0, "{name}: {} %", o.retransmit_pct);
            assert!(o.avg_ma < 0.7, "{name}: {} mA", o.avg_ma);
        }
    }
}

#[test]
fn crowded_air_puts_the_link_above_wifi_11_and_keeps_clean_air_latency() {
    for name in ["wifi-three-90", "wifi-saturated"] {
        let r = scenarios::get(name).unwrap().run(None);
        let ch = r.world.dongle.as_ref().unwrap().channel();
        assert!(ch >= 76, "{name}: the dongle sits on {ch}");
        assert!(r.outcome.latency.p50 < 2.0, "{name}");
        assert!(r.outcome.latency.p99 < 5.0, "{name}");
        assert_eq!(r.outcome.undelivered, 0, "{name}");
    }
}

#[test]
fn microwave_ovens_and_bluetooth_links_are_stepped_around_or_ridden_out() {
    for (name, p99) in [("microwave", 5.0), ("ble-three", 6.0), ("ble-overlap", 6.0)] {
        let r = scenarios::get(name).unwrap().run(None);
        println!(
            "{name}: p99 {:.2} max {:.2}",
            r.outcome.latency.p99, r.outcome.latency.max
        );
        assert!(
            r.outcome.latency.p99 < p99,
            "{name}: {}",
            r.outcome.latency.p99
        );
        assert_eq!(r.outcome.undelivered, 0, "{name}");
    }
}

#[test]
fn the_clean_path_is_untouched() {
    // the same numbers as before channel adaptation (docs/wireless-sim-report.md, "Before")
    let r = scenarios::get("clean-steno").unwrap().run(None);
    assert!(
        (r.outcome.latency.p50 - 1.71).abs() < 0.01,
        "{}",
        r.outcome.latency.p50
    );
    assert!(
        (r.outcome.latency.p99 - 3.89).abs() < 0.01,
        "{}",
        r.outcome.latency.p99
    );
    assert!(
        (r.outcome.latency.max - 5.10).abs() < 0.01,
        "{}",
        r.outcome.latency.max
    );
    assert!((r.outcome.avg_ma - 0.53).abs() < 0.01);
    // and the scan found the default map in quiet air
    let d = r.world.dongle.as_ref().unwrap();
    assert_eq!(d.channels().map(), &DEFAULT_MAP);
    assert_eq!(r.world.stats.scans, 1);
}

#[test]
fn the_idle_tier_costs_no_more_radio_and_the_no_dongle_case_costs_no_more_duty() {
    let idle = scenarios::get("idle-tier").unwrap().run(None);
    assert!(idle.outcome.avg_ma <= 0.055, "{} mA", idle.outcome.avg_ma);
    let none = scenarios::get("no-dongle").unwrap().run(None);
    assert!(
        (100.0 * none.outcome.duty - 1.954).abs() < 0.01,
        "{}",
        100.0 * none.outcome.duty
    );
    assert!(none.outcome.avg_ma <= 0.25 + 0.005);
}

#[test]
fn a_network_that_appears_over_the_link_moves_it_within_a_second() {
    let r = scenarios::get("wifi13-arrives").unwrap().run(None);
    let o = &r.outcome;
    let d = r.world.dongle.as_ref().unwrap();
    println!(
        "wifi13-arrives: p99 {:.2} max {:.2} lost {} dongle on {} (map {:?})",
        o.latency.p99,
        o.latency.max,
        o.undelivered,
        d.channel(),
        d.channels().map()
    );
    // Wi-Fi 13 covers 60 to 84
    assert!(
        !(60..=84).contains(&d.channel()),
        "still on {}",
        d.channel()
    );
    assert_eq!(o.undelivered, 0);
    assert!(o.latency.p99 < 8.0 && o.latency.max < 100.0);
    assert!(r.world.kb.learnt_map().is_some());
}

#[test]
fn networks_that_come_and_go_never_cost_a_state() {
    let r = scenarios::get("wifi-comes-and-goes").unwrap().run(None);
    println!(
        "comes-and-goes: p99 {:.2} max {:.2} lost {}",
        r.outcome.latency.p99, r.outcome.latency.max, r.outcome.undelivered
    );
    assert_eq!(r.outcome.undelivered, 0);
    assert!(r.outcome.latency.p99 < 8.0);
    assert!(r.outcome.latency.max < 100.0);
    assert!(r.failures.is_empty(), "{:?}", r.failures);
}

#[test]
fn an_idle_keyboard_still_moves_when_the_air_changes_by_probing_in_the_gaps() {
    // untouched keyboard (Idle tier: a keepalive every 200 ms): Wi-Fi 13 starts at 5 s over the dongle's channel; the
    // idle probes find it without any typing to measure
    let mut cfg = Config::new(71);
    cfg.power = radio_link::uart::Power::Idle;
    let script = vec![(
        5 * S,
        Action::SetInterferers(vec![Interferer::wifi_channel("wifi13", 13, 0.7)]),
    )];
    let mut w = world(cfg, &Workload::Idle, 120, script);
    w.run_until(120 * S);
    let d = w.dongle.as_ref().unwrap();
    println!(
        "idle: {} probes, dongle on {}, {:.3} mA, {} scans",
        w.stats.probes,
        d.channel(),
        analyze(&w).avg_ma,
        w.stats.scans
    );
    assert!(w.stats.probes > 100);
    assert!(
        !(60..=84).contains(&d.channel()),
        "still on {}",
        d.channel()
    );
    assert!(candidate_index(d.channel()).is_some());
    // the keyboard's own radio cost: 0.05 mA in clean air (`idle-tier`); the retries before the move are in this figure
    assert!(analyze(&w).avg_ma < 0.08);
    assert!(w.kb.connected());
}

#[test]
fn probing_never_runs_while_somebody_types() {
    let r = scenarios::get("clean-steno").unwrap().run(None);
    // 5 chords a second: the gaps are never 1.5 s of quiet, so no probe is made
    assert_eq!(r.world.stats.probes, 0);
}

#[test]
fn a_replugged_dongle_scans_again_and_the_keyboard_finds_it() {
    let r = scenarios::get("dongle-unplug").unwrap().run(None);
    assert_eq!(
        r.world.stats.scans, 2,
        "the boot scan and the one at the plug"
    );
    assert!(r.world.kb.connected());
}

#[test]
fn the_automatic_power_helps_a_link_at_the_edge_and_costs_nothing_where_it_is_not_needed() {
    let on = scenarios::get("range-edge").unwrap().run(None);
    let mut s = scenarios::get("range-edge").unwrap();
    s.cfg.seed = 65;
    let mut rng = Rng::new(s.cfg.seed ^ 0xABCD);
    let work = s.workload.generate(s.seconds * 1000, &mut rng);
    let mut w = World::new(s.cfg.clone(), work, s.script.clone());
    w.tx_auto_on = false;
    w.run_until(s.seconds * S);
    let off = analyze(&w);
    println!(
        "range-edge: auto power on p99 {:.2} max {:.2} {:.2} mA; off p99 {:.2} max {:.2} {:.2} mA",
        on.outcome.latency.p99,
        on.outcome.latency.max,
        on.outcome.avg_ma,
        off.latency.p99,
        off.latency.max,
        off.avg_ma
    );
    assert!(on.outcome.latency.p99 <= off.latency.p99);
    assert!(on.outcome.latency.max <= off.latency.max);
    assert!(on.outcome.avg_ma <= off.avg_ma);
    // clean air: the same current, nothing raised
    let clean = scenarios::get("clean-steno").unwrap().run(None);
    assert_eq!(clean.world.tx_auto.boost(), 0);
}
