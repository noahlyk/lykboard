# Firmware (Rust, STM32F723, embassy)

Written and host-tested; **never run on hardware** (see "Hardware gate"). Why STM32F723 + Rust:
`rust-feasibility.md`. Hardware facts: `../pcb/README.md` section 5 and `../pcb/kicad/libhmk-analog.json`. Feature
map, USB interfaces and roadmap: `../docs/ARCHITECTURE.md` section 3. Vendor protocol, profiles, SOCD, WASD, binds,
stream, mouse keys, rest tracking: `docs/hid-profiles.md`. Measurement mode and test protocols: `docs/benchmarking.md`.

## Layout

```
firmware/
  Cargo.toml          workspace; host crates (common, calib) are the default members
  .cargo/config.toml  target dir, DFU runner, aliases fw-build / fw-clippy / fw-flash
  common/             no_std, host-tested: key table, keymap, calibration, rapid trigger, HID reports, protocol
    build.rs, keygen.rs  key table from pcb/kicad/libhmk-analog.json + pcb/layout.json
  board/              F723 glue for app and bootloader: clocks, USB HS PHY driver, boot key, boot request
  app/                keyboard (embassy): scan, filter, rapid trigger, NKRO at 8 kHz, vendor HID, DFU runtime
  bootloader/         direct-write USB DFU bootloader
  calib/              host CLI steno-calib (hidapi): info, status, calibrate, reset, bootloader, profile, socd, wasd, bind, stream
  bench/              host CLI steno-bench (hidapi): rate, noise, sweep, repeat, scan, --selftest on a simulated board
  docs/               hid-profiles.md (protocol), benchmarking.md (measurements)
  tools/flash.sh      cargo runner: ELF -> .bin -> dfu-util
  tools/50-steno-board.rules  udev rule for hidraw + DFU (install by hand, needs root)
```

## What each part does

- **Key table** (`common/build.rs`, `common/keygen.rs`): read at build time from the PCB generator's output, never
  hand-copied. The build fails unless every key is in the mux matrix exactly once, the pins are the stated ADC
  channels on LQFP-100 (ADC3 only on PA0-3 / PC0-3), the selects share one port, the bootloader key is channel 0 of
  its mux and the MCU is an F723. Override with `STENO_ANALOG_JSON` / `STENO_LAYOUT_JSON`. `TABLE_HASH` goes into the
  calibration page, so a page from another board revision is rejected.
- **Keymap** (`common/src/keymap.rs`): the locked layout by key id, resolved at compile time (unknown, duplicate or
  unbound key = build error). Fn layer transparent, action latched at key-down, no dual-role keys. Fn groups: F row
  media, number row F13-F24, right-hand navigation with the browser toolbar under the arrows, transport on Q-T, apps on
  Z-V; `A S D F` = Super Alt Ctrl Shift and `;` = Super are plain modifiers while Fn is held (keymux home-row order).
  Right Alt sends Right Alt (AltGr on some layouts). Media and launch keys are consumer usages (Mute, Vol,
  Prev/Play/Next, Brightness, AL Calculator, AL Email, AL Local Machine Browser = Files, AC Home = Web, AL Terminal
  Lock = Lock); desktop behaviour unchecked. Tests compare every binding with `pcb/layout.json` and spot-check
  `layout/layout.html`.
- **Rapid trigger** (`common/src/rt.rs`): per-key state machine; travel in thousandths of the calibrated travel, not
  mm. Dead zones are stretched, not clipped (edges cannot turn noise into chatter). Typing defaults in
  `common/src/settings.rs`: actuation 40 %, rapid trigger 6 % / 6 %, release hysteresis 5 %, dead zones 4 % top and
  bottom.
- **Profiles and SOCD** (`common/src/{profile,socd,engine,service}.rs`, `protocol.rs`; host side
  `calib/src/profiles.rs`): 4 slots, 8 SOCD pairs each, live over vendor HID, `SaveProfile` the only flash write.
  Spec: `docs/hid-profiles.md`.
