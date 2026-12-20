//! A bit-banged ARM Debug Interface v5 SWD host (`no_std`, host-tested against `radio-sim`'s nRF52840 model).
//!
//! The F723 uses it to flash the radio module over the three nets it shares with J800: SWCLK (PD3), SWDIO (PD4) and
//! nRESET (PD7). Nothing here has run on a chip; the bit order and the timing are from the specification and from
//! what other SWD hosts do (sources in `firmware/docs/swd-flash.md`).
//!
//! # The wire, as implemented
//!
//! One clock cycle is `SWCLK` low for half a period, then high for half a period. The host changes `SWDIO` while the
//! clock is low and the target samples it on the rising edge. The target changes `SWDIO` after a rising edge, so the
//! host reads it at the end of the low phase, just before the next rising edge.
//!
//! ```text
//! line reset        >= 50 cycles SWDIO high, then >= 2 cycles low
//! JTAG -> SWD       line reset, 0xE79E sent LSB first (16 cycles), line reset, 4 cycles low, DPIDR read
//! request (8)       start 1, APnDP, RnW, A[2], A[3], parity(APnDP^RnW^A2^A3), stop 0, park 1   (LSB first)
//! write             request, TRN, ACK(3), TRN, data(32, LSB first), parity            = 46 cycles
//! read              request, TRN, ACK(3), data(32), parity, TRN                       = 46 cycles
//! ACK (LSB first)   OK = 0b001, WAIT = 0b010, FAULT = 0b100; no target reads 0b111
//! ```
//!
//! On WAIT or FAULT there is no data phase (the turnaround after the ACK is still clocked). A WAIT is retried a bounded
//! number of times. A FAULT clears the sticky flags with ABORT and fails the call. A bad parity on read data asks the
//! DP for the same data again with RESEND (DP register 0x8). Anything that leaves the line in an unknown state (no
//! ACK, an impossible ACK, a parity error on a write acknowledge) marks the link as lost: the next call starts with
//! a line reset, the switch sequence, a DPIDR read and the power-up handshake again.
//!
//! The host never leaves the pins driven: [`Swd`] parks them (`SwdPort::park`) when it is dropped, whatever the
//! outcome.

use core::fmt;

/// The three nets and the clock. One trait for both so that a target model can count time and edges.
pub trait SwdPort {
    // ---- pins ----
    /// Drive SWCLK. The port owns the pin from the first call until `park`.
    fn swclk(&mut self, high: bool);
    /// Drive SWDIO to this level (switches the pin to output).
    fn swdio_out(&mut self, high: bool);
    /// Stop driving SWDIO (input, no pull: the line belongs to the target for a turnaround).
    fn swdio_release(&mut self);
    /// The level on SWDIO.
    fn swdio_read(&mut self) -> bool;
    /// nRESET: `true` pulls the module's reset line low (open drain), `false` lets it go.
    fn nreset(&mut self, asserted: bool);
    // ---- clock ----
    /// SWCLK frequency in kHz (the port rounds to what its delay loop can do).
    fn set_clock_khz(&mut self, khz: u16);
    /// Half an SWCLK period.
    fn half_period(&mut self);
    /// A pause of this many microseconds (polls, erase waits).
    fn delay_us(&mut self, us: u32);
    // ---- ownership ----
    /// Back to the resting state: SWCLK and SWDIO high-impedance (analog, as `board::pins::park_unused` leaves
    /// them), nRESET released.
    fn park(&mut self);
}

/// Why a transfer or a sequence failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwdError {
    /// The line stayed high or low where the ACK should be: no target, no power, wrong wiring.
    NoTarget,
    /// An ACK that is none of OK, WAIT, FAULT (line noise).
    BadAck(u8),
    /// A parity error that RESEND did not cure.
    Parity,
    /// WAIT for longer than `wait_retries`; the transfer was aborted.
    WaitTimeout,
    /// FAULT; the sticky flags were cleared.
    Fault,
    /// The debug domain did not power up (`CDBGPWRUPACK` / `CSYSPWRUPACK` never came).
    PowerUp,
    /// A sticky error flag was set after a block (`CTRL/STAT` value).
    Sticky(u32),
}

