//! Flash map, linker scripts and the bootloader's write guard.

// Same pedantic opt-outs as common/src/lib.rs.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::float_cmp,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::map_unwrap_or,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::redundant_closure_for_method_calls,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self
)]
mod util;

use steno_common::flash_layout::*;

/// (origin, length) of a MEMORY region in a memory.x.
fn region(memory_x: &str, name: &str) -> (u32, u32) {
    let line = memory_x
        .lines()
        .find(|l| l.trim_start().starts_with(name) && l.contains("ORIGIN"))
        .unwrap_or_else(|| panic!("no {name} region"));
    let num = |key: &str| {
        let v = line
            .split(key)
            .nth(1)
            .unwrap()
            .trim_start_matches([' ', '='])
            .split([',', ' '])
            .next()
            .unwrap();
        v.strip_prefix("0x").map_or_else(
            || v.parse().unwrap(),
            |h| u32::from_str_radix(h, 16).unwrap(),
        )
    };
    (num("ORIGIN"), num("LENGTH"))
}

#[test]
fn sectors_cover_512k_without_gaps() {
    let mut addr = FLASH_BASE;
    for (start, size) in SECTORS {
        assert_eq!(start, addr);
        addr += size;
    }
    assert_eq!(addr, FLASH_BASE + FLASH_SIZE);
}

#[test]
fn regions() {
    // Layout 3 (2026-12-05): bootloader 32 KB, store A/B 2 x 16 KB, app 448 KB.
    assert_eq!(BOOTLOADER.size(), 32 * 1024);
    assert_eq!(STORE_A.size(), 16 * 1024);
    assert_eq!(STORE_B.size(), 16 * 1024);
    assert_eq!(APP.size(), 448 * 1024);
    assert_eq!(sector_of(BOOTLOADER.end - 1), Some(1));
    assert_eq!(sector_of(STORE_A.start), Some(2));
    assert_eq!(
        sector_of(STORE_A.end - 1),
        Some(2),
        "store A is exactly one sector"
    );
    assert_eq!(sector_of(STORE_B.start), Some(3));
    assert_eq!(
        sector_of(STORE_B.end - 1),
        Some(3),
        "store B is exactly one sector"
    );
    assert_eq!(sector_of(APP.start), Some(4));
    assert_eq!(sector_of(APP.end - 1), Some(7));
    assert_eq!(sector_of(0x0808_0000), None);
}

/// The app's RAM is the DTCM (.data, .bss: the link fails when they outgrow it); SRAM1 + SRAM2 up to the boot
/// request word hold the DMA buffers, the big rarely used buffers and the stack.
#[test]
fn app_linker_script_matches() {
    let x = util::read(util::firmware_file("app/memory.x"));
    assert_eq!(region(&x, "FLASH"), (APP.start, APP.size()));
    assert_eq!(region(&x, "RAM"), (RAM_START, 64 * 1024));
    assert_eq!(
        region(&x, "SRAM"),
        (
            RAM_START + 64 * 1024,
            BOOT_REQUEST_ADDR - RAM_START - 64 * 1024
        )
    );
    assert!(x.contains("_stack_start = ORIGIN(SRAM) + LENGTH(SRAM);"));
}

/// The stack the app needs, measured in the release ELF (`objdump` of the `sub sp` prologues, deepest chain): the
/// vendor task's poll frame 76 KB (the request handler is inlined in it) plus `save_pages` 13 KB and `Store::save`
/// 13 KB, or `plan_keymap_save` 23 KB, about 102 KB; the main task 56 KB plus `KeymapSet::deserialize` 20 KB at boot.
/// The link must fail when the statics leave less than that with some room for interrupts, not at the 64 KB the
/// script used to promise (the real headroom is 179 KB, so this costs nothing today).
const STACK_NEEDED: usize = 104 * 1024;

#[test]
fn the_linker_script_guarantees_the_stack_the_save_path_needs() {
    let x = util::read(util::firmware_file("app/memory.x"));
    let assert_line = x
        .lines()
        .find(|l| l.starts_with("ASSERT(_stack_start - __esram >="))
        .expect("the stack ASSERT");
    let n: usize = assert_line
        .trim_start_matches("ASSERT(_stack_start - __esram >=")
        .split(',')
        .next()
        .unwrap()
        .trim()
        .parse()
        .expect("a number of bytes");
    assert!(
        n >= STACK_NEEDED + 16 * 1024,
        "ASSERT guarantees only {n} bytes of stack, the save path needs {STACK_NEEDED}"
    );
    // The pages a save works with are what makes the frames big
    assert_eq!(
        steno_common::store::IMAGE_BYTES,
        13344, // 12 720 + the 32-byte LED and 214-byte knob pages + 368 bytes of depth-stroke settings (92 per slot: 16 parameters, 76 reach); the save frames grow by that much, far inside the headroom
        "a bigger store image is a bigger save frame: re-measure and raise STACK_NEEDED"
    );
}

