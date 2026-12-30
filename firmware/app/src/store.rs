//! Flash storage: the settings store in sectors 2 and 3 (`steno_common::store`: calibration, profiles and keymaps
//! in one image, two copies, the newest valid one wins).
//!
//! The DFU bootloader never writes these sectors, so reflashing the app keeps them. A save erases one 16 KB sector
//! (a few hundred ms; the CPU stalls, single-bank F7, code runs from the same flash) and programs about 12.7 KB; it
//! happens only on `CalSave`, `CalReset`, `SaveProfile` and the recovery combo. Reads go straight through the
//! memory-mapped flash (the data cache is off, so a page just written reads back from flash).

use embassy_stm32::flash::{Blocking, Flash};
use steno_common::flash_layout::{FLASH_BASE, STORE_A, STORE_B};
use steno_common::store::{self, Board, FlashFault, IMAGE_BYTES, Image, SaveError, Saved};

pub struct Store {
    flash: Flash<'static, Blocking>,
    /// The newest image's board bytes and settings fingerprint, worked out once per image (`summary`): finding the
    /// newest image checks the CRC of every stored one and the fingerprint hashes its pages, about 35 KB read from
    /// uncached flash byte by byte, 2.4 ms in one poll of the vendor task (measured, `lykboard-calib diag` tasks
    /// line) at every fingerprint request. `None`: the flash was written since.
    summary: core::cell::Cell<Option<(Board, steno_protocol::dict::Fingerprint)>>,
}

const SECTORS: [(u32, u32); 2] = [
    (STORE_A.start, STORE_A.size()),
    (STORE_B.start, STORE_B.size()),
];

impl store::Flash for Store {
    fn sector(&self, i: usize) -> &[u8] {
        let (start, size) = SECTORS[i];
        // SAFETY: on-chip flash, always mapped and readable; only this struct writes these sectors, through
        // `&mut self`, so no write happens while the returned slice is borrowed.
        unsafe { core::slice::from_raw_parts(start as *const u8, size as usize) }
    }

    fn erase(&mut self, i: usize) -> Result<(), FlashFault> {
        let (start, size) = SECTORS[i];
        let o = start - FLASH_BASE;
        // The CPU stalls through the erase: give the watchdog its whole period for it
        lykboard_board::watchdog::pet();
        // the scan that comes after it is late by the erase, which the scan timing counts apart (`diag::ERASES`)
        crate::diag::ERASES.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        self.summary.set(None);
        self.flash
            .blocking_erase(o, o + size)
            .map_err(|_| FlashFault)
    }

    fn program(&mut self, i: usize, offset: usize, data: &[u8]) -> Result<(), FlashFault> {
        let o = SECTORS[i].0 - FLASH_BASE + offset as u32;
        self.summary.set(None);
        self.flash.blocking_write(o, data).map_err(|_| FlashFault)
    }
}

/// Copies of the stored pages (each all 0xFF when there is no image), so the flash is free to be rewritten.
pub struct Pages {
    pub cal: [u8; store::CAL_LEN],
    pub profiles: [u8; store::PROFILE_LEN],
    pub keymaps: [u8; store::KEYMAP_LEN],
    /// The LED settings page (all 0xFF when there is none).
    pub leds: [u8; store::LED_LEN],
    /// The knob settings page (all 0xFF when there is none).
    pub knobs: [u8; store::KNOB_LEN],
}

impl Pages {
    pub const fn empty() -> Self {
        Self {
            cal: [0xFF; store::CAL_LEN],
            profiles: [0xFF; store::PROFILE_LEN],
            keymaps: [0xFF; store::KEYMAP_LEN],
            leds: [0xFF; store::LED_LEN],
            knobs: [0xFF; store::KNOB_LEN],
        }
    }
}

/// The pages read at boot: 12.7 KB in SRAM (section `.sram`, memory.x), not in the DTCM, which keeps the hot state.
#[unsafe(link_section = ".sram")]
static mut BOOT_PAGES: core::mem::MaybeUninit<Pages> = core::mem::MaybeUninit::uninit();

/// [`BOOT_PAGES`], all 0xFF. Call once (from `main`, at boot).
#[allow(unsafe_code)]
pub fn boot_pages() -> &'static mut Pages {
    // SAFETY: called once, so this is the only reference; nothing else names BOOT_PAGES. `.sram` is not initialised
    // by the loader, hence the write before the reference is made.
    unsafe {
        let p = core::ptr::addr_of_mut!(BOOT_PAGES);
        p.write(core::mem::MaybeUninit::new(Pages::empty()));
        (*p).assume_init_mut()
    }
}

