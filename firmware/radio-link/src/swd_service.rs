//! The F723's "SWD service": the vendor command `SWD` (0xEB).
//!
//! It lets `lykboard-calib radio swd-flash` program the radio module through the three nets the F723 shares with J800.
//! `no_std`, host-tested; the pins are the app's.
//!
//! # Gating
//!
//! * The pins stay parked until `Enter`. `Enter` needs the same deliberate act as writing the pair key: `Fn+Space`
//!   held 2 s on the keys (`gesture::Confirm`), asked through the `confirm` closure that `vendor::Request::for_keyboard`
//!   uses, so no program and no stray report can start the service.
//! * `Enter` says whether the session may change the chip. A read-only session (`--dry-run`) can connect and read
//!   FICR, UICR and flash, and nothing else: erase, write and run answer `NOT_ARMED`. Changing a read-only session
//!   to an armed one needs the hand again.
//! * Writes need an `EraseStart` finished in the same session (`erased`), then a `Segment`, and only go in order.
//! * Ten seconds of the hand are used up by `Enter`; the session itself ends on `Exit` or after
//!   [`IDLE_EXIT_MS`] without a request ([`Service::tick`]), and both park the pins and let the radio link go on.
//!
//! The service keeps no image: each `Write` is at most [`CHUNK`] bytes and goes straight to the flash. Resuming after a
//! lost report is the host's job: `Status` says where the next byte goes.

use crate::swd::{Swd, SwdConfig, SwdError, SwdPort, SwdState};
use crate::swd_nrf::{Info, Lock, Nrf, NrfConfig, NrfError, readable, writable};
use crate::vendor::{REPORT_LEN, cmd, result};

/// Bytes of image in one `Write` or `Read` report.
pub const CHUNK: usize = 48;
/// A session without a request for this long ends by itself.
pub const IDLE_EXIT_MS: u32 = 60_000;
/// Bumped when the wire format changes; `Status` reports it.
///
/// A firmware without the service answers `BAD_ARGUMENT` (a wireless build from before) or the generic protocol's
/// unknown-command status (a wired build).
pub const SERVICE_VERSION: u8 = 1;
/// SWCLK the tool asks for unless it says otherwise.
pub const DEFAULT_KHZ: u16 = 1000;
pub const MIN_KHZ: u16 = 50;
/// The highest rate the F723's loop is meant to reach (see `firmware/docs/swd-flash.md`).
pub const MAX_KHZ: u16 = 4000;

pub mod op {
    pub const ENTER: u8 = 0;
    pub const EXIT: u8 = 1;
    pub const STATUS: u8 = 2;
    pub const CONNECT: u8 = 3;
    pub const ERASE_START: u8 = 4;
    pub const ERASE_POLL: u8 = 5;
    pub const SEGMENT: u8 = 6;
    pub const WRITE: u8 = 7;
    pub const READ: u8 = 8;
    pub const RUN: u8 = 9;
}

/// `Answer::code`.
pub mod code {
    pub const OK: u8 = 0;
    pub const NOT_IN_SERVICE: u8 = 1;
    pub const NOT_ARMED: u8 = 2;
    pub const BAD_ARGUMENT: u8 = 3;
    pub const NO_TARGET: u8 = 4;
    /// Another error on the line (bad acknowledge, parity, FAULT, WAIT for too long, power-up, sticky); `detail` has
    /// the `SwdError` number.
    pub const LINE: u8 = 5;
    pub const NOT_NRF: u8 = 6;
    pub const LOCKED: u8 = 7;
    pub const STILL_LOCKED: u8 = 8;
    pub const WRONG_PART: u8 = 9;
    pub const FLASH_SIZE: u8 = 10;
    pub const NVMC: u8 = 11;
    pub const ERASE_TIMEOUT: u8 = 12;
    pub const NEEDS_ERASE: u8 = 13;
    pub const RANGE: u8 = 14;
    /// A `Write` that does not start where the last one ended; `detail` says where it should.
    pub const BAD_OFFSET: u8 = 15;
    /// `Segment` or `Write` before an erase in this session.
    pub const NOT_ERASED: u8 = 16;
    /// The session ended by itself (idle): reported once, to the next request.
    pub const TIMED_OUT: u8 = 17;
    pub const NO_SEGMENT: u8 = 18;
    pub const NO_CTRL_AP: u8 = 19;
    pub const VERIFY: u8 = 20;
}

