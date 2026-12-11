//! UART framing, settings, queue, vendor commands, the BLE report map.

#![allow(clippy::cast_possible_truncation)]

use radio_link::ble;
use radio_link::queue::{DEPTH, ReportQueue, STALE_MS};
use radio_link::report::{Held, Report};
use radio_link::settings::{Bond, Settings};
use radio_link::uart::{self, Decoder, LinkState, Mode, Power, Status, ToHost, ToRadio};
use radio_link::vendor::{DeviceStatus, Request, cmd, result};
use steno_common::gamepad::GamepadReport;
use steno_common::hid::{ConsumerReport, NkroReport, key};
use steno_common::mouse::MouseReport;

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
    ] {
        round(m);
    }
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
        bond: Some(Bond {
            ltk: [1; 16],
            address: [2; 6],
            address_random: true,
            irk: Some([3; 16]),
            authenticated: true,
        }),
    };
    let b = s.serialize();
    assert_eq!(Settings::deserialize(&b), s);
    assert_eq!(
        Settings::deserialize(&Settings::default().serialize()),
        Settings::default()
    );
    assert_eq!(Settings::deserialize(&[0xFF; 96]), Settings::default());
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
