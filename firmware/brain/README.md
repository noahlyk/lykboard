# Brain firmware (ESP32-S3R8, rev B)

keymux's steno engine and lyk's solver behind the SPI link to the F723 (`../../docs/ARCHITECTURE.md` 5). The logic
is in host-tested crates (`../steno-engine`, `../steno-solver`, `../brain-core`, `../protocol`); this crate is only
the chip glue: heap and PSRAM, SPI slave with DMA, the IRQ line, the partition table, flash mapping, A/B updates.

**Compiled, not run** (2026-12-06): `cargo +esp build --release` and `clippy -D warnings` are clean (esp-hal 1.2.3,
esp-rtos 0.4, esp-storage 0.10, esp-bootloader-esp-idf 0.6, Xtensa rustc 1.97 nightly from `espup`), and the merged image
boots to its first log line in Espressif's QEMU (below). Rebuilt 2026-12-18 on the same toolchain: build and clippy clean, app 1,729,184 B (66 % of the slot). Clippy also passes with `clippy::pedantic` and `nursery` on (the owner's `RUSTFLAGS`): `src/main.rs` carries the same crate-wide opt-outs as the other firmware crates. Nothing has run on a chip. The calls still unverified on
hardware are listed at the end of this file.

## Toolchain (once)

```
cargo install espup espflash      # espflash also writes the partition table and the bootloader
espup install                     # Xtensa Rust toolchain ("esp" channel) + LLVM; writes ~/export-esp.sh
```

`make brain-build` (from the repo root) sources `~/export-esp.sh` itself (`ESP_ENV=...` to change it); by hand:
`. ~/export-esp.sh` in each shell that builds the brain. `rust-toolchain.toml` pins the `esp` channel. The linker
arguments (`-Tlinkall.x`, `-nostartfiles`) come from `build.rs`, not `rustflags`: a `RUSTFLAGS` in the environment
replaces the config file's `rustflags` and the link then fails (undefined `__exception`). `Cargo.lock` is committed
(`--locked`): it holds `esp-rom-sys` 0.1.5, which esp-storage 0.10 needs (0.1.4 lacks `esp_rom_spiflash_write_encrypted`),
and that needs Rust 1.95.

## Build and flash (dev board, USB on the ESP32-S3)

```
make brain-build        # cargo +esp build --release --locked   (under 1 min with the dependencies built)
make brain-clippy       # clippy -D warnings, +esp
make brain-image        # firmware/brain/target/brain-merged.bin: bootloader + table + app, no padding; prints sizes (`FLASH_MB=64` for a 64 MB chip)
```

Flash it either as the merged image (`espflash write-bin 0x0 firmware/brain/target/brain-merged.bin`; no padding, so
`dict` and `lexicon` survive) or straight from
the ELF with the monitor (`cd firmware/brain && . ~/export-esp.sh && cargo +esp run --release`: `espflash flash --monitor`
with the 128 MB table, from `.cargo/config.toml`; on a 64 MB chip pass the `-64mb` table and size).

**Two images, do not mix them up** (by hand, in `firmware/brain`, after `. ~/export-esp.sh`):

```
# recovery (bootloader + table + app), what `make brain-image` writes:
espflash save-image --chip esp32s3 --merge --skip-padding --flash-size 128mb --partition-table partitions-128mb.csv \
  target/xtensa-esp32s3-none-elf/release/steno-brain target/brain-merged.bin
# app only, for `lykboard-calib brain flash`: no --merge
espflash save-image --chip esp32s3 --flash-size 128mb target/xtensa-esp32s3-none-elf/release/steno-brain brain-app.bin
```

**Never leave out `--skip-padding`:** the merged image is then padded with 0xFF to the flash size. `lykboard-calib brain
recover` refuses it, and `espflash write-bin 0x0` of it **erases the dictionary and lexicon**.
`lykboard-calib brain flash` refuses a merged image; `brain recover` checks what it wrote against the ROM's MD5.
`espflash partition-table FILE` checks a table (it is the checker that rejected `data` partitions with a custom subtype: see below).

