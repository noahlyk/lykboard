//! Writing above 16 MB (`steno_brain_core::nor`, `store`): how accesses are cut into the chip's transactions and
//! which commands reach which address, and a lexicon push through the updater and through the whole link (host
//! reports -> the F723's tag-team handler -> SPI link frames -> the brain's session -> a simulated W25Q01JV), on
//! both partition tables. The simulated chip panics on a 3-byte command above 16 MB (on the real chip it would land
//! at the bottom of the flash), on a 4-byte program longer than SPI1's buffer or across a page, and programs NOR
//! style (bits only go to 0).

#![allow(clippy::cast_possible_truncation)]

use std::collections::HashMap;
use steno_brain_core::nor::{
    self, BLOCK, Chip, Nor, PAGE, SECTOR, TRANSACTION, Width, op, program_pieces, read_pieces,
    spi0, spi1, width,
};
use steno_brain_core::partitions::{
    BOOT_END, FLASH_64MB, FLASH_128MB, OVERLAY, Parts, Region, may_write,
};
use steno_brain_core::session::{Identity, Session};
use steno_brain_core::steno::{Brain, Solver};
use steno_brain_core::store::{Activate, Store};
use steno_brain_core::update::{Flash, Updater};
use steno_engine::dict::{Builder, PackedDict};
use steno_engine::layout::Layout;
use steno_hands::link::HandsLink;
use steno_hands::tagteam::TagTeam;
use steno_protocol::link::{FRAME_LEN, Part, ack};
use steno_protocol::tagteam::{BrainUpdate, UPDATE_DATA, UpdateOp, UpdateReply, cmd, status};

const MB: u32 = 1 << 20;

// ---- Cutting and encoding ----

#[test]
fn an_access_needs_4_byte_commands_when_any_byte_is_at_or_above_16_mb() {
    assert_eq!(width(0, 16 * MB), Width::Three);
    assert_eq!(width(16 * MB - 4, 4), Width::Three);
    assert_eq!(width(16 * MB - 4, 5), Width::Four);
    assert_eq!(width(16 * MB, 1), Width::Four);
    assert_eq!(width(0x300_0000, 64), Width::Four);
    // No overflow at the top of the address space
    assert_eq!(width(u32::MAX, 16), Width::Four);
}

#[test]
fn programs_are_cut_at_64_bytes_and_never_cross_a_page() {
    // A link chunk of 224 bytes starting 200 bytes into a page
    let at = 0x300_0000 + 200;
    let pieces: Vec<_> = program_pieces(at, 224).collect();
    assert_eq!(
        pieces,
        vec![
            (at, 0, 56),
            (0x300_0100, 56, 64),
            (0x300_0140, 120, 64),
            (0x300_0180, 184, 40)
        ]
    );
    for at in [0x100_0000u32, 0x100_0001, 0x100_00FF, 0x3FF_FFC3] {
        for len in [0usize, 1, 63, 64, 65, 255, 256, 257, 1000] {
            let mut next = 0;
            for (a, from, n) in program_pieces(at, len) {
                assert_eq!(from, next, "pieces are contiguous");
                assert_eq!(a, at + from as u32);
                assert!(n > 0 && n <= TRANSACTION);
                assert_eq!(a / PAGE, (a + n as u32 - 1) / PAGE, "inside one page");
                next += n;
            }
            assert_eq!(next, len);
        }
    }
    // Reads only care about the buffer
    let r: Vec<_> = read_pieces(0x300_00F0, 100).collect();
    assert_eq!(r, vec![(0x300_00F0, 0, 64), (0x300_0130, 64, 36)]);
}

#[test]
fn erase_units_have_their_4_byte_instructions() {
    assert_eq!(nor::erase_op(SECTOR), Some(op::SECTOR_ERASE_4B));
    assert_eq!(nor::erase_op(BLOCK), Some(op::BLOCK_ERASE_4B));
    assert_eq!(nor::erase_op(0x8000), None);
    assert_eq!(
        (
            op::PROGRAM_4B,
            op::SECTOR_ERASE_4B,
            op::BLOCK_ERASE_4B,
            op::FAST_READ_4B
        ),
        (0x12, 0x21, 0xDC, 0x0C)
    );
}

#[test]
fn spi1_transactions_are_encoded_as_esp_idf_does() {
    // Page program, 4-byte address, 64 bytes out, a program
    let t = spi1::transaction(op::PROGRAM_4B, Some(0x300_0100), 0, 64, 0, true).unwrap();
    assert_eq!(t.user, spi1::USR_COMMAND | spi1::USR_ADDR | spi1::USR_MOSI);
    assert_eq!(t.user1, 31 << 26);
    assert_eq!(t.user2, (7 << 28) | 0x12);
    assert_eq!(t.addr, 0x300_0100);
    assert_eq!((t.mosi_dlen, t.miso_dlen), (511, 0));
    assert!(t.addr_32);
    assert_eq!(t.start, spi1::CMD_USR | spi1::CMD_FLASH_PE);
    // Fast read: 8 dummy clocks plus the ROM's extra one at speed, 64 bytes in
    let t = spi1::transaction(op::FAST_READ_4B, Some(0x400_0000), 9, 0, 64, false).unwrap();
    assert_eq!(
        t.user,
        spi1::USR_COMMAND | spi1::USR_ADDR | spi1::USR_DUMMY | spi1::USR_MISO
    );
    assert_eq!(t.user1, (31 << 26) | 8);
    assert_eq!((t.mosi_dlen, t.miso_dlen), (0, 511));
    assert_eq!(t.start, spi1::CMD_USR);
    // Read status: no address, 8 bits in; write enable: the instruction alone
    let t = spi1::transaction(op::READ_STATUS_1, None, 0, 0, 1, false).unwrap();
    assert_eq!(t.user, spi1::USR_COMMAND | spi1::USR_MISO);
    assert_eq!((t.user1, t.miso_dlen, t.addr_32), (0, 7, false));
    let t = spi1::transaction(op::WRITE_ENABLE, None, 0, 0, 0, false).unwrap();
    assert_eq!(t.user, spi1::USR_COMMAND);
    // More than the buffer holds is refused
    assert!(spi1::transaction(op::PROGRAM_4B, Some(0), 0, 65, 0, true).is_none());
}

