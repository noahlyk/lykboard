//! UART framing, settings, queue, vendor commands, the BLE report map.

#![allow(clippy::cast_possible_truncation)]

use radio_link::ble::{self, PAIR_WINDOW_MS, PairWindow};
use radio_link::gesture::{CONFIRM_HOLD_MS, CONFIRM_WINDOW_MS, Confirm, FN_KEY, SPACE_KEY};
use radio_link::queue::{DEPTH, ReportQueue, STALE_MS};
use radio_link::report::{Held, Report};
use radio_link::settings::{Bond, Settings};
use radio_link::uart::{
    self, Decoder, Inbox, LinkState, Mode, Numbered, Outgoing, Power, SEND_TRIES, Status, ToHost,
    ToRadio, TxPower,
};
use radio_link::vendor::{DeviceStatus, Request, bench, cmd, result};
use steno_common::gamepad::GamepadReport;
use steno_common::hid::{ConsumerReport, NkroReport, key};
use steno_common::keymap::{Action, resolve};
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::mouse::MouseReport;
use steno_common::settings::TRAVEL_FULL;

fn kb(usages: &[u8]) -> Report {
    let mut r = NkroReport::default();
    for &u in usages {
        r.set(u);
    }
    Report::Keyboard(r)
}

fn reports() -> [Report; 4] {
    [
        kb(&[key::A, key::LSHIFT]),
        Report::Consumer(ConsumerReport::new(0xE9)),
        Report::Mouse(MouseReport {
            buttons: 1,
            dx: -3,
            dy: 400,
            wheel: -1,
            pan: 0,
        }),
        Report::Gamepad(GamepadReport {
            x: -100,
            y: 32767,
            ..GamepadReport::ZERO
        }),
    ]
}

fn round<M: uart::Message + PartialEq + std::fmt::Debug>(m: M) {
    let mut f = [0; uart::MAX_FRAME];
    let n = uart::encode(&m, &mut f);
    assert!(f[..n - 1].iter().all(|&b| b != 0));
    assert_eq!(f[n - 1], 0);
    let mut d = Decoder::new();
    let got: Vec<M> = f[..n].iter().filter_map(|&b| d.push(b)).collect();
    assert_eq!(got, [m]);
}

#[test]
fn every_message_survives_the_wire() {
    for r in reports() {
        round(ToRadio::Report(r));
        round(Numbered(255, ToRadio::Report(r)));
    }
    for m in [
        ToRadio::Power(Power::Idle),
        ToRadio::SetMode(Mode::Dongle),
        ToRadio::SetKey([0; 32]),
        ToRadio::SetKey([255; 32]),
        ToRadio::PairBle,
        ToRadio::SetBatteryLeds(true),
        ToRadio::Passkey(123_456),
        ToRadio::Battery(55, true),
        ToRadio::GetStatus,
        ToRadio::SetTxPower(TxPower::Plus8),
        ToRadio::SetTxPower(TxPower::Minus8),
    ] {
        round(m);
        round(Numbered(0, m));
    }
    round(ToHost::Ack(0));
    round(ToHost::Status(Status {
        mode: Mode::Ble,
        state: Some(LinkState::Connected),
        leds: 2,
        fingerprint: [0, 1, 2, 3],
        bonded: true,
        battery_leds: false,
        passkey: true,
    }));
}

#[test]
fn damaged_frames_are_dropped() {
    let mut f = [0; uart::MAX_FRAME];
    let m = ToRadio::Report(kb(&[key::A]));
    let n = uart::encode(&m, &mut f);
    for i in 0..n - 1 {
        for bit in 0..8 {
            let mut bad = f;
            bad[i] ^= 1 << bit;
            let mut d = Decoder::new();
            let got: Vec<ToRadio> = bad[..n].iter().filter_map(|&b| d.push(b)).collect();
            assert!(got.iter().all(|&g| g == m), "byte {i} bit {bit}: {got:?}");
        }
    }
    // noise, then a good frame
    let mut d = Decoder::new();
    for i in 0..1000u32 {
        let _: Option<ToRadio> = d.push((i * 37 % 255) as u8 + 1);
    }
    let _: Option<ToRadio> = d.push(0);
    let got: Vec<ToRadio> = f[..n].iter().filter_map(|&b| d.push(b)).collect();
    assert_eq!(got, [m]);
}