| Table | Chip | `dict` (from 0x520000) | `lexicon` |
|---|---|---|---|
| `partitions-128mb.csv` (default) | W25Q01JVZEIQ | 42.9 MB | 80 MB from 0x3000000 |
| `partitions-64mb.csv` | W25Q512JVEIQ | 10.9 MB | 48 MB from 0x1000000 |

Both: `overlay` (the dictionary overlay, 60 KB at 0x11000, the gap between `otadata` and `ota_0`; added 2026-12-27
without moving anything: a chip whose table predates it uses the same range unlisted when no partition overlaps it,
so the app-only `brain flash` is enough and the dictionary stays; `docs/board-sync.md`). Two 2.5 MB app slots below 16 MB (ROM loader, 3-byte flash commands). One firmware runs on both: it reads the
table from the flash and cuts it to the size in the chip's JEDEC id. Above 16 MB (the lexicon, a dictionary over
10.9 MB) the brain writes with the chip's 4-byte commands, on only when their check at start passes (below, "Writing
above 16 MB"); a brain firmware without them takes a dictionary only up to 16 MB (10.9 MB) and no lexicon. `dict` and `lexicon` are a custom partition type (0x40,
subtypes 0x01 and 0x02), not `data` with a custom subtype: `espflash` (esp-idf-part 0.6) panics on the latter, as does
`esp-bootloader-esp-idf`'s `partition_type()`.

**W25Q01JV needs VDD_SPI fed from +3V3B** (done on the board: `pcb/brain-pins.md`): it may draw 80 mA reading (datasheet Rev F p76), which
through the ESP32-S3's 14 ohm VDD_SPI switch leaves 2.2 V, below its 2.7 V minimum.

Data partitions (your keymux steno folder, `docs/USAGE.md`):

```
cargo run --release -p steno-brain-tools --bin steno-dict-pack -- -o dict.bin STENO_FOLDER
cargo run --release -p steno-brain-tools --bin steno-lexicon-pack -- STENO_FOLDER/05-lyk-solver.bin -o lexicon.bin
lykboard-calib dict push dict.bin            # over the board's link
lykboard-calib lexicon push lexicon.bin      # likewise; lands at 0x3000000 (0x1000000 on the 64 MB table)
# or over the brain's own USB:
espflash write-bin 0x520000 dict.bin
espflash write-bin 0x3000000 lexicon.bin    # 0x1000000 on the 64 MB table
```

The lexicon partition is two banks (`steno_brain_core::partitions::Home`): half the partition each (40 MB at 0x3000000
and 0x5800000; 24 MB at 0x1000000 and 0x2800000 on the 64 MB table), the last 4 KB of a bank its generation. `lexicon
push` writes the bank not in use and the start opens the complete bank with the higher generation that this
firmware's solver reads, so a push cut off leaves the old lexicon in use. `espflash write-bin` at the partition's
start writes bank 0 and no generation: it is opened only while bank 1 holds no complete lexicon with a generation
(`brain bootlog`: `lexicon: Some(Bank(1))`); then erase bank 1's first sector too
(`espflash erase-region 0x5800000 0x1000`), or use `lexicon push`. An image longer than a bank goes from the
partition's start, in place.

## Sizes (release, 2026-12-07, `size -A`)

| What | Size | Limit |
|---|---|---|
| App image (the part of the ELF that is flashed) | 1,729,168 B | 2,621,440 B slot: **66 %, 0.85 MB spare** |
| Merged image without padding (bootloader + table + app) | 1,860,240 B | |
| Flash-mapped code (`.text`, IROM) / rodata | 1,270,337 / 393,992 B | |
| IRAM (`.vectors` + `.rwtext`) | 14,700 B | about 296 KB |
| Static DRAM (`.data` 20,656 + `.bss` 169,136, of which the 160 KB heap array) | 189,792 B | `dram_seg` 341,760 B |
| Main stack (what is left of `dram_seg`) | 137,264 B | the link asserts 128 KB |
| `dram2` (72 KB, `0x3FCDB700-0x3FCED710`) | unused | could be a second heap region |

