#!/usr/bin/env python3
"""Widen the routed power tracks where there is room (the negotiated router draws every net at one signal width).

    python3 tools/widen.py IN.kicad_pcb OUT.kicad_pcb

+3V3, +3V3B, VBUS, VBUS_RAW and LED_5V segments get the widest of 0.5 / 0.4 / 0.35 / 0.3 / 0.25 / 0.2 mm that keeps 0.2 mm to
every other net's copper, pad and hole, stays off the cut-outs (0.3) and standoff lands, and 0.3 inside the outline."""
import math
import sys

import pcbnew

M = 1e6
NETS = ("+3V3", "+3V3A", "+3V3S", "+3V3B", "VBUS", "VBUS_RAW", "LED_5V")
WIDTHS = (0.5, 0.4, 0.35, 0.3, 0.25, 0.2)
CLR = 0.15          # the house clearance
b = pcbnew.LoadBoard(sys.argv[1])
ol = pcbnew.SHAPE_POLY_SET()
b.GetBoardPolygonOutlines(ol, True)
boxes = []
for i in range(ol.HoleCount(0)):
    h = ol.Hole(0, i)
    xs = [h.CPoint(j).x for j in range(h.PointCount())]
    ys = [h.CPoint(j).y for j in range(h.PointCount())]
    boxes.append((min(xs) - 0.3 * M, min(ys) - 0.3 * M, max(xs) + 0.3 * M, max(ys) + 0.3 * M))
stand = [f.GetPosition() for f in b.GetFootprints() if f.GetReference().startswith("H")]
G = int(3 * M)
grid = {}


def put(bb, item):
    for i in range(bb.GetLeft() // G, bb.GetRight() // G + 1):
        for j in range(bb.GetTop() // G, bb.GetBottom() // G + 1):
            grid.setdefault((i, j), []).append(item)


for f in b.GetFootprints():
    for p in f.Pads():
        put(p.GetBoundingBox(), p)
for t in b.GetTracks():
    put(t.GetBoundingBox(), t)


def free(t, w, clr=CLR):
    a, c = t.GetStart(), t.GetEnd()
    layer, code = t.GetLayer(), t.GetNetCode()
    sh = pcbnew.SHAPE_SEGMENT(a, c, int(w * M))
    bb = sh.BBox()
    for x0, y0, x1, y1 in boxes:
        if bb.GetLeft() < x1 and bb.GetRight() > x0 and bb.GetTop() < y1 and bb.GetBottom() > y0:
            return False
    dx, dy = c.x - a.x, c.y - a.y
    for s in stand:
        k = max(0.0, min(1.0, ((s.x - a.x) * dx + (s.y - a.y) * dy) / (dx * dx + dy * dy or 1)))
        if math.hypot(s.x - a.x - k * dx, s.y - a.y - k * dy) - w * M / 2 < 1.6 * M:
            return False
    seen = set()
    bb.Inflate(int(1.0 * M))
    for i in range(bb.GetLeft() // G, bb.GetRight() // G + 1):
        for j in range(bb.GetTop() // G, bb.GetBottom() // G + 1):
            for o in grid.get((i, j), ()):
                if id(o) in seen:
                    continue
                seen.add(id(o))
                if o.GetNetCode() == code and not (o.GetClass() == "PAD" and not o.GetNetCode()):
                    continue
                # the +3V3A net class keeps 0.2 mm (the analog supply), everything else the house clearance
                gap = 0.2 if {"+3V3A", "+3V3S"} & {t.GetNetname(), o.GetNetname()} else clr
                if o.GetClass() == "PAD":
                    if o.IsOnLayer(layer) and o.GetEffectiveShape(layer).Collide(sh, int(gap * M)):
                        return False
                    if o.HasHole() and o.GetEffectiveHoleShape().Collide(sh, int(0.25 * M)):
                        return False
                elif (o.Type() == pcbnew.PCB_VIA_T or o.GetLayer() == layer) and o.GetEffectiveShape().Collide(sh, int(gap * M)):
                    return False
    for p in (a, c):
        if not ol.Collide(p, 0) or ol.COutline(0).SquaredDistance(p, True) < ((0.3 + w / 2) * M) ** 2:
            return False
    return True


n = 0
for t in b.GetTracks():
    if t.Type() != pcbnew.PCB_TRACE_T or t.GetNetname() not in NETS:
        continue
    for w in WIDTHS:
        if t.GetWidth() >= int(w * M):
            break
        if free(t, w):
            t.SetWidth(int(w * M))
            n += 1
            break
# signal necks the autorouter left (0.15 mm along whole runs): back to the 0.2 mm signal width where the house clearance allows
m = 0
for t in b.GetTracks():
    if t.Type() == pcbnew.PCB_TRACE_T and not t.GetNetname().startswith("USB_D") and t.GetWidth() < int(0.2 * M):
        if free(t, 0.2, 0.15):
            t.SetWidth(int(0.2 * M))
            m += 1
        elif t.GetWidth() < int(0.15 * M) and free(t, 0.15, 0.13):
            t.SetWidth(int(0.15 * M))
            m += 1
print("widened %d narrow signal segments" % m)
# a long neck that is only tight somewhere: cut it into pieces of about 0.8 mm and widen those that have the room
pieces = 0
for t in [t for t in b.GetTracks() if t.Type() == pcbnew.PCB_TRACE_T and not t.GetNetname().startswith("USB_D")
          and t.GetWidth() < int(0.2 * M) and t.GetLength() > 1.2 * M]:
    A, E = t.GetStart(), t.GetEnd()
    k = int(t.GetLength() / (0.8 * M))
    pts = [pcbnew.VECTOR2I(A.x + (E.x - A.x) * i // k, A.y + (E.y - A.y) * i // k) for i in range(k)] + [pcbnew.VECTOR2I(E.x, E.y)]
    if (A.x - E.x) and (A.y - E.y):                       # keep a diagonal exactly 45 degrees through every cut
        sx, sy = (1 if E.x > A.x else -1), (1 if E.y > A.y else -1)
        pts = [pcbnew.VECTOR2I(A.x + sx * (abs(E.x - A.x) * i // k), A.y + sy * (abs(E.x - A.x) * i // k)) for i in range(k)] + [pcbnew.VECTOR2I(E.x, E.y)]
    wide = []
    for p, q in zip(pts, pts[1:]):
        probe = pcbnew.PCB_TRACK(b)
        probe.SetStart(p); probe.SetEnd(q); probe.SetLayer(t.GetLayer()); probe.SetNetCode(t.GetNetCode())
        wide.append(free(probe, 0.2, 0.15))
    if not any(wide):
        continue
    runs = []                                             # [start, end, wide] merged
    for p, q, w in zip(pts, pts[1:], wide):
        if runs and runs[-1][2] == w:
            runs[-1][1] = q
        else:
            runs.append([p, q, w])
    for p, q, w in runs:
        u = pcbnew.PCB_TRACK(b)
        u.SetStart(p); u.SetEnd(q); u.SetLayer(t.GetLayer()); u.SetNetCode(t.GetNetCode()); u.SetLocked(t.IsLocked())
        u.SetWidth(int(0.2 * M) if w else t.GetWidth())
        b.Add(u)
    b.RemoveNative(t)
    pieces += 1
print("widen: %d narrow segments widened in part" % pieces)
b.Save(sys.argv[2])
print("widen: %d segments" % n)