#[test]
fn queue_keeps_taps_adds_mouse_and_drops_stale_history() {
    let mut q = ReportQueue::new();
    q.push(kb(&[key::A]), 0);
    q.push(kb(&[key::A]), 1);
    q.push(kb(&[]), 2);
    let m = |dx| {
        Report::Mouse(MouseReport {
            dx,
            ..MouseReport::ZERO
        })
    };
    q.push(m(3), 3);
    q.push(m(4), 4);
    assert_eq!(q.pop(5), Some(kb(&[key::A])));
    assert_eq!(q.pop(5), Some(kb(&[])));
    assert_eq!(q.pop(5), Some(m(7)));
    assert_eq!(q.pop(5), None);

    // typed while the link was away: only the newest state arrives
    for u in key::A..key::A + 10 {
        q.push(kb(&[u]), 100);
    }
    assert_eq!(q.pop(101 + STALE_MS), Some(kb(&[key::A + 9])));
    assert!(matches!(q.pop(101 + STALE_MS), Some(Report::Consumer(_))));
    assert_eq!(q.pop(101 + STALE_MS), None);

    // overflow collapses too
    for i in 0..=(DEPTH as u8) {
        q.push(kb(&[key::A + i % 20]), 5000);
    }
    assert_eq!(q.pop(5000), Some(kb(&[key::A + DEPTH as u8 % 20])));
}

#[test]
fn resync_sends_only_what_is_down() {
    let mut q = ReportQueue::new();
    q.push(kb(&[key::A]), 0);
    q.push(kb(&[]), 0);
    q.resync(1);
    assert_eq!(q.pop(1), None);
    q.push(kb(&[key::B]), 1);
    q.resync(2);
    assert_eq!(q.pop(2), Some(kb(&[key::B])));
}

#[test]
fn held_releases_exactly_what_is_down() {
    let mut h = Held::default();
    assert_eq!(h.release().count(), 0);
    for r in reports() {
        h.note(&r);
    }
    let out: Vec<_> = h.release().collect();
    assert_eq!(out.len(), 4);
    for r in &out {
        h.note(r);
    }
    assert!(!h.any());
}

#[test]
fn settings_round_trip_and_reject_damage() {
    let s = Settings {
        mode: Mode::Dongle,
        battery_leds: true,
        key: Some([9; 32]),
        bonds: [
            Some(Bond {
                ltk: [1; 16],
                address: [2; 6],
                address_random: true,
                irk: Some([3; 16]),
                authenticated: true,
            }),
            None,
            Some(Bond {
                ltk: [4; 16],
                address: [5; 6],
                address_random: false,
                irk: None,
                authenticated: false,
            }),
        ],
        active: 2,
        tx_power: TxPower::Minus4,
    };
    let b = s.serialize();
    assert_eq!(Settings::deserialize(&b), s);
    assert_eq!(
        Settings::deserialize(&Settings::default().serialize()),
        Settings::default()
    );
    assert_eq!(
        Settings::deserialize(&[0xFF; radio_link::settings::LEN]),
        Settings::default()
    );
    for i in 0..b.len() {
        let mut bad = b;
        bad[i] ^= 4;
        assert_eq!(Settings::deserialize(&bad), Settings::default(), "byte {i}");
    }
}

#[test]
fn vendor_commands_round_trip() {
    for r in [
        Request::Status,
        Request::SetKey([5; 32]),
        Request::SetMode(Mode::Off),
        Request::Forget,
        Request::BatteryLeds(true),
        Request::Bench(0),
        Request::Bench(bench::ALL),
        Request::TxPower(TxPower::Dbm0),
        Request::TxPower(TxPower::Plus8),
        Request::SwitchOffUsb(None),
        Request::SwitchOffUsb(Some(false)),
        Request::SwitchOffUsb(Some(true)),
        Request::HubMode(None),
        Request::HubMode(Some(false)),
        Request::HubMode(Some(true)),
    ] {
        assert_eq!(Request::decode(&r.encode()), Some(r));
        assert!((cmd::FIRST..=cmd::LAST).contains(&r.encode()[0]));
    }
    let s = DeviceStatus {
        mode: Mode::Ble,
        link: Some(LinkState::Pairing),
        fingerprint: [1, 2, 3, 4],
        bonded: true,
        battery_leds: true,
        source: 2,
        tier: 3,
        battery_mv: 3912,
        battery_percent: 70,
        charging: true,
        switch_on: true,
    };
    assert_eq!(
        DeviceStatus::decode(&s.encode(cmd::STATUS, result::OK)),
        (result::OK, s)
    );
}

