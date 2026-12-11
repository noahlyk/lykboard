#!/usr/bin/env python3
"""Redraw every unbranched run of track as the simplest 0 / 45 / 90 path with one width.

    python3 tools/straighten.py IN.kicad_pcb OUT.kicad_pcb [--only NET[,NET]] [--skip FILE]

A run is the chain of segments between two anchors: a via, a junction, a pad where the net starts or ends, a layer end.
Each run is replaced by the path with the fewest segments (staircases, jogs and collinear pieces go) and gets one width
(power 0.5 / 0.4, signals their usual 0.2 / 0.25); where only an end is too tight (fine-pitch pads) that end is necked
down in one step.  Then every visible right angle is cut into two 45 degree bends (largest cut up to 2 mm that is clear);
a junction with right angles moves onto a via / pad beside it, or else gets a small 45 degree web of copper (a filled shape on
its net, no loop of tracks) in its inside corners.  Vias and parts do not move; USB_D* (matched pair) is not redrawn.

A new path may not come closer to anything than the old run did, unless it stays at the comfortable distance: 0.2 mm to
other copper, 0.46 mm between an analog victim and a noisy net (check_si.py), 0.25 mm to holes, 0.3 mm to the board edge
and cut-outs, 1.6 mm to standoff centres, the part keep-outs of check_trespass.py.  Zones are refilled at the end; KiCad
DRC is the judge (--skip FILE: nets, one per line, to leave as they are)."""
import argparse
import collections
import copy
import heapq
import math
import os
import sys

import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import check_si  # noqa: E402
import check_trespass  # noqa: E402

M = 1e6
EPS = 2e-4                       # mm
SHORT = 0.5                      # a segment shorter than this costs extra
TINY = 0.2                       # and the chamfer pass leaves none shorter than this
POWER = ("+3V3", "+3V3A", "+3V3S", "+3V3B", "VBUS", "VBUS_RAW", "LED_5V")
LAYERS = (pcbnew.F_Cu, pcbnew.B_Cu)
D = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)]


def sub(a, b):
    return (a[0] - b[0], a[1] - b[1])


def dist(a, b):
    return math.hypot(a[0] - b[0], a[1] - b[1])


def pt_seg(p, a, b):
    dx, dy = b[0] - a[0], b[1] - a[1]
    l2 = dx * dx + dy * dy
    u = 0.0 if l2 == 0 else max(0.0, min(1.0, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2))
    return math.hypot(p[0] - a[0] - u * dx, p[1] - a[1] - u * dy)


def side(p, q, r):
    return (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])


def crosses(a, b, c, d):
    return side(a, b, c) * side(a, b, d) < -1e-12 and side(c, d, a) * side(c, d, b) < -1e-12


def seg_seg(a, b, c, d):
    if crosses(a, b, c, d):
        return 0.0
    return min(pt_seg(a, c, d), pt_seg(b, c, d), pt_seg(c, a, b), pt_seg(d, a, b))


def in_poly(p, poly):
    x, y, inside = p[0], p[1], False
    j = len(poly) - 1
    for i in range(len(poly)):
        xi, yi = poly[i]
        xj, yj = poly[j]
        if (yi > y) != (yj > y) and x < (xj - xi) * (y - yi) / (yj - yi) + xi:
            inside = not inside
        j = i
    return inside


def seg_poly(a, b, poly):
    if len(poly) < 3:
        return seg_seg(a, b, poly[0], poly[-1])
    if in_poly(a, poly) or in_poly(b, poly):
        return 0.0
    return min(seg_seg(a, b, poly[i - 1], poly[i]) for i in range(len(poly)))


def direction(a, b):
    """index 0..7 of the 0 / 45 / 90 direction a -> b, None for an odd angle"""
    dx, dy = b[0] - a[0], b[1] - a[1]
    if abs(dx) < EPS and abs(dy) < EPS:
        return None
    k = int(round(math.degrees(math.atan2(dy, dx)) / 45.0)) % 8
    ex, ey = D[k]
    off = abs(dx * ey - dy * ex) / math.hypot(ex, ey)
    return k if off < 3e-5 else None


def turn(i, j):
    t = abs(i - j) % 8
    return min(t, 8 - t)


def angle(u, v):
    n = math.hypot(*u) * math.hypot(*v)
    return math.degrees(math.acos(max(-1.0, min(1.0, (u[0] * v[0] + u[1] * v[1]) / n)))) if n else 180.0


def nm(p):
    return pcbnew.VECTOR2I(int(round(p[0] * M)), int(round(p[1] * M)))


def mm(v):
    return (v.x / M, v.y / M)


class Obj:
    """something a track keeps away from: a capsule (a, b, r) or a polygon"""
    __slots__ = ("net", "kind", "a", "b", "r", "poly", "bb", "ref", "dead", "layers")

    def __init__(self, net, kind, layers, a=None, b=None, r=0.0, poly=None, ref=None):
        self.net, self.kind, self.layers, self.a, self.b, self.r, self.poly, self.ref = net, kind, layers, a, b, r, poly, ref
        self.dead = False
        xs = [p[0] for p in (poly or (a, b))]
        ys = [p[1] for p in (poly or (a, b))]
        self.bb = (min(xs) - r, min(ys) - r, max(xs) + r, max(ys) + r)

    def dist(self, a, b):
        """distance from the segment ab to this object's copper (negative: overlap of a capsule)"""
        if self.poly is not None:
            return seg_poly(a, b, self.poly)
        return seg_seg(a, b, self.a, self.b) - self.r


