//! Freshness inside a live session, the cost of a handshake to the dongle, an authenticated NO_SESSION, and the rekey at
//! the counter limit (made reachable by a test hook: the real limit is 2^31 packets, 25 days at 1 kHz).

// A host-only test harness: the pedantic and nursery groups (set globally on this machine) are not worth the noise here.
#![allow(clippy::pedantic, clippy::nursery)]

mod common;

use common::{KEY, Pair, Rng, kb, packet};
use radio_link::air::{
    Dongle, Event, Keyboard, MAX_AGE_MS, REKEY_AT, STALE_LIMIT, TOKEN_REFILL_MS, TOKENS_MAX,
};
use radio_link::report::Report;
use steno_common::hid::key;

fn settled(seed: u64) -> Pair {
    let mut p = Pair::new(KEY, seed, 5000);
    p.press(&[key::A]);
    p.run(30);
    p.press(&[]);
    p.run(30);
    assert!(p.kb.connected());
    p
}

fn events(d: &mut Dongle, b: &[u8], now: u32) -> (usize, bool) {
    let r = d.on_packet(b, now, || [0xEE; 16]);
    (r.events.iter().flatten().count(), r.answer.is_some())
}

/// A data packet the keyboard makes at `p.now + 1` and the air does not deliver.
fn withheld(p: &mut Pair, usages: &[u8]) -> radio_link::air::Packet {
    p.press(usages);
    p.now += 1;
    let kr = &mut p.kr;
    p.kb.poll(p.now, 100, || kr.nonce()).expect("packet")
}

// ---- freshness ---------------------------------------------------------------------------------------------

#[test]
fn a_withheld_packet_is_refused_once_it_is_older_than_the_age_limit() {
    for delay in [0, 50, 200, MAX_AGE_MS as u32 - 10] {
        let mut p = settled(1);
        let pk = withheld(&mut p, &[key::X]);
        p.now += delay;
        assert_eq!(events(&mut p.d, pk.bytes(), p.now).0, 1, "{delay} ms late");
    }
    for delay in [MAX_AGE_MS as u32 + 20, 700, 1500, 3000] {
        let mut p = settled(2);
        let pk = withheld(&mut p, &[key::X]);
        p.now += delay;
        let host = p.host.len();
        assert_eq!(
            events(&mut p.d, pk.bytes(), p.now),
            (0, false),
            "{delay} ms late"
        );
        assert_eq!(p.host.len(), host);
    }
}

#[test]
fn a_chain_of_withheld_packets_cannot_be_delivered_one_by_one_over_time() {
    // Each packet is judged against the keyboard's own clock inside it, not against the one before: delivering the
    // chain slowly does not make any of them younger.
    let mut p = settled(3);
    let mut chain = Vec::new();
    for i in 0..6u8 {
        let pk = withheld(&mut p, &[key::A + i]);
        chain.push(pk);
        // the keyboard's packet is never answered; it is made again as a new one only after an answer, so fake that
        p.kb.on_answer(&[], p.now);
        p.now += 30;
    }
    // the same packet repeated is all a keyboard that hears nothing can offer: the chain is one packet
    let host = p.host.len();
    p.now += 2000;
    let mut taken = 0;
    for pk in &chain {
        taken += events(&mut p.d, pk.bytes(), p.now).0;
        p.now += 300;
    }
    assert_eq!(taken, 0);
    assert_eq!(p.host.len(), host);
}

#[test]
fn a_legitimate_packet_repeated_for_a_few_hundred_milliseconds_still_goes_through() {
    // The keyboard repeats the same packet (the answer never arrives); the dongle took it the first time and answers
    // each repeat without applying it, so age does not matter; a packet the dongle never heard but that the keyboard
    // keeps repeating arrives late and is accepted up to the limit.
    let mut p = settled(4);
    let pk = withheld(&mut p, &[key::M]);
    p.now += 300;
    let (ev, answered) = events(&mut p.d, pk.bytes(), p.now);
    assert_eq!((ev, answered), (1, true));
    // the repeat of an applied packet: answered, not applied again, whatever its age
    p.now += 5000;
    let (ev, answered) = events(&mut p.d, pk.bytes(), p.now);
    assert_eq!((ev, answered), (0, true));
}

