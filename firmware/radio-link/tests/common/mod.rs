//! A lockstep keyboard <-> dongle pair for the protocol, security and fuzz tests (no timing model: the full chain with
//! a lossy air, UART and USB is `radio-sim`).

#![allow(dead_code, clippy::pedantic, clippy::nursery)]

use radio_link::air::{Dongle, Event, Keyboard, Packet};
use radio_link::report::Report;
use steno_common::hid::NkroReport;

pub const KEY: [u8; 32] = [7; 32];

/// SplitMix64: fixed seeds, same run everywhere.
#[derive(Clone)]
pub struct Rng(pub u64);

impl Rng {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }

    pub fn chance(&mut self, p: f64) -> bool {
        ((self.next_u64() >> 11) as f64 / (1u64 << 53) as f64) < p
    }

    pub fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next_u64() as u8).collect()
    }

    pub fn nonce(&mut self) -> [u8; 16] {
        let mut n = [0; 16];
        for c in n.chunks_mut(8) {
            c.copy_from_slice(&self.next_u64().to_le_bytes());
        }
        n
    }
}

pub fn kb(usages: &[u8]) -> Report {
    let mut r = NkroReport::default();
    for &u in usages {
        r.set(u);
    }
    Report::Keyboard(r)
}

/// What crossed the air, in order: (to the dongle?, bytes).
pub type Wire = Vec<(bool, Vec<u8>)>;

pub struct Pair {
    pub kb: Keyboard,
    pub d: Dongle,
    pub now: u32,
    pub kr: Rng,
    pub dr: Rng,
    pub host: Vec<Report>,
    pub wire: Wire,
    pub connected_events: u32,
}

impl Pair {
    pub fn new(key: [u8; 32], seed: u64, start: u32) -> Self {
        Self {
            kb: Keyboard::new(key),
            d: Dongle::new(key),
            now: start,
            kr: Rng(seed),
            dr: Rng(seed ^ 0xFFFF),
            host: Vec::new(),
            wire: Vec::new(),
            connected_events: 0,
        }
    }

    pub fn press(&mut self, usages: &[u8]) {
        self.kb.push(kb(usages), self.now);
    }

    /// One millisecond: the keyboard's packet and the dongle's answer, each lost with the given chance. A mismatch of
    /// channels counts as lost.
    pub fn step(&mut self, loss: &mut Option<(&mut Rng, f64)>) {
        self.now = self.now.wrapping_add(1);
        let kr = &mut self.kr;
        if let Some(p) = self.kb.poll(self.now, 100, || kr.nonce()) {
            self.wire.push((true, p.bytes().to_vec()));
            let lost_tx = loss.as_mut().is_some_and(|(r, p)| r.chance(*p));
            if lost_tx || self.kb.channel() != self.d.channel() {
                self.kb.on_no_answer();
            } else {
                let dr = &mut self.dr;
                let reply = self.d.on_packet(p.bytes(), self.now, || dr.nonce());
                for e in reply.events.into_iter().flatten() {
                    match e {
                        Event::Report(r) => self.host.push(r),
                        Event::Connected => self.connected_events += 1,
                    }
                }
                match reply.answer {
                    Some(a) if !loss.as_mut().is_some_and(|(r, p)| r.chance(*p)) => {
                        self.wire.push((false, a.bytes().to_vec()));
                        self.kb.on_answer(a.bytes(), self.now);
                    }
                    _ => self.kb.on_no_answer(),
                }
            }
        }
        let released: Vec<Report> = self.d.tick(self.now).collect();
        self.host.extend(released);
    }

    pub fn run(&mut self, ms: u32) {
        for _ in 0..ms {
            self.step(&mut None);
        }
    }

    /// The keyboard states the host saw, repeats removed.
    pub fn typed(&self) -> Vec<Vec<u8>> {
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

    pub fn last_state(&self) -> Vec<u8> {
        self.typed().pop().unwrap_or_default()
    }
}

pub fn packet(b: &[u8]) -> Packet {
    Packet::from_slice(b).expect("fits")
}
