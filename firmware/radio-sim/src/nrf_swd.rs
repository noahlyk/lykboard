//! A bit-level model of an nRF52840's SWD port, for testing `radio_link::swd*` without a chip.
//!
//! It is driven through the same `SwdPort` trait the F723 implements, one clock edge at a time, so the tests see the
//! bits in the order the specification gives (line reset, 0xE79E, request, turnaround, ACK, data, parity). What is
//! modelled, and what is a guess, is in `firmware/docs/swd-flash.md` (section "The model"). Nothing here is
//! measured on silicon:
//!
//! * DP: DPIDR, CTRL/STAT with the power-up handshake (the acknowledges come after `powerup_polls` reads), SELECT,
//!   RDBUFF, RESEND, ABORT, the sticky flags; a DPIDR read must come first after a line reset (a violation is
//!   counted, not refused).
//! * AP 0 (AHB-AP): CSW, TAR with the 1 KB auto-increment wrap, DRW, posted reads. Flash, UICR, FICR, NVMC, AIRCR.
//! * AP 1 (CTRL-AP): RESET, ERASEALL, ERASEALLSTATUS (busy for `erase_all_ns`), APPROTECTSTATUS, IDR. While APPROTECT is
//!   on every AP 0 access answers FAULT. ERASEALL clears it after the next reset.
//! * NVMC: CONFIG (REN / WEN / EEN), READY, page erase (85 ms), UICR erase. A write clears bits only; a word written
//!   twice more than the datasheet's two is counted (`overwrites`). Each word write stalls the bus for 41 us (WAIT).
//! * Faults: WAIT bursts, FAULT, no ACK, a wrong ACK, bad parity, a flipped request bit, a flipped data bit, power loss
//!   (also in the middle of a flash word), and random bit errors on the line.

use std::collections::{BTreeMap, VecDeque};

use radio_link::swd::{ACK_FAULT, ACK_OK, ACK_WAIT, SwdPort, parity32, parse_request};

use crate::rng::Rng;

const FLASH_LEN: usize = 0x10_0000;
const UICR_BASE: u32 = 0x1000_1000;
const UICR_LEN: usize = 0x1000;
const PAGE: u32 = 4096;

