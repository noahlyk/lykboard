#!/usr/bin/env python3
"""Remove redundant copper: loops, double connections and what then dangles.  Run tools/planarize.py first (joints end to end).

    python3 tools/deloop.py IN.kicad_pcb OUT.kicad_pcb

Per net, the graph of track ends (a via joins the layers, a pad joins every end inside it).  A spanning tree is kept, shortest
segments first, so every cycle loses its longest piece; then every branch that ends in nothing is removed, with its unused
vias.  Pads are what must stay connected; the vias of the plane / zone nets (GND, +3V3A, +3V3, +3V3B) count as ends too."""
import collections
import math
import os
import sys

import pcbnew

PLANE = ("GND", "+3V3A", "+3V3", "+3V3B")
b = pcbnew.LoadBoard(sys.argv[1])
tracks, vias, pads = collections.defaultdict(list), collections.defaultdict(list), collections.defaultdict(list)
for t in b.GetTracks():
    (vias if t.Type() == pcbnew.PCB_VIA_T else tracks)[t.GetNetCode()].append(t)
for f in b.GetFootprints():
    for p in f.Pads():
        if p.GetNetCode() > 0:
            bb = p.GetBoundingBox()
            pads[p.GetNetCode()].append((p, bb.GetLeft(), bb.GetTop(), bb.GetRight(), bb.GetBottom()))
dead = []
n_loop = n_leaf = 0
for code in set(tracks) | set(vias):
    if code <= 0:
        continue
    name = b.FindNet(code).GetNetname()
    via_at = {}
    for v in vias[code]:
        p = v.GetPosition()
        via_at[(p.x, p.y)] = v

    def node(q, layer):
        for k, (p, x0, y0, x1, y1) in enumerate(pads[code]):
            if x0 <= q.x <= x1 and y0 <= q.y <= y1 and p.IsOnLayer(layer) and p.HitTest(q):
                return ("pad", k)
        if (q.x, q.y) in via_at:
            return ("via", q.x, q.y)
        return ("pt", q.x, q.y, layer)

    par = {}

    def find(x):
        par.setdefault(x, x)
        while par[x] != x:
            par[x] = par[par[x]]
            x = par[x]
        return x

    kept = []
    for t in sorted(tracks[code], key=lambda t: (not t.IsLocked(), t.GetLength())):
        a, c = node(t.GetStart(), t.GetLayer()), node(t.GetEnd(), t.GetLayer())
        ra, rc = find(a), find(c)
        if ra == rc:
            dead.append(t)
            n_loop += 1
        else:
            par[ra] = rc
            kept.append((t, a, c))
    # via-in-pad: the via's node and the pad are one
    adj = collections.defaultdict(list)
    for i, (t, a, c) in enumerate(kept):
        adj[a].append(i)
        adj[c].append(i)

    def terminal(n):
        return n[0] == "pad" or (n[0] == "via" and (name in PLANE or any(
            x0 <= n[1] <= x1 and y0 <= n[2] <= y1 and p.HitTest(pcbnew.VECTOR2I(n[1], n[2])) for p, x0, y0, x1, y1 in pads[code])))

    gone = set()
    queue = [n for n in adj if len(adj[n]) == 1 and not terminal(n)]
    while queue:
        n = queue.pop()
        live = [i for i in adj[n] if i not in gone]
        if len(live) != 1 or terminal(n):
            continue
        i = live[0]
        gone.add(i)
        t, a, c = kept[i]
        dead.append(t)
        n_leaf += 1
        other = c if a == n else a
        queue.append(other)
    used = collections.Counter()
    for i, (t, a, c) in enumerate(kept):
        if i not in gone:
            for n in (a, c):
                if n[0] == "via":
                    used[(n[1], n[2])] += 1
    for pos, v in via_at.items():
        if name not in PLANE and used[pos] == 0 and not any(p.HitTest(v.GetPosition()) for p, *_ in pads[code]):
            dead.append(v)
for t in dead:
    b.Remove(t)
b.Save(sys.argv[2])
print("deloop: %d loop segments, %d dead-branch segments, %d items removed" % (n_loop, n_leaf, len(dead)), flush=True)
os._exit(0)
