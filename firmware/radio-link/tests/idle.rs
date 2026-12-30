//! `HostKeys::idle` and `Confirm::idle`: what the keyboard's scan relies on to leave the radio keys out of a pass on
//! which no key moved (`steno_common::rest`, `app/src/wireless.rs` `Rig::radio_calm`). Idle, with Fn up, a scan does
//! nothing at any time.

#![allow(clippy::pedantic, clippy::nursery)]

use radio_link::gesture::Confirm;
use radio_link::hostkeys::{HostKeys, Snapshot};
use radio_link::settings::SLOTS;
use steno_common::keytable::{NUM_KEYS, key_index};

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) as u32) % n
    }
}

#[test]
fn idle_host_keys_do_nothing_with_nothing_held() {
    let mut rng = Rng(11);
    let mut k = HostKeys::new();
    let mut now = 0u32;
    let nothing = Snapshot {
        fn_held: false,
        ble: false,
        pair: false,
        digits: [false; SLOTS],
        passkey: false,
    };
    let (mut idle_seen, mut busy_seen) = (0, 0);
    for _ in 0..200_000 {
        now += rng.below(40);
        // keys change now and then, and stay for a while
        let s = if rng.below(3) == 0 {
            nothing
        } else {
            Snapshot {
                fn_held: rng.below(2) == 0,
                ble: rng.below(3) == 0,
                pair: rng.below(3) == 0,
                digits: core::array::from_fn(|_| rng.below(4) == 0),
                passkey: rng.below(9) == 0,
            }
        };
        for _ in 0..1 + rng.below(120) {
            now += 1;
            let _ = k.scan(&s, now);
        }
        if k.idle() {
            idle_seen += 1;
            let before = format!("{k:?}");
            for dt in [0, 1, 1999, 2000, 60_000, u32::MAX / 2] {
                // Fn up and no passkey: whatever else is down is not the radio's (`RadioKeys::filter` takes no key)
                assert_eq!(k.scan(&nothing, now.wrapping_add(dt)), [None; 2]);
                assert_eq!(format!("{k:?}"), before);
            }
        } else {
            busy_seen += 1;
        }
    }
    assert!(
        idle_seen > 1000 && busy_seen > 1000,
        "{idle_seen} {busy_seen}"
    );
}

#[test]
fn an_idle_gesture_does_nothing_while_fn_is_up() {
    let mut rng = Rng(12);
    let (fn_key, space) = (key_index("R6C11").unwrap(), key_index("T1").unwrap());
    let mut c = Confirm::new();
    let mut now = 0u32;
    let mut travel = [0u16; NUM_KEYS];
    let (mut idle_seen, mut busy_seen) = (0, 0);
    for _ in 0..200_000 {
        travel[fn_key] = if rng.below(2) == 0 { 0 } else { 1000 };
        travel[space] = if rng.below(2) == 0 { 0 } else { 1000 };
        for _ in 0..1 + rng.below(40) {
            now += 1 + rng.below(200);
            if rng.below(50) == 0 {
                c.consume();
            }
            let _ = c.scan(&travel, now);
        }
        if c.idle() {
            idle_seen += 1;
            let before = format!("{c:?}");
            let mut up = travel;
            up[fn_key] = rng.below(400) as u16;
            assert!(!Confirm::fn_down(&up));
            for dt in [0, 1, 1999, 2000, 60_000, u32::MAX / 2] {
                // Space alone, at any depth, is not the gesture
                for depth in [0, 399, 400, 1000] {
                    up[space] = depth;
                    assert!(!c.scan(&up, now.wrapping_add(dt)));
                    assert_eq!(format!("{c:?}"), before);
                }
            }
        } else {
            busy_seen += 1;
        }
    }
    assert!(
        idle_seen > 1000 && busy_seen > 1000,
        "{idle_seen} {busy_seen}"
    );
}