/// The switch rule is the keyboard's own: never relayed to the radio, an unknown byte refused.
#[test]
fn the_switch_rule_is_answered_by_the_keyboard() {
    for set in [None, Some(false), Some(true)] {
        assert_eq!(
            Request::SwitchOffUsb(set).for_keyboard(|| panic!("asked")),
            Err(result::BAD_ARGUMENT)
        );
    }
    let mut b = Request::SwitchOffUsb(None).encode();
    assert_eq!(b[..2], [cmd::SWITCH_OFF_USB, 0]);
    b[1] = 3;
    assert_eq!(Request::decode(&b), None);
}

/// Hub mode too: the keyboard's own board flag, never relayed, an unknown byte refused, its own command code.
#[test]
fn hub_mode_is_answered_by_the_keyboard() {
    for set in [None, Some(false), Some(true)] {
        assert_eq!(
            Request::HubMode(set).for_keyboard(|| panic!("asked")),
            Err(result::BAD_ARGUMENT)
        );
    }
    assert_eq!(Request::HubMode(None).encode()[..2], [cmd::HUB_MODE, 0]);
    assert_eq!(
        Request::HubMode(Some(false)).encode()[..2],
        [cmd::HUB_MODE, 1]
    );
    assert_eq!(
        Request::HubMode(Some(true)).encode()[..2],
        [cmd::HUB_MODE, 2]
    );
    assert_ne!(cmd::HUB_MODE, cmd::SWITCH_OFF_USB);
    let mut b = Request::HubMode(None).encode();
    b[1] = 3;
    assert_eq!(Request::decode(&b), None);
}

#[test]
fn ble_report_map_is_well_formed_and_carries_every_default_key() {
    // four application collections, each with its report ID, all closed
    let map = ble::REPORT_MAP;
    let (mut i, mut depth, mut ids) = (0, 0i32, Vec::new());
    while i < map.len() {
        let len = [0, 1, 2, 4][usize::from(map[i] & 3)];
        match map[i] & 0xFC {
            0xA0 => depth += 1,
            0xC0 => depth -= 1,
            0x84 => ids.push(map[i + 1]),
            _ => {}
        }
        i += 1 + len;
    }
    assert_eq!((i, depth), (map.len(), 0));
    assert_eq!(ids, [1, 2, 3, 4]);
    // the cut keyboard report holds every usage a default keymap can send
    let limit = (ble::KEYBOARD_BITMAP * 8) as u8;
    assert!(key::F24.max(key::APPLICATION) < limit);
}

#[test]
fn the_pair_key_and_bluetooth_pairing_need_the_gesture() {
    for r in [Request::Forget, Request::SetKey([1; 32])] {
        assert_eq!(r.for_keyboard(|| false), Err(result::NEEDS_HAND));
        assert!(r.for_keyboard(|| true).is_ok());
    }
    assert_eq!(Request::Forget.for_keyboard(|| true), Ok(ToRadio::PairBle));
    // nothing else asks for it (and so does not use it up)
    for r in [
        Request::Status,
        Request::SetMode(Mode::Ble),
        Request::BatteryLeds(true),
        Request::TxPower(TxPower::Dbm0),
    ] {
        assert!(r.for_keyboard(|| panic!("asked")).is_ok());
    }
}

