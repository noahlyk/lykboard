//! Programming an nRF52840 over SWD (`no_std`, host-tested against `radio-sim`'s model of the chip).
//!
//! Layers: `swd` (the wire and the DP/AP registers) -> this (CTRL-AP, FICR, NVMC, reset) -> `swd_service` (the F723's
//! vendor-command front end). Register addresses are from the nRF52840 Product Specification (FICR, NVMC, CTRL-AP,
//! "Access port protection") and the Arm v7-M AIRCR; the unlock order is the one probe-rs uses
//! (`vendor/nordicsemi/sequences/nrf52.rs`): reset pulse, ERASEALL, poll, reset pulse, check the protection status.
//! **Never run on a chip.**
//!
//! Every wait is bounded. `NrfConfig` holds the bounds.

use core::fmt;

use crate::swd::{Swd, SwdError, SwdPort};

/// DPIDR of the nRF52840's SW-DP (Arm, Cortex-M4 DP, version 1).
pub const DPIDR: u32 = 0x2BA0_1477;
/// AP 1.
pub const CTRL_AP: u8 = 1;
pub const CTRL_AP_IDR: u32 = 0x0288_0000;
/// CTRL-AP registers.
pub mod ctrl {
    pub const RESET: u8 = 0x00;
    pub const ERASEALL: u8 = 0x04;
    /// 1 while the erase runs.
    pub const ERASEALLSTATUS: u8 = 0x08;
    /// Bit 0 set: the debug access is open. Clear: protected.
    pub const APPROTECTSTATUS: u8 = 0x0C;
}

pub mod addr {
    pub const FLASH_BASE: u32 = 0x0000_0000;
    pub const FICR_PART: u32 = 0x1000_0100;
    pub const FICR_VARIANT: u32 = 0x1000_0104;
    pub const FICR_RAM_KB: u32 = 0x1000_010C;
    pub const FICR_FLASH_KB: u32 = 0x1000_0110;
    pub const UICR_BASE: u32 = 0x1000_1000;
    /// One 4 KB page.
    pub const UICR_END: u32 = 0x1000_2000;
    pub const UICR_PSELRESET0: u32 = 0x1000_1200;
    pub const UICR_PSELRESET1: u32 = 0x1000_1204;
    /// `UICR.APPROTECT`: from build code F on, the improved access port protection (see `needs_hw_disable`).
    pub const UICR_APPROTECT: u32 = 0x1000_1208;
    pub const NVMC: u32 = 0x4001_E000;
    pub const NVMC_READY: u32 = NVMC + 0x400;
    pub const NVMC_CONFIG: u32 = NVMC + 0x504;
    pub const NVMC_ERASEPAGE: u32 = NVMC + 0x508;
    pub const NVMC_ERASEUICR: u32 = NVMC + 0x514;
    /// Application Interrupt and Reset Control Register.
    pub const AIRCR: u32 = 0xE000_ED0C;
}

pub const PART_NRF52840: u32 = 0x0005_2840;
pub const AIRCR_SYSRESETREQ: u32 = 0x05FA_0004;
pub const NVMC_REN: u32 = 0;
pub const NVMC_WEN: u32 = 1;
pub const NVMC_EEN: u32 = 2;
pub const PAGE_SIZE: u32 = 4096;
/// `UICR.APPROTECT` = HwDisabled.
pub const APPROTECT_HW_DISABLED: u32 = 0x0000_005A;
/// The first nRF52840 build code with the improved access port protection (embassy-nrf's `APPROTECT_MIN_BUILD_CODE`).
pub const APPROTECT_MIN_BUILD: u8 = b'F';

/// Whether this chip needs `UICR.APPROTECT` = HwDisabled to stay open after a reset.
///
/// From FICR `INFO.VARIANT` (ASCII "AAF0": the third letter is the build code). Without the word the access port is closed again by every reset, and the app writes
/// the word itself on its first boot (embassy-nrf `init`) and then resets once more.
pub const fn needs_hw_disable(variant: u32) -> bool {
    (variant >> 8) as u8 >= APPROTECT_MIN_BUILD
}

