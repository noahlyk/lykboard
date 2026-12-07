#!/bin/sh
# One command from the placed board to the routed, cleaned board:
#   route.py --scripted-only (USB pair, CC2, GND / +3V3A fan-out vias, MCU pin fan-out)
#   -> Rust router on the delicate local MCU nets first (crystal, reset, reference resistor, VCAP ...), locked
#   -> route.py --resume --lock-existing (Freerouting for the bulk around them, ~3-5 min, then clean-up)
#   -> router/route.sh (Rust maze router with rip-up + finalize: seconds)
#   -> repair.py (clearance repair loop) -> planefix.py -> spec_fix.py (house spec nudges) -> route_polish.py (odd angles, stubs, duplicates, vias out of pads) -> via_off_pads.py (mask dam between vias and SMD pads) -> check_spec.py + check_drc.py.
# Usage: [IN=unrouted.kicad_pcb] pcb/tools/route_all.sh [WORKDIR]      (default ~/.cache/steno-route; the result is WORKDIR/final.kicad_pcb)
# IN: the UNROUTED board to start from (default pcb/kicad/steno.kicad_pcb, which is the routed board once committed: then generate an unrouted one first, e.g.
#     mkdir -p ~/.cache/steno-gen && cp pcb/fab_spec.json ~/.cache/steno-gen/ && STENO_OUT=~/.cache/steno-gen/kicad python3 pcb/tools/generate.py && IN=~/.cache/steno-gen/kicad/steno.kicad_pcb pcb/tools/route_all.sh)
# Build the Rust router once first:  (cd pcb/router && cargo build --release)
set -eu
SELF="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"          # absolute: the retry at the end runs this script again after the cd below
[ -n "${IN:-}" ] && IN="$(cd "$(dirname "$IN")" && pwd)/$(basename "$IN")"
cd "$(dirname "$0")/.."
W="${1:-$HOME/.cache/steno-route}"; mkdir -p "$W"
export ROUTER_BIN=router/target/release/steno-router
LOCAL=+3V3,MUX3_OUT,HSE_IN,HSE_OUT,NRST,USB_REXT,VCAP1,VCAP2,VDD12OTGHS,BOOT0,MUX4_OUT,MUX5_OUT,MUX6_OUT,MUX7_OUT,MUX8_OUT,MUX9_OUT,CC1,CC2
ATTEMPT="${ATTEMPT:-1}"
if [ -z "${SKIP_PRE:-}" ]; then
nice -n 10 python3 -u tools/route.py --scripted-only ${IN:+--in "$IN"} --work "$W/fr" > "$W/stage.log" 2>&1
cp "$W/fr/scripted.kicad_pcb" "$W/stage.kicad_pcb"; cp "$W/fr/scripted.kicad_pro" "$W/stage.kicad_pro"; cp kicad/steno.kicad_dru "$W/stage.kicad_dru"
# five steps, in this order (each one only fits if the earlier ones went first): the ADC mux outputs (the staircase of stubs at the MCU south
# pins), then reset (NRST needs its corridor before the crystal takes it: with the crystal first the router never closed it), then the crystal, then the +3V3 feed
# (corridor next to MCU pad 11), then the reference / VCAP / boot nets (with the crystal after +3V3 it failed on a fresh board).  The MCU pocket is the documented exception
# area of pcb/fab_spec.json (0.127 allowed), so the first pass uses 0.15 here, not 0.18.
cp "$W/stage.kicad_pro" "$W/pre0.kicad_pro"; cp "$W/stage.kicad_pro" "$W/pre0b.kicad_pro"; cp "$W/stage.kicad_pro" "$W/pre0c.kicad_pro"; cp "$W/stage.kicad_pro" "$W/pre1.kicad_pro"
STEP_MUX=MUX3_OUT,MUX4_OUT,MUX5_OUT,MUX6_OUT,MUX7_OUT,MUX8_OUT,MUX9_OUT
STEP_XTAL=HSE_IN,HSE_OUT
STEP_REST=USB_REXT,VCAP1,VCAP2,VDD12OTGHS,BOOT0,CC1,CC2
nice -n 10 router/route.sh "$W/stage.kicad_pcb" "$W/pre0.kicad_pcb" --nets "$STEP_MUX" --clr 0.15 > "$W/pre.log" 2>&1
nice -n 10 router/route.sh "$W/pre0.kicad_pcb" "$W/pre0b.kicad_pcb" --nets "NRST" --clr 0.15 >> "$W/pre.log" 2>&1
nice -n 10 router/route.sh "$W/pre0b.kicad_pcb" "$W/pre0c.kicad_pcb" --nets "$STEP_XTAL" --clr 0.15 >> "$W/pre.log" 2>&1
nice -n 10 router/route.sh "$W/pre0c.kicad_pcb" "$W/pre1.kicad_pcb" --nets "+3V3" --clr 0.15 >> "$W/pre.log" 2>&1
nice -n 10 router/route.sh "$W/pre1.kicad_pcb" "$W/pre.kicad_pcb" --nets "$STEP_REST" --clr 0.15 >> "$W/pre.log" 2>&1
cp "$W/stage.kicad_pro" "$W/pre.kicad_pro"
fi
nice -n 10 python3 -u tools/route.py --in "$W/pre.kicad_pcb" --resume --lock-existing --work "$W/fr" --out "$W/routed.kicad_pcb" --passes 5 > "$W/route.log" 2>&1
# vias inside SMD pads wick solder away when hand soldering: strip them (and what hangs on them), the router puts them back outside the pads
cp "$W/pre.kicad_dru" "$W/routed.kicad_dru" 2>/dev/null || true          # the custom DRC rules (MCU exception) must sit next to every board the tools check
python3 tools/strip_pad_vias.py "$W/routed.kicad_pcb" "$W/stripped.kicad_pcb" --locked > "$W/strip.log" 2>&1
cp "$W/routed.kicad_dru" "$W/stripped.kicad_dru" 2>/dev/null || true
nice -n 10 router/route.sh "$W/stripped.kicad_pcb" "$W/completed.kicad_pcb" > "$W/complete.log" 2>&1
python3 -u tools/repair.py --in "$W/completed.kicad_pcb" --out "$W/repaired.kicad_pcb" > "$W/repair.log" 2>&1
python3 -u tools/planefix.py --in "$W/repaired.kicad_pcb" --out "$W/final.kicad_pcb" > "$W/planefix.log" 2>&1
# MCU GND pads 49 and 99 stay walled in by the pre-routed ADC nets: stub + via (see tools/gnd_pad_vias.py), then refill
cp "$W/final.kicad_pro" "$W/gv.kicad_pro" 2>/dev/null || true; cp "$W/final.kicad_dru" "$W/gv.kicad_dru" 2>/dev/null || true
python3 tools/gnd_pad_vias.py "$W/final.kicad_pcb" "$W/gv.kicad_pcb" 49 99 J1.A12 J1.A1 >> "$W/planefix.log" 2>&1
cp "$W/gv.kicad_pro" "$W/gi.kicad_pro" 2>/dev/null || true; cp "$W/gv.kicad_dru" "$W/gi.kicad_dru" 2>/dev/null || true
python3 tools/gnd_islands.py "$W/gv.kicad_pcb" "$W/gi.kicad_pcb" >> "$W/planefix.log" 2>&1
python3 tools/finalize.py --in "$W/gi.kicad_pcb" --out "$W/final.kicad_pcb" >> "$W/planefix.log" 2>&1
# anything still open after clean-up (a dangling-via removal can cut a net): one more Rust pass, then refill
for k in 1 2 3; do
  X=""; [ "$k" = 3 ] && X="--allow-pad-vias"                 # last resort: a via in a pad beats an open net
  nice -n 10 router/route.sh "$W/final.kicad_pcb" "$W/rf.kicad_pcb" $X > "$W/last$k.log" 2>&1 && cp "$W/rf.kicad_pcb" "$W/final.kicad_pcb"
  grep -q "failed nets: none" "$W/last$k.log" && grep -q " 0 tracks, 0 vias" "$W/last$k.log" && break      # nothing left to route