#[test]
fn tx_power_defaults_to_zero_dbm_and_old_records_read_so() {
    assert_eq!(TxPower::default().dbm(), 0);
    assert_eq!(Settings::default().tx_power, TxPower::Dbm0);
    // a record written before the field existed has 0 in that byte (and the same CRC rules): 0 dBm
    let mut b = Settings::default().serialize();
    assert_eq!(b[78], 0);
    b[78] = 9;
    // a damaged byte fails the CRC and the whole record reads as defaults, so 0 dBm again
    assert_eq!(Settings::deserialize(&b).tx_power, TxPower::Dbm0);
    for (v, dbm) in [(0, 0), (1, 4), (2, 8), (3, -4), (4, -8)] {
        assert_eq!(TxPower::from_u8(v).unwrap().dbm(), dbm);
    }
    assert_eq!(TxPower::from_u8(5), None);
    // an unknown power is a bad argument, not the nearest power
    let mut r = Request::TxPower(TxPower::Dbm0).encode();
    r[1] = 77;
    assert_eq!(Request::decode(&r), None);
}

#[test]
fn bench_flags_are_answered_by_the_keyboard_and_never_sent_on() {
    assert_eq!(
        Request::Bench(bench::RADIO_WHILE_WIRED).for_keyboard(|| panic!("asked")),
        Err(result::BAD_ARGUMENT)
    );
    // flags that do not exist are refused
    let mut r = Request::Bench(0).encode();
    r[1] = 0x80;
    assert_eq!(Request::decode(&r), None);
}

/// Travel of every key, with the keys `ids` all the way down.
fn travel(ids: &[&str]) -> [u16; NUM_KEYS] {
    let mut d = [0; NUM_KEYS];
    for id in ids {
        d[key_index(id).unwrap()] = TRAVEL_FULL;
    }
    d
}

#[test]
fn the_gesture_is_the_two_physical_keys_held_for_two_seconds() {
    // the keys printed as Fn and Space; no keymap is involved, so none can move them
    let both = travel(&[FN_KEY, SPACE_KEY]);
    let of = |id| resolve(key_index(id).unwrap(), false);
    assert_eq!(of(FN_KEY), Action::Fn);
    assert_eq!(of(SPACE_KEY), Action::Key(key::SPACE));

    let mut c = Confirm::default();
    for t in 0..CONFIRM_HOLD_MS {
        assert!(!c.scan(&both, t));
    }
    assert!(!c.take(CONFIRM_HOLD_MS - 1), "armed early");
    c.scan(&both, CONFIRM_HOLD_MS);
    // once, for one command
    assert!(c.take(CONFIRM_HOLD_MS + 1));
    assert!(!c.take(CONFIRM_HOLD_MS + 2));
    // holding on does not arm again, and letting go is not a tap
    c.scan(&both, 3 * CONFIRM_HOLD_MS);
    assert!(!c.take(3 * CONFIRM_HOLD_MS));
    assert!(!c.scan(&travel(&[]), 3 * CONFIRM_HOLD_MS + 1));

    // the window is short
    let mut c = Confirm::default();
    c.scan(&both, 0);
    c.scan(&both, CONFIRM_HOLD_MS);
    assert!(!c.take(CONFIRM_HOLD_MS + CONFIRM_WINDOW_MS));

    // other keys, one of the two, or a hold with a gap do nothing
    for keys in [
        &[FN_KEY][..],
        &[SPACE_KEY],
        &[FN_KEY, "T3"],
        &["T2", SPACE_KEY],
    ] {
        let mut c = Confirm::default();
        c.scan(&travel(keys), 0);
        c.scan(&travel(keys), CONFIRM_HOLD_MS);
        assert!(!c.take(CONFIRM_HOLD_MS), "{keys:?}");
    }
    let mut c = Confirm::default();
    c.scan(&both, 0);
    c.scan(&travel(&[FN_KEY]), 1000);
    c.scan(&both, 1100);
    c.scan(&both, CONFIRM_HOLD_MS + 100);
    assert!(!c.take(CONFIRM_HOLD_MS + 100));
}

#[test]
fn a_short_press_of_the_gesture_keys_is_still_the_dongle_key() {
    let mut c = Confirm::default();
    assert!(!c.scan(&travel(&[FN_KEY]), 0));
    assert!(!c.scan(&travel(&[FN_KEY, SPACE_KEY]), 10));
    assert!(c.scan(&travel(&[FN_KEY]), 100));
    // Space typed first, Fn after: the same, Space was never a character the other way round
    assert!(!c.scan(&travel(&[]), 200));
    assert!(!c.take(200));
}

