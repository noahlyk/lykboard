//! The brain's SPI NOR flash below the partitions (W25Q01JV, 128 MB, two 64 MB dies; or W25Q512JV, 64 MB): which
//! commands reach an address, how a read or a write is cut into the chip's transactions, and the read-back after
//! every write above 16 MB.
//!
//! Below 16 MB the brain uses `esp-storage` (the ROM's `esp_rom_spiflash_*` routines, 3-byte addresses: what the
//! dictionary push has always used). At and above 16 MB a 3-byte address cannot say where: the ROM routines would
//! land at the bottom of the flash (the bootloader). There the brain sends the chip's own 4-byte-address commands
//! through SPI1 ([`op`]): Fast Read `0Ch`, Page Program `12h`, Sector Erase `21h`, 64 KB Block Erase `DCh` (Winbond
//! W25Q01JV datasheet rev E, 6.3.4-6.3.5). The chip stays in its power-up 3-byte mode (`B7h` is never sent), so the
//! ROM loader, the bootloader and the ROM routines keep working, and a reset in the middle of anything leaves
//! nothing to undo. The two dies need nothing special: a 4-byte address selects the die, Write Enable goes to both
//! (6.3.3), and Read Status reports the die of the command before it (6.3.2), the program or erase just sent.
//!
//! [`Chip`] routes each access by its address ([`width`]) to a [`Nor`] (the brain's glue: `esp-storage` and its
//! own SPI1 transactions) and reads every 4-byte write back. The register encodings for SPI1 and the SPI0 cache's
//! 4-byte read command ([`spi1`], [`spi0`]) are here so they are tested on the host.

use crate::partitions::THREE_BYTE_LIMIT;

/// A program never crosses a page: the chip wraps inside it.
pub const PAGE: u32 = 256;
pub const SECTOR: u32 = 4096;
pub const BLOCK: u32 = 0x1_0000;
/// SPI1's data buffer (W0-W15): the most one transaction moves.
pub const TRANSACTION: usize = 64;

/// The chip's instructions (W25Q01JV datasheet rev E, tables 6.3.3-6.3.5).
pub mod op {
    pub const WRITE_ENABLE: u8 = 0x06;
    pub const READ_STATUS_1: u8 = 0x05;
    /// Fast Read with 4-byte address: 8 dummy clocks, up to 133 MHz
    pub const FAST_READ_4B: u8 = 0x0C;
    pub const PROGRAM_4B: u8 = 0x12;
    pub const SECTOR_ERASE_4B: u8 = 0x21;
    pub const BLOCK_ERASE_4B: u8 = 0xDC;
    /// The SPI0 cache's reads with 4-byte addresses, one per bus mode ([`super::spi0::cache_read_command`])
    pub const READ_4B: u8 = 0x13;
    pub const DUAL_OUT_4B: u8 = 0x3C;
    pub const QUAD_OUT_4B: u8 = 0x6C;
    pub const DUAL_IO_4B: u8 = 0xBC;
    pub const QUAD_IO_4B: u8 = 0xEC;
}

/// Status register 1.
pub mod status {
    /// A program or erase is running
    pub const BUSY: u8 = 1 << 0;
    /// Write Enable took
    pub const WEL: u8 = 1 << 1;
}

/// The address width an access needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    /// All of it below 16 MB: the ROM routines.
    Three,
    /// Any of it at or above 16 MB: 4-byte commands through SPI1.
    Four,
}

/// The address width of `len` bytes at `at`.
pub const fn width(at: u32, len: u32) -> Width {
    if at as u64 + len as u64 > THREE_BYTE_LIMIT as u64 {
        Width::Four
    } else {
        Width::Three
    }
}

/// The 4-byte erase instruction for an erase unit, `None` for a unit the chip has no instruction for.
pub const fn erase_op(unit: u32) -> Option<u8> {
    match unit {
        SECTOR => Some(op::SECTOR_ERASE_4B),
        BLOCK => Some(op::BLOCK_ERASE_4B),
        _ => None,
    }
}

/// A write or read cut into transactions: `(flash address, start in the data, length)`, each at most
/// [`TRANSACTION`] bytes and, when `paged`, never across a 256-byte page.
#[derive(Clone, Debug)]
pub struct Pieces {
    at: u32,
    done: usize,
    len: usize,
    paged: bool,
}

impl Iterator for Pieces {
    type Item = (u32, usize, usize);

    fn next(&mut self) -> Option<Self::Item> {
        if self.done >= self.len {
            return None;
        }
        let at = self.at.wrapping_add(self.done as u32);
        let mut n = (self.len - self.done).min(TRANSACTION);
        if self.paged {
            n = n.min((PAGE - at % PAGE) as usize);
        }
        let piece = (at, self.done, n);
        self.done += n;
        Some(piece)
    }
}

