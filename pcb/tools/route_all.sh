#!/bin/sh
# One command from the placed board to the routed, cleaned board:
#   generate.py (placed, unrouted)  ->  route.py (scripted copper + Freerouting)  ->  complete.py (maze router + rip-up)
#   ->  finalize.py (dangling items)  ->  check_drc.py.
# Usage: pcb/tools/route_all.sh [WORKDIR]      (default ~/.cache/steno-route; the result is WORKDIR/final.kicad_pcb;
#        nothing is written into pcb/kicad/ except by generate.py's own output; copy final.kicad_pcb there when happy)
set -eu
cd "$(dirname "$0")/.."
W="${1:-$HOME/.cache/steno-route}"; mkdir -p "$W"
nice -n 10 python3 -u tools/route.py --out "$W/routed.kicad_pcb" --passes 5 > "$W/route.log" 2>&1
nice -n 10 python3 -u tools/complete.py --in "$W/routed.kicad_pcb" --out "$W/completed.kicad_pcb" > "$W/complete.log" 2>&1
python3 -u tools/finalize.py --in "$W/completed.kicad_pcb" --out "$W/final.kicad_pcb" > "$W/finalize.log" 2>&1 || true
python3 tools/check_drc.py --pcb "$W/final.kicad_pcb" > "$W/drc.log" 2>&1 || true
echo ROUTE-ALL-DONE >> "$W/drc.log"
