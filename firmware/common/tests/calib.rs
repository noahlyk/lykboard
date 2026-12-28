//! Calibration math, the calibration procedure, and the flash page format.

// Same pedantic opt-outs as common/src/lib.rs.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::float_cmp,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::map_unwrap_or,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::redundant_closure_for_method_calls,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self
)]
mod util;

use steno_common::calib::*;
use steno_common::crc::{Crc32, crc32};
use steno_common::keytable::{NUM_KEYS, TABLE_HASH};
use steno_common::settings::TRAVEL_FULL;

fn page(seed: u64) -> CalPage {
    let mut rng = util::Rng::new(seed);
    let mut keys = [KeyCal::default(); NUM_KEYS];
    for k in &mut keys {
        let rest = rng.range(1500, 2500) as u16;
        let span = rng.range(MIN_SPAN as i64, 1500) as u16;
        let bottom = if rng.bool() { rest + span } else { rest - span };
        *k = KeyCal {
            rest,
            bottom,
            noise: rng.range(0, 60) as u16,
            noise_bottom: rng.range(0, 90) as u16,
        };
    }
    CalPage { keys, radio: false }
}

#[test]
fn crc32_known_value() {
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    assert_eq!(crc32(b""), 0);
}

#[test]
fn distance_rising_and_falling_sensor() {
    let up = KeyCal {
        rest: 2000,
        bottom: 3000,
        noise: 0,
        noise_bottom: 0,
    };
    assert_eq!(up.distance(2000), 0);
    assert_eq!(up.distance(1900), 0, "above rest clamps to 0");
    assert_eq!(up.distance(2500), 500);
    assert_eq!(up.distance(3000), TRAVEL_FULL);
    assert_eq!(up.distance(4095), TRAVEL_FULL, "past bottom clamps");
    let down = KeyCal {
        rest: 2000,
        bottom: 1200,
        noise: 0,
        noise_bottom: 0,
    };
    assert_eq!(down.distance(2000), 0);
    assert_eq!(down.distance(2100), 0);
    assert_eq!(down.distance(1600), 500);
    assert_eq!(down.distance(1200), TRAVEL_FULL);
    assert_eq!(down.distance(0), TRAVEL_FULL);
}

#[test]
fn distance_is_monotonic() {
    let mut rng = util::Rng::new(3);
    for _ in 0..200 {
        let rest = rng.range(500, 3500) as u16;
        let bottom = rng.range(0, 4095) as u16;
        let c = KeyCal {
            rest,
            bottom,
            noise: 0,
            noise_bottom: 0,
        };
        let mut last = 0;
        let range: Box<dyn Iterator<Item = u16>> = if bottom >= rest {
            Box::new(0..=4095u16)
        } else {
            Box::new((0..=4095u16).rev())
        };
        for raw in range {
            let d = c.distance(raw);
            assert!(d >= last && d <= TRAVEL_FULL);
            last = d;
        }
    }
}

#[test]
fn clipping_and_noise_flags() {
    assert!(
        KeyCal {
            rest: 2000,
            bottom: 4090,
            noise: 0,
            noise_bottom: 0
        }
        .clipping()
    );
    assert!(
        KeyCal {
            rest: 2000,
            bottom: 5,
            noise: 0,
            noise_bottom: 0
        }
        .clipping()
    );
    let ok = KeyCal {
        rest: 2000,
        bottom: 3500,
        noise: 10,
        noise_bottom: 0,
    };
    assert!(!ok.clipping() && !ok.noisy());
    assert_eq!(ok.clip_margin(), 595);
    assert!(
        KeyCal {
            rest: 2000,
            bottom: 3000,
            noise: NOISY_REST_P2P + 1,
            noise_bottom: 0
        }
        .noisy()
    );
}

#[test]
fn a_fallback_key_has_no_travel_until_the_front_end_learns_it() {
    let f = KeyCalibration::Fallback { rest: 2000 };
    for raw in [0, 1800, 2000, 2200, 4095] {
        assert_eq!(f.distance(raw), 0);
    }
}

