//! Profile and SOCD commands of the vendor HID protocol: round trips, exact bytes, malformed input.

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

use steno_common::keytable::NUM_KEYS;
use steno_common::profile::{KeyParams, NUM_SLOTS, ProfileError, field};
use steno_common::protocol::*;
use steno_common::socd::{MAX_SOCD_PAIRS, SocdMode, SocdPair};

fn all_requests() -> Vec<Request> {
    let params = KeyParams::gaming();
    vec![
        Request::ProfileInfo,
        Request::ActivateProfile {
            slot: 0,
            focus: false,
        },
        Request::ActivateProfile {
            slot: NUM_SLOTS as u8 - 1,
            focus: false,
        },
        Request::GetProfile { slot: 1, first: 0 },
        Request::GetProfile {
            slot: 2,
            first: NUM_KEYS as u8 - 1,
        },
        Request::GetSocd { slot: 3, pair: 0 },
        Request::GetSocd {
            slot: 0,
            pair: MAX_SOCD_PAIRS as u8 - 1,
        },
        Request::SetKeyParams {
            slot: 1,
            mask: field::ALL,
            target: Target::keys(&[5]),
            params,
        },
        Request::SetKeyParams {
            slot: 0,
            mask: field::ACTUATION,
            target: Target::all(),
            params,
        },
        Request::SetKeyParams {
            slot: 2,
            mask: field::RT_PRESS | field::RT_RELEASE,
            target: Target::keys(&[0, 1, 8, 75]),
            params,
        },
        Request::SetSocd {
            slot: 1,
            pair: 3,
            cfg: SocdPair {
                key_a: 12,
                key_b: 13,
                mode: SocdMode::DepthWins,
                hysteresis: 40,
            },
        },
        Request::SaveProfile { slot: 2 },
        Request::LoadDefaults { slot: 3 },
    ]
}

#[test]
fn requests_round_trip() {
    for r in all_requests() {
        let b = r.encode();
        assert_eq!(b.len(), REPORT_LEN);
        assert_eq!(Request::decode_checked(&b), Ok(r), "{r:?}");
        assert_eq!(Request::decode(&b), Some(r));
    }
}

#[test]
fn exact_request_bytes() {
    // The byte-level protocol in docs/hid-profiles.md; keep both in step.
    let b = Request::ActivateProfile {
        slot: 2,
        focus: false,
    }
    .encode();
    assert_eq!(&b[..3], &[0x41, 2, 0]);

    let b = Request::GetProfile { slot: 1, first: 8 }.encode();
    assert_eq!(&b[..4], &[0x42, 1, 8, 0]);

    let b = Request::SetSocd {
        slot: 1,
        pair: 2,
        cfg: SocdPair {
            key_a: 3,
            key_b: 4,
            mode: SocdMode::LastInputWins,
            hysteresis: 0x0102,
        },
    }
    .encode();
    assert_eq!(&b[..9], &[0x45, 1, 2, 3, 4, 2, 0x02, 0x01, 0]);

    let b = Request::SetKeyParams {
        slot: 0,
        mask: field::ACTUATION | field::RELEASE_POINT,
        target: Target::keys(&[7]),
        params: KeyParams {
            actuation: 0x0123,
            release_point: 0x0045,
            rapid_trigger: true,
            rt_auto: false,
            tune: false,
            rt_press: 0x0006,
            rt_release: 0x0007,
            top_deadzone: 0x0008,
            bottom_deadzone: 0x0009,
        },
    }
    .encode();
    assert_eq!(&b[..3], &[0x44, 0, 0b11]);
    assert_eq!(
        &b[3..16],
        &[0x23, 0x01, 0x45, 0x00, 6, 0, 7, 0, 8, 0, 9, 0, 0b01]
    );
    assert_eq!(b[16], 0x80, "key 7 = bit 7 of byte 0 of the bitmap");
    assert!(b[17..].iter().all(|&x| x == 0));

    let b = Request::SetKeyParams {
        slot: 0,
        mask: 1,
        target: Target::keys(&[0, 9]),
        params: KeyParams::typing(),
    }
    .encode();
    assert_eq!(&b[16..18], &[0b0000_0001, 0b0000_0010]);
}

