//! The 2.4 GHz link end to end, and the attacks it has to refuse.

#![allow(clippy::cast_possible_truncation)]

use radio_link::air::{
    CHANNELS, Dongle, Event, KEEPALIVE_HELD_MS, Keyboard, Packet, RELEASE_AFTER_MS, fingerprint,
    radio_address,
};
use radio_link::report::Report;
use steno_common::hid::{NkroReport, key};

const KEY: [u8; 32] = [7; 32];

/// Deterministic "random" nonces.
struct Rng(u8);

impl Rng {
    const fn next(&mut self) -> [u8; 16] {
        self.0 += 1;
        [self.0; 16]
    }
}

struct Air {
    kb: Keyboard,
    dongle: Dongle,
    kb_rng: Rng,
    d_rng: Rng,
    now: u32,
    host: Vec<Report>,
    sent: Vec<Packet>,
    answers: Vec<Packet>,
}

impl Air {
    fn new() -> Self {
        Self {
            kb: Keyboard::new(KEY),
            dongle: Dongle::new(KEY),
            kb_rng: Rng(0),
            d_rng: Rng(100),
            now: 1000,
            host: Vec::new(),
            sent: Vec::new(),
            answers: Vec::new(),
        }
    }

    /// One exchange; `lose` drops the packet (0), the answer (1) or nothing.
    fn step(&mut self, lose: Option<u8>) {
        self.now += 1;
        let rng = &mut self.kb_rng;
        let Some(p) = self.kb.poll(self.now, 100, || rng.next()) else {
            return;
        };
        self.sent.push(p);
        if lose == Some(0) || self.kb.channel() != self.dongle.channel() {
            self.kb.on_no_answer();
            return;
        }
        let rng = &mut self.d_rng;
        let r = self.dongle.on_packet(p.bytes(), self.now, || rng.next());
        for e in r.events.into_iter().flatten() {
            if let Event::Report(r) = e {
                self.host.push(r);
            }
        }
        match r.answer {
            Some(a) if lose != Some(1) => {
                self.answers.push(a);
                self.kb.on_answer(a.bytes(), self.now);
            }
            _ => self.kb.on_no_answer(),
        }
    }

    fn run(&mut self, steps: u32) {
        for _ in 0..steps {
            self.step(None);
            let released: Vec<_> = self.dongle.tick(self.now).collect();
            self.host.extend(released);
        }
    }

    fn keys(&mut self, usages: &[u8]) {
        let mut r = NkroReport::default();
        for &u in usages {
            r.set(u);
        }
        self.kb.push(Report::Keyboard(r), self.now);
    }

    fn typed(&self) -> Vec<Vec<u8>> {
        let mut out: Vec<Vec<u8>> = Vec::new();
        for r in &self.host {
            if let Report::Keyboard(k) = r {
                let u: Vec<u8> = k.usages().collect();
                if out.last() != Some(&u) {
                    out.push(u);
                }
            }
        }
        out
    }
}

#[test]
fn types_in_order_and_answers_carry_the_leds() {
    let mut a = Air::new();
    a.dongle.set_leds(2);
    a.keys(&[key::H]);
    a.keys(&[]);
    a.keys(&[key::I]);
    a.keys(&[]);
    a.run(20);
    // what was typed before the session is only milliseconds old: it is delivered too
    assert!(a.kb.connected());
    assert_eq!(a.kb.leds(), 2);
    a.keys(&[key::H]);
    a.keys(&[]);
    a.keys(&[key::I]);
    a.keys(&[]);
    a.run(20);
    let typed = a.typed();
    assert_eq!(
        &typed[typed.len() - 4..],
        &[vec![key::H], vec![], vec![key::I], vec![]]
    );
}

#[test]
fn a_held_key_reaches_the_host_through_the_handshake() {
    let mut a = Air::new();
    a.keys(&[key::A]);
    a.run(10);
    assert_eq!(a.typed(), [vec![key::A]]);
}

#[test]
fn lost_packets_and_answers_are_repeated_and_applied_once() {
    let mut a = Air::new();
    a.keys(&[]);
    a.run(150);
    a.keys(&[key::A]);
    a.step(Some(1)); // applied, answer lost
    let n = a.host.len();
    a.step(None); // the same packet again
    assert_eq!(a.host.len(), n, "applied twice");
    a.keys(&[]);
    a.step(Some(0));
    a.run(10);
    assert_eq!(a.typed().last().unwrap(), &Vec::<u8>::new());
}

#[test]
fn replayed_packets_do_nothing() {
    let mut a = Air::new();
    a.keys(&[key::A]);
    a.run(5);
    a.keys(&[]);
    a.run(200);
    let n = a.host.len();
    let recorded = a.sent.clone();
    for p in &recorded {
        let r = a.dongle.on_packet(p.bytes(), a.now, || [9; 16]);
        assert!(
            r.events.iter().all(Option::is_none),
            "a replayed packet was taken"
        );
    }
    assert_eq!(a.host.len(), n);
    // and the real link still works: a replayed HELLO did not replace the session
    a.keys(&[key::B]);
    a.run(10);
    assert_eq!(a.typed().last().unwrap(), &vec![key::B]);
}

