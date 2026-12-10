#!/usr/bin/env python3
"""Tidy routed copper without changing what is connected (no new vias, nothing ripped up):

    python3 tools/route_polish.py --in IN.kicad_pcb --out OUT.kicad_pcb [--comfort 0.2]

In this order (each step is verified against the house clearance of `pcb/fab_spec.json`; a change that would make any
copper too close is not made):
  1. zero-length segments are deleted and collinear segments of one net that meet in a plain joint are merged;
  2. a segment at an odd angle (not 0 / 45 / 90 degrees) becomes a straight run plus a 45 degree run with the same end
     points (the end points stay, so connectivity cannot change);
  3. a sharp bend (two segments of one net meeting at 45 degrees) is opened into two blunt bends;
  4. copper closer than the comfort distance (default 0.2 mm) is nudged apart when there is room (spec_fix's mover).
Then run `finalize.py` (zone refill) and the checks.  pcbnew rewrites the project file next to the board it saves: run it on a
scratch copy and restore the project file."""
import argparse
import collections
import math
import os
import sys

import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import check_spec  # noqa: E402
import spec_fix  # noqa: E402
from spec_fix import CU, M, P, cp, uid, v2  # noqa: E402

TOL = 0.5          # degrees: within this of 0 / 45 / 90 counts as straight


def tracks(board):
    return [t for t in board.GetTracks() if t.GetClass() != "PCB_VIA" and t.GetLayer() in CU]


def angle(t):
    dx, dy = (t.GetEnd().x - t.GetStart().x) / M, (t.GetEnd().y - t.GetStart().y) / M
    return abs(math.degrees(math.atan2(dy, dx))) % 90


def is_octi(a):
    return a < TOL or a > 90 - TOL or abs(a - 45) < TOL


def new_track(board, like, p, q):
    t = pcbnew.PCB_TRACK(board)
    t.SetLayer(like.GetLayer())
    t.SetNet(like.GetNet())
    t.SetWidth(like.GetWidth())
    t.SetStart(P(*p))
    t.SetEnd(P(*q))
    return t


