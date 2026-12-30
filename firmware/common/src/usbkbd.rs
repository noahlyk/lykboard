//! The keyboard interface and its host: which report the host reads, the requests HID 1.11 asks of a boot keyboard,
//! the idle rate.
//!
//! **Which report.** Interface 0 is a boot keyboard (subclass 1, protocol 1) whose report descriptor is the 29-byte
//! NKRO report (`hid::NKRO_REPORT_DESCRIPTOR`). An operating system reads that descriptor before it polls the
//! endpoint, and HID 1.11 7.2.6 has every device start in the report protocol. A BIOS or UEFI setup screen reads no
//! report descriptor: it sends SET_PROTOCOL(boot) (HID 1.11 F.4: "The system shall issue a Set_Protocol request to
//! the keyboard after configuring", EDK2's `UsbKbDxe` does) and takes 8-byte boot reports (Appendix B). Some hosts do
//! neither: KVM switches and other fixed-format hosts that parse every keyboard as a boot keyboard, and a BIOS that
//! skips the request. A 29-byte NKRO report there is garbage, or overruns an 8-byte buffer.
//!
//! So the format follows what the host has done ([`Keyboard::boot_format`]):
//!
//! - it set a protocol since the last bus reset: that protocol;
//! - otherwise it has read this interface's report descriptor since power-up: the report protocol (an OS);
//! - otherwise (a host that never read the descriptor and never chose): the boot report, which is the only format
//!   such a host can read.
//!
//! The descriptor read is kept over bus resets: Windows' HID driver resets the port to recover from errors and goes on
//! polling without reading the descriptor again, and it must keep getting the NKRO report. Linux reads it again
//! after every reset (`hid_post_reset`). A protocol set is not kept (HID 1.11 F.3: "upon reset, return to the
//! non-boot protocol").
//!
//! The format in force is mirrored into the app's flag for the boot protocol, which also puts the scan in its BIOS
//! mode (the steno keys type as plain keys, no gaming profile). It is published only on USB events (a SETUP, a bus
//! reset), so a board with no USB host (on the cell, on a charger) never sees it set.
//!
//! **Requests** (HID 1.11 Appendix G, boot keyboard): GET_REPORT, GET_IDLE, SET_IDLE, GET_PROTOCOL and SET_PROTOCOL
//! are required, SET_REPORT is required because the keyboard has an output report (the LEDs). embassy-usb stalls
//! GET_REPORT and GET_IDLE unless the handler answers them; [`Requests`] does. GET_REPORT(input) is the current keys in
//! the format in force; GET_REPORT(output) the LEDs as last set.
//!
//! **Idle rate** (HID 1.11 7.2.4): after SET_IDLE with a duration, the keyboard sends its current report again when that
//! long passed without a change ([`Keyboard::idle_ms`]). The default is indefinite (only changes), which is what Linux,
//! Windows and macOS set anyway; a bus reset goes back to it.

use core::sync::atomic::Ordering::Relaxed;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32};

use embassy_usb::class::hid::{HidProtocolMode, ReportId, RequestHandler};
use embassy_usb::control::OutResponse;

use crate::hid::{BOOT_REPORT_LEN, NKRO_REPORT_LEN, NkroReport};

/// The idle rate meaning "only on a change" (SET_IDLE duration 0).
pub const INDEFINITE: u32 = u32::MAX;

/// `Keyboard::host` bits.
const DESCRIPTOR_READ: u8 = 1 << 0;
const PROTOCOL_SET: u8 = 1 << 1;
const PROTOCOL_BOOT: u8 = 1 << 2;

/// bmRequestType and bRequest of GET_DESCRIPTOR to an interface; the HID report descriptor's type.
const STANDARD_INTERFACE_IN: u8 = 0x81;
const GET_DESCRIPTOR: u8 = 6;
const REPORT_DESCRIPTOR: u8 = 0x22;

/// What the keyboard interface knows of its host. One per device, shared by the USB stack's request handler
/// ([`Requests`]), the SETUP observer and the keyboard's report task.
pub struct Keyboard {
    interface: u8,
    /// The format in force, for the rest of the firmware (the app's boot protocol flag).
    boot: &'static AtomicBool,
    /// The host's keyboard LEDs as last set (0xFF: never), owned by the app.
    leds: &'static AtomicU8,
    host: AtomicU8,
    idle_ms: AtomicU32,
    current: [AtomicU8; NKRO_REPORT_LEN],
}

impl Keyboard {
    /// `interface`: the keyboard's interface number; `boot`: the flag that mirrors the format in force; `leds`: where
    /// the LED output report goes.
    pub const fn new(interface: u8, boot: &'static AtomicBool, leds: &'static AtomicU8) -> Self {
        Self {
            interface,
            boot,
            leds,
            host: AtomicU8::new(0),
            idle_ms: AtomicU32::new(INDEFINITE),
            current: [const { AtomicU8::new(0) }; NKRO_REPORT_LEN],
        }
    }

