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
espflash flash --chip esp32s3 --partition-table partitions.csv target/xtensa-esp32s3-none-elf/release/steno-brain
```

Data partitions (offsets from `partitions.csv`; the 32 MB table's lexicon partition is 17 MB, too small for the
current 37.7 MB flat lexicon: use `partitions-64mb.csv` with a 64 MB flash, see `../docs/solver-bench.md`):

```
cargo run --release -p steno-brain-tools --bin steno-dict-pack -- --layout lyk --keymux-order -o dict.bin DIR/0[23]-*.json
cargo run --release -p steno-brain-tools --bin steno-lexicon-pack -- 05-lyk-solver.bin -o lexicon.bin
espflash write-bin 0x620000 dict.bin
espflash write-bin 0x1020000 lexicon.bin          # 64 MB table
```

`DIR` holds lyk's dictionaries in raw keys (`lyk build --raw --out DIR`): the packer does not read lyk's alias
notation.

## On the board

- Updates: the host sends image / dictionary / lexicon chunks to the F723 (vendor HID 0x83), which passes them over
  SPI; the brain writes the app slot it is not running (A/B, `otadata`) or the data partition, checks the CRC and
  reboots into it. Steno pauses while a data partition is rewritten. (The F723's vendor handler for 0x83 is not
  written yet.)
- Recovery: the F723 holds GPIO0 low and pulses EN (`steno_board::brain_link`), the brain starts in its mask-ROM
  loader, and the host streams an image through the F723's USART3 (vendor HID 0x85; handler not written yet). The ROM
  loader cannot be erased, so the brain cannot be bricked.