#[test]
fn page_round_trip() {
    for seed in 1..50 {
        let p = page(seed);
        let bytes = p.serialize();
        assert_eq!(bytes.len(), PAGE_BYTES);
        assert_eq!(PAGE_BYTES % 16, 0);
        assert!(
            bytes[PAGE_LEN..].iter().all(|&b| b == 0xFF),
            "padding stays erased"
        );
        assert_eq!(CalPage::deserialize(&bytes), Ok(p));
    }
}

#[test]
fn page_header_layout() {
    let b = page(9).serialize();
    assert_eq!(&b[0..4], b"STCB");
    assert_eq!(u16::from_le_bytes([b[4], b[5]]), PAGE_VERSION);
    assert_eq!(u16::from_le_bytes([b[6], b[7]]) as usize, NUM_KEYS);
    assert_eq!(u32::from_le_bytes(b[8..12].try_into().unwrap()), TABLE_HASH);
    assert_eq!(
        u32::from_le_bytes(b[PAGE_CRC_OFFSET..PAGE_LEN].try_into().unwrap()),
        crc32(&b[..PAGE_CRC_OFFSET])
    );
}

#[test]
fn every_single_bit_flip_is_rejected() {
    let good = page(11).serialize();
    for byte in 0..PAGE_LEN {
        for bit in 0..8 {
            let mut b = good;
            b[byte] ^= 1 << bit;
            assert!(
                CalPage::deserialize(&b).is_err(),
                "flip at byte {byte} bit {bit} accepted"
            );
        }
    }
}

#[test]
fn random_corruption_is_rejected() {
    let good = page(12).serialize();
    let mut rng = util::Rng::new(99);
    for _ in 0..2000 {
        let mut b = good;
        let n = rng.range(1, 8);
        for _ in 0..n {
            let i = rng.range(0, PAGE_LEN as i64 - 1) as usize;
            b[i] = rng.range(0, 255) as u8;
        }
        if b != good {
            assert!(CalPage::deserialize(&b).is_err());
        }
    }
}

#[test]
fn specific_errors() {
    assert_eq!(
        CalPage::deserialize(&[0xFF; PAGE_BYTES]),
        Err(PageError::Erased)
    );
    assert_eq!(CalPage::deserialize(&[0u8; 10]), Err(PageError::TooShort));
    let good = page(13).serialize();

    let mut b = good;
    b[0] = b'X';
    assert_eq!(CalPage::deserialize(&b), Err(PageError::BadMagic));

    // A field changed *and* the CRC recomputed: the specific check must still catch it.
    let fix_crc = |b: &mut [u8; PAGE_BYTES]| {
        let c = crc32(&b[..PAGE_CRC_OFFSET]);
        b[PAGE_CRC_OFFSET..PAGE_LEN].copy_from_slice(&c.to_le_bytes());
    };
    let mut b = good;
    b[4] = 3;
    fix_crc(&mut b);
    assert_eq!(CalPage::deserialize(&b), Err(PageError::BadVersion(3)));

    let mut b = good;
    b[6] = 75;
    fix_crc(&mut b);
    assert_eq!(CalPage::deserialize(&b), Err(PageError::KeyCount(75)));

    let mut b = good;
    b[8] ^= 0x55;
    fix_crc(&mut b);
    assert_eq!(CalPage::deserialize(&b), Err(PageError::TableMismatch));

    let mut b = good;
    let o = HEADER_LEN + 5 * ENTRY_LEN;
    let rest = u16::from_le_bytes([b[o], b[o + 1]]);
    b[o + 2..o + 4].copy_from_slice(&rest.to_le_bytes()); // bottom = rest: zero span
    fix_crc(&mut b);
    assert_eq!(CalPage::deserialize(&b), Err(PageError::BadEntry(5)));

    let mut b = good;
    b[PAGE_CRC_OFFSET] ^= 1;
    assert_eq!(CalPage::deserialize(&b), Err(PageError::BadCrc));
}

