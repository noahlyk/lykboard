#!/usr/bin/env python3
"""Routing quality numbers for a routed board (information, not a pass/fail gate):

    python3 tools/route_quality.py [--pcb kicad/steno.kicad_pcb] [--json]

tracks and total length per outer layer, via count, how many segments run at 0 / 45 / 90 degrees (anything else is an
odd angle), stubs under 0.01 mm and exact duplicate segments (router leftovers), acute bends (two same-net segments meeting at less than
90 degrees away from a pad or via), and how much copper sits closer than a comfortable 0.2 mm (KiCad DRC at 0.2 mm clearance, outer layers).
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


def midrun(b):
    """(width changes, jogs): joints of exactly two segments of a net that are not on a pad or via, where the width changes;
    and segments under 0.5 mm with such a joint at both ends (a jog or a step inside one run)"""
    vias, pads, ends = collections.defaultdict(list), collections.defaultdict(list), collections.defaultdict(list)
    for f in b.GetFootprints():
        for p in f.Pads():
            pads[p.GetNetname()].append(p)
    segs = []
    for t in b.GetTracks():
        if t.GetClass() == "PCB_VIA":
            vias[t.GetNetname()].append((t.GetPosition().x, t.GetPosition().y, t.GetWidth(pcbnew.F_Cu) / 2))
        else:
            segs.append(t)
            for q in (t.GetStart(), t.GetEnd()):
                ends[(t.GetNetname(), t.GetLayer(), q.x, q.y)].append(t.GetWidth())
    mid = set()
    for (net, layer, x, y), w in ends.items():
        if len(w) != 2 or any((vx - x) ** 2 + (vy - y) ** 2 <= r * r for vx, vy, r in vias[net]):
            continue
        if not any(p.IsOnLayer(layer) and p.HitTest(pcbnew.VECTOR2I(x, y)) for p in pads[net]):
            mid.add((net, layer, x, y))
    changes = sum(1 for k in mid if ends[k][0] != ends[k][1])
    jogs = sum(1 for t in segs if t.GetLength() < 0.5 * M and
               all((t.GetNetname(), t.GetLayer(), q.x, q.y) in mid for q in (t.GetStart(), t.GetEnd())))
    return changes, jogs


def report(pcb):
    b = pcbnew.LoadBoard(pcb)
    layers = {pcbnew.F_Cu: "F.Cu", pcbnew.B_Cu: "B.Cu"}
    length = collections.Counter()
    count = collections.Counter()
    angle = collections.Counter()
    stubs = dup = 0
    short = 0
    tiny = 0
    narrow = 0.0
    wide_power = 0.0
    ends = collections.defaultdict(list)
    seen = set()
    vias = 0
    anchors = set()                                  # pads and vias: where several segments meet legitimately
    for f in b.GetFootprints():
        for pad in f.Pads():
            anchors.add((pad.GetPosition().x, pad.GetPosition().y))
    for t in b.GetTracks():
        if t.GetClass() == "PCB_VIA":
            vias += 1
            anchors.add((t.GetPosition().x, t.GetPosition().y))
            continue
        if t.GetLayer() not in layers:
            continue
        L = t.GetLength() / M
        name = layers[t.GetLayer()]
        length[name] += L
        count[name] += 1
        if 0.01 <= L < 0.2:
            tiny += 1
        if not t.GetNetname().startswith("USB_D"):
            if t.GetWidth() < 0.2 * M - 1:
                narrow += L
            if t.GetNetname().startswith(("+3V3", "VBUS")) and t.GetWidth() >= 0.4 * M - 1:
                wide_power += L
        if L < 0.01:
            stubs += 1
        elif L < 0.05 and (t.GetStart().x, t.GetStart().y) not in anchors and (t.GetEnd().x, t.GetEnd().y) not in anchors:
            short += 1
        a, c = (t.GetStart().x, t.GetStart().y), (t.GetEnd().x, t.GetEnd().y)
        key = (t.GetNetCode(), t.GetLayer(), min(a, c), max(a, c))
        dup += key in seen
        seen.add(key)
        dx, dy = (t.GetEnd().x - t.GetStart().x) / M, (t.GetEnd().y - t.GetStart().y) / M
        a = abs(math.degrees(math.atan2(dy, dx))) % 90
        angle["45" if abs(a - 45) < 0.5 else "0/90" if a < 0.5 or a > 89.5 else "odd"] += 1
        for p, q in ((t.GetStart(), t.GetEnd()), (t.GetEnd(), t.GetStart())):
            ends[(t.GetNetCode(), t.GetLayer(), p.x, p.y)].append((q.x - p.x, q.y - p.y))
    acute = 0
    for k, v in ends.items():
        if len(v) == 2 and (k[2], k[3]) not in anchors:
            (ax, ay), (bx, by) = v
            na, nb = math.hypot(ax, ay), math.hypot(bx, by)
            if na and nb and (ax * bx + ay * by) / (na * nb) > 1e-6:        # the angle between them is under 90 degrees
                acute += 1
    changes, jogs = midrun(b)
    return {"midrun_width_changes": changes, "midrun_jogs_under_0.5mm": jogs, "tracks": dict(count), "length_mm": {k: round(v, 1) for k, v in length.items()}, "vias": vias,
            "angles": dict(angle), "stubs_under_0.01mm": stubs, "duplicate_segments": dup, "jogs_under_0.05mm_off_pads": short,
            "acute_bends_off_pads": acute, "segments_0.01_to_0.2mm": tiny, "length_under_0.2mm_wide_non_usb_mm": round(narrow, 1), "power_length_at_0.4mm": round(wide_power, 1), "clearance_under_0.2mm": comfortable_count(pcb)}


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=os.path.join(ROOT, "kicad", "steno.kicad_pcb"))
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args()
    r = report(a.pcb)
    print(json.dumps(r) if a.json else "\n".join("%-24s %s" % (k, v) for k, v in r.items()))


if __name__ == "__main__":
    main()
