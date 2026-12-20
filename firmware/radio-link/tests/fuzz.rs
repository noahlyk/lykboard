//! Arbitrary bytes into every parser: no panic, no over-read (a slice out of range panics in Rust, so a pass means
//! none happened), and whatever parses comes back out the same. Fixed seeds. The heavy loops are `#[ignore]`d:
//! `cargo test --release -p lykboard-radio-link --test fuzz -- --ignored` (`tools/radio-sim-report.sh --fuzz`).

// A host-only test harness: the pedantic and nursery groups (set globally on this machine) are not worth the noise here.
#![allow(clippy::pedantic, clippy::nursery)]

mod common;

use common::{KEY, Rng, kb};
use radio_link::air::{Dongle, Keyboard, MAX_PACKET};
use radio_link::ble::{self, PairWindow};
use radio_link::gesture::Confirm;
use radio_link::report::Report;
use radio_link::settings::{LEN, Settings};
use radio_link::uart::{self, Decoder, MAX_FRAME, Message, Numbered, ToHost, ToRadio};
use radio_link::vendor::{DeviceStatus, REPORT_LEN, Request};
use steno_common::hid::key;
use steno_common::keytable::NUM_KEYS;

const FAST: u64 = 60_000;
const HEAVY: u64 = 40_000_000;

fn valid_frames() -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut f = [0; MAX_FRAME];
    let msgs: Vec<Numbered> = {
        let mut v = vec![
            Numbered(1, ToRadio::GetStatus),
            Numbered(2, ToRadio::PairBle),
            Numbered(3, ToRadio::Passkey(123_456)),
            Numbered(4, ToRadio::Battery(80, true)),
            Numbered(5, ToRadio::SetKey([0; 32])),
            Numbered(6, ToRadio::SetKey([0xFF; 32])),
            Numbered(7, ToRadio::SetTxPower(uart::TxPower::Plus8)),
            Numbered(8, ToRadio::SetMode(uart::Mode::Dongle)),
            Numbered(9, ToRadio::Power(uart::Power::Idle)),
            Numbered(10, ToRadio::SetBatteryLeds(true)),
        ];
        let mut r = Rng(1);
        for i in 0..40 {
            let mut b = r.bytes(40);
            b[0] = 1 + (i % 4) as u8;
            if let Some(rep) = Report::decode(&b) {
                v.push(Numbered(i as u8, ToRadio::Report(rep)));
            }
        }
        v
    };
    for m in msgs {
        let n = uart::encode(&m, &mut f);
        out.push(f[..n].to_vec());
    }
    out
}

fn feed_all<M: Message + PartialEq + std::fmt::Debug + Copy>(bytes: &[u8]) -> Vec<M> {
    let mut d = Decoder::new();
    bytes.iter().filter_map(|&b| d.push::<M>(b)).collect()
}

/// Whatever the decoder returns encodes and decodes to itself.
fn stable<M: Message + PartialEq + std::fmt::Debug + Copy>(m: M) {
    let mut f = [0; MAX_FRAME];
    let n = uart::encode(&m, &mut f);
    assert_eq!(
        feed_all::<M>(&f[..n]),
        vec![m],
        "{m:?} does not survive its own frame"
    );
}

fn uart_garbage(iterations: u64) {
    let frames = valid_frames();
    let mut r = Rng(0xF00D);
    let mut accepted = 0u64;
    for _ in 0..iterations {
        let mut bytes = match r.below(5) {
            0 => {
                let n = r.below(300) as usize;
                r.bytes(n)
            }
            1 => frames[r.below(frames.len() as u64) as usize].clone(),
            2 => {
                // two frames glued, one of them cut
                let a = &frames[r.below(frames.len() as u64) as usize];
                let b = &frames[r.below(frames.len() as u64) as usize];
                let mut v = a[..a.len() - 1 - r.below(3) as usize].to_vec();
                v.extend_from_slice(b);
                v
            }
            3 => vec![0; r.below(20) as usize],
            _ => {
                // long run without a delimiter, then a valid frame
                let mut v: Vec<u8> = (0..r.below(400) as usize)
                    .map(|_| 1 + r.below(255) as u8)
                    .collect();
                v.extend_from_slice(&frames[r.below(frames.len() as u64) as usize]);
                v
            }
        };
        // damage some
        for _ in 0..r.below(4) {
            if !bytes.is_empty() {
                let i = r.below(bytes.len() as u64) as usize;
                bytes[i] ^= 1 << r.below(8);
            }
        }
        for m in feed_all::<Numbered>(&bytes) {
            accepted += 1;
            stable(m);
        }
        for m in feed_all::<ToHost>(&bytes) {
            stable(m);
        }
    }
    assert!(accepted > 0, "the generator never produced a valid frame");
}