/// The value of `UICR.PSELRESET[n]` that makes P0.18 the reset pin: pin 18, port 0, connected (bit 31 clear).
pub const PSELRESET_P0_18: u32 = 18;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NrfError {
    Swd(SwdError),
    /// The DP is not an nRF52's.
    NotNrf(u32),
    /// AP 1 does not answer with the CTRL-AP's ID.
    NoCtrlAp(u32),
    /// APPROTECT is on: only `erase_all` works.
    Locked,
    /// Still protected after ERASEALL (nothing else to try from here).
    StillLocked,
    /// FICR says this is another chip.
    WrongPart(u32),
    /// FICR flash size is not 1024 KB.
    FlashSize(u32),
    /// NVMC READY did not come.
    NvmcTimeout,
    /// ERASEALL did not finish in time.
    EraseTimeout,
    /// The words that were read back differ from the image.
    Verify {
        addr: u32,
        want: u32,
        got: u32,
    },
    /// A word cannot become the wanted value without an erase (it has a 0 where the image has a 1).
    NeedsErase {
        addr: u32,
    },
    /// Address or length not word aligned, or outside flash and UICR.
    Range,
}

impl From<SwdError> for NrfError {
    fn from(e: SwdError) -> Self {
        Self::Swd(e)
    }
}

impl fmt::Display for NrfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Swd(e) => write!(f, "{e}"),
            Self::NotNrf(id) => write!(
                f,
                "debug port ID {id:#010x}: not an nRF52840 (expected {DPIDR:#010x})"
            ),
            Self::NoCtrlAp(id) => write!(
                f,
                "AP 1 ID {id:#010x}: no nRF CTRL-AP (expected {CTRL_AP_IDR:#010x})"
            ),
            Self::Locked => f.write_str("the chip is locked (APPROTECT): run swd-recover"),
            Self::StillLocked => f.write_str("still locked after the full erase"),
            Self::WrongPart(p) => write!(f, "FICR part {p:#x}: not an nRF52840"),
            Self::FlashSize(k) => write!(f, "FICR flash size {k} KB, expected 1024"),
            Self::NvmcTimeout => f.write_str("the flash controller never became ready"),
            Self::EraseTimeout => f.write_str("the full erase did not finish"),
            Self::Verify { addr, want, got } => {
                write!(
                    f,
                    "verify failed at {addr:#010x}: wrote {want:#010x}, read {got:#010x}"
                )
            }
            Self::NeedsErase { addr } => write!(f, "word at {addr:#010x} needs an erase first"),
            Self::Range => f.write_str("address out of range or not word aligned"),
        }
    }
}

/// Whether the debug access port to memory is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lock {
    Open,
    Locked,
}

/// What `probe` found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    pub dpidr: u32,
    pub ctrl_ap_idr: u32,
    pub lock: Lock,
    /// FICR, `None` while locked.
    pub part: Option<u32>,
    pub variant: Option<u32>,
    pub ram_kb: Option<u32>,
    pub flash_kb: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NrfConfig {
    /// NVMC.READY is polled after this many words written.
    pub ready_every_words: u16,
    /// Polls of NVMC.READY (500 us apart) for a page erase.
    pub nvmc_polls: u32,
    /// Polls of ERASEALLSTATUS (`erase_poll_us` apart).
    pub erase_polls: u32,
    pub erase_poll_us: u32,
    /// Attempts at one block of words.
    pub block_tries: u8,
    /// Words read per verify block.
    pub verify_words: u16,
    /// Keep NVMC.CONFIG at WEN between blocks (the caller ends it with `write_disable`): saves about a third of the
    /// transactions of a write. The chip's own reset puts it back to read-only.
    pub hold_wen: bool,
}

impl Default for NrfConfig {
    fn default() -> Self {
        Self {
            ready_every_words: 16,
            nvmc_polls: 600,
            erase_polls: 1500,
            erase_poll_us: 2000,
            block_tries: 3,
            verify_words: 64,
            hold_wen: true,
        }
    }
}

/// The programmer. Borrows an `Swd`.
pub struct Nrf<'a, 'p, P: SwdPort> {
    pub swd: &'a mut Swd<'p, P>,
    pub cfg: NrfConfig,
    /// NVMC.CONFIG is believed to be WEN (see `NrfConfig::hold_wen`); the caller keeps this between calls.
    pub wen: bool,
}