#[test]
fn bytes_go_into_the_spi1_buffer_low_byte_first() {
    let mut w = [0u32; 16];
    assert_eq!(spi1::pack(&[1, 2, 3, 4, 5], &mut w), 2);
    assert_eq!(w[0], 0x0403_0201);
    // The last word padded with erased bytes (programming 0xFF changes nothing)
    assert_eq!(w[1], 0xFFFF_FF05);
    let bytes: Vec<u8> = (0..64).collect();
    assert_eq!(spi1::pack(&bytes, &mut w), 16);
    let mut back = [0u8; 64];
    spi1::unpack(&w, &mut back);
    assert_eq!(&back[..], &bytes[..]);
}

#[test]
fn the_cache_reads_with_the_4_byte_form_of_its_bus_mode() {
    use spi0::{FASTRD_MODE, FREAD_DIO, FREAD_DUAL, FREAD_QIO, FREAD_QUAD, OCTAL};
    assert_eq!(
        spi0::cache_read_command(FREAD_DIO | FASTRD_MODE),
        Some(0xBC)
    );
    assert_eq!(
        spi0::cache_read_command(FREAD_QIO | FASTRD_MODE),
        Some(0xEC)
    );
    assert_eq!(
        spi0::cache_read_command(FREAD_QUAD | FASTRD_MODE),
        Some(0x6C)
    );
    assert_eq!(
        spi0::cache_read_command(FREAD_DUAL | FASTRD_MODE),
        Some(0x3C)
    );
    assert_eq!(spi0::cache_read_command(FASTRD_MODE), Some(0x0C));
    assert_eq!(spi0::cache_read_command(0), Some(0x13));
    assert_eq!(spi0::cache_read_command(OCTAL | FREAD_QIO), None);
    // The address becomes 32 bits, the dummy clocks stay (DIO at speed: 4 + 1)
    let user1 = (23 << 26) | 4;
    assert_eq!(spi0::user1_four_byte(user1), (31 << 26) | 4);
    assert!(!spi0::is_four_byte(user1, 0));
    assert!(spi0::is_four_byte(
        spi0::user1_four_byte(user1),
        spi0::FCTRL_CMD_4BYTE
    ));
    assert_eq!(spi0::user2(0xBC), 0x7000_00BC);
}

// ---- Where a write may go ----

fn parts(table: &[steno_brain_core::partitions::Partition], capacity: u32) -> Parts {
    let mut p = Parts::default();
    for e in table {
        let r = Region::new(
            e.offset,
            steno_brain_core::partitions::fitted(e.offset, e.size, capacity),
        );
        p.table.push(r);
        match e.name {
            "dict" => p.dict = Some(r),
            "lexicon" => p.lexicon = Some(r),
            "overlay" => p.overlay = Some(r),
            "ota_0" => p.apps[0] = Some(r),
            "ota_1" => p.apps[1] = Some(r),
            _ => {}
        }
    }
    p
}

#[test]
fn a_write_stays_inside_its_partition_and_clear_of_the_others() {
    let p = parts(FLASH_128MB, 128 * MB);
    assert_eq!(p.place(Part::Lexicon, 0, 4096), Some(0x300_0000));
    assert_eq!(
        p.place(Part::Lexicon, 0x500_0000 - 4096, 4096),
        Some(0x7FF_F000)
    );
    // Past its end
    assert_eq!(p.place(Part::Lexicon, 0x500_0000 - 4095, 4096), None);
    assert_eq!(p.place(Part::Lexicon, u32::MAX, 1), None);
    // The image goes to the slot not running
    assert_eq!(p.place(Part::Image, 0, 4), Some(0x2A_0000));
    // A table that puts the lexicon over the app slots and the dictionary: refused
    let mut bad = p.clone();
    bad.lexicon = Some(Region::new(0x20_0000, 0x500_0000));
    bad.table.push(bad.lexicon.unwrap());
    assert_eq!(bad.place(Part::Lexicon, 0, 4096), None);
    assert_eq!(bad.place(Part::Lexicon, 0x1000, 4096), None);
    // ... and one over the bootloader
    let boot = Region::new(0, 0x100_0000);
    assert!(!may_write(boot, &[boot], 0x8000, 16));
    assert!(!may_write(boot, &[boot], BOOT_END - 4, 8));
    assert!(may_write(boot, &[boot], BOOT_END, 8));
    // The overlay, listed or not
    assert_eq!(p.overlay_place(0, 4096), Some(OVERLAY.0));
    assert_eq!(p.overlay_place(OVERLAY.1 - 4095, 4096), None);
}

#[test]
fn without_4_byte_commands_only_what_lies_below_16_mb_can_be_written() {
    let p = parts(FLASH_128MB, 128 * MB);
    assert_eq!(p.capacity(Part::Dict, false), 0xAE_0000);
    assert_eq!(p.capacity(Part::Dict, true), 0x2AE_0000);
    assert_eq!(p.capacity(Part::Lexicon, false), 0);
    assert_eq!(p.capacity(Part::Lexicon, true), 0x500_0000);
    let p = parts(FLASH_64MB, 64 * MB);
    assert_eq!(p.capacity(Part::Lexicon, true), 0x300_0000);
    // The 128 MB table on a 64 MB chip: the lexicon cut to what is there
    let p = parts(FLASH_128MB, 64 * MB);
    assert_eq!(p.capacity(Part::Lexicon, true), 16 * MB);
}

// ---- A W25Q01JV in RAM ----

