//! The 2.4 GHz link end to end, and the attacks it has to refuse.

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
    // the first packets after a handshake are the resync, so the history before the session collapses to the newest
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