/// `[a, a + len)` ends at or below `limit` (no wrap).
const fn ends_by(a: u32, len: u32, limit: u32) -> bool {
    match a.checked_add(len) {
        Some(e) => e <= limit,
        None => false,
    }
}

const fn in_flash(a: u32, len: u32) -> bool {
    ends_by(a, len, 0x0010_0000)
}

const fn in_uicr(a: u32, len: u32) -> bool {
    a >= addr::UICR_BASE && ends_by(a, len, addr::UICR_END)
}

/// Flash or UICR: where the programmer writes.
pub const fn writable(a: u32, len: u32) -> bool {
    in_flash(a, len) || in_uicr(a, len)
}

/// Flash, FICR or UICR: where the service reads.
pub const fn readable(a: u32, len: u32) -> bool {
    writable(a, len) || (a >= 0x1000_0000 && ends_by(a, len, addr::UICR_BASE))
}

fn words_of(bytes: &[u8]) -> impl Iterator<Item = u32> + '_ {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
}

impl<'a, 'p, P: SwdPort> Nrf<'a, 'p, P> {
    pub const fn new(swd: &'a mut Swd<'p, P>, cfg: NrfConfig) -> Self {
        Self {
            swd,
            cfg,
            wen: false,
        }
    }

    /// Back to read-only flash (NVMC.CONFIG = REN).
    pub fn write_disable(&mut self) -> Result<(), NrfError> {
        self.nvmc_config(NVMC_REN)?;
        self.wen = false;
        Ok(())
    }

    /// Runs `f`, again after a line error (the link reconnects by itself), at most `block_tries` times. Errors that
    /// say something about the chip (locked, wrong part, ...) are not repeated.
    fn attempt<T>(
        &mut self,
        mut f: impl FnMut(&mut Self) -> Result<T, NrfError>,
    ) -> Result<T, NrfError> {
        let mut r = f(self);
        for _ in 1..self.cfg.block_tries.max(1) {
            if !matches!(r, Err(NrfError::Swd(_))) {
                break;
            }
            r = f(self);
        }
        r
    }

    // ---- connect and look ----

    fn ctrl_ap_idr(&mut self) -> Result<u32, NrfError> {
        let id = self.swd.ap_read(CTRL_AP, crate::swd::ap::IDR)?;
        if id != CTRL_AP_IDR {
            return Err(NrfError::NoCtrlAp(id));
        }
        Ok(id)
    }

    /// Connects (if the link is not up), checks the DP and the CTRL-AP, reads the lock state and, if open, the FICR.
    pub fn probe(&mut self) -> Result<Info, NrfError> {
        self.attempt(|n| {
            let dpidr = n.swd.connect()?;
            if dpidr != DPIDR {
                return Err(NrfError::NotNrf(dpidr));
            }
            n.lock_and_ficr(dpidr)
        })
    }

    fn lock_and_ficr(&mut self, dpidr: u32) -> Result<Info, NrfError> {
        let ctrl_ap_idr = self.ctrl_ap_idr()?;
        let open = self.swd.ap_read(CTRL_AP, ctrl::APPROTECTSTATUS)? & 1 == 1;
        if !open {
            return Ok(Info {
                dpidr,
                ctrl_ap_idr,
                lock: Lock::Locked,
                part: None,
                variant: None,
                ram_kb: None,
                flash_kb: None,
            });
        }
        let part = self.swd.mem_read_word(addr::FICR_PART)?;
        let variant = self.swd.mem_read_word(addr::FICR_VARIANT)?;
        let ram_kb = self.swd.mem_read_word(addr::FICR_RAM_KB)?;
        let flash_kb = self.swd.mem_read_word(addr::FICR_FLASH_KB)?;
        Ok(Info {
            dpidr,
            ctrl_ap_idr,
            lock: Lock::Open,
            part: Some(part),
            variant: Some(variant),
            ram_kb: Some(ram_kb),
            flash_kb: Some(flash_kb),
        })
    }

