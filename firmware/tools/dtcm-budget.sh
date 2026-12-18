#!/bin/sh
# DTCM budget of a built app ELF: totals, and the biggest statics grouped by what they are.
#   tools/dtcm-budget.sh [ELF]            default: target/thumbv7em-none-eabihf/release/lykboard-app
# Exit 1 above LIMIT_PCT (default 85 for the wired build; use LIMIT_PCT=88 for --features wireless).
# The link itself fails above 90 % (app/memory.x). Sizes only: this says nothing about timing.
set -eu
elf=${1:-${CARGO_TARGET_DIR:-target}/thumbv7em-none-eabihf/release/lykboard-app}
limit=${LIMIT_PCT:-85}
SIZE=${SIZE:-arm-none-eabi-size}
NM=${NM:-arm-none-eabi-nm}
DTCM=65536
used=$($SIZE -A "$elf" | awk '$1==".data"||$1==".bss"{s+=$2} END{print s}')
pct=$(awk -v u="$used" -v d=$DTCM 'BEGIN{printf "%.1f", 100*u/d}')
echo "DTCM $used of $DTCM bytes = $pct % (limit $limit %)"
$NM -S -C "$elf" | awk '
function grp(n) {
  if (n ~ /SHARED_CELL/) return "shared engine state (Frontend, engine, keyboard, calibrator)";
  if (n ~ /scan::|scan_task|Scanner/) return "scan / ADC / DMA tasks";
  if (n ~ /steno|brain/) return "steno / brain link";
  if (n ~ /leds|led_task/) return "leds";
  if (n ~ /wireless|radio/) return "wireless / radio-link";
  if (n ~ /usb|USB|CONFIG_DESC|BOS_DESC|CONTROL_BUF|EP_OUT|_STATE|hid_task|stream_task|mouse|gamepad|consumer/) return "USB and report tasks";
  if (n ~ /vendor|PROTOCOL|protocol/) return "protocol (vendor task)";
  if (n ~ /embassy|EXTI|dma::STATE|executor/) return "embassy runtime";
  return "other";
}
{ a=strtonum("0x"$1); if (a>=536870912 && a<536936448) { g[grp($4)]+=strtonum("0x"$2) } }
END { for (k in g) printf "  %6d  %s\n", g[k], k }' | sort -rn
awk -v p="$pct" -v l="$limit" 'BEGIN{exit (p>l)}' || { echo "over the limit"; exit 1; }
