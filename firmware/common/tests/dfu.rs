//! A successful download must end with `dfu-util` exiting 0, so the last status has to reach the host.
//!
//! dfu-util 0.11 (`dfuload_do_dnload`): after the zero-length DNLOAD it sends GETSTATUS; a failed transfer there is
//! exit 74 ("unable to read DFU status after completion"); `dfuMANIFEST(-SYNC)` makes it poll again; dfuIDLE ends the
//! download successfully. embassy-usb 0.6 answers GETSTATUS from `control_in`, and without
//! `MANIFESTATION_TOLERANT` but with `WILL_DETACH` it resets the chip inside it, before the answer is sent.

use std::cell::Cell;
use std::rc::Rc;

use embassy_usb::Handler as _;
use embassy_usb::class::dfu::consts::{DfuAttributes, Status};
use embassy_usb::class::dfu::dfu_mode::{DfuState, Handler};
use embassy_usb::control::{InResponse, Recipient, Request, RequestType};
use embassy_usb_driver::Direction;
use steno_common::dfu::ATTRIBUTES;

const DNLOAD: u8 = 1;
const GETSTATUS: u8 = 3;
const DFU_IDLE: u8 = 2;
const DNLOAD_IDLE: u8 = 5;

#[derive(Default)]
struct Seen {
    finished: Cell<bool>,
    reset: Cell<bool>,
}

struct Writer(Rc<Seen>);

impl Handler for Writer {
    fn start(&mut self) -> Result<(), Status> {
        Ok(())
    }
    fn write(&mut self, _data: &[u8]) -> Result<(), Status> {
        Ok(())
    }
    fn finish(&mut self) -> Result<(), Status> {
        self.0.finished.set(true);
        Ok(())
    }
    fn system_reset(&mut self) {
        self.0.reset.set(true);
    }
}

const fn request(direction: Direction, request: u8, value: u16, length: u16) -> Request {
    Request {
        direction,
        request_type: RequestType::Class,
        recipient: Recipient::Interface,
        request,
        value,
        index: 0,
        length,
    }
}

fn state_of(dfu: &mut DfuState<Writer>) -> u8 {
    let mut buf = [0; 64];
    match dfu.control_in(request(Direction::In, GETSTATUS, 0, 6), &mut buf) {
        Some(InResponse::Accepted(r)) => {
            assert_eq!(r[0], 0, "status OK");
            r[4]
        }
        _ => panic!("no status"),
    }
}

#[test]
fn the_final_status_reaches_dfu_util_before_any_reset() {
    let seen = Rc::new(Seen::default());
    let attrs = DfuAttributes::from_bits(ATTRIBUTES).expect("known bits");
    assert!(attrs.contains(DfuAttributes::CAN_DOWNLOAD));
    let mut dfu = DfuState::new(Writer(seen.clone()), attrs);
    dfu.control_out(request(Direction::Out, DNLOAD, 0, 16), &[0; 16]);
    assert_eq!(state_of(&mut dfu), DNLOAD_IDLE);
    dfu.control_out(request(Direction::Out, DNLOAD, 1, 0), &[]);
    assert!(seen.finished.get(), "the image is complete");
    assert_eq!(state_of(&mut dfu), DFU_IDLE, "dfu-util is done");
    assert!(!seen.reset.get(), "reset before the status was sent");
}
