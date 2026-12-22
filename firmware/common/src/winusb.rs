//! The DFU interfaces with Microsoft OS 2.0 descriptors, so Windows binds WinUSB to them by itself.
//!
//! No Zadig, no "driver not found" warning, and `dfu-util` works on Windows as on Linux. macOS and Linux ignore
//! these descriptors (they read the BOS but have no use for the Microsoft platform capability).
//!
//! How Windows uses them (Microsoft OS 2.0 Descriptors Specification, July 2018): a device with bcdUSB >= 0x0201
//! (embassy-usb sends 0x0210) is asked for its BOS; the Microsoft platform capability in it gives the length of the
//! descriptor set and a vendor request code; Windows then reads the set with that vendor request (wIndex 7).
//! The set says "compatible ID WINUSB" and gives the interface GUID that WinUSB registers, which is what
//! libusb (`dfu-util`) opens.
//!
//! Where the WinUSB part goes matters:
//! - [`Scope::Device`]: the DFU interface is the device's only interface (the bootloader). Windows
//!   treats a one-interface device as non-composite and only reads the device-level part of the set.
//! - [`Scope::Function`]: one function of a composite device (app and PoC image: HID plus DFU runtime). The
//!   compatible ID sits in a function subset for the DFU interface only, so the HID interfaces stay on the inbox
//!   HID driver. A device-level WINUSB here would bind WinUSB to the whole device and the keyboard would be dead.
//!
//! embassy-usb answers the vendor request itself, before any class handler sees it, and only for
//! (vendor, device, [`VENDOR_CODE`], wIndex 7). DFU requests are (class, interface): untouched (`tests/winusb.rs`).

use embassy_usb::class::dfu::{app_mode, dfu_mode};
use embassy_usb::control::{OutResponse, Recipient, Request, RequestType};
use embassy_usb::driver::Driver;
use embassy_usb::msos::{
    CompatibleIdFeatureDescriptor, PropertyData, RegistryPropertyFeatureDescriptor, windows_version,
};
use embassy_usb::types::StringIndex;
use embassy_usb::{Builder, FunctionBuilder, Handler};

/// bRequest of the vendor request that reads the descriptor set. Any value works; nothing else in the firmware uses
/// vendor control requests. 0x4C is 'L'.
pub const VENDOR_CODE: u8 = 0x4C;

/// Where the WinUSB compatible ID goes (module docs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The DFU interface is the only interface: WinUSB binds to the device.
    Device,
    /// The DFU interface is one function of a composite device: WinUSB binds to that interface only.
    Function,
}

const PROPERTY_NAME: &str = "DeviceInterfaceGUIDs";
/// `{xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx}`.
pub const GUID_LEN: usize = 38;

/// Bytes of the descriptor set (spec tables 2, 3, 4, 13, 14).
pub const fn msos_len(scope: Scope) -> usize {
    let header = 10;
    // configuration subset header + function subset header
    let subsets = match scope {
        Scope::Device => 0,
        Scope::Function => 8 + 8,
    };
    let compatible_id = 20;
    // wLength, wDescriptorType, wPropertyDataType, wPropertyNameLength, name (UTF-16 + NUL), wPropertyDataLength,
    // data (one UTF-16 string + NUL, then the REG_MULTI_SZ's closing NUL)
    let registry = 2 + 2 + 2 + 2 + (PROPERTY_NAME.len() + 1) * 2 + 2 + (GUID_LEN + 2) * 2;
    header + subsets + compatible_id + registry
}

/// Size for the `msos_descriptor_buf` handed to `Builder::new`: fits either scope.
pub const MSOS_LEN: usize = msos_len(Scope::Function);

/// Size for the `bos_descriptor_buf`: BOS header (5), USB 2.0 extension (7, embassy-usb always adds it) and the
/// Microsoft OS 2.0 platform capability (28).
pub const BOS_LEN: usize = 5 + 7 + 28;

/// The DFU runtime interface (app, PoC image) with WinUSB on Windows.
///
/// Writes the descriptor set header, so call it once per device and add no other MS OS descriptors.
pub fn dfu_runtime<'d, D: Driver<'d>, H: app_mode::Handler>(
    builder: &mut Builder<'d, D>,
    state: &'d mut app_mode::DfuState<H>,
    guard: &'d mut DetachGuard,
    scope: Scope,
    guid: &'static str,
) {
    check_guid(guid);
    // Before the DFU class: embassy-usb asks handlers in registration order and the first answer wins.
    builder.handler(guard);
    builder.msos_descriptor(windows_version::WIN8_1, VENDOR_CODE);
    match scope {
        Scope::Device => {
            builder.msos_feature(CompatibleIdFeatureDescriptor::new("WINUSB", ""));
            builder.msos_feature(guid_property(&[guid]));
            app_mode::usb_dfu(builder, state, |_| {});
        }
        Scope::Function => app_mode::usb_dfu(builder, state, |func| winusb_function(func, guid)),
    }
}

