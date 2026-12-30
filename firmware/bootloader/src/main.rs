//! lykboard DFU bootloader: small, direct-write, USB HS.
//!
//! At reset (before any clock or USB set-up) it decides:
//! - the app asked for DFU (RAM request word, set by the app's DFU runtime DETACH, Fn+B or `lykboard-calib
//!   bootloader`; read once and cleared, and never after a power-on or brown-out), or
//! - the bootloader key R1C1 is held (sensor rail on and settled, then several readings on its mux output, see
//!   lykboard_board::bootkey), or
//! - the app has crashed (panic, fault, watchdog) several times in a row (`steno_common::crash`), or
//! - there is no valid app (stack pointer / reset vector check),
//!
//! then it enumerates as a DFU 1.1 device (VID:PID 1209:0002) and writes what `dfu-util -D` sends straight into the
//! app region. Otherwise it jumps to the app at 0x0801_0000.
//!
//! Safety of the update: it only ever erases and programs the app sectors (`flash_layout::dfu_write_allowed`), never
//! itself (sectors 0-1) or the settings store (sectors 2-3: calibration, profiles, keymaps). The first 16 bytes of the image (stack pointer and reset
//! vector) are held back and written last, after everything else is in flash, so an interrupted download leaves an
//! erased vector table, which the check above rejects: the board stays in DFU mode and the same `dfu-util` command
//! can be run again. There is no rollback and no image CRC (pcb/../firmware/rust-feasibility.md section 3).
//!
//! Not run on hardware yet.

#![no_std]
#![no_main]
// Same pedantic opt-outs as common/src/lib.rs.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::float_cmp,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::map_unwrap_or,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::redundant_closure_for_method_calls,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self,
    // embassy tasks run on the single-core thread-mode executor; their futures never cross threads
    clippy::future_not_send
)]

use core::sync::atomic::{AtomicBool, Ordering};

use embassy_executor::Spawner;
use embassy_futures::select::{select, select3};
use embassy_stm32::bind_interrupts;
use embassy_stm32::flash::{Blocking, Flash};
use embassy_stm32::pac;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::Timer;
use embassy_usb::class::dfu::consts::{DfuAttributes, Status};
use embassy_usb::class::dfu::dfu_mode::{self, DfuState};
use embassy_usb::{Builder, Handler};
use lykboard_board::usb::{Driver, InterruptHandler};
use lykboard_board::{boot_request, bootkey, leds, watchdog};
use panic_halt as _;
use static_cell::StaticCell;
use steno_common::flash_layout::{
    APP, FLASH_BASE, SECTORS, STORE_A, STORE_B, WRITE_SIZE, app_vectors_valid, dfu_write_allowed,
    sector_of,
};
use steno_common::winusb::{self, InterfaceName};
use steno_common::{dfu, usb_ids};

bind_interrupts!(struct Irqs {
    OTG_HS => InterruptHandler;
});

/// The DFU interface name with the version (`dfu-util -l`): `usb_ids::IF_NAME_BOOTLOADER`, a space, the version. The
/// serial number is the chip's own (`usb_ids::serial`), so this is where the bootloader's version shows.
const IF_NAME_VERSIONED: &str = concat!("lykboard bootloader ", env!("STENO_FW_VERSION"));
const _: () = assert!(starts_with(IF_NAME_VERSIONED, usb_ids::IF_NAME_BOOTLOADER));

const fn starts_with(s: &str, prefix: &str) -> bool {
    let (s, p) = (s.as_bytes(), prefix.as_bytes());
    if p.len() > s.len() {
        return false;
    }
    let mut i = 0;
    while i < p.len() {
        if s[i] != p[i] {
            return false;
        }
        i += 1;
    }
    true
}
/// DFU wTransferSize: bytes per DNLOAD block. A multiple of the 16-byte flash row.
const TRANSFER_SIZE: usize = 2048;
const ROW: usize = WRITE_SIZE as usize;
const _: () = assert!(TRANSFER_SIZE.is_multiple_of(ROW));