class Grid:
    CELL = 2.0

    def __init__(self):
        self.g = collections.defaultdict(list)

    def put(self, o):
        c = self.CELL
        for i in range(int(o.bb[0] // c), int(o.bb[2] // c) + 1):
            for j in range(int(o.bb[1] // c), int(o.bb[3] // c) + 1):
                self.g[i, j].append(o)

    def near(self, x0, y0, x1, y1):
        c = self.CELL
        seen = set()
        for i in range(int(x0 // c), int(x1 // c) + 1):
            for j in range(int(y0 // c), int(y1 // c) + 1):
                for o in self.g.get((i, j), ()):
                    if not o.dead and id(o) not in seen and o.bb[0] <= x1 and o.bb[2] >= x0 and o.bb[1] <= y1 and o.bb[3] >= y0:
                        seen.add(id(o))
                        yield o


class Seg:
    def __init__(self, a, b, w, net, code, layer, locked, item=None):
        self.a, self.b, self.w, self.net, self.code, self.layer, self.locked, self.item = a, b, w, net, code, layer, locked, item
        self.obj = None
        self.alive = True


def key(p):
    return (round(p[0], 4), round(p[1], 4))


class Board:
    def __init__(self, b):
        self.b = b
        self.grid = {l: Grid() for l in LAYERS}
        self.segs = []
        self.nodes = collections.defaultdict(list)          # (net, layer, point) -> segments ending there
        self.pads = collections.defaultdict(list)           # (net, layer) -> (pad object, centre, polygon)
        self.vias = collections.defaultdict(list)           # net -> (centre, radius)
        for f in b.GetFootprints():
            for p in f.Pads():
                net = p.GetNetname() or "@%s.%s" % (f.GetReference(), p.GetNumber())
                for l in LAYERS:
                    if not p.IsOnLayer(l):
                        continue
                    ps = p.GetEffectivePolygon(l)
                    for i in range(ps.OutlineCount()):
                        c = ps.Outline(i)
                        poly = [mm(c.CPoint(j)) for j in range(c.PointCount())]
                        o = Obj(net, "pad", (l,), poly=poly, ref=f.GetReference())
                        self.grid[l].put(o)
                        self.pads[net, l].append((o, mm(p.GetPosition()), poly))
                if p.HasHole():
                    r = max(p.GetDrillSizeX(), p.GetDrillSizeY()) / 2 / M
                    q = mm(p.GetPosition())
                    for l in LAYERS:
                        self.grid[l].put(Obj(net, "hole", (l,), q, q, r))
            if f.GetReference().startswith("H") and f.GetReference()[1:].isdigit():
                q = mm(f.GetPosition())
                for l in LAYERS:
                    self.grid[l].put(Obj("@standoff", "standoff", (l,), q, q, 0.0))
        ol = pcbnew.SHAPE_POLY_SET()
        b.GetBoardPolygonOutlines(ol, True)
        for c in [ol.COutline(0)] + [ol.CHole(0, i) for i in range(ol.HoleCount(0))]:
            pts = [mm(c.CPoint(j)) for j in range(c.PointCount())]
            for i in range(len(pts)):
                o = Obj("@edge", "edge", LAYERS, pts[i - 1], pts[i], 0.0)
                for l in LAYERS:
                    self.grid[l].put(o)
        for ko in check_trespass.keepouts(b):
            l = b.GetLayerID(ko["layer"])
            self.grid[l].put(Obj(tuple(ko["nets"]), "keep", (l,), poly=ko["hull"], ref="pads" in ko))
        for d in b.GetDrawings():
            if d.GetClass() == "PCB_SHAPE" and d.IsOnCopperLayer():
                ps = d.GetPolyShape().Outline(0)
                poly = [mm(ps.CPoint(j)) for j in range(ps.PointCount())]
                self.grid[d.GetLayer()].put(Obj(d.GetNetname(), "web", (d.GetLayer(),), poly=poly))
        y1 = b.FindFootprintByReference("Y1")
        if y1:
            bb = y1.GetBoundingBox(False)
            x0, y0, x1, y1_ = bb.GetLeft() / M - .5, bb.GetTop() / M - .5, bb.GetRight() / M + .5, bb.GetBottom() / M + .5
            own = tuple(p.GetNetname() for p in y1.Pads()) + check_si.QUIET
            self.grid[y1.GetLayer()].put(Obj(own, "xtal", (y1.GetLayer(),), poly=[(x0, y0), (x1, y0), (x1, y1_), (x0, y1_)]))
        for t in b.GetTracks():
            if t.Type() == pcbnew.PCB_VIA_T:
                q = mm(t.GetPosition())
                r = t.GetWidth(pcbnew.F_Cu) / 2 / M
                self.vias[t.GetNetname()].append((q, r))
                o = Obj(t.GetNetname(), "via", LAYERS, q, q, r)
                for l in LAYERS:
                    self.grid[l].put(o)
            else:
                self.add(Seg(mm(t.GetStart()), mm(t.GetEnd()), t.GetWidth() / M, t.GetNetname(), t.GetNetCode(), t.GetLayer(), t.IsLocked(), t))

    def add(self, s):
        s.obj = Obj(s.net, "track", (s.layer,), s.a, s.b, s.w / 2, ref=s)
        self.grid[s.layer].put(s.obj)
        self.segs.append(s)
        self.nodes[s.net, s.layer, key(s.a)].append(s)
        self.nodes[s.net, s.layer, key(s.b)].append(s)

    def new(self, a, b, w, like, locked):
        t = pcbnew.PCB_TRACK(self.b)
        t.SetStart(nm(a))
        t.SetEnd(nm(b))
        t.SetWidth(int(round(w * M)))
        t.SetLayer(like.layer)
        t.SetNetCode(like.code)
        t.SetLocked(locked)
        self.b.Add(t)
        self.add(Seg(mm(t.GetStart()), mm(t.GetEnd()), w, like.net, like.code, like.layer, locked, t))

    def remove(self, s):
        s.alive = s.obj.dead = False
        s.obj.dead = True
        self.nodes[s.net, s.layer, key(s.a)].remove(s)
        self.nodes[s.net, s.layer, key(s.b)].remove(s)
        self.b.RemoveNative(s.item)

    def pad_at(self, net, layer, p):
        return [x for x in self.pads.get((net, layer), ()) if in_poly(p, x[2])]

    def via_at(self, net, p):
        return [v for v in self.vias.get(net, ()) if dist(v[0], p) <= v[1]]

    def fill(self, like, tri):
        """a filled copper triangle on the track's net (centre-line corner and two points on the legs)"""
        sh = pcbnew.PCB_SHAPE(self.b)
        sh.SetShape(pcbnew.SHAPE_T_POLY)
        v = pcbnew.VECTOR_VECTOR2I()
        for p in tri:
            v.append(nm(p))
        sh.SetPolyPoints(v)
        sh.SetFilled(True)
        sh.SetWidth(0)
        sh.SetLayer(like.layer)
        self.b.Add(sh)
        sh.SetNet(self.b.FindNet(like.code))
        self.grid[like.layer].put(Obj(like.net, "web", (like.layer,), poly=list(tri)))

    # ------------------------------------------------------------ preparation
    def split_t(self):
        """an end lying on the middle of another segment of its net becomes a node of both"""
        for s in list(self.segs):
            for p in (s.a, s.b):
                for o in list(self.grid[s.layer].near(p[0], p[1], p[0], p[1])):
                    t = o.ref if o.kind == "track" else None
                    if not t or t is s or t.net != s.net or not t.alive:
                        continue
                    if pt_seg(p, t.a, t.b) < 1e-4 and dist(p, t.a) > 1e-3 and dist(p, t.b) > 1e-3:
                        a, b, w, lk = t.a, t.b, t.w, t.locked
                        self.remove(t)
                        self.new(a, p, w, t, lk)
                        self.new(p, b, w, t, lk)

        seen = {}
        for s in [s for s in self.segs if s.alive]:              # overlapping collinear pieces split into twins
            k = (s.net, s.layer) + tuple(sorted((key(s.a), key(s.b))))
            if k in seen:
                thin = min(s, seen[k], key=lambda x: x.w)
                seen[k] = max((s, seen[k]), key=lambda x: x is not thin)
                self.remove(thin)
            else:
                seen[k] = s

    # ------------------------------------------------------------ runs
    def is_anchor(self, net, layer, k):
        ss = self.nodes[net, layer, k]
        if len(ss) != 2 or any(dist(c, k) < 0.06 for c, _ in self.via_at(net, k)):
            return True
        return any(dist(c, k) < 0.06 for _, c, _ in self.pad_at(net, layer, k))

    def runs(self, nets):
        done = set()
        for (net, layer, k), ss in list(self.nodes.items()):
            if not ss or (nets and net not in nets) or not self.is_anchor(net, layer, k):
                continue
            for s in list(ss):
                if id(s) in done:
                    continue
                chain, pts, cur, at = [], [], s, k
                while True:
                    done.add(id(cur))
                    chain.append(cur)
                    here = cur.a if key(cur.a) == at else cur.b
                    there = cur.b if here is cur.a else cur.a
                    if not pts:
                        pts.append(here)
                    pts.append(there)
                    at = key(there)
                    if self.is_anchor(net, layer, at):
                        break
                    cur = next(x for x in self.nodes[net, layer, at] if x is not cur)
                    if id(cur) in done:
                        break
                yield chain, pts


class Run:
    def __init__(self, bd, chain, pts):
        self.bd, self.chain, self.pts = bd, chain, pts
        s = chain[0]
        self.net, self.layer = s.net, s.layer
        self.base = chain                    # the copper as it is: what a new path is measured against
        self.floor = 0.2                     # comfortable distance to other copper (rerouting a pinch may go to 0.15)
        self.cache = {}
        self.old_cache = {}
        self.arc = [0.0]
        for p, q in zip(pts, pts[1:]):
            self.arc.append(self.arc[-1] + dist(p, q))
        self.mine = {id(c.obj) for c in chain}
        net, l = self.net, self.layer
        # what the run touches and must go on touching: pads and vias of its net, other tracks of its net (not just at the ends)
        ends = {key(pts[0]), key(pts[-1])}
        self.neighbours = {id(c.obj) for k in ends for c in bd.nodes[net, l, k]}
        self.touch = []
        self.touched_tracks = set()
        xs, ys = [p[0] for p in pts], [p[1] for p in pts]
        for o in bd.grid[l].near(min(xs) - 1, min(ys) - 1, max(xs) + 1, max(ys) + 1):
            if o.net != net or o.kind not in ("pad", "via", "track") or id(o) in self.mine:
                continue
            if o.kind == "track" and id(o) in self.neighbours:
                continue
            if not any(o.dist(c.a, c.b) - c.w / 2 < -1e-3 for c in chain):
                continue
            if o.kind == "track":
                self.touched_tracks.add(id(o))
                if any(o.dist(p, p) - chain[0].w / 2 < 0 for p in (pts[0], pts[-1])):
                    continue
            if o.kind == "pad" and any(in_poly(p, o.poly) for p in (pts[0], pts[-1])):
                continue
            deep = min(o.dist(c.a, c.b) for c in chain) <= 0
            self.touch.append((o, deep))
        # ends: which directions other segments leave the node in, and whether the end is free inside a pad
        self.others = []
        self.padend = []
        self.viaend = []
        for p in (pts[0], pts[-1]):
            k = key(p)
            v = []
            for c in bd.nodes[net, l, k]:
                if id(c.obj) not in self.mine:
                    v.append(sub(c.b if key(c.a) == k else c.a, p))
            self.others.append(v)
            pads = bd.pad_at(net, l, p)
            vs = bd.via_at(net, p)
            self.padend.append(pads[0] if pads and not v and not vs else None)
            self.viaend.append(vs[0][0] if vs and not v else None)

    # ------------------------------------------------------------ clearance
    def target(self, o):
        if o.kind == "hole":
            return 0.25
        if o.kind == "edge":
            return 0.3
        if o.kind == "standoff":
            return 1.6
        if o.kind == "xtal":
            return 0.02
        if o.kind == "keep":
            return 0.2
        net, other = self.net, o.net
        if (check_si.is_victim(net) and check_si.is_aggressor(other)) or (check_si.is_aggressor(net) and check_si.is_victim(other)):
            return 0.46
        return 0.2

    def old_gap(self, o):
        g = self.old_cache.get(id(o))
        if g is None:
            g = self.old_cache[id(o)] = min(o.dist(c.a, c.b) - c.w / 2 for c in self.base)
        return g

    def need(self, o):
        """the gap this run has to keep to o: the comfortable one, or what it has now if that is less"""
        t = self.target(o)
        if o.kind in ("track", "pad", "via", "web") and t == 0.2 and not {"+3V3A", "+3V3S"} & {self.net, o.net}:   # (net class: 0.2)
            t = self.floor
        return min(t, self.old_gap(o))

    def clear(self, a, b, w):
        k = (a, b, w, self.floor)
        r = self.cache.get(k)
        if r is None:
            r = self.cache[k] = self._clear(a, b, w)
        return r

    def _clear(self, a, b, w):
        hw = w / 2
        m = 1.7 + hw
        for o in self.bd.grid[self.layer].near(min(a[0], b[0]) - m, min(a[1], b[1]) - m, max(a[0], b[0]) + m, max(a[1], b[1]) + m):
            if id(o) in self.mine:
                continue
            if o.kind == "keep":
                if self.net in o.net or (o.ref and not check_trespass.SENSITIVE.match(self.net) and
                                         self.bd.pad_at(self.net, self.layer, a)):
                    continue
            elif o.kind == "xtal":
                if self.net in o.net:
                    continue
            elif o.net == self.net:
                if o.kind == "track" and id(o) not in self.touched_tracks:
                    if id(o) in self.neighbours:
                        if crosses(a, b, o.a, o.b):
                            return False
                    elif o.dist(a, b) - hw < 0:
                        return False
                elif o.kind == "track" and crosses(a, b, o.a, o.b):
                    return False
                continue
            t = self.need(o)
            gap = o.dist(a, b) - hw
            if gap < t - EPS:
                return False
        return True

    def keeps_touch(self, i, j, path):
        """a stretch i..j of the old run that held a pad / via / track: its replacement holds it too"""
        w = self.chain[0].w
        for o, deep in self.touch:
            if any(o.dist(self.pts[n], self.pts[n + 1]) - self.chain[n].w / 2 < -1e-3 for n in range(i, j)):
                best = min(o.dist(p, q) for p, q in zip(path, path[1:]))
                if (best > 1e-6) if deep else (best - w / 2 >= -1e-3):
                    # another stretch outside i..j still holds it: nothing lost
                    if not any(o.dist(self.pts[n], self.pts[n + 1]) - self.chain[n].w / 2 < -1e-3
                               for n in range(len(self.chain)) if not i <= n < j):
                        return False
        return True

    def end_ok(self, end, p, q):
        v = sub(q, p)
        old = self.pts[1] if end == 0 else self.pts[-2]
        o0 = sub(old, self.pts[0 if end == 0 else -1])
        return all(angle(v, u) >= min(90.0, angle(o0, u)) - 0.6 for u in self.others[end])

    # ------------------------------------------------------------ search
    def starts(self, end):
        """[(vertex index, point)]: the anchor itself, or for a free end in a pad any good point of that pad"""
        n = len(self.pts)
        idx = range(n) if end == 0 else range(n - 1, -1, -1)
        base = 0 if end == 0 else n - 1
        out = [(base, self.pts[base])]
        if self.viaend[end] and dist(self.viaend[end], self.pts[base]) > 1e-3:
            out.append((base, self.viaend[end]))
        pad = self.padend[end]
        if not pad:
            return out
        _, c, poly = pad
        for i in idx:
            if i != base and in_poly(self.pts[i], poly):
                out.append((i, self.pts[i]))
            elif i != base:
                break
        p0 = self.pts[base]
        cand = {c}
        for q in self.pts:
            cand.update(((p0[0], q[1]), (q[0], p0[1]), (c[0], q[1]), (q[0], c[1])))
        out += [(base, q) for q in cand if in_poly(q, poly) and q != p0]
        return out

    def connectors(self, p, q, i, j):
        """0 / 45 / 90 paths p -> q of at most three segments; a middle leg lies on a line of the old stretch or half way"""
        out = []
        d0 = direction(p, q)
        if d0 is not None:
            out.append((p, q))
        vx, vy = q[0] - p[0], q[1] - p[1]
        for a in range(8):
            ax, ay = D[a]
            for c in ((a + 1) % 8, (a - 1) % 8, (a + 2) % 8, (a - 2) % 8):
                cx, cy = D[c]
                den = ax * cy - ay * cx
                s = (vx * cy - vy * cx) / den
                t = (ax * vy - ay * vx) / den
                if s > EPS and t > EPS:
                    out.append((p, (p[0] + s * ax, p[1] + s * ay), q))
        mids = self.mids(p, q, i, j)
        for m in range(8):
            mx, my = D[m]
            offs = mids[m % 4]
            for a in ((m + 1) % 8, (m - 1) % 8, (m + 2) % 8, (m - 2) % 8):
                ax, ay = D[a]
                den = ax * my - ay * mx
                for c in ((m + 1) % 8, (m - 1) % 8, (m + 2) % 8, (m - 2) % 8):
                    cx, cy = D[c]
                    den2 = cx * my - cy * mx
                    for off in offs:                     # middle line: points x with x cross m = off
                        s = (off - (p[0] * my - p[1] * mx)) / den
                        t = ((q[0] * my - q[1] * mx) - off) / den2
                        if s <= EPS or t <= EPS:
                            continue
                        u = (p[0] + s * ax, p[1] + s * ay)
                        v = (q[0] - t * cx, q[1] - t * cy)
                        if (v[0] - u[0]) * mx + (v[1] - u[1]) * my > EPS:
                            out.append((p, u, v, q))
        return out

    def mids(self, p, q, i, j):
        res = []
        for m in range(4):
            mx, my = D[m]
            f = lambda x: x[0] * my - x[1] * mx            # noqa: E731
            offs = {round(f(self.pts[n]), 5) for n in range(i, j + 1)}
            a, b = f(p), f(q)
            offs.update(round(a + (b - a) * k, 5) for k in (0.25, 0.5, 0.75))
            if len(offs) > 14:
                o = sorted(offs)
                offs = {o[int(k * (len(o) - 1) / 13)] for k in range(14)} | {round((a + b) / 2, 5)}
            res.append(offs)
        return res

    def search(self, w):
        """cheapest path at one width: (cost, [points]) or None"""
        n = len(self.pts)
        if n > 160:
            return None
        starts, ends = self.starts(0), self.starts(1)
        endpts = collections.defaultdict(list)
        for j, q in ends:
            endpts[j].append(q)
        states = collections.defaultdict(dict)        # vertex -> {(dir, point): (cost, path, last length)}
        for i, p in starts:
            states[i][None, p] = (0.0, [p], 0.0)
        best = None
        for i in range(n):
            for (d, p), (cost, path, last) in sorted(states.get(i, {}).items(), key=lambda kv: kv[1][0]):
                if best and cost >= best[0]:
                    continue
                for j in range(i + 1, min(n, i + 40)):
                    targets = list(endpts.get(j, ()))
                    if j < n - 1 and not (j in endpts and len(targets) > 3):
                        targets.append(self.pts[j])
                    for q in targets:
                        final = q in endpts.get(j, ())
                        old = self.arc[j] - self.arc[i] + dist(p, self.pts[i]) + dist(q, self.pts[j])
                        ranked = []
                        for c in self.connectors(p, q, i, j):
                            lens = [dist(a, b) for a, b in zip(c, c[1:])]
                            if min(lens) < 0.02 or sum(lens) > old + 0.25:
                                continue
                            ds = [direction(a, b) for a, b in zip(c, c[1:])]
                            if None in ds or any(turn(a, b) > 2 or a == b for a, b in zip(ds, ds[1:])):
                                continue
                            if d is not None and turn(d, ds[0]) > 2:
                                continue
                            cc = 0.0
                            prev, pl = d, last
                            for k, (dd, ln) in enumerate(zip(ds, lens)):
                                if dd == prev:
                                    if pl < SHORT:
                                        cc -= 0.8 if pl + ln >= SHORT else 0
                                    pl += ln
                                else:
                                    cc += 1.0 + (0.8 if ln < SHORT else 0) + (0.35 if prev is not None and turn(prev, dd) == 2 else 0)
                                    pl = ln
                                prev = dd
                            ranked.append((cost + cc + 0.04 * sum(lens), len(ranked), ds[-1], pl, c))
                        ranked.sort()
                        have = states[j].get
                        seen_dir = set()
                        for total, _, dl, pl, c in ranked:
                            if dl in seen_dir:
                                continue
                            if best and total >= best[0]:
                                break
                            if not final:
                                h = have((dl, q))
                                if h and h[0] <= total:
                                    seen_dir.add(dl)
                                    continue
                            if not all(self.clear(a, b, w) for a, b in zip(c, c[1:])):
                                continue
                            if not path[1:] and not self.end_ok(0, c[0], c[1]):
                                continue
                            if final and not self.end_ok(1, c[-1], c[-2]):
                                continue
                            if not self.keeps_touch(i, j, c):
                                continue
                            seen_dir.add(dl)
                            full = path + list(c[1:])
                            if final:
                                best = (total, simplify(full))
                            else:
                                states[j][dl, q] = (total, full, pl)
        return best

    # ------------------------------------------------------------ rerouting a pinch
    def free_point(self, p, hw, near):
        for o, need in near:
            x0, y0, x1, y1 = o.bb
            r = need + hw
            if p[0] < x0 - r or p[0] > x1 + r or p[1] < y0 - r or p[1] > y1 + r:
                continue
            if o.dist(p, p) - hw < need - EPS:
                return False
        return True

    def maze(self, a, b, w, din, dout):
        """A* on a 0.05 mm grid, 0 / 45 / 90 steps, from a to b at width w: [points] or None"""
        step, hw = 0.05, w / 2
        m = 2.5
        x0, y0, x1, y1 = min(a[0], b[0]) - m, min(a[1], b[1]) - m, max(a[0], b[0]) + m, max(a[1], b[1]) + m
        if (x1 - x0) * (y1 - y0) > 220:
            return None
        near = []
        for o in self.bd.grid[self.layer].near(x0 - 1.7, y0 - 1.7, x1 + 1.7, y1 + 1.7):
            if id(o) in self.mine:
                continue
            if o.kind == "keep":
                if self.net in o.net:
                    continue
            elif o.kind == "xtal":
                if self.net in o.net:
                    continue
            elif o.net == self.net:
                continue
            near.append((o, self.need(o)))
        free = {}

        def ok(i, j):
            r = free.get((i, j))
            if r is None:
                r = free[i, j] = self.free_point((a[0] + i * step, a[1] + j * step), hw, near)
            return r

        gx, gy = (b[0] - a[0]) / step, (b[1] - a[1]) / step

        def h(i, j):
            dx, dy = abs(gx - i), abs(gy - j)
            return (max(dx, dy) + 0.4142 * min(dx, dy)) * step

        start = (0, 0, din)
        cost = {start: 0.0}
        came = {}
        heap = [(h(0, 0), 0.0, 0, 0, din)]
        n = 0
        while heap and n < 120000:
            _, c, i, j, d = heapq.heappop(heap)
            if c > cost[i, j, d] + 1e-9:
                continue
            n += 1
            if h(i, j) < 0.35:
                p = (a[0] + i * step, a[1] + j * step)
                tail = self.finish(p, b, w, d, dout)
                if tail:
                    path = []
                    k = (i, j, d)
                    while k in came:
                        path.append((a[0] + k[0] * step, a[1] + k[1] * step))
                        k = came[k]
                    return simplify([a] + path[::-1] + tail[1:])
            for e in range(8):
                if d is not None and turn(d, e) > 1:
                    continue
                dx, dy = D[e]
                u, v = i + dx, j + dy
                if not (x0 <= a[0] + u * step <= x1 and y0 <= a[1] + v * step <= y1) or not ok(u, v):
                    continue
                nc = c + step * (1.4142 if dx and dy else 1.0) + (0.15 if d is not None and e != d else 0.0)
                if nc < cost.get((u, v, e), 1e9):
                    cost[u, v, e] = nc
                    came[u, v, e] = (i, j, d)
                    heapq.heappush(heap, (nc + h(u, v), nc, u, v, e))
        return None

    def finish(self, p, q, w, d, dout):
        """the last one or two legs of a maze path"""
        for c in [(p, q)] + [c for c in self.connectors(p, q, 0, 0) if len(c) == 3]:
            ds = [direction(u, v) for u, v in zip(c, c[1:]) if dist(u, v) > 1e-4]
            if not ds or None in ds:
                continue
            seq = [d] + ds + [dout]
            if any(x is not None and y is not None and turn(x, y) > 2 for x, y in zip(seq, seq[1:])):
                continue
            if all(self.clear(u, v, w) for u, v in zip(c, c[1:])):
                return list(c)
        return None

    def reroute(self, w, margin):
        """the run at width w, led round the places where it does not fit: [points] or None"""
        total = self.arc[-1]
        blocked = []
        for n, (a, b) in enumerate(zip(self.pts, self.pts[1:])):
            ln = dist(a, b)
            k = max(1, int(math.ceil(ln / 0.1)))
            for m in range(k):
                u = (a[0] + (b[0] - a[0]) * m / k, a[1] + (b[1] - a[1]) * m / k)
                v = (a[0] + (b[0] - a[0]) * (m + 1) / k, a[1] + (b[1] - a[1]) * (m + 1) / k)
                if not self.clear(u, v, w):
                    blocked.append((self.arc[n] + ln * m / k, self.arc[n] + ln * (m + 1) / k))
        if not blocked:
            return list(self.pts)
        spans = []
        for s, e in blocked:
            s, e = max(0.0, s - margin), min(total, e + margin)
            if spans and s <= spans[-1][1]:
                spans[-1][1] = max(e, spans[-1][1])
            else:
                spans.append([s, e])
        if len(spans) > 4:
            return None

        def at(s):
            for n, (a, b) in enumerate(zip(self.pts, self.pts[1:])):
                if self.arc[n + 1] >= s - 1e-9:
                    ln = dist(a, b)
                    u = (s - self.arc[n]) / ln
                    if u < 1e-3 / ln:
                        return n, a
                    if u > 1 - 1e-3 / ln:
                        return n + 1, b
                    return n, (a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u)
            return len(self.pts) - 1, self.pts[-1]

        out = [self.pts[0]]
        done = 0
        for s, e in spans:
            (i, a), (j, b) = at(s), at(e)
            out += [p for p in self.pts[done + 1:i + 1]]
            out.append(a)
            din = direction(out[-2], a) if len(out) > 1 and dist(out[-2], a) > 1e-4 else (
                direction(self.pts[i - 1], self.pts[i]) if i else None)
            nxt = next((p for p in self.pts[j + 1:] if dist(p, b) > 1e-4), None)
            dout = direction(b, nxt) if nxt else None
            leg = self.maze(a, b, w, din, dout)
            if not leg:
                return None
            out += leg[1:]
            done = j
        out += self.pts[done + 1:]
        out = simplify(out)
        legs = list(zip(out, out[1:]))
        if any(direction(a, b) is None for a, b in legs) or sum(dist(a, b) for a, b in legs) > total + 3.0:
            return None
        if any(crosses(*legs[i], *legs[j]) for i in range(len(legs)) for j in range(i + 2, len(legs))):
            return None
        if not self.end_ok(0, out[0], out[1]) or not self.end_ok(1, out[-1], out[-2]):
            return None
        if not all(self.clear(a, b, w) for a, b in legs):
            return None
        for o, _ in self.touch:
            if not any(o.dist(a, b) - w / 2 < -1e-3 for a, b in legs):
                return None
        return out

    def rerouted(self, w):
        """the run at one width w after rerouting, simplified again: [(a, b, w)] or None"""
        for floor in (0.2, 0.15):
            self.floor = floor
            for margin in (0.6, 2.0, 4.0):
                out = self.reroute(w, margin)
                if out:
                    tmp = copy.copy(self)
                    tmp.pts = out
                    tmp.chain = [Seg(a, b, w, self.net, 0, self.layer, False) for a, b in zip(out, out[1:])]
                    tmp.arc = [0.0]
                    for a, b in zip(out, out[1:]):
                        tmp.arc.append(tmp.arc[-1] + dist(a, b))
                    r = tmp.search(w)
                    path = r[1] if r else out
                    self.floor = 0.2
                    return [(a, b, w) for a, b in zip(path, path[1:])]
        self.floor = 0.2
        return None

    # ------------------------------------------------------------ widths
    def old_pieces(self):
        return [(c.w, dist(c.a, c.b)) for c in self.chain]

    def neck(self, path, wide, thin, budget):
        """path at `wide`, with its ends at `thin` where `wide` does not fit: [(a, b, w)] or None"""
        pieces = []
        total = sum(dist(a, b) for a, b in zip(path, path[1:]))
        step = 0.1
        s0, blocked = 0.0, []
        for a, b in zip(path, path[1:]):
            ln = dist(a, b)
            k = max(1, int(math.ceil(ln / step)))
            for m in range(k):
                u = (a[0] + (b[0] - a[0]) * m / k, a[1] + (b[1] - a[1]) * m / k)
                v = (a[0] + (b[0] - a[0]) * (m + 1) / k, a[1] + (b[1] - a[1]) * (m + 1) / k)
                if not self.clear(u, v, wide):
                    blocked.append((s0 + ln * m / k, s0 + ln * (m + 1) / k))
            s0 += ln
        if not blocked:
            return [(a, b, wide) for a, b in zip(path, path[1:])]
        first, last = blocked[0][0], blocked[-1][1]
        # one step from one end, or one at each end: the choice with the least narrow copper
        options = [(0.0, first), (last, total)]
        inner_head = max([e for s, e in blocked if (s + e) / 2 <= total / 2] or [0.0])
        inner_tail = min([s for s, e in blocked if (s + e) / 2 > total / 2] or [total])
        options.append((inner_head, inner_tail))
        options = [(h, t) for h, t in options if t - h >= 1.0 and h + total - t <= budget
                   and all(e <= h + 1e-6 or s >= t - 1e-6 for s, e in blocked)]
        if not options:
            return None
        head, tail = max(options, key=lambda o: o[1] - o[0])
        head = 0.0 if head <= 0 else max(head, SHORT)
        tail = total if tail >= total else min(tail, total - SHORT)
        s0 = 0.0
        for a, b in zip(path, path[1:]):
            ln = dist(a, b)
            cuts = [0.0] + [c - s0 for c in (head, tail) if s0 + 1e-3 < c < s0 + ln - 1e-3] + [ln]
            for u, v in zip(cuts, cuts[1:]):
                p = (a[0] + (b[0] - a[0]) * u / ln, a[1] + (b[1] - a[1]) * u / ln)
                q = (a[0] + (b[0] - a[0]) * v / ln, a[1] + (b[1] - a[1]) * v / ln)
                mid = s0 + (u + v) / 2
                pieces.append((p, q, wide if head - 1e-3 < mid < tail + 1e-3 else thin))
            s0 += ln
        if not all(self.clear(p, q, w) for p, q, w in pieces):
            return None
        return pieces

    def solve(self):
        """the new run [(a, b, w)] if it is better than the old one, else None"""
        ws = collections.Counter()
        for w, ln in self.old_pieces():
            ws[round(w, 3)] += ln
        wmin, wmax = min(ws), max(ws)
        total = sum(ws.values())
        if self.net.startswith("GND"):
            pref = [0.3, 0.25, 0.2]
        elif self.net in POWER:
            pref = [0.5, 0.4]
        else:
            dom = 0.25 if ws.get(0.25, 0) > 0.6 * total else 0.2
            pref = [dom, 0.45 - dom]
        if self.net in POWER:
            wide_old = sum(ln for w, ln in ws.items() if w >= 0.4 - 1e-6)
        else:
            wide_old = 0
        cands = []

        narrow_old = sum(ln for w, ln in self.old_pieces() if w < min(pref) - 1e-3)

        def offer(pieces, rank):
            pieces = merge(pieces)
            lens = [dist(a, b) for a, b, _ in pieces]
            if sum(ln for (a, b, w), ln in zip(pieces, lens) if w < min(pref) - 1e-3) > narrow_old + 0.3:
                return
            if self.net in POWER:
                if sum(ln for (a, b, w), ln in zip(pieces, lens) if w >= 0.4 - 1e-6) < min(wide_old, sum(lens)) - 0.7:
                    return
            cands.append((self.cost(pieces) + rank, len(cands), pieces))

        for n, w in enumerate(pref):
            r = self.search(w)
            if r:
                rank = 0.25 * n
                if self.net in POWER and w < 0.45 and ws.get(0.5, 0) > 0.5 * total:
                    rank = 1.2
                offer([(a, b, w) for a, b in zip(r[1], r[1][1:])], rank)
        if not cands or self.net in POWER or wmin < min(pref) - 1e-3:
            thin = [w for w in (0.4, 0.35, 0.3, 0.25, 0.2, 0.15) if w <= wmin + 0.002] or [wmin]
            for w in [wmin] + thin[:2]:
                r = self.search(w)
                if not r:
                    continue
                path = r[1]
                necked = False
                budget = max(3.0, sum(ln for x, ln in ws.items() if x <= w + 0.002) + 0.5)
                bigs = pref + sorted((x for x in ws if w + 0.002 < x < min(pref) - 0.002 or
                                      (self.net in POWER and w + 0.002 < x < min(pref) - 0.002)), reverse=True)
                for n, big in enumerate(bigs):
                    if big > w + 0.002:
                        p = self.neck(path, big, w, budget)
                        if p:
                            offer(p, 0.25 * n + 0.1)
                            necked = True
                offer([(a, b, w) for a, b in zip(path, path[1:])], 0.6 + 4 * max(0, pref[-1] - w))
                if necked:
                    break
        mixed = len(ws) > 1
        if mixed and all(len({round(w, 3) for *_, w in c[2]}) > 1 for c in cands):
            tries = [w for w in (0.4, 0.3) if w >= wmin - 1e-3] if self.net in POWER else pref[:1] + [0.2]
            for n, w in enumerate(dict.fromkeys(tries)):
                p = self.rerouted(w)
                if p:
                    offer(p, 0.25 * n - (0.5 if self.net not in POWER or w >= 0.4 else 0))
                    break
        if not cands:
            return None
        cost, _, pieces = min(cands)
        old = merge([(a, b, c.w) for a, b, c in zip(self.pts, self.pts[1:], self.chain)])
        oc = self.cost(old) + (0 if all(abs(w - old[0][2]) < 1e-3 for *_, w in old) else 0.3)
        if self.net in POWER and wmax < 0.4 - 1e-3 and min(w for *_, w in pieces) >= 0.4 - 1e-3:
            oc += 1.0
        same = len(pieces) == len(self.chain) and all(
            dist(a, p) < 1e-3 and dist(b, q) < 1e-3 and abs(w - c.w) < 1e-3
            for (a, b, w), p, q, c in zip(pieces, self.pts, self.pts[1:], self.chain))
        if same or cost >= oc - 0.02:
            return None
        return pieces

    def cost(self, pieces):
        c = 0.0
        prev = None
        for a, b, w in pieces:
            ln = dist(a, b)
            d = direction(a, b)
            c += 1.0 + (0.8 if ln < SHORT else 0) + 0.04 * ln
            if prev:
                if prev[0] == d:
                    c -= 0.3                       # a neck step on a straight line is no bend
                elif d is not None and prev[0] is not None and turn(d, prev[0]) == 2:
                    c += 0.35
                if abs(prev[1] - w) > 1e-3:
                    c += 1.0
            prev = (d, w)
        return c


def simplify(path):
    """drop repeated points and merge collinear legs"""
    out = [path[0]]
    for p in path[1:]:
        if dist(p, out[-1]) < 1e-5:
            continue
        if len(out) > 1 and direction(out[-2], out[-1]) is not None and direction(out[-2], out[-1]) == direction(out[-1], p):
            out[-1] = p
        else:
            out.append(p)
    return out


def merge(pieces):
    out = []
    for a, b, w in pieces:
        if out and abs(out[-1][2] - w) < 1e-3 and direction(a, b) is not None and direction(out[-1][0], out[-1][1]) == direction(a, b):
            out[-1] = (out[-1][0], b, w)
        else:
            out.append((a, b, w))
    return out


# ---------------------------------------------------------------- no hard 90s
def other_end(s, k):
    return s.b if key(s.a) == k else s.a


def hidden(bd, net, layer, k):
    """a joint under a pad or a via: nothing to see, nothing to chamfer"""
    return bool(bd.via_at(net, k) or bd.pad_at(net, layer, k))


def leg_ok(bd, seg, k_far, far, start, rest, shortest, tiny=TINY):
    """may a leg of length rest + cut be shortened to rest, the cut starting `start` -> the corner?"""
    net, layer = seg.net, seg.layer
    others = [c for c in bd.nodes[net, layer, k_far] if c is not seg]
    covered = hidden(bd, net, layer, k_far)
    if rest > 1e-3:
        if rest < tiny:                          # no slivers, hidden or not
            return False
        if covered:
            return True
        if shortest and len(others) == 1 and rest < SHORT:                 # a short piece left: only between two bends
            nxt = other_end(others[0], k_far)                              # of the same hand, else it is a jog
            cut = along(far, other_end(seg, k_far), rest)
            if side(start, cut, far) * side(cut, far, nxt) < -1e-9:
                return False
        return rest >= (shortest if len(others) == 1 else seg.w + 0.1)       # beside a junction: room for its web
    # the whole leg goes: the diagonal now joins whatever is at the far node
    v = sub(start, far)
    return all(angle(v, sub(other_end(c, k_far), far)) >= (134.0 if len(others) == 1 and not covered else 89.4) for c in others)


def cuts(longest):
    d = min(2.0, longest)
    out = [d]
    d = math.floor(d / 0.05) * 0.05
    while d >= 0.1 - 1e-9:
        out.append(d)
        d -= 0.05
    return sorted(set(round(x, 6) for x in out), reverse=True)


def along(p, q, d):
    """the point d from p towards q (nm; a 45 degree leg moves the same in x and y)"""
    f = d / dist(p, q)
    return (round(p[0] + (q[0] - p[0]) * f, 6), round(p[1] + (q[1] - p[1]) * f, 6))


def holds(run, pieces):
    """every pad, via and track the old stretch held is still held"""
    for o, _ in run.touch:
        if not any(o.dist(a, b) - w / 2 < -1e-3 for a, b, w in pieces):
            return False
    return True


def corner_of(bd, net, layer, k):
    """(a, b) when k is a visible joint of exactly two segments at right angles"""
    ss = bd.nodes[net, layer, k]
    if len(ss) != 2 or hidden(bd, net, layer, k):
        return None
    a, b = ss
    u, v = sub(key(other_end(a, k)), k), sub(key(other_end(b, k)), k)
    return (a, b) if abs(angle(u, v) - 90) < 0.6 else None


def chamfer_corner(bd, net, layer, k, least):
    c = corner_of(bd, net, layer, k)
    if not c:
        return False
    a, b = c
    P = a.a if key(a.a) == k else a.b
    A, B = other_end(a, k), other_end(b, k)
    ka, kb = key(A), key(B)
    La, Lb = dist(P, A), dist(P, B)
    run = Run(bd, [a, b], [A, P, B])
    # later passes may leave a short piece between two bends of one hand, the very last one any short piece
    shortest = SHORT if least >= 0.36 else 0.0 if least < 0.15 else 0.05
    tiny = TINY if least >= 0.149 else 0.04
    longest = []
    for seg, kf, L, F in ((a, ka, La, A), (b, kb, Lb, B)):
        far = corner_of(bd, net, layer, kf)
        if far:                                  # the leg is shared with another corner: half each
            nxt = other_end(far[0] if far[1] is seg else far[1], kf)
            z = side(P, F, B if seg is a else A) * side(F, P, nxt) > 0      # opposite turns: a step
            longest.append(L / 2 if z else (L - max(shortest, 0.05)) / 2)
        else:
            longest.append(L)
    widths = sorted({a.w, b.w}, reverse=True)
    for floor in (0.2, 0.15):
        run.floor = floor
        for d in cuts(min(longest)):
            if d < least:
                break
            p1, p2 = along(P, A, d), along(P, B, d)
            if not leg_ok(bd, a, ka, A, p2, La - d, shortest, tiny) or not leg_ok(bd, b, kb, B, p1, Lb - d, shortest, tiny):
                continue
            for w in widths:
                pieces = [(A, p1, a.w), (p1, p2, w), (p2, B, b.w)]
                pieces = [x for x in pieces if dist(x[0], x[1]) > 1e-3]
                if run.clear(p1, p2, w) and holds(run, pieces):
                    locked = a.locked or b.locked
                    bd.remove(a)
                    bd.remove(b)
                    for u, v, ww in pieces:
                        bd.new(u, v, ww, a, locked)
                    return True
    return False


def junctions(bd):
    """visible joints of three or more segments with a right angle among them: (net, layer, key, point, segments, dirs)"""
    for (net, layer, k), ss in list(bd.nodes.items()):
        if len(ss) < 3 or hidden(bd, net, layer, k):
            continue
        P = ss[0].a if key(ss[0].a) == k else ss[0].b
        dirs = [direction(P, other_end(s, k)) for s in ss]
        if any(a is not None and b is not None and turn(a, b) == 2 for i, a in enumerate(dirs) for b in dirs[i + 1:]):
            yield net, layer, k, P, list(ss), dirs


def move_to_anchor(bd, net, layer, k, P, ss):
    """a junction next to a via or pad on one of its arms: let every other arm run to that via / pad instead"""
    for stub in ss:
        V = other_end(stub, k)
        kv = key(V)
        centre = any(dist(c, V) < 0.06 for c, _ in bd.via_at(net, V)) or any(dist(c, V) < 0.06 for _, c, _ in bd.pad_at(net, layer, V))
        if not centre or dist(P, V) > 2.0:
            continue
        plans = []
        for arm in ss:
            if arm is stub:
                continue
            chain, pts, cur, here = [], [P], arm, k        # the arm from the junction to its next anchor
            while True:
                chain.append(cur)
                nxt = other_end(cur, here)
                pts.append(nxt)
                here = key(nxt)
                if bd.is_anchor(net, layer, here):
                    break
                cur = next(x for x in bd.nodes[net, layer, here] if x is not cur)
            if here == kv:
                plans = None
                break
            run = Run(bd, [stub] + chain, [V] + pts)
            # the stub goes with the junction: it is not a neighbour to keep an angle to
            run.others[0] = [sub(other_end(c, kv), V) for c in bd.nodes[net, layer, kv] if c is not stub]
            run.others[0] += [sub(pl[2][1], V) for pl in plans]
            res = None
            for w in sorted({c.w for c in chain}, reverse=True):
                found = run.search(w)
                if found:
                    path = found[1]
                    ds = [direction(a, b) for a, b in zip(path, path[1:])]
                    if all(turn(a, b) < 2 for a, b in zip(ds, ds[1:])) and (w >= max(c.w for c in chain) - 1e-4 or len({c.w for c in chain}) > 1):
                        res = (chain, w, path)
                        break
            if not res:
                plans = None
                break
            plans.append(res)
        if not plans:
            continue
        for chain, w, path in plans:
            locked = any(c.locked for c in chain)
            like = chain[0]
            for c in chain:
                bd.remove(c)
            for a, b in zip(path, path[1:]):
                bd.new(a, b, w, like, locked)
        bd.remove(stub)
        return True
    return False


def walk(bd, seg, k, d):
    """the points from node k along seg and its continuation up to d from it: [bend, ..., end] or None"""
    pts, cur = [], seg
    while True:
        a = cur.a if key(cur.a) == k else cur.b
        b = other_end(cur, k)
        ln = dist(a, b)
        if d <= ln + 1e-6:
            return pts + [along(a, b, min(d, ln))]
        d -= ln
        k = key(b)
        pts.append(b)
        nxt = [x for x in bd.nodes[cur.net, cur.layer, k] if x is not cur]
        if len(nxt) != 1:
            return None
        cur = nxt[0]


def fill_junction(bd, net, layer, k, P, ss, dirs):
    """a small 45 degree web of copper in each inside corner of the junction (all of them, or none): no slot, no wedge,
    no loop in the tracks"""
    pairs = [(i, j) for i in range(len(ss)) for j in range(i + 1, len(ss))
             if dirs[i] is not None and dirs[j] is not None and turn(dirs[i], dirs[j]) == 2]
    shapes = []
    for i, j in pairs:
        a, b = ss[i], ss[j]
        corner = (P[0] + 0.1 * (D[dirs[i]][0] + D[dirs[j]][0]), P[1] + 0.1 * (D[dirs[i]][1] + D[dirs[j]][1]))
        if any(o.kind == "web" and o.net == net and in_poly(corner, o.poly) for o in bd.grid[layer].near(*corner, *corner)):
            continue                                   # this corner already has its web
        run = Run(bd, [a, b], [other_end(a, k), P, other_end(b, k)])
        wmax = max(a.w, b.w)
        found = None
        for floor in (0.2, 0.15):
            run.floor = floor
            for visible in (0.5, 0.4, 0.35, 0.3, 0.25, 0.2, 0.15, 0.1):
                qs, rs = walk(bd, a, k, wmax + visible), walk(bd, b, k, wmax + visible)
                if not qs or not rs:
                    continue
                poly = [P] + qs + rs[::-1]
                if run.clear(qs[-1], rs[-1], 0.002) and not inside_triangle(bd, run, poly):
                    found = (a, poly)
                    break
            if found:
                break
        if not found:
            return False
        shapes.append(found)
    if not shapes:
        return None
    for a, poly in shapes:
        bd.fill(a, poly)
    return True


def inside_triangle(bd, run, tri):
    """anything of another net lying wholly within the web"""
    xs, ys = [p[0] for p in tri], [p[1] for p in tri]
    for o in bd.grid[run.layer].near(min(xs), min(ys), max(xs), max(ys)):
        if o.net == run.net or o.kind in ("keep", "xtal"):
            continue
        pts = o.poly if o.poly is not None else (o.a, o.b)
        if any(in_poly(p, tri) for p in pts):
            return True
    return False


def join_straight(bd):
    """two collinear pieces of one width are one segment"""
    n = 0
    for (net, layer, k), ss in list(bd.nodes.items()):
        if len(ss) != 2 or bd.via_at(net, k) or bd.pad_at(net, layer, k):        # (an end in a pad stays an end in it)
            continue
        a, b = ss
        if abs(a.w - b.w) > 1e-4:
            continue
        A, B = other_end(a, k), other_end(b, k)
        P = a.a if key(a.a) == k else a.b
        d1, d2 = direction(A, P), direction(P, B)
        if d1 is None or d1 != d2 or direction(A, B) != d1:
            continue
        if any(o.dist(P, P) - a.w / 2 < 0 and not (o.dist(A, B) - a.w / 2 < 0) for o in bd.grid[layer].near(*P, *P) if o.net == net):
            continue
        locked = a.locked or b.locked
        bd.remove(a)
        bd.remove(b)
        bd.new(A, B, a.w, a, locked)
        n += 1
    return n


def dedupe(bd):
    seen, n = {}, 0
    for s in list(bd.segs):
        if s.alive:
            k = (s.net, s.layer) + tuple(sorted((key(s.a), key(s.b))))
            if k in seen:
                old = seen[k]
                gone = s if s.w <= old.w else old
                seen[k] = old if gone is s else s
                bd.remove(gone)
                n += 1
            else:
                seen[k] = s
    return n


def dejog(bd):
    """a short step between two parallel pieces: slide one of them onto the other's line along the segment before it"""
    n = 0
    for s in list(bd.segs):
        if not s.alive or s.net.startswith("USB_D") or dist(s.a, s.b) >= SHORT:
            continue
        for ka, kb in ((key(s.a), key(s.b)), (key(s.b), key(s.a))):
            if any(len(bd.nodes[s.net, s.layer, k]) != 2 or hidden(bd, s.net, s.layer, k) for k in (ka, kb)):
                break
            n1 = next(x for x in bd.nodes[s.net, s.layer, ka] if x is not s)
            n2 = next(x for x in bd.nodes[s.net, s.layer, kb] if x is not s)
            F1, F2 = other_end(n1, ka), other_end(n2, kb)
            k1 = key(F1)
            pads = bd.pad_at(s.net, s.layer, k1)
            if len(bd.nodes[s.net, s.layer, k1]) == 1 and pads and not bd.via_at(s.net, k1):
                # the piece ends in a pad: slide it, its end stays on that pad
                d, e = sub(P_(n1, ka), F1), sub(P_(n2, kb), F2)
                den = d[0] * e[1] - d[1] * e[0]
                off = sub(P_(n2, kb), P_(n1, ka))
                run = Run(bd, [n1, s, n2], [F1, P_(n1, ka), P_(n2, kb), F2])
                G = (round(F1[0] + off[0], 6), round(F1[1] + off[1], 6))
                if abs(den) < 1e-6 and in_poly(G, pads[0][2]) and direction(G, F2) is not None \
                        and direction(G, F2) == direction(F1, P_(n1, ka)) and run.clear(G, F2, n2.w) and holds(run, [(G, F2, n2.w)]):
                    locked = n1.locked or n2.locked
                    for c in (n1, s, n2):
                        bd.remove(c)
                    bd.new(G, F2, n2.w, n2, locked)
                    n += 1
                    break
                continue
            if len(bd.nodes[s.net, s.layer, k1]) != 2 or bd.via_at(s.net, k1):
                continue
            m = next(x for x in bd.nodes[s.net, s.layer, k1] if x is not n1)
            if m is s or m is n2:
                continue
            M0 = other_end(m, k1)
            d, e = sub(F1, M0), sub((kb[0], kb[1]), F2)             # m goes M0 -> F1, n2's line F2 -> kb
            den = d[0] * e[1] - d[1] * e[0]
            if abs(den) < 1e-9:
                continue
            t = ((F2[0] - M0[0]) * e[1] - (F2[1] - M0[1]) * e[0]) / den
            X = (round(M0[0] + t * d[0], 6), round(M0[1] + t * d[1], 6))
            if t <= 0 or direction(M0, X) is None or direction(X, F2) is None or turn(direction(M0, X), direction(X, F2)) != 1 \
                    or dist(M0, X) < SHORT or dist(X, F2) < SHORT:
                continue
            run = Run(bd, [m, n1, s, n2], [M0, F1, P_(n1, ka), P_(n2, kb), F2])
            pieces = [(M0, X, m.w), (X, F2, n2.w)]
            if not all(run.clear(a, b, w) for a, b, w in pieces) or not holds(run, pieces):
                continue
            locked = any(c.locked for c in (m, n1, s, n2))
            for c in (m, n1, s, n2):
                bd.remove(c)
            for a, b, w in pieces:
                bd.new(a, b, w, m, locked)
            n += 1
            break
    return n


def P_(seg, k):
    """seg's end at node k"""
    return seg.a if key(seg.a) == k else seg.b


def chamfer(bd):
    """no hard 90s: junctions move onto a via / pad next to them, plain corners are cut at 45, the junctions left get webs"""
    moved = 0
    for net, layer, k, P, ss, _ in list(junctions(bd)):
        webbed = any(o.kind == "web" and o.net == net for o in bd.grid[layer].near(P[0] - .1, P[1] - .1, P[0] + .1, P[1] + .1))
        if not webbed and all(s.alive for s in ss):
            moved += move_to_anchor(bd, net, layer, k, P, ss)
    for least in (0.4, 0.4, 0.36, 0.2, 0.15, 0.15, 0.149, 0.1, 0.099):
        n = 0
        for (net, layer, k), ss in list(bd.nodes.items()):
            if len(ss) == 2:                      # (on the USB pair only its tie-in at the receptacle has one)
                n += chamfer_corner(bd, net, layer, k, least)
        j = join_straight(bd)
        print("chamfer: legs >= %.2f mm: %d corners, %d joins" % (least, n, j), flush=True)
    print("chamfer: %d short steps removed, %d twins, %d joins" % (dejog(bd), dedupe(bd), join_straight(bd)), flush=True)
    filled = plain = 0
    for net, layer, k, P, ss, dirs in junctions(bd):
        r = fill_junction(bd, net, layer, k, P, ss, dirs)
        if r:
            filled += 1
        elif r is False:
            plain += 1
            print("chamfer: plain T left: %s %s (%.3f, %.3f)" % (net, bd.b.GetLayerName(layer), P[0], P[1]))
    print("chamfer: junctions: %d moved onto a via / pad, %d webbed, %d left as a 90 degree T" % (moved, filled, plain), flush=True)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("src")
    ap.add_argument("dst")
    ap.add_argument("--only", default="")
    ap.add_argument("--skip", default="")
    ap.add_argument("--passes", type=int, default=4)
    ap.add_argument("--chamfer-only", action="store_true", help="keep the runs, only cut the right angles")
    a = ap.parse_args()
    b = pcbnew.LoadBoard(a.src)
    bd = Board(b)
    bd.split_t()
    nets = set(a.only.split(",")) - {""}
    skip = set(open(a.skip).read().split()) if a.skip else set()
    for n in range(0 if a.chamfer_only else a.passes):
        changed = 0
        for chain, pts in list(bd.runs(nets)):
            net = chain[0].net
            if net.startswith("USB_D") or net in skip or not all(c.alive for c in chain):
                continue
            pieces = Run(bd, chain, pts).solve()
            if not pieces:
                continue
            locked = any(c.locked for c in chain)
            like = chain[0]
            for c in chain:
                bd.remove(c)
            for p, q, w in pieces:
                bd.new(p, q, w, like, locked)
            changed += 1
        print("straighten: pass %d, %d runs redrawn" % (n + 1, changed), flush=True)
        if not changed:
            break
    chamfer(bd)
    pcbnew.ZONE_FILLER(b).Fill(b.Zones())
    b.Save(a.dst)


if __name__ == "__main__":
    main()
    sys.stdout.flush()
    os._exit(0)
