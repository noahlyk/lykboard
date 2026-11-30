#!/usr/bin/env python3
"""Routing quality numbers for a routed board (information, not a pass/fail gate):

    python3 tools/route_quality.py [--pcb kicad/steno.kicad_pcb] [--json]

tracks and total length per outer layer, via count, how many segments run at 0 / 45 / 90 degrees (anything else is an
odd angle), segments shorter than 0.1 mm (router leftovers), acute bends (two same-net segments meeting at less than
90 degrees), and how much copper sits closer than a comfortable 0.2 mm (KiCad DRC at 0.2 mm clearance, outer layers).
The hard spec lives in `check_spec.py` and `pcb/fab_spec.json`; use this to compare two routings."""
import argparse
import collections
import json
import math
import os
import shutil
import subprocess
import sys
import tempfile

import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
M = 1e6


def comfortable_count(pcb, clearance=0.2):
    """clearance violations at a comfortable spacing (KiCad DRC on a private copy with that single rule)"""
    with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as t:
        shutil.copy(pcb, os.path.join(t, "q.kicad_pcb"))
        with open(os.path.join(t, "q.kicad_dru"), "w") as f:
            f.write('(version 1)\n(rule "q" (constraint clearance (min %.3fmm)))\n' % clearance)
        with open(os.path.join(t, "q.kicad_pro"), "w") as f:
            json.dump({"board": {"design_settings": {"rules": {"min_clearance": clearance}}}}, f)
        out = os.path.join(t, "d.json")
        subprocess.run(["kicad-cli", "pcb", "drc", "--severity-all", "--refill-zones", "--format", "json", "-o", out,
                        os.path.join(t, "q.kicad_pcb")], capture_output=True)
        if not os.path.exists(out):
            return None
        return sum(1 for v in json.load(open(out)).get("violations", []) if v["type"] == "clearance")


def report(pcb):
    b = pcbnew.LoadBoard(pcb)
    layers = {pcbnew.F_Cu: "F.Cu", pcbnew.B_Cu: "B.Cu"}
    length = collections.Counter()
    count = collections.Counter()
    angle = collections.Counter()
    short = 0
    ends = collections.defaultdict(list)
    vias = 0
    for t in b.GetTracks():
        if t.GetClass() == "PCB_VIA":
            vias += 1
            continue
        if t.GetLayer() not in layers:
            continue
        L = t.GetLength() / M
        name = layers[t.GetLayer()]
        length[name] += L
        count[name] += 1
        if L < 0.1:
            short += 1
        dx, dy = (t.GetEnd().x - t.GetStart().x) / M, (t.GetEnd().y - t.GetStart().y) / M
        a = abs(math.degrees(math.atan2(dy, dx))) % 90
        angle["45" if abs(a - 45) < 0.5 else "0/90" if a < 0.5 or a > 89.5 else "odd"] += 1
        for p, q in ((t.GetStart(), t.GetEnd()), (t.GetEnd(), t.GetStart())):
            ends[(t.GetNetCode(), t.GetLayer(), p.x, p.y)].append((q.x - p.x, q.y - p.y))
    acute = 0
    for v in ends.values():
        if len(v) == 2:
            (ax, ay), (bx, by) = v
            na, nb = math.hypot(ax, ay), math.hypot(bx, by)
            if na and nb and (ax * bx + ay * by) / (na * nb) > 1e-6:        # the angle between them is under 90 degrees
                acute += 1
    return {"tracks": dict(count), "length_mm": {k: round(v, 1) for k, v in length.items()}, "vias": vias,
            "angles": dict(angle), "segments_under_0.1mm": short, "acute_bends": acute,
            "clearance_under_0.2mm": comfortable_count(pcb)}


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=os.path.join(ROOT, "kicad", "steno.kicad_pcb"))
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args()
    r = report(a.pcb)
    print(json.dumps(r) if a.json else "\n".join("%-24s %s" % (k, v) for k, v in r.items()))


if __name__ == "__main__":
    main()
