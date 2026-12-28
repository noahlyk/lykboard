//! The ESP32-S3 ROM loader's serial protocol (Espressif's "serial protocol", as `esptool` speaks it to a chip in
//! download mode), for recovering the brain through the F723's UART (ARCHITECTURE.md 5.4): the host builds these
//! packets, the F723 passes the bytes through unchanged (tag-team 0x85).
//!
//! Packets are SLIP framed (`0xC0` ends, `0xC0` / `0xDB` escaped as `0xDB 0xDC` / `0xDB 0xDD`).
//!
//! ```text
//! command:  [0] 0x00 [1] op [2..4] data length [4..8] checksum (data commands only) [8..] data
//! response: [0] 0x01 [1] op [2..4] data length [4..8] value [8..] data, its first two bytes status (0 = ok), error
//! ```
//!
//! (The ESP32's ROM ends a response with 4 status bytes, the S2 / S3 ROMs and the stub with 2; both start with
//! status, error, which is what [`Response`] reads.)

/// SLIP frame end and escapes.
pub const END: u8 = 0xC0;
pub const ESC: u8 = 0xDB;
pub const ESC_END: u8 = 0xDC;
pub const ESC_ESC: u8 = 0xDD;

/// Commands.
pub mod op {
    pub const FLASH_BEGIN: u8 = 0x02;
    pub const FLASH_DATA: u8 = 0x03;
    pub const FLASH_END: u8 = 0x04;
    pub const SYNC: u8 = 0x08;
    pub const WRITE_REG: u8 = 0x09;
    pub const READ_REG: u8 = 0x0A;
    pub const SPI_SET_PARAMS: u8 = 0x0B;
    pub const SPI_ATTACH: u8 = 0x0D;
    pub const CHANGE_BAUDRATE: u8 = 0x0F;
    pub const SPI_FLASH_MD5: u8 = 0x13;
}

/// Data bytes per `FLASH_DATA` packet the ROM loader takes (esptool's `FLASH_WRITE_SIZE` for a ROM).
pub const FLASH_BLOCK: usize = 0x400;
/// The ESP32-S3 flash sector (erase unit).
pub const SECTOR: u32 = 0x1000;

/// The checksum of a data packet's payload: XOR of its bytes over 0xEF.
pub fn checksum(data: &[u8]) -> u32 {
    u32::from(data.iter().fold(0xEFu8, |c, &b| c ^ b))
}

/// SLIP-encode `bytes` (no frame ends) through `out`.
pub fn slip_bytes(bytes: &[u8], out: &mut impl FnMut(u8)) {
    for &b in bytes {
        match b {
            END => {
                out(ESC);
                out(ESC_END);
            }
            ESC => {
                out(ESC);
                out(ESC_ESC);
            }
            _ => out(b),
        }
    }
}

/// One command packet, SLIP framed, through `out`. `parts` are the data, in pieces (the header words and the
/// payload of a `FLASH_DATA`); `checksum` goes in the header (0 except for data commands).
pub fn command(code: u8, parts: &[&[u8]], checksum: u32, out: &mut impl FnMut(u8)) {
    let len: usize = parts.iter().map(|p| p.len()).sum();
    out(END);
    let mut head = [0u8; 8];
    head[1] = code;
    head[2..4].copy_from_slice(&(len as u16).to_le_bytes());
    head[4..8].copy_from_slice(&checksum.to_le_bytes());
    slip_bytes(&head, out);
    for p in parts {
        slip_bytes(p, out);
    }
    out(END);
}

/// `SYNC`: 0x07 0x07 0x12 0x20 then 32 x 0x55.
pub fn sync(out: &mut impl FnMut(u8)) {
    let mut data = [0x55u8; 36];
    data[..4].copy_from_slice(&[0x07, 0x07, 0x12, 0x20]);
    command(op::SYNC, &[&data], 0, out);
}

/// Little-endian words, end to end (`B` = 4 x their count).
fn words<const B: usize>(w: &[u32]) -> [u8; B] {
    let mut out = [0u8; B];
    for (o, v) in out.as_chunks_mut::<4>().0.iter_mut().zip(w) {
        o.copy_from_slice(&v.to_le_bytes());
    }
    out
}

/// `SPI_ATTACH` with the default flash pins (the ROM's form: 4 bytes of pin config, 0, then 4 more).
pub fn spi_attach(out: &mut impl FnMut(u8)) {
    command(op::SPI_ATTACH, &[&[0u8; 8]], 0, out);
}

