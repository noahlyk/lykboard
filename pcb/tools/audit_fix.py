#!/usr/bin/env python3
"""Small, local, scripted fixes for findings of the audit checkers (`check_mfg.py`, `check_connectivity.py`).

    python3 tools/audit_fix.py [--pcb kicad/steno.kicad_pcb] [--dry-run] STEP...

Steps (each is idempotent and prints what it changed):
  j2-relief     the 5 plated pads of J2 (the SWD pad row) get a per-pad thermal relief instead of the solid connection of
                the outer pours: they are hand-soldered pins (a header or wires) and a solid 4-layer connection steals the heat
  dedupe-stacked delete a segment lying entirely inside another of the same net / layer (doubled copper, 13 of them: 0.37 mm
                GND bars stacked on the 1.64 mm bars of the mux GND pins)
  vias-off-pads move every via whose drilled hole breaks into a pad (check_mfg.via_holes_near_pads) away from the pad by the
                overlap plus 0.02 mm, carrying the track ends that sit on the via centre; J1's shield pad is skipped
After a run: kicad-cli DRC, tools/check_spec.py, check_usb.py and the tests have to stay green (the caller runs them).
Needs python pcbnew; `git checkout kicad/steno.kicad_pro` after KiCad tools ran."""
import argparse
import math
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbq  # noqa: E402
import check_mfg  # noqa: E402
from pcbq import pcbnew, M  # noqa: E402


def j2_relief(b):
    n = 0
    f = b.FindFootprintByReference("J2")
    for p in f.Pads():
        if p.GetLocalZoneConnection() != pcbnew.ZONE_CONNECTION_THT_THERMAL:
            p.SetLocalZoneConnection(pcbnew.ZONE_CONNECTION_THT_THERMAL)
            n += 1
    return "J2: %d pad(s) set to thermal relief" % n


SKIP = ("J1", "U300", "Y1", "PP2")           # crowded fan-out and crystal area: not moved by script (see report)
SKIP_PADS = (("U202", "10"), ("U203", "11"), ("U203", "7"))   # U202 10: the nudge turns the 45 degree jog into an odd angle (test_route_polish); U203: next to the MUX_S0 column at x 252.25: moving either via breaks the 0.15 mm clearance (DRC) or shorts into a GND via


def vias_off_pads(b, margin=0.02):
    segs, vias = pcbq.tracks(b)
    done = []
    for _ in range(3):
        hits = [h for h in check_mfg.via_holes_near_pads(b, 0.0) if h[3] not in SKIP and (h[3], h[4]) not in SKIP_PADS]
        if not hits:
            break
        for net, x, y, ref, num, gap in hits:
            v = next((v for v in vias if abs(v.GetPosition().x / M - x) < 1e-3 and abs(v.GetPosition().y / M - y) < 1e-3), None)
            if v is None:
                continue
            pad = next(p for p in b.FindFootprintByReference(ref).Pads() if p.GetNumber() == num)
            bb = pad.GetBoundingBox()
            old = v.GetPosition()
            cx = min(max(old.x, bb.GetLeft()), bb.GetRight())                      # nearest point of the pad's box
            cy = min(max(old.y, bb.GetTop()), bb.GetBottom())
            dx, dy = old.x - cx, old.y - cy
            d = math.hypot(dx, dy)
            if d == 0:
                continue                                                           # centre inside the pad: not a nudge
            step = (-gap + margin) * M
            new = pcbnew.VECTOR2I(int(old.x + dx / d * step), int(old.y + dy / d * step))
            for t in segs:
                if t.GetNetname() == v.GetNetname():
                    if abs(t.GetStart().x - old.x) < 2000 and abs(t.GetStart().y - old.y) < 2000:
                        t.SetStart(new)
                    if abs(t.GetEnd().x - old.x) < 2000 and abs(t.GetEnd().y - old.y) < 2000:
                        t.SetEnd(new)
            v.SetPosition(new)
            done.append((net, old.x / M, old.y / M, new.x / M, new.y / M, ref, num))
    return done


def dedupe_stacked(b):
    """delete a track segment that lies entirely inside another segment of the same net, layer and direction (and is no
    wider): it adds no copper and only a redundant, doubled stub.  Returns [(net, layer, x, y, length mm)]"""
    segs, _ = pcbq.tracks(b)
    out, gone = [], set()
    for a in segs:
        for c in segs:
            if a is c or id(c) in gone or a.GetNetname() != c.GetNetname() or a.GetLayer() != c.GetLayer() or a.GetWidth() > c.GetWidth():
                continue
            cs, ce = c.GetStart(), c.GetEnd()
            dx, dy = ce.x - cs.x, ce.y - cs.y
            L2 = float(dx * dx + dy * dy)
            if not L2:
                continue
            ok = True
            for p in (a.GetStart(), a.GetEnd()):
                u = ((p.x - cs.x) * dx + (p.y - cs.y) * dy) / L2
                if not -1e-9 <= u <= 1 + 1e-9 or math.hypot(p.x - (cs.x + u * dx), p.y - (cs.y + u * dy)) > 2000:
                    ok = False
            if ok:
                out.append((a.GetNetname(), b.GetLayerName(a.GetLayer()), a.GetStart().x / M, a.GetStart().y / M, a.GetLength() / M))
                gone.add(id(a))
                b.Remove(a)
                break
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=pcbq.DEFAULT_PCB)
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("steps", nargs="+", choices=["j2-relief", "vias-off-pads", "dedupe-stacked"])
    a = ap.parse_args()
    b = pcbq.load(a.pcb)
    for s in a.steps:
        if s == "j2-relief":
            print(j2_relief(b))
        elif s == "dedupe-stacked":
            for d in dedupe_stacked(b):
                print("removed %s %s (%.3f, %.3f) %.2f mm: inside another segment" % d)
        else:
            for d in vias_off_pads(b):
                print("via %s (%.3f, %.3f) -> (%.3f, %.3f) away from %s pad %s" % d)
    if not a.dry_run:
        b.Save(a.pcb)


if __name__ == "__main__":
    main()