    /// `probe`, then the checks that it is the chip this firmware is for (part, 1024 KB). Locked is an error.
    pub fn probe_open(&mut self) -> Result<Info, NrfError> {
        let info = self.probe()?;
        if info.lock == Lock::Locked {
            return Err(NrfError::Locked);
        }
        if info.part != Some(PART_NRF52840) {
            return Err(NrfError::WrongPart(info.part.unwrap_or(0)));
        }
        if info.flash_kb != Some(1024) {
            return Err(NrfError::FlashSize(info.flash_kb.unwrap_or(0)));
        }
        Ok(info)
    }

    // ---- ERASEALL through the CTRL-AP ----

    /// A reset pulse through the CTRL-AP. The debug port is connected from scratch afterwards (whether the reset
    /// takes the DP's power-up with it is not known).
    fn ctrl_reset(&mut self) -> Result<(), NrfError> {
        self.swd.ap_write(CTRL_AP, ctrl::RESET, 1)?;
        self.swd.ap_write(CTRL_AP, ctrl::RESET, 0)?;
        self.swd.invalidate();
        Ok(())
    }

    /// Pulses the CTRL-AP reset and starts the full erase (flash and UICR). Needs only the CTRL-AP, so it works on a
    /// locked chip.
    pub fn erase_all_start(&mut self) -> Result<(), NrfError> {
        self.attempt(|n| {
            let dpidr = n.swd.connect()?;
            if dpidr != DPIDR {
                return Err(NrfError::NotNrf(dpidr));
            }
            n.ctrl_ap_idr()?;
            n.ctrl_reset()?;
            n.swd.ap_write(CTRL_AP, ctrl::ERASEALL, 1)?;
            Ok(())
        })
    }

    /// True while the erase runs. One read, a few hundred microseconds.
    pub fn erase_all_busy(&mut self) -> Result<bool, NrfError> {
        self.attempt(|n| Ok(n.swd.ap_read(CTRL_AP, ctrl::ERASEALLSTATUS)? & 1 == 1))
    }

    /// After the erase: makes sure the chip is open and reads it again.
    ///
    /// Newer silicon (build code F and later) leaves the access port open after the erase until the next reset, and
    /// closes it again at that reset while `UICR.APPROTECT` is blank: so the port is looked at first and the chip is
    /// reset only if it is still closed (older silicon opens at the reset). Either way the chip stays unreset when
    /// it is open, and the caller writes `UICR.APPROTECT` before the next reset (`needs_hw_disable`).
    pub fn erase_all_finish(&mut self) -> Result<Info, NrfError> {
        let open_now =
            self.attempt(|n| Ok(n.swd.ap_read(CTRL_AP, ctrl::APPROTECTSTATUS)? & 1 == 1))?;
        if open_now {
            return self.attempt(|n| n.lock_and_ficr(DPIDR));
        }
        self.attempt(Self::ctrl_reset)?;
        let info = self.probe()?;
        if info.lock == Lock::Locked {
            return Err(NrfError::StillLocked);
        }
        Ok(info)
    }

    /// The whole full erase, polling for at most `erase_polls` * `erase_poll_us`.
    pub fn erase_all(&mut self) -> Result<Info, NrfError> {
        self.erase_all_start()?;
        let mut polls = 0;
        while self.erase_all_busy()? {
            polls += 1;
            if polls > self.cfg.erase_polls {
                return Err(NrfError::EraseTimeout);
            }
            self.swd.port().delay_us(self.cfg.erase_poll_us);
        }
        self.erase_all_finish()
    }

    // ---- NVMC ----

    fn nvmc_config(&mut self, v: u32) -> Result<(), NrfError> {
        self.swd.mem_write_word(addr::NVMC_CONFIG, v)?;
        Ok(())
    }

    fn nvmc_ready(&mut self) -> Result<bool, NrfError> {
        Ok(self.swd.mem_read_word(addr::NVMC_READY)? & 1 == 1)
    }

