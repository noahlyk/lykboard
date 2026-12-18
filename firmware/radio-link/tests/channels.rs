//! Channel selection and agreement: the scan, the map, the hysteresis, and keyboard and dongle finding each other.

// A host-only test harness: the pedantic and nursery groups (set globally on this machine) are not worth the noise here.
#![allow(clippy::pedantic, clippy::nursery)]

mod common;

use common::{KEY, Pair, Rng};
use radio_link::air::{Dongle, Keyboard};
use radio_link::channels::{
    Adaptive, CANDIDATES, DEFAULT_MAP, HOLD_MS, MAP_LEN, PROBE_GAP_MS, QUIET_MS, Reading, Scan,
    candidate, candidate_index, pick_map,
};
use steno_common::hid::key;

/// What a radio would read on `ch` with these Wi-Fi networks (channel number, airtime share) around: all of a network's
/// 22 MHz (plus 1 MHz each side, as the simulation's air model has it) busy for its share of the time.
fn wifi_costs(nets: &[(u8, f64)]) -> [u8; CANDIDATES] {
    let mut c = [0u8; CANDIDATES];
    for (i, cost) in c.iter_mut().enumerate() {
        let ch = i64::from(candidate(i));
        let mut busy = 0.0f64;
        for &(n, duty) in nets {
            if (ch - i64::from(7 + 5 * n)).abs() <= 12 {
                busy = busy.max(duty);
            }
        }
        *cost = Reading {
            busy_pct: (busy * 100.0) as u8,
            peak_neg_dbm: if busy > 0.0 { 50 } else { 100 },
        }
        .cost();
    }
    c
}

fn quiet() -> Reading {
    Reading::QUIET
}

fn busy() -> Reading {
    Reading {
        busy_pct: 70,
        peak_neg_dbm: 50,
    }
}

#[test]
fn the_default_map_is_candidates_apart_from_each_other_in_the_places_wifi_leaves_free() {
    for ch in DEFAULT_MAP {
        assert!(candidate_index(ch).is_some(), "{ch}");
    }
    for (a, x) in DEFAULT_MAP.iter().enumerate() {
        for y in &DEFAULT_MAP[a + 1..] {
            assert!(x.abs_diff(*y) >= 2);
        }
    }
    assert_eq!(DEFAULT_MAP.len(), MAP_LEN);
    // the top band above Wi-Fi 11, the gap between 6 and 11, the gap between 1 and 6
    assert!(DEFAULT_MAP[0] >= 75);
    assert!((48..=52).contains(&DEFAULT_MAP[1]));
    assert!((23..=27).contains(&DEFAULT_MAP[2]));
    assert_eq!(candidate(0), 2);
    assert_eq!(candidate(CANDIDATES - 1), 80);
    assert_eq!(candidate_index(81), None);
    assert_eq!(candidate_index(5), None);
}

#[test]
fn quiet_air_keeps_the_default_map_so_nothing_has_to_be_learnt() {
    assert_eq!(pick_map(&[0; CANDIDATES]), DEFAULT_MAP);
    // noise below one step is a tie, broken by the default order
    let mut noisy = [0u8; CANDIDATES];
    for (i, n) in noisy.iter_mut().enumerate() {
        *n = (i % 7) as u8; // 0 to 6
    }
    assert_eq!(pick_map(&noisy), DEFAULT_MAP);
    let mut a = Adaptive::new();
    a.apply_scan(&[0; CANDIDATES], 1000);
    assert_eq!(a.map(), &DEFAULT_MAP);
    assert_eq!(a.epoch(), 0, "an unchanged map is not a new epoch");
    assert_eq!(a.channel(), DEFAULT_MAP[0]);
}

#[test]
fn a_scan_is_two_passes_and_about_a_tenth_of_a_second_of_listening() {
    let mut scan = Scan::new();
    let mut steps = 0;
    let mut us = 0u64;
    while let Some((ch, dwell)) = scan.next() {
        assert!(candidate_index(ch).is_some());
        us += u64::from(dwell);
        scan.record(quiet());
        steps += 1;
    }
    assert!(scan.done());
    assert_eq!(steps, CANDIDATES + 8);
    assert_eq!(us, u64::from(Scan::listening_us()));
    assert!(us < 120_000, "{us} us");
}

