//! Keys with no switch fitted (`KeyCalibration::NoSwitch`, `CalNoSwitch`): a fixed calibration (1.5 V rest, 0.4 V
//! bottom) that a bare sensor sits beyond, so the key never reads a depth, never types, never learns and survives
//! the partial and the full calibration unless it is really pressed.

// Test code: the pedantic and nursery lints add nothing here.
#![allow(clippy::pedantic, clippy::nursery)]

use steno_common::bootkey;
use steno_common::calib::*;
use steno_common::engine::{Engine, KeyTarget};
use steno_common::frontend::Frontend;
use steno_common::keytable::{BOOT_KEY, NUM_KEYS};
use steno_common::noisefloor::NoiseFloor;
use steno_common::profile::{KeyParams, NUM_SLOTS, ProfileSet, RtMode, field};
use steno_common::protocol::*;
use steno_common::refs::KeyRefs;
use steno_common::settings::{SCAN_HZ, TRAVEL_FULL};
use steno_common::strokecfg::DepthStrokeCfg;
use steno_hands::capture::StenoMap;
use steno_hands::depthstroke::DepthStroke;

/// 3V3A as the first board's diag reports it.
const VDDA: u16 = 3254;
/// About 0.25 s of scans.
const QUARTER: usize = SCAN_HZ as usize / 4;

/// The default fixed calibration (1.5 V / 0.4 V: falling, as the owner asked for) and a rising one (bottom above
/// rest, the other magnet polarity: rest 1.9 V, bottom 2.9 V, a bare sensor below that rest).
fn falling() -> KeyCal {
    no_switch_cal(NO_SWITCH_REST_MV, NO_SWITCH_BOTTOM_MV, VDDA).unwrap()
}
fn rising() -> KeyCal {
    no_switch_cal(1900, 2900, VDDA).unwrap()
}

fn calibrated(rest: u16, bottom: u16) -> KeyCalibration {
    KeyCalibration::Calibrated(KeyCal {
        rest,
        bottom,
        noise: 6,
        noise_bottom: 20,
    })
}

/// Every key calibrated (rest 2000, falling to 600) except `ns`, which have no switch with `cal`.
fn board(ns: &[usize], cal: KeyCal) -> Calibration {
    let mut keys = [calibrated(2000, 600); NUM_KEYS];
    for &k in ns {
        keys[k] = KeyCalibration::NoSwitch(cal);
    }
    Calibration {
        keys,
        radio: false,
        page_error: None,
    }
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// Uniform in -half..=half.
    fn noise(&mut self, half: i32) -> i32 {
        (self.next() % (2 * half as u64 + 1)) as i32 - half
    }
}

#[test]
fn the_default_is_1_5_v_rest_and_0_4_v_bottom_at_the_measured_supply() {
    let c = falling();
    assert_eq!(
        (c.rest, c.bottom),
        (1888, 503),
        "1500 and 400 mV of 3254 mV, 12 bits"
    );
    assert_eq!((c.noise, c.noise_bottom), (NO_SWITCH_NOISE, 0));
    assert!(c.plausible() && !c.noisy() && !c.clipping());
    // not measured: 3.3 V assumed
    let d = no_switch_cal(1500, 400, 0).unwrap();
    assert_eq!((d.rest, d.bottom), (1861, 496));
    assert_eq!(counts_to_mv(1888, VDDA), 1500);
    // no plausible entry: too close, beyond the supply
    assert_eq!(no_switch_cal(1500, 1400, VDDA), None);
    assert_eq!(no_switch_cal(3400, 400, VDDA), None);
    // a bare sensor (2000 to 2200 counts here, about half the supply) sits beyond the rest with the margin to spare
    for bare in 1953..=2300u16 {
        assert!(c.quiet_at(bare, NO_SWITCH_MARGIN), "{bare}");
        assert!(rising().quiet_at(bare, NO_SWITCH_MARGIN), "{bare}");
    }
    assert!(
        !c.quiet_at(1950, NO_SWITCH_MARGIN),
        "64 counts above 1888 at least"
    );
    assert!(
        !c.quiet_at(1000, NO_SWITCH_MARGIN),
        "a pressed reading is not quiet"
    );
    // a bare sensor only a little above the default rest (the first board's R1C13 at 1923 counts, 1.53 V): a lower
    // rest 100 mV under it fits it with the margin; none within 300 mV of the bottom
    let lower = no_switch_rest_below(counts_to_mv(1923, VDDA), NO_SWITCH_BOTTOM_MV).unwrap();
    assert_eq!(lower, 1400);
    let l = no_switch_cal(lower, NO_SWITCH_BOTTOM_MV, VDDA).unwrap();
    assert!(l.quiet_at(1923, NO_SWITCH_MARGIN) && !c.quiet_at(1923, NO_SWITCH_MARGIN));
    assert_eq!(no_switch_rest_below(800, NO_SWITCH_BOTTOM_MV), Some(700));
    assert_eq!(no_switch_rest_below(790, NO_SWITCH_BOTTOM_MV), None);
    assert_eq!(no_switch_rest_below(50, NO_SWITCH_BOTTOM_MV), None);
}

