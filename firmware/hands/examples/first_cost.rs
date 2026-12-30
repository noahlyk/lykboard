//! Host cost of a key edge's report going first (`steno_common::early::first`): the keyboard's switch and clock, one
//! key's press or release in the keymap and the report built.
//!
//!   perf stat -e instructions:u cargo run --release -p steno-hands --example first_cost
//!   FIRST=0 perf stat -e instructions:u cargo run --release -p steno-hands --example first_cost
//!
//! The difference of the two, over `EDGES` (1,000,000 unless set), is the instructions of one `first`: what the
//! F723 runs from flash between the gate and the report's hand-over (about 3.2 cycles an instruction there on a key
//! edge, by the readings of round seven). `SLOT`: the profile (1 typing, 0 gaming).

#![allow(clippy::cast_possible_truncation, clippy::doc_markdown)]

use std::hint::black_box;

use steno_common::early;
use steno_common::keymap::{Keyboard, Reports};
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::protocol::Request;
use steno_common::service::ProfileService;

fn main() {
    let env = |name: &str, default: u32| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (edges, first, slot) = (
        env("EDGES", 1_000_000),
        env("FIRST", 1) != 0,
        env("SLOT", 1),
    );
    let mut svc = ProfileService::from_pages(&[0xFF; 64], &[0xFF; 64]);
    let _ = svc.handle(&Request::ActivateProfile {
        slot: slot as u8,
        focus: true,
    });
    let mut kb = Keyboard::new();
    kb.switch_to(svc.active_keymap());
    let keys: Vec<usize> = ["R3C3", "R4C4", "R3C8", "R4C9", "R5C5"]
        .iter()
        .filter_map(|id| key_index(id))
        .collect();
    let mut depths = [0u16; NUM_KEYS];
    let mut prev = [false; NUM_KEYS];
    let mut held = Reports::default();
    let mut reports = 0u32;
    for n in 0..edges {
        let key = keys[(n / 2) as usize % keys.len()];
        depths[key] = if n % 2 == 0 { 1000 } else { 0 };
        svc.engine.process(&depths);
        if first {
            let pre = early::first(&mut svc, &mut kb, &prev, false, n / 8, &held);
            if let Some(mut r) = pre.report {
                r.keyboard.merge(svc.engine.taps());
                reports += u32::from(r != held);
                held = r;
            }
            black_box(&pre);
        }
        prev = *svc.engine.outputs();
    }
    println!(
        "{edges} key edges, {reports} reports that went first (FIRST={})",
        u8::from(first)
    );
}
