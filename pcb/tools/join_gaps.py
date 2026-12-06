#!/usr/bin/env python3
"""Close the small gaps the maze router leaves between pieces of one net (DRC "unconnected" pairs a hair apart).

    python3 tools/join_gaps.py IN.kicad_pcb OUT.kicad_pcb [--max 1.0]

The router works on a 0.1 mm grid and treats pads by their shape grown by a halo, so a path can stop a little short of
an off-grid pad edge or comb-stub end; KiCad then reports the two pieces as unconnected.  This runs KiCad's DRC, and for
every unconnected pair of a signal net (not GND / +3V3A, whose pieces join through the zones) whose anchors (track ends,
pad and via centres) are less than --max mm apart beyond the pad half size, it adds the shortest track between them, as
wide as the narrower track (0.2 mm between two pads), on a layer both share, if that piece keeps 0.15 mm from other
nets.  Zero-length tracks are removed.  The board is saved even if some gaps stay open (they are printed).
"""
import argparse
import json
import os
import shutil
import subprocess
import tempfile

import pcbnew

ap = argparse.ArgumentParser()
ap.add_argument("src")
ap.add_argument("dst")
ap.add_argument("--max", type=float, default=1.0)
a = ap.parse_args()
M = 1e6
CLR = int(0.15 * M)

tmp = tempfile.mkdtemp(dir=os.path.expanduser("~/.cache/tmp"))
base = os.path.splitext(a.src)[0]
shutil.copy(a.src, os.path.join(tmp, "b.kicad_pcb"))
for ext in (".kicad_pro", ".kicad_dru"):
    if os.path.exists(base + ext):
        shutil.copy(base + ext, os.path.join(tmp, "b" + ext))
subprocess.run(["kicad-cli", "pcb", "drc", "--format", "json", "-o", os.path.join(tmp, "drc.json"),
                os.path.join(tmp, "b.kicad_pcb")], capture_output=True)
rep = json.load(open(os.path.join(tmp, "drc.json")))
shutil.rmtree(tmp)

b = pcbnew.LoadBoard(a.src)
items = {}
for t in b.GetTracks():
    items[t.m_Uuid.AsString()] = t
for f in b.GetFootprints():
    for p in f.Pads():
        items[p.m_Uuid.AsString()] = p
dead = [t for t in b.GetTracks() if t.Type() == pcbnew.PCB_TRACE_T and t.GetStart() == t.GetEnd()]
dead_ids = {t.m_Uuid.AsString() for t in dead}
for t in dead:
    b.Remove(t)
others = [t for t in b.GetTracks()] + [p for f in b.GetFootprints() for p in f.Pads()]


def anchors(it):
    """candidate points of an item and the copper layers it has there"""
    if it.Type() == pcbnew.PCB_PAD_T:
        return [(it.GetPosition(), [l for l in (pcbnew.F_Cu, pcbnew.B_Cu) if it.IsOnLayer(l)])]
    if it.Type() == pcbnew.PCB_VIA_T:
        return [(it.GetPosition(), [pcbnew.F_Cu, pcbnew.B_Cu])]
    return [(it.GetStart(), [it.GetLayer()]), (it.GetEnd(), [it.GetLayer()])]


def clear(seg, net, layer):
    for o in others:
        if o.GetNetCode() == net:
            continue
        if o.Type() == pcbnew.PCB_PAD_T:
            if o.IsOnLayer(layer) and o.GetEffectiveShape(layer).Collide(seg, CLR):
                return False
        elif (o.Type() == pcbnew.PCB_VIA_T or o.GetLayer() == layer) and o.GetEffectiveShape().Collide(seg, CLR):
            return False
    return True


def half(it):
    return min(it.GetSize().x, it.GetSize().y) / 2 if it.Type() == pcbnew.PCB_PAD_T else 0


done = left = 0
for u in rep.get("unconnected_items", []):
    ids = [i["uuid"] for i in u["items"]]
    if len(ids) != 2 or any(i not in items for i in ids):
        continue
    x, y = items[ids[0]], items[ids[1]]
    if ids[0] in dead_ids or ids[1] in dead_ids:
        continue                        # removed above; run the tool again for what it left open
    if x.GetNetname() in ("GND", "+3V3A", "") or x.GetNetCode() != y.GetNetCode():
        continue
    best = None
    for p, la in anchors(x):
        for q, lb in anchors(y):
            for L in set(la) & set(lb):
                d = ((p.x - q.x) ** 2 + (p.y - q.y) ** 2) ** 0.5
                if best is None or d < best[0]:
                    best = (d, p, q, L)
    if best is None or best[0] - half(x) - half(y) > a.max * M:
        left += 1
        continue
    d, p, q, L = best
    w = min([o.GetWidth() for o in (x, y) if o.Type() == pcbnew.PCB_TRACE_T] or [int(0.2 * M)])
    seg = pcbnew.SHAPE_SEGMENT(p, q, w)
    if d == 0 or not clear(seg, x.GetNetCode(), L):
        print("  %s: gap at (%.2f, %.2f) not closed" % (x.GetNetname(), p.x / M - 42, p.y / M - 42))
        left += 1
        continue
    t = pcbnew.PCB_TRACK(b)
    t.SetStart(p); t.SetEnd(q); t.SetWidth(w); t.SetLayer(L); t.SetNetCode(x.GetNetCode())
    b.Add(t)
    others.append(t)
    done += 1
b.Save(a.dst)
print("join_gaps: %d gaps closed, %d left, %d zero-length tracks removed" % (done, left, len(dead)))
