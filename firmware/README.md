# Firmware (Rust, STM32F723, embassy)

Written and host-tested; **never run on hardware** (see "Hardware gate"). Why STM32F723 + Rust:
`rust-feasibility.md`. Hardware facts: `../pcb/README.md` section 5 and `../pcb/kicad/libhmk-analog.json`. Feature
map, USB interfaces and roadmap: `../docs/ARCHITECTURE.md` section 3. Vendor protocol, profiles, SOCD, WASD, binds,
stream, mouse keys, rest tracking: `docs/hid-profiles.md`. Measurement mode and test protocols: `docs/benchmarking.md`.

## Commands (run from `firmware/`; `calib` = `cargo run -p lykboard-calib --`; none has run on a board)

| What | Command |
|---|---|
| F723 bootloader, first time (bridge PP1, then remove it) | `dfu-util -d 0483:df11 -a 0 -s 0x08000000 -D lykboard-bootloader.bin` |
| F723 app, first time and every update | `cargo fw-flash` |
| Check, calibrate, per-key table | `calib info` / `calib calibrate` / `calib status` |
| Settings: print, edit in `$EDITOR`, apply a file | `calib config dump` / `calib config edit` / `calib config apply FILE` |
| Plover HID of the steno slot (off, mirror, machine; RAM until `profile save steno`) | `calib stroke plover get` / `calib stroke plover set mirror` |
| Brain, first time (ROM loader) / update | `calib brain recover brain-merged.bin` / `calib brain flash brain-app.bin` |
| Dictionary, lexicon to the brain | `calib dict push ...` / `calib lexicon push ...` |
| E73 radio, first time (hold `Fn+Space` 2 s; dry run first) | `calib radio swd-flash --dry-run --khz 250`, then `calib radio swd-flash --bootloader B --app A` |
| E73 radio, erase a locked chip / update | `calib radio swd-recover` / `calib radio update keyboard` |
| Dongle, first time (wires to J800) / update | `calib radio swd-flash --kind dongle ...` / `dfu-util -d 1209:0004 -D dongle.bin` |
| F723 back into DFU | hold R1C1 while plugging in, or `Fn+B` |

`cargo fw-flash` flashes the app only. It finds a running board and reboots it into the bootloader by itself, and it works
the same when the board is already in the bootloader. It does not do the first flash: a blank chip needs the bootloader
line above first.

## Layout

```
firmware/
  Cargo.toml          workspace; host crates (common, calib) are the default members
  .cargo/config.toml  target dir, DFU runner, aliases fw-build / fw-clippy / fw-flash
  keyengine/          no_std, host-tested: keymux's layers, mod-tap, tap-dance, one-shot, tap stats (keymux tests ported)
  common/             no_std, host-tested: key table, keymaps, calibration, rapid trigger, HID reports, protocol, store
    build.rs, keygen.rs  key table from pcb/kicad/libhmk-analog.json + pcb/layout.json
  board/              F723 glue for app and bootloader: clocks, USB HS PHY driver, boot key, boot request
  app/                keyboard (embassy): scan, filter, rapid trigger, NKRO at 8 kHz, vendor HID, DFU runtime
  bootloader/         direct-write USB DFU bootloader
  calib/              host CLI lykboard-calib (hidapi): info, status, calibrate, reset, bootloader, profile, socd, wasd, bind,
                      keymap, layer, modtap, mode, taps, heartbeat, stream; brain, dict push, lexicon push; leds; knob
  leds/               no_std, host-tested: key LEDs (SK6812 encoder, effects, settings); `docs/leds.md`
  protocol/ pages/ steno-engine/ steno-solver/ brain-core/ hands/ brain-tools/ brain/
                      two-chip steno (rev B), "Brain" below
  bench/              host CLI lykboard-bench (hidapi): rate, noise, sweep, repeat, scan, --selftest on a simulated board
  radio-link/ radio-fw/
                      wireless revision (rev C): link protocols (host-tested) and the two nRF52840 firmwares;
                      the F723 side is the app's `wireless` feature: `docs/wireless.md`
  docs/               hid-profiles.md (protocol), benchmarking.md (measurements), solver-bench.md (solver, page window)
  tools/flash.sh      cargo runner: ELF -> .bin -> dfu-util
  tools/50-lykboard.rules  udev rule for hidraw + DFU (install by hand, needs root)
```

## What each part does

- **Key table** (`common/build.rs`, `common/keygen.rs`): read at build time from the PCB generator's output, never
  hand-copied. The build fails unless every key is in the mux matrix exactly once, the pins are the stated ADC
  channels on LQFP-100 (ADC3 only on PA0-3 / PC0-3), the selects share one port, the bootloader key is channel 0 of
  its mux and the MCU is an F723. Override with `STENO_ANALOG_JSON` / `STENO_LAYOUT_JSON`. `TABLE_HASH` goes into the
  calibration page, so a page from another board revision is rejected.
- **Keymaps** (`common/src/{keymap,keymaps}.rs`, `keyengine/`): per slot 6 layers (base, fn, mouse, l3-l5) with
  priorities, mod-tap settings and a mode per key, editable over HID (`lykboard-calib keymap ...`) and saved with the
  slot. Actions: keys (with modifiers), MO / TG / TO, mod-tap (keymux: permissive hold, roll / chord, multi-mod,
  double-tap hold, cross-hand unwrap, adaptive timing), tap-dance, one-shot, `CMD` id, profile toggle, board keys.
  Latched at key-down. Engine-made events go out in order, one report step per scan, taps held 8 scans (1 ms).
  Differences from keymux: hands by key position, undecided mod-taps resolved in press order, a rolled mod-tap's tap
  key is released with the key (keymux does that only with `fix/mt-roll-release`). Tap statistics are RAM only.
- **Defaults** (`common/src/keymap.rs`): the locked layout by key id, resolved at compile time (unknown, duplicate or
  unbound key = build error), plus per-slot defaults that follow the owner's keymux config (home-row mods, nav,
  command and no-home-row-mod layers, game mode with SOCD, steno: `../docs/USAGE.md`). Fn groups: F row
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
- **Profiles and SOCD** (`common/src/{profile,socd,engine,service,switch}.rs`, `protocol.rs`; host side
  `calib/src/profiles.rs`): 4 slots (gaming, typing, steno, raw), 8 SOCD pairs each, live over vendor HID. A switch happens at once and held
  keys keep what they latched; an on-board `profile:N` key overrides the host until the next on-board toggle. Spec: `docs/hid-profiles.md`.
- **Store** (`common/src/store.rs`, `app/src/store.rs`): calibration, profile and keymap pages in one 12.7 KB image,
  sectors 2 and 3 written in turn; the newest valid image wins, a power cut keeps the previous one, an unchanged save
  writes nothing. Written only by `SaveProfile`, `CalSave`, `CalReset` and the recovery combo.
- **Recovery** (`common/src/recovery.rs`): R2C1 + R2C13 held at plug-in resets every profile and keymap to its
  default and saves it; calibration kept. R1C1 at plug-in is still the DFU key.
- **Calibration** (`common/src/calib.rs`): rest (1 s average + peak-to-peak noise), then each key to the bottom once;
  either sensor direction. Page: magic, version, key count, table hash, 6 bytes per key, CRC-32. Lives in the store
  (sectors 2-3), which DFU never touches. A key with no calibration (no page, a bad page, or an `AUTO` entry)
  **learns on the fly** (`common/src/learn.rs`, in `common/src/frontend.rs`): a key whose power-up rest is credible
  (1300..=2648 LSB, at most 48 LSB p2p noise) types at once on a default span, then learns direction and span from
  whole presses (spikes, bumps, crowds of keys, resting fingers and held keys rejected; lower median of the last 8
  peaks; sanity bounds; presses that fall short pull it in), measures rest noise, held-down noise and spring speed,
  and locks in once sure; `app/src/autocal.rs` stores locked keys (batched, at most every 10 min, 12 a power-up).
  A locked key is only watched and unlocks when its presses fall short. Other keys are disabled. `calib learn`
  shows it all, `calib wipe` sends keys back to learning. The one-key image (`poc/`) uses the same learner.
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
  way ST's `USB_HS_PHYCInit` and the F723E-DISCO example do (module comment). Interfaces 0-7 (keyboard: boot subclass,
  29-byte NKRO, 8-byte boot report after SET_PROTOCOL(boot) and to a host that has neither chosen a protocol nor read the
  report descriptor (a KVM, `common/src/usbkbd.rs`; GET_REPORT, GET/SET_IDLE answered; `docs/COMPATIBILITY.md`); interface 7 is Plover HID, 9-byte reports on change; full table in
  `ARCHITECTURE.md` 3.3); 8 of 9 IN endpoints, FIFO 238 of 1024 words (counted again with interface 7, not measured). Keyboard and consumer bInterval 1 = 125 us. Consumer, gamepad, stream and mouse have their
  own tasks, so a host that never polls one cannot stall key reports or the Fn+B reboot (empty-report write times out
  at 20 ms). Bus reset returns to report protocol (the report-descriptor read is kept). Remote wakeup on (the board cannot meet the 2.5 mA suspend limit).
- **Bootloader** (`bootloader/src/main.rs`): stays in DFU if the app asked (RAM word set by DFU DETACH, Fn+B or
  `lykboard-calib bootloader`; used once, never after a power-on or brown-out), if R1C1 is held at power-up (sensor
  rail switched on and given 20 ms, then six readings on PA0 over 100 ms, each held and steady:
  `common/src/bootkey.rs`), if the app crashed three times in a row, or if the app's vector table is invalid; else jumps to 0x0801_0000. The R1C1 threshold comes from the calibration
  page of the newest store image. Writes only app sectors, the first 16 bytes
  (stack pointer, reset vector) last, so an interrupted download stays in DFU. No rollback, no image CRC.

### Flash map (`common/src/flash_layout.rs`; `memory.x` files tested against it)

| Sectors | Range | Size | Use |
|---|---|---|---|
| 0-1 | 0x0800_0000-0x0800_7FFF | 32 KB | bootloader (22.5 KB, 2026-12-18) |
| 2-3 | 0x0800_8000-0x0800_FFFF | 2 x 16 KB | settings store A / B (calibration + profiles + keymaps, 12.7 KB image) |
| 4-7 | 0x0801_0000-0x0807_FFFF | 448 KB | app (174 KB, 155 KB without `brain`, 189 KB with `wireless`, 2026-12-18; RAM: 58 KB in the DTCM (61 KB with `wireless`), 15 KB + the stack in SRAM) |

Layout 3 (2026-12-05). Trade-off chosen: the bootloader gave up 16 KB (12 KB headroom left; at 16 KB it does not fit,
19.7 KB even at opt-level z), so the two 16 KB sectors give a true A/B store and the 2 s stall is gone. Calibration
moved into the store (rewritten on every save, but always with the previous copy intact); the bootloader reads it
from the newest image.