/// Every key of every slot, rapid trigger off, on and auto, wired and with the wireless noise floor, and the depth
/// strokes: a key that reads depth 0 at every scan is never down. The depths come from the real front end.
#[test]
fn a_bare_sensor_never_actuates_anywhere_on_the_board() {
    for (name, cal) in [("falling", falling()), ("rising", rising())] {
        let all: Vec<usize> = (0..NUM_KEYS).collect();
        let c = board(&all, cal);
        let floor = NoiseFloor::from_calibration(&c);
        for (k, key) in c.keys.iter().enumerate() {
            assert_eq!(
                floor.travel_noise(k),
                0,
                "no noise floor on a fixed calibration"
            );
            assert_eq!(KeyRefs::of(key, 0).noise, 0);
        }
        // the levels a bare sensor may rest at that the host lets through (quiet with the margin), one per key and
        // run, from the margin out to the rail: every one of them, with +-25 LSB of noise (50 p2p) on top
        let quiet: Vec<u16> = (0..=ADC_MAX)
            .filter(|&l| cal.quiet_at(l, NO_SWITCH_MARGIN))
            .collect();
        let mut engines: Vec<(String, Engine)> = Vec::new();
        for slot in 0..NUM_SLOTS {
            for mode in [RtMode::Off, RtMode::On, RtMode::Auto] {
                for wireless in [false, true] {
                    let mut e = Engine::new(ProfileSet::defaults());
                    e.activate(slot).unwrap();
                    let p = KeyParams::typing().with_mode(mode);
                    e.set_key_params(slot, field::RAPID_TRIGGER, KeyTarget::All, &p)
                        .unwrap();
                    if wireless {
                        e.set_noise_floor(Some(floor.clone()));
                    }
                    engines.push((
                        format!("{name} slot {slot} {mode:?} wireless {wireless}"),
                        e,
                    ));
                }
            }
        }
        let mut ds = DepthStroke::new();
        let mut stroke_cfg = DepthStrokeCfg::OFF;
        stroke_cfg.enabled = true;
        let refs = [KeyRefs::DEFAULT; NUM_KEYS];
        let mut rng = Rng(0x5EED_0001);
        let mut fe = Frontend::new(&c, Some(&[2100; NUM_KEYS]));
        let mut depths = [0u16; NUM_KEYS];
        let mut now = 0u32;
        let runs = quiet.len().div_ceil(NUM_KEYS);
        let mut scans = 0usize;
        for run in 0..runs {
            let level = |k: usize| quiet[(run * NUM_KEYS + k).min(quiet.len() - 1)];
            for _ in 0..QUARTER / 4 {
                let mut raw = [0u16; NUM_KEYS];
                for (k, r) in raw.iter_mut().enumerate() {
                    *r = (i32::from(level(k)) + rng.noise(25)).clamp(0, i32::from(ADC_MAX)) as u16;
                }
                fe.process(&raw, &mut depths);
                scans += 1;
                assert_eq!(depths, [0; NUM_KEYS], "{name}: run {run}");
                for (what, e) in &mut engines {
                    let down = e.process(&depths);
                    assert!(!down.iter().any(|&d| d), "{what}: a key went down");
                }
                now = now.wrapping_add(125);
                let out = ds.step(&stroke_cfg, &refs, &StenoMap::LYK, &depths, now);
                assert!(
                    !out.iter().any(|&d| d),
                    "{name}: a depth stroke key went down"
                );
            }
        }
        assert!(
            scans > 1000 && quiet.len() > 1900,
            "{name}: {} levels",
            quiet.len()
        );
        assert_eq!(ds.strokes, 0);
    }
}

