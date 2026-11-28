# Firmware (Rust, STM32F723, embassy)

Written and host-tested; **never run on hardware**. Everything that needs the chip is listed under
"Hardware gate" below. Research: `research.md` (libhmk, the dropped AT32 option) and `rust-feasibility.md` (why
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
  calib/           host CLI (hidapi): steno-calib info / status / calibrate / reset / bootloader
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
  duplicate or unbound key = build error). Fn layer transparent, action latched at key-down, no dual-role anything.
  Tests compare every binding with the legends in `pcb/layout.json` and spot-check `layout/layout.html`.
  Right Alt sends Right Alt (AltGr on some host layouts). Fn layer media/launch keys use consumer usages (Mute,
  Vol, Prev/Play/Next, Brightness, AL Calculator, AL Email, AL Local Machine Browser = Files, AC Home = Web,
  AL Terminal Lock = Lock); what each desktop does with them is not checked.
- **Rapid trigger** (`common/src/rt.rs`, settings in `common/src/settings.rs`): static, compiled in. Travel is in
  thousandths of the calibrated travel, not mm (the switch's real travel and the sensor's linearity are unmeasured).
  Actuation 40 %, rapid trigger 6 % / 6 %, release hysteresis 5 %, dead zones 4 % top and bottom (stretched, not
  clipped, so dead-zone edges cannot amplify noise into chatter).
- **Calibration** (`common/src/calib.rs`): rest (1 s average + peak-to-peak noise), then each key pressed to the
  bottom once; either sensor direction. Page: magic, version, key count, table hash, 6 bytes per key, CRC-32;
  anything wrong falls back to power-up rest levels with a guessed span. Stored in flash sector 3, which DFU never
  touches.
- **Scan** (`app/src/scan.rs`): per select step one BSRR write to PE7-PE9, cycle-counted settle (3 us), ADC1/2/3
  convert 4/3/3 inputs in scan mode, DMA2 streams 4/2/0 append to per-ADC buffers; 8 steps per scan; started every
  125 us by an embassy `Ticker`. PE10 (scan strobe pad) is high during a scan. Calculated 64 us per scan.
- **USB** (`board/src/usb.rs`, `app/src/main.rs`): OTG_HS on the internal UTMI PHY. embassy-stm32 0.6's `new_hs`
  does not set up the F72x/F73x USB PHY controller (and clears OTGHSULPIEN), so `board` drives the Synopsys core
  driver directly and does what ST's `USB_HS_PHYCInit` and the F723E-DISCO example do (read from ST's sources;
  details in the module comment). Interfaces: 0 keyboard (boot subclass, 29-byte NKRO report, boot report after
  SET_PROTOCOL), 1 consumer control, 2 vendor HID (64-byte, calibration), 3 DFU runtime. Keyboard and consumer
  endpoints bInterval 1 = 125 us.
- **Bootloader** (`bootloader/src/main.rs`): stays in DFU if the app asked (RAM word set by DFU DETACH, Fn+B or
  `steno-calib bootloader`), if R1C1 is held at power-up, or if the app's vector table is not valid; otherwise
  jumps to 0x0801_0000. Writes only the app sectors; holds back the first 16 bytes (stack pointer, reset vector)
  and writes them last, so an interrupted download leaves the board in DFU mode. No rollback, no image CRC.

### Flash map (`common/src/flash_layout.rs`; `memory.x` files checked against it by a test)

| sectors | range | size | use |
|---|---|---|---|
| 0-2 | 0x0800_0000-0x0800_BFFF | 48 KB | bootloader (currently 19.5 KB) |
| 3 | 0x0800_C000-0x0800_FFFF | 16 KB | calibration page |
| 4-7 | 0x0801_0000-0x0807_FFFF | 448 KB | app (currently 35 KB) |