/// `SPI_SET_PARAMS`: the flash's size, 64 KB blocks, 4 KB sectors, 256-byte pages.
pub fn spi_set_params(total_size: u32, out: &mut impl FnMut(u8)) {
    let w: [u8; 24] = words(&[0, total_size, 0x1_0000, SECTOR, 0x100, 0xFFFF]);
    command(op::SPI_SET_PARAMS, &[&w], 0, out);
}

/// `CHANGE_BAUDRATE` (the ROM's old rate word is 0). The answer comes at the old rate; switch after it.
pub fn change_baud(baud: u32, out: &mut impl FnMut(u8)) {
    let w: [u8; 8] = words(&[baud, 0]);
    command(op::CHANGE_BAUDRATE, &[&w], 0, out);
}

/// How many `FLASH_DATA` blocks `size` bytes take.
pub const fn blocks(size: u32) -> u32 {
    size.div_ceil(FLASH_BLOCK as u32)
}

/// `FLASH_BEGIN`: erase `size` bytes (rounded up to sectors by the ROM) at `offset`, `blocks(size)` packets follow.
/// The S2 / S3 ROMs take a fifth word (encrypted write: 0).
pub fn flash_begin(size: u32, offset: u32, out: &mut impl FnMut(u8)) {
    let w: [u8; 20] = words(&[size, blocks(size), FLASH_BLOCK as u32, offset, 0]);
    command(op::FLASH_BEGIN, &[&w], 0, out);
}

/// `FLASH_DATA` block `seq`: `data` padded with 0xFF to [`FLASH_BLOCK`] (the last block of an image).
pub fn flash_data(seq: u32, data: &[u8], out: &mut impl FnMut(u8)) {
    let mut block = [0xFFu8; FLASH_BLOCK];
    let n = data.len().min(FLASH_BLOCK);
    block[..n].copy_from_slice(&data[..n]);
    let head: [u8; 16] = words(&[FLASH_BLOCK as u32, seq, 0, 0]);
    command(op::FLASH_DATA, &[&head, &block], checksum(&block), out);
}

/// `FLASH_END`: `reboot` false stays in the loader (the F723 then restarts the brain itself).
pub fn flash_end(reboot: bool, out: &mut impl FnMut(u8)) {
    command(op::FLASH_END, &[&u32::from(!reboot).to_le_bytes()], 0, out);
}

/// `WRITE_REG`: `value` into the 32-bit register at `addr` (every bit, no delay after).
pub fn write_reg(addr: u32, value: u32, out: &mut impl FnMut(u8)) {
    let w: [u8; 16] = words(&[addr, value, 0xFFFF_FFFF, 0]);
    command(op::WRITE_REG, &[&w], 0, out);
}

/// The ESP32-S3's RTC watchdog as esptool's `watchdog_reset` sets it to reset the whole chip (`rtc_cntl` 0x98,
/// 0x9C, 0xB0; esp32s3 PAC 0.36): the straps are sampled again, so with GPIO0 released the chip boots from flash
/// with the ROM loader's UART still in place. Write [`RTC_WDT_RESET`] in order; the reset follows about 40 ms later
/// (5000 slow-clock cycles). Registers only: nothing in the flash changes.
pub const RTC_WDT_WPROTECT: u32 = 0x6000_80B0;
pub const RTC_WDT_CONFIG0: u32 = 0x6000_8098;
pub const RTC_WDT_CONFIG1: u32 = 0x6000_809C;
/// The key that unlocks the RTC watchdog's registers.
pub const RTC_WDT_KEY: u32 = 0x50D8_3AA1;
/// Unlock, timeout, enable with a whole-chip reset at stage 0, lock again.
pub const RTC_WDT_RESET: [(u32, u32); 4] = [
    (RTC_WDT_WPROTECT, RTC_WDT_KEY),
    (RTC_WDT_CONFIG1, 5000),
    (RTC_WDT_CONFIG0, (1 << 31) | (5 << 28) | (1 << 8) | 2),
    (RTC_WDT_WPROTECT, 0),
];

/// `SPI_FLASH_MD5` of `size` bytes at `offset`. The ROM answers 32 hex digits before the status bytes
/// ([`Response::md5`]).
pub fn flash_md5(offset: u32, size: u32, out: &mut impl FnMut(u8)) {
    let w: [u8; 16] = words(&[offset, size, 0, 0]);
    command(op::SPI_FLASH_MD5, &[&w], 0, out);
}

