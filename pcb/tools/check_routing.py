#!/usr/bin/env python3
"""Routing hygiene (hard check): no redundant copper, and tools/route_quality.py's numbers within the recorded limits.

    python3 tools/check_routing.py [--pcb kicad/steno.kicad_pcb]

 * 0 same-net same-layer crossings of two tracks;
 * 0 loops in each net's track + via graph (a pair of points connected twice);
 * 0 redundant runs of 0.4 mm or more (redundant()): copper whose removal leaves every pad of the net connected exactly as
   before through tracks, vias and, on GND and +3V3A, the inner plane.  Catches second paths through the plane (two pads
   with a via each, also linked by a track), loops closed by a T or by overlapping copper, and stubs that lead nowhere.
   The outer-layer pours are deliberately not counted: a track inside a pour is still the pad's drawn connection;
 * runs drawn cleanly (tools/straighten.py): the number of mid-run width changes and short jogs (route_quality.midrun)
   stays within what that tool left;
 * how tracks end and meet (tools/joints.py): no end joined by overlap alone and no end poking past its join, beyond the
   few recorded in quality_limits.json, and no more short segments or off-centre via / pad entries than recorded;
 * every metric of route_quality.py no worse than pcb/quality_limits.json (the no-LED board's numbers on main, except where
   that file states a different limit and why).
Exit 1 on a violation."""
import argparse
import collections
import json
import math
import os
import sys

import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, HERE)
import joints  # noqa: E402
import route_quality  # noqa: E402


def crossings_and_loops(b):
    segs = collections.defaultdict(list)
    vias = collections.defaultdict(set)
    for t in b.GetTracks():
        n = t.GetNetname()
        if t.Type() == pcbnew.PCB_VIA_T:
            vias[n].add((t.GetPosition().x, t.GetPosition().y))
        else:
            segs[(n, t.GetLayer())].append(((t.GetStart().x, t.GetStart().y), (t.GetEnd().x, t.GetEnd().y)))

    def side(p, q, r):
        return (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])

    cross = []
    for (n, layer), ss in segs.items():
        ss = sorted(ss, key=lambda s: min(s[0][0], s[1][0]))
        for i, (a, c) in enumerate(ss):
            hi = max(a[0], c[0])
            for e, f in ss[i + 1:]:
                if min(e[0], f[0]) > hi:
                    break
                if side(a, c, e) * side(a, c, f) < 0 and side(e, f, a) * side(e, f, c) < 0:
                    cross.append((n, a[0] / 1e6, a[1] / 1e6))
    loops = []
    par = {}

    def find(x):
        par.setdefault(x, x)
        while par[x] != x:
            par[x] = par[par[x]]
            x = par[x]
        return x

    for (n, layer), ss in segs.items():
        for a, c in ss:
            ka = (n, a) if a in vias[n] else (n, a, layer)
            kc = (n, c) if c in vias[n] else (n, c, layer)
            ra, rc = find(ka), find(kc)
            if ra == rc:
                loops.append((n, a[0] / 1e6, a[1] / 1e6))
            else:
                par[ra] = rc
    return cross, loops


PLANES = {"GND", "+3V3A"}
REDUNDANT_MIN = 0.4     # mm; shorter pieces are the poke of a track end past its pad


def seg_dist(p, a, c):
    """(distance of p from segment a-c, position 0..1 of the nearest point)"""
    dx, dy = c[0] - a[0], c[1] - a[1]
    u = max(0, min(1, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy or 1)))
    return math.hypot(p[0] - a[0] - u * dx, p[1] - a[1] - u * dy), u