#[test]
fn uart_decoder_takes_anything() {
    uart_garbage(FAST);
}

#[test]
#[ignore = "heavy"]
fn uart_decoder_takes_anything_heavy() {
    uart_garbage(HEAVY);
}

#[test]
fn a_frame_that_is_too_long_is_dropped_and_the_next_one_still_decodes() {
    let frames = valid_frames();
    let mut d = Decoder::new();
    for n in [MAX_FRAME - 1, MAX_FRAME, MAX_FRAME + 1, 1000, 100_000] {
        for _ in 0..n {
            assert!(d.push::<Numbered>(0x42).is_none());
        }
        assert!(d.push::<Numbered>(0).is_none());
        let got: Vec<_> = frames[0]
            .iter()
            .filter_map(|&b| d.push::<Numbered>(b))
            .collect();
        assert_eq!(got.len(), 1, "after {n} bytes of noise");
    }
}

#[test]
fn every_single_bit_flip_of_a_frame_is_rejected_or_harmless() {
    // CRC-16 (low half of CRC-32) catches every single-bit error: nothing damaged may come out as a message
    for f in valid_frames() {
        let clean = feed_all::<Numbered>(&f);
        assert_eq!(clean.len(), 1);
        for bit in 0..(f.len() - 1) * 8 {
            let mut b = f.clone();
            b[bit / 8] ^= 1 << (bit % 8);
            // a flipped COBS byte can only move bytes around; with the CRC they must not parse as the same or another message
            let got = feed_all::<Numbered>(&b);
            assert!(got.is_empty(), "bit {bit} of {f:?} gave {got:?}");
        }
    }
}

fn parsers(iterations: u64) {
    let mut r = Rng(0xBEEF);
    for _ in 0..iterations {
        // reports of any length
        let n = r.below(70) as usize;
        let b = r.bytes(n);
        if let Some(rep) = Report::decode(&b) {
            let mut out = [0; radio_link::report::MAX_REPORT + 40];
            let len = rep.encode(&mut out);
            assert_eq!(Report::decode(&out[..len]), Some(rep));
        }
        // vendor requests and statuses (64-byte reports)
        let mut v = [0u8; REPORT_LEN];
        v.copy_from_slice(&r.bytes(REPORT_LEN));
        if r.chance(0.7) {
            v[0] = 0xE0 + r.below(16) as u8;
        }
        if let Some(req) = Request::decode(&v) {
            // each request re-encodes to something that decodes to it
            assert_eq!(Request::decode(&req.encode()), Some(req));
            let _ = req.for_keyboard(|| r.chance(0.5));
        }
        let (_, st) = DeviceStatus::decode(&v);
        let again = st.encode(0xE0, 0);
        let (_, st2) = DeviceStatus::decode(&again);
        assert_eq!(st, st2);
        // settings records
        let mut s = [0u8; LEN];
        s.copy_from_slice(&r.bytes(LEN));
        let d = Settings::deserialize(&s);
        assert_eq!(
            d,
            Settings::default(),
            "random bytes read as a stored record"
        );
    }
}

#[test]
fn reports_vendor_and_settings_parsers_take_anything() {
    parsers(FAST);
}

#[test]
#[ignore = "heavy"]
fn reports_vendor_and_settings_parsers_take_anything_heavy() {
    parsers(HEAVY);
}

#[test]
fn every_single_bit_flip_of_a_stored_record_reads_as_defaults() {
    let s = Settings {
        mode: uart::Mode::Dongle,
        battery_leds: true,
        key: Some([0x5A; 32]),
        bonds: [
            Some(radio_link::settings::Bond {
                ltk: [1; 16],
                address: [2; 6],
                address_random: true,
                irk: Some([3; 16]),
                authenticated: true,
            }),
            None,
            Some(radio_link::settings::Bond {
                ltk: [4; 16],
                address: [5; 6],
                address_random: false,
                irk: None,
                authenticated: false,
            }),
        ],
        active: 2,
        tx_power: uart::TxPower::Minus4,
    };
    let b = s.serialize();
    assert_eq!(Settings::deserialize(&b), s);
    for bit in 0..LEN * 8 {
        let mut x = b;
        x[bit / 8] ^= 1 << (bit % 8);
        assert_eq!(Settings::deserialize(&x), Settings::default(), "bit {bit}");
    }
}

