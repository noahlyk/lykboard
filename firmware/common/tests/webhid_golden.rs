//! Golden byte vectors for the WebHID page (`docs/webhid/index.html`), written to `tests/golden/webhid.json`.
//!
//! The page has its own JavaScript copy of the vendor HID codec. This test takes the real encoder and decoder, writes
//! the constants, a set of requests and answers (as hex) and a scripted calibration session, and fails when the file
//! is out of date. `firmware/tools/check-webhid.js` then makes the page's codec and calibration state machine
//! reproduce them, so a protocol change fails here until the file is regenerated
//! (`UPDATE_GOLDEN=1 cargo test -p steno-common --test webhid_golden`) and fails the page check until the page
//! follows (`python3 firmware/tools/build-webhid.py`).

// Test code: the pedantic lints add nothing here.
#![allow(clippy::pedantic, clippy::nursery)]
#![recursion_limit = "256"]

use serde_json::{Value, json};
use steno_common::calib::{
    ADC_MAX, CLIP_MARGIN, HELD_NOISY_PM, Kept, MIN_SPAN, NO_SWITCH_BOTTOM_MV, NO_SWITCH_MARGIN,
    NO_SWITCH_REST_MV, NOISY_REST_P2P, Phase,
};
use steno_common::crack;
use steno_common::dry::{detail as dry_detail, mode as dry_mode};
use steno_common::extras::{STICK_NAMES, WASD_LETTERS, WasdMap, WasdMode};
use steno_common::stick::StickSocd;

/// The WASD map for the page: the bit layout's names, the presets, and examples with the CLI's words for them
/// (`profiles::map_text`).
fn wasd_map_json() -> Value {
    let text = |m: WasdMap| {
        let keys: Vec<String> = WASD_LETTERS
            .iter()
            .zip(m.targets())
            .enumerate()
            .map(|(k, (l, t))| format!("{l}={}", t.name(k)))
            .collect();
        format!("{} ({})", m.preset().unwrap_or("custom"), keys.join(" "))
    };
    let examples: Vec<Value> = [
        WasdMap::STICK,
        WasdMap::RACING,
        WasdMap::parse("W=LT,A=none,S=RT").unwrap(),
    ]
    .iter()
    .map(|&m| json!({ "map": m.0, "text": text(m) }))
    .collect();
    let presets: Vec<Value> = WasdMap::PRESETS
        .iter()
        .map(|(n, m)| json!({ "name": n, "map": m.0 }))
        .collect();
    json!({
        "letters": WASD_LETTERS,
        "stick_names": STICK_NAMES,
        "targets": ["stick", "RT", "LT", "none"],
        "presets": presets,
        "examples": examples,
    })
}
use steno_common::hid::VENDOR_REPORT_LEN;
use steno_common::keymap::Sub;
use steno_common::keymap::{Action, layer_hold};
use steno_common::keymaps::{KeyMode, Keymap, LAYER_NAMES, NUM_LAYERS, kind as akind};
use steno_common::keytable::{NUM_KEYS, TABLE_HASH};
use steno_common::learn::LearnState;
use steno_common::modes::HEARTBEAT_TIMEOUT_MS;
use steno_common::plover::{self, Mode as PloverMode};
use steno_common::profile::{KEY_PARAMS_LEN, KeyParams, NUM_SLOTS, SLOT_NAMES, field};
use steno_common::protocol::*;
use steno_common::protocol_keymap as km;
use steno_common::protocol_keymap::cmd as ev;
use steno_common::settings::{TRAVEL_FULL, TRAVEL_MM100};
use steno_common::socd::{MAX_SOCD_PAIRS, SocdMode, SocdPair};
use steno_common::strokecfg::{DepthStrokeCfg, PARAMS_LEN as STROKE_PARAMS_LEN};
use steno_common::usb_ids;
use steno_hands::capture::{StenoMap, bit};

/// Crack assist levels as a board had them set (TK PW HR FR PB LG TS DZ AO EU num), for the stroke answers.
const CRACK_SET: crack::Levels = [42, 60, 40, 0, 0, 0, 60, 40, 43, 40, 60];

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The answer's bytes, after checking that the real decoder reads them back as the same answer.
fn checked(c: u8, r: &Response) -> String {
    let b = r.encode();
    assert_eq!(Response::decode(c, &b), Some(*r));
    hex(&b)
}

