//! The Microsoft OS 2.0 descriptors of the DFU interfaces (`steno_common::winusb`), read back from a whole
//! embassy-usb device the way Windows and `dfu-util` read them: a scripted driver feeds control requests to
//! `UsbDevice::run_until_suspend` and records the answers. Same builder calls and buffer sizes as app, PoC image
//! and bootloader.

// Same pedantic opt-outs as common/src/lib.rs, plus what the mock driver's trait signatures force (async methods that
// never await, single-threaded futures).
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::similar_names,
    clippy::future_not_send,
    clippy::unused_async,
    clippy::unused_async_trait_impl,
    clippy::missing_const_for_fn,
    clippy::needless_lifetimes,
    clippy::elidable_lifetime_names,
    clippy::option_if_let_else
)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::poll_fn;
use std::rc::Rc;
use std::task::Poll;

use embassy_usb::class::dfu::consts::{DfuAttributes, Status};
use embassy_usb::class::dfu::{app_mode, dfu_mode};
use embassy_usb::class::hid::{self, HidBootProtocol, HidReaderWriter, HidSubclass, HidWriter};
use embassy_usb::{Builder, Config};
use embassy_usb_driver::{
    Bus, ControlPipe, Direction, Driver, Endpoint, EndpointAddress, EndpointAllocError,
    EndpointError, EndpointIn, EndpointInfo, EndpointOut, EndpointType, Event, Unsupported,
};
use steno_common::winusb::{self, InterfaceName, Scope};
use steno_common::{dfu, usb_ids};

// ---- scripted driver ----

#[derive(Debug, PartialEq, Eq)]
enum Reply {
    Data(Vec<u8>),
    Ack,
    Stall,
}

#[derive(Default)]
struct Script {
    setups: VecDeque<[u8; 8]>,
    replies: Vec<Reply>,
    data_in: Vec<u8>,
}

type Shared = Rc<RefCell<Script>>;

struct MockDriver(Shared, usize);

impl MockDriver {
    fn new(script: &Shared) -> Self {
        Self(script.clone(), 0)
    }
    fn endpoint(
        &mut self,
        dir: Direction,
        ep_type: EndpointType,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> NoEndpoint {
        self.1 += 1;
        NoEndpoint(EndpointInfo {
            addr: EndpointAddress::from_parts(self.1, dir),
            ep_type,
            max_packet_size,
            interval_ms,
        })
    }
}
struct MockBus(Shared);
struct MockPipe(Shared);
struct NoEndpoint(EndpointInfo);

impl Endpoint for NoEndpoint {
    fn info(&self) -> &EndpointInfo {
        &self.0
    }
    async fn wait_enabled(&mut self) {}
}
impl EndpointIn for NoEndpoint {
    async fn write(&mut self, _buf: &[u8]) -> Result<(), EndpointError> {
        Ok(())
    }
}
impl EndpointOut for NoEndpoint {
    async fn read(&mut self, _buf: &mut [u8]) -> Result<usize, EndpointError> {
        Ok(0)
    }
}

impl<'a> Driver<'a> for MockDriver {
    type EndpointOut = NoEndpoint;
    type EndpointIn = NoEndpoint;
    type ControlPipe = MockPipe;
    type Bus = MockBus;

