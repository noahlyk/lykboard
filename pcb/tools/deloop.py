#!/usr/bin/env python3
"""Remove redundant copper (loops, double connections, dead branches) without ever changing what is connected.

    python3 tools/deloop.py IN.kicad_pcb OUT.kicad_pcb

Connectivity is judged the way KiCad judges it: two items of a net touch when an anchor of one (a track end, a via or pad
centre) lies on the copper of the other on a shared layer.  A track or via is removed only when every item it touched stays
connected to every other without it: first dead ends (no pad behind them), then pieces of loops, the longest first.
Pads are never removed; vias of the zone nets (GND, +3V3A, +3V3, +3V3B) are kept where they are the only way into a zone
(a via with a single neighbour stays)."""
import collections
import os
import sys

import pcbnew

PLANE = ("GND", "+3V3A", "+3V3", "+3V3B")
BOTH = (pcbnew.F_Cu, pcbnew.B_Cu)


def main(src, dst):
    b = pcbnew.LoadBoard(src)
    nets = collections.defaultdict(list)            # code -> [(kind, item, layers, anchors)]
    for t in b.GetTracks():
        if t.Type() == pcbnew.PCB_VIA_T:
            nets[t.GetNetCode()].append(("via", t, BOTH, (t.GetPosition(),)))
        else:
            nets[t.GetNetCode()].append(("track", t, (t.GetLayer(),), (t.GetStart(), t.GetEnd())))
    for f in b.GetFootprints():
        for p in f.Pads():
            if p.GetNetCode() > 0:
                nets[p.GetNetCode()].append(("pad", p, tuple(L for L in BOTH if p.IsOnLayer(L)), (p.GetPosition(),)))
    dead, n_leaf, n_loop = [], 0, 0
    for code, items in sorted(nets.items()):
        if code <= 0:
            continue
        plane = b.FindNet(code).GetNetname() in PLANE
        n = len(items)
        boxes = [i[1].GetBoundingBox() for i in items]
        cell = 2000000
        grid = collections.defaultdict(list)
        for k, bb in enumerate(boxes):
            for i in range(bb.GetLeft() // cell, bb.GetRight() // cell + 1):
                for j in range(bb.GetTop() // cell, bb.GetBottom() // cell + 1):
                    grid[i, j].append(k)

        def hits(k, q, layer):
            kind, it = items[k][0], items[k][1]
            if layer not in items[k][2]:
                return False
            if kind == "pad":
                return it.HitTest(q)
            if kind == "via":
                p = it.GetPosition()
                return (p.x - q.x) ** 2 + (p.y - q.y) ** 2 <= (it.GetWidth(pcbnew.F_Cu) / 2) ** 2
            a, c = it.GetStart(), it.GetEnd()
            dx, dy = c.x - a.x, c.y - a.y
            u = max(0.0, min(1.0, ((q.x - a.x) * dx + (q.y - a.y) * dy) / (dx * dx + dy * dy or 1)))
            return (q.x - a.x - u * dx) ** 2 + (q.y - a.y - u * dy) ** 2 <= (it.GetWidth() / 2) ** 2

        adj = [set() for _ in range(n)]
        for k in range(n):
            for q in items[k][3]:
                for m in grid.get((q.x // cell, q.y // cell), ()):
                    if m != k and any(hits(m, q, L) for L in items[k][2]):
                        adj[k].add(m)
                        adj[m].add(k)
        gone = set()

        def redundant(k):
            """every neighbour of k reaches every other without k"""
            nb = [m for m in adj[k] if m not in gone]
            if len(nb) <= 1:
                return True
            want = set(nb[1:])
            seen, stack = {k, nb[0]}, [nb[0]]
            while stack and want:
                for m in adj[stack.pop()]:
                    if m not in seen and m not in gone:
                        seen.add(m)
                        want.discard(m)
                        stack.append(m)
            return not want

        def degree(k):
            return sum(1 for m in adj[k] if m not in gone)

        def removable_via(k):
            return not (plane and items[k][0] == "via" and degree(k) <= 1)

        def leaves():
            nonlocal n_leaf
            queue = [k for k in range(n) if items[k][0] != "pad"]
            while queue:
                k = queue.pop()
                if k in gone or items[k][0] == "pad" or degree(k) > 1:
                    continue
                if plane and items[k][0] == "via":
                    continue
                if items[k][0] == "track" and degree(k) == 1:
                    other = next(m for m in adj[k] if m not in gone)
                    # a one-neighbour track that feeds a zone via is a stub into the plane, not a dead end
                    if plane and items[other][0] == "via":
                        continue
                gone.add(k)
                n_leaf += 1
                queue.extend(adj[k])

        leaves()
        order = sorted((k for k in range(n) if items[k][0] == "track"), key=lambda k: -items[k][1].GetLength())
        changed = True
        while changed:
            changed = False
            for k in order:
                if k not in gone and degree(k) >= 2 and redundant(k):
                    gone.add(k)
                    n_loop += 1
                    changed = True
            leaves()
            for k in range(n):                          # vias left with one track and no pad: no layer change any more
                if k not in gone and items[k][0] == "via" and removable_via(k) and degree(k) >= 2 and redundant(k) \
                        and len({items[m][2] for m in adj[k] if m not in gone}) < 2:
                    gone.add(k)
                    n_loop += 1
                    changed = True
        dead.extend(items[k][1] for k in gone)
    for t in dead:
        b.Remove(t)
    b.Save(dst)
    print("deloop: %d loop pieces, %d dead ends, %d items removed" % (n_loop, n_leaf, len(dead)), flush=True)


main(sys.argv[1], sys.argv[2])
os._exit(0)
