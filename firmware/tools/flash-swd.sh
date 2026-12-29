#!/usr/bin/env bash
# Flash the lykboard DFU bootloader over SWD (ST-Link or CMSIS-DAP on J2: 3V3 DIO CLK RST GND) with probe-rs.
#   cargo fw-boot-flash-swd        (= cargo run --release --target thumbv7em-none-eabihf -p lykboard-bootloader)
# builds the bootloader; tools/flash.sh (the cargo runner) sees an image linked for 0x0800_0000 and hands it here.
# By hand: tools/flash-swd.sh target/thumbv7em-none-eabihf/release/lykboard-bootloader
#
# Writes sectors 0-1 only (0x0800_0000-0x0800_7FFF): probe-rs erases just the sectors the ELF fills, so the settings
# store (sectors 2-3: calibration, profiles, keymaps) and the app (sectors 4-7) stay. Then it verifies and resets.
#
# Env: FLASH_DRY_RUN=1 only prints what would run. PROBE_RS=path overrides probe-rs. SWD_ARGS="..." adds probe-rs
# options (e.g. "--connect-under-reset" if the chip does not answer, "--probe 0483:3748" with several probes,
# "--speed 1000").
set -euo pipefail

elf="${1:?usage: flash-swd.sh <bootloader ELF>}"
[[ -f "$elf" ]] || { echo "flash-swd.sh: no such file: $elf" >&2; exit 1; }

objcopy="${OBJCOPY:-}"
if [[ -z "$objcopy" ]]; then
  for c in arm-none-eabi-objcopy llvm-objcopy rust-objcopy; do
    if command -v "$c" >/dev/null 2>&1; then objcopy="$c"; break; fi
  done
fi
[[ -n "$objcopy" ]] || { echo "flash-swd.sh: need arm-none-eabi-objcopy, llvm-objcopy or rust-objcopy" >&2; exit 1; }

# Only the bootloader goes in this way: stack pointer in RAM, reset vector in sectors 0-1, at most 32 KB.
bin="$(mktemp --suffix=.bin)"
trap 'rm -f "$bin"' EXIT
"$objcopy" -O binary "$elf" "$bin"
read -r sp rv < <(od -An -tx4 -N8 "$bin")
sp=$((16#$sp)); rv=$((16#$rv))
size=$(stat -c %s "$bin")
if (( sp < 0x20000000 || sp > 0x2003FFF0 || (rv & 1) == 0 || rv < 0x08000000 || rv >= 0x08008000 )); then
  printf 'flash-swd.sh: %s is not a bootloader image for 0x08000000 (sp 0x%08x, reset 0x%08x); the app goes in with cargo fw-flash\n' "$elf" "$sp" "$rv" >&2
  exit 1
fi
(( size <= 32768 )) || { echo "flash-swd.sh: image is $size bytes, the bootloader has 32 KB (sectors 0-1)" >&2; exit 1; }

probe="${PROBE_RS:-probe-rs}"
# shellcheck disable=SC2206 # SWD_ARGS is a list of options on purpose
extra=(${SWD_ARGS:-})
cmd=("$probe" download --chip STM32F723VE --protocol swd "${extra[@]}" --verify --reset "$elf")
printf 'flash-swd.sh: %s (%d bytes, sectors 0-1) -> ' "$elf" "$size"; printf '%q ' "${cmd[@]}"; echo
if [[ "${FLASH_DRY_RUN:-0}" == 1 ]]; then
  echo "flash-swd.sh: dry run, not flashing"
  exit 0
fi
command -v "$probe" >/dev/null 2>&1 || { echo "flash-swd.sh: $probe not found" >&2; exit 1; }
echo 'flash-swd.sh: the board powered (USB or cell + switch), the probe on J2; if no probe is found: probe-rs list'
"${cmd[@]}"
echo 'flash-swd.sh: done; the board restarts through the new bootloader (lykboard-calib diag shows the app again)'