class Polisher(spec_fix.Fixer):
    def __init__(self, board, spec):
        super().__init__(board, spec)
        ol = pcbnew.SHAPE_POLY_SET()
        board.GetBoardPolygonOutlines(ol, True)
        self.inner = pcbnew.SHAPE_POLY_SET(ol)
        self.inner.Inflate(-int((spec["house"]["edge_clearance"] + 0.3) * M), pcbnew.CORNER_STRATEGY_ROUND_ALL_CORNERS, int(0.05 * M))

    def inside(self, *pts):
        return all(self.inner.Contains(P(*p)) for p in pts)

    def clean(self, t):
        return not self.conflicts(t) and not self.over_hole(t) and not self.over_cutout(t)

    def over_cutout(self, t):
        """True when track t comes closer than the edge clearance to a routed window (a hole in the board outline)"""
        if not hasattr(self, "_cutouts"):
            ol = pcbnew.SHAPE_POLY_SET()
            self.b.GetBoardPolygonOutlines(ol, True)
            self._cutouts = [(ol.CHole(0, i), ol.CHole(0, i).BBox()) for i in range(ol.HoleCount(0))]
        sh = pcbnew.SHAPE_SEGMENT(t.GetStart(), t.GetEnd(), t.GetWidth())
        bb = sh.BBox()
        bb.Inflate(int(0.31 * M))
        for hole, hb in self._cutouts:
            if bb.Intersects(hb):
                ps = pcbnew.SHAPE_POLY_SET()
                ps.AddOutline(hole)
                if ps.Collide(sh, int(0.3 * M)):
                    return True
        return False

    # 1 ---------------------------------------------------------------------------------------------------------------
    def cleanup(self):
        """delete zero-length segments, merge collinear plain joints; returns (deleted, merged)"""
        dead = []
        seen = set()
        for t in tracks(self.b):
            a, c = (t.GetStart().x, t.GetStart().y), (t.GetEnd().x, t.GetEnd().y)
            key = (t.GetNetCode(), t.GetLayer(), min(a, c), max(a, c))
            if math.hypot(a[0] - c[0], a[1] - c[1]) < 0.01 * M or key in seen:      # a stub under 10 um or an exact duplicate
                dead.append(t)
            seen.add(key)
        gone = {uid(t) for t in dead}
        merged = 0
        for t in tracks(self.b):
            if uid(t) in gone:
                continue
            kind, mates = self.joint(t, "E")
            if kind != "free" or len(mates) != 2:
                continue
            o, e = mates[1]
            if uid(o) in gone or o.GetWidth() != t.GetWidth() or o.GetStart() == o.GetEnd():
                continue
            far = o.GetEnd() if e == "S" else o.GetStart()
            a, b, c = v2(t.GetStart()), v2(t.GetEnd()), v2(far)
            cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0])
            dot = (b[0] - a[0]) * (c[0] - b[0]) + (b[1] - a[1]) * (c[1] - b[1])
            if abs(cross) < 1e-6 and dot > 0:
                t.SetEnd(far)
                gone.add(uid(o))
                dead.append(o)
                merged += 1
        for o in dead:
            self.b.Remove(o)
        return len(dead) - merged, merged

    def overlaps(self):
        """two segments of one net that leave a joint in the same direction overlap: the longer one is cut back to the far end of the shorter"""
        n = 0
        for t in tracks(self.b):
            for end in ("S", "E"):
                kind, mates = self.joint(t, end)
                if kind != "free" or len(mates) != 2:
                    continue
                o, e = mates[1]
                a = v2(t.GetEnd() if end == "S" else t.GetStart())
                j = v2(t.GetStart() if end == "S" else t.GetEnd())
                c = v2(o.GetEnd() if e == "S" else o.GetStart())
                u, w = (a[0] - j[0], a[1] - j[1]), (c[0] - j[0], c[1] - j[1])
                nu, nw = math.hypot(*u), math.hypot(*w)
                if nu < 1e-6 or nw < 1e-6 or (u[0] * w[0] + u[1] * w[1]) / (nu * nw) < 0.99999 or max(nu, nw) > 3.0:
                    continue
                short, long_, F = (t, o, a) if nu < nw else (o, t, c)
                lend = e if long_ is o else end                  # the end of the long segment that sits at the joint
                if uid(short) == uid(long_):
                    continue
                (long_.SetStart if lend == "S" else long_.SetEnd)(P(*F))
                n += 1
        return n

    def collapse(self, limit=0.05):
        """a jog shorter than `limit` between two plain joints is removed: the neighbour on one side is pulled onto the other end"""
        n, dead = 0, []
        for t in tracks(self.b):
            if t.GetLength() / M >= limit or t.GetLength() == 0:
                continue
            ks, ms = self.joint(t, "S")
            ke, me = self.joint(t, "E")
            if ks != "free" or ke != "free" or len(ms) != 2 or len(me) != 2:
                continue
            (a, ea), (c, ec) = ms[1], me[1]
            if uid(a) == uid(c) or uid(a) in {uid(x) for x in dead} or uid(c) in {uid(x) for x in dead}:
                continue
            old_a = cp(a.GetStart() if ea == "S" else a.GetEnd())
            (a.SetStart if ea == "S" else a.SetEnd)(t.GetEnd())               # a now meets c at t's far end
            if self.clean(a):
                dead.append(t)
                n += 1
                continue
            (a.SetStart if ea == "S" else a.SetEnd)(old_a)
            old_c = cp(c.GetStart() if ec == "S" else c.GetEnd())
            (c.SetStart if ec == "S" else c.SetEnd)(t.GetStart())             # or c onto t's near end
            if self.clean(c):
                dead.append(t)
                n += 1
            else:
                (c.SetStart if ec == "S" else c.SetEnd)(old_c)
        for t in dead:
            t.SetEnd(t.GetStart())                                            # zero length: the cleanup phase deletes it
        return n

    def vias_out_of_pads(self):
        """a via whose centre lies inside an SMD pad (solder wicks down the barrel) moves out to the nearest clear spot; the
        track ends on it follow (a stub from the pad is added when nothing but the pad was on it)"""
        n = 0
        smd = [(f, p) for f in self.b.GetFootprints() for p in f.Pads() if p.GetAttribute() in (pcbnew.PAD_ATTRIB_SMD, pcbnew.PAD_ATTRIB_CONN)]
        for v in [t for t in self.b.GetTracks() if t.GetClass() == "PCB_VIA"]:
            pos = v.GetPosition()
            own = [p for f, p in smd if p.HitTest(pos)]
            if not own:
                continue
            pad = own[0]
            attached = [t for t in tracks(self.b) if t.GetNetCode() == v.GetNetCode() and (t.GetStart() == pos or t.GetEnd() == pos)]
            done = False
            for r in [0.1 * k for k in range(4, 14)]:
                for a in range(0, 360, 15):
                    q = P(pos.x / M + r * math.cos(math.radians(a)), pos.y / M + r * math.sin(math.radians(a)))
                    if any(p.HitTest(q) for f, p in smd) or not self.inside(v2(q)):
                        continue
                    if not self.via_clean(v, q):
                        continue
                    saved = [(t, t.GetStart(), t.GetEnd()) for t in attached]
                    v.SetPosition(q)
                    for t in attached:
                        (t.SetStart if t.GetStart() == pos else t.SetEnd)(q)
                    added = None
                    if not attached:
                        added = new_track(self.b, v, v2(pad.GetPosition()), v2(q))
                        added.SetLayer(pad.GetLayer() if pad.GetLayer() in CU else pcbnew.F_Cu)
                        added.SetWidth(int(0.2 * M))
                    ok = all(self.clean(t) for t in attached) and (added is None or self.clean(added))
                    if ok:
                        if added is not None:
                            self.b.Add(added)
                            self.idx.add(("track", added), None, 0.0)
                        n += 1
                        done = True
                        break
                    v.SetPosition(pos)
                    for t, a0, b0 in saved:
                        t.SetStart(a0)
                        t.SetEnd(b0)
                if done:
                    break
        return n

    def via_clean(self, v, q):
        """no other-net copper within the house clearance of via v placed at q, on either outer layer"""
        old = cp(v.GetPosition())
        v.SetPosition(q)
        bad = False
        for layer in CU:
            sh = v.GetEffectiveShape(layer)
            for it in self.idx.near(v.GetBoundingBox(), self.clr + 0.5):
                kind, o = it
                if uid(o) == uid(v) or o.GetNetCode() == v.GetNetCode():
                    continue
                s2 = spec_fix.shape_of(it, layer)
                if s2 is not None and sh.Collide(s2, int(self.clr * M)):
                    bad = True
        v.SetPosition(old)
        return not bad

    # 2 ---------------------------------------------------------------------------------------------------------------
    def straighten(self):
        n = 0
        for t in tracks(self.b):
            if is_octi(angle(t)) or t.GetLength() / M < 0.05:
                continue
            p, q = v2(t.GetStart()), v2(t.GetEnd())
            dx, dy = q[0] - p[0], q[1] - p[1]
            sx, sy = (1 if dx >= 0 else -1), (1 if dy >= 0 else -1)
            ax, ay = abs(dx), abs(dy)
            if ax >= ay:
                cands = [(p[0] + sx * ay, p[1] + sy * ay), (p[0] + sx * (ax - ay), p[1])]       # 45 first / straight first
            else:
                cands = [(p[0] + sx * ax, p[1] + sy * ax), (p[0], p[1] + sy * (ay - ax))]
            for c in cands:
                if not self.inside(p, c, q):
                    continue
                a = new_track(self.b, t, p, c)
                b = new_track(self.b, t, c, q)
                if self.clean(a) and self.clean(b) and not self.over_hole(a) and not self.over_hole(b):
                    t.SetEnd(P(*c))                    # t becomes the first leg, b the second
                    if self.clean(t):
                        self.b.Add(b)
                        self.idx.add(("track", b), None, 0.0)
                        n += 1
                        break
                    t.SetEnd(P(*q))
        return n

    def weld(self, reach=0.15):
        """two free ends of one net on one layer that are not on the same point but overlap (closer than `reach`, so the copper
        already joins them) are put on the same point: the run is then one chain and the next steps can straighten it"""
        n = 0
        ends = []
        for t in tracks(self.b):
            for e in ("S", "E"):
                kind, mates = self.joint(t, e)
                if kind == "free" and len(mates) == 1:
                    ends.append((t, e, v2(t.GetStart() if e == "S" else t.GetEnd())))
        done = set()
        for i, (t, e, p) in enumerate(ends):
            if (uid(t), e) in done:
                continue
            for u, f, q in ends[i + 1:]:
                if uid(u) == uid(t) or (uid(u), f) in done or u.GetNetCode() != t.GetNetCode() or u.GetLayer() != t.GetLayer():
                    continue
                d = math.hypot(p[0] - q[0], p[1] - q[1])
                if d < 1e-6 or d > reach:
                    continue
                old = cp(t.GetStart() if e == "S" else t.GetEnd())
                (t.SetStart if e == "S" else t.SetEnd)(P(*q))
                if self.clean(t) and not self.over_hole(t):
                    n += 1
                    done.add((uid(t), e)); done.add((uid(u), f))
                    break
                (t.SetStart if e == "S" else t.SetEnd)(old)
        return n

    def touching(self, pt, w, net, layer):
        """ids of the pads / vias of `net` whose copper the end of a track of width w at pt overlaps"""
        out = set()
        for kind, o in self.idx.near(pcbnew.BOX2I(P(pt[0] - 1, pt[1] - 1), pcbnew.VECTOR2I(int(2 * M), int(2 * M))), 0.0):
            if kind in ("pad", "via") and o.GetNetCode() == net:
                sh = spec_fix.shape_of((kind, o), layer)
                if sh is not None and sh.Collide(P(*pt), int(w / 2 * M) + 1000):
                    out.add(uid(o))
        return out

    def drilled(self):
        """every drilled pad hole (NPTH switch pegs, standoffs, through-hole pads): (x, y, radius, net)"""
        if not hasattr(self, "_holes"):
            self._holes = []
            for f in self.b.GetFootprints():
                for pad in f.Pads():
                    d = pad.GetDrillSize()
                    if d.x > 0:
                        self._holes.append((pad.GetPosition().x / M, pad.GetPosition().y / M, max(d.x, d.y) / M / 2, pad.GetNetCode()))
        return self._holes

    def over_hole(self, x):
        """True when track x passes closer to a pad hole than the hole clearance (the conflict index holds copper only)"""
        a, b = v2(x.GetStart()), v2(x.GetEnd())
        for hx, hy, r, net in self.drilled():
            if net == x.GetNetCode() and net != 0:
                continue
            if spec_fix.seg_dist(a, b, (hx, hy), (hx, hy))[0] - x.GetWidth() / M / 2 - r < self.hole_clr + 0.02:
                return True
        return False

    def over_own_via(self, x, anchors):
        """True when track x runs over the drill of a via of its own net (KiCad's hole clearance applies to it too); vias at the
        run's two end points are where it is meant to land"""
        for kind, o in self.idx.near(x.GetBoundingBox(), 1.0):
            if kind != "via" or o.GetNetCode() != x.GetNetCode():
                continue
            c = v2(o.GetPosition())
            if any(math.hypot(c[0] - a[0], c[1] - a[1]) < 0.02 for a in anchors):
                continue
            d = spec_fix.seg_dist(v2(x.GetStart()), v2(x.GetEnd()), c, c)[0] - x.GetWidth() / M / 2 - o.GetDrillValue() / M / 2
            if d < self.hole_clr + 0.02:
                return True
        return False

    # 2b --------------------------------------------------------------------------------------------------------------
    def chains(self):
        """maximal runs of segments joined end to end by plain two-segment joints (no pad, via or T-junction between them):
        [(segments in order, points A, v1 ... B, tips)], each segment in exactly one run"""
        used, out = set(), []
        for t in tracks(self.b):
            if uid(t) in used or t.GetLength() == 0:
                continue
            used.add(uid(t))
            chain, tips = [t], {}
            for end in ("S", "E"):
                cur, e, run = t, end, []
                while True:
                    kind, mates = self.joint(cur, e)
                    if kind != "free" or len(mates) != 2:
                        break
                    o, oe = mates[1]
                    if uid(o) in used or o.GetLength() == 0:
                        break
                    used.add(uid(o))
                    run.append(o)
                    cur, e = o, ("E" if oe == "S" else "S")
                tips[end] = (cur, e)
                chain = (run[::-1] + chain) if end == "S" else (chain + run)
            first, fe = tips["S"]
            pts = [v2(first.GetStart() if fe == "S" else first.GetEnd())]
            for x in chain:
                s_, e_ = v2(x.GetStart()), v2(x.GetEnd())
                cur = pts[-1]
                pts.append(e_ if math.hypot(cur[0] - s_[0], cur[1] - s_[1]) <= math.hypot(cur[0] - e_[0], cur[1] - e_[1]) else s_)
            out.append((chain, pts, tips))
        return out

    @staticmethod
    def octi_paths(a, b):
        """the 0 / 45 / 90 degree routes from a to b with the fewest bends: [a, b] when they lie on such a line, else the two
        one-bend routes (straight first / 45 first)"""
        dx, dy = b[0] - a[0], b[1] - a[1]
        ax, ay = abs(dx), abs(dy)
        sx, sy = (1 if dx >= 0 else -1), (1 if dy >= 0 else -1)
        if ax < 1e-6 or ay < 1e-6 or abs(ax - ay) < 1e-4:
            return [[a, b]]
        if ax >= ay:
            return [[a, (a[0] + sx * (ax - ay), a[1]), b], [a, (a[0] + sx * ay, a[1] + sy * ay), b]]
        return [[a, (a[0], a[1] + sy * (ay - ax)), b], [a, (a[0] + sx * ax, a[1] + sy * ax), b]]

    def pinned(self, chain, pts):
        """indexes of the segments of the run that a track end, pad or via of the same net touches anywhere but at the run's two end
        points (a T-junction on a segment, a pad it passes over): they stay exactly as they are, the rest of the run is re-chosen"""
        ids = {uid(x) for x in chain}
        net = chain[0].GetNetCode()
        out = set()
        for m, x in enumerate(chain):
            w = x.GetWidth() / M / 2
            a, b = v2(x.GetStart()), v2(x.GetEnd())
            for kind, o in self.idx.near(x.GetBoundingBox(), 0.4):
                if o.GetNetCode() != net or uid(o) in ids:
                    continue
                if kind == "pad":
                    if not o.IsOnLayer(x.GetLayer()):
                        continue
                    c = v2(o.GetPosition())
                    if any(math.hypot(c[0] - e[0], c[1] - e[1]) < 0.05 for e in (pts[0], pts[-1])):
                        continue
                    if o.GetEffectiveShape(x.GetLayer()).Collide(x.GetEffectiveShape(), 0):
                        out.add(m)
                    continue
                if kind == "track":
                    if o.GetLayer() != x.GetLayer():
                        continue
                    qs, r = [v2(o.GetStart()), v2(o.GetEnd())], o.GetWidth() / M / 2
                else:
                    qs, r = [v2(o.GetPosition())], o.GetWidth(x.GetLayer()) / M / 2
                for q in qs:
                    if any(math.hypot(q[0] - e[0], q[1] - e[1]) < 0.02 for e in (pts[0], pts[-1])):
                        continue
                    if spec_fix.seg_dist(a, b, q, q)[0] < w + r + 0.01:
                        out.add(m)
        return out

    def rechain(self, window=14):
        """every bend costs: in each run of segments between two fixed points (see chains) the vertices are re-chosen so that the run
        has as few segments as possible: any stretch of vertices may be replaced by a straight 0 / 45 / 90 degree segment or by one
        bend, if that is clean (0.2 mm roomy first, the house minimum only when roomy does not work), not longer than the stretch
        it replaces by more than 3 percent (+0.05 mm), clear of every drilled hole and of the net's own vias.  The first end of a run
        that only touches a pad / via may slide up to 0.3 mm along it so a run that is off a clean line by a hair becomes one
        straight segment.  Kept only when the run gets fewer segments.  Gets rid of staircases and the sideways nubs a maze
        router leaves."""
        n = 0
        for chain, pts, tips in self.chains():
            k = len(chain)
            if k < 2 or (k == 2 and min(math.hypot(pts[i + 1][0] - pts[i][0], pts[i + 1][1] - pts[i][1]) for i in range(2)) >= 0.2):
                continue                                              # two segments are only worth a look when one of them is a tiny jog
            if chain[0].GetNetname().startswith("USB_D"):
                continue                                              # the pair is length-matched and tuned by route_usb.py: its lengths stay
            pin = self.pinned(chain, pts)
            t, net, layer = chain[0], chain[0].GetNetCode(), chain[0].GetLayer()
            wmax = max(x.GetWidth() for x in chain)
            wmm = wmax / M
            seglen = [math.hypot(pts[i + 1][0] - pts[i][0], pts[i + 1][1] - pts[i][1]) for i in range(k)]
            starts = [pts[0]]
            cur, e = tips["S"]
            kind, mates = self.joint(cur, e)
            if kind == "free" and len(mates) == 1 and not os.environ.get("RC_NOSLIDE"):                      # the run starts by touching, not inside, a pad / via
                held = self.touching(pts[0], wmm, net, layer)
                if held:
                    # candidate slides: make pts[0] -> pts[j] exactly octilinear by moving pts[0] along x or y
                    for j in range(1, min(k, window) + 1):
                        X, Y = pts[0], pts[j]
                        ddx, ddy = X[0] - Y[0], X[1] - Y[1]
                        if abs(abs(ddx) - abs(ddy)) > 0.3 or min(abs(ddx), abs(ddy)) < 1e-6:
                            continue
                        for nx, ny in ((Y[0] + math.copysign(abs(ddy), ddx), X[1]), (X[0], Y[1] + math.copysign(abs(ddx), ddy))):
                            if 1e-6 < math.hypot(nx - X[0], ny - X[1]) < 0.3 and (held & self.touching((nx, ny), wmm, net, layer)):
                                starts.append((nx, ny))
            best = None
            for clr in (0.2,):                                # the analog nets' class needs 0.2 mm: only roomy routes are made
                cache = {}

                def feasible(poly):
                    key = tuple(poly)
                    if key not in cache:
                        legs = [new_track(self.b, t, poly[i], poly[i + 1]) for i in range(len(poly) - 1)]
                        for x in legs:
                            x.SetWidth(wmax)
                        cache[key] = self.inside(*poly) and all(
                            not self.conflicts(x, clr) and not self.over_own_via(x, (pts[0], pts[-1])) and not self.over_hole(x) for x in legs)
                    return cache[key]

                for st in starts:
                    # dp over vertex index: (segments, length, previous index, polyline)
                    dp = {0: (0, 0.0, None, [st])}
                    for i in range(0, k):
                        if i not in dp:
                            continue
                        base = dp[i]
                        P0 = st if i == 0 else pts[i]
                        for j in range(i + 1, min(k, i + window) + 1):
                            if pin & set(range(i, j)) and not (j == i + 1 and (i > 0 or st == pts[0])):
                                continue                              # a touched segment is kept exactly as it is
                            old = sum(seglen[i:j])
                            polys = [[P0, pts[j]]] if j == i + 1 and (i > 0 or st == pts[0]) else self.octi_paths(P0, pts[j])
                            for poly in polys:
                                ln = sum(math.hypot(poly[m + 1][0] - poly[m][0], poly[m + 1][1] - poly[m][1]) for m in range(len(poly) - 1))
                                kept = j == i + 1 and P0 == pts[i] and poly[-1] == pts[j]      # the segment as it is: its copper is already there
                                if (j > i + 1 and ln > old * 1.03 + 0.05) or not (kept or feasible(poly)):
                                    continue
                                cand = (base[0] + len(poly) - 1, base[1] + ln, i, base[3] + poly[1:])
                                if j not in dp or cand[:2] < dp[j][:2]:
                                    dp[j] = cand
                                break
                    if k in dp and dp[k][0] < k and (best is None or dp[k][:2] < best[:2]):
                        best = dp[k]
                if best:
                    break
            if not best:
                continue
            Q = best[3]
            for i, x in enumerate(chain):                 # reuse the old segments: the first ones become the new legs, the rest zero length
                x.SetWidth(wmax)
                if i < len(Q) - 1:
                    x.SetStart(P(*Q[i]))
                    x.SetEnd(P(*Q[i + 1]))
                    self.idx.add(("track", x), None, 0.0)
                else:
                    x.SetStart(P(*Q[-1]))
                    x.SetEnd(P(*Q[-1]))
            n += 1
        return n

    # 3 ---------------------------------------------------------------------------------------------------------------
    def blunt(self, d=0.3):
        """a 45 degree bend between two octilinear segments becomes a 90 and a 135 degree bend"""
        n = 0
        for t in tracks(self.b):
            for end in ("S", "E"):
                kind, mates = self.joint(t, end)
                if kind != "free" or len(mates) != 2:
                    continue
                o, e = mates[1]
                if o.GetWidth() != t.GetWidth() or not is_octi(angle(t)) or not is_octi(angle(o)):
                    continue
                J = v2(t.GetStart() if end == "S" else t.GetEnd())
                ta = v2(t.GetEnd() if end == "S" else t.GetStart())
                ob = v2(o.GetEnd() if e == "S" else o.GetStart())
                u = (ta[0] - J[0], ta[1] - J[1])
                w = (ob[0] - J[0], ob[1] - J[1])
                nu, nw = math.hypot(*u), math.hypot(*w)
                if nu < 1e-6 or nw < 1e-6:
                    continue
                cs = (u[0] * w[0] + u[1] * w[1]) / (nu * nw)
                if abs(cs - math.cos(math.radians(45))) > 0.01:
                    continue
                if min(nu, nw) < d + 0.15:
                    continue
                uh, wh = (u[0] / nu, u[1] / nu), (w[0] / nw, w[1] / nw)
                A = (J[0] + uh[0] * d, J[1] + uh[1] * d)                     # on t
                # middle leg: travel direction -uh turned 90 degrees toward wh; land on o's line
                m = (-uh[1], uh[0]) if (-uh[1] * wh[0] + uh[0] * wh[1]) > 0 else (uh[1], -uh[0])
                # solve A + m*l = J + wh*b
                det = m[0] * (-wh[1]) - m[1] * (-wh[0])
                if abs(det) < 1e-9:
                    continue
                rx, ry = J[0] - A[0], J[1] - A[1]
                l = (rx * (-wh[1]) - ry * (-wh[0])) / det
                bb = (m[0] * ry - m[1] * rx) / det
                if l < 0.1 or bb < 0.1 or bb > nw - 0.15 or l > 3 * d:
                    continue
                B = (J[0] + wh[0] * bb, J[1] + wh[1] * bb)
                if not self.inside(A, B):
                    continue
                mid = new_track(self.b, t, A, B)
                old_t_end, old_o = cp(t.GetStart() if end == "S" else t.GetEnd()), cp(o.GetStart() if e == "S" else o.GetEnd())
                (t.SetStart if end == "S" else t.SetEnd)(P(*A))
                (o.SetStart if e == "S" else o.SetEnd)(P(*B))
                if self.clean(mid) and self.clean(t) and self.clean(o) and not self.over_hole(mid) and not self.over_hole(t) and not self.over_hole(o):
                    self.b.Add(mid)
                    self.idx.add(("track", mid), None, 0.0)
                    n += 1
                else:
                    (t.SetStart if end == "S" else t.SetEnd)(old_t_end)
                    (o.SetStart if e == "S" else o.SetEnd)(old_o)
        return n

    # 4 ---------------------------------------------------------------------------------------------------------------
    @staticmethod
    def width_goal(t):
        """(base, highway) width in mm a net asks for: power 0.4, ground 0.3, signals 0.2 and 0.25 on a long run; None = leave alone (USB pair: its
        width sets the impedance)"""
        name = t.GetNetname()
        if name.startswith("USB_D"):
            return None
        if name == "GND":
            return 0.3, 0.3
        if name.startswith(("+3V3", "VBUS", "+5V")):
            return 0.4, 0.4
        return 0.2, 0.25

    def pad_cap(self, t):
        """the narrowest pad (mm) that either end of track t sits on: a track wider than its pad is a neck, not a connection"""
        cap = 9.0
        for pt in (t.GetStart(), t.GetEnd()):
            for kind, o in self.idx.near(pcbnew.BOX2I(P(pt.x / M - 0.5, pt.y / M - 0.5), pcbnew.VECTOR2I(int(1.0 * M), int(1.0 * M))), 0.0):
                if kind == "pad" and o.GetNetCode() == t.GetNetCode() and o.IsOnLayer(t.GetLayer()):
                    sh = spec_fix.shape_of((kind, o), t.GetLayer())
                    if sh is not None and sh.Collide(pt, 0):
                        sz = o.GetSize(t.GetLayer()) if hasattr(o, "GetSize") else o.GetSize()
                        cap = min(cap, min(sz.x, sz.y) / M)
        return cap

    def widen(self, step=0.05, highway_len=3.0):
        """every segment gets the widest width (up to its net's goal, see width_goal) that keeps 0.2 mm to all other copper, to every
        drilled hole and to the board edge: power and ground become real highways, signals thicken on long open runs, and a segment
        squeezed between neighbours or pads keeps what fits.  Never wider than a pad the segment ends on.  Longest segments first."""
        order = {"+": 0, "V": 0, "G": 1}
        todo = []
        for t in tracks(self.b):
            g = self.width_goal(t)
            if g and t.GetLength() > 0:
                todo.append((order.get(t.GetNetname()[0], 2), -t.GetLength(), t, g))
        todo.sort(key=lambda r: r[:2])
        n = 0
        for _, _, t, (base, hwy) in todo:
            old = t.GetWidth()
            goal = hwy if t.GetLength() / M >= highway_len else base
            goal = min(goal, self.pad_cap(t))
            w = goal
            while w * M > old + 1:
                t.SetWidth(int(round(w * M)))
                if self.inside(v2(t.GetStart()), v2(t.GetEnd())) and not self.conflicts(t, 0.2) and not self.over_hole(t):
                    n += 1
                    self.idx.add(("track", t), None, 0.0)
                    break
                t.SetWidth(old)
                w = round(w - step, 4)
        return n