Sector sizes (4 x 16, 64, 3 x 128 KB) are taken from the STM32F723VE memory regions in stm32-metapac 21.0.0, which
is generated from ST's device data. **Not re-checked against the RM0431 PDF.** RAM: 256 KB from 0x2000_0000 (DTCM
64 KB + SRAM 192 KB, same source); the top 16 bytes carry the boot request and are left out of both linker scripts.

## Build and test

All cargo runs below were done with `CARGO_BUILD_JOBS=4 nice -n 10`. Run them from `firmware/`.

```
rustup target add thumbv7em-none-eabihf      # once
cargo test                                   # host: common + calib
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

**First time (and recovery): SWD.** Solder or press a 1.27 mm header into J2 (`3V3 DIO CLK RST GND`) and use a
CMSIS-DAP or ST-Link probe. With probe-rs (not installed here; commands from its documentation, not run):

```
probe-rs erase --chip STM32F723VETx
probe-rs download --chip STM32F723VETx target/thumbv7em-none-eabihf/release/steno-bootloader
probe-rs download --chip STM32F723VETx target/thumbv7em-none-eabihf/release/steno-app
probe-rs reset --chip STM32F723VETx
```

The ELFs carry their own addresses, so both go in as they are. `probe-rs download` erases only the sectors it
writes, so the calibration page survives unless `erase` is used. The exact probe-rs chip name is unverified; `probe-rs
chip list | grep F723` shows it. Without a probe: bridge the BOOT0 pad pair (PP1) while resetting and use ST's ROM
DFU on the full-speed test pads PA11/PA12 (not the USB-C port): `dfu-util -a 0 -s 0x08000000 -D steno-bootloader.bin`
(ROM DFU on the FS pins is forum knowledge, AN2606 not read).

**After that: USB DFU, one command.**

```
cargo fw-flash        # = cargo run --release --target thumbv7em-none-eabihf -p steno-app
```

The runner `tools/flash.sh` converts the ELF to a .bin, refuses anything not linked for 0x0801_0000 (e.g. the
bootloader), then runs `dfu-util -d 1209:0001,1209:0002 -w -D steno-app.bin`: dfu-util finds the running app,
sends DETACH (the app reboots into the bootloader), waits for the bootloader and downloads; the bootloader then
restarts into the new app. If the board is already in the bootloader (R1C1 held while plugging in, Fn+B, or no
valid app) the same command works. `FLASH_DRY_RUN=1 cargo fw-flash` shows the command without flashing (tested).
The bootloader itself is only updated over SWD.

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

## Hardware gate: nothing below has been tested

Order matters: 1 decides whether the MCU stays.

1. **USB high-speed on the F723 internal PHY**, on an STM32F723E-DISCO first: the `board::usb` PHY bring-up
   (OTGPHYCEN, ULPI clock, USBPHYC LDO/PLL/tune for 25 MHz HSE; the DISCO board also has a 25 MHz HSE), HS chirp
   and enumeration at 480 Mbit/s, suspend/resume, the device-qualifier answer. If it falls back to full speed,
   bInterval 1 means 1 ms, not 125 us.
2. **8 kHz**: the host really polls the keyboard endpoint every 125 us (check with usbmon or an evhz-style tool) and
   reports keep up with the scan (`hid_task` waits on each IN transfer).
3. **Clocks**: the 25 MHz crystal starts (load caps are estimates), PLL to 216 MHz with overdrive, 48 MHz PLLQ.
4. **Scan time and settling**: measure on PE10 (and `steno-calib info`); the 64 us is arithmetic with a guessed 1 us
   per-step overhead. The 3 us settle, the DMA NDTR polling, the ADC/DMA recovery path, crosstalk (off until
   measured on the spare channels), and whether the busy-wait scan (64 us of every 125 us in thread mode) starves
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

## License

GPL-3.0-or-later, like the rest of the repository. No libhmk code was ported; the HID usage values and the
USB PHY register sequence are facts from the USB HID Usage Tables and ST's documentation/sources.