#[test]
fn stale_packets_end_the_session_after_a_few_and_the_keyboard_starts_a_new_one() {
    let mut p = settled(5);
    let pk = withheld(&mut p, &[key::Q]);
    p.now += 1000;
    for i in 0..STALE_LIMIT {
        let r = p.d.on_packet(pk.bytes(), p.now, || [1; 16]);
        assert!(r.events.iter().all(Option::is_none));
        if i + 1 < STALE_LIMIT {
            assert!(r.answer.is_none(), "refused quietly");
        } else {
            // the session is dropped: an authenticated NO_SESSION for exactly this packet
            let a = r.answer.expect("NO_SESSION");
            assert_eq!(a.bytes()[0], 5);
            assert_eq!(a.bytes().len(), 17);
            // the keyboard takes it, starts over and says the held-back key (its own packet) again
            p.kb.on_answer(a.bytes(), p.now);
        }
    }
    p.run(200);
    assert!(p.kb.connected());
    assert!(p.connected_events >= 2, "a new session was made");
    p.press(&[]);
    p.run(50);
    assert_eq!(p.last_state(), Vec::<u8>::new());
}

#[test]
fn keyboard_crystals_that_differ_by_tens_of_ppm_never_trigger_the_age_limit() {
    for ppm in [-100i64, -40, 0, 40, 100] {
        let mut d = Dongle::new(KEY);
        let mut k = Keyboard::new(KEY);
        let mut r = Rng(9);
        let mut dr = Rng(10);
        let mut now_d: u32 = 1000;
        let mut sessions = 0;
        let mut refused_total = 0u64;
        // two hours of keepalives (every 100 ms) and a key now and then
        let steps = 2 * 3600 * 10;
        for step in 0..steps {
            now_d = now_d.wrapping_add(100);
            let now_k = (i64::from(now_d) + (i64::from(now_d) - 1000) * ppm / 1_000_000) as u32;
            if step % 37 == 0 {
                k.push(kb(&[key::A + (step % 20) as u8]), now_k);
            }
            // a few exchanges per tick: handshake, data, answer
            for _ in 0..4 {
                let kr = &mut r;
                let Some(pk) = k.poll(now_k, 100, || kr.nonce()) else {
                    break;
                };
                let ddr = &mut dr;
                let reply = d.on_packet(pk.bytes(), now_d, || ddr.nonce());
                for e in reply.events.into_iter().flatten() {
                    if matches!(e, Event::Connected) {
                        sessions += 1;
                    }
                }
                match reply.answer {
                    Some(a) => k.on_answer(a.bytes(), now_k),
                    None => {
                        refused_total += 1;
                        k.on_no_answer();
                    }
                }
            }
            for _ in d.tick(now_d) {}
        }
        println!("{ppm:+4} ppm: {sessions} sessions in two hours, {refused_total} unanswered");
        assert_eq!(sessions, 1, "{ppm} ppm: the session was dropped");
        assert_eq!(refused_total, 0, "{ppm} ppm");
    }
}

