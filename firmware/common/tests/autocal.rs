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
        misfit: true,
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
fn ending_a_calibration_early_keeps_every_rest_and_the_bottoms_of_the_keys_done() {
    use steno_common::calib::{CalError, Calibrator, HELD_WINDOW, MIN_SPAN, Measured, Phase};
    let mut c = Calibrator::new();
    // nothing started: refused
    assert_eq!(c.finish_done(), Err(CalError::WrongPhase));
    // the rest countdown not finished: refused (nothing half-measured is kept), and the run goes on
    // key 0 a little noisy (2004 and 1996: mean 2000, 8 p2p), the others at 2004
    let mut low = [2004u16; NUM_KEYS];
    low[0] = 1996;
    c.start_rest(4);
    for scan in [[2004; NUM_KEYS], low, [2004; NUM_KEYS]] {
        c.feed(&scan);
    }
    assert_eq!(c.finish_done(), Err(CalError::WrongPhase));
    assert_eq!(c.phase(), Phase::Rest);
    c.feed(&low);
    assert_eq!(c.phase(), Phase::RestDone);
    // rest done, the press phase not started: every rest is kept
    let mut early = c.clone();
    let m = early.finish_done().expect("rest done");
    assert_eq!(
        m[0],
        Measured::Rest {
            rest: 2000,
            noise: 8
        }
    );
    assert!(m.iter().all(|k| matches!(k, Measured::Rest { .. })));
    c.start_press().unwrap();
    // key 3 pressed and leant on (two held-down windows), key 9 only tapped to the bottom, key 4 not far enough
    let mut raw = [2004u16; NUM_KEYS];
    raw[3] = 800;
    raw[9] = 3300;
    raw[4] = 2004 - (MIN_SPAN - 1);
    c.feed(&raw);
    raw[9] = 2004;
    for _ in 0..2 * HELD_WINDOW {
        c.feed(&raw);
    }
    c.feed(&[2004; NUM_KEYS]);
    assert!(c.key_done(3) && c.key_done(9) && !c.key_done(4));
    assert!(c.key_leant(3) && !c.key_leant(9));
    let m = c.finish_done().expect("rest done");
    assert_eq!(c.phase(), Phase::Done);
    let full: Vec<usize> = (0..NUM_KEYS)
        .filter(|&i| matches!(m[i], Measured::Key(_)))
        .collect();
    assert_eq!(full, [3], "only the finished press keeps its bottom");
    assert!(matches!(m[3], Measured::Key(k) if (k.rest, k.bottom) == (2004, 800)));
    assert_eq!(
        m[9],
        Measured::Rest {
            rest: 2004,
            noise: 0
        }
    );
    assert_eq!(
        m[4],
        Measured::Rest {
            rest: 2004,
            noise: 0
        }
    );
    // the partial save: key 3 takes its new entry; key 9 (tapped, unfinished) keeps its old span and held-down noise
    let old = KeyCal {
        rest: 1990,
        bottom: 3400,
        noise: 7,
        noise_bottom: 21,
    };
    let mut cal = Calibration::from_page(&CalPage {
        keys: [old; NUM_KEYS],
        radio: false,
    });
    let kept = steno_common::calib::keep_measured(&mut cal, &m);
    assert_eq!((kept.rest as usize, kept.bottom), (NUM_KEYS, 1));
    let KeyCalibration::Calibrated(k9) = cal.keys[9] else {
        panic!("key 9 lost its calibration")
    };
    assert_eq!(
        (k9.rest, k9.span(), k9.noise_bottom),
        (2004, old.span(), 21)
    );
    let KeyCalibration::Calibrated(k3) = cal.keys[3] else {
        panic!("key 3 not calibrated")
    };
    assert_eq!((k3.rest, k3.bottom), (2004, 800));
    // and on the wire
    let r = Request::CalSaveDone;
    assert_eq!(r.encode()[0], cmd::CAL_SAVE_DONE);
    assert_eq!(Request::decode(&r.encode()), Some(r));
}

