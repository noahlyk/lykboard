#!/usr/bin/env python3
"""Make every connection of the routed copper end-to-end, the way KiCad's connectivity wants it.

    python3 tools/planarize.py IN.kicad_pcb OUT.kicad_pcb

The grid router joins copper by overlap: a track may end on the body of another, cross it, or stop inside a via's disc.
Electrically that is one net, but KiCad then reports the overhanging ends as dangling, and removing them (finalize.py) cuts
the connection.  Per net and layer: segments are split where another segment of the net ends on them or crosses them, ends
closer than 0.08 mm are made one point, and an end inside a via of the net gets a short piece to its centre."""
import math
import sys

import pcbnew

M = 1e6
SNAP = 0.08 * M
b = pcbnew.LoadBoard(sys.argv[1])
tracks = [t for t in b.GetTracks() if t.Type() == pcbnew.PCB_TRACE_T]
vias = [t for t in b.GetTracks() if t.Type() == pcbnew.PCB_VIA_T]
groups = {}
for t in tracks:
    groups.setdefault((t.GetNetCode(), t.GetLayer()), []).append(t)
via_of = {}
for v in vias:
    via_of.setdefault(v.GetNetCode(), []).append((v.GetPosition().x, v.GetPosition().y, v.GetDrill() / 2 + 0.1 * M))
n_split = n_via = 0
dead, new = [], []
for (code, layer), segs in groups.items():
    ab = [((t.GetStart().x, t.GetStart().y), (t.GetEnd().x, t.GetEnd().y)) for t in segs]
    centres = [(x, y) for x, y, _ in via_of.get(code, [])]
    anchors = list(centres)

    def snap(p):
        for q in anchors:
            if math.dist(p, q) < SNAP:
                return q
        anchors.append(p)
        return p
    ab = [(snap(a), snap(c)) for a, c in ab]
    cuts = [[] for _ in ab]
    for i, (a, c) in enumerate(ab):
        dx, dy = c[0] - a[0], c[1] - a[1]
        l2 = dx * dx + dy * dy
        if l2 == 0:
            continue
        for p in anchors:
            t = ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2
            if 0 < t < 1 and math.dist(p, (a[0] + t * dx, a[1] + t * dy)) < SNAP and math.dist(p, a) >= SNAP and math.dist(p, c) >= SNAP:
                cuts[i].append((t, p))
    for i, (a, c) in enumerate(ab):                  # crossings
        for j in range(i):
            e, f = ab[j]
            d = (c[0] - a[0]) * (f[1] - e[1]) - (c[1] - a[1]) * (f[0] - e[0])
            if d == 0:
                continue
            t = ((e[0] - a[0]) * (f[1] - e[1]) - (e[1] - a[1]) * (f[0] - e[0])) / d
            u = ((e[0] - a[0]) * (c[1] - a[1]) - (e[1] - a[1]) * (c[0] - a[0])) / d
            if -1e-9 <= t <= 1 + 1e-9 and -1e-9 <= u <= 1 + 1e-9:
                p = snap((int(round(a[0] + t * (c[0] - a[0]))), int(round(a[1] + t * (c[1] - a[1])))))
                for k, s in ((i, t), (j, u)):
                    if math.dist(p, ab[k][0]) >= SNAP and math.dist(p, ab[k][1]) >= SNAP:
                        cuts[k].append((s, p))
    seen = set()
    for t, (a, c), cut in zip(segs, ab, cuts):
        pts = [a] + [p for _, p in sorted(cut)] + [c]
        pieces = []
        for p, q in zip(pts, pts[1:]):
            if p != q and frozenset((p, q)) not in seen:
                seen.add(frozenset((p, q)))
                pieces.append((p, q))
        same = len(pieces) == 1 and pieces[0] == ((t.GetStart().x, t.GetStart().y), (t.GetEnd().x, t.GetEnd().y))
        if not same:
            dead.append(t)
            new += [(p, q, t.GetWidth(), layer, code, t.IsLocked()) for p, q in pieces]
            n_split += len(cut)
    for x, y, r in via_of.get(code, []):
        for p in list(anchors):
            if p != (x, y) and math.dist(p, (x, y)) < r and any(p in s for s in ab) and frozenset((p, (x, y))) not in seen:
                seen.add(frozenset((p, (x, y))))
                new.append((p, (x, y), min(s.GetWidth() for s in segs), layer, code, False))
                n_via += 1
for t in dead:
    b.Remove(t)
for p, q, w, layer, code, locked in new:
    t = pcbnew.PCB_TRACK(b)
    t.SetStart(pcbnew.VECTOR2I(int(p[0]), int(p[1])))
    t.SetEnd(pcbnew.VECTOR2I(int(q[0]), int(q[1])))
    t.SetWidth(w)
    t.SetLayer(layer)
    t.SetNetCode(code)
    t.SetLocked(locked)
    b.Add(t)
b.Save(sys.argv[2])
print("planarize: %d segments replaced by %d, %d splits, %d via stubs" % (len(dead), len(new), n_split, n_via))
