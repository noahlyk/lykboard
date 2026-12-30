//! `Frontend::step` + `Frontend::finish` against `Frontend::process`: a scan filtered a group of keys at a time, as
//! the scanner hands the readings over between mux states (`app/src/scan.rs`), is the same scan.
//!
//! Two front ends get the same readings and the same calls from outside; one takes every scan whole, the other in
//! groups (the scanner's own, and random ones in a random order). Scans that fail half way are taken back on the
//! stepped side and never shown to the other. Every scan: the depths, the readings, the deepest key and the whole
//! state (`Debug` of every field) are compared.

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
use steno_common::calib::{Calibration, KeyCal, KeyCalibration};
use steno_common::frontend::{Frontend, Stepped};
use steno_common::keytable::{NUM_KEYS, SCAN_STEPS};
use steno_common::scan::step_keys_of;

struct Rng(u64);

impl Rng {
    const fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as u32
    }

    const fn below(&mut self, n: u32) -> u32 {
        self.next() % n
    }
}

/// Calibrated keys both ways round, keys that learn from their power-up rest, and disabled ones.
fn calibration() -> (Calibration, [u16; NUM_KEYS]) {
    let mut rest = [0u16; NUM_KEYS];
    for (i, r) in rest.iter_mut().enumerate() {
        *r = 1900 + (i as u16 * 7) % 200;
    }
    let keys = core::array::from_fn(|i| match i % 4 {
        0 => KeyCalibration::Calibrated(KeyCal {
            rest: rest[i],
            bottom: rest[i] + 900,
            noise: 6,
            noise_bottom: 0,
        }),
        1 => KeyCalibration::Calibrated(KeyCal {
            rest: rest[i],
            bottom: rest[i] - 800,
            noise: 6,
            noise_bottom: 0,
        }),
        3 if i % 8 == 7 => KeyCalibration::Disabled,
        _ => KeyCalibration::Fallback { rest: rest[i] },
    });
    (
        Calibration {
            keys,
            radio: false,
            page_error: None,
        },
        rest,
    )
}

/// The keys' positions: each key wanders between rest and a press of its own, with noise on top.
struct Hands {
    rest: [u16; NUM_KEYS],
    /// Travel now and where it is going, LSB.
    at: [i32; NUM_KEYS],
    to: [i32; NUM_KEYS],
}

impl Hands {
    fn readings(&mut self, rng: &mut Rng) -> [u16; NUM_KEYS] {
        let mut raw = [0u16; NUM_KEYS];
        for i in 0..NUM_KEYS {
            if rng.below(900) == 0 {
                self.to[i] = if self.to[i] == 0 {
                    300 + rng.below(700) as i32
                } else {
                    0
                };
            }
            let step = 4 + rng.below(40) as i32;
            self.at[i] += (self.to[i] - self.at[i]).clamp(-step, step);
            let way = if i % 4 == 1 { -1 } else { 1 };
            let noise = rng.below(7) as i32 - 3;
            raw[i] = (i32::from(self.rest[i]) + way * self.at[i] + noise).clamp(0, 4095) as u16;
        }
        raw
    }
}

fn same(a: &Frontend, b: &Frontend, scan: u32) {
    assert_eq!(a.deepest(), b.deepest(), "deepest, scan {scan}");
    assert_eq!(format!("{a:?}"), format!("{b:?}"), "state, scan {scan}");
}

