//! The flash above 16 MB: SPI1 user transactions with the chip's 4-byte-address commands, and the SPI0 cache
//! switched to 4-byte reads so the MMU can map the lexicon. What to send is `steno_brain_core::nor` (host-tested
//! encodings); this is the register work.
//!
//! COMPILED, NOT RUN on a chip (2026-12-28). How it is kept safe while the flash is busy, as `esp-storage` does for
//! the ROM routines: each transaction, and a program or erase up to the end of its busy time, runs from IRAM
//! (`#[ram]`) with interrupts off (`critical_section`), touching only registers and the stack (DRAM), so nothing is
//! fetched through the cache while the chip cannot answer it (the brain runs one core). On top of that the brain
//! only turns 4-byte writes on after a 4-byte read of the partition table matched the ROM's read
//! (`Chip::check_four_byte`), and reads every 4-byte program back.
//!
//! The SPI0 switch follows ESP-IDF's `bootloader_flash_32bits_address_map_enable` and the ROM's
//! `esp_rom_opiflash_cache_mode_config` it calls (disassembled from Espressif's `esp32s3_rev0_rom.elf`): a 32-bit
//! address (`USER1` bit length 31, `CACHE_FCTRL` `CACHE_USR_CMD_4BYTE`) and the 4-byte read command in `USER2`;
//! the dummy clocks are kept (the ROM recomputes them as the 3-byte value plus its extra, the same number). It is
//! made with both caches suspended (ESP-IDF's `Cache_Suspend_*Cache` patch: wait for the cache to be idle).

use esp_hal::peripherals::{EXTMEM, SPI0, SPI1};
use steno_brain_core::nor::{BLOCK, SECTOR, op, spi0 as s0, spi1 as s1, status};

/// CPU cycles per millisecond (`CpuClock::max()`, 240 MHz): the busy timeouts. Slower clocks only wait longer.
const CYCLES_PER_MS: u32 = 240_000;
/// Busy timeouts, twice the datasheet's maximum (W25Q01JV rev E: tPP 3.5 ms, tSE 400 ms, tBE2 2 s).
const PROGRAM_MS: u32 = 10;
const SECTOR_MS: u32 = 800;
const BLOCK_MS: u32 = 4_000;

unsafe extern "C" {
    /// The ROM's flash state (ESP-IDF `esp_rom_spiflash_legacy_data_t *rom_spiflash_legacy_data`).
    static rom_spiflash_legacy_data: *const Legacy;
    fn rom_Cache_Suspend_ICache() -> u32;
    fn Cache_Resume_ICache(autoload: u32);
    fn rom_Cache_Suspend_DCache() -> u32;
    fn Cache_Resume_DCache(autoload: u32);
}

/// ESP-IDF `esp_rom_spiflash_legacy_data_t` (esp32s3 `rom/spi_flash.h`).
#[repr(C)]
struct Legacy {
    /// device id, chip size, block, sector, page size, status mask
    chip: [u32; 6],
    /// Extra dummy clocks per SPI port at the bus speed: [0] SPI0, [1] SPI1
    dummy_len_plus: [u8; 3],
    sig_matrix: u8,
}

/// The extra dummy clocks the ROM gives SPI1 reads at this bus speed, and the chip size it was told.
pub fn rom_flash_state() -> (u32, u32) {
    // SAFETY: the ROM sets this pointer at reset to its own data (DRAM); it is only read.
    unsafe {
        let p = rom_spiflash_legacy_data;
        if p.is_null() {
            (0, 0)
        } else {
            (u32::from((*p).dummy_len_plus[1]), (*p).chip[1])
        }
    }
}

/// SPI1's registers a transaction changes, to put back after it (the ROM routines expect them as they were).
#[derive(Clone, Copy)]
struct Saved {
    ctrl: u32,
    user: u32,
    user1: u32,
    user2: u32,
    fctrl: u32,
    addr: u32,
    mosi: u32,
    miso: u32,
}