fn constants() -> Value {
    let statuses: Vec<String> = (0..=u8::MAX)
        .map_while(Status::from_u8)
        .map(|s| format!("{s:?}"))
        .collect();
    let page_errors: Vec<&str> = (0..=9).map(page_error_text).collect();
    json!({
        "vid": usb_ids::VID,
        "pid_app": usb_ids::PID_APP,
        "if_vendor": usb_ids::IF_VENDOR,
        "usage_page": 0xFF00,
        "usage": 1,
        "report_len": VENDOR_REPORT_LEN,
        "protocol_version": PROTOCOL_VERSION,
        "num_keys": NUM_KEYS,
        "table_hash": TABLE_HASH,
        "keys_per_status": KEYS_PER_STATUS,
        "key_status_entry": KEY_STATUS_ENTRY,
        "echoes": ECHOES,
        "keys_per_profile_read": KEYS_PER_PROFILE_READ,
        "key_params_len": KEY_PARAMS_LEN,
        "bitmap_bytes": BITMAP_BYTES,
        "travel_full": TRAVEL_FULL,
        // the switch's travel in hundredths of a millimetre (depth `travel_full`)
        "travel_mm100": TRAVEL_MM100,
        "keys_per_learn": KEYS_PER_LEARN,
        "learn_entry": LEARN_ENTRY,
        // `LearnEntry::state`
        "learn_state": {
            "disabled": 0,
            "learning": LearnState::Learning as u8,
            "confident": LearnState::Confident as u8,
            "clamped": LearnState::Clamped as u8,
            "locked": LearnState::Locked as u8,
            "no_switch": LearnEntry::STATE_NO_SWITCH,
        },
        "events_first": ev::EVENTS_FIRST,
        "events_last": ev::EVENTS_LAST,
        "adc_max": ADC_MAX,
        "clip_margin": CLIP_MARGIN,
        "noisy_rest_p2p": NOISY_REST_P2P,
        "held_noisy_pm": HELD_NOISY_PM,
        "min_span": MIN_SPAN,
        "heartbeat_timeout_ms": HEARTBEAT_TIMEOUT_MS,
        "dry_timeout_ms": steno_common::dry::TIMEOUT_MS,
        "dry_mode": {
            "off": dry_mode::OFF, "on": dry_mode::ON, "ask": dry_mode::ASK, "beat": dry_mode::BEAT,
            "on_typed": dry_mode::ON_TYPED,
        },
        "dry_detail": { "on": dry_detail::ON, "escaped": dry_detail::ESCAPED },
        "key_mode": {
            "normal": KeyMode::Normal as u8,
            "stream": KeyMode::Stream as u8,
            "raw": KeyMode::Raw as u8,
        },
        "cmd": {
            "INFO": cmd::INFO,
            "KEY_STATUS": cmd::KEY_STATUS,
            "CAL_REST": cmd::CAL_REST,
            "CAL_PRESS": cmd::CAL_PRESS,
            "CAL_PROGRESS": cmd::CAL_PROGRESS,
            "CAL_SAVE": cmd::CAL_SAVE,
            "CAL_ABORT": cmd::CAL_ABORT,
            "CAL_SAVE_DONE": cmd::CAL_SAVE_DONE,
            "CAL_NO_SWITCH": cmd::CAL_NO_SWITCH,
            "LEARN_STATUS": cmd::LEARN_STATUS,
            "CAL_WIPE": cmd::CAL_WIPE,
            "PROFILE_INFO": cmd::PROFILE_INFO,
            "GET_PROFILE": cmd::GET_PROFILE,
            "GET_SOCD": cmd::GET_SOCD,
            "SET_KEY_PARAMS": cmd::SET_KEY_PARAMS,
            "SET_SOCD": cmd::SET_SOCD,
            "SAVE_PROFILE": cmd::SAVE_PROFILE,
            "GET_EXTRAS": cmd::GET_EXTRAS,
            "SET_EXTRAS": cmd::SET_EXTRAS,
            "GET_STROKE": cmd::GET_STROKE,
            "HOST_HEARTBEAT": ev::HOST_HEARTBEAT,
            "DRY": ev::DRY,
            "GET_KEY_MODES": ev::GET_KEY_MODES,
            "SET_KEY_MODES": ev::SET_KEY_MODES,
            "GET_KEYMAP": ev::GET_KEYMAP,
            "GET_LAYERS": ev::GET_LAYERS,
        },
        "num_layers": NUM_LAYERS,
        "layer_names": LAYER_NAMES,
        "layer_hold": layer_hold(0),
        "steno_keys": steno_keys(),
        "actions_per_report": km::ACTIONS_PER_REPORT,
        "action_kind": {
            "TRANSPARENT": akind::TRANSPARENT, "NO_OP": akind::NO_OP, "KEY": akind::KEY,
            "KEY_MODS": akind::KEY_MODS, "CONSUMER": akind::CONSUMER, "FN": akind::FN,
            "MOUSE_LAYER": akind::MOUSE_LAYER, "BOOTLOADER": akind::BOOTLOADER,
            "TOGGLE_WASD": akind::TOGGLE_WASD, "MOUSE": akind::MOUSE, "MO": akind::MO, "TG": akind::TG,
            "TO": akind::TO, "MOD_TAP": akind::MOD_TAP, "TAP_DANCE": akind::TAP_DANCE,
            "ONE_SHOT": akind::ONE_SHOT, "CMD": akind::CMD, "PROFILE": akind::PROFILE,
            "SOCD": akind::SOCD, "GAME_MODE": akind::GAME_MODE, "LED": akind::LED, "KNOB": akind::KNOB,
        },
        "phase": {
            "Idle": Phase::Idle as u8,
            "Rest": Phase::Rest as u8,
            "RestDone": Phase::RestDone as u8,
            "Press": Phase::Press as u8,
            "Done": Phase::Done as u8,
        },
        "flag": {
            "PRESSED": flag::PRESSED,
            "CALIBRATED": flag::CALIBRATED,
            "CLIPPING": flag::CLIPPING,
            "NOISY": flag::NOISY,
            "DISABLED": flag::DISABLED,
            "LEARNED": flag::LEARNED,
        },
        "flag2": {
            "NO_SWITCH": flag2::NO_SWITCH,
        },
        // the fixed calibration of a key with no switch fitted (millivolts), and the margin it must read past its rest
        "no_switch": {
            "rest_mv": NO_SWITCH_REST_MV,
            "bottom_mv": NO_SWITCH_BOTTOM_MV,
            "margin": NO_SWITCH_MARGIN,
        },
        "status_names": statuses,
        "page_error_text": page_errors,
        "slot_names": SLOT_NAMES,
        "max_socd_pairs": MAX_SOCD_PAIRS,
        "field_all": field::ALL,
        "socd_modes": SocdMode::ALL.iter().map(|m| m.name()).collect::<Vec<_>>(),
        "wasd_modes": [WasdMode::Digital.name(), WasdMode::Analog.name()],
        // `WasdMap`: 2 bits per key, W in bits 0-1 ... D in 6-7; target 0 = the key's own stick direction
        "wasd_map": wasd_map_json(),
        // `StickSocd` by value; `GetExtras` byte 12 is 1 + it, 0 from a board without stick SOCD
        "stick_socd": StickSocd::ALL.iter().map(|m| m.name()).collect::<Vec<_>>(),
        "num_slots": NUM_SLOTS,
        // `GetStroke`: the parameter bytes after the slot, and the crack assist levels in them (`strokecfg`, `crack`)
        "stroke_params_len": STROKE_PARAMS_LEN,
        "crack": {
            "names": crack::NAMES,
            "at": 2,
            "min": crack::MIN_PERCENT,
            "max": crack::MAX_PERCENT,
        },
        "plover": {
            "usage_page": plover::USAGE_PAGE,
            "usage": plover::USAGE,
            "report_id": plover::REPORT_ID,
            "report_len": plover::REPORT_LEN,
            "interface": usb_ids::IF_PLOVER,
            "modes": PloverMode::NAMES,
            "descriptor": hex(plover::REPORT_DESCRIPTOR),
            "key_names": plover::BIT_NAMES.to_vec(),
            // the keys of the board (key ids) with the protocol key each one is
            "map": plover::MAP.iter().map(|(k, n)| json!([k, n])).collect::<Vec<_>>(),
        },
    })
}

/// The steno sound of every key in key order ("" for a key that is no steno key), from the stroke map the board runs
/// with (`steno_hands::capture::StenoMap::LYK`).
fn steno_keys() -> Vec<&'static str> {
    const NOTATION: [(u32, &str); 25] = [
        (bit::S, "S-"),
        (bit::T, "T-"),
        (bit::K, "K-"),
        (bit::P, "P-"),
        (bit::W, "W-"),
        (bit::H, "H-"),
        (bit::R, "R-"),
        (bit::A, "A"),
        (bit::O, "O"),
        (bit::STAR, "*"),
        (bit::E, "E"),
        (bit::U, "U"),
        (bit::RF, "-F"),
        (bit::RR, "-R"),
        (bit::RP, "-P"),
        (bit::RB, "-B"),
        (bit::RL, "-L"),
        (bit::RG, "-G"),
        (bit::RT, "-T"),
        (bit::RS, "-S"),
        (bit::RD, "-D"),
        (bit::RZ, "-Z"),
        (bit::NUM, "#"),
        (bit::JOIN, "+"),
        (bit::SCHWA, "ə"),
    ];
    (0..NUM_KEYS)
        .map(|k| match StenoMap::LYK.bits(k) {
            0 => "",
            b => {
                NOTATION
                    .iter()
                    .find(|(n, _)| *n == b)
                    .expect("a stroke bit")
                    .1
            }
        })
        .collect()
}

