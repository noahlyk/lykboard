#!/bin/sh
# ITCM budget of a built app ELF: what is linked into section .itcm (the scan's hot code, app/src/itcm.rs), the
# long-call thunks to flash it needs, and the bytes left of the region.
#   tools/itcm-budget.sh [ELF]            default: target/thumbv7em-none-eabihf/release/lykboard-app
# Exit 1 under MIN_FREE bytes free (default 512). The link itself fails under 256 (app/memory.x).
# Sizes only: this says nothing about timing.
set -eu
elf=${1:-${CARGO_TARGET_DIR:-target}/thumbv7em-none-eabihf/release/lykboard-app}
min=${MIN_FREE:-512}
SIZE=${SIZE:-arm-none-eabi-size}
NM=${NM:-arm-none-eabi-nm}
# app/memory.x: ITCM LENGTH (16 KB less the 32 bytes at address 0)
ITCM=16352
used=$($SIZE -A "$elf" | awk '$1==".itcm"{print $2}')
used=${used:-0}
free=$((ITCM - used))
echo "ITCM $used of $ITCM bytes, $free free (at least $min wanted)"
$NM -n -S -C "$elf" | awk '
$1 < "00004000" && NF >= 4 && $3 ~ /^[tT]$/ {
  n = strtonum("0x"$2); name = $4; for (i = 5; i <= NF; i++) name = name " " $i
  if (name ~ /LongThunk/) { thunks += n; nthunks++ } else printf "  %6d  %s\n", n, substr(name, 1, 100)
}
END { if (nthunks) printf "  %6d  %d long-call thunks to flash (10 bytes each)\n", thunks, nthunks }' | sort -rn
[ "$free" -ge "$min" ] || { echo "under $min bytes free: move cold code out of the ITCM (#[cold] #[inline(never)])"; exit 1; }