/// The program transactions for `len` bytes at `at`.
pub const fn program_pieces(at: u32, len: usize) -> Pieces {
    Pieces {
        at,
        done: 0,
        len,
        paged: true,
    }
}

/// The read transactions for `len` bytes at `at`.
pub const fn read_pieces(at: u32, len: usize) -> Pieces {
    Pieces {
        at,
        done: 0,
        len,
        paged: false,
    }
}

/// SPI1 (SPI_MEM1, the flash controller's software port) for one user transaction: the register values, as
/// ESP-IDF's `spimem_flash_ll.h` and `bootloader_flash_execute_command_common` set them on the ESP32-S3 (field
/// positions from the `esp32s3` PAC 0.36).
pub mod spi1 {
    use super::TRANSACTION;

    /// `CMD`: start the user transaction ...
    pub const CMD_USR: u32 = 1 << 18;
    /// ... marked as a program or erase (`SPI_MEM_FLASH_PE`, with `USR`)
    pub const CMD_FLASH_PE: u32 = 1 << 17;
    /// `CTRL` during the transaction: one line for every phase, WP high when idle (as the bootloader does)
    pub const CTRL: u32 = 1 << 21;
    /// `USER`: the phases
    pub const USR_COMMAND: u32 = 1 << 31;
    pub const USR_ADDR: u32 = 1 << 30;
    pub const USR_DUMMY: u32 = 1 << 29;
    pub const USR_MISO: u32 = 1 << 28;
    pub const USR_MOSI: u32 = 1 << 27;
    /// `USER` bits kept from what was there (the clock edge); the rest (the 2- and 4-line write modes, the high
    /// half of the buffer, a clockless dummy) are cleared for the transaction
    pub const USER_KEEP: u32 = 1 << 9;
    /// `CACHE_FCTRL`: 32-bit address (`SPI_MEM_CACHE_USR_CMD_4BYTE` on SPI1; ESP-IDF sets it for a 32-bit address)
    pub const FCTRL_ADDR_32: u32 = 1 << 1;

    /// One transaction's registers.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Transaction {
        pub user: u32,
        pub user1: u32,
        pub user2: u32,
        pub addr: u32,
        /// `MOSI_DLEN` / `MISO_DLEN`: bits - 1 (0 when the phase is off)
        pub mosi_dlen: u32,
        pub miso_dlen: u32,
        /// `CACHE_FCTRL` 32-bit address bit
        pub addr_32: bool,
        /// What starts it in `CMD`
        pub start: u32,
    }

    /// The registers for instruction `op`, an optional 32-bit address, `dummy` clocks, `mosi` bytes out and `miso`
    /// bytes in (each at most [`TRANSACTION`]), `pe` for a program or erase. `None` for a data phase too long.
    pub const fn transaction(
        op: u8,
        addr: Option<u32>,
        dummy: u32,
        mosi: usize,
        miso: usize,
        pe: bool,
    ) -> Option<Transaction> {
        if mosi > TRANSACTION || miso > TRANSACTION || dummy > 64 {
            return None;
        }
        let mut user = USR_COMMAND;
        let mut user1 = 0;
        if addr.is_some() {
            user |= USR_ADDR;
            user1 |= 31 << 26;
        }
        if dummy > 0 {
            user |= USR_DUMMY;
            user1 |= (dummy - 1) & 0x3F;
        }
        if mosi > 0 {
            user |= USR_MOSI;
        }
        if miso > 0 {
            user |= USR_MISO;
        }
        Some(Transaction {
            user,
            user1,
            user2: (7 << 28) | op as u32,
            addr: match addr {
                Some(a) => a,
                None => 0,
            },
            mosi_dlen: if mosi > 0 { (mosi * 8 - 1) as u32 } else { 0 },
            miso_dlen: if miso > 0 { (miso * 8 - 1) as u32 } else { 0 },
            addr_32: addr.is_some(),
            start: if pe { CMD_USR | CMD_FLASH_PE } else { CMD_USR },
        })
    }

    /// Bytes into the W0-W15 words, first byte in the low byte of W0 (what SPI1 sends first). The words used.
    pub fn pack(bytes: &[u8], words: &mut [u32; 16]) -> usize {
        let n = bytes.len().min(TRANSACTION);
        let used = n.div_ceil(4);
        for (i, w) in words.iter_mut().enumerate().take(used) {
            let mut b = [0u8; 4];
            for (j, x) in b.iter_mut().enumerate() {
                *x = bytes.get(i * 4 + j).copied().unwrap_or(0xFF);
            }
            *w = u32::from_le_bytes(b);
        }
        used
    }

    /// The W0-W15 words back into bytes (as [`pack`] laid them out).
    pub fn unpack(words: &[u32; 16], out: &mut [u8]) {
        for (i, b) in out.iter_mut().take(TRANSACTION).enumerate() {
            *b = words[i / 4].to_le_bytes()[i % 4];
        }
    }
}