/// The square wave of the worst noise the board has (50 LSB p2p), at the closest level the host lets through, for
/// a minute: still depth 0, and the rest level has not moved (no rest tracking).
#[test]
fn the_worst_noise_at_the_margin_never_reaches_the_travel() {
    for cal in [falling(), rising()] {
        let c = board(&[3, 40], cal);
        let mut fe = Frontend::new(&c, Some(&[2100; NUM_KEYS]));
        let edge = if cal.bottom < cal.rest {
            cal.rest + NO_SWITCH_MARGIN
        } else {
            cal.rest - NO_SWITCH_MARGIN
        };
        assert!(cal.quiet_at(edge, NO_SWITCH_MARGIN));
        let mut depths = [0u16; NUM_KEYS];
        for scan in 0..60 * SCAN_HZ as usize {
            let w = if scan % 2 == 0 { 25 } else { -25 };
            let mut raw = [2000u16; NUM_KEYS];
            raw[3] = (i32::from(edge) + w) as u16;
            raw[40] = (i32::from(edge) - w) as u16;
            fe.process(&raw, &mut depths);
            assert_eq!((depths[3], depths[40]), (0, 0), "scan {scan}");
        }
        assert_eq!((fe.rest(3), fe.drift(3)), (cal.rest, 0));
        assert!(!fe.learning(3) && fe.learn_info(3).is_none() && fe.learned(3).is_none());
    }
}

#[test]
fn a_magnet_held_to_the_sensor_still_reads_as_a_press() {
    let c = board(&[7], falling());
    let mut fe = Frontend::new(&c, None);
    let mut depths = [0u16; NUM_KEYS];
    let mut raw = [2000u16; NUM_KEYS];
    raw[7] = 503;
    for _ in 0..64 {
        fe.process(&raw, &mut depths);
    }
    assert_eq!(depths[7], TRAVEL_FULL);
    assert!(fe.live(7));
}

/// The learner never runs on it and rest tracking never moves it: not the boot seed, not a bare level far from the
/// rest for minutes, not presses with a magnet (which would lock a learning key in or unlock a calibrated one).
#[test]
fn nothing_learns_or_tracks_a_key_without_a_switch() {
    let cal = falling();
    let c = board(&[5], cal);
    let mut fe = Frontend::new(&c, Some(&[2100; NUM_KEYS]));
    assert_eq!(fe.rest(5), cal.rest, "the boot rest does not seed it");
    let mut depths = [0u16; NUM_KEYS];
    let mut raw = [2000u16; NUM_KEYS];
    raw[5] = 2240;
    for _ in 0..120 * SCAN_HZ as usize / 4 {
        fe.process(&raw, &mut depths);
    }
    assert_eq!(
        (fe.rest(5), fe.drift(5)),
        (cal.rest, 0),
        "30 s far above its rest"
    );
    // twenty magnet presses, the engine reporting the key down each time
    let mut down = [false; NUM_KEYS];
    for _ in 0..20 {
        raw[5] = 560;
        down[5] = true;
        for _ in 0..QUARTER {
            fe.process(&raw, &mut depths);
            fe.note_down(&down, &[400; NUM_KEYS]);
        }
        raw[5] = 2240;
        down[5] = false;
        for _ in 0..QUARTER {
            fe.process(&raw, &mut depths);
            fe.note_down(&down, &[400; NUM_KEYS]);
        }
    }
    assert!(!fe.learning(5) && fe.learn_info(5).is_none());
    assert_eq!((fe.rest(5), fe.drift(5)), (cal.rest, 0));
    // a magnet held still just past the rest, inside the drift limit, for 20 s: a calibrated key would take that as
    // its rest after 10 s (a field that went away, `frontend` STUCK_VISITS); a fixed one keeps reading it as travel
    raw[5] = cal.rest - 100;
    for _ in 0..20 * SCAN_HZ as usize {
        fe.process(&raw, &mut depths);
    }
    assert_eq!((fe.rest(5), fe.drift(5)), (cal.rest, 0));
    assert!(depths[5] > 0, "still a depth: {}", depths[5]);
    raw[5] = 2240;
    for _ in 0..QUARTER {
        fe.process(&raw, &mut depths);
    }
    while let Some((k, e)) = fe.take_event() {
        assert_ne!(k, 5, "an event for the key without a switch: {e:?}");
    }
    assert_eq!(depths[5], 0);
}

