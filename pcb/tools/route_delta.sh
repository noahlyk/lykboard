#!/bin/bash
# Rev B: add the parts the generator has and the routed board lacks (the ESP32-S3 brain block), route only their nets,
# clean up and check, without re-routing rev A copper (the last step moves the vias that sit against SMD pads).  The routed rev A board stays as it is (Freerouting is not
# deterministic and the committed board carries post-route work: pcb/README.md 3).
#   pcb/tools/route_delta.sh [WORKDIR]        (default ~/.cache/steno-delta; result WORKDIR/final.kicad_pcb, DRC in drc.log)
# IN: the routed rev A board (default: git show <REVA>:pcb/kicad/steno.kicad_pcb, REVA=1b624d9, the last rev A commit).
# Steps:
#  1. generate.py into WORKDIR/gen (unrouted, with the brain);  2. add_parts.py: copy the new parts and the new U300 pad
#     nets onto the routed board, refill;  3. lock every rev A track and via (the router's rip-up may not move them);
#  3b. brain_decap.py: the 0402 decoupling / load caps wired straight to their pins, a GND via at each (locked);
#  4. qfn_fanout.py: comb stubs out of the ESP32-S3 (0.4 mm) and the new U300 pins (0.5 mm), around those caps;
#  5. the Rust router in stages, each stage's copper locked before the next (later nets must not rip it up):
#     QSPI + crystal + VDD_SPI, the GPIO45 strap, +3V3B / VBUS, the brain's USB pads, then the ten link nets twice:
#     first F723 -> J400 with the ESP pins hidden, then J400 -> ESP, then two open passes;
#  6. join_gaps.py (twice: grid ends a hair short of off-grid pads), finalize, gnd_islands (minus vias on the ESP's
#     exposed-pad vias), upsize_small_vias, spec_fix, route_polish (each + finalize), 3D models, silk, check_spec,
#     a re-stub of bare ESP pins + one router pass, via_off_pads.py (mask dam) + finalize, check_drc.  Copy WORKDIR/final.kicad_pcb to pcb/kicad/ only when drc.log shows 0 violations / 0 unconnected.
set -u
HERE=$(cd "$(dirname "$0")" && pwd); P=$(dirname "$HERE"); cd "$P"
W="${1:-$HOME/.cache/steno-delta}"; mkdir -p "$W/gen"
REVA="${REVA:-1b624d9}"
BIN=router/target/release/steno-router
[ -x "$BIN" ] || { echo "build the router first: (cd pcb/router && cargo build --release)"; exit 2; }
pro() { for s in "$@"; do cp kicad/steno.kicad_pro "$W/$s.kicad_pro"; cp kicad/steno.kicad_dru "$W/$s.kicad_dru"; done; }
if [ -n "${IN:-}" ]; then cp "$IN" "$W/reva.kicad_pcb"; else git show "$REVA:pcb/kicad/steno.kicad_pcb" > "$W/reva.kicad_pcb"; fi
# every board gets the project's rules beside it (without them pcbnew writes a default .kicad_pro: other net classes,
# other clearances, a different route)
pro reva merged decap fan s1 s2 s3 s4 s5 s5-hidden s6 s7 s8
cp fab_spec.json "$W/"
# generate.py has C314 beside U300 pin 55 (datasheet audit 2026-12-07): the same move on the rev A copper
python3 tools/audit_fix.py --pcb "$W/reva.kicad_pcb" c314 > "$W/c314.log" 2>&1 || { cat "$W/c314.log"; exit 1; }
# NOT covered: the USB switch U304 (generate.py has it): run tools/usb_switch.py and route its FS pair / SEL / +3V3 (pcb/HISTORY.md 12)
STENO_OUT="$W/gen" nice -n 10 python3 tools/generate.py > "$W/gen.log" 2>&1 || { tail "$W/gen.log"; exit 1; }
python3 tools/add_parts.py --routed "$W/reva.kicad_pcb" --gen "$W/gen/steno.kicad_pcb" --out "$W/merged.kicad_pcb" > "$W/add.log" 2>&1 || { cat "$W/add.log"; exit 1; }
python3 - "$W/merged.kicad_pcb" >> "$W/add.log" 2>&1 <<'PY'
import sys, pcbnew
b = pcbnew.LoadBoard(sys.argv[1]); n = 0
for t in b.GetTracks():
    if not t.IsLocked():
        t.SetLocked(True); n += 1
