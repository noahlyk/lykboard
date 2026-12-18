# Firmware build status

2026-12-18, branch `wireless-fw` (from `wireless-final` 3ad749e); the `app`, `bench`, `calib`, `common` and `protocol` rows were re-measured on branch `wireless-fw-scan` (DTCM move, `Diag`, `sof_lock`). rustc 1.100.1 (stable, `thumbv7em-none-eabihf`),
Xtensa `esp` toolchain rustc 1.97.0-nightly for the brain. **Everything below is built, linted and (host crates)
tested; nothing has run on a chip.** "Only read" = checked against a datasheet or netlist by a test or by eye, not
exercised. Sizes are `arm-none-eabi-size` / `size -A` of the release ELF (flash = text + rodata + data).

## Table

| Crate | Target | Build | Clippy `-D warnings` | fmt | Tests | Size (flash / RAM, of the chip) | Only read | Needs hardware |
|---|---|---|---|---|---|---|---|---|
| `app` (wired, default features incl. `brain`) | STM32F723VE, thumbv7em-none-eabihf | `cargo fw-build` ok | `cargo fw-clippy` ok | ok | n/a (target crate) | 143,148 B = 31.2 % of the 448 KB app region (flash = text + vectors + .data by `size -A`; the earlier 173,780 B counted something else, the same formula gives 151,504 B for that ELF); DTCM data+bss **30,132 B = 46.0 %** of 64 KB (was 57,868 B = 88 %); SRAM static 42,968 B, 128 KB stack asserted at link; link fails above 90 % DTCM | clock tree, ADC levels, sector sizes (stm32-metapac, not RM0431), HS PHY bring-up | everything: USB HS, scan, ADC, DFU, HID |
| `app` `--no-default-features` (no brain) | same | `cargo fw-build-nobrain` ok | `cargo fw-clippy-nobrain` ok | ok | n/a | 125,668 B = 27.4 % of 448 KB; DTCM 29,512 B = 45.0 % | | |
| `app` `--features wireless` (rev C) | same | `cargo fw-build-wireless` ok | `cargo fw-clippy-wireless` ok (after the pins.rs doc fix below) | ok | n/a | 159,608 B = 34.8 % of 448 KB; DTCM 32,984 B = **50.3 % of 64 KB** (was 60,720 B = 92.7 %); SRAM 42,968 B; with `sof_lock` 162,188 B and 33,144 B | UART8 link, power tiers | radio link, battery ADC, charger and switch pins |
| **depth strokes** (branch `wireless-steno-depth` from `wireless-final` 75bafc9): `common/src/strokecfg.rs`, `hands/src/depthstroke.rs`, `hands/src/scankeys.rs` (`scan_depth`), profile page v3, protocol 8 (0x4D, 0x4E, 0x4F, 0x55), `calib stroke ...`, `docs/steno-depth-explainer.html` | x86_64 and STM32F723VE | host: `cargo test --locked` (**1072 passed, 0 failed, 12 ignored**, 114 test binaries, `--test-threads=4`; the ignored are the 5 earlier ones, a debug aid and 6 simulator reports that run with `--ignored`; `common` 431, `hands` 116, `calib` 47); app: `cargo fw-build`, `fw-build-wireless`, `fw-build-nobrain` ok | `cargo clippy --locked --all-targets -- -D warnings`, `cargo --locked fw-clippy`, `fw-clippy-wireless` ok | ok | new tests: `strokecfg` 5 + `tests/stroke` 3 + 2 page tests (v2 page still loads), `depthstroke` 15 unit, `depthstroke_scan` 4 (byte-identical outside steno, leaving mid-stroke), `depthstroke_sim` 3 (+6 ignored reports, +1 ignored debug aid), `golden` 2, `calib/stroke` 4; `node firmware/tools/check-explainer.js` (JS port equals Rust on 21 traces) | DTCM data + bss **30,596 B = 46.7 %** wired (was 30,132 B, **+464 B**: 92 B per slot x 4 x the copies the profile service keeps), 33,632 B = 51.3 % wireless (this row's earlier 32,984 B was measured on another commit, so the delta there is not exact); wired ELF text + vectors + data 133,020 B, rodata 21,056 B; engine state 4,032 B in SRAM (the steno state) | the engine's CPU per scan, real finger motion, real sensor noise, reach per key | everything: nothing has run on a board, every number in `firmware/docs/depth-strokes.md` is from the simulator |
| `bootloader` | same | ok | ok | ok | n/a | 22,548 B = 68.8 % of its 32 KB (sectors 0-1); RAM 3,868 B | R1C1 threshold, jump to 0x0801_0000 | DFU entry, ROM-loader first flash, `dfu-util` path |
| `board` | same | ok (inside app) | ok | ok | n/a | in app | PHY driver written from ST's sources | USB HS enumeration at 480 Mbit/s |
| host crates (**1072 passed, 0 failed, 12 ignored** on `wireless-steno-depth` after the depth-stroke work, 2026-12-18; **1047 passed, 0 failed, 5 ignored** on `wireless-fw-perf` before, 2026-12-18, `cargo test --locked`, was 991: +18 `radio-link/tests/channels`, +19 `hardening`, +5 `txauto`, +11 `radio-sim/tests/adaptation`, `flash` rewritten (4 to 7); the per-crate counts below predate the scan work): `common` 385, `keyengine` 59, `leds` 29, `pages` 3, `protocol` 12, `steno-engine` 133, `steno-solver` 2, `hands` 93, `brain-core` 45, `brain-tools` 5, `calib` 42, `bench` 7, `radio-link` 70 (new: layout 5, image 5, update 14, update_link 7) | x86_64 | `cargo test --locked` | `cargo clippy --locked --all-targets -- -D warnings` ok | ok | **885 passed, 0 failed, 2 ignored** (91 test binaries, `--test-threads=4`) | n/a | HID protocol vs a real host, `lykboard-calib` against a board (`lykboard-bench --selftest` passes on its simulated board) | |
| `radio-fw/keyboard` -> `lykboard-radio` | nRF52840 (E73), thumbv7em-none-eabihf | `cargo kb` ok | `cargo kb-clippy` ok | ok | pin map: `radio-link/tests/pinmap.rs`; update receiver in `radio-link/src/update.rs` | 213,512 B = 20.4 % of 1 MB (vector table + text + rodata + data of the release ELF; 212,540 B before channel adaptation by the same formula, +972 B), runs from `0x7000` behind the bootloader; static RAM (data + bss) 24,688 B = 9.4 % of 256 KB (24,672 B before, +16 B; the 24,096 B this row used to say was counted another way) | pins against the locked keyboard netlist and E73 symbol (test), BLE through TrouBLE + SoftDevice Controller (compiles) | BLE pairing, link to the F723 UART, ESB, range, latency, power |
| `radio-fw/bootloader` -> `lykboard-boot` (keyboard module) | nRF52840, thumbv7em-none-eabihf | `cargo bl` ok | `cargo bl-clippy` ok | ok | layout vs the three `memory.x` (`radio-link/src/layout.rs` tests) | 3,848 B = 0.4 % of 1 MB (16 % of its 24 KB); RAM 472 B + 4 KB stack buffer | embassy-boot swap and trial boot (upstream code, not read line by line), jump (`VTOR`, `bootload`) | the swap, the trial boot, the jump on a chip |
| `radio-fw/bootloader` -> `lykboard-boot-dfu` (dongle) | nRF52840 | `cargo bl-rx` ok | `cargo bl-clippy` ok | ok | same; header, rollback, kind in `radio-link/src/image.rs` | 12,496 B = 1.2 % of 1 MB (51 % of 24 KB); RAM 1,888 B | USB DFU 1.1 descriptors and the DFU state machine (embassy-usb's), the signature format (read from embassy-boot's source: plain Ed25519 over SHA-512) | USB enumeration as `1209:0004`, `dfu-util -D`, signature check with `salty`, swap |
| `radio-fw/receiver` -> `lykboard-receiver` (dongle, board v3, BC840M) | nRF52840 (BC840M) | `cargo rx` ok | `cargo rx-clippy` ok | ok | pin map test (BC840M pads vs `pcb/receiver` netlist and pin audit) | 42,068 B = 4.0 % of 1 MB (vector table + text + rodata + data; 38,204 B before channel adaptation by the same formula, +3,864 B for the scan, probes, map, two pending sessions and the HMAC for `NO_SESSION`), from `0x7000`; static RAM (data + bss) 4,732 B = 1.8 % (4,476 B before, +256 B: the `Dongle` struct 264 to 504 B, the rest `.bss`) | pad -> GPIO table from Fanstel's datasheet via `check.py`; USB descriptors | USB enumeration on the real v3 board, VBUS detect, UICR write on first boot, RF, LED, button |
| host crates: `common` 385, `keyengine` 59, `leds` 29, `pages` 3, `protocol` 12, `steno-engine` 133, `steno-solver` 2, `hands` 93, `brain-core` 45, `brain-tools` 5, `calib` 33, `bench` 7, `radio-link` 71 (adds `security`, `fuzz`, `budgets`, `noalloc`, `keepalive`), `radio-sim` 29 | x86_64 | `cargo test --locked` | `cargo clippy --locked --all-targets -- -D warnings` ok | ok | **906 passed, 0 failed, 5 ignored** (103 test binaries, `--test-threads=4`; was 845 before `radio-sim`; the 5 ignored are 2 old and the 3 heavy parser fuzzers) | n/a | HID protocol vs a real host, `lykboard-calib` against a board (`lykboard-bench --selftest` passes on its simulated board) | |
| `radio-fw/keyboard` -> `lykboard-radio` | nRF52840 (E73), thumbv7em-none-eabihf | `cargo kb` ok | `cargo kb-clippy` ok | ok | pin map: `radio-link/tests/pinmap.rs` | 197,252 B = 19.2 % of 1 MB (19.4 % of the 1016 KB app region); static RAM 23,520 B = 9.0 % of 256 KB | pins against the locked keyboard netlist and E73 symbol (test), BLE through TrouBLE + SoftDevice Controller (compiles) | BLE pairing, link to the F723 UART, ESB, range, latency, power |
| `radio-fw/receiver` -> `lykboard-receiver` (dongle, board v3, BC840M) | nRF52840 (BC840M) | `cargo rx` ok | `cargo rx-clippy` ok | ok | pin map test (BC840M pads vs `pcb/receiver` netlist and pin audit) | 36,012 B = 3.5 % of 1 MB; static RAM 4,332 B = 1.7 % | pad -> GPIO table from Fanstel's datasheet via `check.py`; USB descriptors | USB enumeration on the real v3 board, VBUS detect, UICR write on first boot, RF, LED, button |
| `brain` (`steno-brain`) | ESP32-S3, xtensa-esp32s3-none-elf, `+esp` | `cargo +esp build --release --locked` ok (1 linker warning: RWX LOAD segment, esp-hal's default script) | `cargo +esp clippy --release --locked -- -D warnings` ok **after the fix below** | ok | host-side logic in `brain-core` / `steno-*` (above) | app 1,729,184 B = 66.0 % of its 2.5 MB slot (10.6 % of the 16 MB the ROM can address); merged image 1,860,256 B; static DRAM (.data + .bss) 189,792 B, 137,264 B stack | `flash.rs` MMU window (virtual range, `Cache_Dbus_MMU_Set`), partition table cut to the JEDEC size | SPI slave link, PSRAM, flash reads/writes, the 128 MB W25Q01 and its 4-byte addressing, QEMU only reached the first log line (earlier) |

`tools/50-lykboard.rules`: `udevadm verify` passes (1 file, 0 failures); not installed. `tools/flash.sh`: dry run
(`FLASH_DRY_RUN=1`) on the built wired app builds the `.bin` and prints the right `dfu-util` command; not run against a
device. `dfu-util` is installed, `probe-rs` is **not** (so no probe-rs command in this repo has been run).

## What failed and was fixed

| Failure | Cause | Fix |
|---|---|---|
| `cargo build` in `radio-fw` (both binaries together): `critical-section` "set at most one restore-state feature" | the keyboard's `nrf-mpsl` selects the u32 restore state, the receiver's cortex-m single-core implementation the bool one; a workspace build unifies the features | `default-members = ["nrf"]`, aliases `cargo kb`, `cargo rx` (+ `-clippy`): one firmware per invocation (`radio-fw/Cargo.toml`) |
| `cargo bl`/`kb` link: `.lykmeta` overlaps `.text` | the image header section is inserted after the vector table (`radio-fw/meta.x`), but cortex-m-rt starts `.text` at `_stext` right behind the vector table | `_stext` moved 16 bytes on in the two apps' `memory.x`; the built image has `LYKMETA1` at offset 256 |
| `vendor::Request::decode` panicked on an `UPDATE` report with a hostile chunk length (found by `radio-link/tests/update_link.rs`) | slice end from the length byte | `get(..)` checks |
| `cargo clippy` on the new radio-link code (`missing_const_for_fn`, `manual_is_multiple_of`, `too_long_first_doc_paragraph`, constant asserts) | the user's pedantic `RUSTFLAGS` | fixed in the code (const fns, `is_multiple_of`, `const { assert!(..) }`) |
| `cargo fw-clippy-wireless`: `too_long_first_doc_paragraph` | my new doc comments in `radio-link/src/pins.rs` | first sentence as its own paragraph |
| `cargo clippy --all-targets`: `single_char_pattern` | my new pin-map test | `'"'` |
| `cargo +esp clippy -D warnings` in `brain`: 14 errors (`cast_possible_truncation`, `future_not_send`, `used_underscore_binding`, `doc_markdown`, `missing_const_for_fn`) | the user's `RUSTFLAGS` enable `clippy::pedantic` and `clippy::nursery`; the other firmware crates opt out of the same lints crate-wide, the brain did not (its README claim "clippy clean" was for default clippy) | the same opt-out block in `brain/src/main.rs`, one `const fn` in `flash.rs` |
| Receiver on the v3 board still described the E73 and used default clock/regulator settings | board changed to BC840M | `lfclk_source = InternalRC`, `dcdc.reg0/reg1 = false`, pin constants and `PADS` table in `radio-link/src/pins.rs`, new tests (below) |
| `radio-sim` `host-suspend` / `idle-tier` scenarios (host simulation, not hardware) | the dongle passed every keepalive on to the PC (a repeated state woke a suspended PC every 100 ms); the Idle keepalive (1 s) was longer than the dongle's 250 ms scan timer (85 % of packets unanswered) | `air.rs`: repeats are no event; keepalive constants in `air.rs` (Idle 200 ms), used by `esb.rs`; `docs/wireless-sim-report.md`. `cargo kb-clippy` passes; sizes re-measured on `wireless-fw-perf` (rows above) |
| `radio-sim` `wifi1-60` and `wifi-two-1-11` scenarios (host simulation, not hardware) | the dongle always started on RF channel 5, under Wi-Fi channel 1: one network at 60 % airtime gave a median of 268 ms, 160 of 2166 states lost, 11.8 mA of radio | `radio_link::channels` (energy scan at start, 4-channel map carried in the acknowledgements, idle probes, evidence-based moves), `Phy::energy` (RSSI, **never run**), the receiver loop; median 1.72 ms, nothing lost, 0.55 mA. Also: age limit on data packets, authenticated `NO_SESSION`, HELLO token bucket, A/B settings pages with sequence numbers (a second power cut can no longer lose them), rekey test hook, `txauto` (off). `docs/wireless-sim-report.md`; `cargo fw-build-wireless`, `fw-clippy-wireless`, `kb`, `rx`, `bl`, `bl-rx` and the clippy aliases pass |

New tests (`radio-link/tests/pinmap.rs`): keyboard radio (module pin -> GPIO from the E73 symbol, nets from the locked
`pcb/kicad/netlist.md`; also the `p.P0_xx` peripherals in `keyboard/src/main.rs`); dongle (every BC840M pad with a net in
`pcb/receiver/fab/netlist.md` against `radio_link::pins::dongle::PADS` and the audit table in `check.py`; the open pads
D2, E2, F6, F7, A6 stay open; LED and button pins in `receiver/src/main.rs`). No mismatch found: the keyboard side
matched the locked netlist (RXD P0.13, TXD P0.24, WAKE P1.09, IRQ P0.05, nRESET P0.18, crystal on P0.00/P0.01) and the
dongle kept P0.05 (LED) and P0.30 (button).

## Toolchain installed

The Xtensa toolchain was **already installed** (2026-12-06, before this work): `~/.rustup/toolchains/esp` 1.7 GB,
`~/.espup/esp-clang`, `~/export-esp.sh`. `espup install` was not run again. Nothing was installed system-wide.

## Flash commands per chip (probe-rs not installed here: from its documentation, never run)

Probe: Raspberry Pi Pico with debugprobe firmware (CMSIS-DAP) or an ST-Link, wired to the board's 3V3 / DIO / CLK / RST / GND
pads. `cargo install probe-rs-tools --locked`; `probe-rs chip list | grep -i -e nrf52840 -e f723` first.

| Chip | Erase | Flash | Run / reset |
|---|---|---|---|
| nRF52840 (dongle and keyboard radio) | `probe-rs erase --chip nRF52840_xxAA --allow-erase-all` | `probe-rs download --chip nRF52840_xxAA --binary-format elf <elf>` | `probe-rs reset --chip nRF52840_xxAA` |
| STM32F723 (hands) | `probe-rs erase --chip STM32F723VETx` (the repo's name; `STM32F723VE` is the family) | `probe-rs download --chip STM32F723VETx <bootloader elf>`, then the app | `probe-rs reset --chip STM32F723VETx` |
| STM32F723 over USB | none | first time: `dfu-util -d 0483:df11 -a 0 -s 0x08000000 -D lykboard-bootloader.bin` with PP1 bridged, then `cargo fw-flash` (`firmware/README.md` "First time, over USB") | replug |
| ESP32-S3 (brain) | | `espflash write-bin 0x0 brain-merged.bin` (`make brain-image`, never without `--skip-padding`), later `lykboard-calib brain flash` | |

## First flash, in order

1. **STM32F723 (hands) first**: it is the board's only USB path and the other two are flashed through it or beside it.
   Bridge PP1, plug USB-C, `dfu-util -l` shows `0483:df11`; flash the bootloader, remove PP1, `cargo fw-flash`, install
   `tools/50-lykboard.rules` (root; by hand), then `lykboard-calib info` and `calibrate`. Gate items 1 and 2 of the
   firmware README (USB HS enumeration, scan time) decide whether the MCU stays.
2. **ESP32-S3 (brain)**: `make brain-image`, flash through the F723's ROM-loader path or `espflash` on the dev USB; then
   `lykboard-calib brain ...` for the dictionary and lexicon. QEMU boots it to the first log line; SPI, PSRAM and the
   flash window are untested.
3. **nRF52840, dongle then keyboard radio** (SWD, `radio-fw/README.md`): `erase --allow-erase-all`, `download`, `reset`;
   the first boot writes `UICR.PSELRESET` = 18 and resets once. Dongle: `lsusb -d 1209:0003`, pair with the button held.
   Flash the bootloader first (`cargo bl-rx` for the dongle, `cargo bl` for the keyboard module), then the app: the
   probe is needed this once. Keyboard module: through J800, then enable the app's `wireless` feature
   (`cargo fw-build-wireless`). Every later update of either chip goes over USB (`lykboard-calib radio update ...`,
   `firmware/radio-fw/README.md`); **replace the test signing key first** (`radio keygen`).

Order rule: the radio modules need the F723 firmware with `wireless` only for the UART link; the dongle can be tested alone
over USB first.
