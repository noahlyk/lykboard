//! The depth-aware stroke settings: wire format, service session and the saved page.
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

use steno_common::profile::*;
use steno_common::protocol::*;
use steno_common::service::{Handled, ProfileService};
use steno_common::strokecfg::{DepthStrokeCfg, PARAMS_LEN};

const fn on() -> DepthStrokeCfg {
    let mut c = DepthStrokeCfg::OFF;
    c.enabled = true;
    c
}

fn reply(h: Handled) -> Response {
    match h {
        Handled::Reply(r) => r,
        other => panic!("{other:?}"),
    }
}

#[test]
fn requests_and_responses_round_trip() {
    for r in [
        Request::GetStroke { slot: 2 },
        Request::SetStroke {
            slot: 2,
            cfg: on(),
            reset: false,
        },
        Request::SetStroke {
            slot: 3,
            cfg: DepthStrokeCfg::OFF,
            reset: true,
        },
    ] {
        assert_eq!(Request::decode_checked(&r.encode()), Ok(r));
    }
    let r = Response::Stroke { slot: 2, cfg: on() };
    assert_eq!(Response::decode(cmd::GET_STROKE, &r.encode()), Some(r));
}

#[test]
fn the_plover_mode_travels_in_parameter_byte_1_and_is_kept_by_the_service() {
    use steno_common::plover::Mode;
    for mode in [Mode::Off, Mode::Mirror, Mode::Machine] {
        let mut cfg = on();
        cfg.plover = mode;
        let r = Request::SetStroke {
            slot: 2,
            cfg,
            reset: false,
        };
        let b = r.encode();
        assert_eq!(b[0], cmd::SET_STROKE);
        assert_eq!(b[2..4], [1, mode as u8], "flags, then the Plover HID mode");
        assert_eq!(Request::decode_checked(&b), Ok(r));
        let a = Response::Stroke { slot: 2, cfg };
        assert_eq!(a.encode()[3..5], [1, mode as u8]);
        assert_eq!(Response::decode(cmd::GET_STROKE, &a.encode()), Some(a));
    }
    // the service keeps it per slot, a reach edit does not touch it, and it reaches the page
    let mut svc = ProfileService::from_page(&[0xFF; PAGE_BYTES]);
    let mut cfg = DepthStrokeCfg::OFF;
    cfg.plover = Mode::Machine;
    svc.handle(&Request::SetStroke {
        slot: 2,
        cfg,
        reset: false,
    });
    let mut vals = [0u8; REACH_CHUNK];
    vals[0] = 61;
    svc.handle(&Request::SetReach {
        slot: 2,
        first: 0,
        count: 1,
        values: vals,
    });
    assert_eq!(svc.engine.slot(2).unwrap().stroke.plover, Mode::Machine);
    assert_eq!(svc.engine.slot(1).unwrap().stroke.plover, Mode::Off);
    let Handled::Save { slot } = svc.handle(&Request::SaveProfile { slot: 2 }) else {
        panic!()
    };
    let back = ProfileSet::deserialize(&svc.plan_save(slot, None).unwrap().serialize()).unwrap();
    assert_eq!(back.slots[2].stroke.plover, Mode::Machine);
    // loading the defaults puts it back to off
    svc.handle(&Request::LoadDefaults { slot: 2 });
    assert_eq!(svc.engine.slot(2).unwrap().stroke.plover, Mode::Off);
}

#[test]
fn bad_stroke_requests_get_a_status() {
    let good = Request::SetStroke {
        slot: 2,
        cfg: on(),
        reset: false,
    }
    .encode();
    // slot out of range
    let mut raw = good;
    raw[1] = NUM_SLOTS as u8;
    assert!(Request::decode_checked(&raw).is_err());
    // a value that does not validate (stop time 0), an unknown flag, a reserved byte, the reset byte
    // (parameter byte 1 is the Plover HID mode: 1 is valid, 3 is not)
    for (at, v) in [(3, 3u8), (4, 1), (2, 2), (2 + 14, 1), (2 + PARAMS_LEN, 2)] {
        let mut raw = good;
        raw[at] = v;
        assert!(Request::decode_checked(&raw).is_err(), "byte {at} = {v}");
    }
}

#[test]
fn service_edits_save_and_reset() {
    let mut svc = ProfileService::from_page(&[0xFF; PAGE_BYTES]);
    // read: off by default
    assert_eq!(
        reply(svc.handle(&Request::GetStroke { slot: 2 })),
        Response::Stroke {
            slot: 2,
            cfg: DepthStrokeCfg::OFF
        }
    );
    assert!(!svc.engine.take_stroke_reset());
    assert_eq!(
        reply(svc.handle(&Request::SetStroke {
            slot: 2,
            cfg: on(),
            reset: true
        })),
        Response::Ack {
            cmd: cmd::SET_STROKE,
            status: Status::Ok,
            detail: 0
        }
    );
    assert!(svc.engine.take_stroke_reset());
    assert!(!svc.engine.take_stroke_reset(), "once");
    assert_eq!(
        reply(svc.handle(&Request::GetStroke { slot: 2 })),
        Response::Stroke { slot: 2, cfg: on() }
    );
    // other slots untouched
    assert_eq!(svc.engine.slot(1).unwrap().stroke, DepthStrokeCfg::OFF);
    // a bad slot is refused
    assert!(matches!(
        reply(svc.handle(&Request::GetStroke { slot: 9 })),
        Response::Ack {
            status: Status::BadSlot,
            ..
        }
    ));
    // saved with the slot and back from the page
    let Handled::Save { slot } = svc.handle(&Request::SaveProfile { slot: 2 }) else {
        panic!()
    };
    let page = svc.plan_save(slot, None).unwrap().serialize();
    let back = ProfileSet::deserialize(&page).unwrap();
    assert_eq!(back.slots[2].stroke, on());
    // the reach is kept by a parameter edit, set on its own, and saved
    let mut vals = [0u8; REACH_CHUNK];
    vals[0] = 61;
    vals[1] = 99;
    assert_eq!(
        reply(svc.handle(&Request::SetReach {
            slot: 2,
            first: 3,
            count: 2,
            values: vals
        })),
        Response::Ack {
            cmd: cmd::SET_REACH,
            status: Status::Ok,
            detail: 0
        }
    );
    svc.handle(&Request::SetStroke {
        slot: 2,
        cfg: on(),
        reset: false,
    });
    let Response::Reach { values, count, .. } =
        reply(svc.handle(&Request::GetReach { slot: 2, first: 0 }))
    else {
        panic!()
    };
    assert_eq!((count as usize, values[3], values[4]), (40, 61, 99));
    let mut bad = vals;
    bad[0] = 10;
    let raw = Request::SetReach {
        slot: 2,
        first: 0,
        count: 1,
        values: bad,
    }
    .encode();
    assert!(Request::decode_checked(&raw).is_err());
    assert_eq!(back.slots[0].stroke, DepthStrokeCfg::OFF);
    // load defaults turns it off again
    svc.handle(&Request::LoadDefaults { slot: 2 });
    assert_eq!(svc.engine.slot(2).unwrap().stroke, DepthStrokeCfg::OFF);
}
