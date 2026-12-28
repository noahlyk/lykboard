//! LED commands 0xC0-0xCF: encoding, validation, applying a partial set.

#![allow(clippy::many_single_char_names, clippy::missing_const_for_fn)]
use steno_common::protocol::{REPORT_LEN, Status};
use steno_common::protocol_led::*;
use steno_leds::color::Rgb;
use steno_leds::config::{LedConfig, Mode, Sync};

fn set(mask: u8, f: impl FnOnce(&mut LedConfig)) -> [u8; REPORT_LEN] {
    let mut cfg = LedConfig::DEFAULT;
    f(&mut cfg);
    Request::Set {
        mask,
        cfg,
        colors: 0b0100,
    }
    .encode()
}

#[test]
fn requests_round_trip() {
    for r in [
        Request::Get,
        Request::Save,
        Request::Defaults,
        Request::Test(1),
        Request::Test(TEST_STOP),
        Request::DepthView(true),
        Request::DepthView(false),
    ] {
        assert_eq!(Request::decode(&r.encode()), Ok(r));
    }
    let mut cfg = LedConfig::DEFAULT;
    cfg.brightness = 33;
    cfg.mode = Mode::Breathe;
    cfg.sync = Sync::Free;
    cfg.cap_ma = 100;
    cfg.idle_minutes = 0;
    cfg.enabled = false;
    cfg.colors[2] = Rgb::new(9, 8, 7);
    cfg.steno_look = false;
    let r = Request::Set {
        mask: field::ALL,
        cfg,
        colors: 0b0100,
    };
    assert_eq!(Request::decode(&r.encode()), Ok(r));
}

#[test]
fn bad_values_say_which_byte() {
    let bad = |b: [u8; REPORT_LEN]| Request::decode(&b).unwrap_err();
    // the steno look's byte is 0 (on, also what a tool from before it sends) or 1 (off)
    let mut b = set(field::STENO_LOOK, |_| {});
    b[28] = 2;
    assert_eq!(bad(b), (Status::BadArgument, 28));
    let mut b = set(field::ENABLED, |_| {});
    b[2] = 2;
    assert_eq!(bad(b), (Status::BadArgument, 2));
    let mut b = set(field::MODE, |_| {});
    b[4] = 9;
    assert_eq!(bad(b), (Status::BadArgument, 4));
    let mut b = set(field::SYNC, |_| {});
    b[6] = 2;
    assert_eq!(bad(b), (Status::BadArgument, 6));
    let mut b = set(field::COLORS, |_| {});
    b[9] = 0;
    assert_eq!(bad(b), (Status::BadArgument, 9));
    b[9] = 0x10;
    assert_eq!(bad(b), (Status::BadArgument, 9));
    let mut b = [0u8; REPORT_LEN];
    b[0] = cmd::TEST;
    b[1] = 7;
    assert_eq!(bad(b), (Status::BadArgument, 1));
    // a value that is wrong but not selected is not looked at
    let mut b = set(field::BRIGHTNESS, |c| c.brightness = 5);
    b[4] = 99;
    assert!(Request::decode(&b).is_ok());
    let mut b = [0u8; REPORT_LEN];
    b[0] = cmd::DEPTH_VIEW;
    b[1] = 2;
    assert_eq!(bad(b), (Status::BadArgument, 1));
    // the rest of the range is not ours
    let mut b = [0u8; REPORT_LEN];
    b[0] = 0xC6;
    assert_eq!(bad(b), (Status::UnknownCommand, 0));
}

#[test]
fn a_partial_set_changes_only_what_it_names() {
    let mut cfg = LedConfig::DEFAULT;
    let req = Request::decode(&set(field::BRIGHTNESS | field::COLORS, |c| {
        c.brightness = 70;
        c.mode = Mode::Dark;
        c.colors[2] = Rgb::new(1, 2, 3);
        c.colors[0] = Rgb::new(4, 4, 4);
    }))
    .unwrap();
    let Request::Set {
        mask,
        cfg: new,
        colors,
    } = req
    else {
        panic!()
    };
    apply(&mut cfg, mask, &new, colors);
    let mut want = LedConfig::DEFAULT;
    want.brightness = 70;
    want.colors[2] = Rgb::new(1, 2, 3);
    assert_eq!(cfg, want, "mode and colour 0 stay: not selected");
}

/// keymux's settings sync and old config files may still send brightness 255 and a 250 mA cap: the request is taken
/// (nothing else in it is lost), and the two values are clamped to what the board keeps.
#[test]
fn a_set_over_the_limits_is_clamped_not_refused() {
    let req = Request::decode(&set(field::ALL, |c| {
        c.brightness = 255;
        c.cap_ma = 250;
        c.mode = Mode::Solid;
    }))
    .expect("taken");
    let Request::Set {
        mask,
        cfg: new,
        colors,
    } = req
    else {
        panic!()
    };
    let mut cfg = LedConfig::DEFAULT;
    apply(&mut cfg, mask, &new, colors);
    assert_eq!(cfg.brightness, LedConfig::MAX_BRIGHTNESS);
    assert_eq!(u32::from(cfg.cap_ma), steno_leds::power::MAX_TOTAL_MA);
    assert_eq!(cfg.mode, Mode::Solid);
    assert!(cfg.valid());
    for cap in [0u16, 99, 120, 121, 251, u16::MAX] {
        let r = Request::decode(&set(field::CAP, |c| c.cap_ma = cap)).unwrap();
        let Request::Set {
            mask,
            cfg: new,
            colors,
        } = r
        else {
            panic!()
        };
        let mut cfg = LedConfig::DEFAULT;
        apply(&mut cfg, mask, &new, colors);
        assert_eq!(
            u32::from(cfg.cap_ma),
            u32::from(cap).min(steno_leds::power::MAX_TOTAL_MA)
        );
    }
}

#[test]
fn status_round_trips() {
    let s = LedStatus {
        cfg: LedConfig::DEFAULT,
        flags: flag::POWERED | flag::SENDING | flag::UNSAVED,
        ma: 123,
        limit: 200,
        slot: 2,
    };
    for c in [cmd::GET, cmd::SET] {
        let b = s.encode(c);
        assert_eq!(b[0], c);
        assert_eq!(b[1], 0);
        assert_eq!(LedStatus::decode(&b), Some(s));
    }
    let mut b = s.encode(cmd::GET);
    b[1] = 5;
    assert_eq!(LedStatus::decode(&b), None);
}
