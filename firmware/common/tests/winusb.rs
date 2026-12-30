//! The Microsoft OS 2.0 descriptors of the DFU interfaces (`steno_common::winusb`), read back from a whole
//! embassy-usb device the way Windows and `dfu-util` read them: a scripted driver feeds control requests to
//! `UsbDevice::run_until_suspend` and records the answers. Same builder calls and buffer sizes as app, PoC image
//! and bootloader.
//!
//! The control pipe is the board's (`steno_common::usbctl::Control` around the scripted one), so the replay of a
//! Windows enumeration with the app's real descriptors (`windows_enumerates_the_app`) and the transfers a host
//! abandons go through the same code as on the board.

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
    clippy::option_if_let_else,
    clippy::too_many_lines,
    clippy::items_after_statements,
    clippy::type_complexity
)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::poll_fn;
use std::pin::pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use embassy_usb::class::dfu::consts::{DfuAttributes, Status};
use embassy_usb::class::dfu::{app_mode, dfu_mode};
use embassy_usb::class::hid::{self, HidBootProtocol, HidReaderWriter, HidSubclass, HidWriter};
use embassy_usb::{Builder, Config};
use embassy_usb_driver::{
    Bus, ControlPipe, Direction, Driver, Endpoint, EndpointAddress, EndpointAllocError,
    EndpointError, EndpointIn, EndpointInfo, EndpointOut, EndpointType, Event, Unsupported,
};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use steno_common::hid as board_hid;
use steno_common::usbctl::{self, ControlEvents, Ep0};
use steno_common::usbfs::FS_MAX_PACKET;
use steno_common::winusb::{self, InterfaceName, Scope};
use steno_common::{dfu, gamepad, mouse, plover, stream, usb_ids, usbkbd, usbpower};

// ---- scripted driver ----

#[derive(Debug, PartialEq, Eq)]
enum Reply {
    Data(Vec<u8>),
    Ack,
    Stall,
    /// IN data the host took and then gave up on: no status stage came (a new SETUP or a bus reset instead).
    Abandoned(Vec<u8>),
}

/// What the host does next.
#[derive(Clone, Debug)]
enum Step {
    Setup([u8; 8]),
    /// A SETUP with an OUT data stage.
    Out([u8; 8], Vec<u8>),
    /// A SETUP whose IN transfer the host abandons before the status stage: it goes on with the next step.
    Abandon([u8; 8]),
    /// A bus reset.
    Reset,
}

#[derive(Default)]
struct Script {
    steps: VecDeque<Step>,
    replies: Vec<Reply>,
    data_in: Vec<u8>,
    out_data: Vec<u8>,
    abandon: bool,
    /// The bus runs at full speed.
    full_speed: bool,
    /// The interrupt misses what the host does after an abandoned transfer (to show the hang it would be).
    blind: bool,
    aborts: u32,
    resets: u32,
    /// The app's keyboard interface, which sees every SETUP as the board's `usb_setup` shows it.
    keyboard: Option<&'static usbkbd::Keyboard>,
}

type Shared = Rc<RefCell<Script>>;

/// The control pipe as the board has it: the scripted pipe in `usbctl::Control`, with the events the interrupt
/// would count.
type Pipe = usbctl::Control<'static, MockPipe, MockEp0>;

struct MockDriver {
    script: Shared,
    next_ep: usize,
    big_in: u16,
    events: &'static ControlEvents,
}