The big working memory (history, solver) goes to the 8 MB PSRAM through `esp_alloc::psram_allocator!`, not counted here.

## Emulator (QEMU, boots to the first log line)

Espressif's QEMU fork has an `esp32s3` machine (prebuilt: `gh release download -R espressif/qemu`, the
`qemu-xtensa-softmmu-...-x86_64-linux-gnu.tar.xz`; it needs the system `libslirp`). It only takes 2-16 MB flash images,
so the image is cut to 16 MB (the lexicon partition then lies outside the emulated flash: the brain starts
without dictionary or solver, which is also what a blank board does):

```
truncate -s 16M merged.bin     # after `make brain-image`, padded: espflash save-image without --skip-padding, then truncate
qemu-system-xtensa -nographic -machine esp32s3 -drive file=merged.bin,if=mtd,format=raw \
  -global driver=ssi_psram,property=is_octal,value=true -m 8M
```

Seen: ROM, the ESP-IDF 2nd stage bootloader reading the table (custom type 0x40 included), `Loaded app from partition at
offset 0x20000`, then `steno-brain 0.1.0` and `dictionary false, solver false`. That covers the clock, heap, PSRAM
allocator, `esp_rtos::start`, the partition table read and the data partition probe; the SPI slave, the IRQ lines, the
MMU mapping and flash writes are not exercised (no F723, no data partitions, QEMU's flash controller).

## Reading the partitions (`src/flash.rs`, UNVERIFIED on the chip)

The MMU maps about 32 MB of data-bus address space for rodata, PSRAM and everything else; the lexicon (33.7 MB) and
the dictionary (8 MB) do not fit at once. The brain takes a 20 MB virtual range (0x3CC0_0000-0x3DFF_FFFF, above
rodata and the 8 MB of PSRAM: check on the chip) and maps:

- nothing for the lexicon's hottest 5.4 MB (`steno_solver::pin_plan`, hottest first, `LEXICON_RAM` in `main.rs`: the
  trie's node words and count blocks, the masks, the word text ends, the known-word table): they are copied into the
  PSRAM at start and read there (a cache line from the PSRAM is quicker than one from the flash, and a stroke
  fetches thousands);
- the lexicon's next sections whole (14 MB), read as slices;
- the rest of the lexicon (the name lane, the context tables) through a window of 64 pages of 64 KB, the dictionary
  through 32 (`steno_pages::Window`, least recently used page remapped: ROM `Cache_Dbus_MMU_Set` +
  `Cache_Invalidate_Addr`).

The lexicon is flat format 3 (27.6 MB for lyk's 28.7 MB blob; `firmware/docs/solver-bench.md`): an image of format 2
does not open (`dictionary true, solver false`, and `brain status` says NO LEXICON), so a brain from `a1b77f0` on needs
its lexicon pushed again with a `lykboard-calib` built from the same commit.

A partition whose image fits its pages is mapped whole instead. Page-miss counts and their estimated cost:
`../docs/solver-bench.md`. Open on the chip: the virtual range next to PSRAM.

Above 16 MB the cache needs 32-bit addresses: the SPI0 controller sends 24 address bits by default, so a page mapped
at 0x3000000 would read 0x0 (the bootloader). ESP-IDF sets this in its bootloader (`BOOTLOADER_CACHE_32BIT_ADDR_QUAD_FLASH`,
`bootloader_flash_32bits_address_map_enable`); the bootloader espflash writes is not built with it, so the brain does
it itself (`src/spi_nor.rs`, `cache_four_byte`) the first time it opens an image that reaches above 16 MB: with both
caches suspended, from IRAM, it gives SPI0 a 32-bit address (`USER1` bit length 31, `CACHE_FCTRL`
`CACHE_USR_CMD_4BYTE`) and the 4-byte read command of the bus mode the bootloader left (`0xBC` for DIO, `0xEC` QIO,
...; the dummy clocks stay, the same for both forms), as the ROM's `esp_rom_opiflash_cache_mode_config` does
(disassembled from Espressif's `esp32s3_rev0_rom.elf`). Then it compares 64 mapped bytes above 16 MB with a 4-byte
read of the same bytes; on a mismatch nothing above 16 MB is mapped (no solver, the log says why). A board without a
lexicon never switches.

## Writing above 16 MB (`src/spi_nor.rs`, `steno-brain-core` `nor` and `store`)

The ROM routines `esp-storage` calls build 3-byte addresses: a write at 0x3000000 would land at 0x0. Below 16 MB the
brain keeps using them (the dictionary push and the overlay, unchanged); at and above 16 MB it sends the W25Q01JV's
own 4-byte commands through SPI1, one transaction each (64 bytes at most, SPI1's buffer): Fast Read `0Ch`, Page
Program `12h`, Sector Erase `21h`, 64 KB Block Erase `DCh` (datasheet rev E). The chip stays in its power-up 3-byte
mode (`B7h` is never sent), so the ROM loader and the bootloader are never surprised, whatever is cut off when. Both
dies of the W25Q01JV work the same: the address picks the die, Write Enable goes to both, Read Status answers for the
die of the command just sent.

- Each program or erase: Write Enable, Read Status must show WEL (else: refused, the chip is protected or silent), the
  command, then Read Status until not busy (timeouts twice the datasheet maximum: 10 ms, 800 ms, 4 s). It all runs from
  IRAM with interrupts off and touches only registers and the stack, as `esp-storage` does around the ROM routines:
  nothing is fetched through the cache while the chip cannot answer (one core runs). SPI1's registers are put back
  after every transaction.
- At start the brain reads 64 bytes of the partition table both ways (ROM, 3-byte; SPI1, 4-byte): only when they match
  (and are not blank) are 4-byte commands used, and the brain says so with cap `LEXICON_UPDATE`
  (`lykboard-calib brain status`: `lexicon-update yes`). Log line: `flash above 16 MB: 4-byte commands checked`.
- Every 4-byte program is read back at once (a byte that did not take fails its chunk), and the commit reads the whole
  partition back for its CRC, as for every update.
- Every write and erase is placed by `steno_brain_core::partitions::Parts::place`: inside its partition, past the
  bootloader and table (0x9000), and clear of every other entry (app slots, dictionary, overlay, `otadata`), else
  refused before anything is erased.
- Lexicon push time, computed (not measured): about 610,000 host reports of 56 bytes at about 0.3 ms (3 minutes),
  153,000 link frames at 0.5-1.5 ms (1.3-3.8 minutes, programs included: 0.7 ms per 256 bytes), 523 block erases of
  150 ms (78 s), the CRC pass 5-10 s (SPI1 at 40-80 MHz, under the F723's 60 s commit timeout): 6-9 minutes. The same
  begin / chunk / commit and 64 KB block erases as the dictionary push; the proposed streaming push
  (`docs/board-sync.md`, phase 2) would bring it near 2.5 minutes.
- While the lexicon is rewritten the solver is paused, and stays paused after a push that failed or was given up
  until the restart (the mapping would read an erased lexicon).

## On the board

- Updates: the host sends image / dictionary / lexicon chunks to the F723 (vendor HID 0x83, `lykboard-calib brain
  flash`, `dict push`, `lexicon push`), which gathers them into SPI frames; the brain writes the app slot it is not
  running (A/B, `otadata`; the slot written is the slot selected, `brain-core/src/ota.rs`) or the data partition,
  checks the CRC (in pieces, between SPI transfers) and reboots into it once its ack is out. Strokes keep being typed
  during an update (raw keys while the dictionary is rewritten, or handed to keymux when it takes them). About 40 KB/s
  seen on the board (9.6 MB in about 4 minutes); with 64 KB block erases and the vendor interface polled every 125 us,
  computed 1.5-2.5 minutes (`docs/board-sync.md`, "Full pushes faster"; not measured yet). The 34 MB lexicon: 6-9
  minutes computed ("Writing above 16 MB" above); about 14 minutes at the 40 KB/s seen.
- A stalled step (2026-12-28: `brain flash` failed with "the brain did not answer in time" at random offsets): the
  F723 waits 10 s for each step's ack (`STEP_MS`, was 3 s); time it could not clock the brain itself (a store
  erase stalls the whole F723 for 0.25-0.5 s, a busy executor: `steno_hands::link::STALL_MS`) counts neither as the
  brain's silence nor against the step; the learner's store saves wait while an update runs; the tool starts a push
  over (up to 3 tries) when a step still runs out of time, and no longer drains the queue before each of a push's
  32,000 steps (that cost it about 7x its speed).
- The cause of those failures (found 2026-12-29, a host simulation gives the same messages, "Chunk at 168: the brain
  did not answer in time" and "Begin at N ... (the board took 0 bytes)"): the F723's link task read its clock, clocked a
  frame (0.2 ms), and judged the update by that reading; a step the vendor task took meanwhile carried a reading one
  millisecond later, so its wait came out as minus one (49 days, wrapping) and it timed out at once. About one link
  chunk in a hundred, so no long push got through. Fixed three ways: waits are never negative
  (`steno_hands::tagteam::elapsed`), the link task reads its clock again after the transfer, and a step taken during
  a stall of the F723 starts its wait when it was taken. Two more found by the same simulation: only the answer that
  names the step's own frame number moves an update on (an abort's ack was taken for the next begin's), and a send
  counts as a try only when the brain answered after it without taking it (a chunk the brain missed once and then
  took, with a 2 s block erase behind it, ran out of tries the moment the brain was back: "no brain"). Host test:
  `a_whole_lexicon_goes_through_a_link_with_stalls_on_both_chips` (27.6 MB, `calib/src/brain.rs`). Not run on the
  board yet.
- Live dictionary edits: the overlay (`brain-core/src/overlay.rs`, two banks of 28 KB in the `overlay` range) holds
  put / delete records over the packed dictionary, read first by every lookup; requests 0x88-0x8C come relayed by the
  F723 (`lykboard-calib dict put KAT cat`, `docs/board-sync.md`). A block erase (64 KB, about 150 ms) speeds up full
  pushes. `brain recover` erases the overlay (its merged image pads the gap with 0xFF), not the dictionary.
- Solver race: with keymux there and agreed (`In::Host`, tag-team `SOLVER_RACE`) and a lexicon loaded, a question the
  solver cannot read in its first go goes to keymux at once (0x82) while the brain reads it on in slices; keymux's
  answer (`In::RaceAnswer`) carries its solver blob's id and is taken only when that is the brain's own
  (`brain.blob_id`), and only for the question asked. The brain never waits for it. While keymux answers, the first
  go is 5 ms (`OFFLOAD_FIRST_US`), the brain holds off its own reading up to 6 ms after the question goes out
  (`OFFLOAD_PAUSE_MS`: the loop keeps its slave armed so the answer's transfer lands) and a slice with a question out
  is 4 ms (`OFFLOAD_SLICE_US`); two of a stroke's questions in a row unanswered in 30 ms end that. Every keymux reading typed is read again by the brain when it is idle, 2 ms a go: a
  mismatch turns the race off until a restart. `lykboard-calib brain status` prints the race's page (questions,
  keymux first, brain first, timeouts, refused, mismatches, round trip).
- The link's turns (`steno_brain_core::turn`, `link::caps::READY_LINE`): the brain's IRQ line is also its ready line.
  It is low only while the slave is armed, let go when the F723's select falls, and pulled for a frame that wants out
  or when the F723 asks (its line low, its select still high); the F723 clocks a frame of its own only then (after
  50 ms anyway), so none is clocked into a slave that is not armed. A slice of a slow stroke waits (1 ms at most, once
  a frame) for a frame the line asks for, and the line is let go for the slice; the UART log, the status page and the
  overlay's background erase run only while the line is high. A frame the F723 did lose (a brain from before, a grant
  that never came) goes again after 1 ms, doubling up to the old resend time. `lykboard-calib brain status` prints
  both chips' counts (detail page 6) and what held the loop by its finer causes (a hello, keys, settings, an idle
  frame, the log, the status page, arming). Host model: `brain-core/tests/turn.rs`. Not run on the board.
- Slow solver strokes (no keymux to ask): a stroke's first go has 15 ms (`SOLVER_BUDGET_US`; it was keymux's 30).
  One that runs out is taken back untyped and read on in slices of 15 ms (`SOLVER_SLICE_US`) between the link's
  transfers (`Session::work` in the transfer wait), the solver going on where the slice before stopped, up to 4 s in
  all (`SOLVER_SLOW_BUDGET_US`; only then is a reading typed cut short, the keys read back as sounds: `STWI` came out
  "stwih" for *city*, 2026-12-28). Every frame meanwhile carries `flags::BUSY`; the brain's loop is never away from
  the link for longer than a slice (35 ms in the simulation; one reading of up to 1.5 s before, 1,085 ms seen on the
  board). Strokes struck meanwhile queue on the F723 and are typed after it, in order.
- Where a solver stroke's time goes: `lykboard-calib brain status` also prints, from the brain's own clock, the mean
  per solver stroke from first go to answer and its parts (inside the solver, around it, between goes), strokes by
  goes and why a first go ran out, questions and remembered answers, beam steps, the page windows' reads and remaps,
  strokes that waited, the longest go, strokes read ahead; and the link (how long the slave is not armed after a
  transfer, how long the F723 takes to clock a frame the line asked for) and the memory (how many of the solver's
  lists lie in internal RAM, the heap's kind and what the start left free). Two pages of
  `steno_protocol::dict::Detail`, asked with a dictionary overlay status request whose byte 6 is the page: relayed
  whole, no F723 update needed. `firmware/docs/solver-bench.md` has the model they are read against. Two more
  pages since round three: every go at every stroke and what the longest was made of (the solver's readings, the key
  groups the outline commands ask for, copies of the history, the rest), what held the loop by cause (a stroke's
  frame, work between transfers, the overlay's flash, an update, anything else), and why the brain last started.
- A panic: the handler in `main.rs` says it on the UART, keeps its message, place and two return addresses in the
  RTC's fast RAM (`steno_brain_core::crash`, 128 bytes a software reset leaves alone) and restarts at once; the next
  start logs it and the status shows it with the chip's reset reason. Three panics right after a start and it stays
  down. The F723's reset line and a power-up clear the record: "no panic kept" with reason 0x01 means one of those.
- The heap's PSRAM is 2.3 MB for everything that is not the solver's home lists: the remembered readings are kept
  within 640 KB (`MEMO_BYTES`), the lists a heavy stroke made grow within 768 KB from one run to the next
  (`KEPT_BYTES`); an allocation that finds no room is a panic. The link's page has the PSRAM free at the last look
  (one every five minutes: the look walks the heap) and the least at any.
- The overlay's spare bank is erased ahead of the next compaction, a sector every 500 ms when no stroke is owed
  (`Session::tidy`): a sector's erase is some 50 ms in which nothing serves the link, seven on end were 195 ms.
- Memory: the heap is TLSF (`.cargo/config.toml`) over 72 KB of internal RAM the bootloader gave back
  (`dram2_seg`), 160 KB beside the program's data, then the PSRAM. The solver's lists (`Solver::scratch`, 222 KB) are
  made first and so lie in the internal RAM; the boot log and the status say how many do.
- Strokes read ahead: the F723's first-up question (a chord's first key up) starts the brain reading that stroke
  (`Brain::read_ahead`, goes of 10 ms, `SOLVER_AHEAD_US`); nothing is typed and nothing changes until the stroke comes.
- Solver timing on the chip: `lykboard-calib brain status` prints the strokes the solver read since the brain
  started, their time at the median, 95 % and 99 %, the longest, and a cache line's fetch from flash and from the
  trie's copy in RAM (`steno_protocol::dict::SolverStats`, in the free bytes of a dictionary overlay status, which
  the F723 relays whole: no F723 update needed).
- Recovery: the F723 holds GPIO0 low and pulses EN (`lykboard_board::brain_link`), the brain starts in its mask-ROM
  loader, and the host streams an image through the F723's USART2 on PD5 / PD6 (vendor HID 0x85, `lykboard-calib
  brain recover target/brain-merged.bin`: SLIP, sync, optional baud change, flash begin / data, an MD5 check (no flash end), `otadata` erased so it
  boots the first slot). The ROM loader cannot be erased, so the brain cannot be bricked. Image: `make brain-image`.
- Manual ROM loader (adapter on J400 pads 9 / 10): F723 built `--no-default-features`, hold J400 pad 7 (`BRAIN_BOOT`) to
  GND, then connect pad 8 (`BRAIN_EN`) to +3V3B (C421). R400 only pulls EN **down**: remove the wire to reset. Never
  tie pad 8 high while the F723 (PD14) drives it.
- The brain's own USB (TP17 D-, TP18 D+, GND): leave the cable's 5 V unconnected when the board is powered.

## Still unverified (reading the crate sources settled the API, not the behaviour)

- ROM `Cache_Dbus_MMU_Set` / `Cache_Invalidate_Addr` (both symbols exist in `esp-rom-sys`'s ESP32-S3 ROM linker script;
  the signatures are ESP-IDF's) on the 0x3CC0_0000-0x3DFF_FFFF range: that it does not collide with rodata or the PSRAM
  mapping, and that `booted_partition()` (which reads MMU entry 0) is untouched.
- The 4-byte path above 16 MB (`src/spi_nor.rs`): SPI1 user transactions set as ESP-IDF's `spimem_flash_ll.h` does
  (the encodings are host-tested), the ROM's extra SPI1 read dummy (`g_rom_spiflash_dummy_len_plus[1]`) read from the
  ROM's data; guarded by the start-up check against the ROM's read, so a wrong setup turns lexicon writes off instead
  of writing somewhere else.
- The SPI0 cache's switch to 4-byte reads while the app runs from flash (ESP-IDF does it in its bootloader, before
  any code runs from flash): the riskiest call. If it were wrong the brain would stop at the log line `SPI0 cache:
  switching to 4-byte reads` on every boot with a lexicon present: `lykboard-calib brain recover` with an older image
  (which never switches) brings it back; the lexicon stays.
- The overlay range (0x11000-0x20000) on the chip: that espflash and the bootloader leave it alone (they write only
  bootloader, table and app), and `esp-storage`'s 64 KB block erase for an aligned range (`erase_block`).
- OTA: `Ota::set_current_app_partition` on this table and the bootloader's A/B choice (host-tested logic in
  `brain-core/src/ota.rs`; the crate calls are compiled, not run).
- The SPI2 slave with DMA on GPIO10-13 and the IRQ lines against the real F723 (`esp_hal::spi::slave` is marked unstable).
- Log output: `esp-println` `auto` prints on USB Serial/JTAG once a host is seen on it, else on UART0, which is wired to
  the F723's USART2.

## The link in the log (`lykboard-calib brain bootlog`)

The board keeps clocking the SPI link while `brain bootlog` reads the UART, so the boot log shows the brain's side of a
running link (`src/main.rs`, counters in `steno-brain-core::diag`):

- once at start: `engine ready`, then each link pad's IO_MUX function, input enable, pulls and RTC mux, the GPIO
  matrix entries for FSPICS0 / FSPICLK / FSPID and GPIO13's output, SPI2's registers, the pads' levels;
- `link: SPI2 slave armed` the first time `spi.transfer` arms; `link: spi.transfer failed: <error>` (the first 5);
  `link: first transfer done, N bits, F723 sent [..]` when the F723 first clocks a frame through;
- every second (every 10 s after 2 min): armed / done / framed / arm-error counts, pad samples taken while armed with
  CS low, HOST_IRQ low, SCK high and MISO low while CS was low, the last transfer's bit count and first bytes, the
  pads now, and a one-line verdict naming the line that never moves.

Two settings esp-hal 1.2.3 leaves out and ESP-IDF's slave driver makes are set after the driver: `SPI_USR_MISO` and
`SPI_USR_MOSI` (`spi_slave_hal_enable_data_line`); MISO's pad input is enabled so the pads read back what is driven.

