#!/usr/bin/env python3
"""Merge vias of one net that sit on (or against) each other: the negotiated router checks via spacing only against other nets.

    python3 tools/dedup_vias.py IN.kicad_pcb OUT.kicad_pcb

Two vias of the same net whose holes are closer than 0.25 mm edge to edge: the second one goes, and every track end that
sat on it moves onto the first (the vias are at most 0.55 mm apart, so the move is inside the removed via's own copper).
A via closer than 0.25 mm to a plated pad hole is removed."""
import sys

import pcbnew

M = 1e6
b = pcbnew.LoadBoard(sys.argv[1])
vias = [t for t in b.GetTracks() if t.Type() == pcbnew.PCB_VIA_T]
tracks = [t for t in b.GetTracks() if t.Type() == pcbnew.PCB_TRACE_T]
vias.sort(key=lambda v: not v.IsLocked())          # keep the locked one
ends = {}
for t in tracks:
    for which in (0, 1):
        p = t.GetStart() if which == 0 else t.GetEnd()
        ends.setdefault((t.GetNetCode(), p.x, p.y), []).append((t, which))
kept, gone = [], []
for v in vias:
    p = v.GetPosition()
    for k in kept:
        q = k.GetPosition()
        gap = ((p.x - q.x) ** 2 + (p.y - q.y) ** 2) ** 0.5 - (v.GetDrill() + k.GetDrill()) / 2
        if k.GetNetCode() == v.GetNetCode() and gap < 0.25 * M:
            for t, which in ends.pop((v.GetNetCode(), p.x, p.y), []):
                if which == 0:
                    t.SetStart(pcbnew.VECTOR2I(q.x, q.y))
                else:
                    t.SetEnd(pcbnew.VECTOR2I(q.x, q.y))
                ends.setdefault((v.GetNetCode(), q.x, q.y), []).append((t, which))
            gone.append(v)
            break
    else:
        kept.append(v)
holes = [p for f in b.GetFootprints() for p in f.Pads() if p.HasHole() and p.GetAttribute() == pcbnew.PAD_ATTRIB_PTH]
for v in kept:                                   # a plane via against a plated hole (the ESP32-S3's exposed-pad vias): not needed
    if any(h.GetEffectiveHoleShape().Collide(v.GetEffectiveHoleShape(), int(0.25 * M)) for h in holes):
        gone.append(v)
for t in tracks:
    if t.GetStart() == t.GetEnd():
        gone.append(t)
for x in gone:
    b.Remove(x)
b.Save(sys.argv[2])
print("dedup_vias: %d items removed" % len(gone))