impl fmt::Display for SwdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoTarget => f.write_str("no answer on SWDIO (no power, wrong wiring or no chip)"),
            Self::BadAck(a) => write!(f, "impossible acknowledge {a:#05b} (noise on the line)"),
            Self::Parity => f.write_str("parity errors on the line"),
            Self::WaitTimeout => f.write_str("the chip kept saying WAIT"),
            Self::Fault => f.write_str("the debug port answered FAULT"),
            Self::PowerUp => f.write_str("the debug domain did not power up"),
            Self::Sticky(v) => write!(f, "sticky error flags set (CTRL/STAT {v:#010x})"),
        }
    }
}

/// Tunables. The defaults are bounds, not measurements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwdConfig {
    /// Clock cycles with SWDIO low after every transaction.
    pub idle_cycles: u8,
    /// WAIT answers tolerated for one transfer.
    pub wait_retries: u32,
    /// Polls of CTRL/STAT for the power-up acknowledges (100 us apart).
    pub powerup_polls: u32,
    /// Attempts at the whole connect sequence.
    pub connect_tries: u8,
    /// RESEND reads after a parity error.
    pub resend_tries: u8,
}

impl Default for SwdConfig {
    fn default() -> Self {
        Self {
            idle_cycles: 4,
            wait_retries: 2000,
            powerup_polls: 200,
            connect_tries: 3,
            resend_tries: 3,
        }
    }
}

/// Counters, for the programming-time estimate and the tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// SWCLK cycles.
    pub clocks: u64,
    /// Transactions started (retries included).
    pub transactions: u64,
    pub waits: u32,
    pub faults: u32,
    pub parity: u32,
    pub reconnects: u32,
}

// ---- registers --------------------------------------------------------------------------------------------

/// DP register addresses (A[3:2] << 2). Read side / write side differ at 0x0 and 0x8.
pub mod dp {
    pub const DPIDR: u8 = 0x0;
    pub const ABORT: u8 = 0x0;
    pub const CTRL_STAT: u8 = 0x4;
    pub const SELECT: u8 = 0x8;
    pub const RESEND: u8 = 0x8;
    pub const RDBUFF: u8 = 0xC;
    /// CTRL/STAT bits.
    pub const CDBGPWRUPREQ: u32 = 1 << 28;
    pub const CDBGPWRUPACK: u32 = 1 << 29;
    pub const CSYSPWRUPREQ: u32 = 1 << 30;
    pub const CSYSPWRUPACK: u32 = 1 << 31;
    pub const STICKYORUN: u32 = 1 << 1;
    pub const STICKYERR: u32 = 1 << 5;
    pub const WDATAERR: u32 = 1 << 7;
    /// Bits that mean an earlier AP transaction failed.
    pub const STICKY: u32 = STICKYORUN | STICKYERR | WDATAERR;
    /// ABORT: DAPABORT | STKCMPCLR | STKERRCLR | WDERRCLR | ORUNERRCLR.
    pub const ABORT_ALL: u32 = 0x1F;
    pub const ABORT_CLEAR: u32 = 0x1E;
}

/// MEM-AP register offsets (bank = offset >> 4).
pub mod ap {
    pub const CSW: u8 = 0x00;
    pub const TAR: u8 = 0x04;
    pub const DRW: u8 = 0x0C;
    pub const IDR: u8 = 0xFC;
    /// 32-bit accesses, address auto-increment by one word, Prot 0x23 (privileged data, debug master), DeviceEn.
    pub const CSW_32_INC: u32 = 0x2300_0040 | 0x2 | (1 << 4);
    /// The address auto-increment is only guaranteed inside 1 KB (ADIv5 C2.2.2 "TAR" note): TAR is rewritten at
    /// every 1 KB boundary.
    pub const TAR_WRAP: u32 = 0x400;
}