/// The new image is in flash and checked.
static DOWNLOADED: Signal<ThreadModeRawMutex, ()> = Signal::new();
/// The host has configured the device, and the bus is suspended.
static CONFIGURED: AtomicBool = AtomicBool::new(false);
static SUSPENDED: AtomicBool = AtomicBool::new(false);
/// One of the two changed.
static HOST_CHANGED: Signal<ThreadModeRawMutex, ()> = Signal::new();
/// The LED supply is up.
static LIT_UP: AtomicBool = AtomicBool::new(false);

/// LED1's magenta (green, red, blue): a few mA, beside the 46 mA the dark chain takes.
const MAGENTA: (u8, u8, u8) = (0, 48, 48);

fn pixel(lit: bool) {
    let (g, r, b) = if lit { MAGENTA } else { (0, 0, 0) };
    leds::send_pixel(g, r, b);
}

fn lights_off() {
    if LIT_UP.swap(false, Ordering::Relaxed) {
        leds::pixel_supply(false);
    }
}

/// Follows the host: the light is on only while the device is configured and the bus awake.
struct HostState;

impl HostState {
    fn set(flag: &AtomicBool, value: bool) {
        flag.store(value, Ordering::Relaxed);
        HOST_CHANGED.signal(());
    }
}

impl Handler for HostState {
    fn enabled(&mut self, enabled: bool) {
        if !enabled {
            Self::set(&CONFIGURED, false);
        }
    }

    fn reset(&mut self) {
        SUSPENDED.store(false, Ordering::Relaxed);
        Self::set(&CONFIGURED, false);
    }

    fn configured(&mut self, configured: bool) {
        Self::set(&CONFIGURED, configured);
    }

    fn suspended(&mut self, suspended: bool) {
        Self::set(&SUSPENDED, suspended);
    }
}

/// Blinks T3's LED magenta while the board is in DFU mode (`dfu::Blink`). A sector erase stalls the core for up to
/// a second or two, and the light holds through it.
async fn blink() -> ! {
    let mut schedule = dfu::Blink::new();
    loop {
        let host = CONFIGURED.load(Ordering::Relaxed) && !SUSPENDED.load(Ordering::Relaxed);
        let wait = match schedule.step(host) {
            dfu::Light::Off => {
                lights_off();
                HOST_CHANGED.wait().await;
                continue;
            }
            dfu::Light::PowerUp => {
                leds::pixel_supply(true);
                LIT_UP.store(true, Ordering::Relaxed);
                dfu::LED_SETTLE_MS
            }
            dfu::Light::Pixel(lit) => {
                pixel(lit);
                dfu::BLINK_HALF_MS
            }
        };
        // a change of the host's state is acted on at once; the blink's time starts over with it
        select(Timer::after_millis(wait.into()), HOST_CHANGED.wait()).await;
    }
}

fn read_word(addr: u32) -> u32 {
    // SAFETY: addr is inside on-chip flash, which is always readable.
    unsafe { core::ptr::read_volatile(addr as *const u32) }
}

fn app_valid() -> bool {
    app_vectors_valid(read_word(APP.start), read_word(APP.start + 4))
}

/// The calibration page of the newest settings image (empty if there is none: the uncalibrated rule applies).
fn calibration_page() -> &'static [u8] {
    // SAFETY: the store sectors are plain memory-mapped flash, never written while the bootloader runs.
    let sector = |start: u32, size: u32| unsafe {
        core::slice::from_raw_parts(start as *const u8, size as usize)
    };
    steno_common::store::newest_calibration([
        sector(STORE_A.start, STORE_A.size()),
        sector(STORE_B.start, STORE_B.size()),
    ])
}