def comfort(board, spec, want, rounds=4):
    s = {**spec, "house": {**spec["house"], "clearance": want}}
    fx = spec_fix.Fixer(board, s)
    before = len(fx.violations())
    for _ in range(rounds):
        if not fx.round(margin=0.01, max_shift=0.06):
            break
    return before, len(fx.violations())


PHASES = ("viaout", "overlap", "cleanup", "cleanup", "collapse", "cleanup", "weld", "rechain", "cleanup", "straighten", "cleanup", "blunt", "cleanup", "widen", "cleanup")


def run_phase(phase, src, out, want):
    spec = check_spec.load_spec()
    board = pcbnew.LoadBoard(src)
    if phase == "cleanup":
        d, m = Polisher(board, spec).cleanup()
        print("deleted %d zero-length segments, merged %d collinear joints" % (d, m))
    elif phase == "overlap":
        print("cut back %d overlapping segments" % Polisher(board, spec).overlaps())
    elif phase == "viaout":
        print("moved %d vias out of SMD pads" % Polisher(board, spec).vias_out_of_pads())
    elif phase == "collapse":
        print("collapsed %d tiny jogs" % Polisher(board, spec).collapse())
    elif phase == "weld" and os.environ.get("RC_NOWELD"):
        print("weld skipped")
    elif phase == "weld":
        print("welded %d overlapping ends" % Polisher(board, spec).weld())
    elif phase == "rechain":
        print("re-routed %d chains with fewer bends" % Polisher(board, spec).rechain())
    elif phase == "straighten":
        print("straightened %d odd-angle segments" % Polisher(board, spec).straighten())
    elif phase == "widen":
        print("widened %d segments" % Polisher(board, spec).widen())
    elif phase == "blunt":
        print("opened %d sharp bends" % Polisher(board, spec).blunt())
    else:
        b0, b1 = comfort(board, spec, want)
        print("copper closer than %.2f mm: %d -> %d" % (want, b0, b1))
    board.Save(out)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--in", dest="src", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--comfort", type=float, default=0.2)
    ap.add_argument("--phase", choices=sorted(set(PHASES)))
    a = ap.parse_args()
    if a.phase:                                     # one phase in this process
        run_phase(a.phase, a.src, a.out, a.comfort)
        return
    import shutil
    import subprocess
    import tempfile
    with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as t:       # pcbnew crashes when items are removed and the board is iterated again: one process per phase
        cur = os.path.join(t, "p0.kicad_pcb")
        shutil.copy(a.src, cur)
        for i, ph in enumerate(PHASES):
            nxt = os.path.join(t, "p%d.kicad_pcb" % (i + 1))
            r = subprocess.run([sys.executable, "-I", os.path.abspath(__file__), "--in", cur, "--out", nxt, "--phase", ph,
                                "--comfort", str(a.comfort)], capture_output=True, text=True)
            sys.stdout.write("".join(l + "\n" for l in r.stdout.splitlines() if "Debug" not in l))
            if r.returncode:
                sys.exit(r.stderr)
            cur = nxt
        shutil.copy(cur, a.out)


if __name__ == "__main__":
    main()