#[test]
fn load_falls_back_on_a_bad_page() {
    let rest = [1834u16; NUM_KEYS];
    let noise = [5u16; NUM_KEYS];
    let c = Calibration::load(&[0xFF; PAGE_BYTES], &rest, &noise);
    assert!(!c.is_calibrated());
    assert_eq!(c.page_error, Some(PageError::Erased));
    assert_eq!(c.keys[0], KeyCalibration::Fallback { rest: 1834 });
    let p = page(5);
    let c = Calibration::load(&p.serialize(), &rest, &noise);
    assert!(c.is_calibrated());
    assert_eq!(c.keys[7], KeyCalibration::Calibrated(p.keys[7]));
}

fn scan(f: impl FnMut(usize) -> u16) -> [u16; NUM_KEYS] {
    std::array::from_fn(f)
}

#[test]
fn calibrator_full_procedure() {
    let mut rng = util::Rng::new(21);
    let mut cal = Calibrator::new();
    assert_eq!(cal.start_press(), Err(CalError::WrongPhase));
    cal.start_rest(100);
    // rest: 2000 + key index, +-3 LSB noise
    for _ in 0..100 {
        let s = scan(|k| (2000 + k as i64 + rng.range(-3, 3)) as u16);
        cal.feed(&s);
    }
    assert_eq!(cal.phase(), Phase::RestDone);
    let (rest0, noise0) = cal.rest_of(0);
    assert!(
        rest0.abs_diff(2000) <= 1,
        "mean of the noise is the rest level, got {rest0}"
    );
    assert!(noise0 <= 6);
    cal.start_press().unwrap();
    // press keys in random order; even keys read upward, odd keys downward
    let mut order: Vec<usize> = (0..NUM_KEYS).collect();
    for i in (1..NUM_KEYS).rev() {
        order.swap(i, rng.range(0, i as i64) as usize);
    }
    for (n, &key) in order.iter().enumerate() {
        for depth in [100i64, 400, 900, 400, 0] {
            let s = scan(|k| {
                let r = 2000 + k as i64;
                if k != key {
                    r
                } else if k % 2 == 0 {
                    r + depth
                } else {
                    r - depth
                }
            } as u16);
            cal.feed(&s);
        }
        assert_eq!(cal.keys_done(), n + 1);
        if n + 1 < NUM_KEYS {
            assert!(matches!(cal.finish(), Err(CalError::KeysMissing { .. })));
        }
    }
    let p = cal.finish().unwrap();
    assert_eq!(cal.phase(), Phase::Done);
    for (k, c) in p.keys.iter().enumerate() {
        let r = 2000 + k as u16;
        assert!(c.rest.abs_diff(r) <= 1);
        assert_eq!(c.bottom, if k % 2 == 0 { r + 900 } else { r - 900 });
        assert!(c.plausible());
    }
    assert_eq!(CalPage::deserialize(&p.serialize()), Ok(p));
}

#[test]
fn calibrator_reports_missing_keys() {
    let mut cal = Calibrator::new();
    cal.start_rest(1);
    cal.feed(&[2000; NUM_KEYS]);
    cal.start_press().unwrap();
    // only key 0 pressed, and key 3 pressed too shallow
    let mut s = [2000u16; NUM_KEYS];
    s[0] = 2600;
    s[3] = 2000 + MIN_SPAN - 1;
    cal.feed(&s);
    assert!(cal.key_done(0) && !cal.key_done(3));
    assert_eq!(
        cal.finish(),
        Err(CalError::KeysMissing {
            count: NUM_KEYS - 1,
            first: 1
        })
    );
    cal.abort();
    assert_eq!(cal.phase(), Phase::Idle);
}

/// The page's Cancel works in every phase, the rest measurement included (`CalAbort` calls `abort`).
#[test]
fn abort_stops_the_run_in_the_rest_phase() {
    let mut cal = Calibrator::new();
    cal.start_rest(1000);
    cal.feed(&[2000; NUM_KEYS]);
    assert_eq!(cal.phase(), Phase::Rest);
    cal.abort();
    assert_eq!(cal.phase(), Phase::Idle);
    assert_eq!(cal.start_press(), Err(CalError::WrongPhase));
    // and the board starts again from nothing
    cal.start_rest(1);
    assert_eq!(cal.phase(), Phase::Rest);
}

