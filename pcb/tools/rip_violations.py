#!/usr/bin/env python3
"""Take out the copper KiCad's DRC objects to, for the router to lay again (tools/route_all.sh, the repair loop).

    python3 tools/rip_violations.py IN.kicad_pcb OUT.kicad_pcb

Removes every track and via named in a clearance / edge-clearance / hole-clearance / crossing / short violation and every
dangling one.  For a clearance violation between two tracks one removal is enough, but both go: the router decides.
GND / +3V3A vias stay (they feed the planes).  Prints the DRC counts it started from."""
import collections
import json
import os
import subprocess
import sys

import pcbnew

TYPES = ("clearance", "copper_edge_clearance", "hole_clearance", "hole_to_hole", "tracks_crossing", "shorting_items",
         "track_dangling", "via_dangling")


def main(src, dst):
    out = dst + ".drc.json"
    subprocess.run(["kicad-cli", "pcb", "drc", "--severity-all", "--refill-zones", "--format", "json", "-o", out, src],
                   capture_output=True, check=False)
    with open(out) as f:
        rep = json.load(f)
    os.remove(out)
    bad = set()
    counts = collections.Counter()
    for v in rep["violations"]:
        if v["type"] in TYPES:
            counts[v["type"]] += 1
            bad.update(i["uuid"] for i in v["items"])
    print("rip:", dict(counts), "unconnected", len(rep["unconnected_items"]), flush=True)
    b = pcbnew.LoadBoard(src)
    dead = [t for t in b.GetTracks() if t.m_Uuid.AsString() in bad
            and not (t.Type() == pcbnew.PCB_VIA_T and t.GetNetname() in ("GND", "+3V3A"))]
    for t in dead:
        b.Remove(t)
    b.Save(dst)
    print("rip: %d items removed" % len(dead), flush=True)


main(sys.argv[1], sys.argv[2])
os._exit(0)