/// Every slot's default keymap, a string of 4-byte actions per layer (what `GetKeymap` sends), so the page check can
/// look at the legend of every key the board ships with.
fn default_keymaps() -> Value {
    let slots: Vec<Vec<String>> = (0..NUM_SLOTS)
        .map(|s| {
            Keymap::default_for_slot(s)
                .layers
                .iter()
                .map(|l| {
                    l.iter()
                        .map(|a| hex(&a.encode().expect("a default action can be stored")))
                        .collect()
                })
                .collect()
        })
        .collect();
    json!(slots)
}

fn key_json(k: &KeyStatus) -> Value {
    json!({
        "raw": k.raw, "distance": k.distance, "rest": k.rest, "bottom": k.bottom,
        "noise": k.noise, "noise_bottom": k.noise_bottom, "flags": k.flags, "flags2": k.flags2,
    })
}

fn key_status(i: usize) -> KeyStatus {
    // a mix: calibrated, pressed, clipping, noisy, held-down noise unmeasured, disabled, uncalibrated
    let n = i as u16;
    match i % 19 {
        3 => KeyStatus {
            raw: 4090,
            distance: 1000,
            rest: 1100,
            bottom: 4085,
            noise: 6,
            noise_bottom: 0,
            flags: flag::CALIBRATED | flag::CLIPPING | flag::PRESSED,
            flags2: 0,
        },
        7 => KeyStatus {
            raw: 2000,
            distance: 0,
            rest: 2001,
            bottom: 2100,
            noise: 60,
            noise_bottom: 40,
            flags: flag::CALIBRATED | flag::NOISY,
            flags2: 0,
        },
        11 => KeyStatus {
            raw: u16::MAX,
            distance: 0,
            rest: u16::MAX,
            bottom: u16::MAX,
            noise: 0,
            noise_bottom: 0,
            flags: flag::CALIBRATED | flag::DISABLED,
            flags2: 0,
        },
        // no switch fitted: the fixed calibration (1.5 V / 0.4 V at 3.25 V), a bare sensor above its rest
        17 => KeyStatus {
            raw: 2110,
            distance: 0,
            rest: 1888,
            bottom: 503,
            noise: 8,
            noise_bottom: 0,
            flags: flag::CALIBRATED,
            flags2: flag2::NO_SWITCH,
        },
        13 => KeyStatus {
            raw: 1500,
            distance: 0,
            rest: 1500,
            bottom: 0,
            noise: 0,
            noise_bottom: 0,
            flags: 0,
            flags2: 0,
        },
        _ => KeyStatus {
            raw: 1990 + n,
            distance: 10 * (n % 50),
            rest: 1990 + n,
            bottom: 3100 + n,
            noise: 4 + n % 5,
            noise_bottom: 12 + n % 9,
            flags: flag::CALIBRATED | (n as u8 & 1),
            flags2: 0,
        },
    }
}

/// All 19 `KeyStatus` answers for the board: (request, answer, the keys in the answer).
fn status_pages() -> Vec<(Request, Response, Vec<KeyStatus>)> {
    (0..NUM_KEYS)
        .step_by(KEYS_PER_STATUS)
        .map(|first| {
            let count = (NUM_KEYS - first).min(KEYS_PER_STATUS);
            let mut keys = [KeyStatus::default(); KEYS_PER_STATUS];
            for (n, k) in keys.iter_mut().enumerate().take(count) {
                *k = key_status(first + n);
            }
            (
                Request::KeyStatus { first: first as u8 },
                Response::KeyStatus {
                    first: first as u8,
                    count: count as u8,
                    keys,
                },
                keys[..count].to_vec(),
            )
        })
        .collect()
}

/// What the fake board's learner knows about key `i`, in step with [`key_status`]: every state, one calibration that
/// no longer fits and one rest level that is not trusted yet.
fn learn_entry(i: usize) -> LearnEntry {
    let k = key_status(i);
    if i % 19 == 17 {
        return LearnEntry {
            state: LearnEntry::STATE_NO_SWITCH,
            way: LearnEntry::WAY_FALLING,
            settled: true,
            rest: 1888,
            span: 1385,
            estimate: 1385,
            ..LearnEntry::default()
        };
    }
    if k.flags & flag::DISABLED != 0 {
        return LearnEntry::default();
    }
    let locked = k.flags & flag::CALIBRATED != 0;
    let n = i as u16;
    let span = if locked {
        k.bottom.abs_diff(k.rest)
    } else {
        900 + n
    };
    let sat = |v: u16| v.min(255) as u8;
    LearnEntry {
        state: if locked {
            LearnState::Locked as u8
        } else {
            (i % 3) as u8 + 1
        },
        way: if k.bottom >= k.rest {
            LearnEntry::WAY_RISING
        } else {
            LearnEntry::WAY_FALLING
        },
        settled: i % 29 != 3,
        misfit: locked && i % 23 == 5,
        rest: k.rest,
        span,
        estimate: span + 7,
        presses: n,
        rest_noise: sat(k.noise),
        bottom_noise: sat(k.noise_bottom),
        spring: (i % 5) as u8 * 30,
    }
}

/// All 19 `LearnStatus` answers: (request, answer, the keys in the answer).
fn learn_pages() -> Vec<(Request, Response, Vec<LearnEntry>)> {
    (0..NUM_KEYS)
        .step_by(KEYS_PER_LEARN)
        .map(|first| {
            let count = (NUM_KEYS - first).min(KEYS_PER_LEARN);
            let mut keys = [LearnEntry::default(); KEYS_PER_LEARN];
            for (n, k) in keys.iter_mut().enumerate().take(count) {
                *k = learn_entry(first + n);
            }
            (
                Request::LearnStatus { first: first as u8 },
                Response::LearnStatus {
                    first: first as u8,
                    count: count as u8,
                    median: 1100,
                    keys,
                },
                keys[..count].to_vec(),
            )
        })
        .collect()
}

fn progress(phase: Phase, rest: u32, done_keys: &[usize]) -> Response {
    let mut done = [0u8; BITMAP_BYTES];
    for &k in done_keys {
        done[k / 8] |= 1 << (k % 8);
    }
    Response::Progress(Progress {
        phase,
        rest_samples: rest,
        rest_target: 8000,
        keys_done: done_keys.len() as u8,
        done,
    })
}