#[test]
fn target_selection() {
    let mut out = [0usize; NUM_KEYS];
    assert_eq!(Target::keys(&[9]).indices(&mut out), 1);
    assert_eq!(out[0], 9);
    assert_eq!(Target::all().indices(&mut out), NUM_KEYS);
    assert_eq!(out[NUM_KEYS - 1], NUM_KEYS - 1);
    let n = Target::keys(&[40, 2, 2, 999]).indices(&mut out);
    assert_eq!(&out[..n], &[2, 40]);
}

#[test]
fn malformed_requests_get_a_status_never_a_panic() {
    let ok = Request::SetKeyParams {
        slot: 1,
        mask: field::ALL,
        target: Target::keys(&[5]),
        params: KeyParams::typing(),
    }
    .encode();
    let with = |edit: &dyn Fn(&mut [u8; REPORT_LEN])| {
        let mut b = ok;
        edit(&mut b);
        Request::decode_checked(&b)
    };
    assert_eq!(with(&|b| b[1] = NUM_SLOTS as u8), Err(Status::BadSlot));
    assert_eq!(with(&|b| b[1] = 255), Err(Status::BadSlot));
    assert_eq!(with(&|b| b[2] = 0), Err(Status::BadArgument), "empty mask");
    // bit 7 alone is the tuned mark (`gametune`): every bit of the mask is a field now
    assert!(with(&|b| b[2] = field::TUNE).is_ok());
    assert_eq!(
        with(&|b| b[15] = 0x80),
        Err(Status::BadArgument),
        "reserved flag"
    );
    assert_eq!(with(&|b| b[16] = 0), Err(Status::BadKey), "empty selection");
    // bitmap target
    let bm = |edit: &dyn Fn(&mut [u8; REPORT_LEN])| {
        let mut b = Request::SetKeyParams {
            slot: 0,
            mask: 1,
            target: Target::keys(&[1]),
            params: KeyParams::typing(),
        }
        .encode();
        edit(&mut b);
        Request::decode_checked(&b)
    };
    assert!(bm(&|_| {}).is_ok());
    assert_eq!(bm(&|b| b[16] = 0), Err(Status::BadKey), "empty selection");
    assert_eq!(
        bm(&|b| b[16 + BITMAP_BYTES - 1] |= 0x80),
        Err(Status::BadKey),
        "a bit beyond the last key"
    );

    // SOCD
    let sc = Request::SetSocd {
        slot: 0,
        pair: 0,
        cfg: SocdPair {
            key_a: 1,
            key_b: 2,
            mode: SocdMode::Neutral,
            hysteresis: 0,
        },
    }
    .encode();
    let sd = |edit: &dyn Fn(&mut [u8; REPORT_LEN])| {
        let mut b = sc;
        edit(&mut b);
        Request::decode_checked(&b)
    };
    assert_eq!(sd(&|b| b[2] = MAX_SOCD_PAIRS as u8), Err(Status::BadPair));
    assert_eq!(sd(&|b| b[3] = NUM_KEYS as u8), Err(Status::BadKey));
    assert_eq!(sd(&|b| b[4] = 200), Err(Status::BadKey));
    assert_eq!(sd(&|b| b[5] = 5), Err(Status::BadArgument), "mode");
    assert_eq!(sd(&|b| b[5] = 255), Err(Status::BadArgument));
    assert_eq!(sd(&|b| b[1] = 9), Err(Status::BadSlot));

    assert_eq!(
        Request::decode_checked(&[cmd::GET_PROFILE, 1, NUM_KEYS as u8]),
        Err(Status::BadKey)
    );
    assert_eq!(
        Request::decode_checked(&[cmd::GET_SOCD, 0, MAX_SOCD_PAIRS as u8]),
        Err(Status::BadPair)
    );
    assert_eq!(
        Request::decode_checked(&[cmd::SAVE_PROFILE, 4]),
        Err(Status::BadSlot)
    );
    assert_eq!(
        Request::decode_checked(&[cmd::LOAD_DEFAULTS, 200]),
        Err(Status::BadSlot)
    );
    assert_eq!(
        Request::decode_checked(&[cmd::ACTIVATE_PROFILE, 4]),
        Err(Status::BadSlot)
    );
}