/// One SPI1 transaction: `out_words` words from `out` into W0.., run `t`, then `in_words` words of W0.. into
/// `inp`. Interrupts must be off. IRAM, registers and the caller's stack only.
#[esp_hal::ram]
fn transact(
    t: &s1::Transaction,
    out: &[u32; 16],
    out_words: usize,
    inp: &mut [u32; 16],
    in_words: usize,
) {
    let r = SPI1::regs();
    while r.cmd().read().bits() != 0 {}
    let saved = Saved {
        ctrl: r.ctrl().read().bits(),
        user: r.user().read().bits(),
        user1: r.user1().read().bits(),
        user2: r.user2().read().bits(),
        fctrl: r.cache_fctrl().read().bits(),
        addr: r.addr().read().bits(),
        mosi: r.mosi_dlen().read().bits(),
        miso: r.miso_dlen().read().bits(),
    };
    let fctrl = if t.addr_32 {
        saved.fctrl | s1::FCTRL_ADDR_32
    } else {
        saved.fctrl & !s1::FCTRL_ADDR_32
    };
    // SAFETY: SPI1 is the flash controller's software port; nothing else drives it while interrupts are off (the
    // ROM routines run from the same thread, never during this), and every register is put back below.
    unsafe {
        r.ctrl().write(|w| w.bits(s1::CTRL));
        r.user()
            .write(|w| w.bits((saved.user & s1::USER_KEEP) | t.user));
        r.user1().write(|w| w.bits(t.user1));
        r.user2().write(|w| w.bits(t.user2));
        r.cache_fctrl().write(|w| w.bits(fctrl));
        r.addr().write(|w| w.bits(t.addr));
        r.mosi_dlen().write(|w| w.bits(t.mosi_dlen));
        r.miso_dlen().write(|w| w.bits(t.miso_dlen));
        for (reg, &word) in r.w_iter().zip(out.iter()).take(out_words) {
            reg.write(|w| w.bits(word));
        }
        r.cmd().write(|w| w.bits(t.start));
    }
    while r.cmd().read().bits() != 0 {}
    for (reg, word) in r.w_iter().zip(inp.iter_mut()).take(in_words) {
        *word = reg.read().bits();
    }
    // SAFETY: as above, the values read before the transaction
    unsafe {
        r.ctrl().write(|w| w.bits(saved.ctrl));
        r.user().write(|w| w.bits(saved.user));
        r.user1().write(|w| w.bits(saved.user1));
        r.user2().write(|w| w.bits(saved.user2));
        r.cache_fctrl().write(|w| w.bits(saved.fctrl));
        r.addr().write(|w| w.bits(saved.addr));
        r.mosi_dlen().write(|w| w.bits(saved.mosi));
        r.miso_dlen().write(|w| w.bits(saved.miso));
    }
}

/// How a program or erase ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    /// The arguments do not make a transaction (a host-side bug)
    Args,
    /// Write Enable did not set WEL: the chip is not answering, or protected
    NoWriteEnable,
    /// Still busy after the timeout
    Timeout,
}

/// Write Enable, check WEL, run `cmd` (a program or erase), then poll status until the chip is not busy. Returns 0,
/// 1 (no WEL) or 2 (timeout). Interrupts must be off: the chip answers nothing but status until it is done, so
/// nothing may fetch through the cache meanwhile.
#[esp_hal::ram]
fn busy_op(
    wren: &s1::Transaction,
    rdsr: &s1::Transaction,
    cmd: &s1::Transaction,
    words: &[u32; 16],
    n: usize,
    timeout: u32,
) -> u8 {
    let none = [0u32; 16];
    let mut sr = [0u32; 16];
    transact(wren, &none, 0, &mut sr, 0);
    transact(rdsr, &none, 0, &mut sr, 1);
    if sr[0] as u8 & status::WEL == 0 {
        return 1;
    }
    transact(cmd, words, n, &mut sr, 0);
    let start = esp_hal::xtensa_lx::timer::get_cycle_count();
    loop {
        // Read Status answers for the die of the command before it: the program or erase just sent
        transact(rdsr, &none, 0, &mut sr, 1);
        if sr[0] as u8 & status::BUSY == 0 {
            return 0;
        }
        if esp_hal::xtensa_lx::timer::get_cycle_count().wrapping_sub(start) > timeout {
            return 2;
        }
    }
}

fn run_busy(
    cmd: Option<s1::Transaction>,
    words: &[u32; 16],
    n: usize,
    ms: u32,
    dummy: u32,
) -> Result<(), Fail> {
    let wren = s1::transaction(op::WRITE_ENABLE, None, 0, 0, 0, false).ok_or(Fail::Args)?;
    let rdsr = s1::transaction(op::READ_STATUS_1, None, dummy, 0, 1, false).ok_or(Fail::Args)?;
    let cmd = cmd.ok_or(Fail::Args)?;
    match critical_section::with(|_| busy_op(&wren, &rdsr, &cmd, words, n, ms * CYCLES_PER_MS)) {
        0 => Ok(()),
        1 => Err(Fail::NoWriteEnable),
        _ => Err(Fail::Timeout),
    }
}