fn jump_to_app() -> ! {
    // SAFETY: called before any peripheral or interrupt is set up (only the boot-key ADC read ran, and it put its
    // registers back to reset state; SENS_OFF floats again, the rail stays on through R714); the vector table was
    // checked by `app_valid`.
    unsafe {
        let scb = &*cortex_m::peripheral::SCB::PTR;
        scb.vtor.write(APP.start);
        cortex_m::asm::dsb();
        cortex_m::asm::isb();
        cortex_m::asm::bootload(APP.start as *const u32)
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let _ = spawner; // nothing to spawn: the USB device runs in main
    let cause = watchdog::reset_cause_at_boot();
    let requested = boot_request::take(cause);
    let crash_loop = watchdog::crash_loop_at_boot(cause);
    // the key last: it takes about 22 ms, and is not read when the answer is already DFU
    if !requested && !crash_loop && app_valid() && !bootkey::held(calibration_page()) {
        jump_to_app();
    }

    let p = embassy_stm32::init(lykboard_board::clocks::config());
    lykboard_board::pins::park_unused();

    static EP_OUT_BUF: StaticCell<[u8; 128]> = StaticCell::new();
    let driver = Driver::new(p.USB_OTG_HS, Irqs, EP_OUT_BUF.init([0; 128]));

    let mut config = embassy_usb::Config::new(usb_ids::VID, usb_ids::PID_BOOTLOADER);
    config.manufacturer = Some(usb_ids::MANUFACTURER);
    config.product = Some(usb_ids::PRODUCT_BOOTLOADER);
    // One serial per board, the same in every mode and firmware version (`usb_ids::SERIAL_PREFIX`).
    static SERIAL: StaticCell<[u8; usb_ids::SERIAL_LEN]> = StaticCell::new();
    config.serial_number = Some(lykboard_board::usb::serial(
        SERIAL.init([0; usb_ids::SERIAL_LEN]),
    ));
    // A new bcdDevice so Windows reads the MS OS descriptors it cached as absent (`usb_ids::RELEASE_BOOTLOADER`).
    config.device_release = usb_ids::RELEASE_BOOTLOADER;
    // One unit load, as the app (`steno_common::usbpower::DECLARED_MA`): at 500 mA a bus-powered hub's port has no
    // budget for it, and Linux and Windows do not configure it there, so a firmware update through such a hub fails.
    // The board draws about 200-250 mA here (76 sensors at 0.7 mA, the MCU at 216 MHz, the HS PHY; not measured), more
    // than it declares, as the app does.
    config.max_power = steno_common::usbpower::DECLARED_MA;
    config.device_class = 0;
    config.device_sub_class = 0;
    config.device_protocol = 0;
    config.composite_with_iads = false;

    static CONFIG_DESC: StaticCell<[u8; 128]> = StaticCell::new();
    static BOS_DESC: StaticCell<[u8; winusb::BOS_LEN]> = StaticCell::new();
    static MSOS_DESC: StaticCell<[u8; winusb::MSOS_LEN]> = StaticCell::new();
    static CONTROL_BUF: StaticCell<[u8; TRANSFER_SIZE]> = StaticCell::new();
    let mut builder = Builder::new(
        driver,
        config,
        CONFIG_DESC.init([0; 128]),
        BOS_DESC.init([0; winusb::BOS_LEN]),
        MSOS_DESC.init([0; winusb::MSOS_LEN]),
        CONTROL_BUF.init([0; TRANSFER_SIZE]),
    );

    static STATE: StaticCell<DfuState<AppWriter>> = StaticCell::new();
    let writer = AppWriter::new(Flash::new_blocking(p.FLASH));
    let state = STATE.init(DfuState::new(
        writer,
        DfuAttributes::from_bits_truncate(dfu::ATTRIBUTES),
    ));
    if !app_valid() {
        // Tell the host why we are here (dfu-util shows the status).
        state.set_to_firmware_error();
    }
    // WinUSB on Windows without a driver install, and the interface name `dfu-util -l` shows.
    static IF_NAME: StaticCell<InterfaceName> = StaticCell::new();
    winusb::dfu_mode(
        &mut builder,
        state,
        dfu::ATTRIBUTES,
        TRANSFER_SIZE as u16,
        IF_NAME.init(InterfaceName::new(IF_NAME_VERSIONED)),
        usb_ids::GUID_DFU_MODE,
    );

    static HOST_STATE: StaticCell<HostState> = StaticCell::new();
    builder.handler(HOST_STATE.init(HostState));

    let mut usb = builder.build();
    // After a download the host still has to be told it worked (`steno_common::dfu`): restart a little later
    select3(
        usb.run(),
        async {
            DOWNLOADED.wait().await;
            Timer::after_millis(dfu::RESET_AFTER_MS).await;
        },
        blink(),
    )
    .await;
    lights_off();
    if app_valid() {
        start_new_app().await;
    }
    cortex_m::peripheral::SCB::sys_reset();
}

/// Starts the freshly written app without a chip reset. On the first board a software reset right after a USB
/// download latched BOOT0 high (SYSCFG_MEMRMP.MEM_BOOT = 1) and ran ST's ROM loader, which cannot do USB with a
/// 25 MHz crystal: the board looked dead until replugged (2026-12-22). No reset means BOOT0 is not sampled.
/// The app starts from a reset-like state: USB detached, every peripheral reset, no interrupt enabled or pending,
/// SysTick off. The clocks stay on: embassy-stm32's RCC init switches to HSI before it reconfigures the PLL.
async fn start_new_app() -> ! {
    const OTG_HS_DCTL: *mut u32 = 0x4004_0804 as *mut u32;
    const DCTL_SDIS: u32 = 1 << 1;
    // SAFETY: soft disconnect of the OTG_HS core, which this bootloader owns; the USB future has been dropped.
    unsafe { OTG_HS_DCTL.write_volatile(OTG_HS_DCTL.read_volatile() | DCTL_SDIS) };
    // Let the host see the detach before the app attaches again.
    Timer::after_millis(50).await;
    cortex_m::interrupt::disable();
    // SAFETY: interrupts are off and nothing runs after this but the jump. Same sequence as ST's HAL_DeInit
    // (force-reset then release every bus), plus the NVIC and SysTick cleanup an app start needs.
    unsafe {
        let syst = &*cortex_m::peripheral::SYST::PTR;
        syst.csr.write(0);
        let nvic = &*cortex_m::peripheral::NVIC::PTR;
        for i in 0..8 {
            nvic.icer[i].write(u32::MAX);
            nvic.icpr[i].write(u32::MAX);
        }
        let rcc = pac::RCC;
        rcc.ahb1rstr()
            .write_value(pac::rcc::regs::Ahb1rstr(u32::MAX));
        rcc.ahb1rstr().write_value(pac::rcc::regs::Ahb1rstr(0));
        rcc.ahb2rstr()
            .write_value(pac::rcc::regs::Ahb2rstr(u32::MAX));
        rcc.ahb2rstr().write_value(pac::rcc::regs::Ahb2rstr(0));
        rcc.ahb3rstr()
            .write_value(pac::rcc::regs::Ahb3rstr(u32::MAX));
        rcc.ahb3rstr().write_value(pac::rcc::regs::Ahb3rstr(0));
        rcc.apb1rstr()
            .write_value(pac::rcc::regs::Apb1rstr(u32::MAX));
        rcc.apb1rstr().write_value(pac::rcc::regs::Apb1rstr(0));
        rcc.apb2rstr()
            .write_value(pac::rcc::regs::Apb2rstr(u32::MAX));
        rcc.apb2rstr().write_value(pac::rcc::regs::Apb2rstr(0));
        cortex_m::asm::dsb();
        cortex_m::asm::isb();
        // The app's runtime does not clear PRIMASK: give it interrupts back (nothing is enabled in the NVIC).
        cortex_m::interrupt::enable();
    }
    jump_to_app()
}

/// Writes the downloaded image into the app region, erasing each sector just before its first row is written.
struct AppWriter {
    flash: Flash<'static, Blocking>,
    /// Bytes received so far.
    received: u32,
    /// Everything below this address in the app region has been erased.
    erased_to: u32,
    /// Row 0 (initial SP, reset vector, ...), written last.
    head: [u8; ROW],
    /// Bytes of a row not yet complete.
    pending: [u8; ROW],
    pending_len: usize,
}

impl AppWriter {
    const fn new(flash: Flash<'static, Blocking>) -> Self {
        Self {
            flash,
            received: 0,
            erased_to: APP.start,
            head: [0xFF; ROW],
            pending: [0xFF; ROW],
            pending_len: 0,
        }
    }

    fn ensure_erased(&mut self, addr: u32) -> Result<(), Status> {
        while addr >= self.erased_to {
            let s = sector_of(self.erased_to).ok_or(Status::ErrAddress)?;
            let (start, size) = SECTORS[s];
            if !dfu_write_allowed(start, size) {
                return Err(Status::ErrAddress);
            }
            // lit through the erase, which stalls the core and with it the blink
            if LIT_UP.load(Ordering::Relaxed) {
                pixel(true);
            }
            self.flash
                .blocking_erase(start - FLASH_BASE, start + size - FLASH_BASE)
                .map_err(|_| Status::ErrErase)?;
            self.erased_to = start + size;
        }
        Ok(())
    }

    /// Programs one complete row at `addr` (row 0 is kept back in `head`).
    fn write_row(&mut self, addr: u32, row: [u8; ROW]) -> Result<(), Status> {
        if !dfu_write_allowed(addr, ROW as u32) {
            return Err(Status::ErrAddress);
        }
        if addr == APP.start {
            self.head = row;
            return Ok(());
        }
        self.ensure_erased(addr)?;
        self.flash
            .blocking_write(addr - FLASH_BASE, &row)
            .map_err(|_| Status::ErrProg)
    }
}

impl dfu_mode::Handler for AppWriter {
    fn start(&mut self) -> Result<(), Status> {
        self.received = 0;
        self.pending_len = 0;
        self.head = [0xFF; ROW];
        self.erased_to = APP.start;
        // Erase the first app sector now: from here on the old app is invalid until the download completes.
        self.ensure_erased(APP.start)
    }

    fn write(&mut self, mut data: &[u8]) -> Result<(), Status> {
        while !data.is_empty() {
            let n = (ROW - self.pending_len).min(data.len());
            self.pending[self.pending_len..self.pending_len + n].copy_from_slice(&data[..n]);
            self.pending_len += n;
            data = &data[n..];
            if self.pending_len == ROW {
                let addr = APP.start + self.received;
                let row = self.pending;
                self.write_row(addr, row)?;
                self.received += ROW as u32;
                self.pending = [0xFF; ROW];
                self.pending_len = 0;
            }
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<(), Status> {
        if self.pending_len > 0 {
            let addr = APP.start + self.received;
            let row = self.pending; // padded with 0xFF
            self.write_row(addr, row)?;
            self.received += self.pending_len as u32;
            self.pending_len = 0;
        }
        let sp = u32::from_le_bytes([self.head[0], self.head[1], self.head[2], self.head[3]]);
        let rv = u32::from_le_bytes([self.head[4], self.head[5], self.head[6], self.head[7]]);
        if !app_vectors_valid(sp, rv) {
            // Not an image linked for 0x0801_0000 (e.g. the bootloader itself, or an ELF instead of a .bin).
            return Err(Status::ErrFirmware);
        }
        let head = self.head;
        self.flash
            .blocking_write(APP.start - FLASH_BASE, &head)
            .map_err(|_| Status::ErrProg)?;
        if !app_valid() {
            return Err(Status::ErrVerify);
        }
        DOWNLOADED.signal(());
        Ok(())
    }

    fn system_reset(&mut self) {
        cortex_m::peripheral::SCB::sys_reset();
    }
}