fn ack(c: u8, status: Status, detail: u16) -> Response {
    Response::Ack {
        cmd: c,
        status,
        detail,
    }
}

/// One scripted exchange. `sticky`: the board answers the same request again and again (a poll) until the host asks
/// for something else.
fn step(req: Request, resp: &Response, sticky: bool) -> Value {
    json!({ "req": hex(&req.encode()), "resp": hex(&resp.encode()), "sticky": sticky })
}

/// Same for the protocol-5 messages (key modes, heartbeat).
fn km_step(req: km::Request, resp: &km::Response) -> Value {
    json!({ "req": hex(&req.encode()), "resp": hex(&resp.encode()), "sticky": false })
}

fn km_sticky(req: km::Request, resp: &km::Response) -> Value {
    let mut v = km_step(req, resp);
    v["sticky"] = json!(true);
    v
}

fn modes_where(f: impl Fn(usize) -> KeyMode) -> [KeyMode; NUM_KEYS] {
    core::array::from_fn(f)
}

fn set_modes_ack(n: usize) -> km::Response {
    km::Response::Ack {
        cmd: ev::SET_KEY_MODES,
        status: Status::Ok,
        detail: n as u16,
    }
}

fn info_response(page_error: u8) -> Response {
    let mut version = [0u8; 24];
    version[..13].copy_from_slice(b"1.2.3+7.gabcd");
    Response::Info(Info {
        protocol: PROTOCOL_VERSION,
        num_keys: NUM_KEYS as u8,
        num_mux: 10,
        table_hash: TABLE_HASH,
        page_error,
        scan_ns_calc: 64_000,
        scan_ns_measured: 61_234,
        scan_errors: 0,
        actuation: 400,
        rt_press: 60,
        rt_release: 40,
        rapid_trigger: true,
        version,
    })
}

fn all_keys() -> Vec<usize> {
    (0..NUM_KEYS).collect()
}

fn session_statuses(steps: &mut Vec<Value>) {
    for (req, resp, _) in status_pages() {
        steps.push(step(req, &resp, false));
    }
}

