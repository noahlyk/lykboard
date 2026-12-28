//! The connection to the board: one request, one answer, plus a clock the tool can pause on (the simulated device
//! of `--selftest` runs on simulated time).

use std::time::{Duration, Instant};

use hidapi::{HidApi, HidDevice};
use steno_common::protocol::{self, REPORT_LEN, Request, Response};
use steno_common::usb_ids;

pub trait Link {
    fn call(&self, req: Request) -> Result<Response, String>;
    /// Monotonic time since the link was opened.
    fn now(&self) -> Duration;
    fn pause(&self, d: Duration);
}

pub struct HidLink {
    dev: HidDevice,
    start: Instant,
}

/// Opens the first HID interface of the board that matches `pick`.
pub fn open_interface(
    pick: impl Fn(&hidapi::DeviceInfo) -> bool,
) -> Result<(HidApi, HidDevice), String> {
    let api = HidApi::new().map_err(|e| format!("hidapi: {e}"))?;
    let info = api
        .device_list()
        .find(|d| d.vendor_id() == usb_ids::VID && d.product_id() == usb_ids::PID_APP && pick(d))
        .ok_or_else(|| {
            format!(
                "no lykboard found (USB {:04x}:{:04x}). Is the app running, and can you read its hidraw node \
                 (firmware/tools/50-lykboard.rules)?",
                usb_ids::VID,
                usb_ids::PID_APP
            )
        })?;
    let dev = info
        .open_device(&api)
        .map_err(|e| format!("open {}: {e}", info.path().to_string_lossy()))?;
    Ok((api, dev))
}

impl HidLink {
    /// The vendor interface (calibration, profiles, measurement).
    pub fn open() -> Result<Self, String> {
        let (_api, dev) = open_interface(|d| {
            d.usage_page() == 0xFF00 || d.interface_number() == i32::from(usb_ids::IF_VENDOR)
        })?;
        Ok(Self {
            dev,
            start: Instant::now(),
        })
    }
}

impl Link for HidLink {
    fn call(&self, req: Request) -> Result<Response, String> {
        let body = req.encode();
        let mut out = [0u8; REPORT_LEN + 1]; // byte 0: report ID 0 (the interface has none)
        out[1..].copy_from_slice(&body);
        self.dev.write(&out).map_err(|e| format!("write: {e}"))?;
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut buf = [0u8; REPORT_LEN];
        while Instant::now() < deadline {
            let n = self
                .dev
                .read_timeout(&mut buf, 200)
                .map_err(|e| format!("read: {e}"))?;
            if n == REPORT_LEN
                && protocol::answers(&body, &buf)
                && let Some(r) = Response::decode(body[0], &buf)
            {
                return Ok(r);
            }
        }
        Err("no answer from the board within 2 s".into())
    }

    fn now(&self) -> Duration {
        self.start.elapsed()
    }

    fn pause(&self, d: Duration) {
        std::thread::sleep(d);
    }
}
