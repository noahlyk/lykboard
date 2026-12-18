//! What the apps share with the bootloader (`lykboard-nrf-boot`): the image header, confirming a good boot, asking for
//! DFU, and (keyboard) the staging partition as an `update::Target`.

use embassy_boot::{AlignedBuffer, BlockingFirmwareState, FirmwareState, FirmwareUpdaterError};
use embedded_storage::nor_flash::{ErrorType, NorFlash, ReadNorFlash};
use embedded_storage_async::nor_flash::{
    NorFlash as AsyncNorFlash, ReadNorFlash as AsyncReadNorFlash,
};
use radio_link::layout::{STATE_LEN, STATE_START};

pub use radio_link;

/// `.lykmeta` is placed by `radio-fw/meta.x` right behind the vector table.
#[repr(align(4))]
pub struct Aligned(pub [u8; radio_link::image::META_LEN]);

/// Puts the signed-image header (`radio_link::image::ImageMeta`: release counter and device kind) into the firmware.
#[macro_export]
macro_rules! image_meta {
    ($kind:expr) => {
        #[used]
        #[unsafe(link_section = ".lykmeta")]
        static LYKBOARD_IMAGE_META: $crate::boot::Aligned = $crate::boot::Aligned(
            $crate::boot::radio_link::image::ImageMeta {
                version: $crate::boot::radio_link::image::RELEASE,
                kind: $kind,
            }
            .encode(),
        );
    };
}

/// A window of a flash (offsets are relative to `start`).
pub struct Region<'a, F> {
    flash: &'a mut F,
    start: u32,
    len: u32,
}

impl<'a, F> Region<'a, F> {
    pub const fn new(flash: &'a mut F, start: u32, len: u32) -> Self {
        Self { flash, start, len }
    }

    /// The bootloader's state partition.
    pub const fn state(flash: &'a mut F) -> Self {
        Self::new(flash, STATE_START, STATE_LEN)
    }
}

impl<F: ErrorType> ErrorType for Region<'_, F> {
    type Error = F::Error;
}

impl<F: ReadNorFlash> ReadNorFlash for Region<'_, F> {
    const READ_SIZE: usize = F::READ_SIZE;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Self::Error> {
        self.flash.read(self.start + offset, bytes)
    }

    fn capacity(&self) -> usize {
        self.len as usize
    }
}

impl<F: NorFlash> NorFlash for Region<'_, F> {
    const WRITE_SIZE: usize = F::WRITE_SIZE;
    const ERASE_SIZE: usize = F::ERASE_SIZE;

    fn erase(&mut self, from: u32, to: u32) -> Result<(), Self::Error> {
        self.flash.erase(self.start + from, self.start + to)
    }

    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Self::Error> {
        self.flash.write(self.start + offset, bytes)
    }
}

impl<F: AsyncReadNorFlash> AsyncReadNorFlash for Region<'_, F> {
    const READ_SIZE: usize = F::READ_SIZE;

    async fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Self::Error> {
        self.flash.read(self.start + offset, bytes).await
    }

    fn capacity(&self) -> usize {
        self.len as usize
    }
}

impl<F: AsyncNorFlash> AsyncNorFlash for Region<'_, F> {
    const WRITE_SIZE: usize = F::WRITE_SIZE;
    const ERASE_SIZE: usize = F::ERASE_SIZE;

    async fn erase(&mut self, from: u32, to: u32) -> Result<(), Self::Error> {
        self.flash.erase(self.start + from, self.start + to).await
    }

    async fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Self::Error> {
        self.flash.write(self.start + offset, bytes).await
    }
}

/// The new image runs well: stop the bootloader from swapping back at the next reset (the trial boot).
pub fn mark_booted<F: NorFlash>(flash: &mut F) -> Result<(), FirmwareUpdaterError> {
    let mut aligned = AlignedBuffer([0; 4]);
    BlockingFirmwareState::new(Region::state(flash), &mut aligned.0).mark_booted()
}

/// [`mark_booted`] through an async flash (the keyboard's BLE mode writes through MPSL's flash API).
pub async fn mark_booted_async<F: AsyncNorFlash>(
    flash: &mut F,
) -> Result<(), FirmwareUpdaterError> {
    let mut aligned = AlignedBuffer([0; 4]);
    FirmwareState::new(Region::state(flash), &mut aligned.0)
        .mark_booted()
        .await
}

/// The next reset starts the dongle bootloader's USB DFU mode.
pub fn mark_dfu<F: NorFlash>(flash: &mut F) -> Result<(), FirmwareUpdaterError> {
    let mut aligned = AlignedBuffer([0; 4]);
    BlockingFirmwareState::new(Region::state(flash), &mut aligned.0).mark_dfu()
}

#[cfg(feature = "verify")]
pub use target::FlashTarget;

#[cfg(feature = "verify")]
mod target {
    use core::cell::RefCell;
    use embassy_boot::{BlockingFirmwareUpdater, FirmwareUpdaterConfig, FirmwareUpdaterError};
    use embassy_embedded_hal::flash::partition::BlockingPartition;
    use embassy_sync::blocking_mutex::Mutex;
    use embassy_sync::blocking_mutex::raw::RawMutex;
    use embedded_storage::nor_flash::{NorFlash, ReadNorFlash};
    use radio_link::image::{SIG_LEN, UPDATE_PUBKEY};
    use radio_link::layout::{DFU_LEN, DFU_START, PAGE, STATE_LEN, STATE_START};
    use radio_link::update::{ActivateError, Fault, Target};

    type Part<'a, M, F> = BlockingPartition<'a, M, F>;

    /// The staging partition and the swap request, over one shared flash.
    pub struct FlashTarget<'a, M: RawMutex, F: NorFlash> {
        dfu: Part<'a, M, F>,
        updater: BlockingFirmwareUpdater<'a, Part<'a, M, F>, Part<'a, M, F>>,
    }

    impl<'a, M: RawMutex, F: NorFlash> FlashTarget<'a, M, F> {
        /// `aligned`: scratch for the state partition (at least the flash's write size, aligned).
        pub fn new(flash: &'a Mutex<M, RefCell<F>>, aligned: &'a mut [u8]) -> Self {
            Self {
                dfu: BlockingPartition::new(flash, DFU_START, DFU_LEN),
                updater: BlockingFirmwareUpdater::new(
                    FirmwareUpdaterConfig {
                        dfu: BlockingPartition::new(flash, DFU_START, DFU_LEN),
                        state: BlockingPartition::new(flash, STATE_START, STATE_LEN),
                    },
                    aligned,
                ),
            }
        }
    }

    impl<M: RawMutex, F: NorFlash> Target for FlashTarget<'_, M, F> {
        fn erase(&mut self, len: u32) -> Result<(), Fault> {
            self.dfu
                .erase(0, len.next_multiple_of(PAGE))
                .map_err(|_| Fault)
        }

        fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), Fault> {
            self.dfu.write(offset, data).map_err(|_| Fault)
        }

        fn read(&mut self, offset: u32, out: &mut [u8]) -> Result<(), Fault> {
            self.dfu.read(offset, out).map_err(|_| Fault)
        }

        fn activate(&mut self, len: u32, sig: &[u8; SIG_LEN]) -> Result<(), ActivateError> {
            match self
                .updater
                .verify_and_mark_updated(&UPDATE_PUBKEY, sig, len)
            {
                Ok(()) => Ok(()),
                Err(FirmwareUpdaterError::Signature(_)) => Err(ActivateError::BadSignature),
                Err(_) => Err(ActivateError::Fault),
            }
        }
    }
}