#[test]
fn the_page_stores_it_and_reads_it_back() {
    let cal = falling();
    let c = board(&[2, 60], cal);
    let page = CalPage::of_calibration(&c, None);
    assert!(page.keys[2].no_switch() && page.keys[60].no_switch() && !page.keys[0].no_switch());
    assert_eq!(page.keys[2].rest, cal.rest | NO_SWITCH_FLAG);
    assert_eq!(page.keys[2].without_flag(), cal);
    let bytes = page.serialize();
    let back = CalPage::deserialize(&bytes).unwrap();
    assert_eq!(back, page);
    let loaded = Calibration::load(&bytes, &[2100; NUM_KEYS], &[4; NUM_KEYS]);
    assert_eq!(loaded.keys, c.keys);
    assert_eq!(loaded.no_switch_mask(), (1u128 << 2) | (1u128 << 60));
    // the sentinels are no no-switch entries, and a flagged entry must still be plausible
    assert!(!KeyCal::DISABLED.no_switch() && !KeyCal::AUTO.no_switch());
    let mut bad = page.clone();
    bad.keys[2].bottom = cal.rest + 50;
    assert_eq!(
        CalPage::deserialize(&bad.serialize()),
        Err(PageError::BadEntry(2))
    );
}

#[test]
fn the_bootloader_key_never_counts_as_held_without_a_switch() {
    let c = board(&[BOOT_KEY], falling());
    let bytes = CalPage::of_calibration(&c, None).serialize();
    for raw in (0..=ADC_MAX).step_by(5) {
        assert!(!bootkey::held(raw, &bytes), "raw {raw}");
    }
}

/// Runs a calibration to the press phase on a hands-off board (every key at `rest_at`), then `press`.
fn calibrator_with(rest_at: u16, press: impl Fn(&mut Calibrator)) -> Calibrator {
    let mut cal = Calibrator::new();
    cal.start_rest(200);
    for _ in 0..200 {
        cal.feed(&[rest_at; NUM_KEYS]);
    }
    cal.start_press().unwrap();
    press(&mut cal);
    cal
}

/// Every key but `skip` pressed to 600 and leant on (two held windows), one at a time.
fn press_all_but(cal: &mut Calibrator, skip: &[usize]) {
    for k in (0..NUM_KEYS).filter(|k| !skip.contains(k)) {
        let mut raw = [2000u16; NUM_KEYS];
        raw[k] = 600;
        for _ in 0..3 * HELD_WINDOW {
            cal.feed(&raw);
        }
        cal.feed(&[2000; NUM_KEYS]);
    }
}

#[test]
fn a_partial_save_keeps_it_unless_it_was_really_pressed() {
    let ns = falling();
    // not pressed: only its rest was measured, and a fixed calibration has no use for a rest
    let mut cal = board(&[5, 9], ns);
    let mut run = calibrator_with(2000, |c| press_all_but(c, &[5, 9, 30]));
    let measured = run.finish_done().unwrap();
    let kept = keep_measured(&mut cal, &measured);
    assert_eq!(cal.keys[5], KeyCalibration::NoSwitch(ns));
    assert_eq!(cal.keys[9], KeyCalibration::NoSwitch(ns));
    assert!(!kept.changed(5) && !kept.changed(9) && kept.changed(30) && kept.changed(0));
    // pressed and leant on (a switch was fitted meanwhile): measured like any other key
    let mut cal = board(&[5], ns);
    let mut run = calibrator_with(2000, |c| press_all_but(c, &[]));
    let measured = run.finish_done().unwrap();
    keep_measured(&mut cal, &measured);
    assert!(
        matches!(cal.keys[5], KeyCalibration::Calibrated(c) if c.bottom == 600 && c.rest == 2000)
    );
}

#[test]
fn a_full_calibration_does_not_wait_for_it_and_keeps_it() {
    let ns = falling();
    let cal = board(&[5, 9], ns);
    // every key but the two pressed: without them the page is whole, they keep their entry
    let mut run = calibrator_with(2000, |c| press_all_but(c, &[5, 9]));
    assert!(matches!(
        run.clone().finish(),
        Err(CalError::KeysMissing { count: 2, .. })
    ));
    let page = run.finish_keeping(&cal, false).unwrap();
    assert_eq!(page.keys[5], ns.as_no_switch());
    assert_eq!(page.keys[9], ns.as_no_switch());
    assert!(
        page.keys
            .iter()
            .enumerate()
            .all(|(i, k)| i == 5 || i == 9 || k.bottom == 600)
    );
    assert_eq!(
        Calibration::from_page(&page).keys[5],
        KeyCalibration::NoSwitch(ns)
    );
    // another key missing is still missing
    let mut run = calibrator_with(2000, |c| press_all_but(c, &[5, 9, 12]));
    assert!(matches!(
        run.finish_keeping(&cal, false),
        Err(CalError::KeysMissing {
            count: 1,
            first: 12
        })
    ));
    // pressed: it has a switch now
    let mut run = calibrator_with(2000, |c| press_all_but(c, &[9]));
    let page = run.finish_keeping(&cal, false).unwrap();
    assert!(!page.keys[5].no_switch() && page.keys[5].bottom == 600);
    assert!(page.keys[9].no_switch());
}