/// What a session may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off,
    /// Connect, read FICR / UICR / flash.
    ReadOnly,
    /// Also erase, write, run.
    Armed,
}

impl Mode {
    pub const fn code(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::ReadOnly => 1,
            Self::Armed => 2,
        }
    }

    pub const fn from_code(c: u8) -> Self {
        match c {
            1 => Self::ReadOnly,
            2 => Self::Armed,
            _ => Self::Off,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// Start a session. `armed`: erase / write / run allowed (needs the hand). `khz`: SWCLK, 0 = default.
    Enter {
        armed: bool,
        khz: u16,
    },
    Exit,
    Status,
    Connect,
    EraseStart,
    ErasePoll,
    /// The next `Write` goes to this address (word aligned; flash or UICR).
    Segment {
        addr: u32,
    },
    Write {
        addr: u32,
        len: u8,
        data: [u8; CHUNK],
    },
    /// `words` (1 to 12) from `addr`: flash, UICR or FICR only.
    Read {
        addr: u32,
        words: u8,
    },
    /// Reset the module so that it runs (`how`: 0 AIRCR SYSRESETREQ, 1 the CTRL-AP reset, 2 the nRESET pin).
    Run {
        how: u8,
    },
}

impl Request {
    pub const fn op(&self) -> u8 {
        match self {
            Self::Enter { .. } => op::ENTER,
            Self::Exit => op::EXIT,
            Self::Status => op::STATUS,
            Self::Connect => op::CONNECT,
            Self::EraseStart => op::ERASE_START,
            Self::ErasePoll => op::ERASE_POLL,
            Self::Segment { .. } => op::SEGMENT,
            Self::Write { .. } => op::WRITE,
            Self::Read { .. } => op::READ,
            Self::Run { .. } => op::RUN,
        }
    }

    /// Report layout: byte 0 `cmd::SWD`, byte 1 the op, then per op (little endian).
    pub fn encode(&self) -> [u8; REPORT_LEN] {
        let mut b = [0; REPORT_LEN];
        b[0] = cmd::SWD;
        b[1] = self.op();
        match *self {
            Self::Enter { armed, khz } => {
                b[2] = u8::from(armed);
                b[3..5].copy_from_slice(&khz.to_le_bytes());
            }
            Self::Segment { addr } => b[2..6].copy_from_slice(&addr.to_le_bytes()),
            Self::Write { addr, len, data } => {
                b[2..6].copy_from_slice(&addr.to_le_bytes());
                b[6] = len;
                b[8..8 + CHUNK].copy_from_slice(&data);
            }
            Self::Read { addr, words } => {
                b[2..6].copy_from_slice(&addr.to_le_bytes());
                b[6] = words;
            }
            Self::Run { how } => b[2] = how,
            Self::Exit | Self::Status | Self::Connect | Self::EraseStart | Self::ErasePoll => {}
        }
        b
    }

    /// A write of `data` (at most `CHUNK` bytes, a whole number of words).
    pub fn write(addr: u32, data: &[u8]) -> Option<Self> {
        if data.is_empty() || data.len() > CHUNK || !data.len().is_multiple_of(4) {
            return None;
        }
        let mut d = [0xFF; CHUNK];
        d[..data.len()].copy_from_slice(data);
        Some(Self::Write {
            addr,
            len: data.len() as u8,
            data: d,
        })
    }

    /// `None`: not an SWD report, or an argument out of range.
    pub fn decode(b: &[u8; REPORT_LEN]) -> Option<Self> {
        if b[0] != cmd::SWD {
            return None;
        }
        let u32_at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        Some(match b[1] {
            op::ENTER => {
                let khz = u16::from_le_bytes([b[3], b[4]]);
                if b[2] > 1 || (khz != 0 && !(MIN_KHZ..=MAX_KHZ).contains(&khz)) {
                    return None;
                }
                Self::Enter {
                    armed: b[2] == 1,
                    khz,
                }
            }
            op::EXIT => Self::Exit,
            op::STATUS => Self::Status,
            op::CONNECT => Self::Connect,
            op::ERASE_START => Self::EraseStart,
            op::ERASE_POLL => Self::ErasePoll,
            op::SEGMENT => Self::Segment { addr: u32_at(2) },
            op::WRITE => {
                let len = b[6];
                if len == 0 || usize::from(len) > CHUNK || !len.is_multiple_of(4) {
                    return None;
                }
                let mut data = [0; CHUNK];
                data.copy_from_slice(&b[8..8 + CHUNK]);
                Self::Write {
                    addr: u32_at(2),
                    len,
                    data,
                }
            }
            op::READ => {
                if b[6] == 0 || usize::from(b[6]) > CHUNK / 4 {
                    return None;
                }
                Self::Read {
                    addr: u32_at(2),
                    words: b[6],
                }
            }
            op::RUN if b[2] <= 2 => Self::Run { how: b[2] },
            _ => return None,
        })
    }

    /// Whether `Enter` for this request needs the hand: starting a session, or arming a read-only one.
    pub const fn is_enter(&self) -> bool {
        matches!(self, Self::Enter { .. })
    }
}

/// What the module answered: layout byte 0 `cmd::SWD`, 1 `vendor::result`, 2 op, 3 mode, 4 `code`, 8..12 `detail`,
/// 12.. body (at most `CHUNK` bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Answer {
    pub result: u8,
    pub op: u8,
    pub mode: Mode,
    pub code: u8,
    pub detail: u32,
    pub body: [u8; CHUNK],
}