#[derive(Default)]
struct SimNor {
    size: u32,
    /// 4 KB sectors that have been touched; the rest reads erased
    sectors: HashMap<u32, Vec<u8>>,
    ops3: usize,
    ops4: usize,
    erases4: Vec<(u32, u32)>,
    /// A cell whose bits do not go to 0 (a worn cell)
    stuck: Option<u32>,
    /// SPI1 set up wrong: 4-byte reads come from the wrong place
    read4_off_by: u32,
    activated: Vec<u8>,
}

impl SimNor {
    fn new(size: u32) -> Self {
        let mut s = Self {
            size,
            ..Self::default()
        };
        // The partition table is not blank (the 4-byte check reads it)
        let table: Vec<u8> = (0..256u32).map(|i| (i * 37 + 5) as u8).collect();
        s.raw_write(0x8000, &table);
        s
    }

    fn byte(&self, a: u32) -> u8 {
        assert!(a < self.size, "{a:#x} is past the chip");
        self.sectors
            .get(&(a / SECTOR))
            .map_or(0xFF, |s| s[(a % SECTOR) as usize])
    }

    fn raw_write(&mut self, at: u32, data: &[u8]) {
        for (i, &b) in data.iter().enumerate() {
            let a = at + i as u32;
            assert!(a < self.size, "{a:#x} is past the chip");
            let s = self
                .sectors
                .entry(a / SECTOR)
                .or_insert_with(|| vec![0xFF; SECTOR as usize]);
            let keep = if self.stuck == Some(a) { 0xFF } else { 0 };
            s[(a % SECTOR) as usize] &= b | keep;
        }
    }

    fn fill(&mut self, at: u32, unit: u32) {
        assert!(at.is_multiple_of(unit) && at + unit <= self.size);
        for s in at / SECTOR..(at + unit) / SECTOR {
            self.sectors.remove(&s);
        }
    }

    fn bytes(&self, at: u32, len: usize) -> Vec<u8> {
        (0..len as u32).map(|i| self.byte(at + i)).collect()
    }

    fn three(at: u32, len: usize) {
        assert!(
            u64::from(at) + len as u64 <= 16 << 20,
            "a 3-byte command at {at:#x}: it would land at {:#x}",
            at & 0xFF_FFFF
        );
    }
}

impl Nor for SimNor {
    fn read3(&mut self, at: u32, out: &mut [u8]) -> Result<(), ()> {
        Self::three(at, out.len());
        assert!(at.is_multiple_of(4) && out.len().is_multiple_of(4));
        self.ops3 += 1;
        out.copy_from_slice(&self.bytes(at, out.len()));
        Ok(())
    }
    fn program3(&mut self, at: u32, data: &[u8]) -> Result<(), ()> {
        Self::three(at, data.len());
        assert!(at.is_multiple_of(4) && data.len().is_multiple_of(4));
        self.ops3 += 1;
        self.raw_write(at, data);
        Ok(())
    }
    fn erase3(&mut self, at: u32, unit: u32) -> Result<(), ()> {
        Self::three(at, unit as usize);
        self.ops3 += 1;
        self.fill(at, unit);
        Ok(())
    }
    fn read4(&mut self, at: u32, out: &mut [u8]) -> Result<(), ()> {
        assert!(out.len() <= TRANSACTION);
        self.ops4 += 1;
        out.copy_from_slice(&self.bytes(at + self.read4_off_by, out.len()));
        Ok(())
    }
    fn program4(&mut self, at: u32, data: &[u8]) -> Result<(), ()> {
        assert!(
            !data.is_empty() && data.len() <= TRANSACTION,
            "SPI1 holds 64 bytes"
        );
        assert_eq!(
            at / PAGE,
            (at + data.len() as u32 - 1) / PAGE,
            "a program across a page wraps"
        );
        self.ops4 += 1;
        self.raw_write(at, data);
        Ok(())
    }
    fn erase4(&mut self, at: u32, unit: u32) -> Result<(), ()> {
        self.ops4 += 1;
        self.erases4.push((at, unit));
        self.fill(at, unit);
        Ok(())
    }
}

impl Activate for SimNor {
    fn activate_slot(&mut self, slot: u8) -> Result<(), ()> {
        self.activated.push(slot);
        Ok(())
    }
}

fn store(table: &[steno_brain_core::partitions::Partition], size: u32) -> Store<SimNor> {
    let mut chip = Chip::new(SimNor::new(size));
    assert!(chip.check_four_byte(0x8000));
    Store::new(parts(table, size), chip)
}

fn image(n: usize, seed: u32) -> Vec<u8> {
    (0..n as u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) ^ seed ^ (i >> 9)) as u8)
        .collect()
}

/// Begin, 224-byte chunks (what the F723 gathers into a link frame), commit.
fn push(s: &mut Store<SimNor>, part: Part, data: &[u8], version: u32) -> u8 {
    let mut u = Updater::new();
    let crc = steno_protocol::crc::crc32(data);
    let code = u.begin(s, part, data.len() as u32, crc, version);
    if code != ack::OK {
        return code;
    }
    let mut at = 0;
    for c in data.chunks(224) {
        let code = u.chunk(s, part, at, c);
        if code != ack::OK {
            return code;
        }
        at += c.len() as u32;
    }
    u.commit(s, part)
}