def redundant(b):
    """[(net, layer name, mm, x, y)] of the runs between junctions that no pad needs, REDUNDANT_MIN mm or longer.
    Graph: nodes are pads, vias, track ends and T joints (the plane is one node for all vias and through-hole pads);
    an edge is a piece of track between two nodes.  A piece is redundant if the pads group the same way without it."""
    nets = collections.defaultdict(lambda: ([], [], []))
    for t in b.GetTracks():
        nets[t.GetNetname()][1 if t.Type() == pcbnew.PCB_VIA_T else 0].append(t)
    for f in b.GetFootprints():
        for p in f.Pads():
            if p.GetNetname():
                nets[p.GetNetname()][2].append(p)
    out = []
    for net, (tracks, vias, pads) in nets.items():
        segs = [((t.GetStart().x, t.GetStart().y), (t.GetEnd().x, t.GetEnd().y), t.GetWidth(), t.GetLayer()) for t in tracks]
        par = {}

        def find(x):
            while par.setdefault(x, x) != x:
                par[x] = par[par[x]]
                x = par[x]
            return x

        def join(x, y):
            par[find(x)] = find(y)

        points = [{0.0: ("end", i, 0), 1.0: ("end", i, 1)} for i in range(len(segs))]    # per segment: position -> node

        def at(i, u, node):
            a, c = segs[i][:2]
            length = math.dist(a, c)
            for v, other in points[i].items():
                if abs(v - u) * length < 2000:
                    join(other, node)
                    return
            points[i][u] = node
            find(node)

        for i, (a, c, w, layer) in enumerate(segs):
            for end, q in enumerate((a, c)):
                for j, (e, f, w2, layer2) in enumerate(segs):
                    if i == j or layer != layer2 or not (min(e[0], f[0]) - w2 <= q[0] <= max(e[0], f[0]) + w2 and
                                                         min(e[1], f[1]) - w2 <= q[1] <= max(e[1], f[1]) + w2):
                        continue
                    d, u = seg_dist(q, e, f)
                    if d < (w + w2) / 2 - 1000:                     # the copper of this end touches segment j
                        near = [k for k, r in enumerate((e, f)) if math.dist(q, r) < (w + w2) / 4]
                        if near:
                            join(("end", i, end), ("end", j, near[0]))
                        else:
                            at(j, u, ("end", i, end))
        for k, via in enumerate(vias):
            q = (via.GetPosition().x, via.GetPosition().y)
            radius = via.GetWidth(pcbnew.F_Cu) / 2
            find(("via", k))
            for i, (a, c, w, layer) in enumerate(segs):
                d, u = seg_dist(q, a, c)
                if d < radius + 1000:                               # a centre line on the via, not a grazing edge
                    at(i, u, ("via", k))
            if net in PLANES:
                join(("via", k), "plane")
        for k, pad in enumerate(pads):
            node = ("pad", k)
            find(node)
            box = pad.GetBoundingBox()
            for i, (a, c, w, layer) in enumerate(segs):
                if not pad.IsOnLayer(layer) or max(a[0], c[0]) < box.GetLeft() - w or min(a[0], c[0]) > box.GetRight() + w \
                        or max(a[1], c[1]) < box.GetTop() - w or min(a[1], c[1]) > box.GetBottom() + w:
                    continue
                for end, q in enumerate((a, c)):
                    if pad.HitTest(pcbnew.VECTOR2I(*q), w // 2 - 1000):
                        join(("end", i, end), node)
                steps = int(math.dist(a, c) // 20000) + 1
                inside = [s / steps for s in range(steps + 1) if pad.HitTest(
                    pcbnew.VECTOR2I(a[0] + (c[0] - a[0]) * s // steps, a[1] + (c[1] - a[1]) * s // steps), 0)]
                if inside:
                    at(i, inside[len(inside) // 2], node)
            for v, via in enumerate(vias):
                if pad.HitTest(via.GetPosition(), 0):
                    join(("via", v), node)
            if net in PLANES and pad.GetAttribute() == pcbnew.PAD_ATTRIB_PTH:
                join(node, "plane")
        pieces = []
        for i, (a, c, w, layer) in enumerate(segs):
            us = sorted(points[i])
            for u, v in zip(us, us[1:]):
                if (v - u) * math.dist(a, c) < 150000:
                    join(points[i][u], points[i][v])
                else:
                    pieces.append((i, u, v))
        ends = [(find(points[i][u]), find(points[i][v])) for i, u, v in pieces]
        adj = collections.defaultdict(list)
        for k, (x, y) in enumerate(ends):
            adj[x].append((y, k))
            adj[y].append((x, k))
        terms = [find(("pad", k)) for k in range(len(pads))]

        def groups(skip):
            label = {}
            for t in terms:
                if t in label:
                    continue
                label[t] = t
                stack = [t]
                while stack:
                    for y, k in adj[stack.pop()]:
                        if k != skip and y not in label:
                            label[y] = t
                            stack.append(y)
            return [label[t] for t in terms]

        base = groups(None)
        spare = {k for k, (x, y) in enumerate(ends) if x != y and groups(k) == base}
        stop = set(terms) | {find(("via", k)) for k in range(len(vias))}
        if net in PLANES:
            stop.add(find("plane"))
        seen = set()
        for first in sorted(spare):
            if first in seen:
                continue
            run, stack = [first], [first]
            seen.add(first)
            while stack:
                for node in ends[stack.pop()]:
                    if node in stop:
                        continue
                    for _, k in adj[node]:
                        if k in spare and k not in seen:
                            seen.add(k)
                            stack.append(k)
                            run.append(k)
            mm = sum(math.dist(*segs[i][:2]) * (v - u) for i, u, v in (pieces[k] for k in run)) / 1e6
            if mm >= REDUNDANT_MIN:
                a, c = segs[pieces[first][0]][:2]
                out.append((net, b.GetLayerName(segs[pieces[first][0]][3]), mm, (a[0] + c[0]) / 2e6, (a[1] + c[1]) / 2e6))
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=os.path.join(ROOT, "kicad", "steno.kicad_pcb"))
    a = ap.parse_args()
    board = pcbnew.LoadBoard(a.pcb)
    cross, loops = crossings_and_loops(board)
    spare = redundant(board)
    bad = ["same-net crossing: %s at (%.2f, %.2f)" % c for c in cross[:10]] + ["redundant loop: %s at (%.2f, %.2f)" % c for c in loops[:10]]
    bad += ["redundant copper: %s %s, %.2f mm at (%.2f, %.2f)" % r for r in spare]
    limits_file = os.path.join(ROOT, "quality_limits.json")
    r = route_quality.report(a.pcb)
    r["odd_angle_segments"] = r["angles"].get("odd", 0)
    found = collections.Counter(f[0] for f in joints.flaws(board))
    for kind in ("overlap", "stickout", "short", "via", "pad"):
        r["joint_" + kind] = found[kind]
    if os.path.exists(limits_file):
        for key, lim in json.load(open(limits_file))["limits"].items():
            got = r[key]
            got = sum(got.values()) if isinstance(got, dict) else got
            if (got < lim["min"]) if "min" in lim else (got > lim["max"]):
                bad.append("%s: %s, limit %s" % (key, got, lim))
    for m in bad:
        print("FAIL", m)
    print("routing: %d same-net crossings, %d loops, %d redundant runs, %s" % (len(cross), len(loops), len(spare), "%d problem(s)" % len(bad) if bad else "all ok"))
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