impl Answer {
    pub const fn new(op: u8, mode: Mode, code: u8) -> Self {
        Self {
            result: if code == code::OK {
                result::OK
            } else {
                result::SWD
            },
            op,
            mode,
            code,
            detail: 0,
            body: [0; CHUNK],
        }
    }

    pub fn encode(&self) -> [u8; REPORT_LEN] {
        let mut b = [0; REPORT_LEN];
        b[0] = cmd::SWD;
        b[1] = self.result;
        b[2] = self.op;
        b[3] = self.mode.code();
        b[4] = self.code;
        b[8..12].copy_from_slice(&self.detail.to_le_bytes());
        b[12..12 + CHUNK].copy_from_slice(&self.body);
        b
    }

    pub fn decode(b: &[u8; REPORT_LEN]) -> Self {
        let mut body = [0; CHUNK];
        body.copy_from_slice(&b[12..12 + CHUNK]);
        Self {
            result: b[1],
            op: b[2],
            mode: Mode::from_code(b[3]),
            code: b[4],
            detail: u32::from_le_bytes([b[8], b[9], b[10], b[11]]),
            body,
        }
    }

    const fn word(&self, i: usize) -> u32 {
        u32::from_le_bytes([
            self.body[i],
            self.body[i + 1],
            self.body[i + 2],
            self.body[i + 3],
        ])
    }

    fn put(&mut self, i: usize, v: u32) {
        self.body[i..i + 4].copy_from_slice(&v.to_le_bytes());
    }

    /// `Status`, `Enter`, `Exit`, `Segment`, `Write`: where the next byte goes.
    pub const fn next(&self) -> u32 {
        self.word(0)
    }

    /// `Status` and `Enter`: SWCLK cycles spent in the session so far (low 32 bits).
    pub const fn clocks(&self) -> u32 {
        self.word(4)
    }

    pub const fn version(&self) -> u8 {
        self.body[8]
    }