#[test]
fn a_lexicon_push_lands_at_its_partition_above_16_mb_on_both_tables() {
    for (table, size, at) in [
        (FLASH_128MB, 128 * MB, 0x300_0000),
        (FLASH_64MB, 64 * MB, 0x100_0000),
    ] {
        let mut s = store(table, size);
        let ops3 = s.chip.borrow().nor.ops3;
        // 1.3 MB: 20 whole blocks and a tail of sectors
        let data = image(1_310_000, 3);
        assert_eq!(push(&mut s, Part::Lexicon, &data, 9), ack::OK);
        let chip = s.chip.borrow();
        assert_eq!(chip.nor.bytes(at, data.len()), data);
        // No 3-byte command for any of it, nothing below 16 MB touched but the table
        assert_eq!(chip.nor.ops3, ops3);
        assert!(chip.nor.sectors.keys().all(|&k| k == 8 || k >= at / SECTOR));
        // Block erases where the image covers a whole block, sectors for the tail
        let blocks = chip.nor.erases4.iter().filter(|e| e.1 == BLOCK).count();
        let sectors = chip.nor.erases4.iter().filter(|e| e.1 == SECTOR).count();
        assert_eq!(blocks, 1_310_000 / BLOCK as usize);
        // ... and one more: the bank's last sector, for its generation (`partitions::Home`)
        assert_eq!(
            sectors,
            (1_310_000 % BLOCK as usize).div_ceil(SECTOR as usize) + 1
        );
        assert_eq!(chip.nor.erases4[0], (at, BLOCK));
    }
}

#[test]
fn a_dictionary_across_16_mb_goes_out_in_3_byte_commands_below_and_4_byte_above() {
    let mut s = store(FLASH_128MB, 128 * MB);
    // From 0x520000: 11 MB ends past 16 MB (10.9 MB fit below)
    let data = image(11 * MB as usize, 5);
    assert_eq!(push(&mut s, Part::Dict, &data, 4), ack::OK);
    let chip = s.chip.borrow();
    assert_eq!(chip.nor.bytes(0x52_0000, data.len()), data);
    assert!(chip.nor.ops3 > 0 && chip.nor.ops4 > 0);
    // The first 4-byte erase is the block at 16 MB
    assert_eq!(chip.nor.erases4[0], (16 * MB, BLOCK));
}

#[test]
fn the_dictionary_push_and_the_overlay_below_16_mb_use_the_rom_routines_only() {
    let mut s = store(FLASH_128MB, 128 * MB);
    let ops4 = s.chip.borrow().nor.ops4;
    let data = image(300_000, 8);
    assert_eq!(push(&mut s, Part::Dict, &data, 4), ack::OK);
    assert_eq!(s.overlay_len(), OVERLAY.1);
    s.overlay_erase(0).unwrap();
    s.overlay_write(8, &[1, 2, 3, 4]).unwrap();
    let mut back = [0u8; 6];
    s.overlay_read(6, &mut back).unwrap();
    assert_eq!(back, [0xFF, 0xFF, 1, 2, 3, 4]);
    // An unaligned overlay write is refused (the ROM routines take words)
    assert!(s.overlay_write(6, &[1, 2, 3, 4]).is_err());
    assert_eq!(s.chip.borrow().nor.ops4, ops4);
    assert_eq!(s.chip.borrow().nor.bytes(0x52_0000, data.len()), data);
}

#[test]
fn without_the_4_byte_check_the_lexicon_is_refused_before_anything_is_erased() {
    let mut nor = SimNor::new(128 * MB);
    nor.read4_off_by = 4;
    let mut chip = Chip::new(nor);
    // SPI1 set up wrong reads the table shifted: no 4-byte writes
    assert!(!chip.check_four_byte(0x8000));
    let mut s = Store::new(parts(FLASH_128MB, 128 * MB), chip);
    assert!(!s.writable(Part::Lexicon));
    assert_eq!(push(&mut s, Part::Lexicon, &[1; 100], 1), ack::UNSUPPORTED);
    // A dictionary only up to 16 MB
    assert_eq!(s.capacity(Part::Dict), 0xAE_0000);
    assert_eq!(
        push(&mut s, Part::Dict, &image(11 << 20, 1), 1),
        ack::TOO_BIG
    );
    assert_eq!(s.chip.borrow().nor.erases4.len(), 0);
    // A blank table proves nothing either
    let mut blank = Chip::new(SimNor {
        size: 128 * MB,
        ..SimNor::default()
    });
    assert!(!blank.check_four_byte(0x8000));
}

#[test]
fn a_byte_that_does_not_take_fails_its_chunk_at_once() {
    let mut s = store(FLASH_128MB, 128 * MB);
    let data = image(200_000, 6);
    // A cell 100,000 bytes in that stays erased where the image has a 0 bit
    let bad = data.iter().skip(100_000).position(|&b| b != 0xFF).unwrap() + 100_000;
    s.chip.get_mut().nor.stuck = Some(0x300_0000 + bad as u32);
    let mut u = Updater::new();
    let crc = steno_protocol::crc::crc32(&data);
    assert_eq!(
        u.begin(&s, Part::Lexicon, data.len() as u32, crc, 1),
        ack::OK
    );
    let mut at = 0usize;
    let mut failed = None;
    for c in data.chunks(224) {
        if u.chunk(&mut s, Part::Lexicon, at as u32, c) != ack::OK {
            failed = Some(at);
            break;
        }
        at += c.len();
    }
    let failed = failed.expect("the read-back catches it");
    assert!(failed <= bad && bad < failed + 224, "{failed} {bad}");
    assert!(!u.busy());
}

#[test]
fn a_table_that_overlaps_refuses_the_write_before_any_erase() {
    let mut s = store(FLASH_128MB, 128 * MB);
    // The lexicon entry pointing over ota_1 and the dictionary
    s.parts.lexicon = Some(Region::new(0x2A_0000, 0x500_0000));
    s.parts.table.push(s.parts.lexicon.unwrap());
    let before = s.chip.borrow().nor.sectors.len();
    assert_eq!(
        push(&mut s, Part::Lexicon, &image(70_000, 2), 1),
        ack::FLASH_ERROR
    );
    assert_eq!(s.chip.borrow().nor.sectors.len(), before);
    assert_eq!(s.chip.borrow().nor.erases4.len(), 0);
}

#[test]
fn an_image_update_writes_and_selects_the_slot_not_running() {
    let mut s = store(FLASH_128MB, 128 * MB);
    s.parts.slot = 0;
    let data = image(100_000, 4);
    assert_eq!(push(&mut s, Part::Image, &data, 2), ack::OK);
    let chip = s.chip.borrow();
    assert_eq!(chip.nor.bytes(0x2A_0000, data.len()), data);
    assert_eq!(chip.nor.activated, vec![1]);
}