fn sessions() -> Value {
    let all = all_keys();
    // 1. a clean run: info, rest (polled twice), press (0, 40, all), save, statuses
    let mut clean = vec![
        step(Request::Info, &info_response(2), false),
        step(Request::CalRest, &ack(cmd::CAL_REST, Status::Ok, 0), false),
        step(
            Request::CalProgress,
            &progress(Phase::Rest, 100, &[]),
            false,
        ),
        step(
            Request::CalProgress,
            &progress(Phase::RestDone, 8000, &[]),
            false,
        ),
        step(
            Request::CalPress,
            &ack(cmd::CAL_PRESS, Status::Ok, 0),
            false,
        ),
        step(
            Request::CalProgress,
            &progress(Phase::Press, 8000, &[]),
            false,
        ),
        step(
            Request::CalProgress,
            &progress(Phase::Press, 8000, &all[..40]),
            false,
        ),
        step(
            Request::CalProgress,
            &progress(Phase::Press, 8000, &all),
            false,
        ),
        step(
            Request::CalSave { partial: false },
            &ack(cmd::CAL_SAVE, Status::Ok, 0),
            false,
        ),
    ];
    session_statuses(&mut clean);

    // 2. six keys never register: the board stays silent, the host saves without them after the wait
    let some: Vec<usize> = (0..NUM_KEYS - 6).collect();
    let mut partial = vec![
        step(Request::Info, &info_response(2), false),
        step(Request::CalRest, &ack(cmd::CAL_REST, Status::Ok, 0), false),
        step(
            Request::CalProgress,
            &progress(Phase::RestDone, 8000, &[]),
            false,
        ),
        step(
            Request::CalPress,
            &ack(cmd::CAL_PRESS, Status::Ok, 0),
            false,
        ),
        step(
            Request::CalProgress,
            &progress(Phase::Press, 8000, &some),
            true,
        ),
        step(
            Request::CalSave { partial: true },
            &ack(cmd::CAL_SAVE, Status::Ok, 0),
            false,
        ),
    ];
    session_statuses(&mut partial);

    // the answer to CalSaveDone: every rest kept, `bottom` bottoms
    let kept = |bottom: usize| {
        let k = Kept {
            rest: NUM_KEYS as u8,
            bottom: bottom as u8,
            changed: 0,
        };
        ack(cmd::CAL_SAVE_DONE, Status::Ok, k.detail())
    };
    // 2b. the keys with no switch fitted (key_status: every 19th from 17) never register and are not waited for: the
    // run saves as soon as every other key is done, as a whole page (the board keeps their entries)
    let fitted: Vec<usize> = (0..NUM_KEYS).filter(|k| k % 19 != 17).collect();
    let mut no_switch = vec![
        step(Request::Info, &info_response(0), false),
        step(Request::CalRest, &ack(cmd::CAL_REST, Status::Ok, 0), false),
        step(
            Request::CalProgress,
            &progress(Phase::RestDone, 8000, &[]),
            false,
        ),
        step(
            Request::CalPress,
            &ack(cmd::CAL_PRESS, Status::Ok, 0),
            false,
        ),
        step(
            Request::CalProgress,
            &progress(Phase::Press, 8000, &fitted[..30]),
            false,
        ),
        step(
            Request::CalProgress,
            &progress(Phase::Press, 8000, &fitted),
            false,
        ),
        step(
            Request::CalSave { partial: false },
            &ack(cmd::CAL_SAVE, Status::Ok, 0),
            false,
        ),
    ];
    session_statuses(&mut no_switch);

    // 3. twenty keys never register: the host gives up and keeps what was measured
    let few: Vec<usize> = (0..NUM_KEYS - 20).collect();
    let mut give_up = vec![
        step(Request::Info, &info_response(0), false),
        step(Request::CalRest, &ack(cmd::CAL_REST, Status::Ok, 0), false),
        step(
            Request::CalProgress,
            &progress(Phase::RestDone, 8000, &[]),
            false,
        ),
        step(
            Request::CalPress,
            &ack(cmd::CAL_PRESS, Status::Ok, 0),
            false,
        ),
        step(
            Request::CalProgress,
            &progress(Phase::Press, 8000, &few),
            true,
        ),
        step(Request::CalSaveDone, &kept(NUM_KEYS - 20), false),
    ];
    session_statuses(&mut give_up);

    // 3b. Cancel in the press phase with twelve keys done: every rest and those bottoms kept
    let mut cancel_press = vec![
        step(Request::Info, &info_response(2), false),
        step(Request::CalRest, &ack(cmd::CAL_REST, Status::Ok, 0), false),
        step(
            Request::CalProgress,
            &progress(Phase::RestDone, 8000, &[]),
            false,
        ),
        step(
            Request::CalPress,
            &ack(cmd::CAL_PRESS, Status::Ok, 0),
            false,
        ),
        step(
            Request::CalProgress,
            &progress(Phase::Press, 8000, &all[..12]),
            true,
        ),
        step(Request::CalSaveDone, &kept(12), false),
    ];
    session_statuses(&mut cancel_press);
    // 3c. Cancel while leaning on the last key: every key kept
    let mut cancel_lean = vec![
        step(Request::Info, &info_response(2), false),
        step(Request::CalRest, &ack(cmd::CAL_REST, Status::Ok, 0), false),
        step(
            Request::CalProgress,
            &progress(Phase::RestDone, 8000, &[]),
            false,
        ),
        step(
            Request::CalPress,
            &ack(cmd::CAL_PRESS, Status::Ok, 0),
            false,
        ),
        step(
            Request::CalProgress,
            &progress(Phase::Press, 8000, &all),
            false,
        ),
        step(Request::CalSaveDone, &kept(NUM_KEYS), false),
    ];
    session_statuses(&mut cancel_lean);
    // 3d. Cancel during the rest measurement: the board is told to stop, nothing kept
    let cancel_rest = vec![
        step(Request::Info, &info_response(2), false),
        step(Request::CalRest, &ack(cmd::CAL_REST, Status::Ok, 0), false),
        step(Request::CalProgress, &progress(Phase::Rest, 100, &[]), true),
        step(
            Request::CalAbort,
            &ack(cmd::CAL_ABORT, Status::Ok, 0),
            false,
        ),
    ];

    // 4. the board refuses to start (a calibration is already running)
    let refused = vec![
        step(Request::Info, &info_response(0), false),
        step(
            Request::CalRest,
            &ack(cmd::CAL_REST, Status::WrongPhase, 0),
            false,
        ),
    ];

    // 5. the board says a key was not pressed far enough at save time
    let missing = vec![
        step(Request::Info, &info_response(0), false),
        step(Request::CalRest, &ack(cmd::CAL_REST, Status::Ok, 0), false),
        step(
            Request::CalProgress,
            &progress(Phase::RestDone, 8000, &[]),
            false,
        ),
        step(
            Request::CalPress,
            &ack(cmd::CAL_PRESS, Status::Ok, 0),
            false,
        ),
        step(
            Request::CalProgress,
            &progress(Phase::Press, 8000, &all),
            false,
        ),
        step(
            Request::CalSave { partial: false },
            &ack(cmd::CAL_SAVE, Status::KeysMissing, 5),
            false,
        ),
        step(
            Request::CalAbort,
            &ack(cmd::CAL_ABORT, Status::Ok, 0),
            false,
        ),
    ];

    // 6. dry mode: on after typing, the beat that keeps it on (the same answer every time), then off
    let dry_ack = |detail: u16| km::Response::Ack {
        cmd: ev::DRY,
        status: Status::Ok,
        detail,
    };
    let dry = vec![
        km_step(km::Request::Dry { mode: 4 }, &dry_ack(1)),
        km_sticky(km::Request::Dry { mode: 3 }, &dry_ack(1)),
        km_step(km::Request::Dry { mode: 0 }, &dry_ack(0)),
    ];
    // left on the board by Esc x5 / Fn x5: the beat says so, and the next typed key turns it on again
    let dry_escaped = vec![
        km_step(km::Request::Dry { mode: 4 }, &dry_ack(1)),
        km_step(km::Request::Dry { mode: 3 }, &dry_ack(2)),
        km_step(km::Request::Dry { mode: 4 }, &dry_ack(1)),
    ];
    // 7. the board does not know the command (older firmware): the page says so and the keyboard types
    let dry_refused = vec![km_step(
        km::Request::Dry { mode: 4 },
        &km::Response::Ack {
            cmd: ev::DRY,
            status: Status::UnknownCommand,
            detail: 0,
        },
    )];

    // The page reads the steno slot's Plover HID mode and crack assist levels with one request.
    let mut cfg = DepthStrokeCfg::OFF;
    cfg.plover = PloverMode::Machine;
    cfg.crack = CRACK_SET;
    let plover_read = vec![step(
        Request::GetStroke { slot: 2 },
        &Response::Stroke { slot: 2, cfg },
        false,
    )];

    json!({
        "plover_read": plover_read,
        "dry": dry, "dry_refused": dry_refused, "dry_escaped": dry_escaped,
        "clean": clean, "partial": partial, "give_up": give_up, "no_switch": no_switch,
        "cancel_press": cancel_press, "cancel_lean": cancel_lean, "cancel_rest": cancel_rest, "refused": refused, "missing": missing,
        "wrong_table": [step(Request::Info, &{
            let Response::Info(mut i) = info_response(0) else { unreachable!() };
            i.table_hash ^= 1;
            Response::Info(i)
        }, false)],
    })
}