done
# JLC standard vias only (0.3 mm drill): enlarge the few small ones the relaxed fan-out placed, nudge what touches, refill
cp "$W/final.kicad_pro" "$W/uv.kicad_pro" 2>/dev/null || true; cp "$W/final.kicad_dru" "$W/uv.kicad_dru" 2>/dev/null || true
python3 tools/upsize_small_vias.py "$W/final.kicad_pcb" "$W/uv.kicad_pcb" > "$W/upsize.log" 2>&1 && python3 tools/finalize.py --in "$W/uv.kicad_pcb" --out "$W/final.kicad_pcb" >> "$W/upsize.log" 2>&1
# house spec (pcb/fab_spec.json): widen narrow tracks, enlarge small vias, nudge copper that is a little too close (adds and removes nothing), refill
cp "$W/final.kicad_pro" "$W/sf.kicad_pro" 2>/dev/null || true; cp "$W/final.kicad_dru" "$W/sf.kicad_dru" 2>/dev/null || true
python3 tools/spec_fix.py --in "$W/final.kicad_pcb" --out "$W/sf.kicad_pcb" > "$W/spec_fix.log" 2>&1 && python3 tools/finalize.py --in "$W/sf.kicad_pcb" --out "$W/final.kicad_pcb" >> "$W/spec_fix.log" 2>&1
cp "$W/final.kicad_dru" "$W/pol.kicad_dru" 2>/dev/null || true; cp "$W/final.kicad_pro" "$W/pol.kicad_pro" 2>/dev/null || true
python3 tools/route_polish.py --in "$W/final.kicad_pcb" --out "$W/pol.kicad_pcb" > "$W/polish.log" 2>&1 && python3 tools/finalize.py --in "$W/pol.kicad_pcb" --out "$W/final.kicad_pcb" >> "$W/polish.log" 2>&1
# the solder-mask dam: every via out of reach of every SMD pad (fab_spec "via_pad"; check_via_pad.py), refill
cp "$W/final.kicad_pro" "$W/vp.kicad_pro" 2>/dev/null || true; cp "$W/final.kicad_dru" "$W/vp.kicad_dru" 2>/dev/null || true
python3 tools/via_off_pads.py "$W/final.kicad_pcb" "$W/vp.kicad_pcb" > "$W/via_pad.log" 2>&1 && python3 tools/finalize.py --in "$W/vp.kicad_pcb" --out "$W/final.kicad_pcb" >> "$W/via_pad.log" 2>&1
python3 tools/attach_3d_models.py --in "$W/final.kicad_pcb" > "$W/attach.log" 2>&1 || true      # 3D models for the switch / standoff footprints (KiCad 3D viewer, CAD)
python3 tools/silk.py --pcb "$W/final.kicad_pcb" > "$W/silk.log" 2>&1 || true            # bottom silk: printable size, next to its part, key names (see pcb/fab_spec.json)
python3 tools/check_spec.py --pcb "$W/final.kicad_pcb" > "$W/spec.log" 2>&1 || true
python3 tools/check_drc.py --pcb "$W/final.kicad_pcb" > "$W/drc.log" 2>&1 || true
# Freerouting is not deterministic: when nets are still open, run its step again on the same pre-routed board (up to 3 attempts)
# every attempt is scored (open nets x 100 + violations) and the best one is kept: the last attempt is not always the cleanest
SCORE=$(sed -n 's/^DRC: \([0-9]*\) violations, \([0-9]*\) unconnected.*/\2 \1/p' "$W/drc.log" | head -1 | awk '{print $1*100+$2}')
SCORE="${SCORE:-999999}"
if [ ! -f "$W/best.score" ] || [ "$ATTEMPT" = 1 ] || [ "$SCORE" -lt "$(cat "$W/best.score")" ]; then
  echo "$SCORE" > "$W/best.score"; cp "$W/final.kicad_pcb" "$W/best.kicad_pcb"; cp "$W/drc.log" "$W/best.drc.log"; cp "$W/spec.log" "$W/best.spec.log"
fi
if ! grep -q " 0 unconnected" "$W/drc.log" && [ "$ATTEMPT" -lt 3 ]; then
  echo "attempt $ATTEMPT scored $SCORE (best $(cat "$W/best.score")): trying the Freerouting step again" >> "$W/retry.log"
  cp "$W/drc.log" "$W/drc-attempt$ATTEMPT.log"
  ATTEMPT=$((ATTEMPT + 1)) SKIP_PRE=1 exec sh "$SELF" "$@"
fi
if [ "$SCORE" -gt "$(cat "$W/best.score")" ]; then      # the last attempt was worse than an earlier one: hand back the earlier one
  echo "attempt $ATTEMPT scored $SCORE, keeping the best ($(cat "$W/best.score"))" >> "$W/retry.log"
  cp "$W/best.kicad_pcb" "$W/final.kicad_pcb"; cp "$W/best.drc.log" "$W/drc.log"; cp "$W/best.spec.log" "$W/spec.log"
fi
echo ROUTE-ALL-DONE >> "$W/drc.log"