// ---- The whole path: host reports through the F723 and the link ----

fn dict() -> PackedDict<'static> {
    let (entries, bad) =
        steno_engine::dict::json::read(r#"{"KAT": "cat"}"#, &Layout::lyk()).unwrap();
    assert_eq!(bad, 0);
    let mut b = Builder::new();
    b.add_table(entries);
    PackedDict::open(Box::leak(b.finish(1).into_boxed_slice()), true).unwrap()
}

struct Board {
    hands: HandsLink,
    tt: TagTeam,
    session: Session,
    brain: Brain<'static>,
    store: Store<SimNor>,
    now: u32,
    boot_at: u32,
    off_until: u32,
    /// What the brain reports after a restart: the lexicon version it opened
    blob_id: u64,
    pushed: Option<u32>,
    reboots: u32,
}

impl Board {
    fn new(table: &[steno_brain_core::partitions::Partition], size: u32) -> Self {
        Self::with(store(table, size))
    }

    fn with(store: Store<SimNor>) -> Self {
        let mut b = Self {
            hands: HandsLink::new(b"test", 0),
            tt: TagTeam::new(true),
            session: Session::new(),
            brain: Brain::new(dict(), Solver::new(None)),
            store,
            now: 0,
            boot_at: 0,
            off_until: 0,
            blob_id: 7,
            pushed: None,
            reboots: 0,
        };
        for _ in 0..2000 {
            b.step();
            if b.hands.alive(b.now) {
                return b;
            }
        }
        panic!("the brain never came up");
    }

    fn step(&mut self) {
        self.now += 1;
        let (mut btx, mut htx) = ([0u8; FRAME_LEN], [0u8; FRAME_LEN]);
        let on = self.now >= self.off_until;
        let up = self.now.wrapping_sub(self.boot_at);
        if on {
            self.session.link.next_frame(up, &mut btx);
        }
        self.hands.next_frame(self.now, &mut htx);
        if on {
            let mut caps = steno_brain_core::caps(true, false);
            if self.store.four_byte() {
                caps |= steno_protocol::link::caps::LEXICON_UPDATE;
            }
            let id = Identity {
                caps,
                slot: 0,
                blob_id: self.blob_id,
                dict_version: 1,
                fw: "brain-sim",
                have_dict: true,
            };
            self.session
                .on_frame(&mut self.brain, &mut self.store, &id, up, &htx);
            self.session.service(&mut self.store, &id, up);
            if self.session.reboot_due(up) {
                // Restarts into what it just checked: the lexicon's version is the low half of its blob id
                self.reboots += 1;
                self.session = Session::new();
                self.brain.reset();
                self.blob_id = u64::from(self.pushed.unwrap_or(7));
                self.off_until = self.now + 1200;
                self.boot_at = self.off_until;
            }
        }
        let ev = self.hands.on_frame(self.now, &btx);
        self.tt.on_event(&mut self.hands, &ev, self.now);
        self.tt.poll(&mut self.hands, self.now);
    }

    /// One host report and its answer (retried while the board is busy).
    fn request(&mut self, part: Part, op: UpdateOp, offset: u32, data: &[u8]) -> UpdateReply {
        let r = BrainUpdate {
            target: part,
            op,
            offset,
            data,
        }
        .encode()
        .unwrap();
        for _ in 0..200_000 {
            self.step();
            let a = match self.tt.request(&mut self.hands, &r, b"board", 0, self.now) {
                Some(a) => UpdateReply::decode(&a).unwrap(),
                None => loop {
                    self.step();
                    if let Some(a) = self.tt.take_report()
                        && a[0] == cmd::BRAIN_UPDATE
                    {
                        break UpdateReply::decode(&a).unwrap();
                    }
                },
            };
            if a.status != status::BUSY {
                return a;
            }
        }
        panic!("the board stayed busy");
    }

    /// What `lykboard-calib lexicon push` does: begin, 56-byte chunks, commit.
    fn push(&mut self, part: Part, data: &[u8], version: u32) -> UpdateReply {
        let mut head = [0u8; 8];
        head[..4].copy_from_slice(&steno_protocol::crc::crc32(data).to_le_bytes());
        head[4..].copy_from_slice(&version.to_le_bytes());
        let r = self.request(part, UpdateOp::Begin, data.len() as u32, &head);
        if r.status != status::OK {
            return r;
        }
        self.pushed = Some(version);
        for (i, c) in data.chunks(UPDATE_DATA).enumerate() {
            let r = self.request(part, UpdateOp::Chunk, (i * UPDATE_DATA) as u32, c);
            if r.status != status::OK {
                return r;
            }
        }
        self.request(part, UpdateOp::Commit, data.len() as u32, &[])
    }
}

#[test]
fn a_lexicon_push_over_the_link_is_written_above_16_mb_checked_and_live() {
    for (table, size, at) in [
        (FLASH_128MB, 128 * MB, 0x300_0000),
        (FLASH_64MB, 64 * MB, 0x100_0000),
    ] {
        let mut b = Board::new(table, size);
        let data = image(150_000, 11);
        let r = b.push(Part::Lexicon, &data, 0x1234);
        assert_eq!((r.status, r.code), (status::OK, ack::OK), "{r:?}");
        assert_eq!(b.store.chip.borrow().nor.bytes(at, data.len()), data);
        for _ in 0..3000 {
            b.step();
        }
        assert_eq!(b.reboots, 1, "the brain restarts into the new lexicon");
        assert!(b.hands.alive(b.now));
    }
}

