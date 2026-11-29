#!/bin/sh
# One command from the placed board to the routed, cleaned board:
#   route.py --scripted-only (USB pair, CC2, GND / +3V3A fan-out vias, MCU pin fan-out)
#   -> Rust router on the delicate local MCU nets first (crystal, reset, reference resistor, VCAP ...), locked
#   -> route.py --resume --lock-existing (Freerouting for the bulk around them, ~3-5 min, then clean-up)
#   -> router/route.sh (Rust maze router with rip-up + finalize: seconds)
#   -> repair.py (clearance repair loop) -> planefix.py -> check_drc.py.
# Usage: pcb/tools/route_all.sh [WORKDIR]      (default ~/.cache/steno-route; the result is WORKDIR/final.kicad_pcb)
# Build the Rust router once first:  (cd pcb/router && cargo build --release)
set -eu
cd "$(dirname "$0")/.."
W="${1:-$HOME/.cache/steno-route}"; mkdir -p "$W"
export ROUTER_BIN=router/target/release/steno-router
LOCAL=HSE_IN,HSE_OUT,NRST,USB_REXT,VCAP1,VCAP2,VDD12OTGHS,BOOT0,MUX4_OUT,MUX5_OUT,MUX6_OUT,MUX7_OUT,MUX8_OUT,MUX9_OUT,CC1,CC2
nice -n 10 python3 -u tools/route.py --scripted-only --work "$W/fr" > "$W/stage.log" 2>&1
cp "$W/fr/scripted.kicad_pcb" "$W/stage.kicad_pcb"; cp "$W/fr/scripted.kicad_pro" "$W/stage.kicad_pro"
nice -n 10 router/route.sh "$W/stage.kicad_pcb" "$W/pre.kicad_pcb" --nets "$LOCAL" > "$W/pre.log" 2>&1
cp "$W/stage.kicad_pro" "$W/pre.kicad_pro"
nice -n 10 python3 -u tools/route.py --in "$W/pre.kicad_pcb" --resume --lock-existing --work "$W/fr" --out "$W/routed.kicad_pcb" --passes 5 > "$W/route.log" 2>&1
nice -n 10 router/route.sh "$W/routed.kicad_pcb" "$W/completed.kicad_pcb" > "$W/complete.log" 2>&1
python3 -u tools/repair.py --in "$W/completed.kicad_pcb" --out "$W/repaired.kicad_pcb" > "$W/repair.log" 2>&1
python3 -u tools/planefix.py --in "$W/repaired.kicad_pcb" --out "$W/final.kicad_pcb" > "$W/planefix.log" 2>&1
# MCU GND pads 49 and 99 stay walled in by the pre-routed ADC nets: stub + via (see tools/gnd_pad_vias.py), then refill
python3 tools/gnd_pad_vias.py "$W/final.kicad_pcb" "$W/gv.kicad_pcb" 49 99 J1.A12 J1.A1 >> "$W/planefix.log" 2>&1
python3 tools/gnd_islands.py "$W/gv.kicad_pcb" "$W/gi.kicad_pcb" >> "$W/planefix.log" 2>&1
python3 tools/finalize.py --in "$W/gi.kicad_pcb" --out "$W/final.kicad_pcb" >> "$W/planefix.log" 2>&1
# anything still open after clean-up (a dangling-via removal can cut a net): one more Rust pass, then refill
for k in 1 2 3; do
  nice -n 10 router/route.sh "$W/final.kicad_pcb" "$W/rf.kicad_pcb" > "$W/last$k.log" 2>&1 && cp "$W/rf.kicad_pcb" "$W/final.kicad_pcb"
  grep -q "failed nets: none" "$W/last$k.log" && grep -q " 0 tracks, 0 vias" "$W/last$k.log" && break      # nothing left to route
done
python3 tools/check_drc.py --pcb "$W/final.kicad_pcb" > "$W/drc.log" 2>&1 || true
echo ROUTE-ALL-DONE >> "$W/drc.log"