#[test]
fn settings_round_trip_for_random_contents() {
    let mut r = Rng(77);
    for _ in 0..20_000 {
        let mut key = [0u8; 32];
        key.copy_from_slice(&r.bytes(32));
        let take16 = |r: &mut Rng| {
            let mut a = [0u8; 16];
            a.copy_from_slice(&r.bytes(16));
            a
        };
        let s = Settings {
            mode: uart::Mode::from_u8(r.below(3) as u8).unwrap(),
            battery_leds: r.chance(0.5),
            key: r.chance(0.7).then_some(key),
            bonds: [(); 3].map(|()| {
                r.chance(0.5).then(|| radio_link::settings::Bond {
                    ltk: take16(&mut r),
                    address: {
                        let mut a = [0u8; 6];
                        a.copy_from_slice(&r.bytes(6));
                        a
                    },
                    address_random: r.chance(0.5),
                    irk: r.chance(0.5).then(|| take16(&mut r)),
                    authenticated: r.chance(0.5),
                })
            }),
            active: r.below(3) as u8,
            tx_power: uart::TxPower::from_u8(r.below(5) as u8).unwrap(),
        };
        assert_eq!(Settings::deserialize(&s.serialize()), s);
    }
}

fn air_garbage(iterations: u64) {
    let mut r = Rng(0xA11CE);
    // a live pair, so every state is reachable
    let mut p = common::Pair::new(KEY, 5, 100);
    p.press(&[key::A]);
    p.run(20);
    let wire = p.wire.clone();
    let mut d = p.d;
    let mut kbd = p.kb;
    let mut now = p.now;
    for i in 0..iterations {
        now = now.wrapping_add(1);
        let b = match r.below(4) {
            0 => {
                let n = r.below(80) as usize;
                r.bytes(n)
            }
            1 => {
                let w = &wire[r.below(wire.len() as u64) as usize].1;
                let mut v = w.clone();
                if !v.is_empty() {
                    let k = r.below(v.len() as u64) as usize;
                    v[k] ^= 1 << r.below(8);
                }
                v
            }
            2 => {
                // right kind byte and length, random content
                let kind = 1 + r.below(5) as u8;
                let len = [33usize, 33, 53, 29, 1][(kind - 1) as usize];
                let mut v = r.bytes(len);
                v[0] = kind;
                v
            }
            _ => wire[r.below(wire.len() as u64) as usize].1.clone(),
        };
        let rr = d.on_packet(&b, now, || r.nonce());
        if let Some(a) = rr.answer {
            assert!(a.bytes().len() <= MAX_PACKET);
        }
        let _ = d.tick(now).count();
        kbd.on_answer(&b, now);
        // keep the keyboard alive and varied
        if i % 5 == 0 {
            kbd.push(kb(&[key::A + (i % 20) as u8]), now);
        }
        let _ = kbd.poll(now, 100, || r.nonce());
        if i % 97 == 0 {
            kbd.expire(now);
        }
        let _ = (
            d.channel(),
            d.linked(now),
            kbd.channel(),
            kbd.connected(),
            kbd.leds(),
        );
    }
}

#[test]
fn air_packets_of_any_shape_never_panic() {
    air_garbage(FAST);
}

#[test]
#[ignore = "heavy"]
fn air_packets_of_any_shape_never_panic_heavy() {
    air_garbage(HEAVY);
}

#[test]
fn a_keyboard_in_every_state_takes_every_answer_kind_and_length() {
    let mut r = Rng(3);
    for kind in 0..=255u8 {
        for len in [0usize, 1, 2, 16, 17, 29, 33, 53, 64] {
            for state in 0..3 {
                let mut k = Keyboard::new(KEY);
                if state >= 1 {
                    k.push(kb(&[key::A]), 1);
                    let _ = k.poll(2, 100, || [1; 16]);
                }
                if state == 2 {
                    let mut d = Dongle::new(KEY);
                    let h = k.poll(3, 100, || [1; 16]).unwrap();
                    let c = d.on_packet(h.bytes(), 3, || [2; 16]).answer.unwrap();
                    k.on_answer(c.bytes(), 4);
                    let _ = k.poll(5, 100, || [1; 16]);
                }
                let mut b = r.bytes(len);
                if let Some(f) = b.first_mut() {
                    *f = kind;
                }
                k.on_answer(&b, 9);
                let _ = k.poll(10, 100, || [1; 16]);
            }
        }
    }
}

#[test]
fn the_gesture_and_the_pair_window_take_any_travel() {
    let mut r = Rng(11);
    let mut c = Confirm::new();
    let mut now = 0u32;
    for _ in 0..200_000 {
        let mut t = [0u16; NUM_KEYS];
        for _ in 0..r.below(4) {
            t[r.below(NUM_KEYS as u64) as usize] = r.below(1200) as u16;
        }
        now = now.wrapping_add(r.below(40) as u32);
        let _ = c.scan(&t, now);
        let _ = c.take(now);
    }
    let mut w = PairWindow::default();
    for i in 0..1000u32 {
        if i % 7 == 0 {
            w.open(i * 100);
        }
        let _ = w.left(i.wrapping_mul(1_234_567));
        let _ = ble::advertising(i % 2 == 0, w.left(i * 100));
    }
}