#[test]
fn a_brain_without_4_byte_commands_refuses_the_lexicon_at_the_board() {
    let mut nor = SimNor::new(128 * MB);
    nor.read4_off_by = 1;
    let mut chip = Chip::new(nor);
    assert!(!chip.check_four_byte(0x8000));
    let mut b = Board::with(Store::new(parts(FLASH_128MB, 128 * MB), chip));
    let r = b.push(Part::Lexicon, &[1; 1000], 1);
    assert_eq!((r.status, r.code), (status::BRAIN, ack::UNSUPPORTED));
    assert_eq!(b.store.chip.borrow().nor.erases4.len(), 0);
}

#[test]
fn a_lexicon_push_given_up_half_way_keeps_the_solver_paused_until_the_restart() {
    let mut b = Board::new(FLASH_128MB, 128 * MB);
    let data = image(20_000, 12);
    let mut head = [0u8; 8];
    head[..4].copy_from_slice(&steno_protocol::crc::crc32(&data).to_le_bytes());
    assert!(!b.session.lexicon_rewritten());
    let r = b.request(Part::Lexicon, UpdateOp::Begin, data.len() as u32, &head);
    assert_eq!(r.status, status::OK);
    for (i, c) in data[..5_600].chunks(UPDATE_DATA).enumerate() {
        let r = b.request(Part::Lexicon, UpdateOp::Chunk, (i * UPDATE_DATA) as u32, c);
        assert_eq!(r.status, status::OK);
    }
    let r = b.request(Part::Lexicon, UpdateOp::Abort, 0, &[]);
    assert_eq!(r.status, status::OK);
    for _ in 0..500 {
        b.step();
    }
    assert!(!b.session.updater.busy());
    // The first block is erased: what the solver had mapped is gone
    assert!(b.session.lexicon_rewritten());
    assert_eq!(b.reboots, 0);
}

// ---- The lexicon's two banks: a push never writes over the lexicon in use ----

/// A lexicon image as the solver's flat format begins: the magic, a format word, the length at byte 56.
fn lexicon(n: usize, seed: u32, format: u32) -> Vec<u8> {
    let mut v = image(n, seed);
    v[..4].copy_from_slice(b"LYKF");
    v[4..8].copy_from_slice(&format.to_le_bytes());
    v[56..60].copy_from_slice(&(n as u32).to_le_bytes());
    v
}

/// The format this "firmware" reads (what `steno_solver::header_reads` is on the brain).
fn reads(head: &[u8; 64]) -> bool {
    head[4..8] == 3u32.to_le_bytes()
}

/// The brain restarts: the same chip, the lexicon chosen anew. What it opens, read back whole.
fn restart(s: Store<SimNor>) -> (Store<SimNor>, Option<Vec<u8>>) {
    let parts = Parts {
        lexicon_open: steno_brain_core::partitions::LexiconOpen::default(),
        lexicon_target: std::cell::Cell::default(),
        ..s.parts.clone()
    };
    let mut s = Store::new(parts, s.chip.into_inner());
    let open = s.select_lexicon(&reads);
    let image = open.home.map(|_| {
        let mut out = vec![0u8; open.len as usize];
        for (i, piece) in out.chunks_mut(64).enumerate() {
            s.read_open(Part::Lexicon, i as u32 * 64, piece).unwrap();
        }
        out
    });
    (s, image)
}

/// A push that stops after `stop` bytes: its tool killed, another update's begin, the power.
fn cut_push(s: &mut Store<SimNor>, data: &[u8], stop: usize) {
    let mut u = Updater::new();
    let crc = steno_protocol::crc::crc32(data);
    assert_eq!(
        u.begin(s, Part::Lexicon, data.len() as u32, crc, 1),
        ack::OK
    );
    let mut at = 0;
    for c in data[..stop].chunks(224) {
        assert_eq!(u.chunk(s, Part::Lexicon, at, c), ack::OK);
        at += c.len() as u32;
    }
}

#[test]
fn a_lexicon_push_cut_off_leaves_the_lexicon_in_use_whole() {
    use steno_protocol::dict::solver_flags as f;
    for (table, size) in [(FLASH_128MB, 128 * MB), (FLASH_64MB, 64 * MB)] {
        // Yesterday's lexicon, pushed by a firmware from before the banks: at the partition's start
        let s = store(table, size);
        let old = lexicon(400_000, 1, 3);
        let at = s.parts.lexicon.unwrap().offset;
        s.chip.borrow_mut().nor.raw_write(at, &old);
        let (mut s, open) = restart(s);
        assert_eq!(open.as_deref(), Some(&old[..]));
        // 2026-12-30: the next push got 10 % in, and another update ended it
        let new = lexicon(500_000, 2, 3);
        cut_push(&mut s, &new, 50_000);
        assert!(!s.in_place(Part::Lexicon), "it writes the other bank");
        let (mut s, open) = restart(s);
        assert_eq!(open.as_deref(), Some(&old[..]), "the old lexicon is gone");
        assert_eq!(s.parts.lexicon_open.flags & f::LEXICON_CUT, 0);
        // Cut again, further on, and again from the first byte
        cut_push(&mut s, &new, 499_000);
        let (mut s, open) = restart(s);
        assert_eq!(open.as_deref(), Some(&old[..]));
        cut_push(&mut s, &new, 0);
        let (mut s, open) = restart(s);
        assert_eq!(open.as_deref(), Some(&old[..]));
        // Pushed to its end: the new one is opened, the old one stays where it was, as the spare
        assert_eq!(push(&mut s, Part::Lexicon, &new, 2), ack::OK);
        let (mut s, open) = restart(s);
        assert_eq!(open.as_deref(), Some(&new[..]));
        let flags = s.parts.lexicon_open.flags;
        assert_eq!(
            flags & (f::LEXICON_SPARE | f::LEXICON_BANK1),
            f::LEXICON_SPARE | f::LEXICON_BANK1
        );
        // The one after goes over the spare (the first bank again), never over the one in use
        let third = lexicon(300_000, 3, 3);
        cut_push(&mut s, &third, 100_000);
        let (mut s, open) = restart(s);
        assert_eq!(open.as_deref(), Some(&new[..]));
        assert_eq!(push(&mut s, Part::Lexicon, &third, 3), ack::OK);
        let (s, open) = restart(s);
        assert_eq!(open.as_deref(), Some(&third[..]));
        assert_eq!(s.parts.lexicon_open.flags & f::LEXICON_BANK1, 0);
        assert_eq!(s.parts.lexicon_open.generation, 2);
    }
}

