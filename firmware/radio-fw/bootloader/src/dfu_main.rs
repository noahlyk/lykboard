//! The dongle's bootloader (`lykboard-boot-dfu`): the swap, and USB DFU 1.1 so `dfu-util -D image` updates it with
//! no probe. Compiled only, never run on a chip.
//!
//! It stays in DFU mode when the app asked (`DFU_DETACH` through the runtime DFU interface, or the vendor command
//! `ENTER_DFU`: both write the state word and reset), or when there is no valid active image (a dongle whose app
//! was erased can still be recovered over USB). The image is the padded firmware followed by its 64-byte signature
//! (`lykboard-calib radio image`); the signature (Ed25519 over the SHA-512, `radio_link::image::UPDATE_PUBKEY`),
//! the device kind and the rollback counter are checked before the swap is requested. A host that goes quiet for
//! `IDLE_RESET_S` leaves DFU mode and the old app starts again.

#![no_std]
#![no_main]
// Same pedantic opt-outs as steno-common.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::items_after_statements,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    // embassy tasks run on the single-core thread-mode executor; their futures never cross threads
    clippy::future_not_send
)]

mod boot;

use core::sync::atomic::{AtomicU32, Ordering};

use embassy_boot::{
    AlignedBuffer, BlockingFirmwareUpdater, FirmwareUpdaterConfig, FirmwareUpdaterError, State,
};
use embassy_embedded_hal::flash::partition::BlockingPartition;
use embassy_executor::Executor;
use embassy_futures::select::select;
use embassy_nrf::config::{HfclkSource, LfclkSource};
use embassy_nrf::nvmc::Nvmc;
use embassy_nrf::usb::vbus_detect::HardwareVbusDetect;
use embassy_nrf::{bind_interrupts, peripherals, usb};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_time::{Instant, Timer};
use embassy_usb::Builder;
use embassy_usb::class::dfu::consts::{DfuAttributes, Status};
use embassy_usb::class::dfu::dfu_mode::{self, DfuState};
use embedded_storage::nor_flash::NorFlashErrorKind;
use radio_link::image::{ImageMeta, Kind, META_LEN, Reject, SCAN_LEN, SIG_LEN, UPDATE_PUBKEY};
use radio_link::layout::{ACTIVE_START, MAX_IMAGE, PID_RECEIVER_DFU};
use static_cell::StaticCell;
use steno_common::usb_ids;

const VERSION: &str = env!("STENO_FW_VERSION");
/// DFU wTransferSize: bytes per DNLOAD block (a multiple of the 4-byte flash word, the full-speed control limit).
const BLOCK: usize = 64;
/// No DFU traffic for this long: give up and start the app again.
const IDLE_RESET_S: u64 = 120;

bind_interrupts!(struct Irqs {
    USBD => usb::InterruptHandler<peripherals::USBD>;
    CLOCK_POWER => usb::vbus_detect::InterruptHandler;
});

type Part = BlockingPartition<'static, NoopRawMutex, Nvmc<'static>>;
type Updater = BlockingFirmwareUpdater<'static, Part, Part>;

/// Seconds since boot of the last DFU request (any).
static ACTIVITY: AtomicU32 = AtomicU32::new(0);

fn touch() {
    ACTIVITY.store(Instant::now().as_secs() as u32, Ordering::Relaxed);
}

struct Handler {
    updater: Updater,
    offset: usize,
    buf: AlignedBuffer<BLOCK>,
}

const fn flash_status(e: &FirmwareUpdaterError) -> Status {
    match e {
        FirmwareUpdaterError::Flash(NorFlashErrorKind::NotAligned) => Status::ErrWrite,
        FirmwareUpdaterError::Flash(NorFlashErrorKind::OutOfBounds) => Status::ErrAddress,
        FirmwareUpdaterError::Flash(_) => Status::ErrProg,
        FirmwareUpdaterError::Signature(_) => Status::ErrVerify,
        FirmwareUpdaterError::BadState => Status::ErrUnknown,
    }
}

/// The running image's meta (`None`: no valid app, anything goes).
fn current() -> Option<ImageMeta> {
    // SAFETY: the active partition is memory mapped flash, never written while this runs.
    let head =
        unsafe { core::slice::from_raw_parts(ACTIVE_START as *const u8, SCAN_LEN + META_LEN) };
    if boot::active_valid() {
        ImageMeta::find(head)
    } else {
        None
    }
}

impl dfu_mode::Handler for Handler {
    fn start(&mut self) -> Result<(), Status> {
        touch();
        self.offset = 0;
        Ok(())
    }

    fn write(&mut self, data: &[u8]) -> Result<(), Status> {
        touch();
        if data.len() > BLOCK || !data.len().is_multiple_of(4) {
            return Err(Status::ErrWrite);
        }
        // a whole number of words, padded with the erased value (never a leftover of the last block)
        self.buf.as_mut().fill(0xFF);
        self.buf.as_mut()[..data.len()].copy_from_slice(data);
        let n = data.len();
        self.updater
            .write_firmware(self.offset, &self.buf.as_ref()[..n])
            .map_err(|e| flash_status(&e))?;
        self.offset += n;
        Ok(())
    }

