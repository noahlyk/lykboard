//! The SWD request packet and the SWD vendor reports: round trips, and nothing a host sends can make the decoders
//! panic or accept what they should not.

#![allow(clippy::pedantic, clippy::nursery)]

use radio_link::swd::{parity32, parse_request, request_byte};
use radio_link::swd_service::{Answer, CHUNK, Mode, Request, code, op};
use radio_link::vendor::{self, REPORT_LEN, cmd};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn every_one_of_the_256_request_bytes_is_either_valid_with_right_parity_or_refused() {
    let mut valid = 0;
    for b in 0..=255u8 {
        match parse_request(b) {
            Some((apndp, read, addr)) => {
                valid += 1;
                assert_eq!(request_byte(apndp, read, addr), b);
            }
            None => {
                // refused: a wrong start, stop, park or parity
                let start = b & 1 == 1;
                let stop = b & 0x40 == 0;
                let park = b & 0x80 != 0;
                let parity_ok = ((b >> 1 ^ b >> 2 ^ b >> 3 ^ b >> 4) & 1) == (b >> 5 & 1);
                assert!(
                    !(start && stop && park && parity_ok),
                    "{b:#04x} refused for no reason"
                );
            }
        }
    }
    // 2 (APnDP) x 2 (RnW) x 4 (A[3:2]) valid packets
    assert_eq!(valid, 16);
}

#[test]
fn data_parity_is_the_xor_of_the_bits() {
    let mut r = Rng(88172645463325252);
    for _ in 0..10_000 {
        let v = r.next() as u32;
        let by_bits = (0..32).fold(false, |p, i| p ^ (v >> i & 1 == 1));
        assert_eq!(parity32(v), by_bits);
        // one flipped bit always flips the parity
        assert_ne!(parity32(v ^ (1 << (r.next() % 32))), parity32(v));
    }
}

fn random_request(r: &mut Rng) -> Request {
    match r.next() % 10 {
        0 => Request::Enter {
            armed: r.next() % 2 == 1,
            khz: [0u16, 50, 250, 1000, 4000][(r.next() % 5) as usize],
        },
        1 => Request::Exit,
        2 => Request::Status,
        3 => Request::Connect,
        4 => Request::EraseStart,
        5 => Request::ErasePoll,
        6 => Request::Segment {
            addr: r.next() as u32,
        },
        7 => {
            let n = 4 * (1 + (r.next() % 12) as usize);
            let data: Vec<u8> = (0..n).map(|_| r.next() as u8).collect();
            Request::write(r.next() as u32, &data).unwrap()
        }
        8 => Request::Read {
            addr: r.next() as u32,
            words: 1 + (r.next() % 12) as u8,
        },
        _ => Request::Run {
            how: (r.next() % 3) as u8,
        },
    }
}

#[test]
fn requests_round_trip_through_the_vendor_decoder() {
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    for _ in 0..20_000 {
        let q = random_request(&mut r);
        let bytes = q.encode();
        assert_eq!(bytes[0], cmd::SWD);
        assert_eq!(Request::decode(&bytes), Some(q), "{q:?}");
        assert_eq!(
            vendor::Request::decode(&bytes),
            Some(vendor::Request::Swd(q))
        );
        assert_eq!(vendor::Request::Swd(q).encode(), bytes);
    }
}

#[test]
fn random_bytes_never_panic_and_a_decoded_report_is_canonical() {
    let mut r = Rng(12345);
    let mut accepted = 0;
    for i in 0..200_000u32 {
        let mut b = [0u8; REPORT_LEN];
        for x in &mut b {
            *x = r.next() as u8;
        }
        if i % 4 != 0 {
            b[0] = cmd::SWD;
            b[1] = (r.next() % 12) as u8;
        }
        if let Some(q) = Request::decode(&b) {
            accepted += 1;
            // what was accepted encodes back to a report that decodes to the same request
            assert_eq!(Request::decode(&q.encode()), Some(q));
            if let Request::Write { len, .. } = q {
                assert!(len as usize <= CHUNK && len % 4 == 0 && len > 0);
            }
        }
        // the answers decode whatever the bytes
        let a = Answer::decode(&b);
        let _ = (a.info(), a.next(), a.clocks(), a.data(255));
        assert_eq!(Answer::decode(&a.encode()).code, a.code);
    }
    assert!(accepted > 1000, "{accepted}");
}

#[test]
fn only_swd_reports_reach_the_service() {
    for c in cmd::FIRST..=cmd::LAST {
        let mut b = [0u8; REPORT_LEN];
        b[0] = c;
        let is_swd = matches!(vendor::Request::decode(&b), Some(vendor::Request::Swd(_)));
        assert!(!is_swd || c == cmd::SWD);
    }
    // the new command number does not collide with another in the wireless range
    let others = [
        cmd::STATUS,
        cmd::SET_KEY,
        cmd::SET_MODE,
        cmd::FORGET,
        cmd::BATTERY_LEDS,
        cmd::BENCH,
        cmd::TX_POWER,
        cmd::UPDATE,
        cmd::ENTER_DFU,
        cmd::HOST,
        cmd::HOSTS,
    ];
    assert!(!others.contains(&cmd::SWD));
    assert!((cmd::FIRST..=cmd::LAST).contains(&cmd::SWD));
}

#[test]
fn a_swd_request_is_not_forwarded_to_the_radio() {
    // the keyboard answers it itself: `for_keyboard` refuses to hand it to the UART, and never asks for the hand
    let q = vendor::Request::Swd(Request::Enter {
        armed: true,
        khz: 0,
    });
    let mut asked = false;
    let r = q.for_keyboard(|| {
        asked = true;
        true
    });
    assert!(r.is_err());
    assert!(!asked);
}

#[test]
fn modes_and_codes_are_stable_numbers() {
    // the wire values the tool and the firmware agree on
    assert_eq!(
        (Mode::Off.code(), Mode::ReadOnly.code(), Mode::Armed.code()),
        (0, 1, 2)
    );
    assert_eq!(
        (op::ENTER, op::EXIT, op::STATUS, op::CONNECT, op::RUN),
        (0, 1, 2, 3, 9)
    );
    assert_eq!(
        (
            code::OK,
            code::NOT_IN_SERVICE,
            code::NOT_ARMED,
            code::NO_TARGET
        ),
        (0, 1, 2, 4)
    );
    assert_eq!(cmd::SWD, 0xEB);
}