#[test]
fn a_cut_push_with_no_lexicon_to_fall_back_on_says_so() {
    use steno_protocol::dict::solver_flags as f;
    // An empty partition: nothing, and nothing to say
    let (mut s, open) = restart(store(FLASH_128MB, 128 * MB));
    assert_eq!((open, s.parts.lexicon_open.flags), (None, 0));
    // The first push ever, cut: the status can tell it from "never pushed"
    cut_push(&mut s, &lexicon(400_000, 1, 3), 100_000);
    let (s, open) = restart(s);
    assert_eq!(open, None);
    assert_eq!(s.parts.lexicon_open.flags, f::LEXICON_CUT);
}

#[test]
fn a_lexicon_this_firmware_cannot_read_leaves_the_one_before_it_in_use() {
    use steno_protocol::dict::solver_flags as f;
    let (mut s, _) = restart(store(FLASH_128MB, 128 * MB));
    let old = lexicon(400_000, 1, 3);
    assert_eq!(push(&mut s, Part::Lexicon, &old, 1), ack::OK);
    let (mut s, _) = restart(s);
    // Packed for a newer firmware (format 4): complete and checked, and not for this solver
    let newer = lexicon(450_000, 2, 4);
    assert_eq!(push(&mut s, Part::Lexicon, &newer, 2), ack::OK);
    let (mut s, open) = restart(s);
    assert_eq!(
        open.as_deref(),
        Some(&old[..]),
        "the one it reads stays in use"
    );
    let flags = s.parts.lexicon_open.flags;
    assert_eq!(flags & f::LEXICON_OLDER, f::LEXICON_OLDER);
    assert_eq!(flags & f::LEXICON_UNREADABLE, 0);
    // The next push replaces the one it cannot read, not the one in use
    let right = lexicon(420_000, 3, 3);
    cut_push(&mut s, &right, 200_000);
    let (mut s, open) = restart(s);
    assert_eq!(open.as_deref(), Some(&old[..]));
    assert_eq!(push(&mut s, Part::Lexicon, &right, 3), ack::OK);
    let (s, open) = restart(s);
    assert_eq!(open.as_deref(), Some(&right[..]));
    assert_eq!(s.parts.lexicon_open.flags & f::LEXICON_OLDER, 0);
    // Alone and unreadable: opened as it is (the solver's own check refuses it), and the status says why
    let (mut s, _) = restart(store(FLASH_128MB, 128 * MB));
    assert_eq!(push(&mut s, Part::Lexicon, &newer, 2), ack::OK);
    let (s, open) = restart(s);
    assert_eq!(open.as_deref(), Some(&newer[..]));
    assert_eq!(s.parts.lexicon_open.flags, f::LEXICON_UNREADABLE);
}

#[test]
fn a_lexicon_too_long_for_a_bank_is_written_in_place_as_before() {
    use steno_brain_core::partitions::Home;
    // The 64 MB table's lexicon partition is 48 MB: 24 MB banks. A small partition here: 2 MB, 1 MB banks
    let mut parts = parts(FLASH_128MB, 128 * MB);
    let entry = parts.lexicon.unwrap();
    let small = Region::new(entry.offset, 2 * MB);
    parts.table.retain(|r| *r != entry);
    parts.table.push(small);
    parts.lexicon = Some(small);
    let mut chip = Chip::new(SimNor::new(128 * MB));
    assert!(chip.check_four_byte(0x8000));
    let (mut s, _) = restart(Store::new(parts, chip));
    assert_eq!(s.parts.lexicon_bank_capacity(), MB - SECTOR);
    let short = lexicon(300_000, 1, 3);
    assert_eq!(push(&mut s, Part::Lexicon, &short, 1), ack::OK);
    let (mut s, open) = restart(s);
    assert_eq!(open.as_deref(), Some(&short[..]));
    // 1.5 MB: over both banks, from the partition's start; the solver is paused for good from its first chunk
    let long = lexicon(1_500_000, 2, 3);
    cut_push(&mut s, &long, 0);
    assert!(s.in_place(Part::Lexicon));
    assert_eq!(push(&mut s, Part::Lexicon, &long, 2), ack::OK);
    let (mut s, open) = restart(s);
    assert_eq!(open.as_deref(), Some(&long[..]));
    assert_eq!(s.parts.lexicon_open.home, Some(Home::Whole));
    // A short one after it: over the long one's start first (its magic), so the long one never opens half
    cut_push(&mut s, &short, 100_000);
    assert!(s.in_place(Part::Lexicon));
    let (mut s, open) = restart(s);
    assert_eq!(open, None);
    assert_eq!(push(&mut s, Part::Lexicon, &short, 3), ack::OK);
    let (mut s, open) = restart(s);
    assert_eq!(open.as_deref(), Some(&short[..]));
    // Longer than the partition: refused before anything is erased
    assert_eq!(
        push(
            &mut s,
            Part::Lexicon,
            &lexicon(2 * MB as usize + 1, 4, 3),
            4
        ),
        ack::TOO_BIG
    );
    let (_, open) = restart(s);
    assert_eq!(open.as_deref(), Some(&short[..]));
}