/// A calibration run in which every key but `dead` is pressed.
fn run_without(dead: &[usize]) -> Calibrator {
    let mut c = Calibrator::new();
    c.start_rest(4);
    let mut rest = [2000u16; NUM_KEYS];
    for &k in dead {
        rest[k] = 3; // an unsoldered sensor
    }
    for _ in 0..4 {
        c.feed(&rest);
    }
    c.start_press().unwrap();
    let mut pressed = [500u16; NUM_KEYS];
    for &k in dead {
        pressed[k] = 3;
    }
    c.feed(&pressed);
    c
}

#[test]
fn a_dead_sensor_does_not_cost_the_other_keys_their_calibration() {
    let mut c = run_without(&[7, 40]);
    assert_eq!(
        c.finish(),
        Err(CalError::KeysMissing { count: 2, first: 7 })
    );
    let page = c.finish_partial().unwrap();
    let back = CalPage::deserialize(&page.serialize()).unwrap();
    assert_eq!(back, page);
    let cal = Calibration::from_page(&back);
    assert!(cal.is_calibrated());
    for (k, key) in cal.keys.iter().enumerate() {
        if k == 7 || k == 40 {
            assert_eq!(*key, KeyCalibration::Disabled);
            for raw in [0, 3, 2000, 4095] {
                assert_eq!(key.distance(raw), 0, "a disabled key never types");
            }
        } else {
            assert_eq!(key.distance(500), TRAVEL_FULL);
        }
    }
}

#[test]
fn most_keys_missing_is_not_a_calibration() {
    let dead: Vec<usize> = (0..=NUM_KEYS / 2).collect();
    let mut c = run_without(&dead);
    assert!(matches!(
        c.finish_partial(),
        Err(CalError::KeysMissing { .. })
    ));
    assert_eq!(c.phase(), Phase::Press, "the run goes on");
}

/// One key through the press phase: raw readings, one per scan. Rest 2000, bottom 3000.
fn releases(shapes: &[&[u16]]) -> u8 {
    let mut c = Calibrator::new();
    c.start_rest(4);
    for _ in 0..4 {
        c.feed(&[2000; NUM_KEYS]);
    }
    c.start_press().unwrap();
    let mut raw = [2000; NUM_KEYS];
    let mut feed = |v: u16| {
        raw[0] = v;
        c.feed(&raw);
    };
    for shape in shapes {
        // down gently, hold
        (0..100).for_each(|i| feed(2000 + i * 10));
        (0..50).for_each(|_| feed(3000));
        shape.iter().for_each(|&v| feed(v));
        (0..50).for_each(|_| feed(2000));
    }
    c.release_speed(0)
}

/// From the bottom to rest evenly in `scans` scans (8 per ms).
fn lift(scans: u16) -> Vec<u16> {
    (1..=scans)
        .map(|i| 3000 - (1000 * u32::from(i) / u32::from(scans)) as u16)
        .collect()
}

#[test]
fn spring_speed_from_fast_releases() {
    // the whole travel in 6 ms = 48 scans: 167 units/ms
    let fast = lift(48);
    let one = releases(&[&fast]);
    assert!((155..=175).contains(&one), "{one}");
    // slow releases (40 ms, 1 s) are a finger, not a spring: nothing measured, the default applies
    assert_eq!(releases(&[&lift(320), &lift(8000)]), 0);
    // and they do not drag a measured one down
    assert_eq!(releases(&[&lift(320), &fast, &lift(320), &fast]), one);
    // the second fastest counts: one odd quick one is not the speed
    let odd = lift(16);
    assert_eq!(releases(&[&fast, &fast, &odd, &fast]), one);
    // a skipped release measures nothing
    assert_eq!(releases(&[]), 0);
}