/// The 8 request bits, LSB first on the wire.
pub const fn request_byte(apndp: bool, read: bool, addr: u8) -> u8 {
    let a2 = (addr >> 2) & 1;
    let a3 = (addr >> 3) & 1;
    let parity = (apndp as u8 ^ read as u8 ^ a2 ^ a3) & 1;
    1 | ((apndp as u8) << 1)
        | ((read as u8) << 2)
        | (a2 << 3)
        | (a3 << 4)
        | (parity << 5)
        | (1 << 7)
}

/// Even parity of a word, as the wire carries it.
pub const fn parity32(v: u32) -> bool {
    v.count_ones() & 1 == 1
}

/// Decodes a request byte: `(apndp, read, A[3:2] << 2)`. `None`: start, stop or park wrong, or bad parity.
pub const fn parse_request(b: u8) -> Option<(bool, bool, u8)> {
    if b & 1 != 1 || b & 0x40 != 0 || b & 0x80 == 0 {
        return None;
    }
    let apndp = b >> 1 & 1;
    let read = b >> 2 & 1;
    let a2 = b >> 3 & 1;
    let a3 = b >> 4 & 1;
    if (apndp ^ read ^ a2 ^ a3) != b >> 5 & 1 {
        return None;
    }
    Some((apndp == 1, read == 1, (a2 << 2) | (a3 << 3)))
}

pub const ACK_OK: u8 = 0b001;
pub const ACK_WAIT: u8 = 0b010;
pub const ACK_FAULT: u8 = 0b100;

/// What one try at a transaction came to.
enum Raw {
    Done(u32),
    Wait,
}

/// What the host believes about the target's registers, so that a session can span several calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwdState {
    select: Option<u32>,
    csw: Option<u32>,
    tar: Option<u32>,
    /// The line is in an unknown state: reconnect before the next transfer.
    lost: bool,
}

impl SwdState {
    /// Nothing known: the next transfer connects first.
    pub const fn lost() -> Self {
        Self {
            select: None,
            csw: None,
            tar: None,
            lost: true,
        }
    }
}

impl Default for SwdState {
    fn default() -> Self {
        Self::lost()
    }
}

/// The host. Holds the port for as long as it lives; unless told to keep the pins (`keep_pins`, for a session that
/// spans several calls) it parks them on drop.
pub struct Swd<'p, P: SwdPort> {
    port: &'p mut P,
    cfg: SwdConfig,
    select: Option<u32>,
    csw: Option<u32>,
    tar: Option<u32>,
    lost: bool,
    keep: bool,
    pub stats: Stats,
}

impl<'p, P: SwdPort> Swd<'p, P> {
    pub fn new(port: &'p mut P, cfg: SwdConfig) -> Self {
        let mut s = Self::resume(port, cfg, SwdState::default());
        s.keep = false;
        s
    }

    /// Continues a session: the pins are left as they are when this is dropped.
    pub fn resume(port: &'p mut P, cfg: SwdConfig, st: SwdState) -> Self {
        Self {
            port,
            cfg,
            select: st.select,
            csw: st.csw,
            tar: st.tar,
            lost: st.lost,
            keep: true,
            stats: Stats::default(),
        }
    }

    /// Parks the pins when dropped (the default of `new`).
    pub const fn park_on_drop(&mut self) {
        self.keep = false;
    }

    pub const fn state(&self) -> SwdState {
        SwdState {
            select: self.select,
            csw: self.csw,
            tar: self.tar,
            lost: self.lost,
        }
    }

    pub const fn port(&mut self) -> &mut P {
        self.port
    }

    pub const fn config(&self) -> SwdConfig {
        self.cfg
    }

    const fn forget(&mut self) {
        self.select = None;
        self.csw = None;
        self.tar = None;
    }

    // ---- cycles ----

    fn cycle_out(&mut self, high: bool) {
        self.port.swclk(false);
        self.port.swdio_out(high);
        self.port.half_period();
        self.port.swclk(true);
        self.port.half_period();
        self.stats.clocks += 1;
    }

    fn cycle_in(&mut self) -> bool {
        self.port.swclk(false);
        self.port.half_period();
        let b = self.port.swdio_read();
        self.port.swclk(true);
        self.port.half_period();
        self.stats.clocks += 1;
        b
    }