#[test]
fn bootloader_linker_script_matches() {
    let x = util::read(util::firmware_file("bootloader/memory.x"));
    assert_eq!(region(&x, "FLASH"), (BOOTLOADER.start, BOOTLOADER.size()));
    assert_eq!(
        region(&x, "RAM"),
        (RAM_START, BOOT_REQUEST_ADDR - RAM_START)
    );
}

#[test]
fn dfu_can_never_touch_bootloader_or_the_store() {
    assert!(dfu_write_allowed(APP.start, 16));
    assert!(dfu_write_allowed(APP.start, APP.size()));
    assert!(dfu_write_allowed(APP.end - 16, 16));
    assert!(
        !dfu_write_allowed(APP.end - 16, 17),
        "past the end of flash"
    );
    assert!(!dfu_write_allowed(APP.start - 16, 16), "store sector B");
    assert!(
        !dfu_write_allowed(APP.start - 1, 2),
        "straddles the store and the app"
    );
    assert!(!dfu_write_allowed(STORE_A.start, 16), "store sector A");
    assert!(!dfu_write_allowed(STORE_B.start, 16));
    assert!(!dfu_write_allowed(BOOTLOADER.start, 16));
    assert!(!dfu_write_allowed(BOOTLOADER.end - 16, 16));
    assert!(!dfu_write_allowed(APP.start, 0));
    assert!(!dfu_write_allowed(u32::MAX - 4, 16), "no overflow");
    for addr in (FLASH_BASE..APP.start).step_by(1024) {
        assert!(!dfu_write_allowed(addr, 1024));
    }
}

#[test]
fn vector_table_check() {
    assert!(app_vectors_valid(BOOT_REQUEST_ADDR, APP.start + 0x199));
    assert!(app_vectors_valid(RAM_START + 0x1000, APP.start + 0x401));
    assert!(!app_vectors_valid(0xFFFF_FFFF, 0xFFFF_FFFF), "erased flash");
    assert!(
        !app_vectors_valid(BOOT_REQUEST_ADDR + 4, APP.start + 0x199),
        "stack over the boot request word"
    );
    assert!(
        !app_vectors_valid(BOOT_REQUEST_ADDR, APP.start + 0x198),
        "not Thumb"
    );
    assert!(
        !app_vectors_valid(BOOT_REQUEST_ADDR, BOOTLOADER.start + 0x101),
        "reset vector in the bootloader"
    );
    assert!(
        !app_vectors_valid(RAM_START + 2, APP.start + 0x101),
        "misaligned stack"
    );
}

/// tools/flash.sh refuses images before they reach the bootloader; its limits must be the app region, so an image
/// can never be accepted that would run into the store or the bootloader.
#[test]
fn flash_script_limits_are_the_app_region() {
    let s = util::read(util::firmware_file("tools/flash.sh"));
    assert!(
        s.contains(&format!("rv < 0x{:08x}", APP.start)),
        "reset vector lower bound"
    );
    assert!(
        s.contains(&format!("rv >= 0x{:08x}", APP.end)),
        "reset vector upper bound"
    );
    assert!(
        s.contains(&format!("size <= {}", APP.size())),
        "image size limit"
    );
    // no limit from layout 2 (app 320 KB, ending at the old profile sector) is left in the script
    assert!(!s.contains("327680") && !s.contains("0x08060000"));
    // and the app can never overlap the store
    assert!(!APP.overlaps(&STORE));
}