/// Read up to 64 bytes at `at` (Fast Read with 4-byte address: 8 dummy clocks plus the ROM's extra `dummy`).
pub fn read(at: u32, out: &mut [u8], dummy: u32) -> Result<(), Fail> {
    let t = s1::transaction(op::FAST_READ_4B, Some(at), 8 + dummy, 0, out.len(), false)
        .ok_or(Fail::Args)?;
    let none = [0u32; 16];
    let mut words = [0u32; 16];
    critical_section::with(|_| transact(&t, &none, 0, &mut words, out.len().div_ceil(4)));
    s1::unpack(&words, out);
    Ok(())
}

/// Program up to 64 bytes inside one page at `at`, and wait for it.
pub fn program(at: u32, data: &[u8], dummy: u32) -> Result<(), Fail> {
    let mut words = [0u32; 16];
    let n = s1::pack(data, &mut words);
    let pp = s1::transaction(op::PROGRAM_4B, Some(at), 0, data.len(), 0, true);
    run_busy(pp, &words, n, PROGRAM_MS, dummy)
}

/// Erase the sector or 64 KB block at `at`, and wait for it.
pub fn erase(at: u32, unit: u32, dummy: u32) -> Result<(), Fail> {
    let (code, ms) = match unit {
        SECTOR => (op::SECTOR_ERASE_4B, SECTOR_MS),
        BLOCK => (op::BLOCK_ERASE_4B, BLOCK_MS),
        _ => return Err(Fail::Args),
    };
    let t = s1::transaction(code, Some(at), 0, 0, 0, true);
    run_busy(t, &[0; 16], 0, ms, dummy)
}

/// What the SPI0 switch found and did (for the boot log).
#[derive(Clone, Copy, Debug)]
pub struct CacheSwitch {
    pub ctrl: u32,
    pub user1_before: u32,
    pub user1_after: u32,
    pub fctrl_after: u32,
    pub command: u8,
    pub already: bool,
}

/// Point the SPI0 cache's flash reads at 32-bit addresses with the 4-byte read command of the bus mode the
/// bootloader left. Below 16 MB the same bytes come back (the top address byte is 0); above, the MMU's pages read
/// what is there instead of the bottom 16 MB. Done once, before anything above 16 MB is mapped.
pub fn cache_four_byte() -> Result<CacheSwitch, &'static str> {
    let spi0 = SPI0::regs();
    let ctrl = spi0.ctrl().read().bits();
    let user1 = spi0.user1().read().bits();
    let fctrl = spi0.cache_fctrl().read().bits();
    let command = s0::cache_read_command(ctrl).ok_or("an octal flash bus")?;
    let mut s = CacheSwitch {
        ctrl,
        user1_before: user1,
        user1_after: user1,
        fctrl_after: fctrl,
        command,
        already: s0::is_four_byte(user1, fctrl),
    };
    if !s.already {
        let (u1, u2, fc) = (
            s0::user1_four_byte(user1),
            s0::user2(command),
            fctrl | s0::FCTRL_CMD_4BYTE,
        );
        critical_section::with(|_| switch_cache(u1, u2, fc));
        s.user1_after = spi0.user1().read().bits();
        s.fctrl_after = spi0.cache_fctrl().read().bits();
    }
    Ok(s)
}

/// Both caches suspended (no fetch reaches the flash), SPI0's read set up anew, caches resumed: the code that
/// runs after this, from flash, is the first read with the new command.
#[esp_hal::ram]
fn switch_cache(user1: u32, user2: u32, fctrl: u32) {
    let spi0 = SPI0::regs();
    let extmem = EXTMEM::regs();
    // SAFETY: ROM routines (no flash), with interrupts off; ESP-IDF's patch waits for each cache's state machine to
    // be idle after suspending it. SPI0's registers are written while no cache can use them.
    unsafe {
        let i = rom_Cache_Suspend_ICache();
        while extmem.cache_state().read().icache_state().bits() != 1 {}
        let d = rom_Cache_Suspend_DCache();
        while extmem.cache_state().read().dcache_state().bits() != 1 {}
        spi0.user2().write(|w| w.bits(user2));
        spi0.user1().write(|w| w.bits(user1));
        spi0.cache_fctrl().write(|w| w.bits(fctrl));
        Cache_Resume_DCache(d);
        Cache_Resume_ICache(i);
    }
}
