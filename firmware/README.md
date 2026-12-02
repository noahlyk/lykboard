# Firmware (Rust, STM32F723, embassy)

Written and host-tested; **never run on hardware**. Everything that needs the chip is listed under
"Hardware gate" below. Research: `rust-feasibility.md` (why
STM32F723 + Rust). Hardware facts: `../pcb/BUILD-REPORT.md` and `../pcb/kicad/libhmk-analog.json`.

## Layout

```
firmware/
  Cargo.toml       workspace; host crates (common, calib) are the default members
  .cargo/config.toml  target dir, DFU runner, aliases fw-build / fw-clippy / fw-flash
  common/          no_std, host-tested: key table, keymap, calibration, rapid trigger, HID reports, protocol
    build.rs, keygen.rs   key table generated from pcb/kicad/libhmk-analog.json + pcb/layout.json
  board/           STM32F723 glue shared by app and bootloader: clocks, USB HS PHY driver, boot key, boot request
  app/             keyboard firmware (embassy): scan, filter, rapid trigger, NKRO at 8 kHz, vendor HID, DFU runtime
  bootloader/      direct-write USB DFU bootloader
  calib/           host CLI (hidapi): steno-calib info / status / calibrate / reset / bootloader, profile ..., socd ...
  bench/            host measurement CLI (hidapi): steno-bench rate / noise / sweep / repeat / scan, --selftest on a simulated board
  docs/hid-profiles.md   byte-level profile and SOCD protocol, example session, rapid trigger and SOCD semantics
  docs/benchmarking.md   measurement mode, steno-bench, and the exact test protocols (rest noise, sweep, repeatability, polling, latency)
  tools/flash.sh   cargo runner: ELF -> .bin -> dfu-util
  tools/50-steno-board.rules   udev rule for hidraw + DFU access (install by hand, needs root)
```

### What each part does

- **Key table** (`common/build.rs`, `common/keygen.rs`): read at build time from the PCB generator's output, never
  hand-copied. Checks: every key in the mux matrix exactly once, pins really are the stated ADC channels on the
  LQFP100 (ADC3 only on PA0-3/PC0-3), select pins on one port, bootloader key on channel 0 of its mux, MCU is an
  F723. A board change that breaks one of these fails the build. Override the inputs with `STENO_ANALOG_JSON` /
  `STENO_LAYOUT_JSON`. A hash of the mapping (`TABLE_HASH`) goes into the calibration page, so a page from another
  board revision is rejected rather than applied to the wrong keys.
- **Keymap** (`common/src/keymap.rs`): the locked layout, written by key id and resolved at compile time (unknown id,
  duplicate or unbound key = build error). Fn layer transparent, action latched at key-down, no dual-role anything. The Fn layer is grouped (F row media, number row F13-F24, right-hand navigation with the browser toolbar under the arrows, left-hand transport on Q-T and apps on Z-V); the one Fn-layer duplicate of a base key is the modifiers: `A S D F` = Super Alt Ctrl Shift and `;` = Super (the keymux home-row order) are plain modifiers while Fn is held and send no letter on a tap, so every misc key can take any modifier from either hand; the tests pin the groups and this. Tests compare every binding with the legends in `pcb/layout.json` and spot-check `layout/layout.html`.
  Right Alt sends Right Alt (AltGr on some host layouts). Fn layer media/launch keys use consumer usages (Mute,
  Vol, Prev/Play/Next, Brightness, AL Calculator, AL Email, AL Local Machine Browser = Files, AC Home = Web,
  AL Terminal Lock = Lock); what each desktop does with them is not checked.
- **Rapid trigger** (`common/src/rt.rs`): per-key state machine. Travel is in thousandths of the calibrated travel, not mm
  (the switch's real travel and the sensor's linearity are unmeasured). Dead zones are stretched, not clipped, so
  dead-zone edges cannot amplify noise into chatter. `common/src/settings.rs` holds the typing defaults (actuation 40 %,
  rapid trigger 6 % / 6 %, release hysteresis 5 %, dead zones 4 % top and bottom).