#[test]
fn bluetooth_pairing_is_open_only_for_a_while_after_it_was_asked_for() {
    // no bond and not asked: silent, whatever mode switching led here
    let mut w = PairWindow::default();
    assert_eq!(ble::advertising(false, w.left(5)), None);
    assert_eq!(
        ble::advertising(true, w.left(5)),
        Some(LinkState::Searching)
    );
    w.open(1000);
    assert_eq!(w.left(1000), Some(PAIR_WINDOW_MS));
    assert_eq!(
        ble::advertising(false, w.left(1001)),
        Some(LinkState::Pairing)
    );
    assert_eq!(w.left(1000 + PAIR_WINDOW_MS), None);
    // and it does not come back when the clock wraps
    assert_eq!(w.left(1001), None);
    w.open(0);
    w.close();
    assert_eq!(w.left(1), None);
}

/// The F723 sends `msg`; the module hears nothing before attempt `hears_from`, and its first `lost_acks`
/// acknowledgements are lost. Returns whether the F723 got one, and what the module applied.
fn uart_send(
    inbox: &mut Inbox,
    seq: u8,
    msg: ToRadio,
    hears_from: u8,
    mut lost_acks: u8,
) -> (bool, Vec<ToRadio>) {
    let mut out = Outgoing::new(seq, msg);
    let (mut module, mut f723) = (Decoder::new(), Decoder::new());
    let (mut attempt, mut applied) = (0, Vec::new());
    while let Some(frame) = out.attempt() {
        attempt += 1;
        if attempt < hears_from {
            continue;
        }
        for &b in frame {
            let Some(Numbered(n, m)) = module.push(b) else {
                continue;
            };
            if inbox.accept(n) {
                applied.push(m);
            }
            if lost_acks > 0 {
                lost_acks -= 1;
                continue;
            }
            let mut ack = [0; uart::MAX_FRAME];
            let len = uart::encode(&ToHost::Ack(n), &mut ack);
            if ack[..len]
                .iter()
                .any(|&b| f723.push::<ToHost>(b) == Some(ToHost::Ack(seq)))
            {
                return (true, applied);
            }
        }
    }
    (false, applied)
}

#[test]
fn a_uart_frame_lost_or_not_acknowledged_is_sent_again_and_applied_once() {
    let mut inbox = Inbox::default();
    let m = ToRadio::Report(kb(&[key::A]));
    assert_eq!(uart_send(&mut inbox, 1, m, 4, 0), (true, vec![m]));
    assert_eq!(uart_send(&mut inbox, 2, m, 1, 3), (true, vec![m]));
    let k = ToRadio::SetKey([0; 32]);
    assert_eq!(uart_send(&mut inbox, 3, k, 1, 0), (true, vec![k]));
    // a radio that is not there
    assert_eq!(
        uart_send(&mut inbox, 4, k, SEND_TRIES + 1, 0),
        (false, vec![])
    );
}

#[test]
fn a_press_the_raw_gesture_used_up_does_not_select_the_dongle() {
    let both = travel(&[FN_KEY, SPACE_KEY]);
    // a plain short press selects the dongle
    let mut c = Confirm::default();
    assert!(!c.scan(&both, 0));
    assert!(c.scan(&travel(&[]), 50), "the dongle chord");
    // the same press, used by the raw profile's gesture (entering or leaving it): nothing on letting go
    let mut c = Confirm::default();
    assert!(!c.scan(&both, 0));
    c.consume();
    assert!(!c.scan(&both, 20));
    assert!(!c.scan(&travel(&[FN_KEY]), 40), "one key let go");
    assert!(!c.scan(&travel(&[]), 60), "both let go: no dongle");
    // and the next press is a normal one again
    assert!(!c.scan(&both, 100));
    assert!(c.scan(&travel(&[]), 150));
    // a held-for-2-s confirmation is not armed by a consumed press
    let mut c = Confirm::default();
    c.scan(&both, 0);
    c.consume();
    c.scan(&both, CONFIRM_HOLD_MS + 5);
    assert!(!c.take(CONFIRM_HOLD_MS + 6));
}
