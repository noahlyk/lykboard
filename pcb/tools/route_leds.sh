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
python3 tools/add_parts.py --apply-moves --routed "$W/in.kicad_pcb" --gen "$W/gen/steno.kicad_pcb" --out "$W/merged.kicad_pcb" > "$W/add.log" 2>&1 || { cat "$W/add.log"; exit 1; }
python3 tools/led_delta.py "$W/merged.kicad_pcb" "$W/delta.kicad_pcb" > "$W/delta.log" 2>&1 || { cat "$W/delta.log"; exit 1; }
BROKEN=$(tail -1 "$W/delta.log"); echo "nets that lost copper: $BROKEN"
# stubs for the MCU pins that have none: the three new pins (LED_) and every pin whose net lost its copper at a cut-out (the router cannot leave
# a 0.5 mm-pitch pad itself; without the stub the net is walled in); not USB (its pins keep the stubs they have)
# a pin of a broken net keeps no stub of its old route: all of them are fanned in one comb (an old stub beside a new comb walls the pin in)
python3 - "$W/delta.kicad_pcb" "$BROKEN" <<'PY' >> "$W/fan.log" 2>&1
import math, re, sys, pcbnew
b = pcbnew.LoadBoard(sys.argv[1]); want = set(sys.argv[2].split(","))
u = b.FindFootprintByReference("U300"); keep = []
pads = [p for p in u.Pads() if p.GetNetname() in want and re.match(r"^(MUX|BOOT0|BRAIN_|SENSE_|HOST_|SCAN_)", p.GetNetname())]
n = 0
for it in range(6):
    drop = []
    for t in b.GetTracks():
        if t.Type() == pcbnew.PCB_VIA_T or t.IsLocked() and False:
            continue
        for p in pads:
            if t.GetNetname() != p.GetNetname():
                continue
            ends = (t.GetStart(), t.GetEnd()); c = p.GetPosition()
            if any(p.HitTest(e) for e in ends) or (it and any(math.hypot(e.x - c.x, e.y - c.y) < 3e6 and not any(o is not t and o.GetNetname() == t.GetNetname() and o.HitTest(e, 20000) for o in b.GetTracks()) and not any(q.HitTest(e) for q in u.Pads()) for e in ends)):
                drop.append(t); break
    for t in drop:
        b.Remove(t); keep.append(t); n += 1
    if not drop:
        break
b.Save(sys.argv[1]); print("old stubs removed from the MCU pins of broken nets:", n)
PY
FANS="LED_,$(echo "$BROKEN" | tr ',' '\n' | grep -E '^(MUX|BOOT0|BRAIN_|SENSE_|HOST_|SCAN_)' | paste -sd, -)"
python3 tools/qfn_fanout.py "$W/delta.kicad_pcb" "$W/fan.kicad_pcb" "U300+via:$FANS" > "$W/fan.log" 2>&1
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
if [ -z "${POST_FROM:-}" ]; then
FAILS=""      # nets any stage left open (collected from the stage logs' "failed nets:" line)
note() { f=$(grep -E 'failed nets' "$W/s$i.log" | tail -1 | sed 's/.*failed nets: *//; s/ *|.*//'); [ -n "$f" ] && [ "$f" != none ] && FAILS="${FAILS:+$FAILS,}$f"; }
case ",$BROKEN," in *,+3V3,*) stage "+3V3" --width 0.4 --connect-limit 60; note;; esac
# the nets on the MCU's pins first, all together (a pin's neighbours must not wall it in before its own net has left: the new LED pins sit between old ones)
MCUN=$(python3 - "$W/fan.kicad_pcb" "$BROKEN" <<'PY'
import sys, pcbnew
b = pcbnew.LoadBoard(sys.argv[1]); want = set(sys.argv[2].split(",")) | {"LED_EN", "LED_FAULT", "LED_DATA3V3"}
print(",".join(sorted({p.GetNetname() for p in b.FindFootprintByReference("U300").Pads() if p.GetNetname() in want and p.GetNetname() != "+3V3" and not p.GetNetname().startswith("USB_")})))
PY
)
[ "${MCU_FIRST:-0}" = 1 ] || MCUN=""
if [ -n "$MCUN" ]; then stage "$MCUN" --connect-limit 60 ${XOPT:-}; note; fi
SENSEN=""
if [ "${SENSE_FIRST:-0}" = 1 ]; then      # the sensor lines first: short, 2 pads, and they set the analog quality (docs/leds.md 6.5)
  SENSEN=$(echo "$BROKEN" | tr ',' '\n' | grep -E '^SENSE_' | paste -sd, -)
  if [ -n "$SENSEN" ]; then stage "$SENSEN" --connect-limit 60 ${SENSE_OPT:-}; note; fi
fi
REST=$(echo "$BROKEN" | tr ',' '\n' | grep -v '^+3V3$' | grep -vxF -f <(echo "$MCUN" | tr ',' '\n') | grep -vxF -f <(echo "$SENSEN" | tr ',' '\n') | paste -sd, -)
if [ -n "$REST" ]; then stage "$REST" --connect-limit 60 ${XOPT:-}; note; fi
stage "$LINKS,$CTRL" --connect-limit 100; note
# nets that stayed open: pads walled in by rev A copper (the MCU's south pins, LED pads beside tracks).  Unlock everything except the
# nets that must not move, let the rip-up move what is in the way (it re-routes what it moves and restores all on failure), lock again.
# Up to three rounds; every round unlocks one more group of the old routing (round 1: not the supply, USB, clock, SWD, reset, LED nets;
# round 2: also the muxed sense lines may move; round 3: only USB, clocks and the reset stay).
KEEP1='^(USB_|CC[12]$|HSE_|VCAP|VDD12|NRST$|SWD|VBUS_RAW$|BOOT0$|\+3V3$|MUX\d_OUT$|LED_)'
KEEP2='^(USB_|CC[12]$|HSE_|VCAP|VDD12|NRST$|SWD|VBUS_RAW$|BOOT0$|\+3V3$|LED_)'
KEEP3='^(USB_|CC[12]$|HSE_|NRST$|SWD)'
for KEEP in "$KEEP1" "$KEEP2" "$KEEP3"; do
FAILED=$(echo "$FAILS" | tr ',' '\n' | sort -u | grep -v '^$' | paste -sd, -)
[ -z "$FAILED" ] && break
python3 - "$prev" "$KEEP" "$FAILED" <<'PY'
import sys, re, pcbnew
b = pcbnew.LoadBoard(sys.argv[1]); keep = re.compile(sys.argv[2]); fail = set(sys.argv[3].split(",")); n = 0
for t in b.GetTracks():
    if t.IsLocked() and (t.GetNetname() in fail or not keep.match(t.GetNetname())):
        t.SetLocked(False); n += 1
b.Save(sys.argv[1]); print("unlocked", n)
PY
FAILS=""
stage "$FAILED" --connect-limit 100; note
lock "$prev" "" > /dev/null
done
echo "still open after the rip-up rounds: ${FAILS:-none}"
[ -n "${STAGES_ONLY:-}" ] && { echo "stages only: $prev"; exit 0; }
stage "VBUS" --width 0.4
stage "LED_5V" --width 0.4 --bcu-extra 1.5 --connect-limit 200
stage "LED_5V" --width 0.4 --bcu-extra 1.5 --connect-limit 200
else prev="$POST_FROM"; i=99; fi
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
