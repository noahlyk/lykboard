//! The pieces of auto calibration outside the learner: the `AUTO` page entry, the page written from a calibration in
//! use, the learn status and wipe commands on the wire, the learner state flag bits, the millimetre mapping.

#![allow(clippy::cast_possible_truncation)]

use steno_common::calib::{CalPage, Calibration, KeyCal, KeyCalibration, PageError};
use steno_common::keytable::NUM_KEYS;
use steno_common::learn::LearnState;
use steno_common::protocol::{KEYS_PER_LEARN, LearnEntry, Request, Response, Status, cmd, flag};
use steno_common::settings::{TRAVEL_FULL, TRAVEL_MM100, travel_from_mm100, travel_mm100};

const CAL: KeyCal = KeyCal {
    rest: 1600,
    bottom: 400,
    noise: 11,
    noise_bottom: 20,
};

#[test]
fn a_page_with_auto_entries_learns_those_keys_from_the_power_up_rest() {
    let mut keys = [CAL; NUM_KEYS];
    keys[3] = KeyCal::AUTO;
    keys[4] = KeyCal::DISABLED;
    keys[5] = KeyCal::AUTO;
    let bytes = CalPage { keys, radio: false }.serialize();
    let mut rest = [1600u16; NUM_KEYS];
    rest[5] = 900; // not a fitted sensor's rest this power-up
    let cal = Calibration::load(&bytes, &rest, &[4; NUM_KEYS]);
    assert!(cal.is_calibrated());
    assert_eq!(cal.keys[0], KeyCalibration::Calibrated(CAL));
    assert_eq!(cal.keys[3], KeyCalibration::Fallback { rest: 1600 });
    assert_eq!(cal.keys[4], KeyCalibration::Disabled);
    assert_eq!(cal.keys[5], KeyCalibration::Disabled);
}

#[test]
fn the_stored_page_keeps_locked_keys_marks_learning_ones_auto_and_only_stored_disables() {
    let mut boot = [1600u16; NUM_KEYS];
    boot[7] = 100; // dead this power-up only
    let mut cal = Calibration::fallback(&boot, &[4; NUM_KEYS], PageError::Erased);
    cal.keys[2] = KeyCalibration::Calibrated(CAL);
    let mut stored_keys = [KeyCal::AUTO; NUM_KEYS];
    stored_keys[9] = KeyCal::DISABLED;
    let stored = CalPage {
        keys: stored_keys,
        radio: false,
    };
    cal.keys[9] = KeyCalibration::Disabled;
    let page = CalPage::of_calibration(&cal, Some(&stored));
    assert_eq!(page.keys[2], CAL);
    assert!(page.keys[0].auto());
    assert!(
        page.keys[7].auto(),
        "disabled for this power-up only: learns next time"
    );
    assert!(
        page.keys[9].disabled(),
        "the manual calibration found no sensor"
    );
    // and it reads back
    assert_eq!(CalPage::deserialize(&page.serialize()), Ok(page));
}

#[test]
fn learn_status_and_wipe_round_trip() {
    for r in [
        Request::LearnStatus { first: 0 },
        Request::LearnStatus { first: 75 },
        Request::CalWipe { key: None },
        Request::CalWipe { key: Some(12) },
    ] {
        assert_eq!(Request::decode(&r.encode()), Some(r));
    }
    let mut b = Request::LearnStatus { first: 0 }.encode();
    b[1] = NUM_KEYS as u8;
    assert_eq!(Request::decode_checked(&b), Err(Status::BadArgument));
    let mut b = Request::CalWipe { key: None }.encode();
    b[1] = NUM_KEYS as u8;
    assert_eq!(Request::decode_checked(&b), Err(Status::BadArgument));

    let mut keys = [LearnEntry::default(); KEYS_PER_LEARN];
    keys[1] = LearnEntry {
        state: LearnState::Confident as u8,
        way: LearnEntry::WAY_RISING,
        settled: true,
        rest: 2000,
        span: 1234,
        estimate: 1300,
        presses: 517,
        rest_noise: 9,
        bottom_noise: 31,
        spring: 140,
    };
    let r = Response::LearnStatus {
        first: 4,
        count: 4,
        median: 1180,
        keys,
    };
    assert_eq!(Response::decode(cmd::LEARN_STATUS, &r.encode()), Some(r));
    assert_eq!(keys[1].bottom(), Some(3234));
    assert_eq!(keys[0].bottom(), None);
}

#[test]
fn the_learner_state_lives_in_flag_bits_6_and_7_and_leaves_the_others() {
    for st in [
        LearnState::Learning,
        LearnState::Confident,
        LearnState::Clamped,
    ] {
        let f = flag::LEARNED | flag::PRESSED | flag::learn_state_bits(st);
        assert_eq!(flag::learn_state(f), Some(st));
        assert_eq!(f & 0x3F, flag::LEARNED | flag::PRESSED);
    }
    // a locked key is a calibrated one: no bits
    assert_eq!(flag::learn_state_bits(LearnState::Locked), 0);
    assert_eq!(flag::learn_state(flag::CALIBRATED), None);
}

#[test]
fn millimetres_map_linearly_onto_the_3_5_mm_travel() {
    assert_eq!(TRAVEL_MM100, 350);
    assert_eq!(travel_mm100(TRAVEL_FULL), 350);
    assert_eq!(travel_mm100(400), 140);
    assert_eq!(travel_mm100(900), 315);
    assert_eq!(travel_from_mm100(140), 400);
    // 0.01 mm steps: every hundredth of a millimetre comes back to itself
    for mm in 0..=350u16 {
        assert_eq!(travel_mm100(travel_from_mm100(mm)), mm, "{mm}");
    }
}

#[test]
fn ending_a_calibration_early_keeps_only_the_keys_done_in_it() {
    use steno_common::calib::{CalError, Calibrator, MIN_SPAN, Phase};
    let mut c = Calibrator::new();
    // not in the press phase: refused
    assert_eq!(c.finish_done(), Err(CalError::WrongPhase));
    c.start_rest(10);
    for _ in 0..10 {
        c.feed(&[2000; NUM_KEYS]);
    }
    c.start_press().unwrap();
    // nothing pressed yet: refused, and the run goes on
    assert!(matches!(
        c.finish_done(),
        Err(CalError::KeysMissing {
            count: NUM_KEYS,
            ..
        })
    ));
    assert_eq!(c.phase(), Phase::Press);
    // keys 3 and 9 pressed far enough, key 4 not quite
    let mut raw = [2000u16; NUM_KEYS];
    raw[3] = 800;
    raw[9] = 3300;
    raw[4] = 2000 - (MIN_SPAN - 1);
    c.feed(&raw);
    c.feed(&[2000; NUM_KEYS]);
    let keys = c.finish_done().expect("two keys done");
    assert_eq!(c.phase(), Phase::Done);
    assert_eq!(keys.iter().filter(|k| k.is_some()).count(), 2);
    assert_eq!(keys[3].map(|k| (k.rest, k.bottom)), Some((2000, 800)));
    assert_eq!(keys[9].map(|k| (k.rest, k.bottom)), Some((2000, 3300)));
    assert_eq!(keys[4], None);
    // and on the wire
    let r = Request::CalSaveDone;
    assert_eq!(r.encode()[0], cmd::CAL_SAVE_DONE);
    assert_eq!(Request::decode(&r.encode()), Some(r));
}