Sector sizes (4 x 16, 64, 3 x 128 KB) from the STM32F723VE regions in stm32-metapac 21.0.0, **not re-checked against
RM0431**. RAM 256 KB from 0x2000_0000 (DTCM 64 KB + SRAM 192 KB); the top 16 bytes hold the boot request and are left
out of both linker scripts.

Build status of every crate (sizes, tests, what is only read, first-flash order for the three MCUs): `BUILD-STATUS.md`.

## Build and test (from `firmware/`, with `CARGO_BUILD_JOBS=4 nice -n 10`)

```
rustup target add thumbv7em-none-eabihf      # once
cargo test                                   # all host crates
cargo clippy --all-targets -- -D warnings    # host crates
cargo fw-build                               # app + bootloader, release, thumbv7em-none-eabihf
cargo fw-clippy                              # board + app + bootloader, -D warnings
cargo fmt --all --check
cargo fw-poc-build                           # the temporary one-key image (docs/poc-one-key.md); fw-poc-clippy, fw-poc-flash
```

- Brown-out guard (`common/src/pvd.rs`, `board/src/pvd.rs`): the app turns on the F723's programmable voltage
  detector at PLS 6 (trips at 2.85 to 2.99 V falling, clears at 2.96 to 3.10 V, DS11853 Table 22): worst case 150 mV
  above the 2.7 V that 216 MHz with 7 wait states and 32-bit flash writes need, and 150 mV below the AP2114H's lowest
  3.25 V. Its interrupt (priority 0) locks the flash controller, switches the core to the HSI, turns LED_EN off,
  feeds the watchdog and resets once VDD has been good for 50 ms. Not armed when VDD already reads low at boot (the
  next boot checks again). No option bytes are written; BOR stays as shipped. The bootloader and the PoC image do not
  use it.
- USB serial number: `LYK-` and the STM32's 96-bit unique ID in hex, 28 characters (`usb_ids::serial`; for example
  `LYK-2C0041001251333431383739`). The same in the app, the PoC image and the bootloader and across every firmware
  version, so each board keeps one identity (keymux keys its back-off and sync state by it, `../docs/board-sync.md`).
  It was the firmware version before 2026-12-28. `lsusb -v -d 1209:` shows it as `iSerial`.
- Clippy is clean with the user's global `RUSTFLAGS` (pedantic + nursery as warnings), same per-crate opt-outs as
  keymux. A `RUSTFLAGS` variable replaces config rustflags, so the linker scripts come from `app/build.rs` and
  `bootloader/build.rs`, not `.cargo/config.toml`.
- Version (`lykboard-calib info`; the bootloader's in its DFU interface name, the PoC image's in vendor request
  `0x5F`): `0.1.0+g<hash>`, `.dirty` with uncommitted changes, `STENO_FW_VERSION` overrides. Computed when the
  build script reruns (HEAD, branch, index or tags change), so a tree dirtied later can still show a clean-looking
  version.

## Flash

Using the board: `../docs/USAGE.md`. All commands from `firmware/`. None has run on a board.

**0. Once per PC:** the udev rule. Without it `cargo fw-flash` waits for ever.

```
sudo cp tools/50-lykboard.rules /etc/udev/rules.d/ && sudo udevadm control --reload && sudo udevadm trigger
```

**1. First flash, over the board's own USB-C.** The ROM USB loader listens only on PA11/PA12; the switch U304 puts the
USB-C there while BOOT0 is high. Needs U304 and the 25 MHz crystal Y1 soldered.

1. `cargo fw-build`
2. Bridge PP1 (BOOT0 to 3V3; a solder blob, so it cannot slip) for the **whole** flash. Plug in the USB-C.
3. Flash the bootloader. The rule above covers the ROM loader (`0483:df11`) too:

```
arm-none-eabi-objcopy -O binary target/thumbv7em-none-eabihf/release/lykboard-bootloader lykboard-bootloader.bin
dfu-util -d 0483:df11 -l
dfu-util -d 0483:df11 -a 0 -s 0x08000000 -D lykboard-bootloader.bin
```

4. Unplug, remove the bridge, plug in: no app yet, so the bootloader waits (`1209:0002`). `cargo fw-flash`.

Still `1209:0002` after that: R1C1 reads as held (check its chain: U1, C1, R1, C101, U201; a reading at an ADC rail is
ignored; the uncalibrated threshold is a guess), or the app crashed three times in a row (the next replug tries again).

No `0483:df11`: check PP1, Y1, then U304. To bypass U304 (fallback only): a cut USB cable on TP1 (5 V), TP4 (GND),
TP13 (D+, PA12), TP14 (D-, PA11), PP1 bridged, **USB-C unplugged** (with PP1 bridged they are the same wires).

**Updates:**

```
cargo fw-flash                          # = cargo run --release --target thumbv7em-none-eabihf -p lykboard-app --bin lykboard-app
cargo fw-flash --no-default-features --features wireless    # without the brain link
```

The `brain` feature is on by default. **Use `--no-default-features --features wireless` before wiring a UART adapter to J400 or driving
the brain's pins by hand**: otherwise the F723 drives them too.

`tools/flash.sh` converts the ELF to .bin, refuses anything not linked for 0x0801_0000 or larger than the 448 KB app
region, then runs `dfu-util -d 1209:0001,1209:0002 -w -D lykboard-app.bin`: DETACH reboots the app into the bootloader,
dfu-util waits and downloads, the bootloader restarts into the new app. Works also from the bootloader (R1C1, Fn+B, no
valid app). `FLASH_DRY_RUN=1 cargo fw-flash` prints the command. USB IDs are pid.codes test IDs (1209:0001 app,
1209:0002 bootloader): get real ones before sharing.

Every mode is called just `lykboard` (product string); the bootloader's DFU interface is named `lykboard bootloader`
and its version (`dfu-util -l`: `name="lykboard bootloader 0.1.0+g1234567"`). All modes report the board's own USB
serial (`LYK-` + unique ID, above). On Windows no driver install is needed: the DFU interfaces (app runtime, PoC image, bootloader) carry
Microsoft OS 2.0 descriptors, so Windows binds its own WinUSB to them and `dfu-util` works there too; the keyboard's
HID interfaces stay on the inbox HID driver (`common/src/winusb.rs`, `common/tests/winusb.rs`). The app has one USB
configuration, which Windows needs to take it as a composite device, asking 100 mA so that every host configures it
behind a bus-powered hub too (it draws more; a brown-out or a sag turns the LEDs off until the next plug-in:
`common/src/usbpower.rs`). bcdDevice is
0x0111 (app; 0x0110 was the app with two configurations), 0x0110 (bootloader) / 0x0120 (PoC image), new because Windows
remembers "no MS OS descriptor" per VID/PID/bcdDevice. A
driver once forced onto `USB\VID_1209&PID_0001` or `PID_0002` by hand (Zadig, usbser) still wins over WinUSB: remove
it (Device Manager, uninstall device with "delete the driver", or `pnputil /delete-driver oemNN.inf /uninstall`).
A control transfer the host abandons (a new SETUP or a bus reset before its status stage) ends instead of hanging the
board until a replug, the other-speed configuration descriptor is answered, and the DFU runtime answers class requests
to its own interface only (`common/src/usbctl.rs`, `common/src/winusb.rs`); `common/tests/winusb.rs` replays a
Windows enumeration of the app with its real descriptors, `common/tests/hid_descriptors.rs` checks every report
descriptor strictly.

**Recovery**, in order of effort:

1. Bootloader intact: hold R1C1 while plugging in, `cargo fw-flash`.
2. Bootloader damaged: the first flash again (the ROM loader cannot be erased). The bootloader is updated only through
   the ROM loader or SWD.
3. SWD or ROM UART. Both work without the crystal.

**SWD**: 1.27 mm header in J2 (`3V3 DIO CLK RST GND`), CMSIS-DAP or ST-Link, probe-rs (0.32 installed; chip name
`STM32F723VE` from `probe-rs chip list`). The board powered as usual (USB or cell + switch). A genuine ST-Link only senses on
its 3V3 pin; a clone stick drives 3.3 V there, so with one wire only DIO, CLK, GND and RST. The bootloader:

```
FLASH_DRY_RUN=1 cargo fw-boot-flash-swd     # builds it, prints the probe-rs command (tools/flash-swd.sh)
cargo fw-boot-flash-swd                     # probe-rs download --chip STM32F723VE --protocol swd --verify --reset
SWD_ARGS=--connect-under-reset cargo fw-boot-flash-swd    # if the chip does not answer (Stop mode, switched off)
```

It writes sectors 0-1 only: `download` erases only what it writes, so the settings store (calibration, profiles,
keymaps) and the app stay. The app and a whole-chip erase by hand, if ever needed:

```
probe-rs download --chip STM32F723VE target/thumbv7em-none-eabihf/release/lykboard-app
probe-rs erase --chip STM32F723VE     # everything, calibration included
```

**ROM UART** (USART1): 3.3 V adapter on TP15 (board RX, PA10), TP16 (board TX, PA9) and GND, PP1 bridged. Power the
board **without a USB data host** (charger, bench supply on TP1/TP4, or a charge-only cable): with a host on USB the
ROM picks USB DFU instead. Reset by re-plugging power or shorting PP2. Remove PP1 afterwards.

```
stm32flash -w lykboard-bootloader.bin -v -S 0x08000000 /dev/ttyUSB0
```

## Host tools package (`lykboard-tools`)

`lykboard-calib`, `steno-dict-pack` and `steno-lexicon-pack`, plus `tools/50-lykboard.rules`; no firmware images.
`../PKGBUILD` (Arch, built from the checkout, `../lykboard.install` prints the next steps) and `Makefile` here:

```
make build | install | uninstall | version | check | pkg | clean   # PREFIX=/usr/local, DESTDIR, UDEVDIR
make version          # lykboard-calib 0.1.0+g1234567 (and the two packers)
```

Each tool's `--version` (alone; `steno-dict-pack --version N` and `calib dict push FILE --version N` are still the
dictionary's version) prints the version from git, the same scheme as the firmware (`tools/build_version.rs`):
`1.2.0+8.g0587d41`, `0.1.0+g<hash>` before the first `v*` tag, `.dirty` with uncommitted changes; `LYKBOARD_VERSION`
overrides it, and the PKGBUILD's `pkgver()` computes the same string and passes it.

## Calibrate