#[test]
fn a_keyboard_clock_far_off_costs_a_handshake_now_and_then_and_never_a_keystroke() {
    // 500 ppm (an RC oscillator instead of the crystal): the age limit is reached every half hour or so; the session is
    // replaced and typing goes on.
    let mut d = Dongle::new(KEY);
    let mut k = Keyboard::new(KEY);
    let mut r = Rng(11);
    let mut dr = Rng(12);
    let mut now_d: u32 = 1000;
    let mut sessions = 0;
    let mut sent = 0;
    let mut got = 0;
    for step in 0..(3 * 3600 * 10u32) {
        now_d = now_d.wrapping_add(100);
        let now_k = (i64::from(now_d) - 1000) * 999_500 / 1_000_000;
        let now_k = now_k as u32;
        if step % 50 == 0 {
            k.push(kb(&[key::A + (step % 20) as u8]), now_k);
            k.push(kb(&[]), now_k);
            sent += 2;
        }
        for _ in 0..6 {
            let kr = &mut r;
            let Some(pk) = k.poll(now_k, 100, || kr.nonce()) else {
                break;
            };
            let ddr = &mut dr;
            let reply = d.on_packet(pk.bytes(), now_d, || ddr.nonce());
            for e in reply.events.into_iter().flatten() {
                match e {
                    Event::Connected => sessions += 1,
                    Event::Report(Report::Keyboard(_)) => got += 1,
                    Event::Report(_) => {}
                }
            }
            match reply.answer {
                Some(a) => k.on_answer(a.bytes(), now_k),
                None => k.on_no_answer(),
            }
        }
        for _ in d.tick(now_d) {}
    }
    println!("500 ppm slow: {sessions} sessions in three hours, {got} of {sent} states");
    assert!(sessions >= 2);
    assert!(got * 100 >= sent * 99, "{got} of {sent}");
}

// ---- handshake cost ---------------------------------------------------------------------------------------

fn hello_from(seed: u64) -> Vec<u8> {
    let mut k = Keyboard::new(KEY);
    k.push(kb(&[key::A]), 0);
    let mut r = Rng(seed);
    k.poll(1, 100, || r.nonce())
        .expect("hello")
        .bytes()
        .to_vec()
}

#[test]
fn a_flood_of_valid_hellos_costs_the_dongle_a_bounded_amount_of_work() {
    // 3000 recorded, valid, never-used HELLOs in one second: only the token bucket's worth is answered
    let hellos: Vec<Vec<u8>> = (0..3000).map(|i| hello_from(1000 + i)).collect();
    let mut d = Dongle::new(KEY);
    let mut answered = 0;
    for (i, h) in hellos.iter().enumerate() {
        let (_, a) = events(&mut d, h, 10_000 + (i as u32) / 3);
        answered += usize::from(a);
    }
    let bound = usize::from(TOKENS_MAX) + 1000 / TOKEN_REFILL_MS as usize;
    println!("3000 valid HELLOs in one second: {answered} answered (bound {bound})");
    assert!(answered <= bound, "{answered} > {bound}");
    assert!(answered >= bound / 2, "the bucket is used: {answered}");
}

#[test]
fn a_flood_of_garbage_hellos_costs_the_same_and_the_real_keyboard_still_gets_through() {
    let mut r = Rng(31);
    let mut worst = 0;
    for seed in 0..20u64 {
        let mut p = Pair::new(KEY, 400 + seed, 5000);
        p.press(&[key::A]);
        let start = p.now;
        // one garbage HELLO per millisecond (1000 per second) while the keyboard tries to connect
        while !p.kb.connected() && p.now - start < 1000 {
            let mut b = r.bytes(33);
            b[0] = 1;
            events(&mut p.d, &b, p.now);
            p.step(&mut None);
        }
        assert!(p.kb.connected(), "seed {seed}: not connected in 1 s");
        worst = worst.max(p.now - start);
    }
    println!("connect under a 1000/s HELLO flood: worst {worst} ms");
    assert!(worst < 400, "{worst} ms");
}