    /// A turnaround cycle: nobody drives.
    fn cycle_turn(&mut self) {
        self.port.swclk(false);
        self.port.swdio_release();
        self.port.half_period();
        self.port.swclk(true);
        self.port.half_period();
        self.stats.clocks += 1;
    }

    fn bits_out(&mut self, v: u64, n: u32) {
        for i in 0..n {
            self.cycle_out(v >> i & 1 == 1);
        }
    }

    fn idle(&mut self, n: u8) {
        for _ in 0..n {
            self.cycle_out(false);
        }
    }

    // ---- sequences ----

    /// At least 50 cycles with SWDIO high (56 sent).
    pub fn line_reset(&mut self) {
        self.bits_out(u64::MAX, 56);
    }

    /// Line reset, the JTAG-to-SWD switch (0xE79E, LSB first), line reset, idle.
    pub fn switch_to_swd(&mut self) {
        self.line_reset();
        self.bits_out(0xE79E, 16);
        self.line_reset();
        self.idle(4);
    }

    // ---- one transaction ----

    fn once(&mut self, apndp: bool, read: bool, addr: u8, wdata: u32) -> Result<Raw, SwdError> {
        self.stats.transactions += 1;
        let req = request_byte(apndp, read, addr);
        self.bits_out(u64::from(req), 8);
        self.cycle_turn();
        let a0 = self.cycle_in();
        let a1 = self.cycle_in();
        let a2 = self.cycle_in();
        let ack = u8::from(a0) | u8::from(a1) << 1 | u8::from(a2) << 2;
        match ack {
            ACK_OK => {}
            ACK_WAIT | ACK_FAULT => {
                // no data phase; the line goes back to the host after one turnaround
                self.cycle_turn();
                self.idle(self.cfg.idle_cycles);
                return if ack == ACK_WAIT {
                    self.stats.waits += 1;
                    Ok(Raw::Wait)
                } else {
                    self.stats.faults += 1;
                    Err(SwdError::Fault)
                };
            }
            0b111 | 0b000 => {
                self.cycle_turn();
                self.idle(self.cfg.idle_cycles);
                return Err(SwdError::NoTarget);
            }
            other => {
                self.cycle_turn();
                self.idle(self.cfg.idle_cycles);
                return Err(SwdError::BadAck(other));
            }
        }
        if read {
            let mut v = 0u32;
            for i in 0..32 {
                v |= u32::from(self.cycle_in()) << i;
            }
            let p = self.cycle_in();
            self.cycle_turn();
            self.idle(self.cfg.idle_cycles);
            if p != parity32(v) {
                self.stats.parity += 1;
                return Err(SwdError::Parity);
            }
            Ok(Raw::Done(v))
        } else {
            self.cycle_turn();
            self.bits_out(u64::from(wdata), 32);
            self.cycle_out(parity32(wdata));
            self.idle(self.cfg.idle_cycles);
            Ok(Raw::Done(0))
        }
    }

    /// A transaction with WAIT retries and RESEND on a read parity error. Errors that leave the line unknown mark it
    /// lost.
    fn transfer(&mut self, apndp: bool, read: bool, addr: u8, wdata: u32) -> Result<u32, SwdError> {
        let mut waits = 0;
        let mut resends = 0;
        loop {
            let tried = if resends > 0 {
                // the data again, without starting another AP read
                self.once(false, true, dp::RESEND, 0)
            } else {
                self.once(apndp, read, addr, wdata)
            };
            match tried {
                Ok(Raw::Done(v)) => return Ok(v),
                Ok(Raw::Wait) => {
                    waits += 1;
                    if waits > self.cfg.wait_retries {
                        // cancel what the DP is stuck on
                        let _ = self.once(false, false, dp::ABORT, dp::ABORT_ALL);
                        self.forget();
                        return Err(SwdError::WaitTimeout);
                    }
                }
                Err(SwdError::Parity) if read => {
                    resends += 1;
                    if resends > self.cfg.resend_tries {
                        self.lost = true;
                        return Err(SwdError::Parity);
                    }
                }
                Err(SwdError::Fault) => {
                    // the sticky flags stop every later AP access until they are cleared; a FAULT can also mean the
                    // debug domain lost its power-up, so the next call connects again (cheap)
                    self.forget();
                    self.lost = true;
                    let _ = self.once(false, false, dp::ABORT, dp::ABORT_CLEAR);
                    return Err(SwdError::Fault);
                }
                Err(e) => {
                    self.lost = true;
                    self.forget();
                    return Err(e);
                }
            }
        }
    }

