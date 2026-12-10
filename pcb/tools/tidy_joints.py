#!/usr/bin/env python3
"""Take out tiny segments and acute joints without changing what is connected.

    python3 tools/tidy_joints.py IN.kicad_pcb OUT.kicad_pcb

A short segment (or either side of an acute joint) whose two ends each carry exactly one other segment goes away: the two
neighbours are extended or trimmed along their own lines to where those meet, so no angle changes.  Where one end is a pad,
a via or the end of the net, an acute joint becomes a right angle: the short side is replaced by the perpendicular from its
far end onto the long side.  A change is made only when the new pieces keep the clearance of everything of other nets, the
board edge, the cut-outs and the holes."""
import collections
import math
import os
import sys

import pcbnew

M = 1e6
SHORT = 0.2


def main(src, dst):
    b = pcbnew.LoadBoard(src)
    ol = pcbnew.SHAPE_POLY_SET()
    b.GetBoardPolygonOutlines(ol, True)
    edges = [ol.COutline(0)] + [ol.CHole(0, i) for i in range(ol.HoleCount(0))]
    cell = 3 * int(M)
    grid = collections.defaultdict(list)

    def cells(bb):
        for i in range(bb.GetLeft() // cell, bb.GetRight() // cell + 1):
            for j in range(bb.GetTop() // cell, bb.GetBottom() // cell + 1):
                yield i, j

    def put(item):
        for c in cells(item.GetBoundingBox()):
            grid[c].append(item)

    pads = []
    for f in b.GetFootprints():
        for p in f.Pads():
            put(p)
            pads.append(p)
    for t in b.GetTracks():
        put(t)
    gone = set()
    vias = {(t.GetPosition().x, t.GetPosition().y) for t in b.GetTracks() if t.Type() == pcbnew.PCB_VIA_T}

    def clear(a, c, width, layer, code, name):
        sh = pcbnew.SHAPE_SEGMENT(a, c, width)
        bb = sh.BBox()
        bb.Inflate(int(1.0 * M))
        for cc in cells(bb):
            for o in grid.get(cc, ()):
                if o.m_Uuid.AsString() in gone or (o.GetNetCode() == code and not (o.GetClass() == "PAD" and o.HasHole() and not code)):
                    continue
                gap = 0.2 if "+3V3A" in (name, o.GetNetname()) else 0.15
                if o.GetClass() == "PAD":
                    if o.IsOnLayer(layer) and o.GetEffectiveShape(layer).Collide(sh, int(gap * M)):
                        return False
                    if o.HasHole() and o.GetEffectiveHoleShape().Collide(sh, int(0.25 * M)):
                        return False
                elif (o.Type() == pcbnew.PCB_VIA_T or o.GetLayer() == layer) and o.GetEffectiveShape().Collide(sh, int(gap * M)):
                    return False
        need = int(0.3 * M + width / 2)
        for p in (a, c, pcbnew.VECTOR2I((a.x + c.x) // 2, (a.y + c.y) // 2)):
            for e in edges:
                if e.SquaredDistance(p, True) < need ** 2:
                    return False
        return True

    def run():
        at = collections.defaultdict(list)
        for t in b.GetTracks():
            if t.Type() == pcbnew.PCB_TRACE_T and t.m_Uuid.AsString() not in gone:
                for q in (t.GetStart(), t.GetEnd()):
                    at[t.GetNetCode(), t.GetLayer(), q.x, q.y].append(t)

        def anchored(code, layer, q):
            if (q[0], q[1]) in vias:
                return True
            v = pcbnew.VECTOR2I(*q)
            return any(p.GetNetCode() == code and p.IsOnLayer(layer) and p.HitTest(v) for p in pads)

        def pt(v):
            return (v.x, v.y)

        def far(t, q):
            return pt(t.GetEnd()) if pt(t.GetStart()) == q else pt(t.GetStart())

        def move(t, old, new):
            if pt(t.GetStart()) == old:
                t.SetStart(pcbnew.VECTOR2I(*new))
            else:
                t.SetEnd(pcbnew.VECTOR2I(*new))

        def delete(t):
            gone.add(t.m_Uuid.AsString())
            b.Remove(t)

        def acute(q, o1, o2):
            ax, ay, bx, by = o1[0] - q[0], o1[1] - q[1], o2[0] - q[0], o2[1] - q[1]
            return ax * bx + ay * by > 1e-6 * math.hypot(ax, ay) * math.hypot(bx, by)

        touched = set()
        n = 0
        for key, ts in list(at.items()):
            code, layer = key[0], key[1]
            q = (key[2], key[3])
            if len(ts) != 2 or ts[0].GetNetname().startswith("USB_D") or any(t.m_Uuid.AsString() in touched or t.m_Uuid.AsString() in gone for t in ts):
                continue
            s, long_ = sorted(ts, key=lambda t: t.GetLength())
            name = s.GetNetname()
            p, r = far(s, q), far(long_, q)
            sharp = not anchored(code, layer, q) and acute(q, p, r)
            if not (sharp or s.GetLength() < SHORT * M):
                continue
            nb = [t for t in at[code, layer, p[0], p[1]] if t.m_Uuid.AsString() != s.m_Uuid.AsString()]
            done = False
            # 1: the two neighbours meet on their own lines, the short piece goes
            if len(nb) == 1 and not anchored(code, layer, p) and not anchored(code, layer, q) and nb[0].m_Uuid.AsString() not in touched:
                k = nb[0]
                k0 = far(k, p)
                dx1, dy1, dx2, dy2 = p[0] - k0[0], p[1] - k0[1], q[0] - r[0], q[1] - r[1]
                den = dx1 * dy2 - dy1 * dx2
                if abs(den) > 1:
                    u = ((r[0] - k0[0]) * dy2 - (r[1] - k0[1]) * dx2) / den
                    x = (int(round(k0[0] + u * dx1)), int(round(k0[1] + u * dy1)))
                    w = (x[0] - r[0]) * dx2 + (x[1] - r[1]) * dy2
                    if (u > 0 and w > 0 and math.dist(x, q) < 0.6 * M and not acute(x, k0, r)
                            and clear(pcbnew.VECTOR2I(*k0), pcbnew.VECTOR2I(*x), k.GetWidth(), layer, code, name)
                            and clear(pcbnew.VECTOR2I(*x), pcbnew.VECTOR2I(*r), long_.GetWidth(), layer, code, name)):
                        touched.update(t.m_Uuid.AsString() for t in (k, s, long_))
                        move(k, p, x)
                        move(long_, q, x)
                        delete(s)
                        done = True
            # 2: acute and no second neighbour: drop a perpendicular from the short side's far end onto the long side
            if not done and sharp:
                dx, dy = r[0] - q[0], r[1] - q[1]
                u = ((p[0] - q[0]) * dx + (p[1] - q[1]) * dy) / (dx * dx + dy * dy)
                if 0 < u < 1:
                    x = (int(round(q[0] + u * dx)), int(round(q[1] + u * dy)))
                    if (clear(pcbnew.VECTOR2I(*p), pcbnew.VECTOR2I(*x), s.GetWidth(), layer, code, name)
                            and clear(pcbnew.VECTOR2I(*x), pcbnew.VECTOR2I(*r), long_.GetWidth(), layer, code, name)):
                        touched.update(t.m_Uuid.AsString() for t in (s, long_))
                        move(s, q, x)
                        move(long_, q, x)
                        done = True
            n += done
        return n

    total = 0
    for _ in range(6):
        n = run()
        total += n
        if not n:
            break
    b.Save(dst)
    print("tidy_joints: %d joints tidied" % total, flush=True)


main(sys.argv[1], sys.argv[2])
os._exit(0)
