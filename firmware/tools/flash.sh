#!/usr/bin/env bash
# Flash the lykboard app over USB DFU. Used as the cargo runner (firmware/.cargo/config.toml), so
#   cargo fw-flash                 (= cargo run --release --target thumbv7em-none-eabihf -p lykboard-app --bin lykboard-app)
# builds the app and ends up here with the ELF path. It can also be run by hand: tools/flash.sh path/to/lykboard-app
#
# Steps: ELF -> raw .bin (objcopy), check the image is linked for the app slot (0x0801_0000), then
#   dfu-util -d 1209:0001,1209:0002 -w -D app.bin
# which finds the running app (runtime ID 1209:0001), sends DFU_DETACH (the app reboots into the bootloader),
# waits for the bootloader (DFU ID 1209:0002) and downloads. If the board is already in the bootloader (R1C1 held
# at power-up, Fn+B, or no valid app) the same command works. The bootloader restarts into the new app by itself.
#
# A bootloader image (linked for 0x0800_0000: `cargo fw-boot-flash-swd`) goes to tools/flash-swd.sh instead, over SWD.
#
# Env: FLASH_DRY_RUN=1 only prints what would run. DFU_UTIL=path overrides dfu-util. OBJCOPY=path overrides objcopy.
# Needs: dfu-util, and an objcopy that knows ARM ELF (arm-none-eabi-objcopy, llvm-objcopy or rust-objcopy).
set -euo pipefail

elf="${1:?usage: flash.sh <app ELF>}"
[[ -f "$elf" ]] || { echo "flash.sh: no such file: $elf" >&2; exit 1; }

objcopy="${OBJCOPY:-}"
if [[ -z "$objcopy" ]]; then
  for c in arm-none-eabi-objcopy llvm-objcopy rust-objcopy; do
    if command -v "$c" >/dev/null 2>&1; then objcopy="$c"; break; fi
  done
fi
[[ -n "$objcopy" ]] || { echo "flash.sh: need arm-none-eabi-objcopy, llvm-objcopy or rust-objcopy" >&2; exit 1; }

bin="${elf%.elf}.bin"
"$objcopy" -O binary "$elf" "$bin"

# The first two words of the image are the initial stack pointer and the reset vector. The bootloader rejects
# anything else, but refusing here gives a clearer message (e.g. when handed the bootloader ELF).
read -r sp rv < <(od -An -tx4 -N8 "$bin")
sp=$((16#$sp)); rv=$((16#$rv))
if (( sp >= 0x20000000 && sp <= 0x2003FFF0 && (rv & 1) == 1 && rv >= 0x08000000 && rv < 0x08008000 )); then
  # the bootloader: USB DFU cannot write it (the bootloader never erases itself), SWD can
  exec "$(dirname "$0")/flash-swd.sh" "$elf"
fi
if (( sp < 0x20000000 || sp > 0x2003FFF0 || (rv & 1) == 0 || rv < 0x08010000 || rv >= 0x08080000 )); then
  printf 'flash.sh: %s is not an app image for 0x08010000 (sp 0x%08x, reset 0x%08x)\n' "$elf" "$sp" "$rv" >&2
  echo 'flash.sh: the bootloader goes in through the ROM loader (bridge PP1, USB-C, dfu-util -d 0483:df11) or SWD: firmware/README.md "Flash"' >&2
  exit 1
fi
size=$(stat -c %s "$bin")
(( size <= 458752 )) || { echo "flash.sh: image is $size bytes, the app slot is 448 KB (sectors 4-7)" >&2; exit 1; }

dfu="${DFU_UTIL:-dfu-util}"
# -c 1: only needed in hub mode (`lykboard-calib usb hubmode on`), where the app has a second, 100 mA configuration
# with the same DFU interface and dfu-util would see two devices. By default the app and the bootloader have only
# configuration 1, so it is harmless there.
cmd=("$dfu" -d 1209:0001,1209:0002 -c 1 -w -D "$bin")
printf 'flash.sh: %s (%d bytes) -> ' "$bin" "$size"; printf '%q ' "${cmd[@]}"; echo
if [[ "${FLASH_DRY_RUN:-0}" == 1 ]]; then
  echo "flash.sh: dry run, not flashing"
  exit 0
fi
echo 'flash.sh: waiting for the board; if it never appears, install firmware/tools/50-lykboard.rules'
exec "${cmd[@]}"