/// The ROM's answer to [`flash_md5`], for simulators.
pub fn md5_response(digest: &[u8; 16], out: &mut impl FnMut(u8)) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut p = [0u8; 8 + MD5_HEX + 2];
    p[0] = 0x01;
    p[1] = op::SPI_FLASH_MD5;
    p[2..4].copy_from_slice(&((MD5_HEX + 2) as u16).to_le_bytes());
    for (i, b) in digest.iter().enumerate() {
        p[8 + 2 * i] = HEX[usize::from(b >> 4)];
        p[9 + 2 * i] = HEX[usize::from(b & 15)];
    }
    out(END);
    slip_bytes(&p, out);
    out(END);
}

/// Hex digits of an MD5 in the ROM's answer.
pub const MD5_HEX: usize = 32;

/// A SLIP decoder: bytes in, whole frames out. Bytes outside a frame (the ROM's boot banner) are dropped.
pub struct Slip<const N: usize> {
    buf: [u8; N],
    len: usize,
    in_frame: bool,
    escaped: bool,
    overflow: bool,
}

impl<const N: usize> Default for Slip<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Slip<N> {
    pub const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
            in_frame: false,
            escaped: false,
            overflow: false,
        }
    }

    /// Feed one byte; a whole frame when this byte ended one (an empty frame or one longer than `N` is dropped).
    pub fn feed(&mut self, b: u8) -> Option<&[u8]> {
        if b == END {
            let done = self.in_frame && self.len > 0 && !self.overflow;
            let len = self.len;
            // An END also starts the next frame (esptool frames start and end with one)
            self.in_frame = true;
            self.len = 0;
            self.escaped = false;
            self.overflow = false;
            return done.then(|| &self.buf[..len]);
        }
        if !self.in_frame {
            return None;
        }
        let b = if self.escaped {
            self.escaped = false;
            match b {
                ESC_END => END,
                ESC_ESC => ESC,
                other => other,
            }
        } else if b == ESC {
            self.escaped = true;
            return None;
        } else {
            b
        };
        if self.len == N {
            self.overflow = true;
        } else {
            self.buf[self.len] = b;
            self.len += 1;
        }
        None
    }
}

/// A response packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Response {
    pub op: u8,
    pub value: u32,
    /// 0 = ok
    pub status: u8,
    pub error: u8,
    /// The digits of a successful `SPI_FLASH_MD5`.
    pub md5: Option<[u8; MD5_HEX]>,
}

impl Response {
    /// A frame from the loader as a response (`None`: not a response, or too short).
    pub const fn parse(frame: &[u8]) -> Option<Self> {
        if frame.len() < 10 || frame[0] != 0x01 {
            return None;
        }
        let len = u16::from_le_bytes([frame[2], frame[3]]) as usize;
        if frame.len() < 8 + len || len < 2 {
            return None;
        }
        let mut md5 = None;
        let mut at = 8;
        // The digest comes first, the status after it; a refused command carries the status alone
        if frame[1] == op::SPI_FLASH_MD5 && len >= MD5_HEX + 2 {
            let mut d = [0u8; MD5_HEX];
            let mut i = 0;
            while i < MD5_HEX {
                d[i] = frame[8 + i];
                i += 1;
            }
            md5 = Some(d);
            at += MD5_HEX;
        }
        Some(Self {
            op: frame[1],
            value: u32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]]),
            status: frame[at],
            error: frame[at + 1],
            md5,
        })
    }

    pub const fn ok(&self) -> bool {
        self.status == 0
    }
}

/// A command packet as the loader reads it (for tests and simulators): op, checksum, data.
pub fn parse_command(frame: &[u8]) -> Option<(u8, u32, &[u8])> {
    if frame.len() < 8 || frame[0] != 0x00 {
        return None;
    }
    let len = u16::from_le_bytes([frame[2], frame[3]]) as usize;
    let data = frame.get(8..8 + len)?;
    (frame.len() == 8 + len).then(|| {
        (
            frame[1],
            u32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]]),
            data,
        )
    })
}

/// A response packet, SLIP framed, as the ROM sends it (S3: two status bytes): for simulators.
pub fn response(code: u8, value: u32, status: u8, error: u8, out: &mut impl FnMut(u8)) {
    out(END);
    let mut p = [0u8; 10];
    p[0] = 0x01;
    p[1] = code;
    p[2..4].copy_from_slice(&2u16.to_le_bytes());
    p[4..8].copy_from_slice(&value.to_le_bytes());
    p[8] = status;
    p[9] = error;
    slip_bytes(&p, out);
    out(END);
}