```
cargo run -p lykboard-calib -- info        # firmware version, calibration state, measured vs calculated scan time
cargo run -p lykboard-calib -- calibrate   # hands off for ~4 s, then press every key to the bottom once
cargo run -p lykboard-calib -- status      # per key: raw, rest, bottom, span, noise, clipping margin, flags
cargo run -p lykboard-calib -- reset       # erase the stored page
# settings (the board is the only truth; the file is a generated view): cargo run -p lykboard-calib -- config edit
#   (also config dump / config apply FILE); format and keymux mapping: firmware/calib/CONFIG-FORMAT.md
# WebHID page (status, calibration, read-only profile): docs/USAGE.md "Settings: config edit, and the WebHID page"; rebuild with
#   python3 firmware/tools/build-webhid.py && node firmware/tools/check-webhid.js (after UPDATE_GOLDEN=1 cargo test -p steno-common --test webhid_golden)
```

The board types nothing while calibrating and abandons it after 30 s of silence from the tool. `status` answers the
SC4702 range question: a clipping margin near 0 = the sensor saturates before bottom-out.

## Profiles and SOCD

```
cargo run -p lykboard-calib -- profile list                          # slots, active, boot
cargo run -p lykboard-calib -- profile activate gaming               # live, RAM only
cargo run -p lykboard-calib -- profile set gaming --keys R3C4,R3C5 --actuation 200 --release-point 160
cargo run -p lykboard-calib -- socd set gaming 0 R3C4 R3C5 last      # SOCD on one pair
cargo run -p lykboard-calib -- profile save                          # the only flash write; boots into the active slot
cargo run -p lykboard-calib -- profile get gaming --json             # machine readable (any command takes --json)
```

Boots into the last saved active profile, or `typing` when nothing valid is saved. Bytes, defaults, error codes and
semantics: `docs/hid-profiles.md`.

## Keymaps

```
cargo run -p lykboard-calib -- keymap set typing base R4C5 mt:f/lshift  # home-row Shift on F (RAM)
cargo run -p lykboard-calib -- keymap get typing --layer base
cargo run -p lykboard-calib -- modtap set typing --adaptive on --term 150
cargo run -p lykboard-calib -- mode set typing raw --keys R3C3,R3C4      # host processes these (needs its heartbeat)
cargo run -p lykboard-calib -- profile save typing                       # profile and keymap to flash
```

Action syntax and every command: `lykboard-calib help`, `docs/hid-profiles.md` (protocol 6). Locked out by a keymap: hold
R2C1 + R2C13 while plugging in.

## Key LEDs

76 addressable RGB LEDs (one per key) on SPI1 + DMA2 stream 5, supply switch `LED_EN` on PB8, effects, settings, `lykboard-calib leds` and the Fn+U / I / ' / ` keys: `docs/leds.md` (host-tested and compiled only; timing, power and sensor interference are unproven).

## Measuring

```
cargo run -p lykboard-bench -- --selftest                 # every analysis against a simulated board (no hardware)
cargo run -p lykboard-bench -- noise --key R3C4 --json    # rest noise; also sweep, repeat, scan, rate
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

## Brain (two-chip steno, rev B)

Host-tested only; nothing of it has run on a chip. Map: `../docs/ARCHITECTURE.md` 5.

| Crate | What | Tests |
|---|---|---|
| `protocol` | SPI frames F723 <-> ESP32-S3 (link v2: strokes, text, acks and resends, host caps, offload, updates), tag-team reports 0x80-0x86 (vendor protocol 6), the ESP32 ROM loader's serial protocol (`esp_rom`) | round trips, every bit flip caught, 200k random frames, SLIP framing |
| `pages` | reading a partition bigger than the MMU maps: a window of 64 KB pages mapped on demand (LRU), columns read mapped whole (fast path) or through it | window, LRU, columns paged = mapped |
| `steno-engine` | keymux's translator, formatter, orthography, metas (`no_std` + `alloc`); packed dictionary read in place, whole or through the window | keymux's 4,437 Plover cases (whole and through a two-page window), 7,800 orthography cases, its translator, notation and engine-mode tests |
| `steno-solver` | lyk's solver; flat lexicon (format 2, twelve-byte trie nodes) read in place, whole, through the window, or hot sections whole and the rest windowed, the model generic over its storage (`Mapped` slices, `Paged` window); deadline with best-so-far | lyk's vectors on the real blob in all three ways (`LYK_SOLVER_BLOB`, ignored by default); `solver-bench --compare --window --pin` |
| `brain-core` | the brain's link side, engine + solver on strokes, the solver race with keymux (first reading wins, keymux's only from the brain's blob, checked again when idle), A/B and partition updates, partition table | both chips end to end with corrupted frames; the race's relay, engine commands, Unicode with and without keymux; the race on the real lexicon against the brain alone (`slow_solver.rs`) |
| `hands` | F723 chord capture, link state (strokes and extras resent until acked), US QWERTY typing, Unicode output and host OS detection (`unicode`), Plover key combos, the tag-team handler (`tagteam`) | 19, and through `brain-core` and `calib` |
| `brain-tools` | `steno-dict-pack` (a keymux steno folder, as keymux reads it), `steno-lexicon-pack`, `solver-bench` | folder order, layering, notation, RTF |
| `brain` | ESP32-S3 glue (esp-hal, esp-rtos): excluded from the workspace (Xtensa toolchain); **compiled, boots in QEMU, not run on a chip**; `make brain-build`, `brain/README.md` | QEMU: first log line |

F723 side: `board/src/brain_link.rs` (SPI3 + DMA, IRQ lines, EN/GPIO0, ROM-loader USART2; pins and DMA streams
match the routed rev B board, `pcb/brain-pins.md`) and `app/src/steno.rs` (two hooks in the scan task, the tag-team range in the vendor task; the
link task and the ROM loader behind feature `brain`, on by default; its DMA buffers in SRAM1 since DMA1 cannot reach DTCM):

```
cargo fw-build                                                                                    # with `brain`
cargo build --release --target thumbv7em-none-eabihf -p lykboard-app --no-default-features --features wireless   # without
```

Flash / RAM (2026-12-07, `size -A` of the release ELF): with `brain` flash 141.3 KB of 448 (text 113.6 + rodata 14.3 +
data 12.9 + vectors 0.5), DTCM data + bss 54,056 bytes, SRAM `.dma` 1,024 + `.sram` 12,688; without, 118.4 KB, DTCM
53,244, `.dma` 192. `app/memory.x`: RAM is the 64 KB DTCM (data and bss, the hot state; the link fails past it):
about 11.2 KB spare with `brain`. SRAM (SRAM1 + SRAM2) holds `.dma` (DMA1 cannot reach the DTCM), `.sram` (the 12.7 KB
of settings pages read at boot) and the stack from the top (at least 128 KB, asserted at link).

Host side (`lykboard-calib`, vendor protocol 6, `docs/hid-profiles.md`):

```
lykboard-calib brain status                  # up, state, slot, versions, link errors, what keymux agreed to
lykboard-calib brain flash brain-app.bin     # app-only image (brain/README.md) -> the other A/B slot
lykboard-calib dict push dict.bin            # steno-dict-pack output -> dict partition
lykboard-calib lexicon push 05-lyk-solver.bin   # or steno-lexicon-pack output -> lexicon partition
lykboard-calib brain recover brain/target/brain-merged.bin   # `make brain-image`; ROM loader through the board
lykboard-calib unicode windows               # auto | linux | windows | mac | ascii: how steno types non-US characters
```

Brain toolchain, build, flash and recovery: `brain/README.md` (`espup install`, then `make brain-build`, `make brain-clippy`,
`make brain-image`; the `esp` toolchain is not the workspace's, so the brain is not in `cargo test` or `cargo fw-build`).
Release build 2026-12-07: app 1.73 MB of its 2.5 MB slot (66 %), merged image 1.86 MB, static DRAM 190 KB (160 KB of it the
heap array) with a 137 KB stack, IRAM 14.7 KB; sizes and what is still unverified on a chip in `brain/README.md`.
Solver and page-window numbers: `docs/solver-bench.md`.

## Wireless revision (rev C)

Bluetooth and an own 2.4 GHz dongle, battery with power tiers and sensor gating. Behind the app's `wireless` feature
(off by default) and in `radio-fw/` (its own workspace; build, flash and first-boot notes in `radio-fw/README.md`).
Compiled, linted and sized 2026-12-18, never run: `BUILD-STATUS.md`, `docs/wireless.md`.

## DTCM budget (2026-12-18)

The DTCM (64 KB at 0x2000_0000, CPU only, zero wait states) is for what the scan loop touches every 125 us. There is
no data cache, so state in SRAM1/SRAM2 costs bus-matrix wait states on every access: everything that is not in the
scan -> filter -> rapid trigger -> keyboard -> HID path now lives in SRAM (`app/src/sram.rs`, section `.sram`, with the
128 KB stack asserted below it in `memory.x`). Moved: the steno / brain link state (13.2 KB, `steno::STENO` is now a
pointer into SRAM), the six slots' keymaps (11.7 KB, `ProfileService` takes its keymap storage as a type parameter) and
the measurement mode (3.4 KB). Kept in DTCM: `Frontend`, the rapid-trigger engine, `Keyboard`, calibrator, the key
arrays, the task futures. `memory.x` fails the link above 90 % of the DTCM; `tools/dtcm-budget.sh [ELF]` prints the
total and the groups (`LIMIT_PCT=88` for the wireless build); a test pins the 90 % line.

| Release build | DTCM before | DTCM after | flash before | flash after | SRAM statics (`.dma` + `.sram`) |
|---|---|---|---|---|---|
| wired (`cargo fw-build`) | 57,868 B = 88.3 % | **30,132 B = 46.0 %** | 151,504 B | 143,148 B | 15,120 B -> 42,968 B |
| wired, no brain | | 29,512 B = 45.0 % | | 125,668 B | |
| `--features wireless` | 60,720 B = 92.7 % | **32,984 B = 50.3 %** | 166,620 B | 159,608 B | 15,120 B -> 42,968 B |
| `--features wireless,sof_lock` | | 33,144 B = 50.6 % | | 162,188 B | |

New state of this work (counters, boot readings, SOF scheduler) costs 104 B of DTCM (`diag.rs` atomics) and 160 B more
with `sof_lock`. Groups of the wired build now: shared engine state 20.9 KB, USB and report tasks 3.6 KB, scan tasks
1.6 KB, embassy 1.1 KB, LEDs 1.2 KB, protocol 0.6 KB, steno 0.5 KB. The task futures (`scan_task` 1.7 KB, 2.8 KB
wireless) are the next biggest; not touched. **Timing is unmeasured**: moving state to SRAM is only safe for the scan
because the per-scan accesses to SRAM are a handful of words (steno `filter` / `typing`, the active keymap's mode
table, the debug-mode flag); the 76-key loops (filter, rapid trigger, key engine) still run on DTCM. Check
`lykboard-calib info` scan time against the 48 us calculation and `lykboard-bench scan` `load_pct` before and after.

## Rest passes: the scan when no key moves (2026-12-29; host-tested, never run)

Measured with `lykboard-calib diag` on the board: a pass's engine phase (everything between the ADC and the reports)
took about 200 us, so the loop ran at 2,600 scans a second, not 8,000. It is about 25,000 instructions (`perf stat` on
`hands/examples/scan_cost`), nearly all of them 76-key loops of stages that have nothing to do unless a key goes down
or up, run from 40 KB of code through an 8 KB instruction cache.

- **Every pass:** the calibrator, the filter and depth of every key, the learner's events, the rapid-trigger engine,
  the steno side's settings (`steno::before_scan`), the measurement mode, the depth stream, the power plan, the output
  gate and the typer.
- **A full pass** also runs the stages after the engine: the range learner's note, the Fn + Space gesture, the radio's
  chords, the steno filter, key modes, the rescue light, the keymap's presses and releases, profile keys, reports,
  mouse and knobs.
- **A rest pass** leaves those out (`steno_common::rest::Rest`). It may when (1) the pass before was a rest pass or a
  *calm* full pass: nothing happened in it (no key edge, report, event, gesture or switch) and every skipped stage
  says that it would do nothing on the same keys at any later time (`Keyboard::calm`, `ProfileService::settled`,
  `Knobs::idle`, `ScanKeys::calm`, `Rig::radio_calm`); (2) the engine moved no key on this pass (`Engine::moved`;
  also no scaled depth, `scaled_moved`, while crack assist reads depths; never with depth strokes on in steno); (3)
  the `Probe` is the calm pass's: the count of other tasks' accesses to the shared state (`with_shared`; the LED
  task reads through `peek_shared`, which does not count), the slot, the boot protocol, dry mode, whether the
  heartbeat is fresh, whether strokes have somewhere to go, a stroke's wish to leave steno; (4) nothing touched the
  steno filter's settings (`ScanKeys::touched`), Fn is up and no radio chord is in flight, no calibration runs. So a
  key edge is always followed by one more full pass. A rest pass does the two things the skipped stages would have
  left behind: the learner's note for the one key the filter visited (`Frontend::note_visited`) and the depths in the
  knobs' history (`Knobs::rest`).
- **The engine** (`Engine::process`) only looks at the keys whose depth moved when rapid trigger alone decides the
  outputs (no confirm scan, SOCD pair, bind, analog WASD or key still masked); a second step on the same depth is a
  no-op for every valid configuration (`common/tests/rt.rs`), and whatever changes a key's thresholds makes the next
  scan look at every key.
- **Checked:** `hands/tests/rest.rs` runs two boards on the same readings, clock and outside events, one never
  resting, and compares every output and every stage's state at every pass (the scan's stages as `scan_task` calls
  them, the wired build's; the radio keys' condition is tested in `radio-link/tests/idle.rs` and read in
  `app/src/wireless.rs`). `REST=0 cargo run --release -p steno-hands --example scan_cost` against the same without
  `REST=0` shows the cost on the PC.
- **On the board:** `lykboard-calib diag` shows `passes` (rested, full, the engine phase of each and its parts) and
  `cpu`; `lykboard-calib diag passes full` switches the rest passes off until `diag passes rest` or the next power-up
  (RAM only), so the two can be compared on one board. A full pass is as long as before; it now happens on a key edge
  and the pass after it.

## Round three: the filter inside the ADC wait, the ITCM (2026-12-29; host-tested, never run)

Read on the board (`0450ee4`): a rest pass is 53 us of ADC, 55 us of engine phase (front 22.5, rapid trigger 6.4, gate
11.2, tail 12.9) and 17.8 us of output: more than the 125 us slot, so every pass took two (3,650 scans a second).

- **`Scanner::scan_stepped`** (`app/src/scan.rs`) hands the readings over one mux state at a time, each as soon as its
  conversions are in the DMA buffers, and the scan task filters that state's keys (`Frontend::step`,
  `steno_common::scan::step_keys_of`) while the next state converts: about 4 us a state that the plain scan spends
  polling. Then `Frontend::finish`. A failed scan is taken back (`Frontend::undo`). `Frontend::process` is the same
  code in one go (the first scan, the cell's gated scans, crosstalk correction); `common/tests/frontend_step.rs`
  holds the two against each other at every scan.
- **ITCM:** `app/src/itcm.rs` copies section `.itcm` (`memory.x`) from flash to 0x0000_0020 at boot and reads it back.
  `#[unsafe(link_section = ".itcm.…")]` with `#[inline(never)]` puts a function there; what must run with it is
  inlined into it (`#[inline(always)]` on `Frontend::step`, `KeyState::update_scaled`). In it now: the stepped scan,
  its DMA polls, `hot::rapid_trigger` (`Engine::process`). List: `arm-none-eabi-nm -n -S -C <ELF> | awk '$1 < "00004000"'`.
  Nothing may be inserted **after `.data`** in `memory.x`: cortex-m-rt ends `.data` behind such a section, and a section
  that lives elsewhere (the ITCM) then leaves `.data` uncopied at reset (the link now fails on that).