    // ---- connect ----

    fn connect_once(&mut self) -> Result<u32, SwdError> {
        self.forget();
        self.switch_to_swd();
        let id = self.once_dpidr()?;
        self.once(false, false, dp::ABORT, dp::ABORT_CLEAR)?;
        self.power_up_raw()?;
        self.lost = false;
        Ok(id)
    }

    fn once_dpidr(&mut self) -> Result<u32, SwdError> {
        let mut resends = 0;
        loop {
            match self.once(false, true, dp::DPIDR, 0) {
                Ok(Raw::Done(v)) => return Ok(v),
                Ok(Raw::Wait) => {
                    resends += 1;
                    if resends > self.cfg.wait_retries {
                        return Err(SwdError::WaitTimeout);
                    }
                }
                Err(SwdError::Parity) => {
                    resends += 1;
                    if resends > u32::from(self.cfg.resend_tries) {
                        return Err(SwdError::Parity);
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn power_up_raw(&mut self) -> Result<(), SwdError> {
        self.once_retry(
            false,
            false,
            dp::CTRL_STAT,
            dp::CDBGPWRUPREQ | dp::CSYSPWRUPREQ,
        )?;
        for _ in 0..self.cfg.powerup_polls {
            let v = self.once_retry(false, true, dp::CTRL_STAT, 0)?;
            if v & (dp::CDBGPWRUPACK | dp::CSYSPWRUPACK) == dp::CDBGPWRUPACK | dp::CSYSPWRUPACK {
                return Ok(());
            }
            self.port.delay_us(100);
        }
        Err(SwdError::PowerUp)
    }

    /// `once` that waits out WAIT answers (used before `transfer` can work: no recovery, no reconnect).
    fn once_retry(
        &mut self,
        apndp: bool,
        read: bool,
        addr: u8,
        wdata: u32,
    ) -> Result<u32, SwdError> {
        for _ in 0..=self.cfg.wait_retries {
            match self.once(apndp, read, addr, wdata)? {
                Raw::Done(v) => return Ok(v),
                Raw::Wait => {}
            }
        }
        Err(SwdError::WaitTimeout)
    }

    /// The whole connect sequence (line reset, switch, DPIDR, ABORT clear, power-up request and wait), tried
    /// `connect_tries` times. Returns the DPIDR.
    pub fn connect(&mut self) -> Result<u32, SwdError> {
        let mut last = SwdError::NoTarget;
        for _ in 0..self.cfg.connect_tries.max(1) {
            self.stats.reconnects += 1;
            match self.connect_once() {
                Ok(id) => return Ok(id),
                Err(e) => last = e,
            }
        }
        self.lost = true;
        Err(last)
    }

    /// Reconnects if the line is lost; every public transfer starts here.
    fn ready(&mut self) -> Result<(), SwdError> {
        if self.lost {
            self.connect()?;
        }
        Ok(())
    }

    // ---- DP and AP registers ----

    pub fn dp_read(&mut self, reg: u8) -> Result<u32, SwdError> {
        self.ready()?;
        self.transfer(false, true, reg, 0)
    }

    pub fn dp_write(&mut self, reg: u8, v: u32) -> Result<(), SwdError> {
        self.ready()?;
        self.transfer(false, false, reg, v).map(|_| ())
    }

    fn select_bank(&mut self, apsel: u8, reg: u8) -> Result<(), SwdError> {
        let want = u32::from(apsel) << 24 | u32::from(reg & 0xF0);
        if self.select != Some(want) {
            self.transfer(false, false, dp::SELECT, want)?;
            self.select = Some(want);
        }
        Ok(())
    }

    /// An AP register write (accepted when the ACK is OK; its outcome shows in a later sticky check).
    pub fn ap_write(&mut self, apsel: u8, reg: u8, v: u32) -> Result<(), SwdError> {
        self.ready()?;
        self.select_bank(apsel, reg)?;
        self.transfer(true, false, reg & 0xC, v).map(|_| ())
    }

    /// An AP register read: the read is posted, so the value comes with RDBUFF.
    pub fn ap_read(&mut self, apsel: u8, reg: u8) -> Result<u32, SwdError> {
        self.ready()?;
        self.select_bank(apsel, reg)?;
        self.transfer(true, true, reg & 0xC, 0)?;
        self.transfer(false, true, dp::RDBUFF, 0)
    }

    /// CTRL/STAT sticky bits of everything since the last check; clears them and fails if any is set.
    pub fn check_sticky(&mut self) -> Result<(), SwdError> {
        let v = self.dp_read(dp::CTRL_STAT)?;
        if v & dp::STICKY != 0 {
            self.forget();
            self.once_retry(false, false, dp::ABORT, dp::ABORT_CLEAR)?;
            return Err(SwdError::Sticky(v));
        }
        Ok(())
    }

    // ---- memory through AP 0 ----

    fn mem_setup(&mut self) -> Result<(), SwdError> {
        self.ready()?;
        if self.csw != Some(ap::CSW_32_INC) {
            self.ap_write(0, ap::CSW, ap::CSW_32_INC)?;
            self.csw = Some(ap::CSW_32_INC);
        }
        Ok(())
    }

    fn set_tar(&mut self, addr: u32) -> Result<(), SwdError> {
        if self.tar != Some(addr) {
            self.ap_write(0, ap::TAR, addr)?;
            self.tar = Some(addr);
        }
        Ok(())
    }

    /// The believed TAR after an access at `addr`: a word on, and unknown at a 1 KB boundary.
    const fn tar_after(addr: u32) -> Option<u32> {
        let next = addr.wrapping_add(4);
        if next & (ap::TAR_WRAP - 1) == 0 {
            None
        } else {
            Some(next)
        }
    }

    /// One word write; `addr` must be word aligned.
    pub fn mem_write_word(&mut self, addr: u32, v: u32) -> Result<(), SwdError> {
        self.mem_setup()?;
        self.set_tar(addr)?;
        self.ap_write(0, ap::DRW, v)?;
        self.tar = Self::tar_after(addr);
        Ok(())
    }

    /// Words from `addr` on (word aligned), then a sticky check. TAR is rewritten at every 1 KB boundary.
    pub fn mem_write(&mut self, addr: u32, words: &[u32]) -> Result<(), SwdError> {
        let mut a = addr;
        for &w in words {
            self.mem_write_word(a, w)?;
            a = a.wrapping_add(4);
        }
        self.check_sticky()
    }

    pub fn mem_read_word(&mut self, addr: u32) -> Result<u32, SwdError> {
        self.mem_setup()?;
        self.set_tar(addr)?;
        let v = self.ap_read(0, ap::DRW)?;
        self.tar = Self::tar_after(addr);
        Ok(v)
    }

    /// Reads `out.len()` words from `addr` with posted reads (one transaction per word), then a sticky check.
    pub fn mem_read(&mut self, addr: u32, out: &mut [u32]) -> Result<(), SwdError> {
        self.mem_setup()?;
        self.select_bank(0, ap::DRW)?;
        let mut a = addr;
        let mut pending: Option<usize> = None;
        for i in 0..out.len() {
            if self.tar != Some(a) {
                if let Some(p) = pending.take() {
                    out[p] = self.transfer(false, true, dp::RDBUFF, 0)?;
                }
                self.ap_write(0, ap::TAR, a)?;
                self.tar = Some(a);
                // the bank may have moved
                self.select_bank(0, ap::DRW)?;
            }
            let prev = self.transfer(true, true, ap::DRW & 0xC, 0)?;
            if let Some(p) = pending {
                out[p] = prev;
            }
            pending = Some(i);
            self.tar = Self::tar_after(a);
            a = a.wrapping_add(4);
        }
        if let Some(p) = pending {
            out[p] = self.transfer(false, true, dp::RDBUFF, 0)?;
        }
        self.check_sticky()
    }

    /// Drives nRESET.
    pub fn nreset(&mut self, asserted: bool) {
        self.port.nreset(asserted);
    }

    /// Clocks the line idle so that the last write completes (>= 8 cycles).
    pub fn flush_idle(&mut self) {
        self.idle(8);
    }

    /// Marks the link lost (tests, and a reset that dropped the debug port).
    pub const fn invalidate(&mut self) {
        self.lost = true;
        self.forget();
    }
}

impl<P: SwdPort> Drop for Swd<'_, P> {
    fn drop(&mut self) {
        if !self.keep {
            self.port.park();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_bytes_match_the_spec() {
        // DP read DPIDR: start 1, APnDP 0, RnW 1, A2 0, A3 0, parity 1, stop 0, park 1 -> bits (LSB first) 1 0 1 0 0 1 0 1
        assert_eq!(request_byte(false, true, dp::DPIDR), 0xA5);
        // DP write ABORT: 1 0 0 0 0 0 0 1
        assert_eq!(request_byte(false, false, dp::ABORT), 0x81);
        // DP write SELECT (A = 0b10): APnDP 0, RnW 0, A2 0, A3 1 -> parity 1
        assert_eq!(request_byte(false, false, dp::SELECT), 0xB1);
        // DP write CTRL/STAT (A2 = 1): parity 1
        assert_eq!(request_byte(false, false, dp::CTRL_STAT), 0xA9);
        // AP read DRW (A = 0b11): APnDP 1, RnW 1, A2 1, A3 1 -> parity 0
        assert_eq!(request_byte(true, true, 0xC), 0x9F);
        // AP write TAR (A2 = 1): APnDP 1, RnW 0 -> parity 0
        assert_eq!(request_byte(true, false, 0x4), 0x8B);
        // DP read RDBUFF: RnW 1, A2, A3 -> parity 1
        assert_eq!(request_byte(false, true, dp::RDBUFF), 0xBD);
    }

    #[test]
    fn every_request_round_trips_and_has_even_parity() {
        for apndp in [false, true] {
            for read in [false, true] {
                for addr in [0u8, 4, 8, 12] {
                    let b = request_byte(apndp, read, addr);
                    assert_eq!(parse_request(b), Some((apndp, read, addr)));
                    // total ones in APnDP, RnW, A2, A3 and the parity bit is even
                    assert_eq!((b >> 1 & 0x1F).count_ones() % 2, 0);
                    // any single flipped bit is refused
                    for bit in 0..8 {
                        assert_ne!(parse_request(b ^ (1 << bit)), Some((apndp, read, addr)));
                    }
                }
            }
        }
    }

    #[test]
    fn data_parity_is_even() {
        assert!(!parity32(0));
        assert!(parity32(1));
        assert!(!parity32(0xFFFF_FFFF));
        assert!(parity32(0x8000_0000));
        assert!(!parity32(0x2BA0_1477 ^ 0x2BA0_1477));
    }

    #[test]
    fn csw_is_the_common_cortex_m_value() {
        assert_eq!(ap::CSW_32_INC, 0x2300_0052);
    }

    #[test]
    fn the_switch_word_goes_out_lsb_first() {
        // 0xE79E LSB first is the byte sequence 0x9E, 0xE7: bits 0 1 1 1 1 0 0 1  1 1 1 0 0 1 1 1
        let bits: Vec<u8> = (0..16).map(|i| (0xE79Eu16 >> i & 1) as u8).collect();
        assert_eq!(bits, [0, 1, 1, 1, 1, 0, 0, 1, 1, 1, 1, 0, 0, 1, 1, 1]);
    }
}