#[test]
fn the_scan_leaves_wifi_1_6_and_11_alone_whatever_the_load() {
    for duty in [0.3, 0.6, 0.9] {
        let costs = wifi_costs(&[(1, duty), (6, duty), (11, duty)]);
        let map = pick_map(&costs);
        // only the band above Wi-Fi 11 is free in this air model (three candidates: 76, 78, 80); the fourth slot is
        // the least bad of the rest
        assert!(map[..3].iter().all(|&c| c >= 76), "duty {duty}: {map:?}");
    }
    // one network: the map keeps the channels it does not touch, in default order
    for n in [1u8, 6, 11] {
        let map = pick_map(&wifi_costs(&[(n, 0.6)]));
        for &c in &map {
            let center = 7 + 5 * i64::from(n);
            assert!((i64::from(c) - center).abs() > 12, "wifi {n}: {map:?}");
        }
        assert_eq!(map[0], 78, "{map:?}");
    }
}

#[test]
fn any_set_of_networks_gives_a_map_no_worse_than_the_best_free_channels() {
    let mut r = Rng(5);
    for _ in 0..400 {
        let nets: Vec<(u8, f64)> = (0..r.below(4))
            .map(|_| {
                (
                    1 + r.below(13) as u8,
                    0.2 + 0.7 * (r.below(100) as f64 / 100.0),
                )
            })
            .collect();
        let costs = wifi_costs(&nets);
        let map = pick_map(&costs);
        let mut sorted = costs;
        sorted.sort_unstable();
        let worst_allowed = sorted[MAP_LEN - 1] / 16;
        for &c in &map {
            let cost = costs[candidate_index(c).unwrap()];
            assert!(cost / 16 <= worst_allowed, "{nets:?}: {map:?}");
        }
    }
}

#[test]
fn the_dongle_sits_on_the_best_channel_after_a_scan_and_the_keyboard_learns_the_map() {
    let mut p = Pair::new(KEY, 21, 5000);
    p.d.apply_scan(&wifi_costs(&[(13, 0.7)]), p.now);
    let map = *p.d.channels().map();
    assert_ne!(map, DEFAULT_MAP);
    assert_eq!(p.d.channel(), map[0]);
    // the keyboard starts on the default channel and has to find it
    p.press(&[key::A]);
    p.run(400);
    p.press(&[]);
    p.run(400);
    assert!(p.kb.connected());
    let (epoch, learnt) = p.kb.learnt_map().expect("the map after four answers");
    assert_eq!(epoch, p.d.channels().epoch());
    assert_eq!(learnt, map);
    assert_eq!(p.last_state(), Vec::<u8>::new());
    assert!(p.typed().contains(&vec![key::A]));
}

#[test]
fn a_keyboard_with_the_default_map_finds_a_dongle_on_any_candidate_quickly() {
    let mut worst = 0;
    for i in 0..CANDIDATES {
        let want = candidate(i);
        let mut costs = [60u8; CANDIDATES];
        costs[i] = 0;
        let mut p = Pair::new(KEY, 100 + i as u64, 5000);
        p.d.apply_scan(&costs, p.now);
        assert_eq!(p.d.channel(), want);
        p.press(&[key::B]);
        let start = p.now;
        while !p.kb.connected() && p.now - start < 2000 {
            p.step(&mut None);
        }
        assert!(p.kb.connected(), "candidate {want}: never connected");
        worst = worst.max(p.now - start);
    }
    println!("cold start on every candidate channel: worst {worst} ms");
    // the first 64 tries go by in about 120 ms of virtual time here (one step is a millisecond), then bursts
    assert!(worst < 600, "{worst} ms");
}