#[test]
fn truncated_and_unknown_requests() {
    assert_eq!(Request::decode_checked(&[]), Err(Status::UnknownCommand));
    assert_eq!(
        Request::decode_checked(&[0x7F]),
        Err(Status::UnknownCommand)
    );
    assert_eq!(
        Request::decode_checked(&[0x00; 64]),
        Err(Status::UnknownCommand)
    );
    assert_eq!(
        Request::decode_checked(&[0xFF; 64]),
        Err(Status::UnknownCommand)
    );
    // every known command with its arguments cut short
    for r in all_requests() {
        let full = r.encode();
        for len in 1..REPORT_LEN {
            // only the meaningful bytes matter: cutting into zero padding is still a complete request
            let cut = &full[..len];
            let res = Request::decode_checked(cut);
            if let Ok(back) = res {
                assert_eq!(back, r, "a shorter prefix decoded to something else");
            }
        }
        assert_eq!(
            Request::decode_checked(&full[..1]).is_ok(),
            matches!(r, Request::ProfileInfo),
            "{r:?}: only argument-less commands decode from one byte"
        );
    }
    assert_eq!(
        Request::decode_checked(&[cmd::KEY_STATUS]),
        Err(Status::BadArgument)
    );
    assert_eq!(
        Request::decode_checked(&[cmd::GET_PROFILE, 0]),
        Err(Status::BadArgument)
    );
}

#[test]
fn random_bytes_never_panic_and_decode_stably() {
    let mut rng = util::Rng::new(0x5EED);
    let known = [
        cmd::INFO,
        cmd::KEY_STATUS,
        cmd::PROFILE_INFO,
        cmd::ACTIVATE_PROFILE,
        cmd::GET_PROFILE,
        cmd::GET_SOCD,
        cmd::SET_KEY_PARAMS,
        cmd::SET_SOCD,
        cmd::SAVE_PROFILE,
        cmd::LOAD_DEFAULTS,
    ];
    let mut decoded = 0;
    for i in 0..200_000 {
        let len = rng.range(0, 70) as usize;
        let mut b: Vec<u8> = (0..len).map(|_| rng.range(0, 255) as u8).collect();
        if i % 2 == 0 && !b.is_empty() {
            b[0] = known[rng.range(0, known.len() as i64 - 1) as usize];
            // mostly plausible small values so that valid requests turn up too
            for x in b.iter_mut().skip(1).step_by(3) {
                *x %= 6;
            }
        }
        if let Ok(r) = Request::decode_checked(&b) {
            decoded += 1;
            // a decoded request re-encodes to something that decodes to the same request
            assert_eq!(Request::decode_checked(&r.encode()), Ok(r));
        }
    }
    assert!(
        decoded > 1000,
        "the fuzz reached valid requests ({decoded})"
    );
}

