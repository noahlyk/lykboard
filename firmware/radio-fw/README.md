# radio-fw: the two nRF52840 firmwares

Two crates, one chip family, own workspace (the F723 workspace and this one would clash on `critical-section`):

| Crate / binary | Chip and board | What it does |
|---|---|---|
| `keyboard` / `lykboard-radio` | E73-2G4M08S1C (U800) on the keyboard board (rev C), 32.768 kHz crystal, VDD = VDDH = 3.3 V | BLE HID (three bonded hosts, one live: `../docs/multihost-design.md`) or the 2.4 GHz link, driven by the F723 over UART (`radio-link`) |
| `receiver` / `lykboard-receiver` | Fanstel BC840M (U1) on the dongle, board v3 (`pcb/receiver`) | 2.4 GHz link in, USB HID (keyboard, consumer, mouse, gamepad, vendor) out |
| `nrf` | both | PHY, settings pages, bootloader glue (image header, trial-boot confirmation, staging partition) |
| `bootloader` / `lykboard-boot`, `lykboard-boot-dfu` | both (keyboard: first; dongle: second, with USB DFU) | embassy-boot swap, signed images, rollback counter |

Built 2026-12-18 (rustc 1.100.1, embassy-nrf 0.11, nrf-sdc 0.4, trouble-host 0.8): **compiled, linted, never run on a chip.**
Sizes and what is only read: `../BUILD-STATUS.md`. Pin maps are checked by `cargo test -p lykboard-radio-link --test
pinmap` (keyboard against `pcb/kicad/netlist.md` and the E73 symbol, dongle against `pcb/receiver/fab/netlist.md` and
`pcb/receiver/tools/check.py`'s pad audit).

## The 2.4 GHz link, as built (2026-12-18, `wireless-fw-perf`; simulated only)

- **Dongle** (`receiver/src/main.rs`, `radio_task`): at start and when it has been alone for a minute it measures the 40 candidate channels (`Phy::energy`: the
  receiver listens, RSSI sampled 40 times, busy at -75 dBm or stronger; about 120 ms, the radio is deaf meanwhile), picks the 4 quietest as its map
  (`radio_link::channels`), and after each answer sent while nothing has been typed for 1.5 s it measures one more channel for 3 ms.
  It never hops while the keyboard is silent. The sampling time and the threshold are **assumptions** (`Phy::energy` says so).
- **Keyboard** (`keyboard/src/esb.rs`): sends where the dongle last answered, learns the map from the answers, and walks the map and sweeps the 40 candidates
  when it loses it. The transmit power is the settings value; `TX_AUTO` (`radio_link::txauto`) raises it while the link loses packets and is **off**.
- **Settings**: `lykboard_nrf::store` (`load`, `save_blocking`) and the keyboard's BLE path save through `radio_link::settings`.
- What it does under interference and what it costs: `docs/wireless-sim-report.md` (before and after), `docs/wireless.md` 2.1.

## Build

One firmware per cargo invocation: the keyboard's `nrf-mpsl` installs its own critical section (u32 restore state, MPSL
aware), the receiver uses cortex-m's single-core one (bool); in one build `critical-section` refuses both.

```
cd firmware/radio-fw
export CARGO_TARGET_DIR=$HOME/.cache/tmp/fw-target/radio     # outside the repo and not /tmp (tmpfs)
CARGO_BUILD_JOBS=4 nice -n 10 cargo kb          # = build --release --locked -p lykboard-radio-keyboard
CARGO_BUILD_JOBS=4 nice -n 10 cargo rx          # = build --release --locked -p lykboard-receiver
cargo kb-clippy && cargo rx-clippy              # -D warnings
cargo bl    && cargo bl-rx                      # bootloaders: keyboard (no USB), dongle (USB DFU)
cargo bl-clippy                                  # both, -D warnings
cargo fmt --all --check
```

Images (any objcopy that knows ARM; `rust-objcopy` from `rustup component add llvm-tools` also works):

```
T=$CARGO_TARGET_DIR/thumbv7em-none-eabihf/release
arm-none-eabi-objcopy -O ihex   $T/lykboard-receiver lykboard-receiver.hex
arm-none-eabi-objcopy -O binary $T/lykboard-receiver lykboard-receiver.bin
arm-none-eabi-size $T/lykboard-radio $T/lykboard-receiver
```

No binaries are committed (the repo has no `firmware/dist`, and `target/` is ignored). There is no defmt and no RTT:
nothing logs, a panic or HardFault resets the module. `.cargo/config.toml` sets the target, the `probe-rs run` runner
and the aliases; the linker scripts come from each crate's `build.rs` (not RUSTFLAGS: a RUSTFLAGS in the environment
replaces config rustflags).