/// What goes wrong, and when (`schedule`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The next `n` transactions are answered WAIT.
    Wait(u32),
    /// FAULT (and the sticky error flag).
    Fault,
    /// No answer at all.
    NoAck,
    /// An impossible ACK.
    BadAck(u8),
    /// The parity bit of the next read is wrong.
    BadReadParity,
    /// A data bit of the next read is flipped, its parity left alone.
    FlipReadBit(u8),
    /// One bit of the next request is flipped on the way in (bad request parity: ignored).
    FlipRequestBit(u8),
    /// The chip loses power before the transaction (nothing answers until `power_on`).
    PowerLoss,
    /// The chip loses power in the middle of the next flash word write: the word keeps some of its bits.
    TearNextFlashWrite,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ph {
    Idle,
    Hdr { n: u8, bits: u8 },
    Trn1,
    Ack { i: u8 },
    DataR { k: u8 },
    ParR,
    TrnEnd,
    TrnW,
    DataW { k: u8, v: u32 },
    ParW { v: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seq {
    /// Not in SWD mode (JTAG state): needs reset, switch, reset.
    Jtag,
    /// Reset seen, collecting the 16 switch bits.
    Reset1 {
        n: u8,
        v: u16,
        started: bool,
    },
    SwitchSeen,
    Active,
}

#[derive(Clone, Copy, Debug)]
struct Pending {
    apndp: bool,
    read: bool,
    addr: u8,
    ack: u8,
    value: u32,
    flip_parity: bool,
    flip_bit: Option<u8>,
}

/// The model. Implements `SwdPort`.
pub struct SimNrf {
    // ---- the chip ----
    pub flash: Vec<u8>,
    pub uicr: Vec<u8>,
    writes: BTreeMap<u32, u8>,
    pub overwrites: u32,
    powered: bool,
    pub approtect: bool,
    unlock_on_reset: bool,
    erase_until_ns: Option<u64>,
    busy_until_ns: u64,
    nvmc_config: u32,
    pub resets: u32,
    pub ran: bool,
    // ---- debug port ----
    select: u32,
    ctrl_req: u32,
    ctrl_ack_reads: u32,
    sticky_err: bool,
    sticky_wdata: bool,
    rdbuff: u32,
    last_returned: u32,
    tar: u32,
    csw: u32,
    need_dpidr: bool,
    // ---- wire ----
    clk: bool,
    host_drive: Option<bool>,
    tgt_drive: Option<bool>,
    ph: Ph,
    seq: Seq,
    ones: u32,
    zeros_since_reset: u32,
    after_reset: bool,
    pend: Option<Pending>,
    // ---- time and counters ----
    pub now_ns: u64,
    pub half_ns: u64,
    pub clocks: u64,
    pub txn: u64,
    pub contention: u32,
    pub violations: u32,
    pub floating_reads: u32,
    pub transactions_ok: u64,
    // ---- knobs ----
    pub erase_all_ns: u64,
    pub powerup_polls: u32,
    pub flash_word_ns: u64,
    pub reset_drops_dp: bool,
    /// Silicon with the improved APPROTECT (nRF52840 build code F and later): an erase leaves the port open until the
    /// next reset, every reset closes it again unless `UICR.APPROTECT` = 0x5A. Older silicon opens at the first reset
    /// after an erase.
    pub improved_approtect: bool,
    // ---- faults ----
    faults: VecDeque<(u64, Fault)>,
    wait_left: u32,
    tear_next: bool,
    ber: Option<(Rng, u32)>,
    // ---- pins as the host left them ----
    pub parked: bool,
    pub nreset_asserted: bool,
    pub khz: u16,
    pub nreset_pulses: u32,
}

impl Default for SimNrf {
    fn default() -> Self {
        Self::new()
    }
}

impl SimNrf {
    pub fn new() -> Self {
        Self {
            flash: vec![0xFF; FLASH_LEN],
            uicr: vec![0xFF; UICR_LEN],
            writes: BTreeMap::new(),
            overwrites: 0,
            powered: true,
            approtect: false,
            unlock_on_reset: false,
            erase_until_ns: None,
            busy_until_ns: 0,
            nvmc_config: 0,
            resets: 0,
            ran: false,
            select: 0,
            ctrl_req: 0,
            ctrl_ack_reads: 0,
            sticky_err: false,
            sticky_wdata: false,
            rdbuff: 0,
            last_returned: 0,
            tar: 0,
            csw: 0,
            need_dpidr: false,
            clk: false,
            host_drive: None,
            tgt_drive: None,
            ph: Ph::Idle,
            seq: Seq::Jtag,
            ones: 0,
            zeros_since_reset: 0,
            after_reset: false,
            pend: None,
            now_ns: 0,
            half_ns: 500,
            clocks: 0,
            txn: 0,
            contention: 0,
            violations: 0,
            floating_reads: 0,
            transactions_ok: 0,
            erase_all_ns: 295_000_000,
            powerup_polls: 2,
            flash_word_ns: 41_000,
            reset_drops_dp: false,
            improved_approtect: false,
            faults: VecDeque::new(),
            wait_left: 0,
            tear_next: false,
            ber: None,
            parked: true,
            nreset_asserted: false,
            khz: 0,
            nreset_pulses: 0,
        }
    }

    /// A blank chip that arrived locked.
    pub fn locked() -> Self {
        let mut s = Self::new();
        s.approtect = true;
        s
    }

    pub fn power_off(&mut self) {
        self.powered = false;
        self.tgt_drive = None;
        self.ph = Ph::Idle;
    }

    /// Power returns: the debug port and the chip's registers start over, flash and UICR stay.
    pub fn power_on(&mut self) {
        self.powered = true;
        self.reset_dp();
        self.seq = Seq::Jtag;
        self.ph = Ph::Idle;
        self.tgt_drive = None;
        self.nvmc_config = 0;
        self.busy_until_ns = 0;
        self.erase_until_ns = None;
    }

    pub fn is_powered(&self) -> bool {
        self.powered
    }

    /// `Fault`s fire at the transaction `after` from now (0: the next one).
    pub fn schedule(&mut self, after: u64, f: Fault) {
        let at = self.txn + after;
        let pos = self
            .faults
            .iter()
            .position(|(t, _)| *t > at)
            .unwrap_or(self.faults.len());
        self.faults.insert(pos, (at, f));
    }

    pub fn clear_faults(&mut self) {
        self.faults.clear();
        self.wait_left = 0;
        self.tear_next = false;
        self.ber = None;
    }

    /// Random bit errors on the line, one in `one_in` bits, both directions.
    pub fn line_noise(&mut self, seed: u64, one_in: u32) {
        self.ber = Some((Rng::new(seed), one_in));
    }

    pub fn word(&self, addr: u32) -> u32 {
        let a = addr as usize;
        u32::from_le_bytes([
            self.flash[a],
            self.flash[a + 1],
            self.flash[a + 2],
            self.flash[a + 3],
        ])
    }

    pub fn uicr_word(&self, addr: u32) -> u32 {
        let a = (addr - UICR_BASE) as usize;
        u32::from_le_bytes([
            self.uicr[a],
            self.uicr[a + 1],
            self.uicr[a + 2],
            self.uicr[a + 3],
        ])
    }

    /// Sets a flash bit pattern directly (to arrange a state, or to flip a bit after programming).
    pub fn poke_flash(&mut self, addr: u32, bytes: &[u8]) {
        self.flash[addr as usize..addr as usize + bytes.len()].copy_from_slice(bytes);
    }

    pub fn time_ms(&self) -> f64 {
        self.now_ns as f64 / 1e6
    }

    // ---- the chip's registers ----

    fn busy(&self) -> bool {
        self.now_ns < self.busy_until_ns
    }

    fn erase_running(&self) -> bool {
        self.erase_until_ns.is_some_and(|t| self.now_ns < t)
    }

    fn settle_erase(&mut self) {
        if let Some(t) = self.erase_until_ns
            && self.now_ns >= t
        {
            self.erase_until_ns = None;
            self.flash.fill(0xFF);
            self.uicr.fill(0xFF);
            self.writes.clear();
            if self.improved_approtect {
                self.approtect = false;
            } else {
                self.unlock_on_reset = true;
            }
        }
    }

    fn reset_dp(&mut self) {
        self.select = 0;
        self.ctrl_req = 0;
        self.ctrl_ack_reads = 0;
        self.sticky_err = false;
        self.sticky_wdata = false;
        self.rdbuff = 0;
        self.tar = 0;
        self.csw = 0;
    }

    fn chip_reset(&mut self) {
        self.resets += 1;
        self.settle_erase();
        if self.unlock_on_reset && self.erase_until_ns.is_none() {
            self.approtect = false;
            self.unlock_on_reset = false;
        }
        if self.improved_approtect && self.erase_until_ns.is_none() {
            // closed at every reset unless the UICR says HwDisabled
            self.approtect = self.uicr_word(0x1000_1208) != 0x5A;
        }
        self.nvmc_config = 0;
        if self.reset_drops_dp {
            self.ctrl_req = 0;
            self.ctrl_ack_reads = 0;
            self.select = 0;
        }
        // after a reset the core runs whatever is at 0 (the bootloader once flashed)
        self.ran = self.word(0) != 0xFFFF_FFFF || self.word(4) != 0xFFFF_FFFF;
    }

    fn flash_write_word(&mut self, addr: u32, v: u32) {
        let n = self.writes.entry(addr).or_insert(0);
        *n += 1;
        if *n > 2 {
            self.overwrites += 1;
        }
        let mut v = v;
        if self.tear_next {
            self.tear_next = false;
            // power fails mid-word: only some of the bits that should clear have cleared
            v |= 0x5A5A_A5A5;
            self.powered = false;
        }
        let a = addr as usize;
        let cur = self.word(addr);
        self.flash[a..a + 4].copy_from_slice(&(cur & v).to_le_bytes());
        self.busy_until_ns = self.now_ns + self.flash_word_ns;
    }

    fn uicr_write_word(&mut self, addr: u32, v: u32) {
        let a = (addr - UICR_BASE) as usize;
        let cur = self.uicr_word(addr);
        self.uicr[a..a + 4].copy_from_slice(&(cur & v).to_le_bytes());
        self.busy_until_ns = self.now_ns + self.flash_word_ns;
    }

    /// `None`: would stall (WAIT). `Err(())`: bus error.
    fn mem_read(&mut self, addr: u32) -> Result<u32, ()> {
        self.settle_erase();
        match addr {
            0..0x0010_0000 => Ok(self.word(addr & !3)),
            0x1000_0100 => Ok(0x0005_2840),
            0x1000_0104 => Ok(if self.improved_approtect {
                0x4141_4630
            } else {
                0x4141_4430
            }),
            0x1000_010C => Ok(256),
            0x1000_0110 => Ok(1024),
            0x1000_0000..0x1000_1000 => Ok(0),
            UICR_BASE..0x1000_2000 => Ok(self.uicr_word(addr & !3)),
            0x4001_E400 => Ok(u32::from(!self.busy())),
            0x4001_E408 => Ok(u32::from(!self.busy())),
            0x4001_E504 => Ok(self.nvmc_config),
            0x2000_0000..0x2004_0000 => Ok(0),
            _ => Err(()),
        }
    }

    fn mem_write(&mut self, addr: u32, v: u32) -> Result<(), ()> {
        self.settle_erase();
        match addr {
            0..0x0010_0000 => {
                if self.nvmc_config == 1 {
                    self.flash_write_word(addr & !3, v);
                }
                Ok(())
            }
            UICR_BASE..0x1000_2000 => {
                if self.nvmc_config == 1 {
                    self.uicr_write_word(addr & !3, v);
                }
                Ok(())
            }
            0x4001_E504 => {
                self.nvmc_config = v & 3;
                Ok(())
            }
            0x4001_E508 => {
                if self.nvmc_config == 2 && v < FLASH_LEN as u32 && v.is_multiple_of(PAGE) {
                    let a = v as usize;
                    self.flash[a..a + PAGE as usize].fill(0xFF);
                    for w in (v..v + PAGE).step_by(4) {
                        self.writes.remove(&w);
                    }
                    self.busy_until_ns = self.now_ns + 85_000_000;
                }
                Ok(())
            }
            0x4001_E514 => {
                if self.nvmc_config == 2 && v == 1 {
                    self.uicr.fill(0xFF);
                    self.busy_until_ns = self.now_ns + 85_000_000;
                }
                Ok(())
            }
            0xE000_ED0C => {
                if v == 0x05FA_0004 {
                    self.chip_reset();
                }
                Ok(())
            }
            0x2000_0000..0x2004_0000 => Ok(()),
            _ => Err(()),
        }
    }

    // ---- DP / AP register access ----

    fn tar_step(&mut self) {
        if self.csw & 0x30 == 0x10 {
            // auto-increment is only good inside 1 KB: the low ten bits wrap, the rest stay
            self.tar = (self.tar & !0x3FF) | (self.tar.wrapping_add(4) & 0x3FF);
        }
    }

    /// A WAIT because the bus is stalled by the flash controller.
    fn would_stall(&self, apsel: u8, reg: u8) -> bool {
        apsel == 0
            && reg == 0x0C
            && self.busy()
            && matches!(self.tar, 0..0x0010_0000 | UICR_BASE..0x1000_2000)
    }

    fn ap_read(&mut self, apsel: u8, reg: u8) -> Result<u32, ()> {
        match apsel {
            0 => match reg {
                0x00 => Ok(self.csw),
                0x04 => Ok(self.tar),
                0x0C => {
                    let v = match self.mem_read(self.tar & !3) {
                        Ok(v) => v,
                        Err(()) => {
                            self.sticky_err = true;
                            0
                        }
                    };
                    self.tar_step();
                    Ok(v)
                }
                0xFC => Ok(0x2477_0021),
                _ => Ok(0),
            },
            1 => {
                self.settle_erase();
                match reg {
                    0x08 => Ok(u32::from(self.erase_running())),
                    0x0C => Ok(u32::from(!self.approtect)),
                    0xFC => Ok(0x0288_0000),
                    _ => Ok(0),
                }
            }
            _ => Ok(0),
        }
    }

    fn ap_write(&mut self, apsel: u8, reg: u8, v: u32) {
        match apsel {
            0 => match reg {
                0x00 => self.csw = v,
                0x04 => self.tar = v,
                0x0C => {
                    if self.mem_write(self.tar & !3, v).is_err() {
                        self.sticky_err = true;
                    }
                    self.tar_step();
                }
                _ => {}
            },
            1 => match reg {
                0x00 => {
                    if v & 1 == 0 {
                        // reset released: the pulse is over
                        self.chip_reset();
                    }
                }
                0x04 if v & 1 == 1 => {
                    self.erase_until_ns = Some(self.now_ns + self.erase_all_ns);
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn apsel(&self) -> u8 {
        (self.select >> 24) as u8
    }

    fn ctrl_stat(&mut self) -> u32 {
        let mut v = self.ctrl_req & 0x5000_0000;
        if self.ctrl_ack_reads >= self.powerup_polls {
            v |= (self.ctrl_req & 0x1000_0000) << 1; // CDBGPWRUPACK
            v |= (self.ctrl_req & 0x4000_0000) << 1; // CSYSPWRUPACK
        } else if self.ctrl_req != 0 {
            self.ctrl_ack_reads += 1;
        }
        if self.sticky_err {
            v |= 1 << 5;
        }
        if self.sticky_wdata {
            v |= 1 << 7;
        }
        v
    }

    fn powered_up(&self) -> bool {
        self.ctrl_req & 0x5000_0000 == 0x5000_0000 && self.ctrl_ack_reads >= self.powerup_polls
    }

    /// The ACK for a request, and for an OK read its value (the AP read is performed now).
    fn decide(&mut self, apndp: bool, read: bool, addr: u8) -> Pending {
        let mut p = Pending {
            apndp,
            read,
            addr,
            ack: ACK_OK,
            value: 0,
            flip_parity: false,
            flip_bit: None,
        };
        // scheduled faults
        while self.faults.front().is_some_and(|(t, _)| *t <= self.txn) {
            let (_, f) = self.faults.pop_front().expect("front");
            match f {
                Fault::Wait(n) => self.wait_left = n,
                Fault::Fault => {
                    p.ack = ACK_FAULT;
                    self.sticky_err = true;
                }
                Fault::NoAck => p.ack = 0,
                Fault::BadAck(a) => p.ack = a,
                Fault::BadReadParity => p.flip_parity = true,
                Fault::FlipReadBit(b) => p.flip_bit = Some(b),
                Fault::PowerLoss => {
                    self.powered = false;
                }
                Fault::TearNextFlashWrite => self.tear_next = true,
                Fault::FlipRequestBit(_) => {}
            }
        }
        if !self.powered {
            p.ack = 0;
            return p;
        }
        if p.ack != ACK_OK {
            return p;
        }
        if self.wait_left > 0 {
            self.wait_left -= 1;
            p.ack = ACK_WAIT;
            return p;
        }
        if self.need_dpidr && !(read && !apndp && addr == 0) {
            self.violations += 1;
        }
        let apsel = self.apsel();
        if apndp {
            // AP access: needs the power-up, no sticky error, and (AP 0) no APPROTECT
            if !self.powered_up() || self.sticky_err {
                p.ack = ACK_FAULT;
                self.sticky_err = true;
                return p;
            }
            self.settle_erase();
            if apsel == 0 && self.approtect {
                p.ack = ACK_FAULT;
                self.sticky_err = true;
                return p;
            }
            let reg = (((self.select >> 4) & 0xF) as u8) << 4 | addr;
            if self.would_stall(apsel, reg) {
                p.ack = ACK_WAIT;
                return p;
            }
            if read {
                // posted: the host gets the previous result, this one is for the next read
                let new = self.ap_read(apsel, reg).unwrap_or(0);
                p.value = self.rdbuff;
                self.rdbuff = new;
            }
        } else if read {
            p.value = match addr {
                0x0 => {
                    self.need_dpidr = false;
                    0x2BA0_1477
                }
                0x4 => self.ctrl_stat(),
                0x8 => self.last_returned,
                _ => self.rdbuff,
            };
        }
        if read {
            self.last_returned = p.value;
        }
        p
    }

    fn execute_write(&mut self, p: &Pending, v: u32, parity_ok: bool) {
        if !parity_ok {
            self.sticky_wdata = true;
            return;
        }
        if p.apndp {
            let reg = (((self.select >> 4) & 0xF) as u8) << 4 | p.addr;
            let apsel = self.apsel();
            self.ap_write(apsel, reg, v);
        } else {
            match p.addr {
                0x0 => {
                    // ABORT
                    if v & 0x04 != 0 {
                        self.sticky_err = false;
                    }
                    if v & 0x08 != 0 {
                        self.sticky_wdata = false;
                    }
                }
                0x4 => {
                    if self.ctrl_req != v & 0x5000_0000 {
                        self.ctrl_ack_reads = 0;
                    }
                    self.ctrl_req = v & 0x5000_0000;
                }
                0x8 => self.select = v,
                _ => {}
            }
        }
    }

    // ---- the wire ----

    fn line_level(&mut self) -> bool {
        let mut b = match (self.host_drive, self.tgt_drive) {
            (Some(h), Some(_)) => {
                self.contention += 1;
                h
            }
            (Some(h), None) => h,
            (None, Some(t)) => t,
            (None, None) => true,
        };
        if let Some((rng, one_in)) = &mut self.ber
            && rng.next_u32() % *one_in == 0
        {
            b = !b;
        }
        b
    }

    fn on_rising(&mut self) {
        self.clocks += 1;
        if !self.powered {
            return;
        }
        // what the target samples (the host's bit); the target's own driving is read back by the host
        if self.tgt_drive.is_some() && self.host_drive.is_some() {
            self.contention += 1;
        }
        let bit = if self.tgt_drive.is_some() {
            false
        } else {
            self.line_level()
        };
        match self.ph {
            Ph::Idle => self.idle_bit(bit),
            Ph::Hdr { n, bits } => {
                let bits = bits | u8::from(bit) << n;
                if n == 7 {
                    let mut b = bits;
                    if let Some(Fault::FlipRequestBit(k)) = self.faults.front().map(|f| f.1)
                        && self.faults.front().is_some_and(|(t, _)| *t <= self.txn)
                    {
                        b ^= 1 << (k & 7);
                        self.faults.pop_front();
                    }
                    self.ph = match parse_request(b) {
                        Some(_) => {
                            self.pend = Some(Pending {
                                apndp: b >> 1 & 1 == 1,
                                read: b >> 2 & 1 == 1,
                                addr: (b >> 3 & 1) << 2 | (b >> 4 & 1) << 3,
                                ack: 0,
                                value: 0,
                                flip_parity: false,
                                flip_bit: None,
                            });
                            Ph::Trn1
                        }
                        None => Ph::Idle,
                    };
                } else {
                    self.ph = Ph::Hdr { n: n + 1, bits };
                }
            }
            Ph::Trn1 => {
                if self.host_drive.is_some() {
                    self.contention += 1;
                }
                let r = self.pend.take().expect("pending request");
                let d = self.decide(r.apndp, r.read, r.addr);
                self.txn += 1;
                self.pend = Some(d);
                if d.ack == 0 || !self.powered {
                    // silence: the line floats high
                    self.tgt_drive = None;
                    self.ph = Ph::Idle;
                    self.pend = None;
                } else {
                    self.tgt_drive = Some(d.ack & 1 == 1);
                    self.ph = Ph::Ack { i: 1 };
                }
            }
            Ph::Ack { i } => {
                let d = self.pend.expect("pending");
                if i < 3 {
                    self.tgt_drive = Some(d.ack >> i & 1 == 1);
                    self.ph = Ph::Ack { i: i + 1 };
                } else if d.ack == ACK_OK && d.read {
                    let first = d.value ^ d.flip_bit.map_or(0, |b| 1 << (b & 31));
                    self.tgt_drive = Some(first & 1 == 1);
                    self.ph = Ph::DataR { k: 0 };
                } else if d.ack == ACK_OK {
                    self.tgt_drive = None;
                    self.ph = Ph::TrnW;
                } else {
                    self.tgt_drive = None;
                    self.ph = Ph::TrnEnd;
                }
            }
            Ph::DataR { k } => {
                let d = self.pend.expect("pending");
                let v = d.value ^ d.flip_bit.map_or(0, |b| 1 << (b & 31));
                if k < 31 {
                    self.tgt_drive = Some(v >> (k + 1) & 1 == 1);
                    self.ph = Ph::DataR { k: k + 1 };
                } else {
                    // parity of the right data, wrong if asked for (or if a data bit was flipped on the way out)
                    let p = parity32(d.value) ^ d.flip_parity;
                    self.tgt_drive = Some(p);
                    self.ph = Ph::ParR;
                }
            }
            Ph::ParR => {
                self.tgt_drive = None;
                self.ph = Ph::TrnEnd;
                self.transactions_ok += 1;
            }
            Ph::TrnEnd => {
                self.tgt_drive = None;
                self.ph = Ph::Idle;
            }
            Ph::TrnW => {
                self.tgt_drive = None;
                self.ph = Ph::DataW { k: 0, v: 0 };
            }
            Ph::DataW { k, v } => {
                let v = v | u32::from(bit) << k;
                self.ph = if k == 31 {
                    Ph::ParW { v }
                } else {
                    Ph::DataW { k: k + 1, v }
                };
            }
            Ph::ParW { v } => {
                let d = self.pend.take().expect("pending");
                self.execute_write(&d, v, bit == parity32(v));
                self.transactions_ok += 1;
                self.ph = Ph::Idle;
            }
        }
    }

    fn idle_bit(&mut self, bit: bool) {
        if bit {
            self.ones += 1;
        } else {
            let was = self.ones;
            self.ones = 0;
            let _ = was;
        }
        if self.ones >= 50 {
            // a line reset (re-sent every cycle while the line stays high)
            if self.ones == 50 {
                match self.seq {
                    Seq::Jtag | Seq::Reset1 { .. } => {
                        self.seq = Seq::Reset1 {
                            n: 0,
                            v: 0,
                            started: false,
                        };
                    }
                    Seq::SwitchSeen => {
                        self.seq = Seq::Active;
                        self.reset_dp();
                        self.need_dpidr = true;
                        self.after_reset = true;
                        self.zeros_since_reset = 0;
                    }
                    Seq::Active => {
                        self.reset_dp();
                        self.need_dpidr = true;
                        self.after_reset = true;
                        self.zeros_since_reset = 0;
                    }
                }
            }
            return;
        }
        match self.seq {
            Seq::Reset1 { n, v, started } => {
                if !started && bit {
                    return;
                }
                let v = v | u16::from(bit) << n;
                if n == 15 {
                    self.seq = if v == 0xE79E {
                        Seq::SwitchSeen
                    } else {
                        Seq::Jtag
                    };
                } else {
                    self.seq = Seq::Reset1 {
                        n: n + 1,
                        v,
                        started: true,
                    };
                }
            }
            Seq::Active => {
                if !bit {
                    self.zeros_since_reset += 1;
                } else if self.after_reset && self.zeros_since_reset < 2 {
                    // a request that follows a line reset without the two idle cycles: ignored, counted
                    self.violations += 1;
                } else {
                    self.after_reset = false;
                    self.ph = Ph::Hdr { n: 1, bits: 1 };
                    self.ones = 0;
                }
            }
            Seq::Jtag | Seq::SwitchSeen => {}
        }
    }
}

impl SwdPort for SimNrf {
    fn swclk(&mut self, high: bool) {
        self.parked = false;
        if high && !self.clk {
            self.clk = true;
            self.on_rising();
        } else if !high {
            self.clk = false;
        }
    }

    fn swdio_out(&mut self, high: bool) {
        self.parked = false;
        self.host_drive = Some(high);
    }

    fn swdio_release(&mut self) {
        self.host_drive = None;
    }

    fn swdio_read(&mut self) -> bool {
        if !self.powered || (self.tgt_drive.is_none() && self.host_drive.is_none()) {
            self.floating_reads += 1;
        }
        let tgt = self.tgt_drive;
        match (self.host_drive, tgt) {
            (_, Some(t)) => {
                if let Some((rng, one_in)) = &mut self.ber
                    && rng.next_u32() % *one_in == 0
                {
                    return !t;
                }
                t
            }
            (Some(h), None) => h,
            (None, None) => true,
        }
    }

    fn nreset(&mut self, asserted: bool) {
        if asserted && !self.nreset_asserted {
            self.nreset_pulses += 1;
        }
        self.nreset_asserted = asserted;
        if !asserted && self.nreset_pulses > 0 {
            // released: a pin reset is only wired once PSELRESET is written; the model resets either way
            self.chip_reset();
        }
    }

    fn set_clock_khz(&mut self, khz: u16) {
        self.khz = khz;
        self.half_ns = 500_000 / u64::from(khz.max(1));
    }

    fn half_period(&mut self) {
        self.now_ns += self.half_ns;
    }

    fn delay_us(&mut self, us: u32) {
        self.now_ns += u64::from(us) * 1000;
    }

    fn park(&mut self) {
        self.parked = true;
        self.host_drive = None;
        self.clk = false;
        self.nreset_asserted = false;
    }
}

/// Logs what the host puts on SWDIO at every rising edge of SWCLK (`None`: released), and passes everything on.
pub struct Recorder<P: SwdPort> {
    pub inner: P,
    pub bits: Vec<Option<bool>>,
    level: Option<bool>,
    clk: bool,
}

impl<P: SwdPort> Recorder<P> {
    pub fn new(inner: P) -> Self {
        Self {
            inner,
            bits: Vec::new(),
            level: None,
            clk: false,
        }
    }
}

impl<P: SwdPort> SwdPort for Recorder<P> {
    fn swclk(&mut self, high: bool) {
        if high && !self.clk {
            self.bits.push(self.level);
        }
        self.clk = high;
        self.inner.swclk(high);
    }
    fn swdio_out(&mut self, high: bool) {
        self.level = Some(high);
        self.inner.swdio_out(high);
    }
    fn swdio_release(&mut self) {
        self.level = None;
        self.inner.swdio_release();
    }
    fn swdio_read(&mut self) -> bool {
        self.inner.swdio_read()
    }
    fn nreset(&mut self, asserted: bool) {
        self.inner.nreset(asserted);
    }
    fn set_clock_khz(&mut self, khz: u16) {
        self.inner.set_clock_khz(khz);
    }
    fn half_period(&mut self) {
        self.inner.half_period();
    }
    fn delay_us(&mut self, us: u32) {
        self.inner.delay_us(us);
    }
    fn park(&mut self) {
        self.level = None;
        self.clk = false;
        self.inner.park();
    }
}

/// `n` bytes of a test image that is never all ones and has no repeating blocks.
pub fn test_image(n: usize, seed: u32) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2_654_435_761) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 8) as u8
        })
        .collect()
}