    fn finish(&mut self) -> Result<(), Status> {
        touch();
        let total = self.offset;
        if total < SIG_LEN + 4 || total - SIG_LEN > MAX_IMAGE as usize {
            return Err(Status::ErrNotDone);
        }
        let len = (total - SIG_LEN) as u32;
        let mut sig = [0u8; SIG_LEN];
        self.updater
            .read_dfu(len, &mut sig)
            .map_err(|e| flash_status(&e))?;
        let mut head = [0u8; SCAN_LEN + META_LEN];
        let n = (len as usize).min(head.len());
        self.updater
            .read_dfu(0, &mut head[..n])
            .map_err(|e| flash_status(&e))?;
        let meta = ImageMeta::find(&head[..n]).ok_or(Status::ErrFile)?;
        match meta.accept(current(), Kind::Dongle) {
            Ok(()) => {}
            Err(Reject::NoMeta | Reject::WrongKind) => return Err(Status::ErrTarget),
            Err(Reject::Rollback) => return Err(Status::ErrFile),
        }
        // the signature, then the swap request: the one write that commits
        self.updater
            .verify_and_mark_updated(&UPDATE_PUBKEY, &sig, len)
            .map_err(|e| flash_status(&e))
    }

    fn system_reset(&mut self) {
        cortex_m::peripheral::SCB::sys_reset();
    }
}

#[cortex_m_rt::entry]
fn main() -> ! {
    static FLASH: StaticCell<boot::Flash> = StaticCell::new();
    let flash: &'static boot::Flash = FLASH.init(boot::flash());
    let state = boot::prepare(flash).unwrap_or(State::Boot);
    if state != State::DfuDetach && boot::active_valid() {
        boot::jump();
    }
    static EXECUTOR: StaticCell<Executor> = StaticCell::new();
    EXECUTOR
        .init(Executor::new())
        .run(|spawner| spawner.spawn(dfu_task(flash).unwrap()));
}

#[embassy_executor::task]
async fn dfu_task(flash: &'static boot::Flash) -> ! {
    let mut config = embassy_nrf::config::Config::default();
    // the dongle's board (v3): the module's 32 MHz crystal for USB, no 32.768 kHz crystal, LDO regulators
    config.hfclk_source = HfclkSource::ExternalXtal;
    config.lfclk_source = LfclkSource::InternalRC;
    config.dcdc.reg0 = false;
    config.dcdc.reg1 = false;
    let p = embassy_nrf::init(config);
    touch();

    static ALIGNED: StaticCell<AlignedBuffer<4>> = StaticCell::new();
    let updater = BlockingFirmwareUpdater::new(
        FirmwareUpdaterConfig::from_linkerfile_blocking(flash, flash),
        &mut ALIGNED.init(AlignedBuffer([0; 4])).0,
    );
    static STATE: StaticCell<DfuState<Handler>> = StaticCell::new();
    let state = STATE.init(DfuState::new(
        Handler {
            updater,
            offset: 0,
            buf: AlignedBuffer([0; BLOCK]),
        },
        DfuAttributes::CAN_DOWNLOAD | DfuAttributes::WILL_DETACH,
    ));

    let driver = usb::Driver::new(p.USBD, Irqs, HardwareVbusDetect::new(Irqs));
    let mut config = embassy_usb::Config::new(usb_ids::VID, PID_RECEIVER_DFU);
    config.manufacturer = Some(usb_ids::MANUFACTURER);
    config.product = Some("lykboard receiver DFU");
    config.serial_number = Some(VERSION);
    config.max_power = 100;
    config.device_class = 0;
    config.device_sub_class = 0;
    config.device_protocol = 0;
    static CONFIG_DESC: StaticCell<[u8; 128]> = StaticCell::new();
    static BOS_DESC: StaticCell<[u8; 32]> = StaticCell::new();
    static MSOS_DESC: StaticCell<[u8; 0]> = StaticCell::new();
    static CONTROL_BUF: StaticCell<[u8; 64]> = StaticCell::new();
    let mut builder = Builder::new(
        driver,
        config,
        CONFIG_DESC.init([0; 128]),
        BOS_DESC.init([0; 32]),
        MSOS_DESC.init([]),
        CONTROL_BUF.init([0; 64]),
    );
    dfu_mode::usb_dfu(&mut builder, state, BLOCK, |_| {});
    let mut usb = builder.build();

    let idle = async {
        loop {
            Timer::after_secs(1).await;
            let quiet = Instant::now().as_secs() - u64::from(ACTIVITY.load(Ordering::Relaxed));
            if quiet >= IDLE_RESET_S {
                return;
            }
        }
    };
    select(usb.run(), idle).await;
    // nobody came: forget the request and start the app (the swap state is untouched: a staged update stays staged)
    let mut aligned = AlignedBuffer([0u8; 4]);
    let mut updater = BlockingFirmwareUpdater::new(
        FirmwareUpdaterConfig::from_linkerfile_blocking(flash, flash),
        &mut aligned.0,
    );
    let _ = updater.mark_booted();
    cortex_m::peripheral::SCB::sys_reset()
}
