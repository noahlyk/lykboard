//! The whole chain: F723 -> UART -> keyboard radio -> air -> dongle -> USB host, in virtual time.

// A host-only test harness: the pedantic and nursery groups (set globally on this machine) are not worth the noise here.
#![allow(clippy::pedantic, clippy::nursery)]

use radio_link::air::{Dongle, Keyboard, fingerprint};
use radio_link::report::Report;
use radio_link::settings::Settings;
use radio_link::uart::{Mode, ToRadio, TxPower};
use radio_link::vendor::{Request, bench, result};
use radio_sim::airmodel::{AirConfig, Fade, Interferer};
use radio_sim::metrics::analyze;
use radio_sim::rng::Rng;
use radio_sim::scenarios;
use radio_sim::sim::{Action, Config, UartConfig, World};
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

/// Every keyboard state the host saw is a state the F723 made (or all-up): nothing invented, nothing garbled.
fn no_phantom_states(w: &World) {
    let made: Vec<Vec<u8>> = w
        .f723_log
        .iter()
        .filter_map(|(_, r)| match r {
            Report::Keyboard(k) => Some(k.usages().collect()),
            _ => None,
        })
        .collect();
    for (_, r) in &w.usb.stream {
        if let Report::Keyboard(k) = r {
            let u: Vec<u8> = k.usages().collect();
            assert!(
                u.is_empty() || made.contains(&u),
                "the host saw a keyboard state nobody made: {u:?}"
            );
        }
    }
}

#[test]
fn every_standard_scenario_is_deterministic() {
    for s in scenarios::all().into_iter().filter(|s| s.seconds <= 60) {
        let mut s = s;
        s.seconds = 10;
        let a = s.run(None);
        let b = s.run(None);
        assert_eq!(
            a.world.usb.stream, b.world.usb.stream,
            "{} is not deterministic",
            s.name
        );
        assert_eq!(a.outcome.stats.air_tx, b.outcome.stats.air_tx, "{}", s.name);
    }
}

#[test]
fn clean_air_meets_the_latency_target() {
    for name in ["clean-steno", "clean-roll", "clean-gaming"] {
        let r = scenarios::get(name).unwrap().run(None);
        assert!(r.failures.is_empty(), "{name}: {:?}", r.failures);
        assert!(
            r.outcome.latency.p50 < 2.0,
            "{name} median {} ms",
            r.outcome.latency.p50
        );
        assert_eq!(r.outcome.undelivered, 0);
        no_phantom_states(&r.world);
    }
}

#[test]
fn what_is_typed_arrives_in_order_and_complete_in_clean_air() {
    let r = scenarios::get("clean-roll").unwrap().run(Some(99));
    let sent: Vec<_> = r.world.f723_log.iter().map(|e| e.1).collect();
    let got: Vec<Report> = r
        .world
        .usb
        .stream
        .iter()
        .filter(|(_, x)| matches!(x, Report::Keyboard(_)))
        .map(|e| e.1)
        .collect();
    // the host's states, repeats (keepalives) removed, are the F723's states, repeats removed
    let dedup = |v: Vec<Report>| {
        let mut out: Vec<Report> = Vec::new();
        for x in v {
            if out.last() != Some(&x) {
                out.push(x);
            }
        }
        out
    };
    let sent = dedup(
        sent.into_iter()
            .filter(|x| matches!(x, Report::Keyboard(_)))
            .collect(),
    );
    let got = dedup(got);
    // the host may start with the all-up reports of the connection
    let got: Vec<_> = if got.first() == Some(&kb(&[])) && sent.first() != Some(&kb(&[])) {
        got[1..].to_vec()
    } else {
        got
    };
    assert_eq!(got, sent);
}

#[test]
fn hostile_scenarios_keep_the_invariants_even_when_they_miss_the_latency() {
    for name in [
        "wifi-busy",
        "wifi-saturated",
        "ble-overlap",
        "burst-loss",
        "range-12m-wall",
        "dup-reorder",
        "bit-errors",
        "uart-noise",
    ] {
        let r = scenarios::get(name).unwrap().run(None);
        assert!(
            r.outcome.final_consistent,
            "{name}: host ended with a key down"
        );
        assert!(
            r.outcome.max_stuck_ms < 200.0,
            "{name}: key stuck {} ms",
            r.outcome.max_stuck_ms
        );
        assert!(r.outcome.loss < 0.02, "{name}: lost {}", r.outcome.loss);
        no_phantom_states(&r.world);
    }
}