- **Profiles and SOCD** (`common/src/{profile,socd,engine,service}.rs`, protocol in `common/src/protocol.rs`, spec in
  `docs/hid-profiles.md`): 4 slots (gaming, typing, steno, spare) with per-key actuation, release point, rapid trigger
  on/off and sensitivities, dead zones, plus 8 SOCD pairs per slot (off, neutral, last input wins, first input wins,
  depth wins with a hysteresis band). Everything is changed live over the vendor HID channel (RAM only; applied between
  scans), `SaveProfile` is the only write to flash (sector 7, own page with magic, version, table hash, CRC; a bad page
  means typing defaults). `engine` is the per-scan code, `service` the device side of the commands (host-tested end to
  end), `calib/src/profiles.rs` the host CLI.
- **Calibration** (`common/src/calib.rs`): rest (1 s average + peak-to-peak noise), then each key pressed to the
  bottom once; either sensor direction. Page: magic, version, key count, table hash, 6 bytes per key, CRC-32;
  anything wrong falls back to power-up rest levels with a guessed span. Stored in flash sector 3, which DFU never
  touches.
- **Scan** (`app/src/scan.rs`): per select step one BSRR write to PE7-PE9, cycle-counted settle (1 us), ADC1/2/3
  convert 4/3/3 inputs in scan mode, DMA2 streams 4/2/0 append to per-ADC buffers; 8 steps per scan; started every
  125 us by an embassy `Ticker` (not tied to the USB start-of-frame: the scan phase against the host's microframes is arbitrary). PE10 (scan strobe pad) is high during a scan. Calculated 48 us per scan (8 x (1 us settle + 4 us ADC1 + 1 us overhead); inside the 125 us period with 77 us spare). The DMA buffer is in SRAM1 (section `.dma` in `app/memory.x`, a test checks it), not in the CPU-only DTCM. The instruction cache is on (embassy leaves both caches off; the data cache stays off so a freshly written flash page reads back correctly). Shared state uses thread-mode mutexes, so the scan never masks interrupts.
- **Analog WASD, depth binds, depth stream** (`common/src/extras.rs`, `gamepad.rs`, `stream.rs`, `docs/hid-profiles.md` last section): per slot, W A S D as a gamepad stick instead of keys (switch with Fn+G or `steno-calib wasd toggle`), up to 12 depth-triggered taps per slot ("5 E in one stroke"), and every key's depth streamed to the host (`steno-calib stream`). Host-tested (`common/tests/extras.rs`); builds for the board; not run on hardware.
- **Front end, rest tracking** (`common/src/frontend.rs`): raw reading to filtered reading to calibrated depth in one pass with no division (a reciprocal per key, built when the calibration is loaded; equal to the old division for every span and reading, tested), plus rest-level tracking for temperature drift (one key per scan, round robin). `docs/hid-profiles.md`, "Rest tracking".
- **Mouse keys** (`common/src/mouse.rs`, the mouse layer in `keymap.rs`): the mouse layer is on while Tab is held (decided at key-down; Tab types as Fn + Tab) (H J K L pointer, Y U I O wheel, F D S buttons, A G back/forward); pointer and wheel speed follow key depth. `docs/hid-profiles.md`, "Mouse keys".
- **USB** (`board/src/usb.rs`, `app/src/main.rs`): OTG_HS on the internal UTMI PHY. embassy-stm32 0.6's `new_hs`
  does not set up the F72x/F73x USB PHY controller (and clears OTGHSULPIEN), so `board` drives the Synopsys core
  driver directly and does what ST's `USB_HS_PHYCInit` and the F723E-DISCO example do (read from ST's sources;
  details in the module comment). Interfaces: 0 keyboard (boot subclass, 29-byte NKRO report, boot report after
  SET_PROTOCOL), 1 consumer control, 2 vendor HID (64-byte, calibration and profile commands), 3 DFU runtime, 4 gamepad (analog WASD as the left stick, own task), 5 depth stream (input only, 170-byte frames up to 8 kHz, off until the host asks; own task), 6 mouse (mouse keys; own task, motion adds up until polled). FIFO use with all seven: about 240 of 1024 words (counted from the endpoint sizes, not measured). Keyboard and consumer
  endpoints bInterval 1 = 125 us. Consumer reports have their own task, so a host that never polls that interface cannot stall key reports or the Fn+B reboot (its empty-report write times out at 20 ms). A bus reset returns the keyboard to the report protocol. Remote wakeup is enabled: a key change while the bus is suspended asks the host to wake (the board cannot meet the 2.5 mA suspend limit, the sensors stay powered).
