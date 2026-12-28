//! Vendor HID protocol encoding.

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
use steno_common::calib::{PageError, Phase};
use steno_common::protocol::*;

#[test]
fn requests_round_trip() {
    let all = [
        Request::Info,
        Request::KeyStatus { first: 0 },
        Request::KeyStatus { first: 75 },
        Request::CalRest,
        Request::CalPress,
        Request::CalProgress,
        Request::CalSave { partial: false },
        Request::CalSave { partial: true },
        Request::CalAbort,
        Request::CalReset,
        Request::Bootloader,
    ];
    for r in all {
        let b = r.encode();
        assert_eq!(b.len(), REPORT_LEN);
        assert_eq!(Request::decode(&b), Some(r));
    }
    assert_eq!(Request::decode(&[0x7F; 64]), None);
    assert_eq!(Request::decode(&[]), None);
}

#[test]
fn responses_round_trip() {
    let mut version = [0u8; 24];
    version[..5].copy_from_slice(b"0.1.0");
    let info = Response::Info(Info {
        protocol: PROTOCOL_VERSION,
        num_keys: 76,
        num_mux: 10,
        table_hash: 0xDEAD_BEEF,
        page_error: 2,
        scan_ns_calc: 64_000,
        scan_ns_measured: 61_234,
        scan_errors: 0x0102_0304,
        actuation: 400,
        rt_press: 60,
        rt_release: 60,
        rapid_trigger: true,
        version,
    });
    assert_eq!(Response::decode(cmd::INFO, &info.encode()), Some(info));

    let mut keys = [KeyStatus::default(); KEYS_PER_STATUS];
    for (i, k) in keys.iter_mut().enumerate() {
        *k = KeyStatus {
            raw: 2000 + i as u16,
            distance: 10 * i as u16,
            rest: 1990,
            bottom: 3100,
            noise: 7,
            noise_bottom: 19 + i as u16,
            flags: flag::CALIBRATED | (i as u8 & 1),
            flags2: if i == 2 { flag2::NO_SWITCH } else { 0 },
        };
    }
    let ks = Response::KeyStatus {
        first: 70,
        count: 4,
        keys,
    };
    assert_eq!(Response::decode(cmd::KEY_STATUS, &ks.encode()), Some(ks));

    let mut done = [0u8; BITMAP_BYTES];
    done[9] = 0b1000;
    let p = Response::Progress(Progress {
        phase: Phase::Press,
        rest_samples: 8000,
        rest_target: 8000,
        keys_done: 1,
        done,
    });
    let back = Response::decode(cmd::CAL_PROGRESS, &p.encode()).unwrap();
    assert_eq!(back, p);
    if let Response::Progress(p) = back {
        assert!(p.is_done(75) && !p.is_done(74));
    }

    let ack = Response::Ack {
        cmd: cmd::CAL_SAVE,
        status: Status::KeysMissing,
        detail: 12,
    };
    assert_eq!(Response::decode(cmd::CAL_SAVE, &ack.encode()), Some(ack));
    let ok = Response::Ack {
        cmd: cmd::CAL_RESET,
        status: Status::Ok,
        detail: 0,
    };
    assert_eq!(Response::decode(cmd::CAL_RESET, &ok.encode()), Some(ok));
}

#[test]
fn error_status_and_mismatch() {
    // an error answer to INFO decodes as Ack, not as garbage Info
    let e = Response::Ack {
        cmd: cmd::INFO,
        status: Status::UnknownCommand,
        detail: 0,
    }
    .encode();
    assert!(matches!(
        Response::decode(cmd::INFO, &e),
        Some(Response::Ack {
            status: Status::UnknownCommand,
            ..
        })
    ));
    // answer to another command is ignored
    assert_eq!(Response::decode(cmd::KEY_STATUS, &e), None);
    // short report
    assert_eq!(Response::decode(cmd::INFO, &e[..10]), None);
    // bad status byte
    let mut b = e;
    b[1] = 200;
    assert_eq!(Response::decode(cmd::INFO, &b), None);
}

#[test]
fn page_error_codes_are_distinct_and_described() {
    let errs = [
        None,
        Some(PageError::TooShort),
        Some(PageError::Erased),
        Some(PageError::BadMagic),
        Some(PageError::BadVersion(9)),
        Some(PageError::KeyCount(1)),
        Some(PageError::TableMismatch),
        Some(PageError::BadCrc),
        Some(PageError::BadEntry(3)),
    ];
    let codes: Vec<u8> = errs.iter().map(|e| page_error_code(*e)).collect();
    for (i, c) in codes.iter().enumerate() {
        assert_eq!(*c as usize, i);
        assert_ne!(page_error_text(*c), "unknown");
    }
}

#[test]
fn an_answer_to_other_parameters_is_not_this_requests_answer() {
    use steno_common::protocol_keymap as km;
    use steno_common::protocol_knob as knob;

    let status = |first| {
        Response::KeyStatus {
            first,
            count: 4,
            keys: [KeyStatus::default(); KEYS_PER_STATUS],
        }
        .encode()
    };
    let ask = Request::KeyStatus { first: 8 }.encode();
    assert!(answers(&ask, &status(8)));
    assert!(!answers(&ask, &status(48)), "another program's page");
    // a wipe's Ack names its key, so another program's wipe of another key is not ours
    let wipe = |detail| {
        Response::Ack {
            cmd: cmd::CAL_WIPE,
            status: Status::Ok,
            detail,
        }
        .encode()
    };
    let one = Request::CalWipe { key: Some(12) }.encode();
    assert!(answers(&one, &wipe(12)) && !answers(&one, &wipe(0xFF)));
    let all = Request::CalWipe { key: None }.encode();
    assert!(answers(&all, &wipe(0xFF)) && !answers(&all, &wipe(12)));
    // a refusal repeats no parameters, and another command is never the answer
    let refused = Response::Ack {
        cmd: cmd::KEY_STATUS,
        status: Status::BadArgument,
        detail: 0,
    };
    assert!(answers(&ask, &refused.encode()));
    assert!(!answers(&Request::Info.encode(), &status(8)));

    let keymap = |layer, first| {
        km::Response::Keymap {
            slot: 1,
            layer,
            first,
            count: 1,
            actions: [steno_common::keymap::Action::NoOp; km::ACTIONS_PER_REPORT],
        }
        .encode()
    };
    let ask = km::Request::GetKeymap {
        slot: 1,
        layer: 2,
        first: 14,
    }
    .encode();
    assert!(answers(&ask, &keymap(2, 14)));
    assert!(!answers(&ask, &keymap(3, 14)) && !answers(&ask, &keymap(2, 0)));

    let speeds = |first| {
        knob::Response::Speeds {
            first,
            count: 1,
            speeds: [0; knob::SPEEDS_PER_REPORT],
        }
        .encode()
    };
    let ask = knob::Request::Speeds(60).encode();
    assert!(answers(&ask, &speeds(60)) && !answers(&ask, &speeds(0)));
}