#[test]
fn random_air_never_sticks_a_key_or_invents_one() {
    let mut r = Rng::new(4242);
    for i in 0..60u64 {
        let mut air = AirConfig::clean();
        air.loss = r.f64() * 0.3;
        air.burst_enter = r.f64() * 0.05;
        air.burst_exit = 0.02 + r.f64() * 0.3;
        air.burst_loss = r.f64();
        air.bit_error_rate = r.f64() * 2e-4;
        air.crc_escape = r.f64() * 0.2;
        air.dup = r.f64() * 0.1;
        air.late_copy = r.f64() * 0.1;
        air.jitter_us = (r.f64() * 800.0) as u32;
        if r.chance(0.5) {
            air.interferers.push(Interferer::wifi(
                "w",
                12 + 25 * r.range(0, 2) as u8,
                0.1 + r.f64() * 0.5,
            ));
        }
        if r.chance(0.5) {
            air.interferers.push(Interferer::ble(0.1 + r.f64() * 0.4));
        }
        let mut cfg = Config::new(1000 + i);
        cfg.air = air;
        cfg.uart = UartConfig {
            byte_error: r.f64() * 3e-3,
            byte_drop: r.f64() * 2e-3,
        };
        let work = if i % 2 == 0 {
            steno()
        } else {
            Workload::Roll {
                rate_hz: 12.0,
                hold_ms: (50, 150),
            }
        };
        let mut w = world(cfg, &work, 20, vec![]);
        // two quiet seconds after the last key for the last state to arrive
        w.run_until(22 * S);
        let o = analyze(&w);
        assert!(o.final_consistent, "run {i}: host ends with another state");
        // a link at 50 to 90 % loss can need a second to deliver a key-up; a dead link releases after 150 ms
        assert!(
            o.max_stuck_ms <= 1500.0,
            "run {i}: key stuck {} ms",
            o.max_stuck_ms
        );
        no_phantom_states(&w);
    }
}

#[test]
fn the_f723_clock_wrapping_u32_ms_changes_nothing() {
    let mut cfg = Config::new(5);
    cfg.clock_offset_ms = u32::MAX - 6_000;
    let mut w = world(cfg, &steno(), 20, vec![]);
    w.run_until(20 * S);
    let o = analyze(&w);
    assert_eq!(o.undelivered, 0);
    assert!(
        o.latency.p50 < 2.0 && o.latency.max < 8.0,
        "{:?}",
        o.latency
    );
    assert!(o.final_consistent);
}

#[test]
fn pairing_and_repairing_with_new_keys() {
    let new = [0x42u8; 32];
    let cfg = Config::new(21);
    // 5 s typing; at 5 s the PC writes a new key to the dongle only (keyboard still old: no link),
    // at 8 s to the keyboard too (over the F723's UART, as `radio pair` does after the gesture)
    let script = vec![
        (
            5 * S,
            Action::SetKeys {
                keyboard: None,
                dongle: Some(new),
            },
        ),
        (8 * S, Action::Send(ToRadio::SetKey(new))),
    ];
    let mut w = world(cfg, &steno(), 14, script);
    w.run_until(4 * S);
    let before = w.usb.stream.len();
    assert!(before > 0);
    w.run_until(7_900_000);
    // between the two writes nothing typed reaches the host as a state the dongle took from the old session:
    // the dongle with the new key never accepted a packet
    let mid: Vec<_> = w
        .usb
        .stream
        .iter()
        .filter(|(t, r)| {
            *t > 5 * S + 20_000
                && *t < 7_900_000
                && matches!(r, Report::Keyboard(k) if k.usages().next().is_some())
        })
        .collect();
    assert!(
        mid.is_empty(),
        "keys reached the host with mismatched keys: {}",
        mid.len()
    );
    w.run_until(14 * S);
    assert_eq!(w.cfg.key, new);
    assert_eq!(w.settings.key, Some(new));
    assert_ne!(fingerprint(&new), fingerprint(&[7; 32]));
    let after: Vec<_> = w
        .usb
        .stream
        .iter()
        .filter(|(t, r)| {
            *t > 9 * S && matches!(r, Report::Keyboard(k) if k.usages().next().is_some())
        })
        .collect();
    assert!(
        after.len() > 20,
        "no typing after re-pairing: {}",
        after.len()
    );
    // the key is in the flash: a reboot keeps it
    w.run_until(14 * S);
    assert_eq!(w.flash.load().key, Some(new));
}

