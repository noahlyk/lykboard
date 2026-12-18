# radio-fw: the two nRF52840 firmwares

Two crates, one chip family, own workspace (the F723 workspace and this one would clash on `critical-section`):

| Crate / binary | Chip and board | What it does |
|---|---|---|
| `keyboard` / `lykboard-radio` | E73-2G4M08S1C (U800) on the keyboard board (rev C), 32.768 kHz crystal, VDD = VDDH = 3.3 V | BLE HID or the 2.4 GHz link, driven by the F723 over UART (`radio-link`) |
| `receiver` / `lykboard-receiver` | Fanstel BC840M (U1) on the dongle, board v3 (`pcb/receiver`) | 2.4 GHz link in, USB HID (keyboard, consumer, mouse, gamepad, vendor) out |
| `nrf` | both | PHY, settings pages |

Built 2026-12-18 (rustc 1.100.1, embassy-nrf 0.11, nrf-sdc 0.4, trouble-host 0.8): **compiled, linted, never run on a chip.**
Sizes and what is only read: `../BUILD-STATUS.md`. Pin maps are checked by `cargo test -p lykboard-radio-link --test
pinmap` (keyboard against `pcb/kicad/netlist.md` and the E73 symbol, dongle against `pcb/receiver/fab/netlist.md` and
`pcb/receiver/tools/check.py`'s pad audit).

## Build

One firmware per cargo invocation: the keyboard's `nrf-mpsl` installs its own critical section (u32 restore state, MPSL
aware), the receiver uses cortex-m's single-core one (bool); in one build `critical-section` refuses both.

```
cd firmware/radio-fw
export CARGO_TARGET_DIR=$HOME/.cache/tmp/fw-target/radio     # outside the repo and not /tmp (tmpfs)
CARGO_BUILD_JOBS=4 nice -n 10 cargo kb          # = build --release --locked -p lykboard-radio-keyboard
CARGO_BUILD_JOBS=4 nice -n 10 cargo rx          # = build --release --locked -p lykboard-receiver
cargo kb-clippy && cargo rx-clippy              # -D warnings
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

## Flash map assumed

| Region | Range | Use |
|---|---|---|
| app | `0x0000_0000` to `0x000F_E000` (1016 KB) | `memory.x` FLASH, vectors at 0 |
| settings | `0x000F_E000`, `0x000F_F000` (2 x 4 KB) | pair key, bond, mode (`lykboard_nrf::store`), one copy in each, written one after the other |
| RAM | `0x2000_0000`, 256 KB | stack from the top |

There is **no MBR, SoftDevice or bootloader**: the keyboard's BLE stack is Nordic's SoftDevice *Controller* linked
into the app (nrf-sdc), not a SoftDevice region. A UF2 / Nordic open bootloader would take the first `0x1000` (MBR)
and the top 48 KB or so (`0xF4000` up, with its own settings page); this firmware does not leave room for it
(`FLASH ORIGIN` would become `0x1000`, LENGTH `0xF4000 - 0x1000`, and the two settings pages would move below
`0xF4000`). Not done: both chips are updated over SWD.

## SWD probe

Raspberry Pi Pico running Raspberry Pi's debugprobe firmware (CMSIS-DAP), or an ST-Link/J-Link, wired to the five pads
(3V3, DIO, CLK, RST, GND; keyboard J800, dongle underside pads TP1-TP5). Install: `cargo install probe-rs-tools --locked`
(**not installed on the development machine; the commands below are from probe-rs's documentation and have not been
run**). Chip name: `nRF52840_xxAA`. Check it with `probe-rs chip list | grep -i nrf52840`.

## First flash (per chip)

A fresh module may be APPROTECT-locked; recover first (erases everything, including the UICR):

```
probe-rs erase --chip nRF52840_xxAA --allow-erase-all
```

Then flash and run (the runner in `.cargo/config.toml` does the second form):

```
probe-rs download --chip nRF52840_xxAA --binary-format elf $T/lykboard-receiver     # or lykboard-radio
probe-rs reset --chip nRF52840_xxAA
# or flash and run (what `cargo run --release -p lykboard-receiver` does through the runner):
probe-rs run --chip nRF52840_xxAA $T/lykboard-receiver
```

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

1. SWD: `probe-rs erase`, then `download` the receiver ELF, `reset`. LED fast blink = running with no pair key.
2. Re-run once: the first boot reset itself for the UICR; confirm the RST pad now resets it (touch RST to GND).
3. Plug the dongle in: `lsusb -d 1209:0003` (VID 1209, PID `usb_ids::PID_RECEIVER` = 0003) must show a keyboard, consumer
   control, mouse, gamepad and a vendor HID. If enumeration is flaky, replace R2 / R3 (22 ohm) by 0 ohm links first.
4. Pair: hold the button (G1 / P0.30), send the 32-byte key with the vendor interface (`lykboard-calib`), LED goes steady
   for 1 s when the keyboard connects.
5. Keyboard module: `probe-rs download` the `lykboard-radio` ELF through J800, then power the board; the F723 talks to it
   over UART8 (`docs/wireless.md` section 9).

Forget the key: hold the button 5 s. Everything above that needs hardware is **unverified**: USB enumeration, radio range
and latency, pairing, power draw, whether the BC840M's PCB antenna works on the 11.4 mm board.