b.Save(sys.argv[1]); print("rev A copper locked:", n)
PY
python3 tools/brain_decap.py "$W/merged.kicad_pcb" "$W/decap.kicad_pcb" > "$W/decap.log" 2>&1 || { cat "$W/decap.log"; exit 1; }
python3 tools/qfn_fanout.py "$W/decap.kicad_pcb" "$W/fan.kicad_pcb" U400 U300+via:BRAIN_,HOST_IRQ > "$W/fan.log" 2>&1
LINK=BRAIN_SCK,BRAIN_MOSI,BRAIN_MISO,BRAIN_CS,BRAIN_TXD,BRAIN_RXD,BRAIN_EN,BRAIN_IRQ,HOST_IRQ,BRAIN_BOOT
prev="$W/fan.kicad_pcb"; i=0
for nets in "QSPI_CLK,QSPI_CS,QSPI_IO0,QSPI_IO1,QSPI_IO2,QSPI_IO3,BRAIN_XN,BRAIN_XP" "BRAIN_GPIO45" "+3V3B,VBUS" \
            "BRAIN_USB_DP,BRAIN_USB_DM" "HIDE:U400:$LINK" "$LINK" "" ""; do
  i=$((i+1)); out="$W/s$i.kicad_pcb"; src="$prev"; : > "$W/s$i.log"
  case "$nets" in HIDE:*)
    rest=${nets#HIDE:}; ref=${rest%%:*}; nets=${rest#*:}; src="$W/s$i-hidden.kicad_pcb"
    python3 - "$prev" "$src" "$nets" "$ref" >> "$W/s$i.log" 2>&1 <<'PY'
import sys, pcbnew
b = pcbnew.LoadBoard(sys.argv[1]); ns = set(sys.argv[3].split(","))
u = b.FindFootprintByReference(sys.argv[4]); c = u.GetPosition(); codes = set(); hid = {"pads": {}, "tracks": {}}
for p in u.Pads():                     # the part's pads of these nets and its stubs become net-less obstacles
    if p.GetNetname() in ns:
        codes.add(p.GetNetCode()); hid["pads"][p.m_Uuid.AsString()] = p.GetNetname(); p.SetNetCode(0)
for t in b.GetTracks():
    if t.GetNetCode() in codes and max(abs(t.GetStart().x - c.x), abs(t.GetStart().y - c.y)) < 7e6:
        hid["tracks"][t.m_Uuid.AsString()] = t.GetNetname(); t.SetNetCode(0)
b.Save(sys.argv[2]); print("hid", sys.argv[4], "pads of", len(codes), "nets")
import json; json.dump(hid, open(sys.argv[2] + ".hidden.json", "w"))
PY
  esac
  a=(); [ -n "$nets" ] && a=(--nets "$nets")
  python3 router/export_board.py "$src" "$W/s$i.json" >> "$W/s$i.log" 2>&1
  nice -n 10 "$BIN" route --in "$W/s$i.json" --out "$W/s$i.result.json" --rip-up --second-pass --hole-margin 0.35 \
      --threads 4 "${a[@]}" >> "$W/s$i.log" 2>&1
  # import into the board the router saw (net codes match it), then give hidden items their nets back by name
  python3 router/import_tracks.py "$src" "$W/s$i.result.json" "$out" >> "$W/s$i.log" 2>&1
  if [ "$src" != "$prev" ]; then python3 - "$out" "$src.hidden.json" >> "$W/s$i.log" 2>&1 <<'PY'
import json, sys, pcbnew
b = pcbnew.LoadBoard(sys.argv[1]); h = json.load(open(sys.argv[2])); n = 0
for f in b.GetFootprints():
    for p in f.Pads():
        if p.m_Uuid.AsString() in h["pads"]:
            p.SetNet(b.FindNet(h["pads"][p.m_Uuid.AsString()])); n += 1
for t in b.GetTracks():
    if t.m_Uuid.AsString() in h["tracks"]:
        t.SetNet(b.FindNet(h["tracks"][t.m_Uuid.AsString()])); n += 1
b.Save(sys.argv[1]); print("unhid", n)
PY
  fi
  if [ -n "$nets" ]; then python3 - "$out" "$nets" >> "$W/s$i.log" 2>&1 <<'PY'
import sys, pcbnew
b = pcbnew.LoadBoard(sys.argv[1]); ns = set(sys.argv[2].split(",")); n = 0
for t in b.GetTracks():
    if t.GetNetname() in ns and not t.IsLocked():
        t.SetLocked(True); n += 1
b.Save(sys.argv[1]); print("locked", n)
PY
  fi
  echo "stage $i: $(grep -E 'failed nets' "$W/s$i.log" | tail -1 | sed 's/.*failed nets/failed nets/')"
  prev="$out"
done
pro j1 j2 p1 p2 p2b p3 p4 p4f p5 p5f p6 p7 p8 p9 p10 final
python3 tools/join_gaps.py "$prev" "$W/j1.kicad_pcb" > "$W/post.log" 2>&1
python3 tools/join_gaps.py "$W/j1.kicad_pcb" "$W/j2.kicad_pcb" >> "$W/post.log" 2>&1
python3 tools/finalize.py --in "$W/j2.kicad_pcb" --out "$W/p1.kicad_pcb" >> "$W/post.log" 2>&1
python3 tools/gnd_islands.py "$W/p1.kicad_pcb" "$W/p2.kicad_pcb" >> "$W/post.log" 2>&1
python3 - "$W/p2.kicad_pcb" "$W/p2b.kicad_pcb" >> "$W/post.log" 2>&1 <<'PY'
import sys, pcbnew
b = pcbnew.LoadBoard(sys.argv[1])
holes = [p for p in b.FindFootprintByReference("U400").Pads() if p.HasHole()]       # the exposed pad's own vias
kill = [v for v in b.GetTracks() if v.Type() == pcbnew.PCB_VIA_T and
        any(h.GetEffectiveHoleShape().Collide(v.GetEffectiveHoleShape(), int(0.25e6)) for h in holes)]
for v in kill:
    b.Remove(v)
b.Save(sys.argv[2]); print("removed %d vias on the ESP32-S3 exposed-pad vias" % len(kill))
PY
python3 tools/finalize.py --in "$W/p2b.kicad_pcb" --out "$W/p3.kicad_pcb" >> "$W/post.log" 2>&1
python3 tools/upsize_small_vias.py "$W/p3.kicad_pcb" "$W/p4.kicad_pcb" >> "$W/post.log" 2>&1 && python3 tools/finalize.py --in "$W/p4.kicad_pcb" --out "$W/p4f.kicad_pcb" >> "$W/post.log" 2>&1
python3 tools/spec_fix.py --in "$W/p4f.kicad_pcb" --out "$W/p5.kicad_pcb" >> "$W/post.log" 2>&1 && python3 tools/finalize.py --in "$W/p5.kicad_pcb" --out "$W/p5f.kicad_pcb" >> "$W/post.log" 2>&1
python3 tools/route_polish.py --in "$W/p5f.kicad_pcb" --out "$W/p6.kicad_pcb" >> "$W/post.log" 2>&1 && python3 tools/finalize.py --in "$W/p6.kicad_pcb" --out "$W/p7.kicad_pcb" >> "$W/post.log" 2>&1
# a clean-up can cut a stub whose route left on the other layer without a via: stub the bare ESP pins again, route what is open
python3 tools/qfn_fanout.py "$W/p7.kicad_pcb" "$W/p8.kicad_pcb" U400 >> "$W/post.log" 2>&1
ROUTER_BIN="$BIN" nice -n 10 router/route.sh "$W/p8.kicad_pcb" "$W/p9.kicad_pcb" >> "$W/post.log" 2>&1
# last: every via out to the solder-mask dam from every SMD pad, rev A's too (fab_spec "via_pad"; check_via_pad.py)
python3 tools/via_off_pads.py "$W/p9.kicad_pcb" "$W/p10.kicad_pcb" >> "$W/post.log" 2>&1 || { tail "$W/post.log"; exit 1; }
python3 tools/finalize.py --in "$W/p10.kicad_pcb" --out "$W/final.kicad_pcb" >> "$W/post.log" 2>&1
pro final
python3 tools/attach_3d_models.py --in "$W/final.kicad_pcb" >> "$W/post.log" 2>&1 || true
python3 tools/silk.py --pcb "$W/final.kicad_pcb" > "$W/silk.log" 2>&1 || true
python3 tools/check_spec.py --pcb "$W/final.kicad_pcb" > "$W/spec.log" 2>&1 || true
python3 tools/check_drc.py --pcb "$W/final.kicad_pcb" > "$W/drc.log" 2>&1 || true
tail -1 "$W/spec.log"; tail -1 "$W/drc.log"
