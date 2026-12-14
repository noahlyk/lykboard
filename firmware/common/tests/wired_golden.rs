//! The wired key path is byte-for-byte what it was before the wireless-only features (noise floor, two-scan press
//! confirm) existed: the key engine on a long, deterministic, busy depth stream gives a fixed output stream. The
//! golden numbers below were taken from the engine at commit b4f43c5, before those features were added; the test
//! runs the same stream through the engine as it is now (`wireless_engine.rs` also runs it after switching the
//! features on and off again).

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

use steno_common::engine::Engine;
use steno_common::hid::NkroReport;
use steno_common::keytable::NUM_KEYS;
use steno_common::profile::ProfileSet;

const SCANS: usize = 40_000;

struct Rng(u64);
impl Rng {
    const fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }
}

/// Depths of every key, scan after scan: keys press and release at random speeds, hover, and carry noise.
fn stream() -> impl Iterator<Item = [u16; NUM_KEYS]> {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut depth = [0i32; NUM_KEYS];
    let mut target = [0i32; NUM_KEYS];
    let mut speed = [1i32; NUM_KEYS];
    (0..SCANS).map(move |_| {
        let mut out = [0u16; NUM_KEYS];
        for i in 0..NUM_KEYS {
            if rng.next().is_multiple_of(150) {
                target[i] = if rng.next().is_multiple_of(3) {
                    0
                } else {
                    (rng.next() % 1001) as i32
                };
                speed[i] = 1 + (rng.next() % 40) as i32;
            }
            let step = speed[i];
            depth[i] += (target[i] - depth[i]).clamp(-step, step);
            let noise = (rng.next() % 17) as i32 - 8;
            out[i] = (depth[i] + noise).clamp(0, 1000) as u16;
        }
        out
    })
}

/// FNV-1a over every scan's key outputs and the keyboard report built from them.
pub fn run(mut e: Engine) -> (u64, u32, u32) {
    let (mut hash, mut presses, mut releases) = (0xcbf2_9ce4_8422_2325u64, 0u32, 0u32);
    let mut last = [false; NUM_KEYS];
    for d in stream() {
        let out = *e.process(&d);
        let mut report = NkroReport::default();
        for (i, &down) in out.iter().enumerate() {
            hash = (hash ^ u64::from(down)).wrapping_mul(0x0100_0000_01b3);
            if down {
                report.set(4 + (i % 100) as u8);
            }
            presses += u32::from(down && !last[i]);
            releases += u32::from(!down && last[i]);
            last[i] = down;
        }
        for b in report.0 {
            hash = (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    (hash, presses, releases)
}

/// Taken at commit b4f43c5 (engine without the wireless features).
pub const GOLDEN: (u64, u32, u32) = (12_592_233_363_907_565_530, 4674, 4647);

#[test]
fn the_wired_output_stream_is_unchanged() {
    let got = run(Engine::new(ProfileSet::defaults()));
    println!("{got:?}");
    assert!(
        got.1 > 1000 && got.2 > 1000,
        "the stream presses and releases keys"
    );
    assert_eq!(got, GOLDEN);
}