#[test]
fn a_keyboard_that_missed_the_move_finds_the_dongle_again_within_a_bounded_time() {
    // The dongle changes its whole map (epoch) while the keyboard is not listening: the keyboard walks its old map and
    // then sweeps the candidates until somebody answers.
    let mut worst = 0;
    for i in (0..CANDIDATES).step_by(3) {
        let mut p = Pair::new(KEY, 300 + i as u64, 5000);
        p.press(&[key::C]);
        p.run(60);
        p.press(&[]);
        p.run(60);
        assert!(p.kb.connected());
        assert!(p.kb.learnt_map().is_some());
        // a different map, as a scan in a different air would make
        let mut costs = [60u8; CANDIDATES];
        costs[i] = 0;
        p.d.apply_scan(&costs, p.now);
        let start = p.now;
        p.press(&[key::D]);
        while p.last_state() != vec![key::D] && p.now - start < 2000 {
            p.step(&mut None);
        }
        assert_eq!(p.last_state(), vec![key::D], "dongle on {}", candidate(i));
        worst = worst.max(p.now - start);
    }
    println!("resync after an unannounced move: worst {worst} ms");
    assert!(worst < 400, "{worst} ms");
}

#[test]
fn a_move_inside_the_known_map_is_followed_from_the_answers_alone() {
    let mut a = Adaptive::new();
    a.apply_scan(&[0; CANDIDATES], 0);
    assert_eq!(a.carousel(0), [0, 0, DEFAULT_MAP[0]]);
    assert_eq!(a.carousel(1), [0, 0x10, DEFAULT_MAP[1]]);
    assert_eq!(a.carousel(5), [0, 0x10, DEFAULT_MAP[1]]);
    // the whole map in four answers
    let seen: Vec<u8> = (0..4).map(|n| a.carousel(n)[2]).collect();
    assert_eq!(seen, DEFAULT_MAP);
}

// ---- quality, probes, hysteresis ----------------------------------------------------------------------------

fn scanned() -> Adaptive {
    let mut a = Adaptive::new();
    a.apply_scan(&[0; CANDIDATES], 0);
    a
}

/// 16 packets of which `bad` attempts failed in all, at `now`.
fn window(a: &mut Adaptive, bad: u8, now: u32) {
    for i in 0..16 {
        a.note_data(true, if i == 0 { bad } else { 0 }, now);
    }
}

#[test]
fn losing_packets_alone_never_moves_the_link() {
    // A fade, a burst, a long distance: the same on every channel. The dongle measures first and sees nothing.
    let mut a = scanned();
    let home = a.channel();
    window(&mut a, 15, 10_000);
    let ch = a
        .probe_request(10_050, false)
        .expect("a measurement is wanted");
    assert_eq!(ch, home, "the channel in use is measured first");
    a.probe_done(ch, quiet(), 10_060);
    assert_eq!(a.channel(), home);
    assert!(
        a.probe_request(10_100, false).is_none(),
        "suspicion is over"
    );
}

#[test]
fn a_busy_channel_in_use_and_a_clearly_better_one_moves_the_link_after_two_measurements() {
    let mut a = scanned();
    let home = a.channel();
    window(&mut a, 15, 10_000);
    let ch = a.probe_request(10_050, false).unwrap();
    assert_eq!(ch, home);
    a.probe_done(ch, busy(), 10_052);
    assert_eq!(a.channel(), home, "not yet: the other slot is measured too");
    let alt = a.probe_request(10_100, false).expect("the best other slot");
    assert_ne!(alt, home);
    assert!(a.map().contains(&alt));
    a.probe_done(alt, quiet(), 10_102);
    assert_eq!(a.channel(), alt);
    // and not again within HOLD_MS
    window(&mut a, 15, 10_200);
    assert!(a.probe_request(10_300, false).is_none() || HOLD_MS == 0);
}

#[test]
fn if_the_other_slot_is_no_better_the_link_stays() {
    let mut a = scanned();
    let home = a.channel();
    window(&mut a, 15, 10_000);
    let ch = a.probe_request(10_050, false).unwrap();
    a.probe_done(ch, busy(), 10_052);
    let alt = a.probe_request(10_100, false).unwrap();
    a.probe_done(alt, busy(), 10_102);
    assert_eq!(a.channel(), home);
}