/// SPI0 (the cache's port to the flash): its reads above 16 MB need a 32-bit address and the 4-byte form of the
/// read command, for the bus mode the bootloader left (ESP-IDF `bootloader_flash_32bits_address_map_enable`, which
/// the bootloader espflash writes is not built with: `BOOTLOADER_CACHE_32BIT_ADDR_QUAD_FLASH`). The dummy clocks of
/// each 4-byte read equal its 3-byte form's (datasheet 6.3.5; ESP-IDF's table agrees), so they stay as set.
pub mod spi0 {
    use super::op;

    /// `CTRL` read-mode bits.
    pub const FASTRD_MODE: u32 = 1 << 13;
    pub const FREAD_DUAL: u32 = 1 << 14;
    pub const FREAD_QUAD: u32 = 1 << 20;
    pub const FREAD_DIO: u32 = 1 << 23;
    pub const FREAD_QIO: u32 = 1 << 24;
    /// Octal command, address, data (bits 4-9): an octal flash, not this board's
    pub const OCTAL: u32 = 0x3F << 4;
    /// `CACHE_FCTRL`: `SPI_MEM_CACHE_USR_CMD_4BYTE`, read flash with 32-bit addresses
    pub const FCTRL_CMD_4BYTE: u32 = 1 << 1;
    /// `USER1`'s address length field (bits 26-31: bits - 1)
    const ADDR_BITLEN: u32 = 0x3F << 26;

    /// The 4-byte read instruction for the read mode in `ctrl` (ESP-IDF `bootloader_flash_get_spi_mode`'s order),
    /// `None` on an octal bus.
    pub const fn cache_read_command(ctrl: u32) -> Option<u8> {
        if ctrl & OCTAL != 0 {
            None
        } else if ctrl & FREAD_QIO != 0 {
            Some(op::QUAD_IO_4B)
        } else if ctrl & FREAD_QUAD != 0 {
            Some(op::QUAD_OUT_4B)
        } else if ctrl & FREAD_DIO != 0 {
            Some(op::DUAL_IO_4B)
        } else if ctrl & FREAD_DUAL != 0 {
            Some(op::DUAL_OUT_4B)
        } else if ctrl & FASTRD_MODE != 0 {
            Some(op::FAST_READ_4B)
        } else {
            Some(op::READ_4B)
        }
    }

    /// `USER1` with a 32-bit address, the dummy clocks as they were.
    pub const fn user1_four_byte(user1: u32) -> u32 {
        (user1 & !ADDR_BITLEN) | (31 << 26)
    }

    /// `USER2` for command `op` (8 bits).
    pub const fn user2(op: u8) -> u32 {
        (7 << 28) | op as u32
    }

    /// Whether `USER1` and `CACHE_FCTRL` already read with 32-bit addresses.
    pub const fn is_four_byte(user1: u32, cache_fctrl: u32) -> bool {
        user1 & ADDR_BITLEN == 31 << 26 && cache_fctrl & FCTRL_CMD_4BYTE != 0
    }
}

/// The raw chip at flash addresses, as the brain's glue drives it.
pub trait Nor {
    /// 3-byte reads (the ROM routines): 4-aligned `at` and length, below 16 MB.
    fn read3(&mut self, at: u32, out: &mut [u8]) -> Result<(), ()>;
    /// 3-byte program: 4-aligned `at` and length, below 16 MB, onto erased flash.
    fn program3(&mut self, at: u32, data: &[u8]) -> Result<(), ()>;
    /// 3-byte erase of a [`SECTOR`] or [`BLOCK`] at `at` (aligned), below 16 MB.
    fn erase3(&mut self, at: u32, unit: u32) -> Result<(), ()>;
    /// One 4-byte read transaction: at most [`TRANSACTION`] bytes, any alignment.
    fn read4(&mut self, at: u32, out: &mut [u8]) -> Result<(), ()>;
    /// One 4-byte program: at most [`TRANSACTION`] bytes inside one page, then waits until the chip is done.
    fn program4(&mut self, at: u32, data: &[u8]) -> Result<(), ()>;
    /// One 4-byte erase of a [`SECTOR`] or [`BLOCK`] (aligned), then waits until the chip is done.
    fn erase4(&mut self, at: u32, unit: u32) -> Result<(), ()>;
}