    /// `Connect`, `ErasePoll` (when done).
    pub const fn info(&self) -> WireInfo {
        WireInfo {
            dpidr: self.word(0),
            part: self.word(4),
            variant: self.word(8),
            flash_kb: self.word(12),
            ram_kb: self.word(16),
            locked: self.body[20] == 1,
            busy: self.body[21] == 1,
            ctrl_ap_idr: self.word(22),
        }
    }

    /// `Read`: the words.
    pub fn data(&self, words: u8) -> &[u8] {
        &self.body[..4 * usize::from(words).min(CHUNK / 4)]
    }
}

/// `Info` as it crosses the wire. Zero where the chip was locked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WireInfo {
    pub dpidr: u32,
    pub part: u32,
    pub variant: u32,
    pub flash_kb: u32,
    pub ram_kb: u32,
    pub locked: bool,
    /// `ErasePoll`: the erase is still running.
    pub busy: bool,
    pub ctrl_ap_idr: u32,
}

/// What the app does around a session.
pub trait Hooks {
    /// A session starts: the radio UART link goes quiet (nothing sent, WAKE low), the module's reset is released.
    fn enter(&mut self);
    /// The session is over, pins parked: the radio link and its interrupts come back.
    fn leave(&mut self);
}

/// A `Hooks` that does nothing.
impl Hooks for () {
    fn enter(&mut self) {}
    fn leave(&mut self) {}
}

pub struct Service {
    mode: Mode,
    cfg: SwdConfig,
    nrf: NrfConfig,
    st: SwdState,
    last_ms: u32,
    erased: bool,
    next: u32,
    seg_start: u32,
    seg_set: bool,
    /// NVMC.CONFIG was left at WEN by the writes.
    wen: bool,
    /// The session ended by itself and nobody has been told.
    timed_out: bool,
    clocks: u64,
}

impl Default for Service {
    fn default() -> Self {
        Self::new()
    }
}

fn line_code(e: SwdError) -> (u8, u32) {
    match e {
        SwdError::NoTarget => (code::NO_TARGET, 0),
        SwdError::BadAck(a) => (code::LINE, 0x100 | u32::from(a)),
        SwdError::Parity => (code::LINE, 2),
        SwdError::WaitTimeout => (code::LINE, 3),
        SwdError::Fault => (code::LINE, 4),
        SwdError::PowerUp => (code::LINE, 5),
        SwdError::Sticky(v) => (code::LINE, v),
    }
}

/// `(code, detail)` for an error.
pub fn error_code(e: NrfError) -> (u8, u32) {
    match e {
        NrfError::Swd(s) => line_code(s),
        NrfError::NotNrf(id) => (code::NOT_NRF, id),
        NrfError::NoCtrlAp(id) => (code::NO_CTRL_AP, id),
        NrfError::Locked => (code::LOCKED, 0),
        NrfError::StillLocked => (code::STILL_LOCKED, 0),
        NrfError::WrongPart(p) => (code::WRONG_PART, p),
        NrfError::FlashSize(k) => (code::FLASH_SIZE, k),
        NrfError::NvmcTimeout => (code::NVMC, 0),
        NrfError::EraseTimeout => (code::ERASE_TIMEOUT, 0),
        NrfError::Verify { addr, .. } => (code::VERIFY, addr),
        NrfError::NeedsErase { addr } => (code::NEEDS_ERASE, addr),
        NrfError::Range => (code::RANGE, 0),
    }
}

impl Service {
    pub const fn new() -> Self {
        Self::with_config(
            SwdConfig {
                idle_cycles: 4,
                wait_retries: 2000,
                powerup_polls: 200,
                connect_tries: 3,
                resend_tries: 3,
            },
            NrfConfig {
                ready_every_words: 16,
                nvmc_polls: 600,
                erase_polls: 1500,
                erase_poll_us: 2000,
                block_tries: 3,
                verify_words: 64,
                hold_wen: true,
            },
        )
    }

    pub const fn with_config(cfg: SwdConfig, nrf: NrfConfig) -> Self {
        Self {
            mode: Mode::Off,
            cfg,
            nrf,
            st: SwdState::lost(),
            last_ms: 0,
            erased: false,
            next: 0,
            seg_start: 0,
            seg_set: false,
            wen: false,
            timed_out: false,
            clocks: 0,
        }
    }

