#!/bin/sh
# One command from the placed board to the routed, cleaned board:
#   generate.py (placed, unrouted)  ->  route.py (scripted copper + Freerouting, the slow bulk step, ~10 min)
#   ->  router/route.sh (Rust maze router with rip-up + finalize: seconds)  ->  repair.py (clearance repair loop)  ->  check_drc.py.
# Usage: pcb/tools/route_all.sh [WORKDIR]      (default ~/.cache/steno-route; the result is WORKDIR/final.kicad_pcb)
# Build the Rust router once first:  (cd pcb/router && cargo build --release)
set -eu
cd "$(dirname "$0")/.."
W="${1:-$HOME/.cache/steno-route}"; mkdir -p "$W"
nice -n 10 python3 -u tools/route.py --out "$W/routed.kicad_pcb" --passes 5 > "$W/route.log" 2>&1
ROUTER_BIN=router/target/release/steno-router nice -n 10 router/route.sh "$W/routed.kicad_pcb" "$W/completed.kicad_pcb" > "$W/complete.log" 2>&1
python3 -u tools/repair.py --in "$W/completed.kicad_pcb" --out "$W/final.kicad_pcb" > "$W/repair.log" 2>&1
python3 tools/check_drc.py --pcb "$W/final.kicad_pcb" > "$W/drc.log" 2>&1 || true
echo ROUTE-ALL-DONE >> "$W/drc.log"