#[test]
#[allow(clippy::too_many_lines)]
fn what_an_early_end_measured_merges_into_the_calibration_in_use() {
    use steno_common::calib::{Kept, Measured, keep_measured};
    let mut cal = Calibration::from_page(&CalPage {
        keys: [CAL; NUM_KEYS],
        radio: false,
    });
    cal.keys[10] = KeyCalibration::Fallback { rest: 1500 };
    cal.keys[11] = KeyCalibration::Disabled;
    cal.keys[12] = KeyCalibration::Disabled;
    let rising = KeyCal {
        rest: 500,
        bottom: 3900,
        noise: 3,
        noise_bottom: 9,
    };
    cal.keys[13] = KeyCalibration::Calibrated(rising);
    let mut m = [Measured::Rest {
        rest: 1620,
        noise: 6,
    }; NUM_KEYS];
    let pressed = KeyCal {
        rest: 1620,
        bottom: 300,
        noise: 6,
        noise_bottom: 0,
    };
    m[2] = Measured::Key(pressed); // pressed, only tapped (no held-down noise this run)
    m[10] = Measured::Key(KeyCal {
        noise_bottom: 14,
        ..pressed
    }); // learning, pressed
    m[12] = Measured::Key(pressed); // disabled, works now
    m[13] = Measured::Rest {
        rest: 800,
        noise: 4,
    }; // rising: the bottom would pass the rail
    m[5] = Measured::Rest {
        rest: 1620,
        noise: 60,
    }; // noisy: a hand near it during the hands-off step
    m[6] = Measured::Rest {
        rest: 1800,
        noise: 6,
    }; // moved 200 of a 1200 span: more than an eighth
    let before = cal.clone();
    let kept = keep_measured(&mut cal, &m);
    // a calibrated key with its rest only: new rest and noise, span and held-down noise kept
    assert_eq!(
        cal.keys[0],
        KeyCalibration::Calibrated(KeyCal {
            rest: 1620,
            bottom: 420,
            noise: 6,
            noise_bottom: 20,
        })
    );
    // a pressed key takes the new entry; the held-down noise stays the old one when none was measured
    assert_eq!(
        cal.keys[2],
        KeyCalibration::Calibrated(KeyCal {
            noise_bottom: 20,
            ..pressed
        })
    );
    assert_eq!(
        cal.keys[10],
        KeyCalibration::Calibrated(KeyCal {
            noise_bottom: 14,
            ..pressed
        })
    );
    assert_eq!(cal.keys[12], KeyCalibration::Calibrated(pressed));
    // learning or disabled with a rest only: unchanged
    assert_eq!(cal.keys[11], before.keys[11]);
    // a noisy or far-moved new rest is refused: the stored entry stays whole
    assert_eq!(cal.keys[5], before.keys[5]);
    assert_eq!(cal.keys[6], before.keys[6]);
    // the moved bottom clamps at the rail; still a plausible span, so it is kept
    assert_eq!(
        cal.keys[13],
        KeyCalibration::Calibrated(KeyCal {
            rest: 800,
            bottom: 4095,
            noise: 4,
            noise_bottom: 9,
        })
    );
    assert_eq!(kept.bottom, 3);
    assert_eq!(kept.rest as usize, NUM_KEYS - 3);
    assert!(!kept.changed(5) && !kept.changed(6));
    assert!(!kept.changed(11) && kept.changed(0) && kept.changed(13));
    assert_eq!(Kept::counts(kept.detail()), (kept.rest, kept.bottom));
    // a rest so far off that the kept span would not fit the ADC: the old entry stays
    let mut cal2 = before;
    cal2.keys[13] = KeyCalibration::Calibrated(rising);
    let mut m2 = m;
    m2[13] = Measured::Rest {
        rest: 3950,
        noise: 4,
    };
    keep_measured(&mut cal2, &m2);
    assert_eq!(cal2.keys[13], KeyCalibration::Calibrated(rising));
    // nothing measured but rests on a board that is still learning: nothing changes
    let mut learning = Calibration::fallback(&[1600; NUM_KEYS], &[4; NUM_KEYS], PageError::Erased);
    let all_rest = [Measured::Rest {
        rest: 1610,
        noise: 5,
    }; NUM_KEYS];
    let k = keep_measured(&mut learning, &all_rest);
    assert_eq!((k.rest, k.bottom, k.changed), (0, 0, 0));
}