#[test]
fn a_restarted_dongle_does_not_take_recorded_traffic() {
    let mut a = Air::new();
    a.keys(&[key::A]);
    a.run(5);
    let recorded = a.sent.clone();
    let mut fresh = Dongle::new(KEY);
    let mut n = 0;
    for p in &recorded {
        n += 1;
        // its own nonces differ from the recorded session's
        let r = fresh.on_packet(p.bytes(), a.now + n, || [200; 16]);
        assert!(r.events.iter().all(Option::is_none));
    }
    // the keyboard recovers by itself
    a.dongle = Dongle::new(KEY);
    a.keys(&[]);
    a.run(300);
    a.keys(&[key::C]);
    a.run(300);
    assert_eq!(a.typed().last().unwrap(), &vec![key::C]);
}

#[test]
fn strangers_and_tampering_get_nothing() {
    let mut a = Air::new();
    let mut stranger = Keyboard::new([8; 32]);
    stranger.push(Report::Keyboard(NkroReport([1; 29])), 0);
    let hello = stranger.poll(1, 0, || [3; 16]).unwrap();
    let r = a.dongle.on_packet(hello.bytes(), 1, || [4; 16]);
    assert!(r.answer.is_none() && r.events[0].is_none());

    a.keys(&[key::A]);
    a.run(5);
    let n = a.host.len();
    let good = *a.sent.last().unwrap();
    for i in 0..good.bytes().len() {
        for bit in 0..8 {
            let mut bad = good.bytes().to_vec();
            bad[i] ^= 1 << bit;
            let r = a.dongle.on_packet(&bad, a.now, || [5; 16]);
            assert!(r.events.iter().all(Option::is_none), "byte {i} bit {bit}");
        }
    }
    assert_eq!(a.host.len(), n);
    for len in 0..good.bytes().len() {
        let r = a.dongle.on_packet(&good.bytes()[..len], a.now, || [5; 16]);
        assert!(r.events.iter().all(Option::is_none));
    }
}

#[test]
fn nothing_readable_goes_over_the_air_and_lengths_do_not_tell() {
    let mut a = Air::new();
    a.keys(&[]);
    a.run(150);
    a.sent.clear();
    let mut full = NkroReport::default();
    for u in key::A..=key::Z {
        full.set(u);
    }
    a.kb.push(Report::Keyboard(full), a.now);
    a.step(None);
    a.kb.push(
        Report::Consumer(steno_common::hid::ConsumerReport::new(0xE9)),
        a.now,
    );
    a.step(None);
    assert_eq!(a.sent[0].bytes().len(), a.sent[1].bytes().len());
    let plain = &full.0[1..12];
    assert!(!a.sent[0].bytes().windows(plain.len()).any(|w| w == plain));
}

#[test]
fn forged_answers_are_not_believed() {
    let mut a = Air::new();
    a.keys(&[key::A]);
    a.run(5);
    let old = *a.answers.last().unwrap();
    a.keys(&[]);
    let now = a.now + 1;
    let p = a.kb.poll(now, 100, || [1; 16]).unwrap();
    // an old answer, and one made up
    a.kb.on_answer(old.bytes(), now);
    let mut forged = old.bytes().to_vec();
    forged[6] ^= 1;
    a.kb.on_answer(&forged, now);
    assert_eq!(
        a.kb.poll(now + 1, 100, || [1; 16]),
        Some(p),
        "the packet is still waiting"
    );
}

#[test]
fn silence_releases_everything_and_a_held_key_is_kept_alive() {
    let mut a = Air::new();
    a.keys(&[key::W]);
    a.run(10);
    // held for a second: keepalives keep it down
    a.run(1000);
    assert_eq!(a.typed(), [vec![key::W]]);
    assert!(a.sent.len() >= 1000 / KEEPALIVE_HELD_MS as usize);
    // the keyboard disappears
    for _ in 0..RELEASE_AFTER_MS + 5 {
        a.now += 1;
        let released: Vec<_> = a.dongle.tick(a.now).collect();
        a.host.extend(released);
    }
    assert_eq!(a.typed(), [vec![key::W], vec![]]);
}

#[test]
fn the_two_find_each_other_from_any_channels() {
    for kb_start in 0..CHANNELS.len() {
        for d_start in 0..CHANNELS.len() {
            let mut a = Air::new();
            for _ in 0..kb_start * 2 {
                a.kb.on_no_answer();
            }
            for _ in 0..d_start {
                a.now += 300;
                let _ = a.dongle.tick(a.now);
            }
            a.keys(&[key::Q]);
            a.run(100);
            assert_eq!(
                a.typed(),
                [vec![key::Q]],
                "keyboard {kb_start}, dongle {d_start}"
            );
        }
    }
}