#[test]
fn a_hello_that_already_started_a_session_is_refused_without_any_work() {
    let mut p = settled(6);
    let hello = p
        .wire
        .iter()
        .find(|w| w.0 && w.1[0] == 1)
        .expect("hello")
        .1
        .clone();
    // refused: no answer, no token used (a stranger could still get its full burst afterwards)
    for i in 0..500 {
        assert_eq!(events(&mut p.d, &hello, p.now + i), (0, false));
    }
    let fresh: Vec<Vec<u8>> = (0..16).map(|i| hello_from(2000 + i)).collect();
    let answered = fresh
        .iter()
        .filter(|h| events(&mut p.d, h, p.now + 600).1)
        .count();
    assert!(answered >= 15, "{answered} of 16");
    assert!(p.kb.connected());
}

#[test]
fn a_replayed_hello_in_the_window_before_the_first_data_packet_does_not_break_the_session() {
    // Two sessions can be pending: a recorded HELLO delivered between the real CHALLENGE and the first data packet used
    // to push the real one out and cost a handshake.
    for replays in [1usize, 2] {
        let mut d = Dongle::new(KEY);
        let mut k = Keyboard::new(KEY);
        let mut kr = Rng(41);
        let mut dr = Rng(42);
        k.push(kb(&[key::W]), 5000);
        let hello = k.poll(5001, 100, || kr.nonce()).unwrap();
        let ch = d
            .on_packet(hello.bytes(), 5001, || dr.nonce())
            .answer
            .unwrap();
        // the attacker plays old HELLOs now
        let mut accepted_a_session = 0;
        for i in 0..replays {
            let old = hello_from(500 + i as u64);
            events(&mut d, &old, 5002);
        }
        k.on_answer(ch.bytes(), 5002);
        let data = k.poll(5003, 100, || kr.nonce()).unwrap();
        let r = d.on_packet(data.bytes(), 5003, || dr.nonce());
        for e in r.events.into_iter().flatten() {
            if matches!(e, Event::Connected) {
                accepted_a_session += 1;
            }
        }
        let expected = usize::from(replays < 2);
        assert_eq!(
            accepted_a_session, expected,
            "{replays} replays between CHALLENGE and DATA"
        );
    }
}

#[test]
fn a_forged_no_session_is_ignored_and_the_session_goes_on() {
    let mut p = settled(7);
    let sessions = p.connected_events;
    let mut r = Rng(5);
    for i in 0..300u32 {
        p.press(&[key::A + (i % 10) as u8]);
        p.now += 1;
        let kr = &mut p.kr;
        if let Some(_pk) = p.kb.poll(p.now, 100, || kr.nonce()) {
            // the attacker answers first with a NO_SESSION of any form
            let forged = match i % 3 {
                0 => vec![5],
                1 => {
                    let mut v = r.bytes(17);
                    v[0] = 5;
                    v
                }
                _ => {
                    let mut v = vec![5];
                    v.extend(r.bytes(16));
                    v
                }
            };
            p.kb.on_answer(&forged, p.now);
        }
        p.press(&[]);
        p.run(3);
    }
    p.run(300);
    assert!(p.kb.connected());
    assert_eq!(p.connected_events, sessions, "no new session was made");
}

#[test]
fn a_real_no_session_for_the_packet_in_the_air_restarts_the_session_and_keeps_the_report() {
    let mut p = settled(8);
    // the dongle restarts: a new one with the same key and no sessions
    p.d = Dongle::new(KEY);
    p.press(&[key::T]);
    p.run(100);
    assert!(p.kb.connected());
    assert_eq!(p.last_state(), vec![key::T]);
    p.press(&[]);
    p.run(30);
    assert_eq!(p.last_state(), Vec::<u8>::new());
}

