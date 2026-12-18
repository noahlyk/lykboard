//! The update messages through the UART framing and the vendor reports.

use radio_link::uart::{self, Decoder, Numbered, ToHost, ToRadio};
use radio_link::update::{CHUNK_MAX, Code, Reply, Request, RxState};
use radio_link::vendor::{self, Request as Vendor, UpdateAnswer};

fn requests() -> Vec<Request> {
    vec![
        Request::Enter,
        Request::Begin {
            size: 197 * 1024,
            crc: 0xCAFE_F00D,
            version: 3,
        },
        Request::Sig {
            index: 0,
            bytes: [0xFF; 32],
        },
        Request::Sig {
            index: 1,
            bytes: [0x00; 32],
        }, // zeros survive COBS
        Request::chunk(0, &[0; CHUNK_MAX]),
        Request::chunk(4, &[0xFF; CHUNK_MAX]),
        Request::chunk(8, &[1, 0, 2, 0]),
        Request::End,
        Request::Activate,
        Request::Abort,
        Request::Status,
    ]
}

#[test]
fn every_update_request_crosses_the_uart() {
    for r in requests() {
        let mut f = [0; uart::MAX_FRAME];
        let n = uart::encode(&Numbered(9, ToRadio::Update(r)), &mut f);
        assert!(n <= uart::MAX_FRAME);
        let mut d = Decoder::new();
        let got = f[..n].iter().find_map(|&b| d.push::<Numbered>(b));
        assert_eq!(got, Some(Numbered(9, ToRadio::Update(r))), "{r:?}");
    }
}

#[test]
fn the_reply_crosses_the_uart() {
    let reply = Reply {
        op: 3,
        state: RxState::Receiving,
        code: Code::Ok,
        next: 0x1_0000,
    };
    let mut f = [0; uart::MAX_FRAME];
    let n = uart::encode(&ToHost::Update(reply), &mut f);
    let mut d = Decoder::new();
    assert_eq!(
        f[..n].iter().find_map(|&b| d.push::<ToHost>(b)),
        Some(ToHost::Update(reply))
    );
}

#[test]
fn a_damaged_update_frame_is_dropped() {
    let mut f = [0; uart::MAX_FRAME];
    let n = uart::encode(
        &Numbered(1, ToRadio::Update(Request::chunk(0, &[9; CHUNK_MAX]))),
        &mut f,
    );
    f[20] ^= 0x10;
    let mut d = Decoder::new();
    assert_eq!(f[..n].iter().find_map(|&b| d.push::<Numbered>(b)), None);
}

#[test]
fn update_requests_are_vendor_commands_the_keyboard_relays() {
    assert_eq!(vendor::cmd::UPDATE, 0xE7);
    assert_eq!(vendor::cmd::ENTER_DFU, 0xE8);
    const {
        assert!(
            vendor::cmd::UPDATE > vendor::cmd::TX_POWER
                && vendor::cmd::ENTER_DFU <= vendor::cmd::LAST
        );
    };
    for r in requests() {
        let v = Vendor::Update(r);
        let b = v.encode();
        assert_eq!(b[0], vendor::cmd::UPDATE);
        assert_eq!(Vendor::decode(&b), Some(v), "{r:?}");
        // no hand needed: the signature is the gate
        assert_eq!(
            v.for_keyboard(|| panic!("asked for a hand")),
            Ok(ToRadio::Update(r))
        );
    }
}

#[test]
fn enter_dfu_is_the_dongles_and_the_keyboard_refuses_to_relay_it() {
    let b = Vendor::EnterDfu.encode();
    assert_eq!(b[0], vendor::cmd::ENTER_DFU);
    assert_eq!(Vendor::decode(&b), Some(Vendor::EnterDfu));
    assert_eq!(
        Vendor::EnterDfu.for_keyboard(|| true),
        Err(vendor::result::BAD_ARGUMENT)
    );
}

#[test]
fn a_truncated_or_unknown_update_report_is_not_a_request() {
    let mut b = [0u8; vendor::REPORT_LEN];
    b[0] = vendor::cmd::UPDATE;
    b[1] = 0x77;
    assert_eq!(Vendor::decode(&b), None);
    b[1] = radio_link::update::op::CHUNK;
    b[6] = 200; // chunk length byte
    assert_eq!(Vendor::decode(&b), None);
}

#[test]
fn the_answer_carries_the_radios_last_reply() {
    let reply = Reply {
        op: 4,
        state: RxState::Complete,
        code: Code::ImageCrc,
        next: 77,
    };
    for a in [
        UpdateAnswer {
            result: vendor::result::OK,
            reply: Some(reply),
        },
        UpdateAnswer {
            result: vendor::result::NO_RADIO,
            reply: None,
        },
    ] {
        assert_eq!(UpdateAnswer::decode(&a.encode()), a);
    }
}
