//! HID descriptors and report builders.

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

use steno_common::hid::*;

/// Walks a report descriptor's short items and returns (input bits, output bits, collections balanced).
fn report_bits(desc: &[u8]) -> (u32, u32, bool) {
    let (mut size, mut count) = (0u32, 0u32);
    let (mut input, mut output) = (0u32, 0u32);
    let mut depth = 0i32;
    let mut i = 0;
    while i < desc.len() {
        let prefix = desc[i];
        let len = match prefix & 3 {
            3 => 4,
            n => n as usize,
        };
        let mut data = 0u32;
        for b in 0..len {
            data |= (desc[i + 1 + b] as u32) << (8 * b);
        }
        match prefix & 0xFC {
            0x74 => size = data,
            0x94 => count = data,
            0x80 => input += size * count,
            0x90 => output += size * count,
            0xA0 => depth += 1,
            0xC0 => depth -= 1,
            _ => {}
        }
        i += 1 + len;
    }
    (input, output, depth == 0)
}

#[test]
fn nkro_descriptor_matches_report_length() {
    let (inp, out, ok) = report_bits(NKRO_REPORT_DESCRIPTOR);
    assert!(ok);
    assert_eq!(inp, NKRO_REPORT_LEN as u32 * 8);
    assert_eq!(out, 8, "one LED byte");
    assert_eq!(NKRO_REPORT_LEN, 29);
}

#[test]
fn consumer_and_vendor_descriptors() {
    assert_eq!(
        report_bits(CONSUMER_REPORT_DESCRIPTOR),
        (CONSUMER_REPORT_LEN as u32 * 8, 0, true)
    );
    let v = VENDOR_REPORT_LEN as u32 * 8;
    assert_eq!(report_bits(VENDOR_REPORT_DESCRIPTOR), (v, v, true));
}

#[test]
fn nkro_bitmap_covers_every_usage_the_keymap_uses() {
    use steno_common::keymap::{Action, BASE, FN_LAYER};
    for a in BASE
        .iter()
        .copied()
        .chain(FN_LAYER.iter().flatten().copied())
    {
        if let Action::Key(u) = a {
            let mut r = NkroReport::default();
            assert!(r.set(u), "usage {u:#x} not representable");
            assert!(r.contains(u));
            assert_eq!(r.usages().collect::<Vec<_>>(), vec![u]);
        }
    }
}

#[test]
fn nkro_layout_bits() {
    let mut r = NkroReport::default();
    r.set(key::A); // 0x04 -> byte 1, bit 4
    r.set(key::F24); // 0x73 -> byte 1 + 14, bit 3
    r.set(key::RSHIFT); // modifier bit 5
    assert_eq!(r.0[1], 1 << 4);
    assert_eq!(r.0[1 + 14], 1 << 3);
    assert_eq!(r.0[0], 1 << 5);
    assert!(
        !r.set(0x00) && !r.set(0x03) && !r.set(0xE8),
        "reserved and out-of-range usages are refused"
    );
}

#[test]
fn random_sets_round_trip() {
    let mut rng = util::Rng::new(42);
    for _ in 0..500 {
        let mut want: Vec<u8> = (key::A..=NKRO_MAX_USAGE)
            .chain(key::LCTRL..=key::RGUI)
            .filter(|_| rng.bool())
            .collect();
        let mut r = NkroReport::default();
        for &u in &want {
            assert!(r.set(u));
        }
        let mut got: Vec<u8> = r.usages().collect();
        want.sort_unstable();
        got.sort_unstable();
        assert_eq!(got, want);
        let normal = want.iter().filter(|&&u| !key::is_modifier(u)).count();
        let b = r.to_boot();
        if normal > 6 {
            assert_eq!(&b.0[2..], &[key::ERROR_ROLLOVER; 6]);
        } else {
            assert_eq!(b.0[2..].iter().filter(|&&x| x != 0).count(), normal);
        }
    }
}

#[test]
fn consumer_report_bytes() {
    let c = ConsumerReport::new(consumer::AC_HOME);
    assert_eq!(c.0, [0x23, 0x02]);
    assert_eq!(c.usage(), 0x223);
}
