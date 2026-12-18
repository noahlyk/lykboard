//! Bugs the simulation found. Each test failed on the code as it was; the fix commit follows the test commit.

// A host-only test harness: the pedantic and nursery groups (set globally on this machine) are not worth the noise here.
#![allow(clippy::pedantic, clippy::nursery)]

use radio_link::uart::Power;
use radio_sim::metrics::{analyze, latencies};
use radio_sim::rng::Rng;
use radio_sim::sim::{Action, Config, World};
use radio_sim::workload::Workload;

const S: u64 = 1_000_000;

fn world(cfg: Config, w: &Workload, secs: u64, script: Vec<(u64, Action)>) -> World {
    let mut rng = Rng::new(cfg.seed ^ 0xABCD);
    let work = w.generate(secs * 1000, &mut rng);
    World::new(cfg, work, script)
}

#[test]
fn host_suspend_wakes_for_a_keypress_in_about_the_resume_time() {
    let mut cfg = Config::new(31);
    cfg.usb.resume_us = 20_000;
    let work = Workload::Held {
        at_ms: 6000,
        hold_ms: 200,
    };
    let script = (3..6).map(|i| (i * S, Action::Suspend(true))).collect();
    let mut w = world(cfg, &work, 10, script);
    w.run_until(10 * S);
    let (lat, lost) = latencies(&w.f723_log, &w.usb.stream);
    assert_eq!(lost, 0);
    assert!(
        lat[0] >= 19.0 && lat[0] < 40.0,
        "first key after suspend took {} ms",
        lat[0]
    );
}

#[test]
fn a_suspended_pc_is_not_woken_by_an_untouched_keyboard() {
    // The keyboard repeats its state as a keepalive every 100 ms (Active) or 1 s. A repeat is no news: it must not
    // reach the host, because the dongle asks the PC to wake up for every report it routes.
    let mut cfg = Config::new(32);
    cfg.usb.remote_wakeup = true;
    // the PC goes back to sleep every second (a wake is not permanent)
    let script = (3..30).map(|i| (i * S, Action::Suspend(true))).collect();
    let mut w = world(cfg, &Workload::Idle, 30, script);
    w.run_until(30 * S);
    assert_eq!(
        w.usb.wakeups, 0,
        "an idle keyboard woke the PC {} times in 27 s",
        w.usb.wakeups
    );
}

#[test]
fn the_idle_tier_does_not_make_the_dongle_hunt_between_keepalives() {
    let mut cfg = Config::new(17);
    cfg.power = Power::Idle;
    let mut w = world(cfg, &Workload::Idle, 120, vec![]);
    w.run_until(120 * S);
    let o = analyze(&w);
    println!(
        "idle: {:.1} % of packets unanswered, {:.3} mA",
        o.retransmit_pct, o.avg_ma
    );
    assert!(
        o.retransmit_pct < 10.0,
        "{:.1} % of the keepalives needed a repeat",
        o.retransmit_pct
    );
    assert!(o.avg_ma < 0.08, "{:.3} mA", o.avg_ma);
}