fn copy(dst: &mut [u8], src: &[u8]) {
    dst.fill(0xFF);
    let n = dst.len().min(src.len());
    dst[..n].copy_from_slice(&src[..n]);
}

impl Store {
    pub const fn new(flash: Flash<'static, Blocking>) -> Self {
        Self {
            flash,
            summary: core::cell::Cell::new(None),
        }
    }

    /// The newest image's board bytes and fingerprint: read from the flash at boot and after a write (`main` and the
    /// saves call [`Self::refresh`], so no request pays for it), from the copy otherwise.
    fn summary(&self) -> (Board, steno_protocol::dict::Fingerprint) {
        if let Some(s) = self.summary.get() {
            return s;
        }
        let s = self.newest().map_or_else(Default::default, |img| {
            (
                img.board,
                steno_protocol::dict::Fingerprint {
                    crc: store::settings_fingerprint(&img),
                    image_seq: img.seq,
                    stored: true,
                },
            )
        });
        self.summary.set(Some(s));
        s
    }

    /// Works out [`Self::summary`] now if the flash was written since: at boot, and at the end of a save (which has
    /// just stalled everything for an erase anyway).
    pub fn refresh(&self) {
        let _ = self.summary();
    }

    fn newest(&self) -> Option<Image<'_>> {
        store::load(self)
    }

    /// The stored pages (copies).
    pub fn read(&self, out: &mut Pages) {
        *out = Pages::empty();
        if let Some(img) = self.newest() {
            copy(&mut out.cal, img.cal);
            copy(&mut out.profiles, img.profiles);
            copy(&mut out.keymaps, img.keymaps);
            copy(&mut out.leds, img.leds);
            copy(&mut out.knobs, img.knobs);
        }
    }

    /// The stored settings' fingerprint for keymux's settings sync (tag-team 0x8D, `docs/board-sync.md`).
    pub fn fingerprint(&self) -> steno_protocol::dict::Fingerprint {
        self.summary().1
    }

    /// The stored board bytes (0 each when never set).
    pub fn board(&self) -> Board {
        self.summary().0
    }

    /// The stored board setting (the Unicode input mode; 0 when never set).
    pub fn setting(&self) -> u8 {
        self.board().setting
    }

    /// The stored board flags (`store::flag::*`; 0 when never set).
    #[cfg(feature = "wireless")]
    pub fn flags(&self) -> u8 {
        self.board().flags
    }

    fn save_board(&mut self, board: Board) -> Result<Saved, SaveError> {
        let mut p = Pages::empty();
        self.read(&mut p);
        let mut buf = [0u8; IMAGE_BYTES];
        let r = store::save_with(self, &p.cal, &p.profiles, &p.keymaps, board, &mut buf);
        self.refresh();
        r
    }

    /// Writes the stored pages again with this board setting (the flags kept).
    pub fn save_setting(&mut self, setting: u8) -> Result<Saved, SaveError> {
        self.save_board(Board {
            setting,
            ..self.board()
        })
    }

    /// Writes the stored pages again with these board flags (the setting kept).
    #[cfg(feature = "wireless")]
    pub fn save_flags(&mut self, flags: u8) -> Result<Saved, SaveError> {
        self.save_board(Board {
            flags,
            ..self.board()
        })
    }

    /// Writes a new image with these pages (the old one stays until it is verified).
    pub fn save(&mut self, p: &Pages) -> Result<Saved, SaveError> {
        let mut buf = [0u8; IMAGE_BYTES];
        let board = self.board();
        // an all-0xFF LED page means "none": the image then carries no LED page
        let leds: &[u8] = if p.leds.iter().all(|&b| b == 0xFF) {
            &[]
        } else {
            &p.leds
        };
        let knobs: &[u8] = if p.knobs.iter().all(|&b| b == 0xFF) {
            &[]
        } else {
            &p.knobs
        };
        let r = store::save_full(
            self,
            &p.cal,
            &p.profiles,
            &p.keymaps,
            board,
            (leds, knobs),
            &mut buf,
        );
        self.refresh();
        r
    }
}
