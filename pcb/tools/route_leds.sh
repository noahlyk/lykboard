#!/bin/bash
# Per-key RGB LEDs (branch leds-pcb): add the LED parts the generator has and the routed board lacks (LEDs with their cut-outs and
# 100 nF, the load switch, the data shifter), route only their nets, re-join what the cut-outs cut, clean up and check.  The routed board
# is the input; its copper stays as it is except where an LED cut-out or pad needs the room (docs/leds.md).
#   pcb/tools/route_leds.sh [WORKDIR]       (default ~/.cache/steno-leds; result WORKDIR/final.kicad_pcb, DRC in drc.log)
# IN: the routed board (default pcb/kicad/steno.kicad_pcb as committed on the parent commit; IN=<file> to start from another).
# Steps:  1 generate.py into WORKDIR/gen;  2 add_parts.py (new parts, the new U300 pad nets);  3 led_delta.py (site copper: VDD / GND
# stubs and vias; rips what touches a cut-out; locks the rest);  4 qfn_fanout.py (stubs for the three new MCU pins);  5 the Rust router
# in locked stages: the nets that lost copper (+3V3 at 0.4 mm first), the LED data chain and control nets, VBUS to the load switch,
# the 5 V rails (0.4 mm, penalty on B.Cu: they stay off the layer above the +3V3A plane where they can);  6 the clean-up of route_delta.sh.
set -u
HERE=$(cd "$(dirname "$0")" && pwd); P=$(dirname "$HERE"); cd "$P"
W="${1:-$HOME/.cache/steno-leds}"; mkdir -p "$W/gen"
BIN=router/target/release/steno-router
[ -x "$BIN" ] || { echo "build the router first: (cd pcb/router && cargo build --release)"; exit 2; }
IN="${IN:-kicad/steno.kicad_pcb}"
cp "$IN" "$W/in.kicad_pcb"; cp fab_spec.json "$W/"
STENO_OUT="$W/gen" nice -n 10 python3 tools/generate.py > "$W/gen.log" 2>&1 || { tail "$W/gen.log"; exit 1; }
# every board gets the generated project rules beside it (without them pcbnew writes a default .kicad_pro)
pro() { for s in "$@"; do cp "$W/gen/steno.kicad_pro" "$W/$s.kicad_pro"; cp "$W/gen/steno.kicad_dru" "$W/$s.kicad_dru"; done; }
pro in merged delta fan
for i in 1 2 3 4 5 6 7 8 9 10; do pro s$i; done
python3 tools/add_parts.py --routed "$W/in.kicad_pcb" --gen "$W/gen/steno.kicad_pcb" --out "$W/merged.kicad_pcb" > "$W/add.log" 2>&1 || { cat "$W/add.log"; exit 1; }
python3 tools/led_delta.py "$W/merged.kicad_pcb" "$W/delta.kicad_pcb" > "$W/delta.log" 2>&1 || { cat "$W/delta.log"; exit 1; }
BROKEN=$(tail -1 "$W/delta.log"); echo "nets that lost copper: $BROKEN"
python3 tools/qfn_fanout.py "$W/delta.kicad_pcb" "$W/fan.kicad_pcb" U300+via:LED_ > "$W/fan.log" 2>&1
lock() {   # lock every track of the nets in $2 (comma separated) in board $1
python3 - "$1" "$2" <<'PY'
import sys, pcbnew
b = pcbnew.LoadBoard(sys.argv[1]); ns = set(sys.argv[2].split(",")); n = 0
for t in b.GetTracks():
    if (not ns or t.GetNetname() in ns) and not t.IsLocked():
        t.SetLocked(True); n += 1
b.Save(sys.argv[1]); print("locked", n)
PY
}
LINKS=$(python3 -c "import json;n=len(json.load(open('led-chain.json')));print(','.join(['LED_DIN0']+['LED_LINK%d'%i for i in range(n-1)]))")
CTRL="LED_DATA3V3,LED_EN,LED_FAULT,LED_DATA5V,LED_ILIM"
prev="$W/fan.kicad_pcb"; i=0
# (nets | extra router options)
stage() {
  i=$((i+1)); out="$W/s$i.kicad_pcb"; : > "$W/s$i.log"
  python3 router/export_board.py "$prev" "$W/s$i.json" >> "$W/s$i.log" 2>&1
  nice -n 10 "$BIN" route --in "$W/s$i.json" --out "$W/s$i.result.json" --rip-up --second-pass --hole-margin 0.35 --threads 4 --nets "$1" ${@:2} >> "$W/s$i.log" 2>&1
  python3 router/import_tracks.py "$prev" "$W/s$i.result.json" "$out" >> "$W/s$i.log" 2>&1
  lock "$out" "$1" >> "$W/s$i.log" 2>&1
  echo "stage $i ($1 ${@:2}): $(grep -E 'failed nets' "$W/s$i.log" | tail -1 | sed 's/.*failed nets/failed nets/')"
  prev="$out"
}
case ",$BROKEN," in *,+3V3,*) stage "+3V3" --width 0.4 --connect-limit 60;; esac
REST=$(echo "$BROKEN" | tr ',' '\n' | grep -v '^+3V3$' | paste -sd, -)
[ -n "$REST" ] && stage "$REST" --connect-limit 60
stage "$LINKS,$CTRL" --connect-limit 100
stage "VBUS" --width 0.4
stage "LED_5V" --width 0.4 --bcu-extra 1.5 --connect-limit 200
stage "LED_5V" --width 0.4 --bcu-extra 1.5 --connect-limit 200
pro j1 j2 p1 p2 p3 p4 p4f p5 p5f p6 p7 p8 p9 p10 final
python3 tools/join_gaps.py "$prev" "$W/j1.kicad_pcb" > "$W/post.log" 2>&1
python3 tools/join_gaps.py "$W/j1.kicad_pcb" "$W/j2.kicad_pcb" >> "$W/post.log" 2>&1
python3 tools/finalize.py --in "$W/j2.kicad_pcb" --out "$W/p1.kicad_pcb" >> "$W/post.log" 2>&1
python3 tools/gnd_islands.py "$W/p1.kicad_pcb" "$W/p2.kicad_pcb" >> "$W/post.log" 2>&1
python3 tools/finalize.py --in "$W/p2.kicad_pcb" --out "$W/p3.kicad_pcb" >> "$W/post.log" 2>&1
python3 tools/upsize_small_vias.py "$W/p3.kicad_pcb" "$W/p4.kicad_pcb" >> "$W/post.log" 2>&1 && python3 tools/finalize.py --in "$W/p4.kicad_pcb" --out "$W/p4f.kicad_pcb" >> "$W/post.log" 2>&1
python3 tools/spec_fix.py --in "$W/p4f.kicad_pcb" --out "$W/p5.kicad_pcb" >> "$W/post.log" 2>&1 && python3 tools/finalize.py --in "$W/p5.kicad_pcb" --out "$W/p5f.kicad_pcb" >> "$W/post.log" 2>&1
python3 tools/route_polish.py --in "$W/p5f.kicad_pcb" --out "$W/p6.kicad_pcb" >> "$W/post.log" 2>&1 && python3 tools/finalize.py --in "$W/p6.kicad_pcb" --out "$W/p7.kicad_pcb" >> "$W/post.log" 2>&1
ROUTER_BIN="$BIN" nice -n 10 router/route.sh "$W/p7.kicad_pcb" "$W/p8.kicad_pcb" >> "$W/post.log" 2>&1
python3 tools/via_off_pads.py "$W/p8.kicad_pcb" "$W/p9.kicad_pcb" >> "$W/post.log" 2>&1 || { tail "$W/post.log"; exit 1; }
python3 tools/finalize.py --in "$W/p9.kicad_pcb" --out "$W/final.kicad_pcb" >> "$W/post.log" 2>&1
pro final
python3 tools/attach_3d_models.py --in "$W/final.kicad_pcb" >> "$W/post.log" 2>&1 || true
python3 tools/silk.py --pcb "$W/final.kicad_pcb" > "$W/silk.log" 2>&1 || true
python3 tools/check_spec.py --pcb "$W/final.kicad_pcb" > "$W/spec.log" 2>&1 || true
python3 tools/check_drc.py --pcb "$W/final.kicad_pcb" > "$W/drc.log" 2>&1 || true
tail -1 "$W/spec.log"; tail -1 "$W/drc.log"