    /// Every SETUP packet the host sends, before the stack handles it.
    pub fn setup(&self, s: [u8; 8]) {
        if s[0] == STANDARD_INTERFACE_IN
            && s[1] == GET_DESCRIPTOR
            && s[3] == REPORT_DESCRIPTOR
            && u16::from_le_bytes([s[4], s[5]]) == u16::from(self.interface)
        {
            self.host.fetch_or(DESCRIPTOR_READ, Relaxed);
        }
        self.publish();
    }

    /// A bus reset: the protocol and the idle rate go back to their defaults; a descriptor read stays known.
    pub fn bus_reset(&self) {
        self.host.fetch_and(DESCRIPTOR_READ, Relaxed);
        self.idle_ms.store(INDEFINITE, Relaxed);
        self.publish();
    }

    /// The host reads 8-byte boot reports (module docs).
    pub fn boot_format(&self) -> bool {
        let h = self.host.load(Relaxed);
        if h & PROTOCOL_SET != 0 {
            h & PROTOCOL_BOOT != 0
        } else {
            h & DESCRIPTOR_READ == 0
        }
    }

    /// The host has read the keyboard's report descriptor since power-up.
    pub fn descriptor_read(&self) -> bool {
        self.host.load(Relaxed) & DESCRIPTOR_READ != 0
    }

    /// The protocol the host set since the last bus reset (`Some(true)`: boot), if it set one.
    pub fn protocol_set(&self) -> Option<bool> {
        let h = self.host.load(Relaxed);
        (h & PROTOCOL_SET != 0).then_some(h & PROTOCOL_BOOT != 0)
    }

    fn publish(&self) {
        self.boot.store(self.boot_format(), Relaxed);
    }

    fn set_protocol(&self, boot: bool) {
        let b = if boot { PROTOCOL_BOOT } else { 0 };
        self.host.fetch_and(DESCRIPTOR_READ, Relaxed);
        self.host.fetch_or(PROTOCOL_SET | b, Relaxed);
        self.publish();
    }

    /// The keys as they are now (what GET_REPORT and an idle repeat send).
    pub fn set_current(&self, r: &NkroReport) {
        for (c, b) in self.current.iter().zip(r.0) {
            c.store(b, Relaxed);
        }
    }

    pub fn current(&self) -> NkroReport {
        NkroReport(core::array::from_fn(|i| self.current[i].load(Relaxed)))
    }

    /// `r` as the host reads it, into `out`; returns its length (8 for the boot report, 29 for NKRO).
    pub fn encode(&self, r: &NkroReport, out: &mut [u8; NKRO_REPORT_LEN]) -> usize {
        if self.boot_format() {
            out[..BOOT_REPORT_LEN].copy_from_slice(&r.to_boot().0);
            BOOT_REPORT_LEN
        } else {
            *out = r.0;
            NKRO_REPORT_LEN
        }
    }

    /// The idle rate the host set, ms; `None` while it is indefinite.
    pub fn idle_ms(&self) -> Option<u32> {
        Some(self.idle_ms.load(Relaxed)).filter(|&ms| ms != INDEFINITE)
    }

    /// The request handler for the stack (`hid::Config::request_handler`).
    pub const fn requests(&'static self) -> Requests {
        Requests(self)
    }
}

/// The keyboard interface's HID class requests (module docs).
pub struct Requests(&'static Keyboard);

impl RequestHandler for Requests {
    fn get_report(&mut self, id: ReportId, buf: &mut [u8]) -> Option<usize> {
        match id {
            ReportId::In(0) => {
                let mut out = [0; NKRO_REPORT_LEN];
                let n = self.0.encode(&self.0.current(), &mut out);
                buf.get_mut(..n)?.copy_from_slice(&out[..n]);
                Some(n)
            }
            ReportId::Out(0) => {
                let leds = self.0.leds.load(Relaxed);
                *buf.first_mut()? = if leds == 0xFF { 0 } else { leds };
                Some(1)
            }
            _ => None,
        }
    }

    /// The LED output report (no LEDs on the board; steno reads Num Lock and Caps Lock from it).
    fn set_report(&mut self, _id: ReportId, data: &[u8]) -> OutResponse {
        if let Some(&leds) = data.first() {
            self.0.leds.store(leds, Relaxed);
        }
        OutResponse::Accepted
    }

    fn get_protocol(&self) -> HidProtocolMode {
        if self.0.boot_format() {
            HidProtocolMode::Boot
        } else {
            HidProtocolMode::Report
        }
    }

    fn set_protocol(&mut self, protocol: HidProtocolMode) -> OutResponse {
        self.0.set_protocol(protocol == HidProtocolMode::Boot);
        OutResponse::Accepted
    }

    fn get_idle_ms(&mut self, id: Option<ReportId>) -> Option<u32> {
        matches!(id, None | Some(ReportId::In(0))).then(|| self.0.idle_ms.load(Relaxed))
    }

    fn set_idle_ms(&mut self, id: Option<ReportId>, duration_ms: u32) {
        if matches!(id, None | Some(ReportId::In(0))) {
            self.0.idle_ms.store(duration_ms, Relaxed);
        }
    }
}