/// The DMA buffers must not sit in DTCM (0x2000_0000..0x2001_0000, CPU-only on the F7 as far as DMA1 goes and
/// unproven for DMA2): memory.x puts section `.dma` into SRAM (from SRAM1's start), and scan.rs (ADC) and steno.rs
/// (the brain's SPI and UART) put their buffers in that section.
#[test]
fn dma_buffer_is_placed_in_sram1_not_dtcm() {
    const SRAM1_START: u32 = 0x2001_0000;
    let x = util::read(util::firmware_file("app/memory.x"));
    let (origin, len) = region(&x, "SRAM");
    assert_eq!(origin, SRAM1_START);
    assert!(origin >= RAM_START + 64 * 1024, "SRAM1 starts above DTCM");
    assert!(
        origin + len <= BOOT_REQUEST_ADDR,
        "SRAM stays below the boot request word"
    );
    let dma = x.find("*(.dma .dma.*)").expect(".dma");
    assert!(
        x[dma..]
            .trim_start_matches(|c| c != '}')
            .starts_with("} > SRAM")
    );
    for (file, name) in [
        ("app/src/scan.rs", "static mut DMA_BUF"),
        ("app/src/steno.rs", "static mut BRAIN_BUFS"),
    ] {
        let s = util::read(util::firmware_file(file));
        let at = s.find(name).expect(name);
        assert!(
            s[..at]
                .trim_end()
                .ends_with("#[unsafe(link_section = \".dma\")]"),
            "{name}"
        );
    }
}

/// The data cache is on (`board/src/cache.rs`) and an MPU region of `DMA_REGION_SIZE` at the start of SRAM keeps every
/// DMA buffer out of it: memory.x pads `.dma` to exactly that region and fails the link if it outgrows it, and every
/// DMA buffer the app has is in the section.
#[test]
fn the_dma_buffers_fill_exactly_the_uncached_mpu_region() {
    let x = util::read(util::firmware_file("app/memory.x"));
    let c = util::read(util::firmware_file("board/src/cache.rs"));
    let size: u32 = c
        .lines()
        .find_map(|l| l.strip_prefix("pub const DMA_REGION_SIZE: u32 = "))
        .expect("DMA_REGION_SIZE")
        .trim_end_matches(';')
        .parse()
        .unwrap();
    assert!(size.is_power_of_two());
    assert!(x.contains(&format!(". = ALIGN({size});\n    __edma = .;")));
    assert!(x.contains(&format!("ASSERT(__edma - __sdma == {size},")));
    assert!(x.contains("ASSERT(__sdma == ORIGIN(SRAM),"));
    let (origin, _) = region(&x, "SRAM");
    assert_eq!(origin % size, 0, "the region's base is aligned to its size");
    for (file, name) in [
        ("app/src/scan.rs", "static mut DMA_BUF"),
        ("app/src/steno.rs", "static mut BRAIN_BUFS"),
        ("app/src/leds.rs", "static mut FRAME_BUF"),
    ] {
        let s = util::read(util::firmware_file(file));
        let at = s.find(name).expect(name);
        assert!(
            s[..at]
                .trim_end()
                .ends_with("#[unsafe(link_section = \".dma\")]"),
            "{name}"
        );
    }
}

#[test]
fn the_link_fails_when_the_dtcm_is_over_90_percent_full() {
    let x = util::read(util::firmware_file("app/memory.x"));
    let line = x
        .lines()
        .find(|l| l.starts_with("ASSERT(__ebss - ORIGIN(RAM) <="))
        .expect("the DTCM ASSERT");
    let n: u32 = line
        .trim_start_matches("ASSERT(__ebss - ORIGIN(RAM) <=")
        .split(',')
        .next()
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let (_, ram_len) = region(&x, "RAM");
    assert_eq!(ram_len, 64 * 1024, "the DTCM is 64 KB");
    assert_eq!(u64::from(n), u64::from(ram_len) * 90 / 100);
}

#[test]
fn the_reserved_ram_words_do_not_collide() {
    let top = RAM_START + RAM_SIZE;
    let words = [
        BOOT_REQUEST_ADDR,
        CRASH_COUNT_ADDR,
        RESET_CAUSE_ADDR,
        STOP_REASON_ADDR,
    ];
    for (i, a) in words.iter().enumerate() {
        assert!(a % 4 == 0 && *a + 4 <= top && *a >= top - 16, "{a:#x}");
        for b in &words[i + 1..] {
            assert_ne!(a, b);
        }
    }
}