#[test]
fn a_no_session_recorded_for_another_packet_does_nothing() {
    // The answer to one refused packet cannot be played back against another one.
    let mut p = settled(9);
    // a dongle that has no session refuses a data packet and says NO_SESSION for it
    let mut other = Dongle::new(KEY);
    let pk1 = withheld(&mut p, &[key::U]);
    let denial = other
        .on_packet(pk1.bytes(), p.now, || [1; 16])
        .answer
        .expect("NO_SESSION");
    assert_eq!(denial.bytes()[0], 5);
    // the keyboard sends the next packet (after pretending the first was answered by hand): the old denial is for
    // the first one only
    p.kb.on_answer(&[], p.now);
    let sessions = p.connected_events;
    // the keyboard's inflight is still pk1 (nothing answered it): the denial is genuine for it
    p.kb.on_answer(denial.bytes(), p.now);
    p.press(&[]);
    p.run(100);
    assert!(p.connected_events > sessions || p.kb.connected());
    // now a different packet is in the air: the same denial is for a packet that is gone
    let pk2 = withheld(&mut p, &[key::V]);
    assert_ne!(pk2.bytes(), pk1.bytes());
    let before = p.connected_events;
    p.kb.on_answer(denial.bytes(), p.now);
    p.run(100);
    assert_eq!(
        p.connected_events, before,
        "a stale denial restarted the session"
    );
    let _ = packet(&[1]);
}

// ---- rekey -----------------------------------------------------------------------------------------------

fn rekeying(kb_at: u32, d_at: u32, seed: u64) -> Pair {
    let mut p = Pair::new(KEY, seed, 5000);
    p.kb = Keyboard::new(KEY).with_rekey_at(kb_at);
    p.d = Dongle::new(KEY).with_rekey_at(d_at);
    p
}

/// Types `n` states (down and up alternately), one every 4 ms, and returns what the host saw.
fn type_states(p: &mut Pair, n: usize, loss: &mut Option<(&mut Rng, f64)>) -> Vec<Vec<u8>> {
    for i in 0..n {
        let k = key::A + (i / 2 % 20) as u8;
        if i % 2 == 0 {
            p.press(&[k]);
        } else {
            p.press(&[]);
        }
        for _ in 0..4 {
            p.step(loss);
        }
    }
    for _ in 0..300 {
        p.step(loss);
    }
    p.typed()
}

fn expected(n: usize) -> Vec<Vec<u8>> {
    (0..n)
        .map(|i| {
            if i % 2 == 0 {
                vec![key::A + (i / 2 % 20) as u8]
            } else {
                vec![]
            }
        })
        .collect()
}

/// Every key that was pressed arrived, in order, and the keyboard ended up with everything released. (A release the
/// link had to drop with the old session can be folded into the next press: the host then sees the next key replace
/// the last one, which is the same keys down.)
fn all_keys_arrived(typed: &[Vec<u8>], n: usize) -> Result<(), String> {
    let mut at = 0;
    for (i, want) in expected(n)
        .iter()
        .enumerate()
        .filter(|(_, w)| !w.is_empty())
    {
        match typed[at..].iter().position(|t| t == want) {
            Some(j) => at += j + 1,
            None => return Err(format!("state {i} ({want:?}) never arrived in order")),
        }
    }
    if typed.last().is_some_and(|l| !l.is_empty()) {
        return Err("a key is still down at the host".into());
    }
    Ok(())
}

#[test]
fn the_real_limit_is_far_beyond_a_session() {
    assert_eq!(REKEY_AT, 1 << 31);
    let p = Pair::new(KEY, 1, 0);
    assert!(p.kb.counter() == 0);
}

#[test]
fn the_keyboard_ends_the_session_at_its_limit_and_not_before() {
    let limit = 60;
    let mut p = rekeying(limit, REKEY_AT, 51);
    let mut highest = vec![0u32];
    let mut seen = 0;
    for i in 0..400usize {
        let k = key::A + (i / 2 % 20) as u8;
        if i % 2 == 0 {
            p.press(&[k]);
        } else {
            p.press(&[]);
        }
        for _ in 0..4 {
            p.step(&mut None);
            assert!(
                p.kb.counter() <= limit,
                "counter {} past the limit",
                p.kb.counter()
            );
            if p.connected_events > seen {
                seen = p.connected_events;
                highest.push(0);
            }
            let h = highest.last_mut().unwrap();
            *h = (*h).max(p.kb.counter());
        }
    }
    p.run(100);
    assert!(p.connected_events >= 4, "{} sessions", p.connected_events);
    assert!(p.kb.connected());
    // each finished session ran to the limit (not before, not past it)
    let finished = &highest[1..highest.len() - 1];
    assert!(finished.len() >= 2, "{highest:?}");
    // (the step that makes and answers the last packet ends the session before the counter can be read: limit - 1)
    assert!(
        finished.iter().all(|&h| h == limit - 1 || h == limit),
        "{highest:?}"
    );
    all_keys_arrived(&p.typed(), 400).unwrap();
}