## Flash map and bootloader

Both chips run behind the same bootloader layout (`radio_link::layout`, one source: the three `memory.x` files are
checked against it by `cargo test -p lykboard-radio-link`):

| Region | Range | Size | Use |
|---|---|---|---|
| bootloader | `0x0000_0000` to `0x0000_6000` | 24 KB (uses 3.8 KB; 12.5 KB in the dongle's USB DFU build) | `lykboard-nrf-boot`: swaps, starts the app |
| state | `0x0000_6000`, one page | 4 KB | embassy-boot swap progress and magic |
| active | `0x0000_7000` to `0x0008_2000` | 492 KB | the app; vectors at `0x7000` (the bootloader sets VTOR), image header at `0x7100` |
| dfu (staging) | `0x0008_2000` to `0x000F_E000` | 496 KB (active + one page, the swap needs it) | the new image arrives here, then is swapped in |
| settings | `0x000F_E000`, `0x000F_F000` | 2 x 4 KB | pair key, three Bluetooth bonds and the live slot, mode (`lykboard_nrf::store`, record version 2, 224 B; a version 1 record loads as slot 0): A/B pages with a sequence number and a CRC, a save writes the page that does not hold the newest good record (`radio_link::settings::{load, save}`); records written before (zeros in the sequence bytes) still load |
| RAM | `0x2000_0000` | 256 KB | stack from the top |

No MBR and no SoftDevice (the keyboard's BLE is the SoftDevice *Controller* linked into the app). UICR is not touched
by the bootloader: the app's `embassy_nrf::init` still writes `PSELRESET` and `NFCPINS` on the first boot of a blank
UICR (a UICR write survives the swaps; the bootloader never calls `init` on the boot path, so no peripheral is left
running when the app starts).

**Why embassy-boot-nrf (decision).** Options: (a) a custom copy-from-staging bootloader, (b) embassy-boot's swap.
(a) is smaller still but a copy leaves nothing to go back to: a new image that boots and then misbehaves cannot be
undone, and a power cut during the copy leaves a half-written active image until the copy is redone. (b) swaps
page by page with progress in the state page (a power cut resumes on the next reset), boots the new image once
("trial boot") and swaps back at the next reset unless the app called `mark_booted` (both apps do after 5 s), and is
what the embassy ecosystem uses on this chip (`embassy-boot-nrf` 0.12 matches the `embassy-nrf` 0.11 already here;
`embassy-boot` 0.7 documents the swap as power-fail safe and tests swap and revert; power cuts inside it are not tested here or by it). Cost: staging = active + 1 page, so about half of the 1 MB each: with
the keyboard app at 208 KB and the dongle at 38 KB that is 2.4 x and 13 x headroom. Signature check: Ed25519 over the
SHA-512 of the image (`salty`, `embassy-boot`'s `ed25519-salty`): in the dongle bootloader (12.5 KB with the USB stack
and `salty`, against 3.8 KB without) and in the keyboard app, which checks before it asks for the swap, so its
bootloader stays 3.8 KB.

**Sizes** (release, 2026-12-18, `objcopy -O binary`; flash % of 1 MB, RAM = `.data` + `.bss`):

| Image | Flash | % of 1 MB | % of its partition | RAM |
|---|---|---|---|---|
| `lykboard-boot` (keyboard bootloader) | 3,848 B | 0.4 | 16 % of 24 KB | 472 B + a 4 KB page buffer on the stack |
| `lykboard-boot-dfu` (dongle bootloader, USB DFU) | 12,496 B | 1.2 | 51 % of 24 KB | 1,888 B + 4 KB on the stack |
| `lykboard-radio` (keyboard app) | 212,480 B | 20.3 | 42 % of 492 KB (43 % of staging) | 24,096 B = 9.2 % of 256 KB |
| `lykboard-receiver` (dongle app) | 38,384 B | 3.7 | 7.6 % of 492 KB | 4,444 B = 1.7 % |

(The keyboard app grew 15 KB: the signature check, the update receiver, the image header.)

Multi-host Bluetooth (2026-12-19, same build): `lykboard-radio` 222,136 B flash and 25,432 B RAM (+8,728 B and +744 B over `wireless-final`), `lykboard-receiver` 42,936 B and 4,812 B (+860 B, +80 B), bootloaders unchanged. Never run.

## Signed images

An update image is the app `.bin`, padded with `0xFF` to a multiple of 4, then a 64-byte signature: plain Ed25519 over
the 64-byte SHA-512 of the padded app (what `embassy-boot` verifies). Inside the app, right behind the vector table
(`meta.x`, `lykboard_nrf::image_meta!`), sits a 16-byte header: `LYKMETA1`, a release counter (`radio_link::image::RELEASE`,
bump it for every image you ship) and the device kind (keyboard or dongle). The signature covers the header, so:

- an image for the other device is refused (`WrongKind`);
- an image with a lower release counter than the running one is refused (`Rollback`; equal is allowed, a re-flash);
- an unsigned or wrongly signed image is refused and nothing is swapped.

The update public key is `radio-fw/keys/update.pub`; the matching private seed is **not** in the repo (the owner's is `~/.config/lykboard/update.seed`, mode 600; generated 2026-12-18 with `lykboard-calib radio keygen`). **Back the seed up** (password manager or an encrypted drive): losing it means flashing new keys by probe. To rotate: `lykboard-calib radio keygen <new seed path>`, copy its `.pub` over `radio-fw/keys/update.pub`, rebuild and flash the bootloaders by probe (images signed with the old key are then refused).

```
# build, then make an image (arm-none-eabi-objcopy as above)
arm-none-eabi-objcopy -O binary $T/lykboard-radio    kb.bin
arm-none-eabi-objcopy -O binary $T/lykboard-receiver rx.bin
lykboard-calib radio image kb.bin --kind keyboard --key ~/secret/lykboard-update.seed -o kb.lykimg
lykboard-calib radio image rx.bin --kind dongle   --key ~/secret/lykboard-update.seed -o rx.lykimg
lykboard-calib radio verify kb.lykimg                      # against the built-in public key
```

## Updating without a probe

| Device | Command | What happens |
|---|---|---|
| keyboard radio module | `lykboard-calib radio update keyboard kb.lykimg` (keyboard on USB) | the F723 relays vendor reports `0xE7` over the UART: `Enter` resets the module into update mode (no radio stack, UART and flash only), `Begin` erases the staging area, 52-byte chunks stream in a 4-chunk window, `End` checks the CRC-32, `Activate` checks header and signature, writes the swap request and resets; the bootloader swaps and starts the new image |
| dongle | `lykboard-calib radio update dongle rx.lykimg` (or `dfu-util -e`, then `dfu-util -d 1209:0004 -D rx.lykimg`) | the app's runtime DFU interface or the vendor command `ENTER_DFU` (`0xE8`) writes the DFU request and resets into the bootloader, which enumerates as `1209:0004` and checks header and signature before the swap. Windows needs a WinUSB/libusbK driver for `1209:0004` (no MS OS descriptor is sent); `tools/50-lykboard.rules` has the udev line |

**Failure modes**

| What goes wrong | Result |
|---|---|
| link lost mid-transfer (cable pulled, host tool killed) with the module still powered | the module keeps its place for 60 s; run the same command again: `Begin` with the same image resumes at the reported byte, no erase |
| module loses power mid-transfer | only the staging area is half written; the app and settings are untouched. Run the command again: it erases and starts over |
| bad chunk (CRC-16), lost, duplicated or reordered | not written, answered with the byte still wanted; the sender goes back after 300 ms |
| image CRC wrong, truncated, wrong device, older release, bad signature | refused before any swap request; the running app keeps running |
| power loss during the swap | embassy-boot resumes it at the next reset from the state page |
| new image boots but crashes or resets within 5 s | the next reset swaps the old image back (trial boot). A new image that runs 5 s is confirmed |
| new image runs 5 s, is confirmed, but is bad in a way that only shows later | not detected: update again with a fixed image (the update path itself is in every image: keep it working) |
| dongle DFU started and nobody comes | after 120 s the bootloader leaves DFU mode and starts the app |
| dongle with an erased or broken app | the bootloader stays in DFU mode: `dfu-util` recovers it, no probe. The keyboard module has no such path (no USB wired): a broken active image with nothing staged needs the SWD probe |
| update mode entered but no host follows | the module resets back to normal mode after 60 s |

**The keyboard's module can be flashed by the F723 (2026-12-20, branch `swd-flash`; never run on a chip): `lykboard-calib radio swd-flash --dry-run`, then `radio swd-flash --bootloader <lykboard-boot> --app <lykboard-radio>`, `radio swd-recover` for a locked chip: `../docs/swd-flash.md`. The dongle can be flashed the same way through the keyboard's J800 pads (before U800 is fitted). The probe commands below stay as the fallback.**

**What the owner must do (probe, once per chip):** `erase --allow-erase-all` if locked, then flash the bootloader and
the app together, `reset` (commands below). After that, every update goes over USB. A new *bootloader* or a new *key* is
the one thing that still needs the probe (the bootloader does not update itself).

Everything in this section is host-tested (state machines, image format, signing, the vendor and UART encodings, the
loopback of the real host driver against the real receiver with a flash that loses power at every operation); **none of
it has run on a chip**: flash timing (an 85 ms page erase freezes the CPU), the swap on hardware, `salty` and the
`embassy-boot` swap on this chip, the USB DFU descriptors, `dfu-util` against the bootloader.

## SWD probe

Raspberry Pi Pico running Raspberry Pi's debugprobe firmware (CMSIS-DAP), or an ST-Link/J-Link, wired to the five pads
(3V3, DIO, CLK, RST, GND; keyboard J800, dongle underside pads TP1-TP5). Install: `cargo install probe-rs-tools --locked`
(**not installed on the development machine; the commands below are from probe-rs's documentation and have not been
run**). Chip name: `nRF52840_xxAA`. Check it with `probe-rs chip list | grep -i nrf52840`.

## First flash (per chip, once, with the probe)

A fresh module may be APPROTECT-locked; recover first (erases everything, including the UICR):

```
probe-rs erase --chip nRF52840_xxAA --allow-erase-all
```

Then the bootloader and the app, both (the ELFs carry their own addresses: bootloader at 0, app at `0x7000`), and run.
Dongle shown; the keyboard module uses `lykboard-boot` and `lykboard-radio`:

```
cargo bl-rx                                                     # bootloader with USB DFU (keyboard: cargo bl)
probe-rs download --chip nRF52840_xxAA --binary-format elf $T/lykboard-boot-dfu
probe-rs download --chip nRF52840_xxAA --binary-format elf $T/lykboard-receiver     # or lykboard-radio
probe-rs reset --chip nRF52840_xxAA
```

`cargo run` / the runner in `.cargo/config.toml` loads the app ELF only (at `0x7000`): the bootloader has to be on the
chip already. All **unverified**: `probe-rs` is not installed here.

**UICR.PSELRESET (the RST pad is P0.18).** P0.18 is a plain GPIO until `UICR.PSELRESET[0]` (`0x1000_1200`) and `[1]`
(`0x1000_1204`) both hold 18 (`0x12`, bit 31 clear = connected). Implemented: `embassy_nrf::init` (0.11, called first in
both firmwares; the crate feature `reset-pin-as-gpio` is *not* enabled) writes both words on the first boot of a blank
UICR and resets once, and warns (not visible: no logging) if the UICR holds something else, which only
`probe-rs erase --allow-erase-all` fixes. After the first boot the RST pad resets the chip. By hand, if you want it
before the first boot (**unverified**): `probe-rs write --chip nRF52840_xxAA b32 0x10001200 0x12 0x12`. The same boot
also writes `UICR.NFCPINS` (NFC antenna pins stay NFC, P0.09 / P0.10 unused on both boards).

Power on the dongle (board v3 power as designed: VDD = VDDH = 3.3 V from the AP2112K, the 5 V only on the VBUS pad):
the receiver sets `lfclk_source = InternalRC` (no 32.768 kHz crystal), `hfclk_source = ExternalXtal` (the module's own 32 MHz),
and leaves both DC/DC regulators off (REG0 unused with VDDH = VDD, REG1 in LDO mode); USB VBUS detection uses the
POWER peripheral's `USBDETECTED` event on the VBUS pad. The keyboard module has its crystal (`LfclkSource::ExternalXtal`).

## Checklist before the dongle is plugged into a PC for the first time

1. SWD: `probe-rs erase`, then `download` the bootloader and the receiver ELF, `reset`. LED fast blink = running with no
   pair key (the bootloader starts the app at once; with a blank active partition the dongle sits in DFU mode,
   `lsusb -d 1209:0004`).
2. Re-run once: the first boot reset itself for the UICR; confirm the RST pad now resets it (touch RST to GND).
3. Plug the dongle in: `lsusb -d 1209:0003` (VID 1209, PID `usb_ids::PID_RECEIVER` = 0003) must show a keyboard, consumer
   control, mouse, gamepad and a vendor HID. If enumeration is flaky, replace R2 / R3 (22 ohm) by 0 ohm links first.
4. Pair: hold the button (G1 / P0.30), send the 32-byte key with the vendor interface (`lykboard-calib`), LED goes steady
   for 1 s when the keyboard connects.
5. Keyboard module: `probe-rs download` `lykboard-boot` and the `lykboard-radio` ELF through J800, then power the board; the F723 talks to it
   over UART8 (`docs/wireless.md` section 9).

Forget the key: hold the button 5 s. Everything above that needs hardware is **unverified**: USB enumeration, radio range
and latency, pairing, power draw, whether the BC840M's PCB antenna works on the 11.4 mm board.