    pub const fn mode(&self) -> Mode {
        self.mode
    }

    /// True while the pins and the radio link belong to the session.
    pub const fn active(&self) -> bool {
        !matches!(self.mode, Mode::Off)
    }

    fn answer(&self, op: u8, code: u8) -> Answer {
        let mut a = Answer::new(op, self.mode, code);
        a.put(0, self.next);
        a.put(4, self.clocks as u32);
        a.body[8] = SERVICE_VERSION;
        a
    }

    fn leave<P: SwdPort, H: Hooks>(&mut self, port: &mut P, hooks: &mut H) {
        if self.mode != Mode::Off {
            port.park();
            hooks.leave();
        }
        self.mode = Mode::Off;
        self.st = SwdState::lost();
        self.erased = false;
        self.seg_set = false;
        self.wen = false;
        self.next = 0;
    }

    /// Call from a periodic task (every second or so): ends an idle session.
    pub fn tick<P: SwdPort, H: Hooks>(&mut self, port: &mut P, hooks: &mut H, now_ms: u32) {
        if self.active() && now_ms.wrapping_sub(self.last_ms) >= IDLE_EXIT_MS {
            self.leave(port, hooks);
            self.timed_out = true;
        }
    }

    /// Ends the session at once (USB reset, detach, ...).
    pub fn abort<P: SwdPort, H: Hooks>(&mut self, port: &mut P, hooks: &mut H) {
        self.leave(port, hooks);
    }

    fn info_answer(&self, op: u8, i: &Info, busy: bool) -> Answer {
        let mut a = self.answer(op, code::OK);
        a.put(0, i.dpidr);
        a.put(4, i.part.unwrap_or(0));
        a.put(8, i.variant.unwrap_or(0));
        a.put(12, i.flash_kb.unwrap_or(0));
        a.put(16, i.ram_kb.unwrap_or(0));
        a.body[20] = u8::from(i.lock == Lock::Locked);
        a.body[21] = u8::from(busy);
        a.put(22, i.ctrl_ap_idr);
        a
    }

    fn fail(&self, op: u8, e: NrfError) -> Answer {
        let (c, d) = error_code(e);
        let mut a = self.answer(op, c);
        a.detail = d;
        a
    }

    /// Handles one request. `confirm` is asked only for `Enter` and uses up the hand.
    pub fn handle<P: SwdPort, H: Hooks>(
        &mut self,
        port: &mut P,
        hooks: &mut H,
        now_ms: u32,
        req: &Request,
        confirm: impl FnOnce() -> bool,
    ) -> Answer {
        let o = req.op();
        if self.timed_out && self.mode == Mode::Off {
            self.timed_out = false;
            if !req.is_enter() {
                return self.answer(o, code::TIMED_OUT);
            }
        }
        match *req {
            Request::Enter { armed, khz } => {
                let want = if armed { Mode::Armed } else { Mode::ReadOnly };
                if self.mode == want || (self.mode == Mode::Armed && !armed) {
                    self.last_ms = now_ms;
                    return self.answer(o, code::OK);
                }
                if !confirm() {
                    let mut a = self.answer(o, code::OK);
                    a.result = result::NEEDS_HAND;
                    return a;
                }
                if self.mode == Mode::Off {
                    hooks.enter();
                    port.set_clock_khz(if khz == 0 { DEFAULT_KHZ } else { khz });
                    port.swclk(false);
                    port.swdio_out(false);
                    self.st = SwdState::lost();
                    self.erased = false;
                    self.seg_set = false;
                    self.next = 0;
                }
                self.mode = want;
                self.last_ms = now_ms;
                return self.answer(o, code::OK);
            }
            Request::Exit => {
                if self.wen && self.mode != Mode::Off {
                    // flash writes were left enabled: close them while the line is still ours (best effort)
                    let mut swd = Swd::resume(port, self.cfg, self.st);
                    let mut nrf = Nrf::new(&mut swd, self.nrf);
                    let _ = nrf.write_disable();
                }
                self.leave(port, hooks);
                return self.answer(o, code::OK);
            }
            Request::Status => {
                if self.active() {
                    self.last_ms = now_ms;
                }
                return self.answer(o, code::OK);
            }
            _ => {}
        }
        if self.mode == Mode::Off {
            return self.answer(o, code::NOT_IN_SERVICE);
        }
        self.last_ms = now_ms;
        let destructive = matches!(
            req,
            Request::EraseStart
                | Request::ErasePoll
                | Request::Segment { .. }
                | Request::Write { .. }
                | Request::Run { .. }
        );
        if destructive && self.mode != Mode::Armed {
            return self.answer(o, code::NOT_ARMED);
        }
        let mut swd = Swd::resume(port, self.cfg, self.st);
        let a = self.run(&mut swd, req);
        self.st = swd.state();
        self.clocks += swd.stats.clocks;
        drop(swd);
        a
    }