fn vectors() -> Value {
    let reqs: Vec<(&str, Request)> = vec![
        ("info", Request::Info),
        ("key_status_0", Request::KeyStatus { first: 0 }),
        ("key_status_72", Request::KeyStatus { first: 72 }),
        ("cal_rest", Request::CalRest),
        ("cal_press", Request::CalPress),
        ("cal_progress", Request::CalProgress),
        ("cal_save", Request::CalSave { partial: false }),
        ("cal_save_partial", Request::CalSave { partial: true }),
        ("cal_abort", Request::CalAbort),
        ("cal_save_done", Request::CalSaveDone),
        ("learn_status_0", Request::LearnStatus { first: 0 }),
        ("learn_status_72", Request::LearnStatus { first: 72 }),
        ("cal_wipe_12", Request::CalWipe { key: Some(12) }),
        ("cal_wipe_all", Request::CalWipe { key: None }),
        (
            "cal_no_switch_set",
            Request::CalNoSwitch {
                clear: false,
                force: false,
                rest_mv: NO_SWITCH_REST_MV,
                bottom_mv: NO_SWITCH_BOTTOM_MV,
                target: Target::keys(&[12]),
            },
        ),
        (
            "cal_no_switch_force",
            Request::CalNoSwitch {
                clear: false,
                force: true,
                rest_mv: NO_SWITCH_REST_MV,
                bottom_mv: NO_SWITCH_BOTTOM_MV,
                target: Target::keys(&[0, 37, 75]),
            },
        ),
        (
            "cal_no_switch_clear",
            Request::CalNoSwitch {
                clear: true,
                force: false,
                rest_mv: 0,
                bottom_mv: 0,
                target: Target::keys(&[12]),
            },
        ),
        ("profile_info", Request::ProfileInfo),
        ("get_profile_1_0", Request::GetProfile { slot: 1, first: 0 }),
        (
            "get_profile_2_72",
            Request::GetProfile { slot: 2, first: 72 },
        ),
        ("get_socd_3_7", Request::GetSocd { slot: 3, pair: 7 }),
        ("get_extras_2", Request::GetExtras { slot: 2 }),
        ("get_stroke_2", Request::GetStroke { slot: 2 }),
        ("save_profile_1", Request::SaveProfile { slot: 1 }),
        (
            "set_key_params",
            Request::SetKeyParams {
                slot: 2,
                mask: field::ALL,
                target: Target::keys(&[0, 9, 75]),
                params: KeyParams {
                    actuation: 333,
                    release_point: 300,
                    rapid_trigger: true,
                    rt_auto: false,
                    tune: false,
                    rt_press: 21,
                    rt_release: 22,
                    top_deadzone: 23,
                    bottom_deadzone: 24,
                },
            },
        ),
        (
            "set_socd",
            Request::SetSocd {
                slot: 1,
                pair: 5,
                cfg: SocdPair {
                    key_a: 3,
                    key_b: 70,
                    mode: SocdMode::DepthWins,
                    hysteresis: 150,
                },
            },
        ),
        (
            "set_extras",
            Request::SetExtras {
                slot: 3,
                mode: WasdMode::Analog,
                wasd: [4, 5, 6, 7],
                tap_hold: 0x0102,
                map: WasdMap::RACING,
                stick: Some(StickSocd::Depth),
            },
        ),
    ];
    let mut requests: Vec<Value> = reqs
        .iter()
        .map(|(n, r)| json!({ "name": n, "bytes": hex(&r.encode()) }))
        .collect();
    let km_reqs: Vec<(&str, km::Request)> = vec![
        ("host_heartbeat", km::Request::HostHeartbeat),
        ("get_key_modes_2", km::Request::GetKeyModes { slot: 2 }),
        (
            "get_keymap_2_1_14",
            km::Request::GetKeymap {
                slot: 2,
                layer: 1,
                first: 14,
            },
        ),
        ("get_layers_2", km::Request::GetLayers { slot: 2 }),
        ("dry_on", km::Request::Dry { mode: 1 }),
        ("dry_off", km::Request::Dry { mode: 0 }),
        ("dry_beat", km::Request::Dry { mode: 3 }),
        ("dry_on_typed", km::Request::Dry { mode: 4 }),
        (
            "set_key_modes_raw_all",
            km::Request::SetKeyModes {
                slot: 1,
                mode: KeyMode::Raw,
                target: Target::all(),
            },
        ),
        (
            "set_key_modes_stream_some",
            km::Request::SetKeyModes {
                slot: 3,
                mode: KeyMode::Stream,
                target: Target::keys(&[0, 9, 75]),
            },
        ),
    ];
    requests.extend(
        km_reqs
            .iter()
            .map(|(n, r)| json!({ "name": n, "bytes": hex(&r.encode()) })),
    );

    let mut answers = Vec::new();
    // Info with every field distinct
    let mut version = [0u8; 24];
    version[..16].copy_from_slice(b"1.16.2+45.g79dba");
    let i = Info {
        protocol: PROTOCOL_VERSION,
        num_keys: NUM_KEYS as u8,
        num_mux: 10,
        table_hash: 0xDEAD_BEEF,
        page_error: 7,
        scan_ns_calc: 64_000,
        scan_ns_measured: 61_234,
        scan_errors: 0x0102_0304,
        actuation: 400,
        rt_press: 60,
        rt_release: 45,
        rapid_trigger: true,
        version,
    };
    answers.push(json!({
        "name": "info", "request": cmd::INFO, "bytes": checked(cmd::INFO, &Response::Info(i)),
        "expect": {
            "type": "info", "protocol": i.protocol, "num_keys": i.num_keys, "num_mux": i.num_mux,
            "table_hash": i.table_hash, "page_error": i.page_error, "scan_ns_calc": i.scan_ns_calc,
            "scan_ns_measured": i.scan_ns_measured, "scan_errors": i.scan_errors,
            "actuation": i.actuation, "rt_press": i.rt_press, "rt_release": i.rt_release,
            "rapid_trigger": true, "version": "1.16.2+45.g79dba",
        },
    }));
    for (req, resp, keys) in status_pages() {
        let Request::KeyStatus { first } = req else {
            unreachable!()
        };
        answers.push(json!({
            "name": format!("key_status_{first}"), "request": cmd::KEY_STATUS, "bytes": checked(cmd::KEY_STATUS, &resp),
            "expect": { "type": "key_status", "first": first, "count": keys.len(),
                        "keys": keys.iter().map(key_json).collect::<Vec<_>>() },
        }));
    }
    for (req, resp, keys) in learn_pages() {
        let Request::LearnStatus { first } = req else {
            unreachable!()
        };
        answers.push(json!({
            "name": format!("learn_status_{first}"), "request": cmd::LEARN_STATUS, "bytes": checked(cmd::LEARN_STATUS, &resp),
            "expect": { "type": "learn_status", "first": first, "count": keys.len(), "median": 1100,
                        "keys": keys.iter().map(|k| json!({
                            "state": k.state, "way": k.way, "settled": k.settled, "misfit": k.misfit, "rest": k.rest,
                            "span": k.span, "estimate": k.estimate, "presses": k.presses, "rest_noise": k.rest_noise,
                            "bottom_noise": k.bottom_noise, "spring": k.spring,
                        })).collect::<Vec<_>>() },
        }));
    }
    for (name, phase, rest, done) in [
        ("progress_rest", Phase::Rest, 123u32, vec![]),
        (
            "progress_press",
            Phase::Press,
            8000,
            vec![0usize, 9, 74, 75],
        ),
        ("progress_done", Phase::Done, 8000, all_keys()),
    ] {
        answers.push(json!({
            "name": name, "request": cmd::CAL_PROGRESS, "bytes": checked(cmd::CAL_PROGRESS, &progress(phase, rest, &done)),
            "expect": { "type": "progress", "phase": phase as u8, "rest_samples": rest,
                        "rest_target": 8000, "keys_done": done.len(), "done": done },
        }));
    }
    for (name, c, status, detail) in [
        ("ack_ok", cmd::CAL_REST, Status::Ok, 0u16),
        ("ack_wrong_phase", cmd::CAL_PRESS, Status::WrongPhase, 0),
        ("ack_keys_missing", cmd::CAL_SAVE, Status::KeysMissing, 12),
        ("ack_flash_error", cmd::CAL_SAVE, Status::FlashError, 0),
        ("ack_busy", cmd::GET_PROFILE, Status::Busy, 0),
        ("ack_no_switch_set", cmd::CAL_NO_SWITCH, Status::Ok, 1),
        ("ack_wipe_12", cmd::CAL_WIPE, Status::Ok, 12),
        ("ack_wipe_all", cmd::CAL_WIPE, Status::Ok, 0xFF),
        ("ack_wipe_flash", cmd::CAL_WIPE, Status::FlashError, 12),
        (
            "ack_no_switch_bad_key",
            cmd::CAL_NO_SWITCH,
            Status::BadKey,
            12,
        ),
    ] {
        answers.push(json!({
            "name": name, "request": c, "bytes": checked(c, &ack(c, status, detail)),
            "expect": { "type": "ack", "cmd": c, "status": status as u8, "detail": detail },
        }));
    }
    let pi = ProfileInfo {
        protocol: PROTOCOL_VERSION,
        slots: NUM_SLOTS as u8,
        active: 2,
        boot: 1,
        num_keys: NUM_KEYS as u8,
        max_pairs: 4,
        page_error: 0,
        key_params_len: KEY_PARAMS_LEN as u8,
    };
    answers.push(json!({
        "name": "profile_info", "request": cmd::PROFILE_INFO, "bytes": checked(cmd::PROFILE_INFO, &Response::ProfileInfo(pi)),
        "expect": { "type": "profile_info", "protocol": pi.protocol, "slots": pi.slots, "active": pi.active,
                    "boot": pi.boot, "num_keys": pi.num_keys, "max_pairs": pi.max_pairs,
                    "page_error": pi.page_error, "key_params_len": pi.key_params_len },
    }));
    let mut pk = [KeyParams::typing(); KEYS_PER_PROFILE_READ];
    pk[0] = KeyParams::gaming();
    pk[2].actuation = 333;
    pk[2].rt_press = 21;
    pk[2].rapid_trigger = true;
    pk[3].tune = true;
    let resp = Response::ProfileKeys {
        slot: 2,
        first: 72,
        count: 4,
        keys: pk,
    };
    answers.push(json!({
        "name": "profile_keys", "request": cmd::GET_PROFILE, "bytes": checked(cmd::GET_PROFILE, &resp),
        "expect": { "type": "profile_keys", "slot": 2, "first": 72, "count": 4,
            "keys": pk.iter().map(|k| json!({
                "actuation": k.actuation, "release_point": k.release_point, "rapid_trigger": k.rapid_trigger, "rt_auto": k.rt_auto, "tune": k.tune,
                "rt_press": k.rt_press, "rt_release": k.rt_release,
                "top_deadzone": k.top_deadzone, "bottom_deadzone": k.bottom_deadzone,
            })).collect::<Vec<_>>() },
    }));
    let sp = SocdPair {
        key_a: 3,
        key_b: 70,
        mode: SocdMode::LastInputWins,
        hysteresis: 150,
    };
    answers.push(json!({
        "name": "socd", "request": cmd::GET_SOCD,
        "bytes": checked(cmd::GET_SOCD, &Response::Socd { slot: 3, pair: 7, cfg: sp }),
        "expect": { "type": "socd", "slot": 3, "pair": 7, "key_a": 3, "key_b": 70,
                    "mode": SocdMode::LastInputWins as u8, "hysteresis": 150 },
    }));
    answers.push(json!({
        "name": "extras", "request": cmd::GET_EXTRAS,
        "bytes": checked(cmd::GET_EXTRAS, &Response::Extras { slot: 2, mode: WasdMode::Analog, wasd: [4, 5, 6, 7], tap_hold: 0x0102, map: WasdMap::RACING, stick: Some(StickSocd::Neutral) }),
        "expect": { "type": "extras", "slot": 2, "mode": 1, "wasd": [4, 5, 6, 7], "tap_hold": 0x0102, "map": WasdMap::RACING.0, "stick": StickSocd::Neutral as u8 },
    }));
    // the steno slot's stroke settings, Plover HID mode in parameter byte 1, crack assist levels in bytes 2..13
    let mut edges = crack::OFF;
    edges[0] = crack::MIN_PERCENT;
    edges[crack::PAIRS - 1] = crack::MAX_PERCENT;
    for (name, enabled, mode, levels) in [
        ("stroke_off", false, PloverMode::Off, crack::OFF),
        (
            "stroke_depth_on_mirror",
            true,
            PloverMode::Mirror,
            crack::OFF,
        ),
        ("stroke_machine", false, PloverMode::Machine, crack::OFF),
        // levels set with crack assist (as read from a board), and the lowest and highest level
        ("stroke_crack_levels", false, PloverMode::Off, CRACK_SET),
        ("stroke_crack_edges", true, PloverMode::Mirror, edges),
    ] {
        let mut cfg = DepthStrokeCfg::OFF;
        cfg.enabled = enabled;
        cfg.plover = mode;
        cfg.crack = levels;
        answers.push(json!({
            "name": name, "request": cmd::GET_STROKE,
            "bytes": checked(cmd::GET_STROKE, &Response::Stroke { slot: 2, cfg }),
            "expect": { "type": "stroke", "slot": 2, "enabled": enabled, "plover": mode as u8, "crack": levels },
        }));
    }
    // a mode that does not exist, a flag that does not, a crack level out of range, and a reserved parameter byte:
    // the decoder refuses the answer
    let good = Response::Stroke {
        slot: 2,
        cfg: DepthStrokeCfg::OFF,
    }
    .encode();
    for (name, at, v) in [
        ("stroke_bad_mode", 4usize, 3u8),
        ("stroke_bad_flag", 3, 2),
        ("stroke_crack_below_min", 5, crack::MIN_PERCENT - 1),
        (
            "stroke_crack_above_max",
            4 + crack::PAIRS,
            crack::MAX_PERCENT + 1,
        ),
        ("stroke_reserved_byte", 5 + crack::PAIRS, 1),
        ("stroke_reserved_last", 2 + STROKE_PARAMS_LEN, 1),
    ] {
        let mut b = good;
        b[at] = v;
        assert_eq!(Response::decode(cmd::GET_STROKE, &b), None);
        answers.push(
            json!({ "name": name, "request": cmd::GET_STROKE, "bytes": hex(&b), "expect": null }),
        );
    }
    // protocol 5: key modes, the heartbeat's answer, a mode change acknowledged
    let modes = modes_where(|i| match i % 7 {
        0 => KeyMode::Stream,
        3 => KeyMode::Raw,
        _ => KeyMode::Normal,
    });
    let b = km::Response::KeyModes { slot: 2, modes }.encode();
    assert_eq!(
        km::Response::decode(ev::GET_KEY_MODES, &b),
        Some(km::Response::KeyModes { slot: 2, modes })
    );
    answers.push(json!({
        "name": "key_modes", "request": ev::GET_KEY_MODES, "bytes": hex(&b),
        "expect": { "type": "key_modes", "slot": 2, "modes": modes.iter().map(|m| *m as u8).collect::<Vec<_>>() },
    }));
    let mut bad_modes = b;
    bad_modes[3] |= 3; // the value 3 is no mode
    assert_eq!(km::Response::decode(ev::GET_KEY_MODES, &bad_modes), None);
    answers.push(json!({ "name": "key_modes_bad_value", "request": ev::GET_KEY_MODES, "bytes": hex(&bad_modes), "expect": null }));
    for (name, sw, expect) in [
        (
            "heartbeat_raw_on",
            km::SwitchState {
                active: 2,
                override_on: true,
                raw_on: true,
                pending: None,
                keymap_page: 2,
                dry_on: false,
            },
            json!({ "type": "switch", "active": 2, "override": true, "raw_on": true, "pending": null, "keymap_page": 2, "dry_on": false }),
        ),
        (
            "heartbeat_pending",
            km::SwitchState {
                active: 1,
                override_on: false,
                raw_on: false,
                pending: Some(3),
                keymap_page: 0,
                dry_on: false,
            },
            json!({ "type": "switch", "active": 1, "override": false, "raw_on": false, "pending": 3, "keymap_page": 0, "dry_on": false }),
        ),
        (
            "heartbeat_dry",
            km::SwitchState {
                active: 1,
                override_on: false,
                raw_on: false,
                pending: None,
                keymap_page: 0,
                dry_on: true,
            },
            json!({ "type": "switch", "active": 1, "override": false, "raw_on": false, "pending": null, "keymap_page": 0, "dry_on": true }),
        ),
    ] {
        let b = km::Response::Switch(sw).encode();
        assert_eq!(
            km::Response::decode(ev::HOST_HEARTBEAT, &b),
            Some(km::Response::Switch(sw))
        );
        answers.push(json!({ "name": name, "request": ev::HOST_HEARTBEAT, "bytes": hex(&b), "expect": expect }));
    }
    // keymap page: a mix of actions, and the layers that are on now
    let acts = [
        Action::Key(0x04),
        Action::KeyMods(0x06, 0x01),
        Action::Consumer(0xE2),
        Action::Fn,
        Action::Mo(3),
        Action::ModTap(0x2B, 0xE1),
        Action::Transparent,
        Action::NoOp,
        Action::Mouse(steno_common::mouse::MouseAction::Left),
        Action::Profile(1, 0),
        Action::TapDance(Sub::Key(4), Sub::Mo(1)),
        Action::OneShot(0xE1),
        Action::Cmd(7),
        Action::Knob(2),
    ];
    let mut actions = [Action::Transparent; km::ACTIONS_PER_REPORT];
    actions.copy_from_slice(&acts);
    let km_resp = km::Response::Keymap {
        slot: 2,
        layer: 1,
        first: 14,
        count: 14,
        actions,
    };
    let b = km_resp.encode();
    assert_eq!(km::Response::decode(ev::GET_KEYMAP, &b), Some(km_resp));
    let raw_actions: Vec<Value> = acts
        .iter()
        .map(|a| json!(a.encode().unwrap().to_vec()))
        .collect();
    answers.push(json!({
        "name": "keymap_page", "request": ev::GET_KEYMAP, "bytes": hex(&b),
        "expect": { "type": "keymap", "slot": 2, "layer": 1, "first": 14, "count": 14, "actions": raw_actions },
    }));
    let layers_resp = km::Response::Layers {
        slot: 2,
        priority: [0, 2, 1, 1, 1, 1],
        on: 0b11,
    };
    let b = layers_resp.encode();
    assert_eq!(km::Response::decode(ev::GET_LAYERS, &b), Some(layers_resp));
    answers.push(json!({
        "name": "layers", "request": ev::GET_LAYERS, "bytes": hex(&b),
        "expect": { "type": "layers", "slot": 2, "priority": [0, 2, 1, 1, 1, 1], "on": 3 },
    }));
    answers.push(json!({
        "name": "ack_set_key_modes", "request": ev::SET_KEY_MODES, "bytes": hex(&set_modes_ack(NUM_KEYS).encode()),
        "expect": { "type": "ack", "cmd": ev::SET_KEY_MODES, "status": 0, "detail": NUM_KEYS },
    }));
    // reserved flag bits in a key's parameters: the decoder refuses the whole answer
    let mut reserved = resp.encode();
    reserved[5 + 12] |= 8;
    assert_eq!(Response::decode(cmd::GET_PROFILE, &reserved), None);
    answers.push(json!({ "name": "profile_keys_reserved_bit", "request": cmd::GET_PROFILE, "bytes": hex(&reserved), "expect": null }));
    // a status that is not in the table decodes to nothing; an answer for another command too
    let mut bad = [0u8; REPORT_LEN];
    bad[0] = cmd::INFO;
    bad[1] = 200;
    assert_eq!(Response::decode(cmd::INFO, &bad), None);
    answers.push(json!({ "name": "unknown_status", "request": cmd::INFO, "bytes": hex(&bad), "expect": null }));
    assert_eq!(
        Response::decode(cmd::CAL_REST, &ack(cmd::INFO, Status::Ok, 0).encode()),
        None
    );
    answers.push(json!({
        "name": "wrong_command", "request": cmd::CAL_REST, "bytes": hex(&ack(cmd::INFO, Status::Ok, 0).encode()),
        "expect": null,
    }));

    json!({ "requests": requests, "answers": answers })
}