- **`lykboard-calib diag`, "rest pass" lines** (page 7, `DiagRest`): a rest pass in 12 parts, the scans filtered in
  steps, the ITCM's bytes. Gate, tail and output (42 us together) are not touched yet: read these lines first.

## Round four: the whole pass in the ITCM (2026-12-29; host-tested, never run)

Read on the board (`facc84c`, 1564 s of use): 4,156 scans a second; a rest pass is 49.5 us of ADC and 71.6 us of
everything else (top 0.8, after 6.2, front 11.5, rapid trigger 5.9, prelude 4.6, gate 6.6, notes 2.3, stream 3.1,
power 9.6, dry 7.7, typer 9.2, reports 4.1), 121 us against a 125 us slot. The rapid-trigger engine, already in the
ITCM, runs its 76 keys at about a cycle an instruction; the parts around it do a few hundred instructions each and take
1,000 to 2,500 cycles. They were pieces of two functions of 23 KB and 15 KB (the scan task's poll and its closure,
everything inlined), run from flash at 7 wait states through an 8 KB instruction cache: every pass fetched its own
code again.

- **`scan_pass`** (`app/src/main.rs`) is everything a pass does after its ADC scan, as one function linked into the
  ITCM; the scan task's poll keeps the wait, the scan and its failures. What a rest pass never runs is in functions of
  its own in flash, so that the pass fits: `full_stages` (the stages of a pass that does not rest, 16 KB),
  `stream_frame`, `debug_scan`, `front_whole`, `mouse_step`, `Calibrator::measure`, `Typist::changed`,
  `Typer::advance`. The same statements in the same order: only where the code is linked changed. 10.1 KB; the ITCM
  holds 14,860 of 16,352 bytes. A rest pass still calls into flash for `Frontend::finish` (the one key visited,
  3.9 KB with the learner), `Typer::advance` and about fifteen functions of 50 to 180 bytes (`nm` as above, and the
  `LongThunk` symbols are the calls out).
- **One clock reading a pass** (`pass_time`, `steno_common::timing::MsClock`): the pass read the time driver six
  times and divided 64 bits by 1000 twice (a library call on this core). Now three times (before its wait, at its
  wake, after its scan), milliseconds by a 32-bit step from the last whole one (`common/tests/timing.rs`).
- **`Rig::after_scan`** is asked for only when it has work (`after_scan_due`: gated scans, or the analog readings
  due); it was an `await` on every pass.
- **The LED task's 0.9 ms** was `ledsvc::roles` on a layer change: every mask its own pass over the keys, each key
  resolved through the layers about twenty times. `RolesBuild` resolves a key once for all masks and the task runs
  it 19 keys a slice with an `await` between (`roles_slice`); the roles are in before the tick uses them.
- **Not done:** a full pass is as long as before (its 16 KB do not fit the ITCM); `Frontend::finish` is in flash; the
  scan still waits for its conversions by polling (a timer- and DMA-driven scan with the pass running beside it
  would need the mux selects and the ADC triggers on timers: not something to write without the board on the bench).

## Round five: the scan on a timer (2026-12-29; host-tested, never run)

Read on the board (`1f61963`, 2432 s): 6,890 scans a second, 2.7 million slots missed. A rest pass is 49 us of ADC
(the CPU polling) and 46 us of the rest, 95 of 125 us; a pass with a key edge is 185 us of engine alone (482 longest)
and takes two or three slots; the brain's task polls for up to 86 us, the USB task once for 2 ms. The loop took a
sample only when its task got the CPU in time, so each of those cost samples.

- **The timer takes the samples** (`common/src/sampler.rs`, `app/src/sampler.rs`). TIM8 counts 216 MHz with a period
  of 27,000 ticks, exactly 125 us. Its compare interrupt, above every other interrupt, runs one step of the scan and
  returns: check the step before, write the selects, wait the 1 us settle, start the three ADCs, copy the finished
  step's readings into the ring, move the compare to where this step will have converted. Nine interrupts a scan,
  about 1.5 us each: about 14 us of CPU a scan instead of 49, and no task's poll can delay a sample. The register
  writes and their order are the loop's (`ChainHw` in `app/src/scan.rs` beside `scan_stepped`), so a key is sampled
  as before: the same settle time, the same ADC sequence, the mux resting on the last state between scans.
- **The ring and the pass.** 32 scans (4 ms). The scan task is woken when 6 of a scan's 8 steps are in the ring and
  filters them while the last two convert (`sampler::filter_scan`, in the ITCM), then runs the pass as before
  (`scan_pass`, unchanged). When more than one scan is waiting (after a pass with a key edge, or another task's long
  poll) the older ones are **merged**: each goes through the filter, the depth and the learner in order, with the
  learner's note a rest pass leaves (`Frontend::step` + `finish` + `note_visited`), and the rapid-trigger engine
  and everything after it run once, on the newest. Before, those periods had no sample at all; the engine and the
  stages see the same cadence as before, the filter and the learner see every sample. Nothing is dropped unless the
  task is more than 30 scans behind (counted). The pass uses the clock as read when it runs, as before.
- **A wait after every pass** (2026-12-30, `Reader::must_wait`, `sampler::next_word`). The task gives the executor up
  after every pass and is woken by the timer's next word (at most a period away), whatever is in the ring. Without
  it (as first flashed) a pass with a key edge, 182 us, always found a scan waiting and went on: the USB task did
  not run until the passes rested again, and the keyboard reports in between were replaced unsent, so a mod-tap's
  tap typed nothing. `hands/tests/rest.rs` `timed` holds the loop and the timer side by side at the host's end.
- **What "missed" means now:** a scan period in which the timer took no scan, counted in the interrupt from the cycle
  counter between two scan starts. Only code that masks interrupts for a period can cause one (a flash erase stalls
  the whole chip, as before). The USB driver's endpoint-0 stop, which masked everything for up to 2 ms, now masks
  only the OTG interrupt (`board/src/usb.rs`).
- **ADC1's other user:** the radio board's cell and reference readings are injected conversions on ADC1 (18 us).
  With the timer running they start only with no scan in flight and 30 us of the period left (`sampler::quiet`),
  else at the next pass.