- **Calibration** (`common/src/calib.rs`): rest (1 s average + peak-to-peak noise), then each key to the bottom once;
  either sensor direction. Page: magic, version, key count, table hash, 6 bytes per key, CRC-32; anything wrong falls
  back to power-up rest levels with a guessed span. Flash sector 3, which DFU never touches.
- **Scan** (`app/src/scan.rs`): per step one BSRR write to PE7-PE9, cycle-counted 1 us settle, ADC1/2/3 convert 4/3/3
  inputs in scan mode, DMA2 streams 4/2/0 append to per-ADC buffers; 8 steps per scan, started every 125 us by an
  embassy `Ticker` (not tied to USB start-of-frame: phase arbitrary). PE10 (TP11) high during a scan. 48 us calculated
  = 8 x (1 us settle + 4 us ADC1 + 1 us overhead), 77 us spare. DMA buffer in SRAM1 (`.dma` in `app/memory.x`, tested),
  not DTCM. Instruction cache on, data cache off (a fresh flash page reads back correctly). Thread-mode mutexes: the
  scan never masks interrupts.
- **Front end** (`common/src/frontend.rs`): raw -> filtered -> calibrated depth in one pass, no division (a reciprocal
  per key, built at calibration load, tested equal to the division), rest tracking one key per scan.
- **WASD, binds, stream** (`common/src/extras.rs`, `gamepad.rs`, `stream.rs`) and **mouse keys**
  (`common/src/mouse.rs`): `docs/hid-profiles.md`.
- **USB** (`board/src/usb.rs`, `app/src/main.rs`): OTG_HS on the internal UTMI PHY. embassy-stm32 0.6's `new_hs` does
  not set up the F72x/F73x PHY controller (and clears OTGHSULPIEN), so `board` drives the Synopsys core directly the
  way ST's `USB_HS_PHYCInit` and the F723E-DISCO example do (module comment). Interfaces 0-6 (keyboard: boot subclass,
  29-byte NKRO, boot report after SET_PROTOCOL; full table in `ARCHITECTURE.md` 3.3); FIFO about 240 of 1024 words
  (counted, not measured). Keyboard and consumer bInterval 1 = 125 us. Consumer, gamepad, stream and mouse have their
  own tasks, so a host that never polls one cannot stall key reports or the Fn+B reboot (empty-report write times out
  at 20 ms). Bus reset returns to report protocol. Remote wakeup on (the board cannot meet the 2.5 mA suspend limit).
- **Bootloader** (`bootloader/src/main.rs`): stays in DFU if the app asked (RAM word set by DFU DETACH, Fn+B or
  `steno-calib bootloader`), if R1C1 is held at power-up (read once on PA0 after 500 us for the 2.2 k / 22 nF filter),
  or if the app's vector table is invalid; else jumps to 0x0801_0000. Writes only app sectors, the first 16 bytes
  (stack pointer, reset vector) last, so an interrupted download stays in DFU. No rollback, no image CRC.

### Flash map (`common/src/flash_layout.rs`; `memory.x` files tested against it)

| Sectors | Range | Size | Use |
|---|---|---|---|
| 0-2 | 0x0800_0000-0x0800_BFFF | 48 KB | bootloader (about 20 KB) |
| 3 | 0x0800_C000-0x0800_FFFF | 16 KB | calibration page |
| 4-6 | 0x0801_0000-0x0805_FFFF | 320 KB | app (about 58 KB) |
| 7 | 0x0806_0000-0x0807_FFFF | 128 KB | profile page (4,164 bytes; a 16 KB sector would do, gate 11) |

Sector sizes (4 x 16, 64, 3 x 128 KB) from the STM32F723VE regions in stm32-metapac 21.0.0, **not re-checked against
RM0431**. RAM 256 KB from 0x2000_0000 (DTCM 64 KB + SRAM 192 KB); the top 16 bytes hold the boot request and are left
out of both linker scripts.

## Build and test (from `firmware/`, with `CARGO_BUILD_JOBS=4 nice -n 10`)