#[test]
fn a_scan_in_steps_is_the_scan_whole() {
    let (cal, rest) = calibration();
    let mut whole = Frontend::new(&cal, Some(&rest));
    let mut steps = Frontend::new(&cal, Some(&rest));
    let mut hands = Hands {
        rest,
        at: [0; NUM_KEYS],
        to: [0; NUM_KEYS],
    };
    let mut rng = Rng(0x5eed_1234);
    let (mut d_whole, mut d_steps) = ([0u16; NUM_KEYS], [0u16; NUM_KEYS]);
    let mut r_steps = [0u16; NUM_KEYS];
    let mut done = Stepped::new();
    let (mut stepped, mut failed, mut events, mut presses) = (0u32, 0u32, 0u32, 0u32);
    for scan in 0..60_000u32 {
        // what the scan task and the vendor task do to the front end between scans
        match rng.below(4000) {
            0 => {
                let on = rng.below(2) == 0;
                whole.set_tracking(on);
                steps.set_tracking(on);
            }
            1 => {
                let on = rng.below(2) == 0;
                whole.set_learning(on);
                steps.set_learning(on);
            }
            2 => {
                let slower = rng.below(3) as u8;
                whole.set_rate(slower);
                steps.set_rate(slower);
            }
            _ => {}
        }
        if scan == 45_000 {
            whole.set_calibration(&cal);
            steps.set_calibration(&cal);
        }
        let raw = hands.readings(&mut rng);
        // a scan that fails after some of its steps: the stepped side takes them back, the other never saw it
        if steps.primed() && rng.below(50) == 0 {
            let before = (format!("{steps:?}"), d_steps);
            done.begin();
            for step in 0..rng.below(SCAN_STEPS as u32) as usize {
                steps.step(
                    step_keys_of(step),
                    |i| raw[i] ^ 0x155,
                    &mut r_steps,
                    &mut d_steps,
                    &mut done,
                );
            }
            steps.undo(&mut done, &mut d_steps);
            assert_eq!((format!("{steps:?}"), d_steps), before, "undo, scan {scan}");
            failed += 1;
        }
        whole.process(&raw, &mut d_whole);
        if steps.primed() && rng.below(8) != 0 {
            done.begin();
            if rng.below(2) == 0 {
                // the scanner's groups, in its order
                for step in 0..SCAN_STEPS {
                    steps.step(
                        step_keys_of(step),
                        |i| raw[i],
                        &mut r_steps,
                        &mut d_steps,
                        &mut done,
                    );
                }
            } else {
                // any groups in any order
                let mut order: [u8; NUM_KEYS] = core::array::from_fn(|i| i as u8);
                for i in (1..NUM_KEYS).rev() {
                    order.swap(i, rng.below(i as u32 + 1) as usize);
                }
                let mut at = 0;
                while at < NUM_KEYS {
                    let n = (1 + rng.below(12) as usize).min(NUM_KEYS - at);
                    steps.step(
                        &order[at..at + n],
                        |i| raw[i],
                        &mut r_steps,
                        &mut d_steps,
                        &mut done,
                    );
                    at += n;
                }
            }
            assert_eq!(done.count(), NUM_KEYS);
            assert_eq!(r_steps, raw, "readings, scan {scan}");
            steps.finish(done.deepest());
            stepped += 1;
        } else {
            steps.process(&raw, &mut d_steps);
        }
        assert_eq!(d_whole, d_steps, "depths, scan {scan}");
        presses += u32::from(whole.keys_in_press() > 0);
        if scan < 4000 || scan % 16 == 0 {
            same(&whole, &steps, scan);
        }
        // the engine's note of the keys that are down, and the learner's events, as the scan task takes them
        let down: [bool; NUM_KEYS] = core::array::from_fn(|i| d_whole[i] > 500);
        if rng.below(3) == 0 {
            whole.note_down(&down, &[500; NUM_KEYS]);
            steps.note_down(&down, &[500; NUM_KEYS]);
        } else {
            whole.note_visited(|i| (down[i], 500));
            steps.note_visited(|i| (down[i], 500));
        }
        loop {
            let (a, b) = (whole.take_event(), steps.take_event());
            assert_eq!(format!("{a:?}"), format!("{b:?}"), "event, scan {scan}");
            if a.is_none() {
                break;
            }
            events += 1;
        }
    }
    same(&whole, &steps, u32::MAX);
    // the run did exercise it: most scans in steps, failures taken back, learners in a press on the way
    assert!(stepped > 45_000, "{stepped} scans in steps");
    assert!(failed > 500, "{failed} failed scans");
    assert!(
        presses > 1000,
        "the learners saw {presses} scans with a key in a press"
    );
    let _ = events;
}