    /// Polls READY: the first `QUICK_POLLS` at once (a word write takes 41 us, about one poll), then 500 us apart
    /// (a page erase takes 85 ms), `nvmc_polls` in all.
    fn nvmc_wait(&mut self) -> Result<(), NrfError> {
        const QUICK_POLLS: u32 = 8;
        for i in 0..self.cfg.nvmc_polls + QUICK_POLLS {
            if self.nvmc_ready()? {
                return Ok(());
            }
            if i >= QUICK_POLLS {
                self.swd.port().delay_us(500);
            }
        }
        Err(NrfError::NvmcTimeout)
    }

    /// Erases one page of flash (4 KB aligned) with NVMC.ERASEPAGE (about 85 ms).
    pub fn erase_page(&mut self, page: u32) -> Result<(), NrfError> {
        if !page.is_multiple_of(PAGE_SIZE) || !in_flash(page, PAGE_SIZE) {
            return Err(NrfError::Range);
        }
        self.nvmc_wait()?;
        self.nvmc_config(NVMC_EEN)?;
        let r = self
            .swd
            .mem_write_word(addr::NVMC_ERASEPAGE, page)
            .map_err(NrfError::from)
            .and_then(|()| self.nvmc_wait());
        let _ = self.nvmc_config(NVMC_REN);
        r
    }

    /// Erases the UICR page (NVMC.ERASEUICR).
    pub fn erase_uicr(&mut self) -> Result<(), NrfError> {
        self.nvmc_wait()?;
        self.nvmc_config(NVMC_EEN)?;
        let r = self
            .swd
            .mem_write_word(addr::NVMC_ERASEUICR, 1)
            .map_err(NrfError::from)
            .and_then(|()| self.nvmc_wait());
        let _ = self.nvmc_config(NVMC_REN);
        r
    }

    /// One try at a block: write enable (unless held), the words (all-ones words skipped when `blank`), READY polls,
    /// write disable (unless held).
    fn write_block_once(&mut self, a: u32, words: &[u32], blank: bool) -> Result<(), NrfError> {
        if !self.wen {
            self.nvmc_wait()?;
            self.nvmc_config(NVMC_WEN)?;
            self.wen = true;
        }
        let r = (|| -> Result<(), NrfError> {
            let mut since_ready = 0u16;
            let mut at = a;
            for &w in words {
                if !(blank && w == 0xFFFF_FFFF) {
                    self.swd.mem_write_word(at, w)?;
                    since_ready += 1;
                    if since_ready >= self.cfg.ready_every_words.max(1) {
                        since_ready = 0;
                        self.nvmc_wait()?;
                    }
                }
                at = at.wrapping_add(4);
            }
            self.nvmc_wait()?;
            self.swd.check_sticky()?;
            Ok(())
        })();
        if self.cfg.hold_wen {
            return r;
        }
        let off = self.write_disable();
        r.and(off)
    }

    /// Before a repeat: reads the block and keeps only the words that still differ. A word that no write can fix is
    /// an error (the chip allows two writes a word before an erase: a repeat must not write a word twice).
    fn pending(&mut self, a: u32, words: &[u32]) -> Result<Option<(u32, usize)>, NrfError> {
        let mut now = [0u32; 64];
        let now = &mut now[..words.len()];
        self.swd.mem_read(a, now)?;
        let mut first = None;
        let mut last = 0;
        for (i, (&want, &cur)) in words.iter().zip(now.iter()).enumerate() {
            let at = a + 4 * i as u32;
            if cur == want {
                continue;
            }
            if want & !cur != 0 {
                return Err(NrfError::NeedsErase { addr: at });
            }
            first.get_or_insert(i);
            last = i;
        }
        Ok(first.map(|f| (a + 4 * f as u32, last + 1 - f)))
    }