/// Object keys in order, whatever features other crates in the same build switch on for serde_json.
fn sorted(v: Value) -> Value {
    match v {
        Value::Object(m) => {
            let mut e: Vec<(String, Value)> = m.into_iter().map(|(k, v)| (k, sorted(v))).collect();
            e.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(e.into_iter().collect())
        }
        Value::Array(a) => Value::Array(a.into_iter().map(sorted).collect()),
        other => other,
    }
}

fn build() -> String {
    let doc = json!({
        "note": "Written by firmware/common/tests/webhid_golden.rs. Do not edit by hand.",
        "constants": constants(),
        "default_keymaps": default_keymaps(),
        "vectors": vectors(),
        "sessions": sessions(),
    });
    let mut s = serde_json::to_string_pretty(&sorted(doc)).unwrap();
    s.push('\n');
    s
}

#[test]
fn the_golden_bytes_match_the_protocol() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden");
    let path = format!("{dir}/webhid.json");
    let now = build();
    if std::env::var("UPDATE_GOLDEN").is_ok() {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(&path, &now).unwrap();
    }
    let stored = std::fs::read_to_string(&path).expect("run once with UPDATE_GOLDEN=1");
    assert!(
        stored == now,
        "the protocol changed: regenerate with UPDATE_GOLDEN=1, then update the WebHID page (firmware/tools/build-webhid.py, check-webhid.js)"
    );
}
