#!/usr/bin/env python3
"""Move GND vias whose drill touches SMD pad copper off the pad, with a short stub from the pad to the via.

    python3 tools/via_off_pads.py IN.kicad_pcb OUT.kicad_pcb [--box X0,Y0,X1,Y1]     (box: key-area mm, default the brain patch)

tools/gnd_islands.py drops a via into a GND pour island that holds a GND pad but no via; around a small part that island
is often just the pad's own pocket, so the via's drill lands on the pad edge (solder wicks down it; check_mfg.py
"via hole near pad").  For each such unlocked via inside the box (rev A copper is locked by tools/route_delta.sh): try spots 0.75-2.0 mm from the pad centre (8 directions,
nearest first) where the drill keeps 0.05 mm from every pad's copper, the via keeps 0.15 mm from other nets on both
outer layers and 0.25 mm hole to hole, and a 0.25 mm stub from the pad centre to it keeps 0.15 mm from other nets;
move the via there and add the stub.  Run tools/finalize.py afterwards (zone refill).
"""
import argparse
import math

import pcbnew

ap = argparse.ArgumentParser()
ap.add_argument("src")
ap.add_argument("dst")
ap.add_argument("--box", default="135,93,188,118")
a = ap.parse_args()
M = 1e6
KX0 = KY0 = 42.0
bx0, by0, bx1, by1 = (float(v) for v in a.box.split(","))
b = pcbnew.LoadBoard(a.src)
gnd = b.FindNet("GND").GetNetCode()
pads = [p for f in b.GetFootprints() for p in f.Pads()]
smd = [p for p in pads if p.GetAttribute() == pcbnew.PAD_ATTRIB_SMD]
LAYERS = (pcbnew.F_Cu, pcbnew.B_Cu)


def drill_hits_pad(v, pos):
    h = pcbnew.SHAPE_CIRCLE(pos, v.GetDrill() // 2)
    for p in smd:
        for L in LAYERS:
            if p.IsOnLayer(L) and p.GetEffectiveShape(L).Collide(h, int(0.05 * M)):
                return True
    return False


def clear(shape, layers, skip):
    for t in b.GetTracks():
        if t is skip or t.GetNetCode() == gnd:
            continue
        if (t.Type() == pcbnew.PCB_VIA_T or t.GetLayer() in layers) and t.GetEffectiveShape().Collide(shape, int(0.15 * M)):
            return False
    for p in pads:
        if p.GetNetCode() == gnd:
            continue
        for L in layers:
            if p.IsOnLayer(L) and p.GetEffectiveShape(L).Collide(shape, int(0.15 * M)):
                return False
    return True


def holes_ok(pos, skip, r):
    for t in b.GetTracks():
        if t is not skip and t.Type() == pcbnew.PCB_VIA_T:
            if (t.GetPosition() - pos).EuclideanNorm() < (t.GetDrill() / 2 + r + 0.25 * M):
                return False
    for p in pads:
        if p.HasHole() and p.GetEffectiveHoleShape().Collide(pcbnew.SHAPE_CIRCLE(pos, int(r)), int(0.25 * M)):
            return False
    return True


moved = left = 0
for v in [t for t in b.GetTracks() if t.Type() == pcbnew.PCB_VIA_T and t.GetNetCode() == gnd]:
    x, y = v.GetPosition().x / M - KX0, v.GetPosition().y / M - KY0
    if v.IsLocked() or not (bx0 <= x <= bx1 and by0 <= y <= by1) or not drill_hits_pad(v, v.GetPosition()):
        continue                       # (locked = rev A copper: left alone)
    hit = [p for p in smd if p.GetNetCode() == gnd and p.GetEffectiveShape(pcbnew.B_Cu).Collide(
        pcbnew.SHAPE_CIRCLE(v.GetPosition(), v.GetDrill() // 2), int(0.05 * M))]
    if not hit:
        left += 1
        continue
    pad = hit[0]
    c = pad.GetPosition()
    cands = []
    for r in [0.75 + 0.05 * k for k in range(26)]:
        for k in range(8):                    # 45-degree steps only (route_quality counts odd angles)
            ang = 2 * math.pi * k / 8
            cands.append((r, pcbnew.VECTOR2I(int(c.x + r * M * math.cos(ang)), int(c.y + r * M * math.sin(ang)))))
    done = False
    for r, pos in cands:
        if drill_hits_pad(v, pos) or not holes_ok(pos, v, v.GetDrill() / 2):
            continue
        if not clear(pcbnew.SHAPE_CIRCLE(pos, v.GetWidth(pcbnew.F_Cu) // 2), LAYERS, v):
            continue
        stub = pcbnew.SHAPE_SEGMENT(c, pos, int(0.25 * M))
        if not clear(stub, (pcbnew.B_Cu,), v):
            continue
        v.SetPosition(pos)
        t = pcbnew.PCB_TRACK(b)
        t.SetStart(c); t.SetEnd(pos); t.SetWidth(int(0.25 * M)); t.SetLayer(pcbnew.B_Cu); t.SetNetCode(gnd)
        b.Add(t)
        moved += 1
        done = True
        print("moved the via on %s pad %s %.2f mm out" % (pad.GetParentFootprint().GetReference(), pad.GetNumber(), r))
        break
    if not done:
        left += 1
        print("no spot for the via on %s pad %s" % (pad.GetParentFootprint().GetReference(), pad.GetNumber()))
b.Save(a.dst)
print("via_off_pads: %d moved, %d left" % (moved, left))