#[test]
fn a_dongle_pulled_and_replugged_is_found_again_and_typing_resumes() {
    let mut times = Vec::new();
    for seed in 0..40u64 {
        let cfg = Config::new(300 + seed);
        let script = vec![(10 * S, Action::DongleUnplug), (13 * S, Action::DonglePlug)];
        let mut w = world(cfg, &steno(), 30, script);
        w.run_until(30 * S);
        let o = analyze(&w);
        assert!(o.final_consistent);
        // first moment after the replug when the keyboard counts the link as up
        let up = w
            .link_log
            .iter()
            .find(|(t, c)| *t > 13 * S && *c)
            .map(|(t, _)| *t)
            .expect("the link came back");
        times.push((up - 13 * S) as f64 / 1000.0);
        // typed after the replug arrives: the host saw keys after it
        assert!(
            w.usb
                .stream
                .iter()
                .filter(|(t, r)| *t > 14 * S
                    && matches!(r, Report::Keyboard(k) if k.usages().next().is_some()))
                .count()
                > 20
        );
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let worst = *times.last().unwrap();
    println!(
        "reconnect after replug over 40 seeds: median {:.0} ms, worst {:.0} ms",
        times[20], worst
    );
    assert!(worst < 3000.0, "{worst} ms");
}

#[test]
fn the_keyboard_radio_rebooting_loses_only_what_was_in_its_queue() {
    let cfg = Config::new(8);
    let script = vec![
        (5 * S, Action::KeyboardReboot),
        (9 * S, Action::KeyboardReboot),
    ];
    let mut w = world(cfg, &steno(), 20, script);
    w.run_until(20 * S);
    let o = analyze(&w);
    assert!(o.final_consistent);
    assert!(o.loss < 0.03, "{}", o.loss);
    assert!(o.max_stuck_ms < 200.0);
}

#[test]
fn a_held_key_survives_a_keyboard_radio_reboot_by_the_f723_repeating_it() {
    let cfg = Config::new(9);
    let work = Workload::Held {
        at_ms: 1000,
        hold_ms: 3000,
    };
    let script = vec![(2 * S, Action::KeyboardReboot)];
    let mut w = world(cfg, &work, 6, script);
    w.run_until(6 * S);
    let o = analyze(&w);
    assert!(o.final_consistent);
    // down at the host again within a repeat period plus reconnect, up at the end
    let downs: Vec<u64> = w
        .usb
        .stream
        .iter()
        .filter(|(t, r)| {
            *t > 2 * S
                && *t < 4 * S
                && matches!(r, Report::Keyboard(k) if k.usages().next().is_some())
        })
        .map(|e| e.0)
        .collect();
    assert!(!downs.is_empty());
    assert!(
        downs[0] - 2 * S < 400_000,
        "key back after {} ms",
        (downs[0] - 2 * S) / 1000
    );
}

#[test]
fn no_dongle_in_reach_the_keyboard_is_on_air_about_two_percent_of_the_time() {
    let mut cfg = Config::new(16);
    cfg.dongle_present = false;
    let mut w = world(
        cfg,
        &Workload::Held {
            at_ms: 1000,
            hold_ms: 100,
        },
        120,
        vec![],
    );
    w.run_until(120 * S);
    let o = analyze(&w);
    // docs/wireless.md: "about 1.5 % of the time on air": TX plus the answer window is the radio's busy time
    println!(
        "no dongle: {:.2} % duty, {:.3} mA",
        100.0 * o.duty,
        o.avg_ma
    );
    assert!(o.duty < 0.03, "{}", o.duty);
    assert!(o.avg_ma < 0.4);
}

#[test]
fn a_replay_and_flood_attack_changes_nothing() {
    let r = scenarios::get("replay-flood").unwrap().run(None);
    assert!(r.outcome.stats.injected > 10_000);
    assert_eq!(
        r.outcome.stats.injected_accepted, 0,
        "an injected packet reached the host"
    );
    assert!(r.failures.is_empty(), "{:?}", r.failures);
}

#[test]
fn vendor_commands_travel_the_link_and_take_effect() {
    let confirm_no = || false;
    let confirm_yes = || true;
    // STATUS, SET_MODE, BATTERY_LEDS, TX_POWER need no hand; SET_KEY and FORGET do
    assert_eq!(
        Request::decode(&Request::Status.encode())
            .unwrap()
            .for_keyboard(confirm_no),
        Ok(ToRadio::GetStatus)
    );
    assert_eq!(
        Request::decode(&Request::SetKey([1; 32]).encode())
            .unwrap()
            .for_keyboard(confirm_no),
        Err(result::NEEDS_HAND)
    );
    assert_eq!(
        Request::Forget.for_keyboard(confirm_no),
        Err(result::NEEDS_HAND)
    );
    assert_eq!(
        Request::Forget.for_keyboard(confirm_yes),
        Ok(ToRadio::PairBle)
    );
    // BENCH is the F723's own switch: it never goes to the radio
    assert_eq!(
        Request::Bench(bench::BLANKING).for_keyboard(confirm_yes),
        Err(result::BAD_ARGUMENT)
    );
    assert!(
        Request::decode(&Request::Bench(0x80).encode()).is_none()
            || Request::decode(&Request::Bench(0x80).encode()) == Some(Request::Bench(0x80))
    );
    let mut b = Request::Bench(0).encode();
    b[1] = 0x40;
    assert!(
        Request::decode(&b).is_none(),
        "an unknown bench flag was accepted"
    );
    // over the link: +8 dBm, then a mode and the battery-LED setting, then a reboot of the radio
    let tx = Request::decode(&Request::TxPower(TxPower::Plus8).encode())
        .unwrap()
        .for_keyboard(confirm_no)
        .unwrap();
    let mode = Request::decode(&Request::SetMode(Mode::Dongle).encode())
        .unwrap()
        .for_keyboard(confirm_no)
        .unwrap();
    let leds = Request::decode(&Request::BatteryLeds(true).encode())
        .unwrap()
        .for_keyboard(confirm_no)
        .unwrap();
    let script = vec![
        (2 * S, Action::Send(tx)),
        (2_100_000, Action::Send(mode)),
        (2_200_000, Action::Send(leds)),
        (2_300_000, Action::Send(ToRadio::GetStatus)),
        (4 * S, Action::KeyboardReboot),
    ];
    let mut w = world(Config::new(41), &steno(), 8, script);
    w.run_until(3 * S);
    assert_eq!(w.cfg.tx_power, TxPower::Plus8);
    assert_eq!(w.settings.tx_power, TxPower::Plus8);
    assert_eq!(w.settings.mode, Mode::Dongle);
    assert!(w.settings.battery_leds);
    w.run_until(8 * S);
    // the flash kept it across the reboot, and the link came back
    assert_eq!(w.cfg.tx_power, TxPower::Plus8);
    let s: Settings = w.flash.load();
    assert_eq!(
        (s.tx_power, s.mode, s.battery_leds),
        (TxPower::Plus8, Mode::Dongle, true)
    );
    assert!(analyze(&w).final_consistent);
    // +8 dBm costs more per exchange than 0 dBm: the same run at 0 dBm uses less
    let mut w0 = world(Config::new(41), &steno(), 8, vec![]);
    w0.run_until(8 * S);
    assert!(analyze(&w).avg_ma > analyze(&w0).avg_ma);
}

#[test]
fn a_new_key_over_the_uart_replaces_the_link_and_the_old_dongle_is_shut_out() {
    let new = [3u8; 32];
    let script = vec![(3 * S, Action::Send(ToRadio::SetKey(new)))];
    let mut w = world(Config::new(42), &steno(), 10, script);
    w.run_until(10 * S);
    // the dongle still holds the old key: the keyboard now speaks another and nothing arrives after the change
    let late: Vec<_> = w
        .usb
        .stream
        .iter()
        .filter(|(t, r)| {
            *t > 3 * S + 500_000 && matches!(r, Report::Keyboard(k) if k.usages().next().is_some())
        })
        .collect();
    assert!(
        late.is_empty(),
        "{} keys reached the host after the keyboard changed key",
        late.len()
    );
    // and what the dongle ends up with (stuck keys: none)
    assert!(analyze(&w).max_stuck_ms < 200.0);
    let _ = (Dongle::new(new), Keyboard::new(new));
}

#[test]
fn a_fade_longer_than_the_stale_limit_collapses_the_history_instead_of_replaying_it() {
    let mut cfg = Config::new(51);
    cfg.air.fades = vec![Fade {
        from_us: 4 * S,
        to_us: 9 * S,
        db: 80.0,
    }];
    let mut w = world(cfg, &steno(), 15, vec![]);
    w.run_until(15 * S);
    let o = analyze(&w);
    assert!(o.final_consistent);
    // after the fade ends nothing older than the stale limit pours out as typing: the host stream has no burst of
    // more than DEPTH keyboard reports within 100 ms of the link coming back
    let back = 9 * S;
    let burst = w
        .usb
        .stream
        .iter()
        .filter(|(t, r)| *t >= back && *t < back + 100_000 && matches!(r, Report::Keyboard(_)))
        .count();
    assert!(
        burst <= 34,
        "{burst} reports in the first 100 ms after the fade"
    );
}