#[test]
fn key_names_differ() {
    assert_ne!(fingerprint(&KEY), fingerprint(&[8; 32]));
    assert_ne!(radio_address(&KEY), radio_address(&[8; 32]));
}

/// Runs `ms` milliseconds in which the dongle hears the keyboard and none of its answers arrive.
fn deaf_keyboard(a: &mut Air, ms: u32) {
    for _ in 0..ms {
        a.step(Some(1));
        a.kb.expire(a.now);
        let released: Vec<_> = a.dongle.tick(a.now).collect();
        a.host.extend(released);
    }
}

#[test]
fn a_release_the_keyboard_cannot_get_through_does_not_leave_the_key_down() {
    let mut a = Air::new();
    a.keys(&[key::W]);
    a.run(30);
    deaf_keyboard(&mut a, 2);
    a.keys(&[]);
    // long enough for the keyboard to give up on its packet and go back to HELLO
    deaf_keyboard(&mut a, 1000);
    assert!(a.sent.iter().any(|p| p.bytes()[0] == 1 && p != &a.sent[0]));
    assert_eq!(a.typed().last().unwrap(), &Vec::<u8>::new());
}

#[test]
fn replayed_data_or_hello_does_not_keep_a_key_down() {
    for kind in [3u8, 1] {
        let mut a = Air::new();
        a.keys(&[key::W]);
        a.run(30);
        let p = *a.sent.iter().rfind(|p| p.bytes()[0] == kind).unwrap();
        for _ in 0..RELEASE_AFTER_MS * 3 {
            a.now += 1;
            a.dongle.on_packet(p.bytes(), a.now, || [9; 16]);
            let released: Vec<_> = a.dongle.tick(a.now).collect();
            a.host.extend(released);
        }
        assert_eq!(a.typed(), [vec![key::W], vec![]], "replaying kind {kind}");
    }
}

#[test]
fn a_tap_with_no_session_reaches_the_host() {
    let mut a = Air::new();
    a.keys(&[key::A]);
    a.keys(&[]);
    a.run(50);
    assert_eq!(a.typed(), [vec![key::A], vec![]]);
}

#[test]
fn a_button_release_in_flight_when_the_dongle_forgets_the_session_is_said_again() {
    use steno_common::gamepad::GamepadReport;
    let down = GamepadReport {
        buttons: 1,
        ..GamepadReport::ZERO
    };
    let mut a = Air::new();
    a.kb.push(Report::Gamepad(down), a.now);
    a.run(30);
    // the dongle restarts: the keyboard's held button must be said to the new session
    a.dongle = Dongle::new(KEY);
    a.host.clear();
    a.run(400);
    a.kb.push(Report::Keyboard(NkroReport::default()), a.now);
    assert!(a.host.contains(&Report::Gamepad(down)), "{:?}", a.host);
}

/// An exchange takes about 2 ms; the radio module calls `poll` every millisecond.
fn absent(kb: &mut Keyboard, from: u32, until: u32, held: bool) -> u32 {
    let (mut now, mut sent) = (from, 0);
    while now < until {
        if held && now % 50 == 0 {
            let mut r = NkroReport::default();
            r.set(key::W);
            kb.push(Report::Keyboard(r), now);
        }
        if kb.poll(now, 100, || [now as u8; 16]).is_some() {
            sent += 1;
            now += 2;
            kb.on_no_answer();
        } else {
            now += 1;
        }
        kb.expire(now);
    }
    sent
}

#[test]
fn an_absent_dongle_costs_little_air_time() {
    for held in [false, true] {
        let mut kb = Keyboard::new(KEY);
        absent(&mut kb, 1000, 11_000, held);
        // 10 s later: under 2 % of the time on air (2 ms a packet)
        let sent = absent(&mut kb, 11_000, 21_000, held);
        assert!(sent <= 100, "held {held}: {sent} packets in 10 s");
        assert!(sent > 0);
    }
}

#[test]
fn a_dongle_that_comes_back_is_found_at_once_on_a_keypress() {
    let mut a = Air::new();
    absent(&mut a.kb, 1000, 60_000, false);
    a.now = 60_000;
    a.keys(&[key::A]);
    a.keys(&[]);
    a.run(100);
    assert_eq!(a.typed(), [vec![key::A], vec![]]);
}

#[test]
fn a_dongle_that_comes_back_is_found_without_a_keypress() {
    let mut a = Air::new();
    absent(&mut a.kb, 1000, 60_000, false);
    a.now = 60_000;
    for _ in 0..5000 {
        a.run(1);
    }
    assert!(a.kb.connected());
}

#[test]
fn a_tap_into_a_session_the_dongle_has_forgotten_reaches_the_host() {
    let mut a = Air::new();
    a.run(150);
    assert!(a.kb.connected());
    a.dongle = Dongle::new(KEY);
    a.host.clear();
    a.keys(&[key::A]);
    a.keys(&[]);
    a.run(400);
    assert_eq!(a.typed(), [vec![key::A], vec![]]);
}