#[test]
fn responses_round_trip() {
    let i = Response::ProfileInfo(ProfileInfo {
        protocol: PROTOCOL_VERSION,
        slots: NUM_SLOTS as u8,
        active: 2,
        boot: 1,
        num_keys: NUM_KEYS as u8,
        max_pairs: MAX_SOCD_PAIRS as u8,
        page_error: 2,
        key_params_len: 13,
    });
    assert_eq!(Response::decode(cmd::PROFILE_INFO, &i.encode()), Some(i));

    let mut keys = [KeyParams::typing(); KEYS_PER_PROFILE_READ];
    keys[1] = KeyParams::steno();
    keys[3] = KeyParams::gaming();
    let p = Response::ProfileKeys {
        slot: 2,
        first: 72,
        count: 4,
        keys,
    };
    assert_eq!(Response::decode(cmd::GET_PROFILE, &p.encode()), Some(p));

    let s = Response::Socd {
        slot: 1,
        pair: 5,
        cfg: SocdPair {
            key_a: 70,
            key_b: 71,
            mode: SocdMode::FirstInputWins,
            hysteresis: 999,
        },
    };
    assert_eq!(Response::decode(cmd::GET_SOCD, &s.encode()), Some(s));

    for status in [
        Status::BadSlot,
        Status::BadKey,
        Status::BadParams,
        Status::BadPair,
        Status::BadSocd,
        Status::FlashError,
    ] {
        let a = Response::Ack {
            cmd: cmd::SET_KEY_PARAMS,
            status,
            detail: 17,
        };
        assert_eq!(Response::decode(cmd::SET_KEY_PARAMS, &a.encode()), Some(a));
    }
    let ok = Response::Ack {
        cmd: cmd::SAVE_PROFILE,
        status: Status::Ok,
        detail: 0,
    };
    assert_eq!(Response::decode(cmd::SAVE_PROFILE, &ok.encode()), Some(ok));
}

#[test]
fn exact_response_bytes() {
    let b = Response::ProfileInfo(ProfileInfo {
        protocol: 2,
        slots: 4,
        active: 1,
        boot: 3,
        num_keys: 76,
        max_pairs: 8,
        page_error: 0,
        key_params_len: 13,
    })
    .encode();
    assert_eq!(&b[..10], &[0x40, 0, 2, 4, 1, 3, 76, 8, 0, 13]);

    let b = Response::Socd {
        slot: 1,
        pair: 2,
        cfg: SocdPair {
            key_a: 3,
            key_b: 4,
            mode: SocdMode::DepthWins,
            hysteresis: 0x0102,
        },
    }
    .encode();
    assert_eq!(&b[..10], &[0x43, 0, 1, 2, 3, 4, 4, 0, 0x02, 0x01]);

    let b = Response::ProfileKeys {
        slot: 2,
        first: 4,
        count: 1,
        keys: [KeyParams::steno(); KEYS_PER_PROFILE_READ],
    }
    .encode();
    assert_eq!(&b[..5], &[0x42, 0, 2, 4, 1]);
    assert_eq!(&b[5..18], &KeyParams::steno().encode());
}

#[test]
fn malformed_responses_are_rejected() {
    let good = Response::ProfileKeys {
        slot: 0,
        first: 0,
        count: 4,
        keys: [KeyParams::typing(); KEYS_PER_PROFILE_READ],
    }
    .encode();
    let mut b = good;
    b[4] = 5; // more keys than fit
    assert_eq!(Response::decode(cmd::GET_PROFILE, &b), None);
    let mut b = good;
    b[5 + 12] = 0x80; // reserved flag bit
    assert_eq!(Response::decode(cmd::GET_PROFILE, &b), None);
    assert_eq!(
        Response::decode(cmd::GET_PROFILE, &good[..40]),
        None,
        "short"
    );
    assert_eq!(
        Response::decode(cmd::GET_SOCD, &good),
        None,
        "other command"
    );
    let mut s = Response::Socd {
        slot: 0,
        pair: 0,
        cfg: SocdPair::default(),
    }
    .encode();
    s[6] = 9; // mode
    assert_eq!(Response::decode(cmd::GET_SOCD, &s), None);
}