- **Fallback: the loop is still there**, unchanged, and runs whenever the timer does not: before the first scan (it
  primes the filter), on the cell's slower tiers and gated scans, with crosstalk correction or `sof_lock` built in,
  with the bench flag (`lykboard-calib diag sampler loop`; `diag sampler timer` brings the timer back; RAM only),
  after a step of a timer scan never finished or no sample came for 2 ms (then until the next power-up), and for the
  whole power-up after a watchdog reset, a panic or a fault (so a timer that hangs the board costs one reset).
- **`lykboard-calib diag`, lines "sampler" and "latency"** (page 8, `DiagSampler`): samples a second over the
  timer's run, periods without a sample, samples lost in the ring, merged samples, the most found waiting, a scan's
  length and its longest interrupt, how far a scan start was off the grid, what a rest pass and a full pass cost,
  and the keyboard report's latency from the start of the scan that saw the key: to the pass's end, into the USB
  FIFO, taken by the host (the endpoint's transfer-complete interrupt). "scan loop ... missed slots" now includes the
  timer's periods without a sample.
- **Checked on the host:** `common/tests/sampler.rs` runs the chain against a model of the mux, the ADCs and the
  circular DMA buffers that fails on a select write during a conversion or a reading taken before its step was seen
  done: every scan in the ring is the scan the loop's `keys_from_dma` reads; a step that never finishes stops the
  chain with only finished steps taken; the consumer takes every scan once and in order through random stalls and
  the counter's wrap. A merged scan against a rest pass's front end is `common/tests/frontend_step.rs` (steps, then
  `finish` and `note_visited`, against `process` and `note_visited`).
- **Sizes** (release ELF, `arm-none-eabi-nm`): the interrupt 754 bytes and `filter_scan` 466 in the ITCM, which
  now holds 15,996 of 16,352 bytes (the wired-brain build; `fw-build-nobrain` links too). To fit: the DMA flag
  clear is one write a stream (206 bytes before), and the interrupt's once-a-scan bookkeeping (`scan_started`) is
  in flash, called at a scan's start, where nothing waits for it. The ring (4,864 bytes) is in SRAM behind the
  data cache; the DTCM is at 78.5 % as before.
- **Two things looked at and left alone, with the numbers.** *Keys without an action in the layers that are on:*
  a rest pass already runs no stage after the rapid-trigger engine for any key, so there is nothing to skip (0 us);
  what it does for every key (filter, depth, the engine's 5.6 us) is what the learner, the LED looks and rapid
  trigger need of every key. In a full pass the work that depends on a key's action (`press_in`, `release_in`,
  the steno capture's stroke) runs only on that key's own edge, and a key without an action is not pressed in
  normal use; the loops over all 76 keys that remain copy or compare flags that every key feeds (the learner's
  `note_down`, the host's key status, the Fn light, `any_down` for the power plan and dry mode): about eight loops
  of a few instructions a key, 15 to 30 us of the 152 us of "keys" and "keymap" by the instruction count (read in
  the code, not measured); the rest is the stages' own logic fetched from flash. Not a real gain, not done.
  *The learner on keys that are already calibrated:* it does not run for every key every scan. `Frontend::finish`
  visits one key a scan, round robin (a key every 76 scans, 9.5 ms), and that visit is the unlock checks and the
  drift follower; every scan each key only has its filter step, which also keeps the lowest and highest reading
  since its last visit (two compares). The whole of `finish` with its visit is the "front" part of a pass: 6.9 us
  mean, 24 longest, read on the board, so 0.09 us a key a scan. Left as it is.
- **Not run on the board:** the timer, its interrupt's priority and timing, the ring, every number below that is not
  marked as read. Expected: 8,000 samples a second with 0 periods without a sample; a rest pass at about 14 us of
  interrupts + 10 us of filter + 46 us of pass = 70 of 125 us; a key edge's pass (185 to 270 us) merges one to three
  samples; latency from scan start to the report handed over about 105 us at rest (95 before when the loop was on
  time) and 250 to 300 us for a key edge (as before: the full pass).

## Round six: what the scan really takes, and the report's own executor (2026-12-30; host-tested, never run)

Read on the board (`bc6df27`, 22,454 s): `info` "scan 180.5 us measured, 48.0 us calculated", `diag` "longest scan
331.2 us", the sampler's "a scan, first interrupt to last, 80 / 60.8 us", and a keyboard report 470 us after the start
of its scan at the pass's end, 569 in the USB FIFO, 635 taken by the host (means).

- **What the three scan numbers were.** `info`'s "measured" and the faults page's "longest scan" were both the time
  from a scan's first interrupt to *the scan task having filtered it*: the scan (61 us) plus however late the task was
  (a full pass before it, another task's poll, and every `info` or `diag` request itself: each one touches the shared
  state, which makes the next passes run in full). Under the loop that was the scan; under the timer it is not. Only
  the sampler line was the scan. Now: `info` "measured" is the recent mean of the scan alone (the timer's first
  interrupt to the end of its last; the loop's first select write to its last reading), "calculated" is the same
  arithmetic the timer is programmed with (`sampler::CHAIN_NS`, 46.2 us; the loop's 48 us when the loop scans),
  "longest scan" is the longest such scan, and the old number has its own name on the new page 9 ("its age when its
  last key is filtered"). The scan loop line's first phase is labelled "scan start to filtered" for the same reason.
- **Why a scan took 60.8 us for 40 us of physics.** Per select state, read back from the two numbers the board gave
  (49 us a scan by the loop, 60.8 by the timer): the settle wait was 2.0 us, not 1.0 (`cortex_m::asm::delay(216)` is
  217 turns of a two-instruction loop, two cycles a turn on this core); the timer's next interrupt was set 4.25 us
  after the *end* of the handler's work, so the copy of the step before (0.6 us) and the margin (0.25 us) came on top
  of the conversions instead of inside them; the first interrupt called the scan's bookkeeping in flash before its
  select write; the vector was a stub in flash with a long call to the handler in the ITCM (two cache lines of flash
  fetched by each of the nine interrupts whenever they had been pushed out of the 8 KB cache). 8 x 7.6 us.
- **Now** (`common/src/sampler.rs`, `app/src/sampler.rs`, `ChainHw` in `app/src/scan.rs`): the compare is set from the
  step's SWSTART (the timer's counter read right after the three start bits), 4 x 1.0 us later and no margin: the
  interrupt's own entry covers the last DMA transfer, and a step not yet in is polled for as before
  (`next_compare`, never less than 48 ticks ahead of the counter). The settle time is `MUX_SETTLE_NS` by the cycle
  counter: 1.0 us. The three start bits are three writes in a row (they were a loop over a table in flash). The
  select words are in the DTCM. The bookkeeping runs after the first step has started. The vector `TIM8_CC` is the
  handler itself, in the ITCM. By the arithmetic: 8 x (0.65 own work + 1.0 settle + 4.0 conversions) + 1.0 = **46.2
  us** (60.8 read before); the scan task is woken at 34 us instead of 46 and a rest pass is over 15 us sooner.
  **The one analog change is the settle time, 2.0 us to 1.0 us** in the timer's scan; the loop's is as it was, so
  `lykboard-calib diag sampler loop` against `diag sampler timer` with the noise read in each (`lykboard-calib learn`,
  the stream) compares the two on one board.
- **The scan's ceiling, from the datasheets** (DS11853 Table 67 and Equation 1, RM0431's ADC timing: a conversion
  is the sampling time + 12 cycles, TI SCLS428K, `pcb/README.md` 5.2):

  | Part of a select state | Now | Floor | Why |
  |---|---|---|---|
  | Conversions, the longest ADC (ADC1: 4 inputs) | 4 x 27 cycles at 27 MHz = 4.0 us | 4.0 us | fADC: 36 MHz max, and 108 MHz / 4 = 27 is the fastest divider under it (/2 = 54). Sampling: 15 cycles is the shortest that Equation 1 allows a real source (RAIN max = 14.5 / (27 MHz x 7 pF x ln 2^14) - RADC = 7.9 k - 6 k = 1.9 k at the worst RADC; 3 cycles gives a negative RAIN). 12 cycles of conversion at 12 bits are fixed. 10 inputs on 3 ADCs: 4 / 3 / 3 is the shortest longest |
  | Settle after the select write | 1.0 us | about 0.15 us | LV4051A select to output 12 ns max, COM node 190 ohm x 33-50 pF: 9 tau = 86 ns for 12 bits. 1.0 us is over six times that; the ADC's own 0.56 us of sampling follows it. Not shortened further without the noise read on the board |
  | The interrupt's own work | 0.65 us | 0 | entry, the check of the step before, the select write, three start bits. 0 would need the selects written by DMA and the ADCs triggered by a timer (no CPU in a step): 5 us of 46, and bench work |
  | Three ADCs started one after the other | under 0.1 us between the first and the third (six register accesses) | 0 | triple simultaneous mode starts them on one bit, but it needs equal sequences and one DMA stream through the common data register; ADC1 (the longest) is started first, so it is inside the others' slack |
  | **A scan** | **46.2 us** | **40 us as configured, 33 us with a 0.15 us settle** | |

  The key's own RC (2.2 k x 22 nF, 48.5 us) and the sensor (250 kHz) are in front of all of it and do not change.
- **The keyboard report has an executor of its own** (`hid_exec`, `app/src/main.rs`): `hid_task` is polled in an
  interrupt of the lowest priority, pended by the pass's `REPORTS.signal`. It preempts thread mode at once, so the
  report is encoded and in the endpoint's FIFO about 10 us after the pass hands it over, before that pass even
  goes on. Before, the task waited in the thread executor's run queue (a stack) behind the scan task's own tail and
  every task woken after it: about 95 us on average on the board (in the FIFO 537 us against pass done 442), and the
  slowest report was in the FIFO after 1.2 ms. The USB task alone is never preempted
  by it (`hid_exec::apart` holds the interrupt off during each of its polls: the driver's reset, endpoint 0 and
  `stop_ep0_in` code was written with no task beside it); the endpoint's FIFO write is a critical section as it
  always was; `REPORTS` is a critical-section signal; measurement mode's record of a written report goes through a
  queue to the scan task (`REPORTS_WRITTEN`). A report can no longer be replaced unsent because some task held the
  executor; the scan task's wait after every pass stays, for the other tasks. The task-time hooks ignore polls
  outside thread mode (`board/src/tasktime.rs`): "hid" on the tasks line reads 0.
- **Page 9, `lykboard-calib diag` "key edge"** (`DiagEdge`): the reports of passes that ran in full, counted by
  their latency from the scan's start into the FIFO (under 100, 150, 200, 250, 300, 400, 600 us, more), with the
  bucket of the median and of the slowest; the pass that made one stage by stage (sample, engine, keys, keymap,
  out: their means add up to "pass done"); every timer scan's age when its last key is filtered; the scan task's
  wake after the timer's word. The latency line (page 8) now times only reports of passes that ran in full: a report
  the typer made on a rest pass (text typed for the brain) has no scan that saw its key and was pulling the means
  down.
- **Where a key edge's 470 us to "pass done" went, and what is left.** Not in waiting: a pass that rests is over
  before the next scan's word, so the scan that sees the key is taken while it converts (65 us to its last key
  filtered). It is the pass itself: the first pass in full after thousands that rested, 16 KB of `full_stages` and
  its callees from flash through an instruction cache that holds none of it, about 27,000 instructions
  (`scan_cost`: 25,800 on the PC). Read on the board with every pass in full (round two, warm): 200 us; the mean of
  all full passes now: 237; a key edge's own: about 370 by the latency. No single stage stands out on the PC
  (`perf`: the largest line is 7 %), so there is no cheap cut: the stages after the engine would have to work on the
  keys that changed instead of on all 76 every time, and that is a rewrite of the keymap side with the home-row
  tests as its guard. **Not done here.** Expected after this round: scan start to the FIFO about 46 (scan) + 5 +
  350 (the pass) + 10 = 410 us for a key edge, against 569; the aim of 150 needs the pass at 80 us.
- **What one flash shows:** `info` "scan 46 us measured, 46.2 us calculated"; the sampler line "first interrupt to
  last" near 46 with the longest interrupt under 3 us; "in the USB FIFO" within about 10 us of "pass done"; the key
  edge lines' stages, which say where the 350 us are (the next round's map); "report drops 0"; rest noise in timer
  mode no worse than in loop mode. To tell the cache from the instruction count: `diag passes full` (every pass in
  full, warm) against the key edge line's "keys" and "keymap" (cold).
- **Checked on the host:** `common/tests/sampler.rs` (`next_compare` from the step's start, never at or behind the
  counter, never before the step is over, around the period's end; the chain against the model as before),
  `common/tests/diag.rs` (page 9, the histogram's median), `calib` (the lines), `hands/tests/rest.rs` `timed` and
  `common/tests/bios.rs` unchanged and passing. Sizes: ITCM 16,184 of 16,352 bytes; DTCM 81.5 % (the USB task's
  future grew by 1.8 KB with `apart`).
- **Not run on the board:** all of it. The risks, in order: the report's executor (a new interrupt context for one
  task), the settle time halved, the compare with no margin (a step that is late is polled for, at most 2,000 polls).

## Round seven: who made the passes run in full, and a key edge's budget (2026-12-30; host-tested, never run)

Read on the board (`c66b8ac`, in use, keymux running): 8,000 samples a second, 0 lost, but 23 % of the passes in full
(1,040 a second **with nobody typing**) and 3,460 samples a second merged; a keyboard report in the USB FIFO 475 to
535 us after the start of its scan (mean; nothing under 300), taken by the host at 538 to 602.

- **Why 1,040 full passes a second.** `usbmon` on the host: 1,057 vendor requests a second, 880 of them
  `KEY_STATUS`, the rest `PROFILE_INFO`, `GET_LAYERS`, `LEARN_STATUS`. Not keymux's, as first written here and in
  `bf8abba`: keymux sends none of the four (`src/lykboard/wire.rs`). The WebHID page's poller sends exactly these,
  sweep after sweep, while the page is connected (`Poller` in `tools/webhid/lib.js`), so an open page is the likely
  source; which program it was then is not confirmed. Each went through
  four `with_shared` calls, and each of those moves the epoch that makes the next pass run in full
  (`rest::Probe::epoch`). A full pass is 233 us, so it spans two samples and then waits for the next word: a key
  edge had one chance in four of waiting behind one. That is the "sample" stage of the key edge line: 133 to
  191 us for a 49.5 us scan.
- **Fixed:** a request that only reads leaves the passes resting (`Request::reads_only` in `protocol` and
  `protocol_keymap`; `handle` in `app/src/main.rs`: `peek_shared` for the key status, the learner's status and
  `info`; the epoch moves only when the measurement mode's or the profiles' handler took a request that changes
  something; `autocal::maybe_store`'s due check is a peek). `common/tests/service.rs`: 400,000 random requests,
  every read leaves the service as it was.
- **A full pass, cheaper** (host `perf`, `SLOT=1 REST=0` on `hands/examples/scan_cost`: 22,830 instructions a pass
  in the typing profile): `Knobs::step` with no knob key and nothing in flight is the history's push
  (`Knobs::rest`; 2,800 instructions and its code not fetched), `Engine::actuated` / `actuation` inline (76 calls
  each). 20,120 after; the stages between the engine and the report about 12,000 to 7,400. The remaining ones are
  76-key loops of 500 to 1,300 instructions each (the Fn + Space gesture, the learner's note, the steno filter,
  key modes, the press loop).
- **Page 9 splits the two long stages** (`diag::edge_split`, appended after what an older `lykboard-calib`
  reads): of "keys", the part before the keyboard's clock and the steno capture; of "keymap", the part up to the
  reports built. The next cut is read from those two numbers.

**The budget of a key press, line by line** (means; "now" read on the board at `c66b8ac`, "after" is arithmetic
from those readings, not measured):

| Stage | Now | After this round | Floor | Whose |
|---|---|---|---|---|
| Per-key RC (2.2 k x 22 nF) | 48 us | 48 | 48 | physics / the board |
| Wait for the next scan (8,000 a second) | 62 | 62 | 62 (31 at 16,000) | our rate |
| Filter lag (one sample) | 125 | 125 | 0 (decide on the newest sample, below) | our code |
| Scan start to its last key filtered ("sample") | 133 to 191 | 55 to 65 | 50 (the scan is 49.5) | the ADC + our lateness |
| Engine (front end's end, rapid trigger, gate) | 24 | 24 | 10 | our code |
| Keys + keymap | 205 to 275 | 180 to 260 (first full pass after resting ones: cold, but without the knobs' walk) | 30 to 50 (only the pressed key's work) | our code |
| Out (stream, power plan, dry, typer, report) | 49 to 70 | 49 to 70 | 10 to 15 | our code |
| **Scan start to the USB FIFO** | **475 to 535** | **330 to 420** | **about 110** | |
| Wait for the host's IN token | 62 to 67 | 62 to 67 | 5 to 10 (scan locked to SOF) | USB + our phase |
| **Key at its actuation point to the host** | **775 to 835** | **630 to 720** | **about 230 (200 at 16,000 scans/s)** | |

Physics and USB in the floor: the RC's 48 us, the ADC's 46 us scan, one report a microframe. Everything else is
ours. **The aim (half under 100 us into the FIFO, all under 150) is not met by this round**: it needs the first
row below.

**What is left, in the order of what it buys** (none done here; each needs the board to prove it):

1. **A key edge's pass that only does the pressed key's work: about 240 us.** The stages after the engine are
   written as walks over all 76 keys and run from 16 KB of flash through the 8 KB instruction cache (3.2 cycles
   an instruction on a key edge, by the readings: cache misses, not arithmetic). Instruction counts alone do not
   get there (this round: 12 % fewer); a pass has to *not run* the stages a plain key cannot touch (the Fn + Space
   gesture, the radio's chords, the steno filter outside steno, key modes without a raw key, the Fn light, mouse,
   knobs) and hand the report over before the power plan and the typer. Every one of those needs its own "would do
   nothing for this key" condition, held against the full walk in `hands/tests/rest.rs` (a third side next to the
   resting and the never-resting one). The two new numbers on page 9 say which half to start with.
2. **Decide on the newest sample: 125 us.** With `FILTER_SHIFT` 1 the filtered value is exactly one sample
   behind a moving key, and the newest raw reading is `2 * f[n] - f[n-1]` (no second conversion: the front end has
   both). Read on this board (`lykboard-calib status`): spans 1,390 to 1,670 LSB, rest noise 15 to 25 LSB peak to
   peak (sigma about 4). The rapid-trigger step is 6 % of travel, about 90 LSB, and the actuation point 40 %, about
   600 LSB from rest: a decision on the raw reading sees sigma 4 instead of 2.3 against thresholds of 90 and 600,
   so noise cannot chatter either way. What the filter still buys is a single-sample glitch: it takes 180 LSB to
   let go of a held key through the filter and 90 without. No such glitch is in any reading so far, but the noise
   of a *held* key is unmeasured on this board (`held-noise-unmeasured` on every key): measure that first
   (`lykboard-bench noise` at rest and held, the longest peak to peak), then feed the engine's rapid trigger the
   lead value and keep the filtered one for the stick, the knobs, the stream and the learner. Not written: it
   changes when every key actuates, in the ITCM's hottest loop, and should not go in blind.
3. **The scan locked to the host's frames: about 50 us**, once a key edge's report is ready at a steady time after
   its scan (today it moves by more than a microframe from press to press, so there is no phase to hold). The
   timer makes it one register (a period one tick longer or shorter); `common/src/sof.rs` is the controller.
4. **The scan task above the other tasks: 22 us mean, about 100 worst** ("the scan task running after the
   timer's word"): the brain's and the LED task's polls run to their end first. Needs the shared state behind a
   lock that an interrupt-level executor may take.
5. **16,000 scans a second: 31 us** once 2 is in (93 before it). Two scans are 99 of 125 us of ADC time and 28 us
   of interrupts; the second one could only be merged (filter and learner, 10 us). Every time constant counted in
   scans would move. Last.
6. **Cold code from the flash's other bus** (an experiment, not a plan): the F7 reads its flash through the AXI
   bus behind the 8 KB cache (as now) or through the ITCM bus at 0x0020_0000 with the ART accelerator's prefetch,
   which hides the wait states for code that runs straight on. Whether a key edge's cold pass is faster there is
   one linker-script change and one reading on the board; RM0431 3.3.2 has to be read first (not read here).

**What one flash shows** (`lykboard-calib diag`, with keymux running, the WebHID page connected and nobody typing, then typing): "passes ...
in full" near 0 % at rest (22.8 % before); "merged" standing still at rest; the key edge line's "sample" at 55 to
65 us; the histogram's bulk moving from `<600` to `<400`; the new line "of keys ... of keymap ...". If "in full"
stays high at rest, something else touches the shared state: `usbmon` by command byte finds it, as here.

## Round eight: a key's report first, the newest reading, the host's frames; the floor term by term (2026-12-30; host-tested, never run)

Three of round seven's five are written. None has run on the board; every number marked "expected" is arithmetic
from round seven's readings and from the host's counts.

- **A key edge's report goes first** (`common/src/early.rs`, `edge_first` in `app/src/main.rs`). Round seven's first
  row asked for stages that each skip the keys they cannot touch. What is done instead needs no stage rewritten: on a
  pass that a key made run in full, the part its report depends on (the keyboard's switch and clock, the presses and
  releases of the keys the engine moved, `Keyboard::reports`, the engine's taps) runs right after the gate and the
  report is handed to its interrupt executor at once; **the full walk then runs as before on the same pass**, on a
  keyboard that already has the keys (it is told there was an edge, does not tick the clock twice, reads the layers
  for the Fn light as they were), builds the same report, and that one is not sent again. The latency loses the two
  long stages and "out"; the pass costs what it cost.
  It only happens when no stage before the keymap could change the keys and none after it the report, each an
  explicit condition: the last pass in full was **quiet** (calm but for its keys: `Rest::quiet_at`, same probe),
  not calibrating, not the boot protocol, not dry, **not the steno profile** and steno not still running after it
  (`ScanKeys::passes_keys`), no steno state touched, no stroke asking to leave, the typer with nothing to type
  (`Typer::rests`), knobs idle, the radio's keys calm, the host not suspended, no measurement mode, Fn up and not
  just let go, no raw-mode key pressed, and nothing but keyboard usages came of the keys (no event, toggle, mouse
  or knob key, the consumer usage and the bootloader key as they were). Otherwise the pass is round seven's.
  `hands/tests/rest.rs`: a board that does this against one that never rests and never does, 37 sessions of the
  rest tests' random fingers and outside events plus keymaps with home-row mod-taps, tap dances, a one-shot, held,
  toggled and go-to layers, keymap SOCD, keys with modifiers, a command key and depth binds (5.5 million passes):
  every output and every state the same pass by pass, and every report that went first is the report its pass ends
  with. Outside steno and the boot protocol 82 % (typing) and 78 % (gaming) of the key edges' reports go first, 55 %
  with a mod-tap keymap; the rest are keys landing within a pass or two of another, keys under Fn, and whatever
  has a mod-tap or tap dance on the clock.
- **A key moving faster than its noise is read where it is** (`Frontend::set_lead`; **off by default**, `lykboard-calib
  diag lead on` turns it on in RAM). **Since the review of the same day only its press**: as first written a fast
  press that led put rapid trigger's deepest point at the reading's own, and a key that stopped and rebounded could
  be let go and pressed again. Releases, and every point rapid trigger measures from, are the filtered travel's now
  (`firmware/docs/wasd-latency.md`, 1: what that costs a release, and the rebounds it was simulated on). The travel
  is the reading's own when the reading is further from the filtered value than the key's noise band
  (`KeyCal::noise` or `noise_bottom`, peak to peak, at most a third of the key's smallest step in force), the
  filtered one's otherwise. The filtered value holds half the
  reading, so the two are half the reading's step apart: noise of the calibrated band puts them at most half a band
  apart, and a still key **is** the filtered key. `common/tests/lead.rs`: 400,000 scans of 76 keys at rest, at the
  bottom and at every depth in between, at 1 and 1.5 times the worst key's noise (24 LSB peak to peak, the owner's
  board): not one scan on which a travel or an output differs from the filtered board's, so nothing is added where
  there is no chatter now. Presses and releases at 3 to 120 LSB a scan: the same edges, never later, the presses 0.85 to 1.0
  scan earlier once the key moves faster than its band a scan (the noisiest key: its travel in under 8 ms; the
  quietest, 9 LSB: under 20 ms), nothing below. A reading leads only when the one before it was beyond the band on
  the same side, so one reading that is off goes through the filter as ever: it takes the same glitch as before to
  let go of a held key (109 LSB in gaming, 163 in typing; without that rule 55 and 82), and the gain starts at
  about 1.7 bands a scan. Off in the steno profile (strokes are judged by depth and speed as tuned). Rest tracking, the learner and
  the spring timing read the filtered value as before (tested).
- **The scan can follow the host's frames** (`app/src/sof.rs` `follow`, **off** unless `lykboard-calib diag sof on`).
  The OTG interrupt stamps each start of frame (8,000 interrupts a second while on), `SofLock` tracks them, the
  place in the microframe where the host took the last keyboard report is the token's, and the timer period that
  begins with each scan is made up to 1 % shorter or longer (by the timer's interrupt, `sampler::scan_started`; a pass
  ends too late for it, `firmware/docs/wasd-latency.md`) so that a key's report is in the FIFO 20 us before the token. `common/tests/sof.rs`: steered once a pass,
  with late passes, 100 ppm between the clocks: within 1 us of its place. Not on by default: the token's place, the
  stamp's latency and the spread of a key edge's pass are all unread on a board.
- **The report is built from the usages that are down** (`OutQueue::down`: word by word, set bit by set bit). It
  walked all 256 usages on every rebuild: 2,400 of the 4,750 instructions of a report that goes first, and as many
  of every full pass.
- **Not done: 16,000 scans a second.** Every time constant counted in scans would move, and a second scan a period
  leaves 33 us of 125 for everything else; worth 31 us on average. **The scan task above the other tasks** (22 us)
  is not done either.

**The budget of a key press, line by line** (means, us; "round seven" is its expected column; "now" is expected,
not read; the last column is the page that shows it after one flash):

| Stage | Round seven | Now, expected | On the board |
|---|---|---|---|
| Per-key RC | 48 | 48 | - |
| Wait for the next scan | 62 | 62 | - |
| Filter lag | 125 | 125 (with `diag lead on`: 0 for a key faster than 1.7 noise bands a scan) | page 10 "newest reading": off; on: visits > 0 while typing, 0 at rest |
| Scan start to its last key filtered | 55 to 65 | 55 to 65 | key edge "sample" |
| Engine, gate | 24 | 24 | key edge "engine" |
| Keys + keymap + out | 230 to 330 | about 35: the keymap's press and the report, 2,310 instructions on the host (`hands/examples/first_cost.rs`, `perf stat`) at the 3.2 cycles an instruction of a cold key edge; 11 if it ran warm | page 10 "after the gate" |
| **Scan start to the USB FIFO** | **330 to 420** | **125 to 135** | page 10 histogram: the bulk under 130 or 150 |
| Wait for the host's IN token | 62 to 67 | 62 to 67 (about 24 with `diag sof on`) | latency "taken by the host" less "in the USB FIFO" |
| **Key at its actuation point to the host** | **630 to 720** | **425 to 440 as flashed** (385 to 400 with `diag sof on`; 300 to 315 for a fast press with `diag lead on`, 260 to 275 with both) | |

So as flashed the board should be about level with the 0.4 ms measured for a Wooting 80HE, and under it with the
frames followed or with a press fast enough to lead (both off until tried), **if the board shows these numbers**;
until page 10 is read this is arithmetic. The reports that do not go
first (steno, Fn, a mod-tap undecided) are round seven's 630 to 720.

**The floor, term by term** (what no firmware removes on this board without predicting; mean and worst):

| Term | Mean | Worst | Source | Who could remove it |
|---|---|---|---|---|
| Sensor (SC4702) | 0.6 us | 0.6 | 250 kHz bandwidth, `pcb/README.md` 5.3 | the part |
| Per-key RC, 2.2 k x 22 nF | 48 us | 48 (a ramp's lag is tau; a step's 10 to 90 % is 106) | tau = RC = 48.4 us, `pcb/README.md` 5.2 | the board (a smaller C: more noise); firmware only by undoing the filter in arithmetic, at a noise cost |
| Wait for the next scan | 62 at 8,000 scans/s, 31 at 16,000, 20 at 25,000 | 125 / 62 / 40 | a key crosses its point at any time in the period: T/2, T | firmware picks the rate; the ADC caps it |
| The scan: 8 select states x (settle + 4 conversions on the longest ADC) | the key's own state to the scan's end: 23 on average, then the last key's filter step | 46 | a conversion is sampling + 12 cycles (RM0431, ADC timing); 15 + 12 cycles at 27 MHz = 1.0 us; fADC 36 MHz max and 108 MHz / 4 = 27 is the divider under it; 15 cycles is the shortest that Equation 1 allows the source (DS11853 Table 67); 10 inputs on 3 ADCs: 4 / 3 / 3 | the ADC; firmware has 1.0 us of settle (floor 0.15) and 0.65 us of interrupt a state: 46 to about 33 |
| After the scan: engine, the keymap's press, the report, its write | 55 to 75 expected now | about 150 (cold) | round seven's readings, `first_cost` | firmware: about 20 if all of it ran from the ITCM |
| The host's IN token, bInterval 1 | 62 unlocked; the margin (10 to 20) locked | 125 unlocked; the margin, or margin + 125 for a report that misses | one transaction a 125 us microframe: USB 2.0 5.7.4 (period 2^(bInterval-1) microframes) and 5.9.2 (high bandwidth adds bytes, not earlier ones) | nobody; firmware picks the phase |
| The IN transaction | 3 us | 3 | token 4 bytes, DATA 32 + 4, handshake 2 at 480 Mbit/s, plus turn-arounds | USB 2.0 |
| The host: controller interrupt, HID stack | outside the board (xHCI moderation is typically 50 to 250 us) | - | not measured here; it is in every keyboard's figure | the PC |

Sum on this board at 8,000 scans a second with the scan locked: 48 + 62 + 46 + 20 + 15 + 3 = **about 195 us**
(worst about 330 with the report always in time). At 16,000: about 165. With the shortest settle, 25,000 scans a
second and everything in the ITCM: about 130 to 140. That is the floor of **real delay**: what is left when
nothing is guessed. Below it a keyboard has to report a press before it has seen the key at its point
(prediction), which is a different thing and is kept apart wherever it is counted.

**One flash shows** (`lykboard-calib diag`, typing in the typing or gaming profile): "report first on: N key reports
... (0 the walk then replaced)", its histogram's bulk under 130 or 150 us, "after the gate" 30 to 40; "newest
reading off" (after `diag lead on`: "K key visits" growing while typing and standing still at rest, and no doubled
letters after hard presses); the latency line's "taken by the
host" about 65 us after the FIFO. **If something is wrong:** `diag first off` (every report at its pass's end, as
round seven); RAM only, back at the next power-up. A "replaced"
count above 0 names a condition of `early` that is wrong: the board still sends the right report (the walk's), a
125 us to 400 us glitch of the wrong one before it. Then `diag sof on`, typing: "host's frames on, in lock", the
three places in the microframe, and "taken by the host" less "in the USB FIFO" near 24.

## Ceilings: what limits the scan rate and the latency (2026-12-29; arithmetic from the datasheets, not measured)

| Stage | Now | Floor on this board | Whose limit |
|---|---|---|---|
| Sensor (SC4702, 250 kHz bandwidth, `pcb/README.md` 5.3) | about 0.6 us | the same | physics / the part |
| Per-key RC, 2.2 k x 22 nF: tau 48.5 us, corner 3.3 kHz, 10-90 % 106 us (`pcb/README.md` 5.2) | a moving key reads 48.5 us late | the same (other R and C: a board change, and more noise) | the board |
| Wait for the next scan | 0 to 125 us, 62 on average at 8,000 scans/s | 0 to 40 us at 25,000 scans/s (below) | our choice of rate |
| The scan: 8 states x (1 us settle + 4 x 1.0 us conversions on the longest ADC) | 44 to 50 us (49 read on the board, by the loop) | 8 x 5 = 40 us as configured; about 19 us with 3-cycle sampling and a 150 ns settle (untested, the 22 nF bucket would have to hold the reading) | the ADC: 27 MHz clock (36 MHz max, not reachable from 108 MHz), 12 bits |
| Digital filter (`FILTER_SHIFT` 1: half the step a sample) | a moving key lags one sample: 125 us | 0 with the filter off (noise then decides the thresholds) | our code, a feature |
| Pass, no key edge | 46 us read on the board | - | our code |
| Pass with a key edge (`full_stages`, 16 KB from flash through the 8 KB instruction cache) | 185 us mean, 482 longest, read on the board | a few tens of us if it ran at the ITCM's cycle an instruction | our code |
| Wait for the host's IN token | 0 to 125 us, 62 on average | 0 to a few us if the report is ready just before the token every time | USB + our phase |
| USB 2.0 high-speed interrupt endpoint, bInterval 1 | one report a 125 us microframe: 8,000 a second | the same | USB 2.0 (5.7.4: period 2^(bInterval-1) microframes; 1 is the least) |

- **Scan rate.** The ADCs could scan the 76 keys 25,000 times a second as configured (40 us a scan), about 50,000
  with the shortest sampling. The keys cannot use it: the RC in front of each input has its corner at 3.3 kHz and a
  noise bandwidth of 5.2 kHz, so readings closer together than about 100 us are mostly the same reading of the key
  (only the ADC's own noise differs), and the host takes 8,000 reports a second whatever the board does. What a
  faster scan would buy is latency, not rate: at 16,000 scans a second the wait for a scan and the filter's lag both
  halve (62 + 125 us on average down to 31 + 62). It is **not switched on**: every time constant of the front end is
  counted in scans (`SCAN_HZ`: the filter, the drift followers, the learner's spring timing), the knobs and the
  mouse step once a scan, and whether the filter still holds the noise at twice the rate is a measurement on the
  board. The ring and the merge are what it would use: a second scan a period, merged.
- **USB.** A high-speed interrupt endpoint is served once a microframe at bInterval 1; nothing in USB 2.0 is
  faster. A high-bandwidth endpoint (USB 2.0 5.9.2, up to three transactions in one microframe) carries more bytes
  in that microframe, not earlier ones: the extra transactions follow the first directly, and a HID driver's
  transfer ends with the first report, so it would not bring a report sooner (by the specification; not tried on
  Linux or Windows). What the host does after the transfer (the controller's interrupt moderation, the HID stack)
  is outside the board.
- **Report on the next microframe.** A report waits 0 to 125 us for its IN token because the scan's timer and the
  host's frames are two clocks. The timer makes locking them a matter of one register (a period one tick longer or
  shorter, 4.6 ns); `sof_lock` is the old loop's version of it and stays off. Not done here: with a key edge's
  pass at 185 to 480 us the report's moment moves by more than a microframe from one press to the next, so there
  is no phase to hold yet; the full pass comes first, and the token's place in the microframe has to be read on the
  board (`diag`'s "taken by the host" minus "in the USB FIFO" is that wait, now measured).
- **Since round eight** the floor is taken term by term, mean and worst, with what only a board change removes: "Round
  eight", above.
- **Press to host, on average, by this arithmetic:** RC 48 + scan wait 62 + filter lag 125 + scan start to report
  about 250 (a key edge) + token wait 62 = about 550 us after the key reaches its actuation point. Physics and USB
  in that: the RC's 48 us and the one report a microframe. The rest is our code and our choices; the largest are
  the full pass (185 us and more), the filter's sample of lag (125) and the two unlocked waits (62 each).

## Fault visibility, SOF lock and suspend (2026-12-18; host-tested, never run)

- **`lykboard-calib diag`** (also the end of `status`, and a `board_diag` section in `lykboard-bench scan`): vendor
  command `Diag` 0x53, two pages with a layout version byte, protocol 7. Counters: timeouts per ADC, DMA restarts,
  late scans (begun more than half a period late), longest scan, reports replaced before USB sent them; page 4 (the
  scan loop: real scan rate, missed slots of the period grid, the longest late start, per-phase longest and mean
  times) and page 5 (each executor task's longest poll and polls of 50 us or more, `lykboard_board::tasktime`), added
  2026-12-29: late scans alone never counted a loop whose work ran past its period; page 6 (`DiagPass`, the same
  day): passes that rested and that ran in full, the engine phase of each kind and its parts, the LED task's longest
  stretch between two awaits, and what the CPU runs on (clock by the PLL and by the cycle counter against the timer,
  flash wait states, the caches on or off and their sizes); page 7 (`DiagRest`): a rest pass part by part; page 8 (`DiagSampler`): the scan's timer and the report latency
  (round five). Boot readings:
  self-test word (`common/src/diag.rs`), reset cause (the bootloader leaves what it read from RCC_CSR in the reserved
  RAM word `RESET_CAUSE_ADDR`, because it clears the flags at every reset), 3V3A from the internal reference, stack
  high-water mark (painted at boot, walked on request in 2 KB slices that yield to the scan), OTG core ID / PHY / speed once the host
  configures the device, SOF-lock state, suspend counts, flash-save stall (`last`, `longest`: the answer to hardware
  gate 6 and 11's "time it").
- **`sof_lock`** (cargo feature, off): `common/src/sof.rs` is the pure controller; `board::usb` stamps each SOF in the
  OTG interrupt (feature `sof`, 8 kHz interrupt, re-armed every scan because the Synopsys driver rewrites GINTMSK);
  `app/src/sof.rs` waits for the target with a coarse timer and a spin on the cycle counter. Falls back to the plain
  ticker when scans fail (`ScanHealth`). On the wireless board only at the full-rate tier with the sensors on.
- **Suspend policy** (`common/src/suspend.rs`): `keep` (default) or `gate` (wireless board; `lykboard-calib diag
  suspend gate`, RAM only). Cannot meet 2.5 mA: see `docs/STATUS.md` 2.5.
- Flash sector map: `common/tests/flash_layout.rs` now compares `SECTORS` with the erase sectors in the stm32-metapac
  device data (4 x 16 KB, 64 KB, 3 x 128 KB, write size 16) and checks that the bootloader, the two store sectors and
  the app are sector-aligned, in order and disjoint (`flash_layout::layout_consistent`, also run by the self-test).
  RM0431's own table is still unread.

## Hardware gate: nothing below has been tested

Order matters: 1 decides whether the MCU stays.

1. **USB HS on the internal PHY**, STM32F723E-DISCO first (it also has a 25 MHz HSE): `board::usb` PHY bring-up
   (OTGPHYCEN, ULPI clock, USBPHYC LDO/PLL/tune for 25 MHz), HS chirp, enumeration at 480 Mbit/s, suspend/resume,
   device-qualifier. On a full-speed fallback bInterval 1 means 1 ms.
2. **8 kHz**: host polls every 125 us (usbmon or an evhz-style tool), reports keep up (`hid_task` waits on each IN).
3. **Clocks**: 25 MHz crystal starts (load caps estimated), PLL 216 MHz with overdrive, 48 MHz PLLQ.
4. **Scan time and settling**: PE10 and `lykboard-calib info`; 48 us assumes a guessed 1 us per-step overhead; the 1 us
   settle (need about 150 ns), DMA NDTR polling, ADC/DMA recovery, crosstalk (off until measured on the spares), and
   whether the busy-wait scan (48 of every 125 us in thread mode) starves USB.
5. **ADC levels**: rest level and swing, `MIN_SPAN` (200 LSB), clipping and rest-noise thresholds, filter shift,
   rapid trigger settings: all starting values.
6. **Flash**: sector map (stm32-metapac, not the RM), embassy F7 erase/write on sectors 2-3, CPU stall during a
   16 KB erase (`lykboard-calib diag` `saves` line after a `profile save`: expected a few hundred ms, unmeasured), the store surviving a DFU update, power cut during a save (host-simulated only).
7. **DFU**: DETACH -> reboot -> bootloader, dfu-util download, deferred vector-table write, self-reset after
   manifestation, sector erases (up to about 2 s for 128 KB, sectors 5-7) inside a DNLOAD transfer under dfu-util's
   timeout.
8. **Bootloader entry**: RAM request word surviving a system reset, R1C1 read at reset with floating selects
   (pull-downs), thresholds (calibrated 50 % travel; uncalibrated > 600 LSB from mid-scale, a guess), jump into the
   app (VTOR, stack, peripherals in reset state).
9. **HID**: boot protocol in BIOS/UEFI, NKRO descriptor on Linux/Windows/macOS, consumer keys on the desktop.
10. **Power**: board declares 500 mA; real draw unmeasured.
11. **Profiles, SOCD, keymaps (protocol 5)**: commands 0x40-0x4C and 0x61-0x6C on the real interface; the save
    stall (one 16 KB erase) and whether host and USB survive it; added per-scan time (keymap tick every scan,
    `lykboard-calib info`); default gaming/steno values; SOCD and mod-tap feel; events (0x70-0x72) reaching keymux;
    the recovery combo; keymux driving the protocol. Device side host-tested only (`common/tests/{service,
    switching,keyboard,keymaps,store}.rs`, `keyengine/tests`).
12. **Scan vs USB, suspend, bring-up** (2026-11-29 audit): measure `report_latency_us` and start jitter before
    aligning the scan to SOF; the 2.5 mA suspend limit cannot be met (sensors about 53 mA, CPU about 90 mA): check the port
    stays powered and remote wakeup works, both policies (B13a); scope PE10 (TP11) for a steady 125 us period and an about 48 us pulse, none
    missing or stretched; `lykboard-calib diag` clean (timeouts, restarts, late scans, drops, self-test, OTG core ID and
    PHY: `docs/bringup.md` B9a); `lykboard-bench scan` shows `missed_scans` 0; then the `sof_lock` comparison (B9b).
13. **Measurement mode and `lykboard-bench`** (`docs/benchmarking.md`): commands 0x50-0x52 on the real interface, the
    drain rate the USB round trip allows (how low `--decimate` can go), the enabled mode's scan cost, the DWT counter
    as time base, and every test protocol there (noise, sweep, repeatability, polling, latency with the jig).
    Analyses tested against a simulated board only (`--selftest`).

Also untested: WASD/stream/mouse endpoint and FIFO budget (`docs/hid-profiles.md`).

## License

GPL-3.0-or-later. No libhmk code was ported; HID usage values and the PHY register sequence are facts from the USB
HID Usage Tables and ST's documentation and sources.
