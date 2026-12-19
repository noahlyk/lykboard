//! Hot path benchmark on the host: nanoseconds per scan for each stage between the ADC buffers and the report.
//!
//!     cargo run --release -p steno-common --example hotpath
//!
//! Host numbers are not board numbers (a desktop core is roughly 10 to 20 times faster per stage than the
//! Cortex-M7 at 216 MHz); they show the relative cost of the stages and catch regressions. "before" rows are the
//! path the firmware used until the front end was introduced, kept here as the reference.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::many_single_char_names,
    clippy::too_many_lines
)]

use std::hint::black_box;
use std::time::Instant;

use steno_common::calib::{Calibration, KeyCal, KeyCalibration};
use steno_common::engine::Engine;
use steno_common::filter::Ema;
use steno_common::frontend::Frontend;
use steno_common::keymap::{Keyboard, Reports};
use steno_common::keytable::NUM_KEYS;
use steno_common::profile::ProfileSet;
use steno_common::scan::{DMA_LEN, DmaBuffers, grid_from_dma, keys_from_dma, keys_from_grid};
use steno_common::settings::FILTER_SHIFT;

const SCANS: usize = 400_000;

fn calibration() -> Calibration {
    let mut keys = [KeyCalibration::Fallback { rest: 0 }; NUM_KEYS];
    for (i, k) in keys.iter_mut().enumerate() {
        *k = KeyCalibration::Calibrated(if i % 2 == 0 {
            KeyCal {
                rest: 2600,
                bottom: 1100 + i as u16,
                noise: 6,
                noise_bottom: 0,
            }
        } else {
            KeyCal {
                rest: 1300,
                bottom: 2900 - i as u16,
                noise: 6,
                noise_bottom: 0,
            }
        });
    }
    Calibration {
        keys,
        radio: false,
        page_error: None,
    }
}

/// A few keys moving (a typist never moves 76 at once), noise on all of them.
fn fill(bufs: &mut DmaBuffers, scan: usize, seed: &mut u32) {
    for b in bufs.iter_mut() {
        for (i, x) in b.iter_mut().enumerate() {
            *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let rest = if i % 2 == 0 { 2600 } else { 1300 };
            let press = if i % 9 == 0 {
                ((scan / 4) % 1200) as u16
            } else {
                0
            };
            *x = rest + (*seed >> 29) as u16 + if i % 2 == 0 { 0 } else { press };
        }
    }
}

fn time(name: &str, mut f: impl FnMut(usize)) -> f64 {
    for s in 0..SCANS / 10 {
        f(s);
    }
    let t = Instant::now();
    for s in 0..SCANS {
        f(s);
    }
    let ns = t.elapsed().as_nanos() as f64 / SCANS as f64;
    println!("{name:<52} {ns:8.1} ns/scan");
    ns
}

fn main() {
    let cal = calibration();
    let mut seed = 1u32;
    // a ring of prepared scans so input generation is not measured
    let ring: Vec<DmaBuffers> = (0..4096)
        .map(|s| {
            let mut b = [[0u16; DMA_LEN]; 3];
            fill(&mut b, s, &mut seed);
            b
        })
        .collect();
    let at = |s: usize| &ring[s & 4095];

    let mut keys = [0u16; NUM_KEYS];
    let mut depths = [0u16; NUM_KEYS];

    let a = time("before: grid + per-key lookup", |s| {
        keys_from_grid(&grid_from_dma(black_box(at(s))), 0, &mut keys);
        black_box(&keys);
    });
    let b = time("now:    direct lookup", |s| {
        keys_from_dma(black_box(at(s)), &mut keys);
        black_box(&keys);
    });

    let mut ema = [Ema::new(); NUM_KEYS];
    let c = time("before: filter + depth by division", |s| {
        keys_from_dma(at(s), &mut keys);
        for i in 0..NUM_KEYS {
            let f = ema[i].update(keys[i], FILTER_SHIFT);
            depths[i] = cal.keys[i].distance(f);
        }
        black_box(&depths);
    }) - b;
    let mut fe = Frontend::new(&cal, None);
    let d = time("now:    front end (filter, depth, rest tracking)", |s| {
        keys_from_dma(at(s), &mut keys);
        fe.process(&keys, &mut depths);
        black_box(&depths);
    }) - b;

    let mut engine = Engine::new(ProfileSet::default());
    let mut fe2 = Frontend::new(&cal, None);
    let e = time(
        "engine (rapid trigger, SOCD, extras) incl. front end",
        |s| {
            keys_from_dma(at(s), &mut keys);
            fe2.process(&keys, &mut depths);
            black_box(engine.process(&depths));
        },
    ) - d
        - b;

    let mut kb = Keyboard::new();
    let mut held = Reports::default();
    let mut engine2 = Engine::new(ProfileSet::default());
    let mut fe3 = Frontend::new(&cal, None);
    let mut every = |rebuild_always: bool, s: usize| {
        keys_from_dma(at(s), &mut keys);
        fe3.process(&keys, &mut depths);
        let down = engine2.process(&depths);
        let mut edges = false;
        for (i, &dn) in down.iter().enumerate() {
            if dn != kb.is_pressed(i) {
                edges = true;
                if dn { kb.press(i) } else { kb.release(i) }
            }
        }
        if edges || rebuild_always {
            held = kb.reports();
        }
        black_box(&held);
    };
    let f = time("before: whole scan, report rebuilt every scan", |s| {
        every(true, s);
    });
    let g = time("now:    whole scan, report rebuilt on key edges", |s| {
        every(false, s);
    });

    println!();
    println!("lookup      {a:6.1} -> {b:6.1} ns");
    println!("front end   {c:6.1} -> {d:6.1} ns");
    println!("engine      {e:6.1} ns");
    println!(
        "whole scan  {:6.1} -> {g:6.1} ns  ({:.0} % less)",
        f - b + a + c - d,
        100.0 * (1.0 - g / (f - b + a + c - d))
    );
}