/// The sector map, checked against ST's device data as shipped in stm32-metapac (the HAL the firmware flashes through).
/// The reference manual's table is not in the repo; this is the independent source there is.
#[test]
fn sector_map_matches_the_hal_device_data() {
    use stm32_metapac::metadata::{METADATA, MemoryRegionKind};
    let flash: Vec<_> = METADATA.memory[0]
        .iter()
        .filter(|r| {
            r.kind == MemoryRegionKind::Flash && r.address >= 0x0800_0000 && r.address < 0x0900_0000
        })
        .collect();
    assert!(!flash.is_empty(), "no flash regions in the device data");
    // expand every region into its erase sectors
    let mut sectors: Vec<(u32, u32)> = vec![];
    for r in &flash {
        let erase = r.settings.as_ref().expect("flash settings").erase_size;
        let mut a = r.address;
        while a < r.address + r.size {
            sectors.push((a, erase));
            a += erase;
        }
        assert_eq!(
            r.settings.as_ref().unwrap().write_size,
            WRITE_SIZE,
            "write size"
        );
    }
    sectors.sort_unstable();
    assert_eq!(sectors, SECTORS.to_vec(), "the HAL's erase sectors");
    assert_eq!(sectors.iter().map(|s| s.1).sum::<u32>(), FLASH_SIZE);
}

/// Bytes the link keeps free in the ITCM (`app/memory.x`), and what a built image is expected to leave
/// (`tools/itcm-budget.sh`): the scan's hot code is linked there and it has been full once (round six met the WASD
/// maps: 88 bytes over, found at the link of the merge).
const ITCM_LINK_RESERVE: u32 = 256;
const ITCM_WANTED_FREE: u32 = 512;

#[test]
fn the_link_fails_before_the_itcm_is_full() {
    let x = util::read(util::firmware_file("app/memory.x"));
    // 16 KB less the 32 bytes at address 0
    assert_eq!(region(&x, "ITCM"), (0x20, 16 * 1024 - 0x20));
    assert!(x.contains(&format!(
        "ASSERT(__eitcm - __sitcm <= LENGTH(ITCM) - {ITCM_LINK_RESERVE},"
    )));
    let s = util::read(util::firmware_file("tools/itcm-budget.sh"));
    assert!(s.contains(&format!("ITCM={}", 16 * 1024 - 0x20)));
    assert!(s.contains(&format!("min=${{MIN_FREE:-{ITCM_WANTED_FREE}}}")));
}

/// (address, size) of a section of an ELF32 little-endian file.
fn elf_section(elf: &[u8], name: &str) -> Option<(u32, u32)> {
    let u16_at = |at: usize| u16::from_le_bytes([elf[at], elf[at + 1]]) as usize;
    let u32_at = |at: usize| u32::from_le_bytes(elf[at..at + 4].try_into().unwrap());
    assert_eq!(&elf[..6], b"\x7fELF\x01\x01", "an ELF32 little-endian file");
    let (shoff, shentsize, shnum, shstrndx) = (
        u32_at(0x20) as usize,
        u16_at(0x2E),
        u16_at(0x30),
        u16_at(0x32),
    );
    let header = |i: usize| shoff + i * shentsize;
    let names = u32_at(header(shstrndx) + 0x10) as usize;
    (0..shnum).map(header).find_map(|h| {
        let n = names + u32_at(h) as usize;
        let end = n + elf[n..].iter().position(|&b| b == 0)?;
        (&elf[n..end] == name.as_bytes()).then(|| (u32_at(h + 0x0C), u32_at(h + 0x14)))
    })
}

/// The app image `cargo fw-build` left in `target`, when there is one: its ITCM has the room wanted. Prints the
/// headroom (`cargo test --test flash_layout -- --nocapture`); without an image there is nothing to measure, and the
/// link's own ASSERT is the check.
#[test]
fn a_built_app_leaves_room_in_the_itcm() {
    let x = util::read(util::firmware_file("app/memory.x"));
    let (origin, len) = region(&x, "ITCM");
    let p = util::firmware_file("target/thumbv7em-none-eabihf/release/lykboard-app");
    let Ok(elf) = std::fs::read(&p) else {
        println!("ITCM: no built app at {} (cargo fw-build)", p.display());
        return;
    };
    let (addr, used) = elf_section(&elf, ".itcm").expect("section .itcm");
    assert_eq!(addr, origin, ".itcm starts the ITCM region");
    let free = len.saturating_sub(used);
    println!("ITCM: {used} of {len} bytes, {free} free ({})", p.display());
    assert!(
        free >= ITCM_WANTED_FREE,
        "{free} bytes free in the ITCM of {}, {ITCM_WANTED_FREE} wanted: move cold code out (tools/itcm-budget.sh)",
        p.display()
    );
}