    /// Writes words at `a` (blocks of at most 64 words), retrying a block that fails: after a failure the block is
    /// read back and only the words that still differ are written again.
    pub fn write_words(&mut self, a: u32, words: &[u32], blank: bool) -> Result<(), NrfError> {
        if !a.is_multiple_of(4) || !writable(a, 4 * words.len() as u32) {
            return Err(NrfError::Range);
        }
        for (n, block) in words.chunks(64).enumerate() {
            let ba = a + 256 * n as u32;
            let mut last = None;
            let mut done = false;
            for attempt in 0..self.cfg.block_tries.max(1) {
                let (wa, wb) = if attempt == 0 {
                    (ba, block)
                } else {
                    match self.pending(ba, block) {
                        Ok(None) => {
                            done = true;
                            break;
                        }
                        Ok(Some((pa, count))) => {
                            let from = ((pa - ba) / 4) as usize;
                            (pa, &block[from..from + count])
                        }
                        Err(e @ NrfError::NeedsErase { .. }) => return Err(e),
                        Err(e) => {
                            last = Some(e);
                            continue;
                        }
                    }
                };
                match self.write_block_once(wa, wb, blank) {
                    Ok(()) => {
                        done = true;
                        break;
                    }
                    Err(e) => last = Some(e),
                }
            }
            if !done {
                return Err(last.unwrap_or(NrfError::NvmcTimeout));
            }
        }
        Ok(())
    }

    /// `write_words` for a byte image (length a multiple of 4).
    pub fn write(&mut self, a: u32, data: &[u8], blank: bool) -> Result<(), NrfError> {
        if !data.len().is_multiple_of(4) {
            return Err(NrfError::Range);
        }
        let mut buf = [0u32; 64];
        for (n, block) in data.chunks(256).enumerate() {
            let k = block.len() / 4;
            for (d, w) in buf.iter_mut().zip(words_of(block)) {
                *d = w;
            }
            self.write_words(a + 256 * n as u32, &buf[..k], blank)?;
        }
        Ok(())
    }

    /// Reads `out.len()` words, retrying a block once after a link error.
    pub fn read_words(&mut self, a: u32, out: &mut [u32]) -> Result<(), NrfError> {
        if !a.is_multiple_of(4) {
            return Err(NrfError::Range);
        }
        for (n, block) in out
            .chunks_mut(self.cfg.verify_words.max(1) as usize)
            .enumerate()
        {
            let ba = a + 4 * self.cfg.verify_words.max(1) as u32 * n as u32;
            let mut r = self.swd.mem_read(ba, block);
            for _ in 1..self.cfg.block_tries.max(1) {
                if r.is_ok() {
                    break;
                }
                r = self.swd.mem_read(ba, block);
            }
            r?;
        }
        Ok(())
    }

    /// Reads back `data` at `a` and compares every word.
    pub fn verify(&mut self, a: u32, data: &[u8]) -> Result<(), NrfError> {
        let mut buf = [0u32; 256];
        let step = (self.cfg.verify_words.max(1) as usize).min(buf.len());
        let mut at = a;
        for block in data.chunks(4 * step) {
            let k = block.len() / 4;
            self.read_words(at, &mut buf[..k])?;
            for (i, want) in words_of(block).enumerate() {
                if buf[i] != want {
                    return Err(NrfError::Verify {
                        addr: at + 4 * i as u32,
                        want,
                        got: buf[i],
                    });
                }
            }
            at += 4 * k as u32;
        }
        Ok(())
    }

    // ---- reset ----

    /// SYSRESETREQ through AIRCR: the core restarts (from the bootloader once it is flashed). The debug domain's power
    /// request is dropped afterwards (best effort) so that the module does not sit with its debug domain on.
    pub fn reset_run(&mut self) -> Result<(), NrfError> {
        self.swd.mem_write_word(addr::AIRCR, AIRCR_SYSRESETREQ)?;
        self.swd.flush_idle();
        // the DP may be gone with the reset: ignore errors
        let _ = self.swd.dp_write(crate::swd::dp::CTRL_STAT, 0);
        self.swd.flush_idle();
        // powered down on purpose: the next call connects again
        self.swd.invalidate();
        Ok(())
    }

    /// The CTRL-AP reset (a soft reset that works while the chip is protected).
    pub fn reset_via_ctrl_ap(&mut self) -> Result<(), NrfError> {
        self.attempt(Self::ctrl_reset)?;
        self.swd.flush_idle();
        Ok(())
    }

    /// nRESET low for `ms` milliseconds, then released. Does nothing on a chip whose `UICR.PSELRESET` is not set yet.
    pub fn pulse_nreset(&mut self, ms: u32) {
        self.swd.nreset(true);
        self.swd.port().delay_us(ms * 1000);
        self.swd.nreset(false);
    }
}