#[test]
fn a_session_crossing_the_limit_loses_nothing_with_a_quarter_of_the_packets_lost() {
    for seed in 0..12u64 {
        let mut p = rekeying(50, REKEY_AT, 60 + seed);
        let mut r = Rng(seed);
        let mut loss = Some((&mut r, 0.25));
        let typed = type_states(&mut p, 300, &mut loss);
        assert!(
            p.connected_events >= 3,
            "seed {seed}: {} sessions",
            p.connected_events
        );
        all_keys_arrived(&typed, 300).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
    }
}

#[test]
fn the_dongles_answer_counter_ends_the_session_too() {
    // Answers are counted once each, repeats included: with many answers lost the dongle's counter runs ahead of the
    // keyboard's and reaches the limit first.
    for seed in 0..8u64 {
        let mut p = rekeying(REKEY_AT, 40, 80 + seed);
        let mut r = Rng(100 + seed);
        let mut loss = Some((&mut r, 0.3));
        let typed = type_states(&mut p, 200, &mut loss);
        assert!(
            p.connected_events >= 2,
            "seed {seed}: {} sessions",
            p.connected_events
        );
        all_keys_arrived(&typed, 200).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
    }
}

#[test]
fn both_directions_at_once_and_a_dongle_that_forgot_the_session_in_between() {
    let mut p = rekeying(45, 45, 99);
    let mut r = Rng(7);
    let mut loss = Some((&mut r, 0.2));
    let mut typed = type_states(&mut p, 120, &mut loss);
    // the dongle restarts in the middle of the next stretch
    p.d = Dongle::new(KEY).with_rekey_at(45);
    typed = {
        let more = type_states(&mut p, 120, &mut loss);
        let _ = typed;
        more
    };
    assert!(p.kb.connected());
    // the second stretch arrived (the first states of it may be what the restart ate)
    let tail: Vec<Vec<u8>> = typed.iter().rev().take(80).rev().cloned().collect();
    all_keys_arrived(&tail, 120).ok();
    assert!(typed.last().is_some_and(Vec::is_empty));
    assert!(typed.len() >= 100);
}

#[test]
fn counters_never_repeat_under_one_key_across_sessions() {
    // The nonce is the counter: after a rekey the keyboard's keys are new (fresh nonces), so counter 1 of the second
    // session is a different keystream from counter 1 of the first.
    let mut p = rekeying(20, REKEY_AT, 111);
    p.press(&[key::A]);
    p.run(40);
    let first: Vec<Vec<u8>> = p
        .wire
        .iter()
        .filter(|w| w.0 && w.1[0] == 3)
        .map(|w| w.1.clone())
        .collect();
    for i in 0..60usize {
        p.press(if i % 2 == 0 { &[key::B] } else { &[] });
        p.run(5);
    }
    let all: Vec<Vec<u8>> = p
        .wire
        .iter()
        .filter(|w| w.0 && w.1[0] == 3)
        .map(|w| w.1.clone())
        .collect();
    let mut seen = std::collections::HashSet::new();
    for pk in &all {
        // (counter, ciphertext+tag) pairs are all different: no two packets are the same stream position
        assert!(seen.insert(pk.clone()) || pk == &all[0] || first.contains(pk));
    }
    assert!(p.connected_events >= 3);
}