impl MockDriver {
    fn new(script: &Shared) -> Self {
        Self {
            script: script.clone(),
            next_ep: 0,
            big_in: 0,
            // one per device: tests run in parallel
            events: Box::leak(Box::new(ControlEvents::new())),
        }
    }
    fn endpoint(
        &mut self,
        dir: Direction,
        ep_type: EndpointType,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> NoEndpoint {
        self.next_ep += 1;
        if dir == Direction::In && max_packet_size > FS_MAX_PACKET {
            self.big_in |= 1 << self.next_ep;
        }
        NoEndpoint(EndpointInfo {
            addr: EndpointAddress::from_parts(self.next_ep, dir),
            ep_type,
            max_packet_size,
            interval_ms,
        })
    }
}
struct MockBus(Shared);
struct MockPipe(Shared, &'static ControlEvents);
struct MockEp0(Shared);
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
    type ControlPipe = Pipe;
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
    fn start(self, _control_max_packet_size: u16) -> (MockBus, Pipe) {
        (
            MockBus(self.script.clone()),
            usbctl::Control::new(
                MockPipe(self.script.clone(), self.events),
                MockEp0(self.script),
                self.events,
                self.big_in,
            ),
        )
    }
}

impl Bus for MockBus {
    async fn enable(&mut self) {}
    async fn disable(&mut self) {}
    /// A scripted bus reset; suspends the bus (ends `run_until_suspend`) once the script is done.
    async fn poll(&mut self) -> Event {
        poll_fn(|_| {
            let mut s = self.0.borrow_mut();
            match s.steps.front() {
                None => Poll::Ready(Event::Suspend),
                Some(Step::Reset) => {
                    s.steps.pop_front();
                    s.resets += 1;
                    Poll::Ready(Event::Reset)
                }
                Some(_) => Poll::Pending,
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

impl Ep0 for MockEp0 {
    fn full_speed(&self) -> bool {
        self.0.borrow().full_speed
    }
    fn abort(&mut self) {
        self.0.borrow_mut().aborts += 1;
    }
    fn observe(&mut self, setup: [u8; 8]) {
        let keyboard = self.0.borrow().keyboard;
        if let Some(k) = keyboard {
            k.setup(setup);
        }
    }
}

impl ControlPipe for MockPipe {
    fn max_packet_size(&self) -> usize {
        64
    }
    async fn setup(&mut self) -> [u8; 8] {
        poll_fn(|_| {
            let mut s = self.0.borrow_mut();
            let setup = match s.steps.front() {
                Some(Step::Setup(setup)) => *setup,
                Some(Step::Out(setup, data)) => {
                    let (setup, data) = (*setup, data.clone());
                    s.out_data = data;
                    setup
                }
                Some(Step::Abandon(setup)) => {
                    let setup = *setup;
                    s.abandon = true;
                    setup
                }
                Some(Step::Reset) | None => return Poll::Pending,
            };
            s.steps.pop_front();
            Poll::Ready(setup)
        })
        .await
    }
    async fn data_out(
        &mut self,
        buf: &mut [u8],
        _first: bool,
        _last: bool,
    ) -> Result<usize, EndpointError> {
        let data = std::mem::take(&mut self.0.borrow_mut().out_data);
        let n = data.len().min(buf.len());
        buf[..n].copy_from_slice(&data[..n]);
        Ok(n)
    }
    async fn data_in(
        &mut self,
        data: &[u8],
        _first: bool,
        last: bool,
    ) -> Result<(), EndpointError> {
        {
            let mut s = self.0.borrow_mut();
            s.data_in.extend_from_slice(data);
            if !last {
                return Ok(());
            }
            let d = std::mem::take(&mut s.data_in);
            if !s.abandon {
                s.replies.push(Reply::Data(d));
                return Ok(());
            }
            s.abandon = false;
            s.replies.push(Reply::Abandoned(d));
            // the host's next move, as the interrupt sees it (board/src/usb.rs `count_control_events`)
            if !s.blind {
                match s.steps.front() {
                    Some(Step::Reset) => self.1.bus(),
                    Some(_) => self.1.setup(),
                    None => {}
                }
            }
        }
        // the status stage never comes: like the OTG driver's wait for it
        std::future::pending().await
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
    let steps: Vec<Step> = setups.iter().copied().map(Step::Setup).collect();
    run_steps(builder, script, &steps)
}

fn run_steps<'d>(builder: Builder<'d, MockDriver>, script: &Shared, steps: &[Step]) -> Vec<Reply> {
    let mut usb = builder.build();
    script.borrow_mut().steps.extend(steps.iter().cloned());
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

fn runtime() -> winusb::DfuRuntime<Detach> {
    winusb::DfuRuntime::new(
        Detach,
        DfuAttributes::CAN_DOWNLOAD | DfuAttributes::WILL_DETACH,
        1000,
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
    let mut dfu = runtime();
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
        &mut dfu,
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
    let mut dfu = runtime();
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
        &mut dfu,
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
    let mut dfu = runtime();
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
        &mut dfu,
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
    let mut dfu = runtime();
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
        &mut dfu,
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

// ---- Windows ----

fn leak<T>(t: T) -> &'static mut T {
    Box::leak(Box::new(t))
}

/// The app's keyboard interface (`usbkbd::Keyboard`, as `app/src/main.rs` has it in `KEYBOARD`): its boot flag (the
/// app's `BOOT_PROTOCOL`) and LED byte (`steno::LEDS`).
struct AppKeyboard {
    kb: &'static usbkbd::Keyboard,
    boot: &'static AtomicBool,
    leds: &'static AtomicU8,
}

fn app_keyboard() -> AppKeyboard {
    let boot: &'static AtomicBool = leak(AtomicBool::new(false));
    let leds: &'static AtomicU8 = leak(AtomicU8::new(0xFF));
    AppKeyboard {
        kb: leak(usbkbd::Keyboard::new(usb_ids::IF_KEYBOARD, boot, leds)),
        boot,
        leds,
    }
}

/// The app's HID interfaces: number, report descriptor, IN wMaxPacketSize (high speed).
const APP_HID: [(u8, &[u8], u16); 7] = [
    (usb_ids::IF_KEYBOARD, board_hid::NKRO_REPORT_DESCRIPTOR, 64),
    (
        usb_ids::IF_CONSUMER,
        board_hid::CONSUMER_REPORT_DESCRIPTOR,
        8,
    ),
    (usb_ids::IF_VENDOR, board_hid::VENDOR_REPORT_DESCRIPTOR, 64),
    (usb_ids::IF_GAMEPAD, gamepad::GAMEPAD_REPORT_DESCRIPTOR, 16),
    (usb_ids::IF_STREAM, stream::STREAM_REPORT_DESCRIPTOR, 256),
    (usb_ids::IF_MOUSE, mouse::MOUSE_REPORT_DESCRIPTOR, 8),
    (usb_ids::IF_PLOVER, plover::REPORT_DESCRIPTOR, 16),
];

/// The app's device as `app/src/main.rs` `start_usb` builds it: its config, report descriptors, packet sizes,
/// subclasses, buffer sizes and registration order, and its keyboard request handler `kb`, which sees every SETUP.
fn app_device(script: &Shared, kb: &'static usbkbd::Keyboard) -> Builder<'static, MockDriver> {
    script.borrow_mut().keyboard = Some(kb);
    let keyboard = kb;
    let mut c = config(usb_ids::PID_APP, usb_ids::RELEASE_APP);
    c.max_power = usbpower::DECLARED_MA;
    c.supports_remote_wakeup = true;
    let mut builder = Builder::new(
        MockDriver::new(script),
        c,
        leak([0; 256]),
        leak([0; winusb::BOS_LEN]),
        leak([0; winusb::MSOS_LEN]),
        leak([0; 128]),
    );
    let cfg = |report: &'static [u8], max_packet_size: u16| hid::Config {
        report_descriptor: report,
        request_handler: None,
        poll_ms: 1,
        max_packet_size,
        hid_subclass: HidSubclass::No,
        hid_boot_protocol: HidBootProtocol::None,
    };
    let mut kb = cfg(board_hid::NKRO_REPORT_DESCRIPTOR, 64);
    kb.request_handler = Some(leak(keyboard.requests()));
    kb.hid_subclass = HidSubclass::Boot;
    kb.hid_boot_protocol = HidBootProtocol::Keyboard;
    HidWriter::<_, { board_hid::NKRO_REPORT_LEN }>::new(&mut builder, leak(hid::State::new()), kb);
    HidWriter::<_, { board_hid::CONSUMER_REPORT_LEN }>::new(
        &mut builder,
        leak(hid::State::new()),
        cfg(board_hid::CONSUMER_REPORT_DESCRIPTOR, 8),
    );
    HidReaderWriter::<_, { board_hid::VENDOR_REPORT_LEN }, { board_hid::VENDOR_REPORT_LEN }>::new(
        &mut builder,
        leak(hid::State::new()),
        cfg(board_hid::VENDOR_REPORT_DESCRIPTOR, 64),
    );
    winusb::dfu_runtime(
        &mut builder,
        leak(runtime()),
        Scope::Function,
        usb_ids::GUID_DFU_RUNTIME,
    );
    HidWriter::<_, { gamepad::GAMEPAD_REPORT_LEN }>::new(
        &mut builder,
        leak(hid::State::new()),
        cfg(gamepad::GAMEPAD_REPORT_DESCRIPTOR, 16),
    );
    HidWriter::<_, { stream::STREAM_REPORT_LEN }>::new(
        &mut builder,
        leak(hid::State::new()),
        cfg(stream::STREAM_REPORT_DESCRIPTOR, 256),
    );
    HidWriter::<_, { mouse::MOUSE_REPORT_LEN }>::new(
        &mut builder,
        leak(hid::State::new()),
        cfg(mouse::MOUSE_REPORT_DESCRIPTOR, 8),
    );
    HidWriter::<_, { plover::REPORT_LEN }>::new(
        &mut builder,
        leak(hid::State::new()),
        cfg(plover::REPORT_DESCRIPTOR, 16),
    );
    builder.handler(leak(Events));
    builder
}

const SET_ADDRESS: u8 = 5;
const SET_CONFIGURATION: u8 = 9;
const DEVICE_QUALIFIER: u8 = 6;
const OTHER_SPEED_CONFIGURATION: u8 = 7;
/// The Microsoft OS 1.0 string descriptor index, which Windows may ask for.
const MS_OS_10_STRING: u8 = 0xEE;

fn set_address(addr: u8) -> [u8; 8] {
    setup(0x00, SET_ADDRESS, addr as u16, 0, 0)
}
fn set_configuration(value: u8) -> [u8; 8] {
    setup(0x00, SET_CONFIGURATION, value as u16, 0, 0)
}
/// HID GET_DESCRIPTOR(report): standard, interface recipient.
fn hid_report_descriptor(interface: u8, length: u16) -> [u8; 8] {
    setup(0x81, GET_DESCRIPTOR, 0x2200, interface as u16, length)
}
fn hid_set_idle(interface: u8) -> [u8; 8] {
    setup(0x21, 0x0A, 0, interface as u16, 0)
}
fn hid_get_protocol(interface: u8) -> [u8; 8] {
    setup(0xA1, 0x03, 0, interface as u16, 1)
}

/// The configuration descriptor's endpoints: (interface, address, wMaxPacketSize, bInterval); its HID descriptors:
/// (interface, wDescriptorLength of the report descriptor).
fn endpoints_and_hid(config: &[u8]) -> (Vec<(u8, u8, usize, u8)>, Vec<(u8, usize)>) {
    let (mut eps, mut hids) = (Vec::new(), Vec::new());
    let (mut p, mut iface, mut class) = (0, 0, 0);
    while p < config.len() {
        let d = &config[p..p + config[p] as usize];
        match d[1] {
            4 => (iface, class) = (d[2], d[5]),
            5 => eps.push((iface, d[2], le16(&d[4..]), d[6])),
            // 0x21 is the HID descriptor in a HID interface (and the DFU functional descriptor in the DFU one)
            0x21 if class == 3 => hids.push((iface, le16(&d[7..]))),
            _ => {}
        }
        p += d[0] as usize;
    }
    (eps, hids)
}

/// The configuration descriptor as it is at the other speed: the depth stream's endpoint at the full-speed 64 bytes.
fn clamped(config: &[u8]) -> Vec<u8> {
    let mut c = config.to_vec();
    let mut p = 0;
    while p < c.len() {
        if c[p + 1] == 5 && le16(&c[p + 4..]) > usize::from(FS_MAX_PACKET) {
            c[p + 4..p + 6].copy_from_slice(&FS_MAX_PACKET.to_le_bytes());
        }
        p += c[p] as usize;
    }
    c
}

/// The app's enumeration the way Windows does it (usbhub3 and the inbox composite and HID drivers; the order is
/// from Microsoft's documentation of the USB 2.0 enumeration and the usual traces, not captured from the owner's PC):
/// the 64-byte device descriptor read at address 0, a port reset, SET_ADDRESS, the full reads, string 0, the
/// Microsoft OS 1.0 string (stalled: the device has the 2.0 set), the BOS and the MS OS 2.0 set, the device
/// qualifier and other-speed configuration, SET_CONFIGURATION, then per HID interface SET_IDLE and the report
/// descriptor with wLength 64 over its length, the keyboard's LED report, and the class requests a HID application
/// sends. The answers are checked against what the live board sent on Linux (`firmware 79795ec`, 2026-12-28).
#[test]
fn windows_enumerates_the_app() {
    let script = Shared::default();
    let app = app_keyboard();
    let builder = app_device(&script, app.kb);
    let set_len = winusb::msos_len(Scope::Function) as u16;
    let mut steps = vec![
        Step::Setup(get_descriptor(DEVICE, 0, 64)),
        Step::Reset,
        Step::Setup(set_address(7)),
        Step::Setup(get_descriptor(DEVICE, 0, 18)),
        Step::Setup(get_descriptor(CONFIGURATION, 0, 9)),
        Step::Setup(get_descriptor(CONFIGURATION, 0, 255)),
        Step::Setup(setup(0x80, GET_DESCRIPTOR, (STRING as u16) << 8, 0, 255)),
        Step::Setup(get_descriptor(STRING, 2, 255)),
        Step::Setup(get_descriptor(STRING, 3, 255)),
        Step::Setup(setup(
            0x80,
            GET_DESCRIPTOR,
            (STRING as u16) << 8 | MS_OS_10_STRING as u16,
            0,
            0x12,
        )),
        Step::Setup(get_descriptor(BOS, 0, 5)),
        Step::Setup(get_descriptor(BOS, 0, 255)),
        Step::Setup(msos_request(winusb::VENDOR_CODE, set_len)),
        Step::Setup(get_descriptor(DEVICE_QUALIFIER, 0, 10)),
        Step::Setup(get_descriptor(OTHER_SPEED_CONFIGURATION, 0, 255)),
        Step::Setup(set_configuration(1)),
        Step::Setup(setup(0x80, 0, 0, 0, 2)), // GET_STATUS (device)
    ];
    for (i, report, _) in APP_HID {
        steps.push(Step::Setup(hid_set_idle(i)));
        steps.push(Step::Setup(hid_report_descriptor(
            i,
            report.len() as u16 + 64,
        )));
    }
    steps.extend([
        // the keyboard's LED output report (Num Lock on), as hidclass sends it
        Step::Out(
            setup(0x21, 0x09, 0x0200, usb_ids::IF_KEYBOARD as u16, 1),
            vec![0x01],
        ),
        Step::Setup(hid_get_protocol(usb_ids::IF_KEYBOARD)),
        // GET_PROTOCOL to the interfaces after the DFU one: the DFU runtime answered these as its GETSTATUS
        Step::Setup(hid_get_protocol(usb_ids::IF_GAMEPAD)),
        Step::Setup(hid_get_protocol(usb_ids::IF_PLOVER)),
        // GET_REPORT(input) on the vendor interface: no handler, stalled (Windows does not ask at enumeration)
        Step::Setup(setup(0xA1, 0x01, 0x0100, usb_ids::IF_VENDOR as u16, 64)),
        Step::Setup(dfu_getstatus(usb_ids::IF_DFU_RUNTIME)),
        Step::Setup(setup(0xA1, 3, 0, usb_ids::IF_DFU_RUNTIME as u16, 255)),
        // request 0 with no data to the depth stream: not a DFU_DETACH any more
        Step::Setup(setup(
            0x21,
            winusb::DFU_DETACH,
            1000,
            usb_ids::IF_STREAM as u16,
            0,
        )),
        Step::Setup(dfu_getstatus(usb_ids::IF_DFU_RUNTIME)),
    ]);
    let r = run_steps(builder, &script, &steps);
    let mut r = r.iter();
    let mut next = || r.next().expect("an answer");

    // the device descriptor, byte for byte as the live board sent it (bcdDevice since then 0x0111, `usb_ids`)
    const LIVE_DEVICE: [u8; 18] = [
        0x12, 0x01, 0x10, 0x02, 0x00, 0x00, 0x00, 0x40, 0x09, 0x12, 0x01, 0x00, 0x11, 0x01, 0x01,
        0x02, 0x03, 0x01,
    ];
    assert_eq!(
        data(next()),
        LIVE_DEVICE,
        "first read at address 0: all 18 bytes in one packet"
    );
    assert_eq!(*next(), Reply::Ack, "SET_ADDRESS after the reset");
    assert_eq!(data(next()), LIVE_DEVICE);
    let head = data(next()).to_vec();
    assert_eq!(head.len(), 9);
    let config = data(next()).to_vec();
    assert_eq!(config[..9], head[..]);
    assert_eq!(
        (
            le16(&config[2..]),
            config.len(),
            config[4],
            config[5],
            config[7],
            config[8]
        ),
        (209, 209, 8, 1, 0xA0, 50),
        "wTotalLength 209, 8 interfaces, value 1, bus powered + remote wakeup, 100 mA"
    );
    assert_eq!(
        interfaces(&config),
        [
            (0, 3, 1, 1, 0),
            (1, 3, 0, 0, 0),
            (2, 3, 0, 0, 0),
            (3, 0xFE, 1, 1, 0),
            (4, 3, 0, 0, 0),
            (5, 3, 0, 0, 0),
            (6, 3, 0, 0, 0),
            (7, 3, 0, 0, 0),
        ],
        "classes as live, no IADs"
    );
    let (eps, hids) = endpoints_and_hid(&config);
    let mut want_eps = Vec::new();
    for (i, _, mps) in APP_HID {
        want_eps.push((i, usize::from(mps), 1));
        if i == usb_ids::IF_VENDOR {
            want_eps.push((i, 64, 1)); // its OUT endpoint
        }
    }
    assert_eq!(
        eps.iter().map(|e| (e.0, e.2, e.3)).collect::<Vec<_>>(),
        want_eps,
        "endpoints: packet sizes as live, bInterval 1"
    );
    assert_eq!(
        hids,
        APP_HID
            .iter()
            .map(|(i, d, _)| (*i, d.len()))
            .collect::<Vec<_>>(),
        "each HID descriptor gives its report descriptor's length"
    );
    // DFU runtime functional descriptor as live: will detach + can download, 1000 ms, 64-byte transfers, DFU 1.1
    let dfu_if = config.windows(9).position(|w| w[..3] == [9, 4, 3]).unwrap();
    assert_eq!(
        config[dfu_if + 9..dfu_if + 18],
        [9, 0x21, 0x09, 0xE8, 0x03, 0x40, 0x00, 0x10, 0x01]
    );

    assert_eq!(data(next()), [4, 3, 0x09, 0x04], "string 0: US English");
    assert_eq!(data(next())[2..], utf16("lykboard")[..16]);
    assert_eq!(
        data(next())[2..],
        utf16(usb_ids::serial_str(&TEST_SERIAL))[..2 * usb_ids::SERIAL_LEN]
    );
    assert_eq!(
        *next(),
        Reply::Stall,
        "MS OS 1.0 string 0xEE: stalled, Windows then uses the 2.0 set"
    );
    let bos_head = data(next()).to_vec();
    assert_eq!(bos_head.len(), 5);
    let bos = data(next()).to_vec();
    assert_eq!(bos[..5], bos_head[..]);
    let (len, code) = check_bos(&LIVE_DEVICE, &bos);
    assert_eq!((len, code), (usize::from(set_len), winusb::VENDOR_CODE));
    check_function_set(
        data(next()),
        usb_ids::IF_DFU_RUNTIME,
        usb_ids::GUID_DFU_RUNTIME,
    );
    let qualifier = data(next());
    assert_eq!(
        (
            qualifier.len(),
            qualifier[0],
            qualifier[1],
            qualifier[7],
            qualifier[8]
        ),
        (10, 10, DEVICE_QUALIFIER, 64, 1),
        "device qualifier: EP0 64 bytes, one configuration"
    );
    let other = data(next());
    let mut want = clamped(&config);
    want[1] = OTHER_SPEED_CONFIGURATION;
    assert_eq!(
        other, want,
        "other speed: the configuration at full speed, type 7"
    );
    assert_eq!(*next(), Reply::Ack, "SET_CONFIGURATION");
    assert_eq!(data(next()).len(), 2, "GET_STATUS");
    for (i, report, _) in APP_HID {
        assert_eq!(*next(), Reply::Ack, "SET_IDLE on interface {i}");
        assert_eq!(
            data(next()),
            report,
            "report descriptor of interface {i}, exactly, for wLength + 64"
        );
    }
    assert_eq!(*next(), Reply::Ack, "keyboard LED report");
    assert_eq!(app.leds.load(Ordering::Relaxed), 0x01);
    assert!(
        !app.kb.boot_format() && !app.boot.load(Ordering::Relaxed),
        "an OS that read the report descriptor: NKRO reports, no BIOS mode"
    );
    assert_eq!(data(next()), [1], "keyboard: report protocol");
    assert_eq!(
        data(next()),
        [1],
        "gamepad: its own GET_PROTOCOL answer (report), not a DFU status"
    );
    assert_eq!(data(next()), [1], "Plover HID: report protocol");
    assert_eq!(*next(), Reply::Stall, "GET_REPORT without a handler");
    let status = data(next());
    assert_eq!(
        (status.len(), status[0], status[4]),
        (6, 0, 0),
        "DFU: OK, appIDLE"
    );
    assert_eq!(
        data(next()).len(),
        6,
        "GETSTATUS is 6 bytes whatever wLength"
    );
    assert_eq!(
        *next(),
        Reply::Stall,
        "request 0 to the depth stream: HID refuses it, no detach"
    );
    assert_eq!(data(next())[4], 0, "DFU still appIDLE");
    assert!(r.next().is_none());
    let s = script.borrow();
    assert_eq!((s.resets, s.aborts), (1, 0));
}

/// At full speed (a full-speed hub) the configuration is the clamped one and the other speed is high speed.
#[test]
fn full_speed_clamps_the_configuration_and_other_speed_is_high_speed() {
    let script = Shared::default();
    let hs = run(
        app_device(&script, app_keyboard().kb),
        &script,
        &[get_descriptor(CONFIGURATION, 0, 255)],
    );
    let hs = data(&hs[0]).to_vec();
    let script = Shared::default();
    script.borrow_mut().full_speed = true;
    let r = run(
        app_device(&script, app_keyboard().kb),
        &script,
        &[
            get_descriptor(CONFIGURATION, 0, 255),
            get_descriptor(OTHER_SPEED_CONFIGURATION, 0, 255),
            get_descriptor(CONFIGURATION, 0, 9),
        ],
    );
    assert_eq!(data(&r[0]), clamped(&hs), "the depth stream at 64 bytes");
    let mut other = hs.clone();
    other[1] = OTHER_SPEED_CONFIGURATION;
    assert_eq!(data(&r[1]), other, "other speed: high speed as built");
    assert_eq!(data(&r[2]), &hs[..9]);
}

/// The host takes the device descriptor and, instead of the status stage, sends the next SETUP (a host that timed
/// out, or Windows going on with SET_ADDRESS). The transfer ends and the next SETUP is answered.
#[test]
fn a_new_setup_before_the_status_stage_ends_the_transfer() {
    let script = Shared::default();
    let r = run_steps(
        app_device(&script, app_keyboard().kb),
        &script,
        &[
            Step::Abandon(get_descriptor(DEVICE, 0, 64)),
            Step::Setup(set_address(3)),
            Step::Setup(get_descriptor(DEVICE, 0, 18)),
            Step::Abandon(get_descriptor(CONFIGURATION, 0, 255)),
            Step::Setup(get_descriptor(CONFIGURATION, 0, 9)),
            Step::Setup(set_configuration(1)),
        ],
    );
    assert!(matches!(&r[0], Reply::Abandoned(d) if d.len() == 18));
    assert_eq!(r[1], Reply::Ack, "SET_ADDRESS answered");
    assert_eq!(data(&r[2]).len(), 18);
    assert!(matches!(&r[3], Reply::Abandoned(d) if d.len() == 209));
    assert_eq!(data(&r[4]).len(), 9);
    assert_eq!(r[5], Reply::Ack);
    assert_eq!(r.len(), 6);
    assert_eq!(script.borrow().aborts, 2, "endpoint 0 stopped twice");
}

/// The host resets the bus instead of the status stage (Windows' port reset after its first descriptor read). The
/// reset is handled and enumeration goes on.
#[test]
fn a_bus_reset_before_the_status_stage_ends_the_transfer() {
    let script = Shared::default();
    let r = run_steps(
        app_device(&script, app_keyboard().kb),
        &script,
        &[
            Step::Abandon(get_descriptor(DEVICE, 0, 64)),
            Step::Reset,
            Step::Setup(set_address(9)),
            Step::Setup(get_descriptor(CONFIGURATION, 0, 255)),
        ],
    );
    assert!(matches!(&r[0], Reply::Abandoned(d) if d.len() == 18));
    assert_eq!(r[1], Reply::Ack);
    assert_eq!(data(&r[2]).len(), 209);
    let s = script.borrow();
    assert_eq!((s.resets, s.aborts), (1, 1));
}

/// What the abort prevents: if nothing tells the control pipe (the interrupt does not count the SETUP), the
/// abandoned transfer waits for its status stage for ever and SET_ADDRESS is never answered.
#[test]
fn without_the_events_an_abandoned_transfer_hangs_the_device() {
    let script = Shared::default();
    script.borrow_mut().blind = true;
    let mut usb = app_device(&script, app_keyboard().kb).build();
    script.borrow_mut().steps.extend([
        Step::Abandon(get_descriptor(DEVICE, 0, 64)),
        Step::Setup(set_address(3)),
    ]);
    let mut run = pin!(usb.run_until_suspend());
    let mut cx = Context::from_waker(Waker::noop());
    for _ in 0..10_000 {
        assert!(run.as_mut().poll(&mut cx).is_pending());
    }
    let s = script.borrow();
    assert_eq!(
        s.replies.len(),
        1,
        "only the abandoned descriptor: SET_ADDRESS never answered"
    );
    assert_eq!(s.steps.len(), 1);
}

/// Microsoft's three conditions for the compatible ID `USB\COMPOSITE` (the generic parent driver, then a driver per
/// interface; "Enumeration of USB composite devices", learn.microsoft.com): bDeviceClass 0, or EF/02/01 with IADs;
/// several interfaces; a single configuration. `device` is the device descriptor, `config` the whole first
/// configuration descriptor. Without the ID Windows has no driver for the board and never sets a configuration.
fn windows_composite(device: &[u8], config: &[u8]) -> Result<(), String> {
    let class = (device[4], device[5], device[6]);
    let (mut p, mut iads) = (0, 0);
    while p < config.len() {
        iads += usize::from(config[p + 1] == 0x0B);
        p += config[p] as usize;
    }
    if class.0 != 0 && !(class == (0xEF, 2, 1) && iads > 0) {
        return Err(format!("device class {class:02x?} with {iads} IADs"));
    }
    if config[4] < 2 {
        return Err(format!("bNumInterfaces {}", config[4]));
    }
    if device[17] != 1 {
        return Err(format!("bNumConfigurations {}", device[17]));
    }
    Ok(())
}

/// The app as it starts: one configuration, so Windows takes it as a composite device; bMaxPower one unit load
/// (100 mA, `usbpower::DECLARED_MA`), so a bus-powered hub's port has the budget for it on Linux and Windows; it fits
/// the app's 256-byte configuration buffer; and setting configuration 1 releases the power-up (`usbpower`). The
/// board flags play no part: a store with the retired hub mode bit set gets the same descriptors (the app never reads
/// it).
#[test]
fn windows_takes_the_app_as_a_composite_device_by_default() {
    let script = Shared::default();
    let r = run(
        app_device(&script, app_keyboard().kb),
        &script,
        &[
            get_descriptor(DEVICE, 0, 18),
            get_descriptor(CONFIGURATION, 0, 255),
            set_configuration(1),
            setup(0x80, 8, 0, 0, 1),
        ],
    );
    let (device, config) = (data(&r[0]), data(&r[1]));
    assert_eq!(windows_composite(device, config), Ok(()));
    assert_eq!(
        (device[4], device[5], device[6], device[17]),
        (0, 0, 0, 1),
        "class per interface, one configuration"
    );
    assert_eq!(
        (config[4], config[5], config[8]),
        (8, 1, 50),
        "8 interfaces, value 1, 100 mA"
    );
    assert!(
        u16::from(config[8]) * 2 <= usbpower::UNIT_LOAD_MA,
        "within a bus-powered hub port's budget (Linux mA_per_port = unit_load)"
    );
    assert_eq!(le16(&config[2..]), config.len());
    assert!(config.len() <= 256, "fits CONFIG_DESC in start_usb");
    assert_eq!(r[2], Reply::Ack, "SET_CONFIGURATION(1)");
    assert_eq!(data(&r[3]), [1], "GET_CONFIGURATION");

    // what the board does with that SET_CONFIGURATION: configured, every stage on
    let grant = usbpower::Grant::from_setup(set_configuration(1)).expect("a SET_CONFIGURATION");
    assert_eq!(grant, usbpower::Grant::Configured);
    let mut budget = usbpower::Budget::new();
    assert_eq!(
        budget.step(0, true, usbpower::Grant::None, true),
        usbpower::Stages::WAITING
    );
    let up = budget.step(10, true, grant, true);
    assert!(!up.low_clock);
    let up = budget.step(10 + usbpower::LEDS_AT_MS, true, grant, true);
    assert_eq!(
        (up.phase, up.sensors, up.brain, up.leds),
        (usbpower::Phase::Up, true, true, true)
    );
}

/// The other-speed configuration is the same one configuration: number 1, 100 mA, and there is no second to ask for.
#[test]
fn the_other_speed_configuration_asks_the_same_hundred_milliamps() {
    let script = Shared::default();
    let r = run(
        app_device(&script, app_keyboard().kb),
        &script,
        &[
            get_descriptor(DEVICE, 0, 64),
            set_address(3),
            get_descriptor(CONFIGURATION, 0, 255),
            get_descriptor(OTHER_SPEED_CONFIGURATION, 0, 255),
        ],
    );
    assert_eq!(data(&r[0])[17], 1, "bNumConfigurations");
    let config = data(&r[2]);
    let other = data(&r[3]);
    assert_eq!((config[1], config[5], config[8]), (CONFIGURATION, 1, 50));
    assert_eq!(
        (other[1], other[5], other[8]),
        (OTHER_SPEED_CONFIGURATION, 1, 50)
    );
}

// ---- USB 2.0 chapter 9 and HID 1.11, for every descriptor the board presents ----

/// The rules of USB 2.0 chapter 9 (9.6) and HID 1.11 (6.2.1, Appendix F.3) for one device and configuration
/// descriptor at one speed; returns every rule broken. `reports`: each HID interface's report descriptor as
/// GET_DESCRIPTOR(report) returned it.
#[allow(clippy::verbose_bit_mask)] // the masks are the spec's field layouts
fn chapter9(
    device: &[u8],
    config: &[u8],
    high_speed: bool,
    reports: &[(u8, Vec<u8>)],
) -> Vec<String> {
    let mut bad = Vec::new();
    let mut check = |ok: bool, what: String| {
        if !ok {
            bad.push(what);
        }
    };
    // 9.6.1 device
    check(
        device.len() == 18 && device[0] == 18 && device[1] == 1,
        "device descriptor shape".into(),
    );
    let bcd_usb = le16(&device[2..]);
    check(
        matches!(bcd_usb, 0x0200 | 0x0210),
        format!("bcdUSB {bcd_usb:#06x}"),
    );
    // 5.5.3: endpoint 0 at high speed is 64 bytes; at full speed 8, 16, 32 or 64
    check(device[7] == 64, format!("bMaxPacketSize0 {}", device[7]));
    check(
        device[17] == 1,
        format!("bNumConfigurations {}", device[17]),
    );
    check(le16(&device[8..]) != 0, "idVendor 0".into());
    // 9.6.3 configuration
    check(
        config[0] == 9 && matches!(config[1], 2 | 7),
        "configuration descriptor shape".into(),
    );
    check(
        le16(&config[2..]) == config.len(),
        format!("wTotalLength {} of {}", le16(&config[2..]), config.len()),
    );
    check(config[5] != 0, "bConfigurationValue 0".into());
    check(
        config[7] & 0x80 != 0 && config[7] & 0x1F == 0,
        format!("bmAttributes {:#04x}", config[7]),
    );
    check(
        u16::from(config[8]) * 2 <= 500,
        format!("bMaxPower {} mA", u16::from(config[8]) * 2),
    );
    // the descriptors in it
    let (mut p, mut numbers, mut addrs) = (9, Vec::new(), Vec::new());
    let mut iface: Option<(u8, u8, u8, u8, u8)> = None; // number, class, subclass, protocol, endpoints declared
    let (mut eps_seen, mut hid_seen, mut ins, mut outs) = (0u8, false, 0, 0);
    let close = |iface: Option<(u8, u8, u8, u8, u8)>,
                 eps_seen: u8,
                 hid_seen: bool,
                 ins: i32,
                 outs: i32,
                 bad: &mut Vec<String>| {
        if let Some((n, class, _, _, declared)) = iface {
            if eps_seen != declared {
                bad.push(format!(
                    "interface {n}: bNumEndpoints {declared}, {eps_seen} endpoints"
                ));
            }
            if class == 3 {
                // HID 1.11 4.4: an interrupt IN endpoint, an interrupt OUT one optional
                if !hid_seen {
                    bad.push(format!("interface {n}: no HID descriptor"));
                }
                if ins != 1 || outs > 1 {
                    bad.push(format!(
                        "interface {n}: {ins} interrupt IN, {outs} interrupt OUT"
                    ));
                }
            }
        }
    };
    while p < config.len() {
        let d = &config[p..];
        if d[0] < 2 || usize::from(d[0]) > d.len() {
            bad.push(format!("descriptor at {p}: bLength {}", d[0]));
            break;
        }
        let d = &d[..usize::from(d[0])];
        match d[1] {
            4 => {
                close(iface, eps_seen, hid_seen, ins, outs, &mut bad);
                (eps_seen, hid_seen, ins, outs) = (0, false, 0, 0);
                if d.len() != 9 {
                    bad.push(format!("interface descriptor bLength {}", d.len()));
                }
                iface = Some((d[2], d[5], d[6], d[7], d[4]));
                if d[3] == 0 {
                    numbers.push(d[2]);
                }
                if d[5] == 3 {
                    // HID 1.11 4.2, 4.3: subclass 0 or 1 (boot), protocol 0, 1 (keyboard) or 2 (mouse), only for boot
                    if d[6] > 1 || d[7] > 2 || (d[6] == 0 && d[7] != 0) {
                        bad.push(format!(
                            "interface {}: HID subclass {} protocol {}",
                            d[2], d[6], d[7]
                        ));
                    }
                }
            }
            0x21 if iface.is_some_and(|i| i.1 == 3) => {
                let n = iface.unwrap().0;
                // HID 1.11 6.2.1, and F.3: before the interface's endpoints
                if d.len() != 9
                    || d[5] == 0
                    || d[6] != 0x22
                    || !matches!(le16(&d[2..]), 0x0110 | 0x0111)
                {
                    bad.push(format!("interface {n}: HID descriptor {d:02x?}"));
                }
                if eps_seen != 0 {
                    bad.push(format!("interface {n}: HID descriptor after an endpoint"));
                }
                hid_seen = true;
                match reports.iter().find(|r| r.0 == n) {
                    Some((_, rd)) if rd.len() == le16(&d[7..]) => {}
                    other => bad.push(format!(
                        "interface {n}: wDescriptorLength {} but the report descriptor is {:?} bytes",
                        le16(&d[7..]),
                        other.map(|r| r.1.len())
                    )),
                }
            }
            5 => {
                eps_seen += 1;
                let (addr, kind, mps, interval) = (d[2], d[3] & 3, le16(&d[4..]), d[6]);
                let n = iface.map_or(255, |i| i.0);
                if d.len() != 7 || addr & 0x70 != 0 || addr & 0x0F == 0 {
                    bad.push(format!("interface {n}: endpoint {d:02x?}"));
                }
                if addrs.contains(&addr) {
                    bad.push(format!("endpoint {addr:#04x} twice"));
                }
                addrs.push(addr);
                if kind == 3 {
                    if addr & 0x80 != 0 {
                        ins += 1;
                    } else {
                        outs += 1;
                    }
                    // 5.7.3: interrupt packets at most 64 bytes at full speed, 1024 at high speed; 9.6.6 bInterval
                    // 1-255 frames at full speed, 1-16 (2^(n-1) microframes) at high speed
                    let (max, interval_ok) = if high_speed {
                        (1024, (1..=16).contains(&interval))
                    } else {
                        (64, interval >= 1)
                    };
                    if mps & 0x1800 != 0 || mps & 0x7FF > max || mps == 0 {
                        bad.push(format!(
                            "interface {n}: endpoint {addr:#04x} wMaxPacketSize {mps:#06x}"
                        ));
                    }
                    if !interval_ok {
                        bad.push(format!(
                            "interface {n}: endpoint {addr:#04x} bInterval {interval}"
                        ));
                    }
                } else if iface.is_some_and(|i| i.1 == 3) {
                    bad.push(format!("interface {n}: a non-interrupt endpoint"));
                }
            }
            _ => {}
        }
        p += d.len();
    }
    close(iface, eps_seen, hid_seen, ins, outs, &mut bad);
    let count = numbers.len();
    if usize::from(config[4]) != count {
        bad.push(format!("bNumInterfaces {} of {count}", config[4]));
    }
    if numbers != (0..count as u8).collect::<Vec<_>>() {
        bad.push(format!("interface numbers {numbers:?}"));
    }
    bad
}

/// A string descriptor (9.6.7) and what it says; `None` with the rule broken.
fn string_text(d: &[u8]) -> Result<String, String> {
    if d.len() < 2 || usize::from(d[0]) != d.len() || d[1] != STRING || !d.len().is_multiple_of(2) {
        return Err(format!("string descriptor {d:02x?}"));
    }
    let units: Vec<u16> = d[2..]
        .chunks(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16(&units).map_err(|e| e.to_string())
}

/// Reads everything a host reads of a device (device, configuration, other speed, qualifier, strings, report
/// descriptors) and checks it against chapter 9 at both speeds. `hid`: the HID interfaces and their report lengths.
fn check_device(build: impl Fn(&Shared) -> Builder<'static, MockDriver>, hid: &[u8], name: &str) {
    for full_speed in [false, true] {
        let script = Shared::default();
        script.borrow_mut().full_speed = full_speed;
        let mut steps = vec![
            get_descriptor(DEVICE, 0, 18),
            get_descriptor(CONFIGURATION, 0, 255),
            get_descriptor(OTHER_SPEED_CONFIGURATION, 0, 255),
            get_descriptor(DEVICE_QUALIFIER, 0, 10),
            setup(0x80, GET_DESCRIPTOR, u16::from(STRING) << 8, 0, 255),
        ];
        for i in hid {
            steps.push(hid_report_descriptor(*i, 255));
        }
        let r = run(build(&script), &script, &steps);
        let (device, config, other, qualifier) =
            (data(&r[0]), data(&r[1]), data(&r[2]), data(&r[3]));
        let reports: Vec<(u8, Vec<u8>)> = hid
            .iter()
            .zip(&r[5..])
            .map(|(i, d)| (*i, data(d).to_vec()))
            .collect();
        let speed = if full_speed { "full" } else { "high" };
        assert_eq!(
            chapter9(device, config, !full_speed, &reports),
            Vec::<String>::new(),
            "{name}, {speed} speed"
        );
        assert_eq!(
            chapter9(device, other, full_speed, &reports),
            Vec::<String>::new(),
            "{name}, {speed} speed: the other-speed configuration"
        );
        assert_eq!(other[1], OTHER_SPEED_CONFIGURATION);
        // 9.6.2: the qualifier is the device at the other speed
        assert_eq!(qualifier.len(), 10, "{name}: device qualifier");
        assert_eq!(
            (
                qualifier[0],
                qualifier[1],
                &qualifier[2..8],
                qualifier[8],
                qualifier[9]
            ),
            (10, DEVICE_QUALIFIER, &device[2..8], device[17], 0),
            "{name}: device qualifier"
        );
        // 9.6.7: string 0 lists US English; every string the descriptors name is there and well formed
        let langs = data(&r[4]);
        assert_eq!(langs, [4, STRING, 0x09, 0x04], "{name}: LANGID");
        let mut indexes: Vec<u8> = device[14..17].iter().copied().filter(|&i| i != 0).collect();
        indexes.extend(interfaces(config).iter().map(|i| i.4).filter(|&i| i != 0));
        let script = Shared::default();
        let steps: Vec<[u8; 8]> = indexes
            .iter()
            .map(|&i| get_descriptor(STRING, i, 255))
            .collect();
        let strings = run(build(&script), &script, &steps);
        for (i, s) in indexes.iter().zip(&strings) {
            let text = string_text(data(s)).unwrap_or_else(|e| panic!("{name}: string {i}: {e}"));
            assert!(
                !text.is_empty() && text.len() <= 126,
                "{name}: string {i} {text:?}"
            );
            if *i == device[16] {
                // the serial becomes the Windows instance ID, whose characters may not be <= 0x20, > 0x7F or ','
                // (Microsoft, IRP_MN_QUERY_ID)
                assert!(
                    text.bytes()
                        .all(|b| (0x21..=0x7F).contains(&b) && b != b','),
                    "{name}: serial {text:?}"
                );
            }
        }
    }
}

#[test]
fn the_app_keeps_chapter_9_at_both_speeds() {
    let hid: Vec<u8> = APP_HID.iter().map(|h| h.0).collect();
    check_device(|s| app_device(s, app_keyboard().kb), &hid, "app");
}

#[test]
fn the_bootloader_keeps_chapter_9_at_both_speeds() {
    check_device(
        |script| {
            let mut c = config(usb_ids::PID_BOOTLOADER, usb_ids::RELEASE_BOOTLOADER);
            c.product = Some(usb_ids::PRODUCT_BOOTLOADER);
            c.max_power = usbpower::DECLARED_MA;
            let mut builder = Builder::new(
                MockDriver::new(script),
                c,
                leak([0; 128]),
                leak([0; winusb::BOS_LEN]),
                leak([0; winusb::MSOS_LEN]),
                leak([0; 2048]),
            );
            let attrs = DfuAttributes::from_bits_truncate(dfu::ATTRIBUTES);
            winusb::dfu_mode(
                &mut builder,
                leak(dfu_mode::DfuState::new(Writer, attrs)),
                dfu::ATTRIBUTES,
                2048,
                leak(InterfaceName::new(BOOTLOADER_IF_NAME)),
                usb_ids::GUID_DFU_MODE,
            );
            builder
        },
        &[],
        "bootloader",
    );
}

/// The checker refuses what it should, so the passes above mean something.
#[test]
fn the_chapter_9_checker_refuses_broken_descriptors() {
    let script = Shared::default();
    let r = run(
        app_device(&script, app_keyboard().kb),
        &script,
        &[
            get_descriptor(DEVICE, 0, 18),
            get_descriptor(CONFIGURATION, 0, 255),
        ],
    );
    let (device, config) = (data(&r[0]).to_vec(), data(&r[1]).to_vec());
    let reports: Vec<(u8, Vec<u8>)> = APP_HID.iter().map(|h| (h.0, h.1.to_vec())).collect();
    assert_eq!(
        chapter9(&device, &config, true, &reports),
        Vec::<String>::new()
    );
    let breaks = |f: &dyn Fn(&mut Vec<u8>)| {
        let mut c = config.clone();
        f(&mut c);
        !chapter9(&device, &c, true, &reports).is_empty()
    };
    assert!(breaks(&|c| c[4] = 7), "bNumInterfaces");
    assert!(breaks(&|c| c[7] = 0x20), "bmAttributes without bit 7");
    assert!(breaks(&|c| c[8] = 251), "502 mA");
    assert!(breaks(&|c| c.truncate(c.len() - 1)), "wTotalLength");
    let ep = c_find(&config, 5);
    assert!(breaks(&|c| c[ep + 6] = 0), "bInterval 0");
    assert!(breaks(&|c| c[ep + 6] = 17), "bInterval 17 at high speed");
    assert!(breaks(&|c| c[ep + 5] = 0x08), "2048-byte interrupt packet");
    let hid = c_find(&config, 0x21);
    assert!(breaks(&|c| c[hid + 7] ^= 1), "wDescriptorLength off by one");
    // at full speed the high-speed stream endpoint (256 bytes) is too big: the clamp is what makes it pass
    assert_ne!(
        chapter9(&device, &config, false, &reports),
        Vec::<String>::new()
    );
    assert_eq!(
        chapter9(&device, &clamped(&config), false, &reports),
        Vec::<String>::new()
    );
}

/// Offset of the first descriptor of `kind` in a configuration descriptor.
fn c_find(config: &[u8], kind: u8) -> usize {
    let mut p = 0;
    while config[p + 1] != kind {
        p += usize::from(config[p]);
    }
    p
}

/// A BIOS or UEFI setup screen at full speed (behind a full-speed hub, or a host controller run at 12 Mbit), the way
/// EDK2 enumerates and starts a keyboard (`UsbEnumerateNewDev`: the first 8 bytes of the device descriptor at
/// address 0, a port reset, SET_ADDRESS, the descriptors, SET_CONFIGURATION; `InitUSBKeyboard`: SET_PROTOCOL(boot),
/// the LEDs). No report descriptor is read. Then the requests a boot keyboard must answer (HID 1.11 Appendix G).
#[test]
fn a_bios_starts_the_keyboard_at_full_speed() {
    let script = Shared::default();
    script.borrow_mut().full_speed = true;
    let app = app_keyboard();
    let kbd = u16::from(usb_ids::IF_KEYBOARD);
    let steps = [
        Step::Setup(get_descriptor(DEVICE, 0, 8)),
        Step::Reset,
        Step::Setup(set_address(2)),
        Step::Setup(get_descriptor(DEVICE, 0, 18)),
        Step::Setup(get_descriptor(CONFIGURATION, 0, 9)),
        Step::Setup(get_descriptor(CONFIGURATION, 0, 209)),
        Step::Setup(set_configuration(1)),
        Step::Setup(setup(0x21, 0x0B, 0, kbd, 0)), // SET_PROTOCOL(boot)
        Step::Out(setup(0x21, 0x09, 0x0200, kbd, 1), vec![0x02]), // Caps Lock
        Step::Setup(hid_get_protocol(usb_ids::IF_KEYBOARD)),
        Step::Setup(setup(0xA1, 0x01, 0x0100, kbd, 8)), // GET_REPORT(input)
        Step::Setup(setup(0xA1, 0x01, 0x0200, kbd, 1)), // GET_REPORT(output)
        Step::Setup(setup(0xA1, 0x02, 0, kbd, 1)),      // GET_IDLE
        Step::Setup(setup(0x21, 0x0A, 0x7D00, kbd, 0)), // SET_IDLE 500 ms
        Step::Setup(setup(0xA1, 0x02, 0, kbd, 1)),
    ];
    let r = run_steps(app_device(&script, app.kb), &script, &steps);
    let device = data(&r[0]);
    assert_eq!(
        (device.len(), device[7]),
        (8, 64),
        "8 bytes at address 0: EP0 is 64"
    );
    assert_eq!(r[1], Reply::Ack);
    let config = data(&r[4]);
    assert_eq!(config, clamped(config), "full speed: nothing over 64 bytes");
    let reports: Vec<(u8, Vec<u8>)> = APP_HID.iter().map(|h| (h.0, h.1.to_vec())).collect();
    assert_eq!(
        chapter9(data(&r[2]), config, false, &reports),
        Vec::<String>::new()
    );
    assert_eq!(
        interfaces(config)[0],
        (0, 3, 1, 1, 0),
        "interface 0: boot keyboard"
    );
    assert_eq!(
        &r[5..8],
        [Reply::Ack, Reply::Ack, Reply::Ack],
        "configured, boot protocol, LEDs"
    );
    assert_eq!(data(&r[8]), [0], "GET_PROTOCOL: boot");
    assert_eq!(
        data(&r[9]),
        [0; 8],
        "GET_REPORT(input): the 8-byte boot report, no key down"
    );
    assert_eq!(data(&r[10]), [0x02], "GET_REPORT(output): the LEDs as set");
    assert_eq!(data(&r[11]), [0], "GET_IDLE: indefinite");
    assert_eq!(r[12], Reply::Ack);
    assert_eq!(data(&r[13]), [0x7D], "GET_IDLE: 500 ms");
    assert_eq!(r.len(), 14);
    assert!(
        app.kb.boot_format() && app.boot.load(Ordering::Relaxed),
        "boot reports, the scan's BIOS mode"
    );
    assert_eq!(app.kb.idle_ms(), Some(500));
    assert_eq!(app.leds.load(Ordering::Relaxed), 0x02);
}