    fn run<P: SwdPort>(&mut self, swd: &mut Swd<'_, P>, req: &Request) -> Answer {
        let mut nrf = Nrf::new(swd, self.nrf);
        nrf.wen = self.wen;
        let r = self.run_op(&mut nrf, req);
        self.wen = nrf.wen;
        r
    }

    fn run_op<P: SwdPort>(&mut self, nrf: &mut Nrf<'_, '_, P>, req: &Request) -> Answer {
        let o = req.op();
        match *req {
            Request::Connect => match nrf.probe() {
                Ok(i) => self.info_answer(o, &i, false),
                Err(e) => self.fail(o, e),
            },
            Request::EraseStart => match nrf.erase_all_start() {
                Ok(()) => {
                    self.erased = false;
                    self.wen = false;
                    nrf.wen = false;
                    self.seg_set = false;
                    self.answer(o, code::OK)
                }
                Err(e) => self.fail(o, e),
            },
            Request::ErasePoll => match nrf.erase_all_busy() {
                Ok(true) => {
                    let i = Info {
                        dpidr: 0,
                        ctrl_ap_idr: 0,
                        lock: Lock::Open,
                        part: None,
                        variant: None,
                        ram_kb: None,
                        flash_kb: None,
                    };
                    self.info_answer(o, &i, true)
                }
                Ok(false) => match nrf.erase_all_finish() {
                    Ok(i) => {
                        self.erased = true;
                        self.info_answer(o, &i, false)
                    }
                    Err(e) => self.fail(o, e),
                },
                Err(e) => self.fail(o, e),
            },
            Request::Segment { addr } => {
                if !self.erased {
                    return self.answer(o, code::NOT_ERASED);
                }
                if !addr.is_multiple_of(4) || !writable(addr, 4) {
                    return self.answer(o, code::RANGE);
                }
                self.next = addr;
                self.seg_start = addr;
                self.seg_set = true;
                self.answer(o, code::OK)
            }
            Request::Write { addr, len, data } => {
                if !self.erased {
                    return self.answer(o, code::NOT_ERASED);
                }
                if !self.seg_set {
                    return self.answer(o, code::NO_SEGMENT);
                }
                let len32 = u32::from(len);
                if addr < self.next {
                    // a repeat of what is already there: not written again (a word takes two writes between erases)
                    if addr >= self.seg_start && addr + len32 <= self.next {
                        return self.answer(o, code::OK);
                    }
                    let mut a = self.answer(o, code::BAD_OFFSET);
                    a.detail = self.next;
                    return a;
                }
                if addr > self.next {
                    let mut a = self.answer(o, code::BAD_OFFSET);
                    a.detail = self.next;
                    return a;
                }
                let bytes = &data[..usize::from(len)];
                match nrf.write(addr, bytes, true) {
                    Ok(()) => {
                        self.next = addr + len32;
                        self.answer(o, code::OK)
                    }
                    Err(e) => self.fail(o, e),
                }
            }
            Request::Read { addr, words } => {
                let n = u32::from(words);
                if !addr.is_multiple_of(4) || !readable(addr, 4 * n) {
                    return self.answer(o, code::RANGE);
                }
                let mut buf = [0u32; CHUNK / 4];
                match nrf.read_words(addr, &mut buf[..usize::from(words)]) {
                    Ok(()) => {
                        let mut a = self.answer(o, code::OK);
                        for (i, w) in buf[..usize::from(words)].iter().enumerate() {
                            a.put(4 * i, *w);
                        }
                        a
                    }
                    Err(e) => self.fail(o, e),
                }
            }
            Request::Run { how } => {
                let r = match how {
                    1 => nrf.reset_via_ctrl_ap(),
                    2 => {
                        nrf.pulse_nreset(10);
                        Ok(())
                    }
                    _ => nrf.reset_run(),
                };
                match r {
                    Ok(()) => {
                        self.erased = false;
                        self.seg_set = false;
                        self.wen = false;
                        nrf.wen = false;
                        self.answer(o, code::OK)
                    }
                    Err(e) => self.fail(o, e),
                }
            }
            Request::Enter { .. } | Request::Exit | Request::Status => {
                unreachable!("handled before")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_round_trip() {
        let reqs = [
            Request::Enter {
                armed: true,
                khz: 1000,
            },
            Request::Enter {
                armed: false,
                khz: 0,
            },
            Request::Exit,
            Request::Status,
            Request::Connect,
            Request::EraseStart,
            Request::ErasePoll,
            Request::Segment { addr: 0x7000 },
            Request::write(0x7010, &[1, 2, 3, 4, 5, 6, 7, 8]).unwrap(),
            Request::Read {
                addr: 0x1000_0100,
                words: 12,
            },
            Request::Run { how: 2 },
        ];
        for r in reqs {
            assert_eq!(Request::decode(&r.encode()), Some(r), "{r:?}");
        }
    }

    #[test]
    fn hostile_reports_are_refused() {
        let ok = Request::write(0, &[0; 8]).unwrap().encode();
        for (i, v) in [(6usize, 0u8), (6, 3), (6, 49), (6, 52), (6, 255)] {
            let mut b = ok;
            b[i] = v;
            assert_eq!(Request::decode(&b), None, "len {v}");
        }
        let mut b = Request::Enter {
            armed: true,
            khz: 1000,
        }
        .encode();
        b[2] = 2;
        assert_eq!(Request::decode(&b), None);
        let mut b = Request::Enter {
            armed: true,
            khz: 1000,
        }
        .encode();
        b[3..5].copy_from_slice(&10_000u16.to_le_bytes());
        assert_eq!(Request::decode(&b), None);
        let mut b = Request::Enter {
            armed: true,
            khz: 1000,
        }
        .encode();
        b[3..5].copy_from_slice(&10u16.to_le_bytes());
        assert_eq!(Request::decode(&b), None);
        let mut b = Request::Read { addr: 0, words: 1 }.encode();
        b[6] = 13;
        assert_eq!(Request::decode(&b), None);
        let mut b = Request::Run { how: 0 }.encode();
        b[2] = 3;
        assert_eq!(Request::decode(&b), None);
        let mut b = [0u8; REPORT_LEN];
        b[0] = cmd::SWD;
        b[1] = 99;
        assert_eq!(Request::decode(&b), None);
        b[0] = cmd::STATUS;
        assert_eq!(Request::decode(&b), None);
    }

    #[test]
    fn answers_round_trip() {
        let mut a = Answer::new(op::READ, Mode::Armed, code::BAD_OFFSET);
        a.detail = 0xDEAD_BEEF;
        a.body[0] = 7;
        a.body[47] = 9;
        assert_eq!(Answer::decode(&a.encode()), a);
        assert_eq!(a.result, result::SWD);
        assert_eq!(
            Answer::new(op::STATUS, Mode::Off, code::OK).result,
            result::OK
        );
    }
}