/// A word-aligned buffer for the ROM routines (`esp-storage` copies an unaligned slice through 4 KB of stack).
#[repr(align(4))]
struct Aligned([u8; 256]);

/// Reads, writes and erases at flash addresses, each by the commands its address needs.
pub struct Chip<N> {
    pub nor: N,
    four_byte: bool,
}

impl<N: Nor> Chip<N> {
    /// 4-byte commands stay off until [`Chip::check_four_byte`] passes.
    pub const fn new(nor: N) -> Self {
        Self {
            nor,
            four_byte: false,
        }
    }

    /// Whether reads and writes at or above 16 MB are possible.
    pub const fn four_byte(&self) -> bool {
        self.four_byte
    }

    /// Check the 4-byte read against the ROM's 3-byte read of the same 64 bytes at `at` (below 16 MB: the partition
    /// table is a good place, never blank). On a match, and only then, 4-byte commands are used above 16 MB: a
    /// transaction set up wrong reads wrong here before it writes anywhere. Returns the outcome.
    pub fn check_four_byte(&mut self, at: u32) -> bool {
        let mut want = Aligned([0; 256]);
        let mut got = [0u8; TRANSACTION];
        let n = TRANSACTION;
        self.four_byte = width(at, n as u32) == Width::Three
            && at.is_multiple_of(4)
            && self.nor.read3(at, &mut want.0[..n]).is_ok()
            && self.nor.read4(at, &mut got).is_ok()
            && want.0[..n] == got
            // Blank (or a bus that reads all ones or zeros) proves nothing
            && got.iter().any(|&b| b != got[0]);
        self.four_byte
    }

    /// Read `out.len()` bytes at `at`.
    pub fn read(&mut self, at: u32, out: &mut [u8]) -> Result<(), ()> {
        match width(at, out.len() as u32) {
            Width::Four => {
                if !self.four_byte {
                    return Err(());
                }
                for (a, from, n) in read_pieces(at, out.len()) {
                    self.nor.read4(a, &mut out[from..from + n])?;
                }
            }
            Width::Three => {
                // Whole words from the word below `at`, through an aligned buffer
                let start = at & !3;
                let skip = (at - start) as usize;
                let mut buf = Aligned([0; 256]);
                let mut done = 0usize;
                let mut from = start;
                while done < out.len() {
                    let lead = if done == 0 { skip } else { 0 };
                    let take = (out.len() - done).min(256 - lead);
                    let n = (lead + take).div_ceil(4) * 4;
                    self.nor.read3(from, &mut buf.0[..n])?;
                    out[done..done + take].copy_from_slice(&buf.0[lead..lead + take]);
                    done += take;
                    from += n as u32;
                }
            }
        }
        Ok(())
    }

    /// Program `data` at `at` onto erased flash. Below 16 MB `at` must be 4-aligned (the last word is padded with
    /// erased bytes); above, any address, and every piece is read back: a byte that did not take fails the write.
    pub fn write(&mut self, at: u32, data: &[u8]) -> Result<(), ()> {
        match width(at, data.len() as u32) {
            Width::Four => {
                if !self.four_byte {
                    return Err(());
                }
                let mut back = [0u8; TRANSACTION];
                for (a, from, n) in program_pieces(at, data.len()) {
                    let piece = &data[from..from + n];
                    self.nor.program4(a, piece)?;
                    self.nor.read4(a, &mut back[..n])?;
                    if back[..n] != *piece {
                        return Err(());
                    }
                }
            }
            Width::Three => {
                if !at.is_multiple_of(4) {
                    return Err(());
                }
                let mut buf = Aligned([0xFF; 256]);
                for (i, chunk) in data.chunks(256).enumerate() {
                    let n = chunk.len().div_ceil(4) * 4;
                    buf.0[..n].fill(0xFF);
                    buf.0[..chunk.len()].copy_from_slice(chunk);
                    self.nor.program3(at + (i * 256) as u32, &buf.0[..n])?;
                }
            }
        }
        Ok(())
    }

    /// Erase the [`SECTOR`] or [`BLOCK`] at `at` (aligned to it).
    pub fn erase(&mut self, at: u32, unit: u32) -> Result<(), ()> {
        if erase_op(unit).is_none() || !at.is_multiple_of(unit) {
            return Err(());
        }
        match width(at, unit) {
            Width::Four if self.four_byte => self.nor.erase4(at, unit),
            Width::Four => Err(()),
            Width::Three => self.nor.erase3(at, unit),
        }
    }
}
