# Brain firmware (ESP32-S3R8, rev B)

keymux's steno engine and lyk's solver behind the SPI link to the F723 (`../../docs/ARCHITECTURE.md` 5). The logic
is in host-tested crates (`../steno-engine`, `../steno-solver`, `../brain-core`, `../protocol`); this crate is only
the chip glue: heap and PSRAM, SPI slave with DMA, the IRQ line, the partition table, flash mapping, A/B updates.

**Not compiled yet**: written against esp-hal 1.2 / the esp-hal main branch (2026-12) and esp-rtos 0.4 on a machine
without the Xtensa toolchain. Expect small API fixes on the first build.

## Toolchain (once)

```
cargo install espup espflash      # espflash also writes the partition table and the bootloader
espup install                     # Xtensa Rust toolchain ("esp" channel) + LLVM; writes ~/export-esp.sh
. ~/export-esp.sh                 # in each shell that builds the brain
```

## Build and flash (dev board, USB on the ESP32-S3)

```
cd firmware/brain
cargo +esp build --release
espflash flash --chip esp32s3 --flash-size 64mb --partition-table partitions-64mb.csv \
  target/xtensa-esp32s3-none-elf/release/steno-brain
```

`partitions-64mb.csv` (W25Q512JV, 64 MB) is the only table: two 3 MB app slots, `dict` (9.9 MB, ends at 16 MB),
`lexicon` (48 MB, from 16 MB). Everything but the lexicon is below 16 MB, where the ROM loader and 3-byte flash
commands reach. Data partitions:

```
lyk build --raw --out DIR      # raw steno keys: the packer does not read lyk's default alias notation
cargo run --release -p steno-brain-tools --bin steno-dict-pack -- --layout lyk --keymux-order -o dict.bin \
  $(ls DIR/0[23]-*.json | grep -v backups)
cargo run --release -p steno-brain-tools --bin steno-lexicon-pack -- DIR/05-lyk-solver.bin -o lexicon.bin
espflash write-bin 0x620000 dict.bin
espflash write-bin 0x1000000 lexicon.bin
```

## Reading the partitions (`src/flash.rs`, UNVERIFIED on the chip)

The MMU maps about 32 MB of data-bus address space for rodata, PSRAM and everything else; the lexicon (33.7 MB) and
the dictionary (8 MB) do not fit at once. The brain takes a 20 MB virtual range (0x3CC0_0000-0x3DFF_FFFF, above
rodata and the 8 MB of PSRAM: check on the chip) and maps:

- the lexicon's hottest sections whole (`steno_solver::pin_plan`, 14 MB: the trie's nodes, 10.4 MB, and the
  hottest tables after them, 98.5 % of its reads), read as slices;
- the rest of the lexicon through a window of 64 pages of 64 KB, the dictionary through 32 (`steno_pages::Window`,
  least recently used page remapped: ROM `Cache_Dbus_MMU_Set` + `Cache_Invalidate_Addr`).

A partition whose image fits its pages is mapped whole instead. Page-miss counts and their estimated cost:
`../docs/solver-bench.md`. Open on the chip: the virtual range next to PSRAM; the SPI0 cache in 32-bit address mode
for the lexicon above 16 MB (ESP-IDF `BOOTLOADER_CACHE_32BIT_ADDR_QUAD_FLASH`, experimental, in the bootloader
espflash writes); 4-byte writes above 16 MB (`FLASH_4BYTE_WRITES` is off: a lexicon update over the link is refused
until it is checked; `espflash write-bin` meanwhile).

## On the board

- Updates: the host sends image / dictionary / lexicon chunks to the F723 (vendor HID 0x83, `lykboard-calib brain
  flash`, `dict push`, `lexicon push`), which gathers them into SPI frames; the brain writes the app slot it is not
  running (A/B, `otadata`; the slot written is the slot selected, `brain-core/src/ota.rs`) or the data partition,
  checks the CRC (in pieces, between SPI transfers) and reboots into it once its ack is out. Strokes keep being typed
  during an update (raw keys while the dictionary is rewritten). About 100 KB/s (one USB round trip per 56 bytes, one SPI frame per 224): the dictionary
  in about 1.5 min, the lexicon in about 6 (estimate).
- Solver offload: with keymux there and agreed (`In::Host`), a miss the solver read is held up to 30 ms for keymux's
  reading (`In::OffloadAnswer`); keymux's wins when it comes in time.
- Recovery: the F723 holds GPIO0 low and pulses EN (`lykboard_board::brain_link`), the brain starts in its mask-ROM
  loader, and the host streams an image through the F723's USART2 on PD5 / PD6 (vendor HID 0x85, `lykboard-calib
  brain recover merged.bin`: SLIP, sync, optional baud change, flash begin / data / end, `otadata` erased so it boots the first
  slot). The ROM loader cannot be erased, so the brain cannot be bricked. A merged image: `espflash save-image
  --chip esp32s3 --merge --flash-size 64mb --partition-table partitions-64mb.csv ELF merged.bin`.