```
rustup target add thumbv7em-none-eabihf      # once
cargo test                                   # host: common + calib + bench (count: ../docs/STATUS.md)
cargo clippy --all-targets -- -D warnings    # host crates
cargo fw-build                               # app + bootloader, release, thumbv7em-none-eabihf
cargo fw-clippy                              # board + app + bootloader, -D warnings
cargo fmt --all --check
```

- Clippy is clean with the user's global `RUSTFLAGS` (pedantic + nursery as warnings), same per-crate opt-outs as
  keymux. A `RUSTFLAGS` variable replaces config rustflags, so the linker scripts come from `app/build.rs` and
  `bootloader/build.rs`, not `.cargo/config.toml`.
- Version (`steno-calib info`, USB serial): `0.1.0+g<hash>`, `.dirty` with uncommitted changes, `STENO_FW_VERSION`
  overrides. Computed when the build script reruns (HEAD, index or tags change), so a tree dirtied later can still
  show a clean-looking version.

## Flash

**First time, over USB (no probe).** The ROM USB loader listens only on PA11/PA12, not on the USB-C (PB14/PB15).
Those pins are the pads FS+ (TP13, PA12) and FS- (TP14, PA11):

1. Cut a spare USB cable (an old USB-A cable is fine): red 5 V to TP1 (VBUS), black GND to TP4, green D+ to TP13 (FS+), white D- to TP14 (FS-).
2. Bridge PP1 (BOOT0 to 3V3), plug into the PC: the board starts in the ROM loader.
3. `dfu-util -l` shows `0483:df11` STM32 BOOTLOADER. Flash the bootloader (from the tools' docs, not run here):

```
arm-none-eabi-objcopy -O binary target/thumbv7em-none-eabihf/release/steno-bootloader steno-bootloader.bin
dfu-util -a 0 -s 0x08000000 -D steno-bootloader.bin
```

4. Unplug, remove the bridge and cable, hold R1C1 while plugging in the USB-C, `cargo fw-flash`. From then on
   everything goes over the USB-C.

**SWD alternative**: 1.27 mm header in J2 (`3V3 DIO CLK RST GND`), CMSIS-DAP or ST-Link. probe-rs (not installed,
commands from its docs, not run; chip name unverified, check `probe-rs chip list | grep F723`):

```
probe-rs erase --chip STM32F723VETx
probe-rs download --chip STM32F723VETx target/thumbv7em-none-eabihf/release/steno-bootloader
probe-rs download --chip STM32F723VETx target/thumbv7em-none-eabihf/release/steno-app
probe-rs reset --chip STM32F723VETx
```

The ELFs carry their addresses; `download` erases only what it writes (calibration survives unless `erase` runs).

**Recovery**, in order of effort:
1. Bootloader intact: hold R1C1 while plugging in, `cargo fw-flash`.
2. Bootloader damaged: repeat "First time, over USB" (the ROM loader cannot be erased).
3. SWD as above, or the ROM UART loader on USART1 (PA9 TX, PA10 RX): 3.3 V USB-UART adapter on TP15 (RX) / TP16 (TX)
   and GND (adapter TX to board RX), bridge PP1, plug in or bridge PP2 (NRST to GND); remove PP1 afterwards. Flash the
   `.bin` with `stm32flash` or STM32CubeProgrammer (UART, 8E1), bootloader at `0x08000000` (from the tools' docs, not
   run; pad names from `pcb/tools/generate.py`):

```
stm32flash -w steno-bootloader.bin -v -S 0x08000000 /dev/ttyUSB0
```

**Normal update, one command:**

```
cargo fw-flash        # = cargo run --release --target thumbv7em-none-eabihf -p steno-app
```

`tools/flash.sh` converts the ELF to .bin, refuses anything not linked for 0x0801_0000 or larger than the 320 KB app
region, then runs `dfu-util -d 1209:0001,1209:0002 -w -D steno-app.bin`: DETACH reboots the app into the bootloader,
dfu-util waits and downloads, the bootloader restarts into the new app. Works also when already in the bootloader
(R1C1, Fn+B, no valid app). `FLASH_DRY_RUN=1 cargo fw-flash` prints the command (tested). The bootloader itself is
updated only through the ROM loader (FS pads or UART) or SWD. USB IDs are pid.codes test IDs (1209:0001 app,
1209:0002 bootloader): get real ones before sharing. Non-root access: install `tools/50-steno-board.rules` (not done).

## Calibrate

```
cargo run -p steno-calib -- info        # firmware version, calibration state, measured vs calculated scan time
cargo run -p steno-calib -- calibrate   # hands off for ~4 s, then press every key to the bottom once
cargo run -p steno-calib -- status      # per key: raw, rest, bottom, span, noise, clipping margin, flags
cargo run -p steno-calib -- reset       # erase the stored page
```

The board types nothing while calibrating and abandons it after 30 s of silence from the tool. `status` answers the
SC4702 range question: a clipping margin near 0 = the sensor saturates before bottom-out.

## Profiles and SOCD

```
cargo run -p steno-calib -- profile list                          # slots, active, boot
cargo run -p steno-calib -- profile activate gaming               # live, RAM only
cargo run -p steno-calib -- profile set gaming --keys R3C4,R3C5 --actuation 200 --release-point 160
cargo run -p steno-calib -- socd set gaming 0 R3C4 R3C5 last      # SOCD on one pair
cargo run -p steno-calib -- profile save                          # the only flash write; boots into the active slot
cargo run -p steno-calib -- profile get gaming --json             # machine readable (any command takes --json)
```

Boots into the last saved active profile, or `typing` when nothing valid is saved. Bytes, defaults, error codes and
semantics: `docs/hid-profiles.md`.

## Measuring

```
cargo run -p steno-bench -- --selftest                 # every analysis against a simulated board (no hardware)
cargo run -p steno-bench -- noise --key R3C4 --json    # rest noise; also sweep, repeat, scan, rate
```

Read-only measurement mode, off at power-up (one flag test per scan when off): `docs/benchmarking.md`.

## Performance (counted from the code or measured on a desktop core, not on the chip)

Hot path `Engine::process` (`common/src/engine.rs`): O(keys) over fixed arrays, no heap, no float, no division.

| Step | Cost per key per scan |
|---|---|
| depth to dead-zone-stretched depth (`rt::Scaler`) | 2 compares, one 32x32->64 multiply and shift (reciprocal computed at profile activation; was a 32-bit division) |
| rapid trigger (`KeyState::update_scaled`) | a few integer compares, at most 3 stores |
| output and depth stores | 2 byte/halfword stores |

Per scan: two flag loads for a pending switch or edit (the O(keys + pairs) recompile runs only after a command,
`#[cold]`), one `resolve` per enabled SOCD pair (about 15 integer ops; none enabled = loop skipped). Profile commands
run in `vendor_task`. Measurement mode off costs one relaxed atomic load and a branch per scan (`scan_task`) and per
report (`hid_task`). RAM: 4 slots x about 1.1 KB plus about 40 bytes per key in `Engine`. Tests:
`common/tests/rt.rs::scaler_equals_division_for_every_usable_width_and_input`, `common/tests/engine.rs` (incl. a
30 000-scan random run per mode for the one-key-per-pair guarantee), `common/tests/socd.rs`.

Whole scan, 2026-12-02 (`cargo run --release -p steno-common --example hotpath`; ratios matter, not nanoseconds):

| Stage | Before | Now | How |
|---|---|---|---|
| ADC buffers to readings by key | 84 ns | 36 ns | one lookup per key (`scan::KEY_SRC`, compile time) |
| filter + calibrated depth | 178 ns | 108 ns | reciprocal, direction resolved once; includes rest tracking |
| rapid trigger, SOCD, extras | 121 ns | 121 ns | unchanged |
| report | every scan | on a key edge | idle scans reuse the last report |
| **whole scan** | **565 ns** | **345 ns** | 39 % less |

No 64-bit division left in the scan task (checked in the release disassembly; scan time stored in cycles, stick
normalisation 32-bit). Unused mouse keys and binds cost a counter and a count check. Not done (needs the board):
starting the scan from USB start-of-frame (today up to 125 us extra latency).

## Hardware gate: nothing below has been tested

Order matters: 1 decides whether the MCU stays.

1. **USB HS on the internal PHY**, STM32F723E-DISCO first (it also has a 25 MHz HSE): `board::usb` PHY bring-up
   (OTGPHYCEN, ULPI clock, USBPHYC LDO/PLL/tune for 25 MHz), HS chirp, enumeration at 480 Mbit/s, suspend/resume,
   device-qualifier. On a full-speed fallback bInterval 1 means 1 ms.
2. **8 kHz**: host polls every 125 us (usbmon or an evhz-style tool), reports keep up (`hid_task` waits on each IN).
3. **Clocks**: 25 MHz crystal starts (load caps estimated), PLL 216 MHz with overdrive, 48 MHz PLLQ.
4. **Scan time and settling**: PE10 and `steno-calib info`; 48 us assumes a guessed 1 us per-step overhead; the 1 us
   settle (need about 150 ns), DMA NDTR polling, ADC/DMA recovery, crosstalk (off until measured on the spares), and
   whether the busy-wait scan (48 of every 125 us in thread mode) starves USB.
5. **ADC levels**: rest level and swing, `MIN_SPAN` (200 LSB), clipping and rest-noise thresholds, filter shift,
   rapid trigger settings: all starting values.
6. **Flash**: sector map (stm32-metapac, not the RM), embassy F7 erase/write on sector 3, CPU stall during erase,
   calibration surviving a DFU update.
7. **DFU**: DETACH -> reboot -> bootloader, dfu-util download, deferred vector-table write, self-reset after
   manifestation, sector erases (up to about 2 s for 128 KB) inside a DNLOAD transfer under dfu-util's timeout.
8. **Bootloader entry**: RAM request word surviving a system reset, R1C1 read at reset with floating selects
   (pull-downs), thresholds (calibrated 50 % travel; uncalibrated > 600 LSB from mid-scale, a guess), jump into the
   app (VTOR, stack, peripherals in reset state).
9. **HID**: boot protocol in BIOS/UEFI, NKRO descriptor on Linux/Windows/macOS, consumer keys on the desktop.
10. **Power**: board declares 500 mA; real draw unmeasured.
11. **Profiles and SOCD**: commands 0x40-0x47 on the real interface; the sector-7 page (embassy F7 erase/write on 128
    KB, the up to 2 s stall during `SaveProfile` and whether host and USB survive it, the page surviving DFU, the app
    fitting the 320 KB region); added per-scan time (`steno-calib info`); default gaming/steno values; SOCD feel;
    keymux driving the protocol. Device side host-tested only (`common/tests/service.rs`). Owner decision
    (`../docs/STATUS.md` 3): move the page to a 16 KB sector (`flash_layout.rs`, both linker scripts, the DFU range
    check).
12. **Scan vs USB, suspend, bring-up** (2026-11-29 audit): measure `report_latency_us` and start jitter before
    aligning the scan to SOF; the 2.5 mA suspend limit cannot be met (sensors about 53 mA): check the port stays
    powered and remote wakeup works; scope PE10 (TP11) for a steady 125 us period and an about 48 us pulse, none
    missing or stretched (a timed-out step restarts ADC and DMA silently, no counter yet); `steno-bench scan` shows
    `missed_scans` 0; read the OTG core ID at start-up (not implemented) to prove the core and PHY clock are alive.
13. **Measurement mode and `steno-bench`** (`docs/benchmarking.md`): commands 0x50-0x52 on the real interface, the
    drain rate the USB round trip allows (how low `--decimate` can go), the enabled mode's scan cost, the DWT counter
    as time base, and every test protocol there (noise, sweep, repeatability, polling, latency with the jig).
    Analyses tested against a simulated board only (`--selftest`).

Also untested: WASD/stream/mouse endpoint and FIFO budget (`docs/hid-profiles.md`).

## License

GPL-3.0-or-later. No libhmk code was ported; HID usage values and the PHY register sequence are facts from the USB
HID Usage Tables and ST's documentation and sources.
