#!/usr/bin/env python3
"""Route the mux select lines again, away from the analog nets and the crystal (tools/check_si.py's rules).

    python3 tools/si_reroute.py IN.kicad_pcb OUT.kicad_pcb WORKDIR [router options]

The Rust router has no coupling cost, so the keep-away is built into the board it sees: every analog track (SENSE_*, RAW_*,
MUXn_OUT) is SI_WIDEN (0.7) mm wider and fixed, and a block covers Y1 and 0.55 mm round it; the nets in SI_NETS (the selects and the scan strobe) are
ripped up and re-routed (negotiated).  The widening exists only in the router's input."""
import json
import os
import re
import subprocess
import sys

import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
ROUTER = os.path.join(HERE, "..", "router")
src, dst, work = sys.argv[1:4]
NETS = tuple(os.environ.get("SI_NETS", "MUX_S0,MUX_S1,MUX_S2,SCAN_STROBE").split(","))
WIDEN = float(os.environ.get("SI_WIDEN", "0.7"))
VICTIM = re.compile(r"^(SENSE_|RAW_|MUX\d_OUT$)")
stripped = os.path.join(work, "si_stripped.kicad_pcb")
if os.environ.get("SI_STRIP"):
    b = pcbnew.LoadBoard(src)
    for t in [t for t in b.GetTracks() if t.GetNetname() in NETS]:
        b.Remove(t)
    b.Save(stripped)
    os._exit(0)
subprocess.run([sys.executable] + sys.argv, env=dict(os.environ, SI_STRIP="1"), check=True, capture_output=True)
for ext in (".kicad_pro", ".kicad_dru"):
    s = os.path.splitext(src)[0] + ext
    if os.path.exists(s):
        open(os.path.splitext(stripped)[0] + ext, "w").write(open(s).read())
jin, jout = os.path.join(work, "si.json"), os.path.join(work, "si.result.json")
subprocess.run([sys.executable, os.path.join(ROUTER, "export_board.py"), stripped, jin], check=True, capture_output=True)
d = json.load(open(jin))
names = {n["code"]: n["name"] for n in d["nets"]}
for t in d["tracks"]:
    if VICTIM.match(names.get(t["net"], "")):
        t["w"] += WIDEN
        t["locked"] = True
y1 = [p for p in d["pads"] if p["ref"].startswith("Y1.")]
x0 = min(p["bbox"][0] for p in y1) - 0.55
y0 = min(p["bbox"][1] for p in y1) - 0.55
x1 = max(p["bbox"][2] for p in y1) + 0.55
y1_ = max(p["bbox"][3] for p in y1) + 0.55
poly = [[x0, y0], [x1, y0], [x1, y1_], [x0, y1_]]
d["pads"].append({"net": 0, "ref": "XTALKEEP.1", "layers": ["B.Cu"], "bbox": [x0, y0, x1, y1_], "pos": [(x0 + x1) / 2, (y0 + y1_) / 2],
                  "polys": {"B.Cu": poly}})
json.dump(d, open(jin, "w"))
r = subprocess.run([os.path.join(ROUTER, "target", "release", "steno-router"), "route", "--in", jin, "--out", jout, "--nets", ",".join(NETS),
                    "--rip-up", "--negotiate", "100000", "--width", "0.15", "--clr", "0.15", "--hole-margin", "0.35", "--threads", "4",
                    "--connect-limit", "400"] + sys.argv[4:], capture_output=True, text=True)
print(r.stderr.strip().splitlines()[-1])
subprocess.run([sys.executable, os.path.join(ROUTER, "import_tracks.py"), stripped, jout, dst], check=True, capture_output=True)