- **Bootloader** (`bootloader/src/main.rs`): stays in DFU if the app asked (RAM word set by DFU DETACH, Fn+B or
  `steno-calib bootloader`), if R1C1 is held at power-up (read once on PA0 after a 500 us wait for the key's 2.2 kohm / 22 nF filter, so a cold boot does not read the charging capacitor as a press), or if the app's vector table is not valid; otherwise
  jumps to 0x0801_0000. Writes only the app sectors; holds back the first 16 bytes (stack pointer, reset vector)
  and writes them last, so an interrupted download leaves the board in DFU mode. No rollback, no image CRC.

### Flash map (`common/src/flash_layout.rs`; `memory.x` files checked against it by a test)

| sectors | range | size | use |
|---|---|---|---|
| 0-2 | 0x0800_0000-0x0800_BFFF | 48 KB | bootloader (currently about 20 KB) |
| 3 | 0x0800_C000-0x0800_FFFF | 16 KB | calibration page |
| 4-6 | 0x0801_0000-0x0805_FFFF | 320 KB | app (currently about 58 KB) |
| 7 | 0x0806_0000-0x0807_FFFF | 128 KB | profile page (sensitivity profiles, SOCD; the page itself is 4,164 bytes, so a 16 KB sector would do: see gate 11) |

Sector sizes (4 x 16, 64, 3 x 128 KB) are taken from the STM32F723VE memory regions in stm32-metapac 21.0.0, which
is generated from ST's device data. **Not re-checked against the RM0431 PDF.** RAM: 256 KB from 0x2000_0000 (DTCM
64 KB + SRAM 192 KB, same source); the top 16 bytes carry the boot request and are left out of both linker scripts.

## Build and test

All cargo runs below were done with `CARGO_BUILD_JOBS=4 nice -n 10`. Run them from `firmware/`.

```
rustup target add thumbv7em-none-eabihf      # once
cargo test                                   # host: common + calib + bench (200 tests on 2026-11-29)
cargo clippy --all-targets -- -D warnings    # host crates
cargo fw-build                               # app + bootloader, release, thumbv7em-none-eabihf
cargo fw-clippy                              # board + app + bootloader, -D warnings
cargo fmt --all --check
```

Clippy is clean with the user's global `RUSTFLAGS` (pedantic + nursery as warnings), with the same per-crate
opt-outs as keymux. Because a `RUSTFLAGS` variable replaces config rustflags, the linker scripts are passed from
`app/build.rs` and `bootloader/build.rs`, not from `.cargo/config.toml`.

The firmware version (`steno-calib info`, USB serial string) follows the keymux scheme: `0.1.0+g<hash>`, `.dirty`
with uncommitted changes, `STENO_FW_VERSION` overrides. It is computed when the build script reruns (HEAD, index or
tags change), so a dirty tree after the last rerun can still show a clean-looking version.

## Flash

**First time, over USB (no probe needed).** The chip's built-in USB loader only listens on the full-speed pins PA11/PA12,
not on the USB-C port (which is wired to the high-speed pins PB14/PB15). Those two pins are on the test pads
**FS+ (TP13, PA12) and FS- (TP14, PA11)**, so the first flash uses a plain USB cable:

1. Cut a spare USB cable (an old USB-A cable is fine) and strip the four wires: red = 5 V, black = GND, green = D+,
   white = D-. Solder or hold them on: red to TP1 (VBUS), black to TP4 (GND), green to TP13 (FS+), white to TP14 (FS-).