    fn alloc_endpoint_out(
        &mut self,
        ep_type: EndpointType,
        _ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> Result<NoEndpoint, EndpointAllocError> {
        Ok(self.endpoint(Direction::Out, ep_type, max_packet_size, interval_ms))
    }
    fn alloc_endpoint_in(
        &mut self,
        ep_type: EndpointType,
        _ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> Result<NoEndpoint, EndpointAllocError> {
        Ok(self.endpoint(Direction::In, ep_type, max_packet_size, interval_ms))
    }
    fn start(self, _control_max_packet_size: u16) -> (MockBus, MockPipe) {
        (MockBus(self.0.clone()), MockPipe(self.0))
    }
}

impl Bus for MockBus {
    async fn enable(&mut self) {}
    async fn disable(&mut self) {}
    /// Suspends the bus (ends `run_until_suspend`) once every scripted request has been answered.
    async fn poll(&mut self) -> Event {
        poll_fn(|_| {
            if self.0.borrow().setups.is_empty() {
                Poll::Ready(Event::Suspend)
            } else {
                Poll::Pending
            }
        })
        .await
    }
    fn endpoint_set_enabled(&mut self, _ep_addr: EndpointAddress, _enabled: bool) {}
    fn endpoint_set_stalled(&mut self, _ep_addr: EndpointAddress, _stalled: bool) {}
    fn endpoint_is_stalled(&mut self, _ep_addr: EndpointAddress) -> bool {
        false
    }
    async fn remote_wakeup(&mut self) -> Result<(), Unsupported> {
        Err(Unsupported)
    }
}

impl ControlPipe for MockPipe {
    fn max_packet_size(&self) -> usize {
        64
    }
    async fn setup(&mut self) -> [u8; 8] {
        poll_fn(|_| match self.0.borrow_mut().setups.pop_front() {
            Some(s) => Poll::Ready(s),
            None => Poll::Pending,
        })
        .await
    }
    async fn data_out(
        &mut self,
        _buf: &mut [u8],
        _first: bool,
        _last: bool,
    ) -> Result<usize, EndpointError> {
        Ok(0)
    }
    async fn data_in(
        &mut self,
        data: &[u8],
        _first: bool,
        last: bool,
    ) -> Result<(), EndpointError> {
        let mut s = self.0.borrow_mut();
        s.data_in.extend_from_slice(data);
        if last {
            let d = std::mem::take(&mut s.data_in);
            s.replies.push(Reply::Data(d));
        }
        Ok(())
    }
    async fn accept(&mut self) {
        self.0.borrow_mut().replies.push(Reply::Ack);
    }
    async fn reject(&mut self) {
        self.0.borrow_mut().replies.push(Reply::Stall);
    }
    async fn accept_set_address(&mut self, _addr: u8) {
        self.0.borrow_mut().replies.push(Reply::Ack);
    }
}

// ---- requests ----

const fn setup(request_type: u8, request: u8, value: u16, index: u16, length: u16) -> [u8; 8] {
    let [v0, v1] = value.to_le_bytes();
    let [i0, i1] = index.to_le_bytes();
    let [l0, l1] = length.to_le_bytes();
    [request_type, request, v0, v1, i0, i1, l0, l1]
}
const GET_DESCRIPTOR: u8 = 6;
const fn get_descriptor(kind: u8, index: u8, length: u16) -> [u8; 8] {
    setup(
        0x80,
        GET_DESCRIPTOR,
        (kind as u16) << 8 | index as u16,
        0x0409,
        length,
    )
}
const DEVICE: u8 = 1;
const CONFIGURATION: u8 = 2;
const STRING: u8 = 3;
const BOS: u8 = 15;
/// Windows: vendor, device-to-host, wIndex 7 = MS_OS_20_DESCRIPTOR_INDEX.
fn msos_request(code: u8, length: u16) -> [u8; 8] {
    setup(0xC0, code, 0, 7, length)
}
/// DFU GETSTATUS / GETSTATE to an interface (class, interface-recipient), as `dfu-util` sends them.
fn dfu_getstatus(interface: u8) -> [u8; 8] {
    setup(0xA1, 3, 0, interface as u16, 6)
}
fn dfu_getstate(interface: u8) -> [u8; 8] {
    setup(0xA1, 5, 0, interface as u16, 1)
}

fn run<'d>(builder: Builder<'d, MockDriver>, script: &Shared, setups: &[[u8; 8]]) -> Vec<Reply> {
    let mut usb = builder.build();
    script.borrow_mut().setups.extend(setups.iter().copied());
    embassy_futures::block_on(usb.run_until_suspend());
    std::mem::take(&mut script.borrow_mut().replies)
}

fn data(r: &Reply) -> &[u8] {
    match r {
        Reply::Data(d) => d,
        other => panic!("expected data, got {other:?}"),
    }
}

fn le16(b: &[u8]) -> usize {
    u16::from_le_bytes([b[0], b[1]]) as usize
}

const MS_OS_20_PLATFORM: [u8; 16] = [
    0xDF, 0x60, 0xDD, 0xD8, 0x89, 0x45, 0xC7, 0x4C, 0x9C, 0xD2, 0x65, 0x9D, 0x9E, 0x64, 0x8A, 0x9F,
];

/// Checks the BOS (bcdUSB 2.1 device) and returns (descriptor set length, vendor code).
fn check_bos(device: &[u8], bos: &[u8]) -> (usize, u8) {
    assert_eq!(
        le16(&device[2..]),
        0x0210,
        "bcdUSB 2.1, or Windows never asks for the BOS"
    );
    assert_eq!(bos.len(), winusb::BOS_LEN, "BOS buffer exactly used");
    assert_eq!(
        (bos[1], le16(&bos[2..]), bos[4]),
        (BOS, bos.len(), 2),
        "BOS header, two capabilities"
    );
    let platform = &bos[12..];
    assert_eq!(
        (platform[0], platform[1], platform[2]),
        (28, 0x10, 5),
        "platform capability"
    );
    assert_eq!(platform[4..20], MS_OS_20_PLATFORM);
    assert_eq!(
        platform[20..24],
        0x0603_0000u32.to_le_bytes(),
        "Windows 8.1 and up"
    );
    (le16(&platform[24..]), platform[26])
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// Checks the compatible ID + registry property pair; returns its length.
fn check_winusb_features(f: &[u8], guid: &str) -> usize {
    assert_eq!(
        (le16(f), le16(&f[2..])),
        (20, 3),
        "compatible ID descriptor"
    );
    assert_eq!(&f[4..12], b"WINUSB\0\0");
    assert_eq!(&f[12..20], &[0; 8]);
    let r = &f[20..];
    let name = utf16("DeviceInterfaceGUIDs");
    let mut value = utf16(guid);
    value.extend([0, 0]); // REG_MULTI_SZ ends with an empty string
    assert_eq!(le16(&r[2..]), 4, "registry property descriptor");
    assert_eq!(le16(&r[4..]), 7, "REG_MULTI_SZ");
    assert_eq!(le16(&r[6..]), name.len());
    assert_eq!(&r[8..8 + name.len()], name.as_slice());
    let v = &r[8 + name.len()..];
    assert_eq!(le16(v), value.len());
    assert_eq!(&v[2..2 + value.len()], value.as_slice());
    let reg_len = le16(r);
    assert_eq!(reg_len, 8 + name.len() + 2 + value.len());
    20 + reg_len
}

/// Interface descriptors in a configuration descriptor: (number, class, subclass, protocol, iInterface).
fn interfaces(config: &[u8]) -> Vec<(u8, u8, u8, u8, u8)> {
    let mut out = Vec::new();
    let mut p = 0;
    while p < config.len() {
        let d = &config[p..p + config[p] as usize];
        if d[1] == 4 {
            out.push((d[2], d[5], d[6], d[7], d[8]));
        }
        p += d[0] as usize;
    }
    out
}

/// A chip's unique ID, as `embassy_stm32::uid::uid()` reads it, and the serial the firmware makes of it.
const TEST_UID: [u8; 12] = [
    0x2C, 0x00, 0x41, 0x00, 0x12, 0x51, 0x33, 0x34, 0x31, 0x38, 0x37, 0x39,
];
static TEST_SERIAL: [u8; usb_ids::SERIAL_LEN] = usb_ids::serial(TEST_UID);

fn config(pid: u16, release: u16) -> Config<'static> {
    let mut c = Config::new(usb_ids::VID, pid);
    c.manufacturer = Some(usb_ids::MANUFACTURER);
    c.product = Some(usb_ids::PRODUCT_APP);
    c.serial_number = Some(usb_ids::serial_str(&TEST_SERIAL));
    c.device_release = release;
    c.device_class = 0;
    c.device_sub_class = 0;
    c.device_protocol = 0;
    c.composite_with_iads = false;
    c
}

struct Detach;
impl app_mode::Handler for Detach {
    fn enter_dfu(&mut self) {}
}

struct Writer;
impl dfu_mode::Handler for Writer {
    fn start(&mut self) -> Result<(), Status> {
        Ok(())
    }
    fn write(&mut self, _data: &[u8]) -> Result<(), Status> {
        Ok(())
    }
    fn finish(&mut self) -> Result<(), Status> {
        Ok(())
    }
    fn system_reset(&mut self) {}
}

fn runtime_state() -> app_mode::DfuState<Detach> {
    app_mode::DfuState::new(
        Detach,
        DfuAttributes::CAN_DOWNLOAD | DfuAttributes::WILL_DETACH,
        embassy_time::Duration::from_millis(1000),
    )
}

fn product_string(replies: &[Reply], i: usize) -> Vec<u8> {
    data(&replies[i])[2..].to_vec()
}

// ---- tests ----

#[test]
fn guids_and_names() {
    for g in [usb_ids::GUID_DFU_RUNTIME, usb_ids::GUID_DFU_MODE] {
        assert_eq!(g.len(), winusb::GUID_LEN);
        assert!(g.starts_with('{') && g.ends_with('}'));
        let parts: Vec<_> = g[1..g.len() - 1].split('-').map(str::len).collect();
        assert_eq!(parts, [8, 4, 4, 4, 12], "{g}");
        assert!(
            g[1..g.len() - 1]
                .chars()
                .all(|c| c == '-' || c.is_ascii_hexdigit())
        );
    }
    assert_ne!(usb_ids::GUID_DFU_RUNTIME, usb_ids::GUID_DFU_MODE);
    assert_eq!(usb_ids::PRODUCT_APP, "lykboard");
    assert_eq!(usb_ids::PRODUCT_BOOTLOADER, "lykboard");
    // Windows caches "no MS OS descriptor" per VID/PID/bcdDevice; the builds without them used 0x0010.
    for r in [
        usb_ids::RELEASE_APP,
        usb_ids::RELEASE_POC,
        usb_ids::RELEASE_BOOTLOADER,
    ] {
        assert_ne!(r, 0x0010);
    }
    assert_ne!(
        usb_ids::RELEASE_APP,
        usb_ids::RELEASE_POC,
        "app and PoC share a PID"
    );
}

/// A minimal report descriptor: the HID class code and endpoints are what matter here.
const REPORT: &[u8] = &[0x06, 0x00, 0xFF, 0x09, 0x01, 0xA1, 0x01, 0xC0];

fn hid_config<'d>(max_packet_size: u16) -> hid::Config<'d> {
    hid::Config {
        report_descriptor: REPORT,
        request_handler: None,
        poll_ms: 1,
        max_packet_size,
        hid_subclass: HidSubclass::No,
        hid_boot_protocol: HidBootProtocol::None,
    }
}

/// Stands in for the app's `UsbEvents` handler.
struct Events;
impl embassy_usb::Handler for Events {}

/// Checks a composite device's set: header, configuration subset 0, one function subset for `first_interface` with
/// WINUSB and the GUID.
fn check_function_set(set: &[u8], first_interface: u8, guid: &str) {
    let set_len = set.len();
    assert_eq!(set_len, winusb::msos_len(Scope::Function));
    assert_eq!(
        (le16(set), le16(&set[2..]), le16(&set[8..])),
        (10, 0, set_len),
        "set header"
    );
    assert_eq!(set[4..8], 0x0603_0000u32.to_le_bytes());
    let conf = &set[10..];
    assert_eq!(
        (le16(conf), le16(&conf[2..]), conf[4]),
        (8, 1, 0),
        "configuration subset, index 0"
    );
    assert_eq!(le16(&conf[6..]), set_len - 10, "configuration subset total");
    let func = &conf[8..];
    assert_eq!((le16(func), le16(&func[2..])), (8, 2), "function subset");
    assert_eq!(
        func[4], first_interface,
        "bFirstInterface: the DFU runtime interface only"
    );
    assert_eq!(le16(&func[6..]), set_len - 18, "function subset total");
    assert_eq!(check_winusb_features(&func[8..], guid), set_len - 26);
}

/// The app's shape, in its order (`usb_ids::IF_*`): keyboard, consumer, vendor, DFU runtime, gamepad, stream, mouse,
/// Plover, plus its `UsbEvents` handler, into the app's buffer sizes. WinUSB only on interface 3. Building it at
/// all checks embassy-usb's interface and handler limits (`.cargo/config.toml` [env]).
#[test]
fn app_shaped_device_fits_and_gets_winusb_on_the_dfu_interface_only() {
    let script = Shared::default();
    let (mut cfg, mut bos, mut msos, mut ctrl) = (
        [0; 256],
        [0; winusb::BOS_LEN],
        [0; winusb::MSOS_LEN],
        [0; 128],
    );
    let mut states: [hid::State<'_>; 7] = std::array::from_fn(|_| hid::State::new());
    let [kb, cc, vendor, pad, stream, mouse, plover] = &mut states;
    let mut state = runtime_state();
    let mut guard = winusb::DetachGuard;
    let mut events = Events;
    let mut builder = Builder::new(
        MockDriver::new(&script),
        config(usb_ids::PID_APP, usb_ids::RELEASE_APP),
        &mut cfg,
        &mut bos,
        &mut msos,
        &mut ctrl,
    );
    let mut boot = hid_config(64);
    boot.hid_subclass = HidSubclass::Boot;
    boot.hid_boot_protocol = HidBootProtocol::Keyboard;
    HidWriter::<_, 64>::new(&mut builder, kb, boot);
    HidWriter::<_, 8>::new(&mut builder, cc, hid_config(8));
    HidReaderWriter::<_, 64, 64>::new(&mut builder, vendor, hid_config(64));
    winusb::dfu_runtime(
        &mut builder,
        &mut state,
        &mut guard,
        Scope::Function,
        usb_ids::GUID_DFU_RUNTIME,
    );
    HidWriter::<_, 16>::new(&mut builder, pad, hid_config(16));
    HidWriter::<_, 256>::new(&mut builder, stream, hid_config(256));
    HidWriter::<_, 8>::new(&mut builder, mouse, hid_config(8));
    HidWriter::<_, 9>::new(&mut builder, plover, hid_config(16));
    builder.handler(&mut events);

    let len = winusb::msos_len(Scope::Function) as u16;
    let r = run(
        builder,
        &script,
        &[
            get_descriptor(DEVICE, 0, 18),
            get_descriptor(BOS, 0, 255),
            msos_request(winusb::VENDOR_CODE, len),
            get_descriptor(CONFIGURATION, 0, 255),
            dfu_getstatus(usb_ids::IF_DFU_RUNTIME),
            msos_request(winusb::VENDOR_CODE, len), // again: no state kept between reads
            get_descriptor(STRING, 2, 255),
            msos_request(winusb::VENDOR_CODE ^ 1, len), // another vendor code: stalled, nothing breaks
        ],
    );
    let device = data(&r[0]);
    assert_eq!(
        le16(&device[12..]),
        usize::from(usb_ids::RELEASE_APP),
        "bcdDevice"
    );
    let (set_len, code) = check_bos(device, data(&r[1]));
    assert_eq!((set_len, code), (usize::from(len), winusb::VENDOR_CODE));
    let set = data(&r[2]);
    assert_eq!(set.len(), set_len);
    check_function_set(set, usb_ids::IF_DFU_RUNTIME, usb_ids::GUID_DFU_RUNTIME);

    let ifs = interfaces(data(&r[3]));
    assert_eq!(
        ifs.len(),
        usize::from(usb_ids::IF_PLOVER) + 1,
        "interface count unchanged"
    );
    for (i, x) in ifs.iter().enumerate() {
        assert_eq!(usize::from(x.0), i, "interface numbers unchanged");
        if i == usize::from(usb_ids::IF_DFU_RUNTIME) {
            assert_eq!(
                (x.1, x.2, x.3),
                (0xFE, 1, 1),
                "DFU runtime: class FE, subclass 1, protocol 1"
            );
        } else {
            assert_eq!(x.1, 3, "HID interfaces stay HID");
        }
    }
    let status = data(&r[4]);
    assert_eq!(
        (status.len(), status[0], status[4]),
        (6, 0, 0),
        "DFU runtime still answers: OK, appIDLE"
    );
    assert_eq!(data(&r[5]), set);
    assert_eq!(product_string(&r, 6), utf16("lykboard")[..16]);
    assert_eq!(r[7], Reply::Stall);
    assert_eq!(r.len(), 8);
}

/// The one-key PoC image: a boot keyboard (interface 0), then the DFU runtime (1). WinUSB on interface 1 only.
#[test]
fn poc_keyboard_stays_hid_and_dfu_runtime_gets_winusb() {
    let script = Shared::default();
    let (mut cfg, mut bos, mut msos, mut ctrl) = (
        [0; 128],
        [0; winusb::BOS_LEN],
        [0; winusb::MSOS_LEN],
        [0; 128],
    );
    let mut kb = hid::State::new();
    let mut state = runtime_state();
    let mut guard = winusb::DetachGuard;
    let mut builder = Builder::new(
        MockDriver::new(&script),
        config(usb_ids::PID_APP, usb_ids::RELEASE_POC),
        &mut cfg,
        &mut bos,
        &mut msos,
        &mut ctrl,
    );
    let mut boot = hid_config(8);
    boot.hid_subclass = HidSubclass::Boot;
    boot.hid_boot_protocol = HidBootProtocol::Keyboard;
    HidWriter::<_, 8>::new(&mut builder, &mut kb, boot);
    winusb::dfu_runtime(
        &mut builder,
        &mut state,
        &mut guard,
        Scope::Function,
        usb_ids::GUID_DFU_RUNTIME,
    );
    let len = winusb::msos_len(Scope::Function) as u16;
    let r = run(
        builder,
        &script,
        &[
            get_descriptor(DEVICE, 0, 18),
            get_descriptor(BOS, 0, 255),
            msos_request(winusb::VENDOR_CODE, len),
            get_descriptor(CONFIGURATION, 0, 255),
            dfu_getstatus(1),
        ],
    );
    let device = data(&r[0]);
    assert_eq!(le16(&device[12..]), usize::from(usb_ids::RELEASE_POC));
    let (set_len, _) = check_bos(device, data(&r[1]));
    assert_eq!(set_len, usize::from(len));
    check_function_set(data(&r[2]), 1, usb_ids::GUID_DFU_RUNTIME);
    assert_eq!(
        interfaces(data(&r[3])),
        [(0, 3, 1, 1, 0), (1, 0xFE, 1, 1, 0)],
        "boot keyboard, DFU runtime"
    );
    let status = data(&r[4]);
    assert_eq!(
        (status.len(), status[0], status[4]),
        (6, 0, 0),
        "OK, appIDLE"
    );
}

/// A DFU runtime interface alone (`Scope::Device`): device-level WinUSB, no subsets.
#[test]
fn single_dfu_runtime_gets_winusb_for_the_device() {
    let script = Shared::default();
    let (mut cfg, mut bos, mut msos, mut ctrl) = (
        [0; 128],
        [0; winusb::BOS_LEN],
        [0; winusb::MSOS_LEN],
        [0; 128],
    );
    let mut state = runtime_state();
    let mut guard = winusb::DetachGuard;
    let mut builder = Builder::new(
        MockDriver::new(&script),
        config(usb_ids::PID_APP, usb_ids::RELEASE_POC),
        &mut cfg,
        &mut bos,
        &mut msos,
        &mut ctrl,
    );
    winusb::dfu_runtime(
        &mut builder,
        &mut state,
        &mut guard,
        Scope::Device,
        usb_ids::GUID_DFU_RUNTIME,
    );
    let len = winusb::msos_len(Scope::Device) as u16;
    let r = run(
        builder,
        &script,
        &[
            get_descriptor(DEVICE, 0, 18),
            get_descriptor(BOS, 0, 255),
            msos_request(winusb::VENDOR_CODE, len),
        ],
    );
    let (set_len, _) = check_bos(data(&r[0]), data(&r[1]));
    let set = data(&r[2]);
    assert_eq!((set.len(), le16(&set[8..])), (set_len, set_len));
    assert_eq!(
        check_winusb_features(&set[10..], usb_ids::GUID_DFU_RUNTIME),
        set_len - 10,
        "device level, no subsets"
    );
}

/// The bootloader's DFU interface name as bootloader/src/main.rs makes it: the fixed name, a space, the version.
const BOOTLOADER_IF_NAME: &str = "lykboard bootloader 0.1.0+12.gabcdef0.dirty";

/// The bootloader: DFU mode interface alone, named, WinUSB for the device, and `dfu-util`'s requests still work.
#[test]
fn bootloader_dfu_mode_gets_winusb_and_a_name() {
    let script = Shared::default();
    let (mut cfg, mut bos, mut msos, mut ctrl) = (
        [0; 128],
        [0; winusb::BOS_LEN],
        [0; winusb::MSOS_LEN],
        [0; 2048],
    );
    let mut c = config(usb_ids::PID_BOOTLOADER, usb_ids::RELEASE_BOOTLOADER);
    c.product = Some(usb_ids::PRODUCT_BOOTLOADER);
    let mut builder = Builder::new(
        MockDriver::new(&script),
        c,
        &mut cfg,
        &mut bos,
        &mut msos,
        &mut ctrl,
    );
    let attrs = DfuAttributes::from_bits_truncate(dfu::ATTRIBUTES);
    let mut state = dfu_mode::DfuState::new(Writer, attrs);
    assert!(BOOTLOADER_IF_NAME.starts_with(usb_ids::IF_NAME_BOOTLOADER));
    let mut name = InterfaceName::new(BOOTLOADER_IF_NAME);
    winusb::dfu_mode(
        &mut builder,
        &mut state,
        dfu::ATTRIBUTES,
        2048,
        &mut name,
        usb_ids::GUID_DFU_MODE,
    );
    let len = winusb::msos_len(Scope::Device) as u16;
    let r = run(
        builder,
        &script,
        &[
            get_descriptor(DEVICE, 0, 18),
            get_descriptor(BOS, 0, 255),
            msos_request(winusb::VENDOR_CODE, len),
            get_descriptor(CONFIGURATION, 0, 255),
            get_descriptor(STRING, 4, 255),
            get_descriptor(STRING, 2, 255),
            dfu_getstatus(0),
            dfu_getstate(0),
            get_descriptor(STRING, 3, 255),
        ],
    );
    let device = data(&r[0]);
    assert_eq!(le16(&device[10..]), usize::from(usb_ids::PID_BOOTLOADER));
    assert_eq!(device[16], 3, "iSerialNumber");
    assert_eq!(
        product_string(&r, 8),
        utf16("LYK-2C0041001251333431383739")[..56]
    );
    assert_eq!(
        le16(&device[12..]),
        usize::from(usb_ids::RELEASE_BOOTLOADER)
    );
    let (set_len, _) = check_bos(device, data(&r[1]));
    let set = data(&r[2]);
    assert_eq!(set.len(), set_len);
    assert_eq!(
        check_winusb_features(&set[10..], usb_ids::GUID_DFU_MODE),
        set_len - 10
    );

    let config = data(&r[3]);
    assert_eq!(
        interfaces(config),
        [(0, 0xFE, 1, 2, 4)],
        "DFU mode, iInterface 4"
    );
    // DFU functional descriptor exactly as embassy-usb's dfu_mode::usb_dfu writes it
    let func = &config[9 + 9..];
    assert_eq!(
        func,
        [9, 0x21, dfu::ATTRIBUTES, 0xC4, 0x09, 0x00, 0x08, 0x10, 0x01]
    );
    assert_eq!(
        product_string(&r, 4),
        utf16(BOOTLOADER_IF_NAME)[..2 * BOOTLOADER_IF_NAME.len()]
    );
    assert_eq!(product_string(&r, 5), utf16("lykboard")[..16]);
    let status = data(&r[6]);
    assert_eq!(
        (status.len(), status[0], status[4]),
        (6, 0, 2),
        "GETSTATUS: OK, dfuIDLE"
    );
    assert_eq!(data(&r[7]), [2]);
}

/// usbser.sys (a COM driver forced onto the board on Windows) sent CDC SEND_ENCAPSULATED_COMMAND (class request 0,
/// with data) to the DFU interface, which the runtime took as DFU_DETACH and rebooted into the bootloader. The guard
/// rejects request 0 with a data stage; a real DETACH (no data) still works.
#[test]
fn request_zero_with_data_is_not_a_detach() {
    let script = Shared::default();
    let (mut cfg, mut bos, mut msos, mut ctrl) = (
        [0; 128],
        [0; winusb::BOS_LEN],
        [0; winusb::MSOS_LEN],
        [0; 128],
    );
    let mut state = runtime_state();
    let mut guard = winusb::DetachGuard;
    let mut builder = Builder::new(
        MockDriver::new(&script),
        config(usb_ids::PID_APP, usb_ids::RELEASE_POC),
        &mut cfg,
        &mut bos,
        &mut msos,
        &mut ctrl,
    );
    winusb::dfu_runtime(
        &mut builder,
        &mut state,
        &mut guard,
        Scope::Device,
        usb_ids::GUID_DFU_RUNTIME,
    );
    let r = run(
        builder,
        &script,
        &[
            setup(0x21, winusb::DFU_DETACH, 0, 0, 1),
            dfu_getstatus(0),
            setup(0x21, winusb::DFU_DETACH, 1000, 0, 0),
            dfu_getstatus(0),
        ],
    );
    assert_eq!(r[0], Reply::Stall, "request 0 with data is rejected");
    assert_eq!(data(&r[1])[4], 0, "still appIDLE");
    assert_eq!(r[2], Reply::Ack, "a real DETACH is accepted");
    assert_eq!(data(&r[3])[4], 1, "appDETACH");
}