#[test]
fn spring_speed_ignores_noise_spikes() {
    let fast = lift(48);
    let clean = releases(&[&fast, &fast]);
    // single-reading spikes in a held key and in a release change nothing
    let held: Vec<u16> = (0..400)
        .map(|i| if i % 40 == 7 { 2000 } else { 3000 })
        .collect();
    assert_eq!(releases(&[&held, &fast, &fast]), clean);
    let mut spiked = fast;
    spiked[5] = 2000;
    spiked[30] = 3000;
    let got = releases(&[&spiked, &spiked]);
    assert!(got.abs_diff(clean) <= 8, "{got} {clean}");
    // spikes in a slow release do not make a fast one of it
    let mut slow = lift(4000);
    for i in (100..3900).step_by(97) {
        slow[i] = 2000;
    }
    assert_eq!(releases(&[&slow]), 0);
}

/// A version 1 page (the rest noise as a u16, no held-down noise) loads with the held-down noise unmeasured.
#[test]
fn a_version_1_page_loads_with_the_held_down_noise_unmeasured() {
    let p = page(9);
    let mut v1 = p.serialize();
    v1[4..6].copy_from_slice(&PAGE_VERSION_V1.to_le_bytes());
    for (i, k) in p.keys.iter().enumerate() {
        let o = HEADER_LEN + i * ENTRY_LEN;
        v1[o + 4..o + 6].copy_from_slice(&k.noise.to_le_bytes());
    }
    let mut c = Crc32::new();
    c.update(&v1[..PAGE_CRC_OFFSET]);
    v1[PAGE_CRC_OFFSET..PAGE_LEN].copy_from_slice(&c.finish().to_le_bytes());
    let loaded = CalPage::deserialize(&v1).expect("version 1 loads");
    for (a, b) in loaded.keys.iter().zip(&p.keys) {
        assert_eq!((a.rest, a.bottom, a.noise), (b.rest, b.bottom, b.noise));
        assert_eq!(a.noise_bottom, 0, "not measured");
    }
    // the next save writes version 2 with the held-down noise
    let again = CalPage::deserialize(&loaded.serialize()).unwrap();
    assert_eq!(again, loaded);
    assert_eq!(
        u16::from_le_bytes([loaded.serialize()[4], loaded.serialize()[5]]),
        PAGE_VERSION
    );
}

/// The press phase measures the held-down noise: how much the reading moves while a finger leans on the key at the
/// bottom, in windows of 100 ms, the first window of a lean being the key arriving.
#[test]
fn the_held_down_noise_is_measured_while_leaning_on_the_key() {
    let mut cal = Calibrator::new();
    cal.start_rest(50);
    for _ in 0..50 {
        cal.feed(&scan(|_| 2000));
    }
    cal.start_press().unwrap();
    // every key: down to 3000 in 20 ms, leaned on for a second with a wobble of 8 LSB (key 0) or none, then up
    let lean = 8000usize;
    for n in 0..(160 + lean + 160) {
        let s = scan(|k| {
            let x = if n < 160 {
                2000 + (1000 * n / 160) as i64
            } else if n < 160 + lean {
                3000 + if k == 0 { (n % 2) as i64 * 8 - 4 } else { 0 }
            } else {
                3000 - (1000 * (n - 160 - lean) / 160) as i64
            };
            x as u16
        });
        cal.feed(&s);
    }
    let page = cal.finish().unwrap();
    assert_eq!(page.keys[0].noise_bottom, 8);
    assert_eq!(page.keys[1].noise_bottom, 0, "a key that did not wobble");
    // a tap that never leans leaves it unmeasured
    let mut cal = Calibrator::new();
    cal.start_rest(50);
    for _ in 0..50 {
        cal.feed(&scan(|_| 2000));
    }
    cal.start_press().unwrap();
    for n in 0..400 {
        cal.feed(&scan(|_| {
            if n < 200 {
                2000 + n as u16 * 5
            } else {
                3000 - (n - 200) as u16 * 5
            }
        }));
    }
    assert_eq!(cal.finish().unwrap().keys[3].noise_bottom, 0);
    // the noisy-bottom flag: over a tenth of the travel
    let k = KeyCal {
        rest: 2000,
        bottom: 3000,
        noise: 2,
        noise_bottom: 101,
    };
    assert!(k.held_noisy());
    assert!(
        !KeyCal {
            noise_bottom: 100,
            ..k
        }
        .held_noisy()
    );
}