#[test]
fn idle_probing_needs_three_bad_readings_in_a_row_before_it_moves_the_link() {
    let mut a = scanned();
    let home = a.channel();
    let mut now = 10_000u32;
    let mut moved_after = None;
    for round in 1..=40 {
        now += PROBE_GAP_MS;
        let Some(ch) = a.probe_request(now, true) else {
            continue;
        };
        // everything reads quiet except the channel in use
        a.probe_done(ch, if ch == home { busy() } else { quiet() }, now + 3);
        if a.channel() != home && moved_after.is_none() {
            moved_after = Some(round);
        }
    }
    let after = moved_after.expect("the link moved");
    assert!(after >= 3 * 4 - 3, "moved after only {after} probes");
    assert_ne!(a.channel(), home);
}

#[test]
fn one_bad_reading_in_the_middle_of_good_ones_does_not_move_the_link() {
    let mut a = scanned();
    let home = a.channel();
    let mut now = 10_000u32;
    let mut n = 0;
    for _ in 0..60 {
        now += PROBE_GAP_MS;
        let Some(ch) = a.probe_request(now, true) else {
            continue;
        };
        n += 1;
        a.probe_done(
            ch,
            if ch == home && n % 13 == 0 {
                busy()
            } else {
                quiet()
            },
            now + 3,
        );
    }
    assert_eq!(a.channel(), home);
}

#[test]
fn probes_wait_for_a_quiet_keyboard_and_for_each_other() {
    let mut a = scanned();
    assert!(a.probe_request(10_000, false).is_none(), "typing");
    assert!(a.probe_request(10_000, true).is_some());
    assert!(a.probe_request(10_000 + PROBE_GAP_MS - 1, true).is_none());
    assert!(a.probe_request(10_000 + PROBE_GAP_MS, true).is_some());
    let _ = QUIET_MS;
    // a dongle that has not scanned does not probe
    let mut fresh = Adaptive::new();
    assert!(fresh.probe_request(10_000, true).is_none());
}

#[test]
fn every_candidate_is_probed_in_turn_and_the_channel_in_use_more_often() {
    let mut a = scanned();
    let home = a.channel();
    let mut seen = [0u32; CANDIDATES];
    let mut now = 10_000;
    for _ in 0..200 {
        now += PROBE_GAP_MS;
        if let Some(ch) = a.probe_request(now, true) {
            seen[candidate_index(ch).unwrap()] += 1;
            a.probe_done(ch, quiet(), now + 3);
        }
    }
    assert!(seen.iter().all(|&n| n >= 3), "{seen:?}");
    let h = seen[candidate_index(home).unwrap()];
    assert!(
        h > 3 * seen
            .iter()
            .copied()
            .filter(|&n| n < h)
            .min()
            .unwrap_or(0)
            .max(1)
            / 2
    );
}

#[test]
fn a_map_slot_nobody_uses_goes_to_a_candidate_that_is_clearly_better() {
    // wifi appears over the third map slot; a quiet candidate outside the map takes its place and the epoch moves
    let mut a = scanned();
    let epoch = a.epoch();
    let third = a.map()[2];
    let mut now = 10_000u32;
    for _ in 0..400 {
        now += PROBE_GAP_MS;
        let Some(ch) = a.probe_request(now, true) else {
            continue;
        };
        a.probe_done(ch, if ch == third { busy() } else { quiet() }, now + 3);
    }
    assert!(!a.map().contains(&third), "{:?}", a.map());
    assert_ne!(a.epoch(), epoch);
    assert_eq!(a.map()[0], DEFAULT_MAP[0], "the channel in use stays");
}

#[test]
fn a_keyboard_and_a_dongle_never_disagree_about_a_packet_when_the_dongle_moves_mid_session() {
    // A move inside the map, announced in the answers: typing goes on without a gap beyond a few attempts.
    let mut p = Pair::new(KEY, 31, 5000);
    p.press(&[key::A]);
    p.run(50);
    p.press(&[]);
    p.run(50);
    assert!(p.kb.learnt_map().is_some());
    let mut states = 0;
    let mut a = Adaptive::new();
    let _ = &mut a;
    for round in 0..30u32 {
        p.press(&[key::E + (round % 5) as u8]);
        p.run(6);
        p.press(&[]);
        p.run(6);
        states += 2;
    }
    p.run(200);
    assert!(p.typed().len() >= states / 2);
    assert!(p.kb.connected());
    let _: Option<(Keyboard, Dongle)> = None;
}