#[test]
fn setting_refuses_a_key_that_would_read_pressed_and_clearing_sends_it_back_to_learning() {
    let ns = falling();
    let mut cal = board(&[], ns);
    let reading = |k: usize| if k == 4 { 1900 } else { 2100 };
    let before = cal.clone();
    assert_eq!(cal.set_no_switch(&[1, 4, 7], ns, reading, false), Err(4));
    assert_eq!(cal, before, "all or nothing");
    assert_eq!(
        cal.set_no_switch(&[1, 7], ns, reading, false),
        Ok((1 << 1) | (1 << 7))
    );
    assert_eq!(
        cal.set_no_switch(&[1, 7], ns, reading, false),
        Ok(0),
        "already so"
    );
    assert_eq!(
        cal.set_no_switch(&[4], ns, reading, true),
        Ok(1 << 4),
        "forced"
    );
    assert_eq!(cal.no_switch_mask(), (1 << 1) | (1 << 4) | (1 << 7));
    // clear: the marked keys learn from their reading now; a key without the mark is left alone
    assert_eq!(cal.clear_no_switch(&[1, 2], reading), 1 << 1);
    assert_eq!(cal.keys[1], KeyCalibration::Fallback { rest: 2100 });
    assert_eq!(cal.keys[2], before.keys[2]);
    // a rest-only measurement never touches it
    assert_eq!(
        Measured::Rest {
            rest: 2000,
            noise: 3
        }
        .merge(KeyCalibration::NoSwitch(ns)),
        None
    );
}

#[test]
fn the_protocol_carries_it() {
    let req = Request::CalNoSwitch {
        clear: false,
        force: true,
        rest_mv: 1500,
        bottom_mv: 400,
        target: Target::keys(&[0, 12, 75]),
    };
    let b = req.encode();
    assert_eq!((b[0], b[1]), (cmd::CAL_NO_SWITCH, 0b10));
    assert_eq!(Request::decode_checked(&b), Ok(req));
    let clear = Request::CalNoSwitch {
        clear: true,
        force: false,
        rest_mv: 0,
        bottom_mv: 0,
        target: Target::keys(&[3]),
    };
    assert_eq!(Request::decode_checked(&clear.encode()), Ok(clear));
    // reserved flag bits, an empty selection, bits beyond the last key
    let mut bad = b;
    bad[1] |= 4;
    assert_eq!(Request::decode_checked(&bad), Err(Status::BadArgument));
    let mut empty = b;
    empty[6..6 + BITMAP_BYTES].fill(0);
    assert_eq!(Request::decode_checked(&empty), Err(Status::BadKey));
    let mut beyond = b;
    beyond[6 + BITMAP_BYTES - 1] |= 0x80;
    assert_eq!(Request::decode_checked(&beyond), Err(Status::BadKey));
    // the key status's second flags byte and the learn status state
    let mut keys = [KeyStatus::default(); KEYS_PER_STATUS];
    keys[1] = KeyStatus {
        raw: 2100,
        rest: 1888,
        bottom: 503,
        noise: 8,
        flags: flag::CALIBRATED,
        flags2: flag2::NO_SWITCH,
        ..KeyStatus::default()
    };
    let ks = Response::KeyStatus {
        first: 4,
        count: 4,
        keys,
    };
    assert_eq!(Response::decode(cmd::KEY_STATUS, &ks.encode()), Some(ks));
    let mut learn = [LearnEntry::default(); KEYS_PER_LEARN];
    learn[0] = LearnEntry {
        state: LearnEntry::STATE_NO_SWITCH,
        way: LearnEntry::WAY_FALLING,
        settled: true,
        rest: 1888,
        span: 1385,
        estimate: 1385,
        ..LearnEntry::default()
    };
    let ls = Response::LearnStatus {
        first: 0,
        count: 4,
        median: 0,
        keys: learn,
    };
    assert_eq!(Response::decode(cmd::LEARN_STATUS, &ls.encode()), Some(ls));
    assert_eq!(learn[0].bottom(), Some(503));
    assert_eq!(PROTOCOL_VERSION, 10);
}