#[test]
fn a_bank_never_reaches_into_the_other_or_past_the_partition() {
    let (s, _) = restart(store(FLASH_128MB, 128 * MB));
    let bank = s.parts.lexicon_bank_size();
    assert_eq!(bank, 0x280_0000);
    s.parts.aim_lexicon(1000);
    assert_eq!(s.parts.place(Part::Lexicon, 0, 4096), Some(0x300_0000));
    assert_eq!(
        s.parts.place(Part::Lexicon, bank - 4096, 4096),
        Some(0x57F_F000)
    );
    assert_eq!(s.parts.place(Part::Lexicon, bank - 4095, 4096), None);
    // An image may not reach the generation's sector
    assert_eq!(s.capacity(Part::Lexicon), bank - SECTOR);
    // The power went between the generation and the magic: the bank is not complete, the other one is used
    let mut s = s;
    let old = lexicon(200_000, 1, 3);
    assert_eq!(push(&mut s, Part::Lexicon, &old, 1), ack::OK);
    let (mut s, _) = restart(s);
    let new = lexicon(200_000, 2, 3);
    cut_push(&mut s, &new, new.len());
    s.seal(Part::Lexicon).unwrap();
    let (s, open) = restart(s);
    assert_eq!(open.as_deref(), Some(&old[..]));
    // Bank 1 begins where bank 0 ends
    s.parts.aim_lexicon(1000);
    assert_eq!(
        s.parts.place(Part::Lexicon, 0, 4096),
        Some(0x300_0000 + bank)
    );
    assert_eq!(s.parts.place(Part::Lexicon, bank - 4095, 4096), None);
}

#[test]
fn a_lexicon_push_given_up_half_way_into_the_other_bank_leaves_the_solver_its_lexicon() {
    // The whole way: host reports, the F723, the link, the brain's session, the chip
    let mut s = store(FLASH_128MB, 128 * MB);
    let old = lexicon(200_000, 1, 3);
    assert_eq!(push(&mut s, Part::Lexicon, &old, 1), ack::OK);
    let mut b = Board::with(restart(s).0);
    let data = lexicon(20_000, 12, 3);
    let mut head = [0u8; 8];
    head[..4].copy_from_slice(&steno_protocol::crc::crc32(&data).to_le_bytes());
    let r = b.request(Part::Lexicon, UpdateOp::Begin, data.len() as u32, &head);
    assert_eq!(r.status, status::OK);
    for (i, c) in data[..5_600].chunks(UPDATE_DATA).enumerate() {
        let r = b.request(Part::Lexicon, UpdateOp::Chunk, (i * UPDATE_DATA) as u32, c);
        assert_eq!(r.status, status::OK);
    }
    let r = b.request(Part::Lexicon, UpdateOp::Abort, 0, &[]);
    assert_eq!(r.status, status::OK);
    for _ in 0..500 {
        b.step();
    }
    assert!(!b.session.updater.busy());
    // Nothing the solver had mapped was touched: it reads on, and the next start opens the same lexicon
    assert!(!b.session.lexicon_rewritten());
    assert_eq!(restart(b.store).1.as_deref(), Some(&old[..]));
}

// ---- The dictionary overlay across updates ----

/// 2026-12-30: after a brain flash and the lexicon's banks keymux said the brain had no overlay. The overlay lies in
/// the gap below the app slots (`partitions::OVERLAY`): a brain image update, a dictionary push and lexicon pushes
/// into either bank, cut off or whole, never touch a byte of it, and every restart opens the same entries.
#[test]
fn the_overlay_survives_image_updates_dictionary_and_lexicon_pushes_and_restarts() {
    use steno_brain_core::overlay::{Overlay, Via};
    use steno_protocol::dict::{Item, Outline, op, origin};
    fn region(s: &Store<SimNor>) -> Vec<u8> {
        s.chip.borrow().nor.bytes(OVERLAY.0, OVERLAY.1 as usize)
    }
    fn reopened(s: &mut Store<SimNor>) -> (usize, u32, u32) {
        let ov = Overlay::open(&mut Via(s));
        assert!(ov.present(), "the brain has an overlay");
        (ov.len(), ov.seq(), ov.generation())
    }
    for (table, size) in [(FLASH_128MB, 128 * MB), (FLASH_64MB, 64 * MB)] {
        let (mut s, _) = restart(store(table, size));
        let mut ov = Overlay::open(&mut Via(&mut s));
        assert!(ov.present());
        for i in 1..=129u32 {
            let text = format!("entry {i}");
            let put = Item {
                op: op::PUT,
                origin: origin::HOST,
                outline: Outline::new(&[i]).unwrap(),
                text: text.as_bytes(),
            };
            ov.apply(&mut Via(&mut s), [put], 1000, 0).unwrap();
        }
        let want = (129, ov.seq(), ov.generation());
        drop(ov);
        let before = region(&s);
        assert_eq!(reopened(&mut s), want);
        // A brain flash into the slot not running, and the restart into it
        s.parts.slot = 0;
        assert_eq!(push(&mut s, Part::Image, &image(300_000, 7), 2), ack::OK);
        s.parts.slot = 1;
        let (mut s, _) = restart(s);
        assert_eq!(region(&s), before, "an image update");
        assert_eq!(reopened(&mut s), want);
        // A dictionary push, then lexicon pushes: bank 0, one cut off into bank 1, bank 1 whole, bank 0 again
        assert_eq!(push(&mut s, Part::Dict, &image(300_000, 8), 3), ack::OK);
        assert_eq!(region(&s), before, "a dictionary push");
        assert_eq!(
            push(&mut s, Part::Lexicon, &lexicon(200_000, 1, 3), 1),
            ack::OK
        );
        let (mut s, _) = restart(s);
        cut_push(&mut s, &lexicon(200_000, 2, 3), 100_000);
        let (mut s, _) = restart(s);
        assert_eq!(
            push(&mut s, Part::Lexicon, &lexicon(200_000, 2, 3), 2),
            ack::OK
        );
        let (mut s, _) = restart(s);
        assert_eq!(
            push(&mut s, Part::Lexicon, &lexicon(200_000, 3, 3), 3),
            ack::OK
        );
        let (mut s, open) = restart(s);
        assert!(open.is_some());
        assert_eq!(region(&s), before, "lexicon pushes");
        assert_eq!(reopened(&mut s), want);
    }
}
