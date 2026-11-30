#!/usr/bin/env bash
# Complete the open connections of a board with the Rust maze router.
#   route.sh BOARD.kicad_pcb OUT.kicad_pcb [--no-second-pass] [extra args for `steno-router route`, e.g. --nets A,B --threads 4 --explain NET]
# export (pcbnew) -> router (Rust) -> import (pcbnew) -> finalize (tools/finalize.py: dangling clean-up, zone refill)
# The second pass retries the nets that stay open with width 0.15 / clearance 0.13 (fab regular 0.127; the house spec of pcb/fab_spec.json allows that only in the MCU escape area).
# Env: ROUTER_HOLE_MARGIN (mm beyond a drill radius, default 0.35 = 0.25 hole clearance + half a track), ROUTER_BIN (a built binary; default: cargo run --release), ROUTER_WORK (keep the JSON files in this folder).
set -euo pipefail
[ $# -ge 2 ] || { sed -n '2,5p' "$0" | sed 's/^# \{0,1\}//'; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
in=$1; out=$2; shift 2
second=--second-pass
args=()
for a in "$@"; do
    if [ "$a" = --no-second-pass ]; then second=; else args+=("$a"); fi
done
set -- "${args[@]+"${args[@]}"}"
if [ -n "${ROUTER_WORK:-}" ]; then
    work=$ROUTER_WORK; mkdir -p "$work"
else
    mkdir -p "$HOME/.cache/tmp"
    work=$(mktemp -d "$HOME/.cache/tmp/steno-router.XXXXXX")
    trap 'rm -rf "$work"' EXIT
fi
python3 "$here/export_board.py" "$in" "$work/board.json"
if [ -n "${ROUTER_BIN:-}" ]; then
    "$ROUTER_BIN" route --in "$work/board.json" --out "$work/result.json" --rip-up $second --hole-margin "${ROUTER_HOLE_MARGIN:-0.35}" "$@"
else
    cargo run --release --locked --quiet --manifest-path "$here/Cargo.toml" -- \
        route --in "$work/board.json" --out "$work/result.json" --rip-up $second --hole-margin "${ROUTER_HOLE_MARGIN:-0.35}" "$@"
fi
python3 "$here/import_tracks.py" "$in" "$work/result.json" "$work/routed.kicad_pcb"
python3 "$here/../tools/finalize.py" --in "$work/routed.kicad_pcb" --out "$out"
