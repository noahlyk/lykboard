//! UART framing, settings, queue, vendor commands, the BLE report map.

#![allow(clippy::cast_possible_truncation)]

use radio_link::ble;
use radio_link::queue::{DEPTH, ReportQueue, STALE_MS};
use radio_link::report::{Held, Report};
use radio_link::settings::{Bond, Settings};
use radio_link::uart::{
    self, Decoder, Inbox, LinkState, Mode, Numbered, Outgoing, Power, SEND_TRIES, Status, ToHost,
    ToRadio,
};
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

#[test]
fn a_program_alone_cannot_forget_the_bluetooth_host_or_write_the_key() {
    // Fn held or not: the user holds Fn for the volume keys, and a program can keep asking
    for fn_held in [false, true] {
        assert_eq!(
            Request::Forget.for_keyboard(fn_held),
            Err(result::NEEDS_HAND)
        );
    }
    assert_eq!(
        Request::SetKey([1; 32]).for_keyboard(false),
        Err(result::NEEDS_HAND)
    );
    assert_eq!(
        Request::SetKey([1; 32]).for_keyboard(true),
        Ok(ToRadio::SetKey([1; 32]))
    );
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