2. Bridge PP1 (BOOT0 to 3V3), then plug the cable into the PC. The board powers up in the chip's ROM loader.
3. `dfu-util -l` shows a `0483:df11` STM32 BOOTLOADER device. Convert the bootloader to a binary and flash it at the
   start of flash (commands from the tools' documentation, not run on this board):

```
arm-none-eabi-objcopy -O binary target/thumbv7em-none-eabihf/release/steno-bootloader steno-bootloader.bin
dfu-util -a 0 -s 0x08000000 -D steno-bootloader.bin
```

4. Unplug, remove the PP1 bridge and the cable, plug in the USB-C. Hold R1C1 while plugging in (bootloader), then flash
   the app with `cargo fw-flash` (below). From now on everything goes over the USB-C port.

SWD still works as an alternative (a 1.27 mm header in J2 = `3V3 DIO CLK RST GND`, a CMSIS-DAP or ST-Link probe; not
needed for this route). With probe-rs (not installed here; commands from its documentation, not run):

```
probe-rs erase --chip STM32F723VETx
probe-rs download --chip STM32F723VETx target/thumbv7em-none-eabihf/release/steno-bootloader
probe-rs download --chip STM32F723VETx target/thumbv7em-none-eabihf/release/steno-app
probe-rs reset --chip STM32F723VETx
```

The ELFs carry their own addresses, so both go in as they are. `probe-rs download` erases only the sectors it
writes, so the calibration page survives unless `erase` is used. The exact probe-rs chip name is unverified; `probe-rs
chip list | grep F723` shows it.

**Recovery.** In order of effort:

1. Normal path, no tools: the custom USB DFU bootloader. Hold the bootloader key (R1C1) while plugging in, then
   `cargo fw-flash` (below). This works as long as the bootloader itself is intact.
2. Bootloader damaged: repeat "First time, over USB" above (the ROM loader cannot be erased), with the cable on the
   FS+ / FS- pads.
3. Alternatives: SWD through J2 as above, or the ROM UART bootloader on USART1 (PA9 = TX, PA10 = RX): connect a 3.3 V
   USB-UART adapter to the RX (TP15) / TX (TP16) test pads and a GND pad (the adapter's TX to the board's RX, RX to
   TX), bridge PP1 (BOOT0 to 3V3), then plug in or bridge PP2 (NRST to GND) to reset. Remove the PP1 bridge afterwards.
   Flash with `stm32flash` or STM32CubeProgrammer (UART mode, 8E1) from the `.bin` files, the bootloader at `0x08000000`:

```
stm32flash -w steno-bootloader.bin -v -S 0x08000000 /dev/ttyUSB0
```

   Commands from the tools' documentation, not run on this board; the pad names are from `pcb/tools/generate.py`.

**After that: USB DFU, one command.**

```
cargo fw-flash        # = cargo run --release --target thumbv7em-none-eabihf -p steno-app
```

The runner `tools/flash.sh` converts the ELF to a .bin, refuses anything not linked for 0x0801_0000 (e.g. the
bootloader) or larger than the 320 KB app region, then runs `dfu-util -d 1209:0001,1209:0002 -w -D steno-app.bin`: dfu-util finds the running app,
sends DETACH (the app reboots into the bootloader), waits for the bootloader and downloads; the bootloader then
restarts into the new app. If the board is already in the bootloader (R1C1 held while plugging in, Fn+B, or no
valid app) the same command works. `FLASH_DRY_RUN=1 cargo fw-flash` shows the command without flashing (tested).
The bootloader itself is only updated through the chip's ROM loader (USB on the FS+ / FS- pads, or UART) or SWD, as in "First time, over USB" above.

USB IDs are pid.codes test IDs (1209:0001 app, 1209:0002 bootloader): fine on one desk, get real ones before sharing.
For access without root, install `tools/50-steno-board.rules` (needs sudo; not done).

## Calibrate

```
cargo run -p steno-calib -- info        # firmware version, calibration state, measured vs calculated scan time
cargo run -p steno-calib -- calibrate   # hands off for ~4 s, then press every key to the bottom once
cargo run -p steno-calib -- status      # per key: raw, rest, bottom, span, noise, clipping margin, flags
cargo run -p steno-calib -- reset       # erase the stored page
```

The board types nothing while calibrating; if the tool goes quiet for 30 s the board abandons the calibration.
`status` is how the SC4702 range question gets answered: a clipping margin near 0 means the sensor saturates
before bottom-out.

## Profiles and SOCD

```
cargo run -p steno-calib -- profile list                          # slots, active, boot
cargo run -p steno-calib -- profile activate gaming               # live, RAM only
cargo run -p steno-calib -- profile set gaming --keys R3C4,R3C5 --actuation 200 --release-point 160
cargo run -p steno-calib -- socd set gaming 0 R3C4 R3C5 last      # SOCD on one pair
cargo run -p steno-calib -- profile save                          # the only flash write; boots into the active slot
cargo run -p steno-calib -- profile get gaming --json             # machine readable (any command takes --json)
```

Protocol bytes, defaults, error codes and the exact rapid trigger / SOCD semantics: `docs/hid-profiles.md`. The
firmware boots into the last saved active profile, or into `typing` (today's static settings) when nothing valid is
saved. **Not run on hardware**; it works against the host-side device model only (see "Hardware gate").

## Measuring

```
cargo run -p steno-bench -- --selftest                 # every analysis against a simulated board (no hardware)
cargo run -p steno-bench -- noise --key R3C4 --json    # rest noise; also sweep, repeat, scan, rate
```

The board has a read-only measurement mode (off at power-up, costs one flag test per scan when off); protocol, jigs and
the exact test procedures are in `docs/benchmarking.md`. **Hardware gate: none of it has run on the board.**

## Performance notes (profiles and SOCD)

Per scan the hot path (`Engine::process`, `common/src/engine.rs`) is O(keys) over fixed arrays; no heap, no float, no
division. Counted from the code, not measured on the chip:

| step | cost per key per scan |
|---|---|
| depth to dead-zone-stretched depth (`rt::Scaler`) | 2 compares and one 32x32->64 multiply with a shift (the old path did a 32-bit division per key; the reciprocal is computed when a profile is activated) |
| rapid trigger state machine (`KeyState::update_scaled`) | unchanged: a few integer compares, at most 3 stores |
| output and depth stores | 2 byte/halfword stores |

Per scan, not per key: two flag loads for "a switch or edit is pending" (the apply step itself, an O(keys + pairs)
recompile, only runs on the scan after a command changed something, marked `#[cold]`), and one `resolve` per **enabled**
SOCD pair (about 15 integer operations; with no pair enabled the loop is not entered). Profile commands are handled in
`vendor_task`, outside the scan; the scan task's critical section only grows by the work above. The existing scan,
filter and calibration code is untouched. The measurement mode (`docs/benchmarking.md`) adds, while it is
off, one relaxed atomic load and a branch per scan in `scan_task` and per sent report in `hid_task`. Steady-state RAM added: 4 slots x about 1.1 KB, plus per-key precomputed
tables (about 40 bytes per key) in `Engine`.

Tested: `common/tests/rt.rs::scaler_equals_division_for_every_usable_width_and_input` (the multiply equals the division
for every input), `common/tests/engine.rs` (profile behaviour, atomic application, SOCD x rapid trigger, a 30 000-scan
random run per mode checking the one-key-per-pair guarantee across profile switches and live edits),
`common/tests/socd.rs`. The scan time itself is a hardware gate (item 4 below).

### Whole scan (front end to report)

Everything between the ADC buffers and the report is integer work over flat arrays. What changed on 2026-12-02 and
what it costs on the host (`cargo run --release -p steno-common --example hotpath`; a desktop core, so the ratios
matter, not the nanoseconds; the board is not measured):

| stage | before | now | how |
|---|---|---|---|
| ADC buffers to readings by key | 84 ns | 36 ns | one table lookup per key (`scan::KEY_SRC`, built at compile time) instead of a grid and a second pass |
| filter + calibrated depth | 178 ns | 108 ns | reciprocal instead of a division per key, direction resolved once; includes rest tracking |
| rapid trigger, SOCD, extras | 121 ns | 121 ns | unchanged |
| report | rebuilt every scan | rebuilt on a key edge | a scan with no key going down or up reuses the last report (125 us scans: almost all of them) |
| **whole scan** | **565 ns** | **345 ns** | 39 % less |

Also removed from the scan task: a 64-bit software division every scan (scan time in nanoseconds; it now stores
cycles and the reader converts) and two per scan on an analog diagonal (the stick normalisation is 32-bit now). The
scan task calls no 64-bit division at all (checked in the disassembly of the release build). Mouse keys and binds
cost nothing while unused (a counter and a count check).

Not done, because it needs the board: starting the scan from the USB start-of-frame so a report is always the
freshest possible when the host polls (today the phase is arbitrary, up to 125 us of extra latency).

## Hardware gate: nothing below has been tested

Order matters: 1 decides whether the MCU stays.

1. **USB high-speed on the F723 internal PHY**, on an STM32F723E-DISCO first: the `board::usb` PHY bring-up
   (OTGPHYCEN, ULPI clock, USBPHYC LDO/PLL/tune for 25 MHz HSE; the DISCO board also has a 25 MHz HSE), HS chirp
   and enumeration at 480 Mbit/s, suspend/resume, the device-qualifier answer. If it falls back to full speed,
   bInterval 1 means 1 ms, not 125 us.
2. **8 kHz**: the host really polls the keyboard endpoint every 125 us (check with usbmon or an evhz-style tool) and
   reports keep up with the scan (`hid_task` waits on each IN transfer).
3. **Clocks**: the 25 MHz crystal starts (load caps are estimates), PLL to 216 MHz with overdrive, 48 MHz PLLQ.
4. **Scan time and settling**: measure on PE10 (and `steno-calib info`); the 48 us is arithmetic with a guessed 1 us
   per-step overhead. The 1 us settle (computed need about 150 ns), the DMA NDTR polling, the ADC/DMA recovery path, crosstalk (off until
   measured on the spare channels), and whether the busy-wait scan (48 us of every 125 us in thread mode) starves
   USB.
5. **ADC levels**: sensor rest level and swing, `MIN_SPAN` (200 LSB), clipping threshold, rest-noise threshold,
   filter shift, rapid trigger settings: all starting values.
6. **Flash**: the sector map (from stm32-metapac, not the RM), embassy's F7 erase/write on sector 3, the
   CPU stall during erase, calibration surviving a DFU update.
7. **DFU**: the DETACH -> reboot -> bootloader path, dfu-util's download, the deferred vector-table write, the
   self-reset after manifestation, and sector erases (up to about 2 s for 128 KB) inside a DNLOAD control transfer
   staying under dfu-util's timeout.
8. **Bootloader entry**: the RAM request word surviving a system reset, the R1C1 read at reset with the selects
   floating (pull-downs), its thresholds (calibrated: 50 % travel; uncalibrated: more than 600 LSB from mid-scale,
   a guess), and the jump into the app (VTOR, stack, peripherals left in reset state).
9. **HID**: boot protocol in a BIOS/UEFI, the NKRO descriptor on Linux/Windows/macOS, consumer keys on the desktop.
10. **Power**: the board declares 500 mA; real draw not measured.
11. **Profiles and SOCD**: the vendor channel answering the 0x40-0x47 commands on the real interface; the profile page
    in sector 7 (embassy's F7 erase/write on a 128 KB sector, the stall of up to about 2 s while `SaveProfile` erases,
    whether the host and USB survive it, the page surviving a DFU update, the app still fitting with the 320 KB
    region); the added per-scan time, measured with `steno-calib info`; the default profile values (gaming, steno)
    as starting points; real SOCD feel; keymux driving the protocol. The device side of the commands is tested on the
    host (`common/tests/service.rs`), nothing of it on the chip. Recommendation, owner decision (`../docs/STATUS.md`
    section 3): move the profile page to a 16 KB sector so a save stalls for far less than 2 s; it needs a flash-layout
    change (`flash_layout.rs`, both linker scripts, the DFU range check).

12. **Scan timing against USB, suspend and bring-up** (from the 2026-11-29 firmware audit). The scan is not tied to the
    USB start-of-frame: measure `report_latency_us` and the start jitter before deciding to align them. The board cannot
    meet the 2.5 mA suspend limit (the 76 sensors alone are about 53 mA typical): check that a host or hub keeps the port
    powered and that remote wakeup works. First power-up checks: scope PE10 (TP11) for a steady 125 us period and a
    pulse of about 48 us with none missing or stretched (a scan step that times out restarts the ADCs and DMA silently,
    there is no counter for it yet); `steno-bench scan` shows `missed_scans` 0; read the OTG core ID register at
    start-up (no code does this yet) as the first proof that the USB core and its PHY clock are alive.

13. **Measurement mode and `steno-bench`** (`docs/benchmarking.md`): the 0x50-0x52 commands on the real interface, the
    drain rate the real USB round trip allows (how low `--decimate` can go), the cost of the enabled mode on the scan
    time, the DWT counter as the time base, and every test protocol in the document (noise, sweep, repeatability, polling,
    end-to-end latency with the jig). The analyses are tested against a simulated board only (`steno-bench --selftest`).
## License

GPL-3.0-or-later, like the rest of the repository. No libhmk code was ported; the HID usage values and the
USB PHY register sequence are facts from the USB HID Usage Tables and ST's documentation/sources.