#[test]
fn responses_decode_without_panic_on_random_bytes() {
    let mut rng = util::Rng::new(77);
    for c in [
        cmd::INFO,
        cmd::KEY_STATUS,
        cmd::CAL_PROGRESS,
        cmd::PROFILE_INFO,
        cmd::GET_PROFILE,
        cmd::GET_SOCD,
        cmd::SET_KEY_PARAMS,
    ] {
        for _ in 0..20_000 {
            let len = rng.range(0, 70) as usize;
            let mut b: Vec<u8> = (0..len).map(|_| rng.range(0, 255) as u8).collect();
            if !b.is_empty() {
                b[0] = c;
            }
            if b.len() > 1 {
                b[1] = rng.range(0, 2) as u8;
            }
            let _ = Response::decode(c, &b);
        }
    }
}

#[test]
fn profile_errors_map_to_distinct_statuses() {
    assert_eq!(
        profile_error_status(ProfileError::BadSlot),
        (Status::BadSlot, 0)
    );
    assert_eq!(
        profile_error_status(ProfileError::BadKey(77)),
        (Status::BadKey, 77)
    );
    assert_eq!(
        profile_error_status(ProfileError::BadParams(5, "x")),
        (Status::BadParams, 5)
    );
    assert_eq!(
        profile_error_status(ProfileError::BadPair),
        (Status::BadPair, 0)
    );
    assert_eq!(
        profile_error_status(ProfileError::BadSocd),
        (Status::BadSocd, 0)
    );
}

#[test]
fn status_codes_are_stable() {
    for (v, s) in [
        (0, Status::Ok),
        (1, Status::UnknownCommand),
        (2, Status::WrongPhase),
        (3, Status::KeysMissing),
        (4, Status::FlashError),
        (5, Status::BadArgument),
        (6, Status::BadSlot),
        (7, Status::BadKey),
        (8, Status::BadParams),
        (9, Status::BadPair),
        (10, Status::BadSocd),
        (11, Status::BadExtras),
        // protocol 5
        (12, Status::Overridden),
        (13, Status::BadAction),
        (14, Status::BadLayer),
        (15, Status::NoBrain),
        (16, Status::Busy),
        (17, Status::BrainRefused),
        (18, Status::Timeout),
    ] {
        assert_eq!(Status::from_u8(v), Some(s));
        assert_eq!(s as u8, v);
    }
    assert_eq!(Status::from_u8(19), None);
    assert_eq!(PROTOCOL_VERSION, 10);
    // The tag-team statuses are these numbers
    use steno_protocol::tagteam::status as tt;
    for (s, v) in [
        (Status::Ok, tt::OK),
        (Status::UnknownCommand, tt::UNKNOWN_COMMAND),
        (Status::WrongPhase, tt::WRONG_PHASE),
        (Status::BadArgument, tt::BAD_ARGUMENT),
        (Status::NoBrain, tt::NO_BRAIN),
        (Status::Busy, tt::BUSY),
        (Status::BrainRefused, tt::BRAIN),
        (Status::Timeout, tt::TIMEOUT),
    ] {
        assert_eq!(s as u8, v);
    }
}

#[test]
fn command_codes_are_stable() {
    assert_eq!(cmd::PROFILE_INFO, 0x40);
    assert_eq!(cmd::ACTIVATE_PROFILE, 0x41);
    assert_eq!(cmd::GET_PROFILE, 0x42);
    assert_eq!(cmd::GET_SOCD, 0x43);
    assert_eq!(cmd::SET_KEY_PARAMS, 0x44);
    assert_eq!(cmd::SET_SOCD, 0x45);
    assert_eq!(cmd::SAVE_PROFILE, 0x46);
    assert_eq!(cmd::LOAD_DEFAULTS, 0x47);
}

#[test]
fn activate_carries_the_focus_flag_in_byte_2() {
    let r = Request::ActivateProfile {
        slot: 1,
        focus: true,
    };
    let mut b = r.encode();
    assert_eq!(b[..3], [cmd::ACTIVATE_PROFILE, 1, 1]);
    assert_eq!(Request::decode_checked(&b), Ok(r));
    b[2] = 2;
    assert!(Request::decode_checked(&b).is_err());
}