/// The bootloader's DFU mode interface (its only interface) with WinUSB on Windows and an interface string.
///
/// `name` is what `dfu-util -l` shows. The same descriptors as embassy-usb's `dfu_mode::usb_dfu` (DFU 1.1, 2500 ms
/// detach timeout), which takes no interface string. `attrs` (bmAttributes) must be the bits `state` was made with.
pub fn dfu_mode<'d, D: Driver<'d>, H: dfu_mode::Handler>(
    builder: &mut Builder<'d, D>,
    state: &'d mut dfu_mode::DfuState<H>,
    attrs: u8,
    max_write_size: u16,
    name: &'d mut InterfaceName,
    guid: &'static str,
) {
    // USB DFU 1.1 section 4.2.3 and table 4.2.
    const CLASS_APPLICATION_SPECIFIC: u8 = 0xFE;
    const SUBCLASS_DFU: u8 = 0x01;
    const PROTOCOL_DFU_MODE: u8 = 0x02;
    const DESC_DFU_FUNCTIONAL: u8 = 0x21;
    const DETACH_TIMEOUT_MS: u16 = 2500;

    check_guid(guid);
    builder.msos_descriptor(windows_version::WIN8_1, VENDOR_CODE);
    builder.msos_feature(CompatibleIdFeatureDescriptor::new("WINUSB", ""));
    builder.msos_feature(guid_property(&[guid]));

    let index = builder.string();
    name.index = Some(index);
    let mut func = builder.function(0, 0, 0);
    let mut iface = func.interface();
    let mut alt = iface.alt_setting(
        CLASS_APPLICATION_SPECIFIC,
        SUBCLASS_DFU,
        PROTOCOL_DFU_MODE,
        Some(index),
    );
    let [timeout_lo, timeout_hi] = DETACH_TIMEOUT_MS.to_le_bytes();
    let [size_lo, size_hi] = max_write_size.to_le_bytes();
    alt.descriptor(
        DESC_DFU_FUNCTIONAL,
        &[attrs, timeout_lo, timeout_hi, size_lo, size_hi, 0x10, 0x01],
    );
    drop(func);
    builder.handler(state);
    builder.handler(name);
}

/// Answers the string descriptor request for one interface string.
pub struct InterfaceName {
    name: &'static str,
    index: Option<StringIndex>,
}

impl InterfaceName {
    pub const fn new(name: &'static str) -> Self {
        Self { name, index: None }
    }
}

impl Handler for InterfaceName {
    fn get_string(&mut self, index: StringIndex, _lang_id: u16) -> Option<&str> {
        (self.index == Some(index)).then_some(self.name)
    }
}

fn winusb_function<'d, D: Driver<'d>>(func: &mut FunctionBuilder<'_, 'd, D>, guid: &'static str) {
    func.msos_feature(CompatibleIdFeatureDescriptor::new("WINUSB", ""));
    func.msos_feature(guid_property(&[guid]));
}

fn guid_property<'a>(guids: &'a [&'a str]) -> RegistryPropertyFeatureDescriptor<'a> {
    RegistryPropertyFeatureDescriptor::new(PROPERTY_NAME, PropertyData::RegMultiSz(guids))
}

/// The buffer sizes above assume this shape.
fn check_guid(guid: &str) {
    assert!(
        guid.len() == GUID_LEN && guid.starts_with('{') && guid.ends_with('}'),
        "interface GUID must be {{xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx}}"
    );
}

/// Rejects class request 0 with a data stage, which is never a real DFU_DETACH.
///
/// DFU_DETACH (class request 0 to an interface) has no data stage (DFU 1.1, 6.1.1: wLength 0). A driver that is
/// not ours can send request 0 with data: Windows' usbser.sys, forced onto the board, sends CDC
/// SEND_ENCAPSULATED_COMMAND (also 0), which the DFU runtime took as a detach and rebooted into the bootloader (first
/// board, 2026-12-22). This handler, registered before the DFU class, rejects such a request. No other class request
/// of this device uses bRequest 0 (HID's are 1-3 and 9-11).
#[derive(Debug, Default)]
pub struct DetachGuard;

/// `bRequest` of DFU_DETACH.
pub const DFU_DETACH: u8 = 0;

impl Handler for DetachGuard {
    fn control_out(&mut self, req: Request, _data: &[u8]) -> Option<OutResponse> {
        (req.request_type == RequestType::Class
            && req.recipient == Recipient::Interface
            && req.request == DFU_DETACH
            && req.length != 0)
            .then_some(OutResponse::Rejected)
    }
}
