#!/usr/bin/env python3
"""Remove via hops that are not needed: a signal that drops to the other outer layer and comes straight back.

    python3 tools/unhop.py [--pcb kicad/steno.kicad_pcb] [--dry-run] [--max-len 15]     then finalize.py --fill, make check

A hop = two vias of one net joined on one layer by a plain chain (no branch, pad or third via on it).  It is removed when a
0 / 45 / 90 degree path between the two via spots on the other layer is clean: 0.2 mm (0.3 or 0.25 where it fits) to every foreign
SMD pad (it may pass between the pads of a passive: mask-covered, check_trespass.py), the house clearance to tracks and vias,
the house hole clearance to holes, and not between the pads of a part with 4 or more pads.  Left alone: plane nets (GND,
+3V3A: their vias are the connection), the USB pair, the QSPI bus and the crystals.  Removes the hops fix_trespass.py added
and the router's own."""
import argparse
import collections
import math
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import check_trespass as ct  # noqa: E402
import pcbq  # noqa: E402
from pcbq import pcbnew, M  # noqa: E402

SKIP = re.compile(r"^(GND|\+3V3A|USB_D|QSPI_|HSE|BRAIN_X|BRAIN_USB|USB_REXT|VCAP|VDD12)")
OUTER = ("F.Cu", "B.Cu")
PAD_TIERS = (0.3, 0.25, 0.2)       # mm to a foreign pad: the most that fits


def V(p):
    return pcbnew.VECTOR2I(int(round(p[0] * M)), int(round(p[1] * M)))


def xy(v):
    return (round(v.x / M, 4), round(v.y / M, 4))


def other(layer):
    return "B.Cu" if layer == "F.Cu" else "F.Cu"


class Board:
    def __init__(self, b):
        self.b = b
        h = ct.house()
        self.clr, self.hclr = h["clearance"], h["hole_clearance"]
        self.gone = set()
        self.pads, self.holes, self.bodies = [], [], []
        for f in b.GetFootprints():
            smd = []
            for p in f.Pads():
                for l in OUTER:
                    lid = b.GetLayerID(l)
                    if p.IsOnLayer(lid):
                        bb = p.GetBoundingBox()
                        self.pads.append((l, p.GetNetname(), p.GetEffectiveShape(lid), bb, p))
                        smd.append((l, xy(p.GetPosition())))
                if p.HasHole():
                    self.holes.append(p)
            for l in OUTER:
                pts = [q for p in f.Pads() if p.IsOnLayer(b.GetLayerID(l)) and not p.HasHole() for q in ct._pad_points(p, b.GetLayerID(l))]
                if len([p for p in f.Pads() if p.IsOnLayer(b.GetLayerID(l))]) >= 4 and pts:
                    self.bodies.append((l, f.GetReference(), ct.hull(pts), {p.GetNetname() for p in f.Pads()}))
        self.tracks = [t for t in b.GetTracks()]
        self.added = []

    def live(self):
        return [t for t in self.tracks if t.m_Uuid.AsString() not in self.gone] + self.added

    def near(self, layer, a, c, reach=2.5):
        """the items a path between a and c could meet: (pads, holes, tracks and vias, bodies)"""
        x0, x1 = (min(a[0], c[0]) - reach) * M, (max(a[0], c[0]) + reach) * M
        y0, y1 = (min(a[1], c[1]) - reach) * M, (max(a[1], c[1]) + reach) * M

        def hit(bb):
            return not (bb.GetRight() < x0 or bb.GetLeft() > x1 or bb.GetBottom() < y0 or bb.GetTop() > y1)
        return ([q for q in self.pads if q[0] == layer and hit(q[3])], [p for p in self.holes if hit(p.GetBoundingBox())],
                [t for t in self.live() if hit(t.GetBoundingBox())], [q for q in self.bodies if q[0] == layer])

    def clean(self, local, layer, net, a, c, w, pad_clr):
        pads, holes, items, bodies = local
        seg = pcbnew.SHAPE_SEGMENT(V(a), V(c), int(w * M))
        lid = self.b.GetLayerID(layer)
        for l, n, shape, bb, p in pads:
            if (n != net or not net) and shape.Collide(seg, int((pad_clr - 0.001) * M)):
                return False
        for p in holes:
            if p.GetNetname() != net and p.GetEffectiveHoleShape().Collide(seg, int(self.hclr * M)):
                return False
        for t in items:
            if t.GetNetname() == net:
                continue
            if t.GetClass() == "PCB_VIA":
                if t.GetEffectiveShape(lid).Collide(seg, int(self.clr * M)):
                    return False
                if ct.seg_hull_dist(a, c, [xy(t.GetPosition())]) < t.GetDrill() / M / 2 + w / 2 + self.hclr - 1e-4:
                    return False
            elif t.GetLayer() == lid and t.GetEffectiveShape(lid).Collide(seg, int(self.clr * M)):
                return False
        for l, ref, poly, nets in bodies:
            if net not in nets and ct.seg_hull_dist(a, c, poly) < w / 2:
                return False
        return True


def paths(a, c):
    """0 / 45 / 90 degree polylines from a to c, simplest first"""
    dx, dy = c[0] - a[0], c[1] - a[1]
    d = min(abs(dx), abs(dy))
    if d < 1e-3 or abs(abs(dx) - abs(dy)) < 1e-3:
        yield [a, c]
        if d < 1e-3:
            return
    sx, sy = math.copysign(1, dx), math.copysign(1, dy)
    rx, ry = dx - sx * d, dy - sy * d                       # the straight remainder
    for f in (0.0, 1.0, 0.5, 0.25, 0.75, 0.1, 0.9):          # where along the straight part the diagonal sits
        p = (a[0] + rx * f, a[1] + ry * f)
        q = (p[0] + sx * d, p[1] + sy * d)
        pts = [a]
        for pt in (p, q, c):
            if math.dist(pts[-1], pt) > 1e-3:
                pts.append((round(pt[0], 4), round(pt[1], 4)))
        yield pts


def lanes(a, c):
    """a -> 45 degrees onto a lane parallel to the main direction -> straight -> 45 degrees to c (to pass mid-gap between pads)"""
    k = 1 if abs(c[1] - a[1]) >= abs(c[0] - a[0]) else 0                   # main axis
    o = 1 - k
    sign = math.copysign(1, c[k] - a[k])
    for off in sorted((0.025 * i for i in range(-48, 49)), key=abs):
        lane = a[o] + off
        d1, d2 = abs(lane - a[o]), abs(lane - c[o])
        if d1 + d2 > abs(c[k] - a[k]) + 1e-6:
            continue
        spare = abs(c[k] - a[k]) - d1 - d2
        for lead, trail in ((0.0, 0.0), (0.0, 1.0), (1.0, 0.0), (0.0, 0.5), (0.5, 0.0), (0.5, 0.5), (0.25, 0.25)):   # straight run
            m1 = a[k] + sign * spare * lead                                 # before the first and after the second diagonal
            m2 = c[k] - sign * spare * trail
            pt = lambda kv, ov: (round(kv, 4), round(ov, 4)) if k == 0 else (round(ov, 4), round(kv, 4))
            pts = [a]
            for q in (pt(m1, a[o]), pt(m1 + sign * d1, lane), pt(m2 - sign * d2, lane), pt(m2, c[o]), c):
                if math.dist(pts[-1], q) > 1e-3:
                    pts.append(q)
            yield pts


def find_hop(bd, v, max_len):
    """-> (other via, chain, home layer) for a hop that starts at via v, or None"""
    net = v.GetNetname()
    items = [t for t in bd.live() if t.GetNetname() == net]
    vias = {xy(t.GetPosition()): t for t in items if t.GetClass() == "PCB_VIA"}
    ends = collections.defaultdict(list)
    for t in items:
        if t.GetClass() != "PCB_VIA":
            for p in (t.GetStart(), t.GetEnd()):
                ends[(t.GetLayerName(), xy(p))].append(t)
    pads = [(l, shape) for l, n, shape, bb, p in bd.pads if n == net]

    def on_pad(layer, p):
        return any(l == layer and s.Collide(V(p), 0) for l, s in pads)

    p0 = xy(v.GetPosition())
    for hop in OUTER:
        home = other(hop)
        if len(ends[(hop, p0)]) != 1 or not ends[(home, p0)] or on_pad(hop, p0) or on_pad(home, p0):
            continue
        t, p, chain, length = ends[(hop, p0)][0], p0, [], 0.0
        while True:
            a, c = xy(t.GetStart()), xy(t.GetEnd())
            q = c if math.dist(a, p) < 1e-3 else a
            chain.append(t)
            length += math.dist(a, c)
            if length > max_len or on_pad(hop, q):
                break
            if q in vias:
                w = vias[q]
                if len(ends[(hop, q)]) == 1 and ends[(home, q)] and not on_pad(home, q) and q != p0:
                    return w, chain, home
                break
            nxt = [s for s in ends[(hop, q)] if s.m_Uuid.AsString() != t.m_Uuid.AsString()]
            if len(nxt) != 1:
                break
            t, p = nxt[0], q
    return None


def run(b, max_len):
    bd = Board(b)
    done = []
    for v in [t for t in bd.tracks if t.GetClass() == "PCB_VIA"]:
        if v.m_Uuid.AsString() in bd.gone or SKIP.match(v.GetNetname()):
            continue
        hop = find_hop(bd, v, max_len)
        if not hop:
            continue
        w, chain, home = hop
        net = v.GetNetname()
        width = min(t.GetWidth() for t in chain) / M
        a, c = xy(v.GetPosition()), xy(w.GetPosition())
        got = None
        cand = list(paths(a, c)) + list(lanes(a, c))
        local = bd.near(home, a, c)
        seen = {}                                  # (segment, clearance) -> clean: the candidates share segments

        def ok(p, q, pad_clr):
            k = (p, q, pad_clr)
            if k not in seen:
                seen[k] = bd.clean(local, home, net, p, q, width, pad_clr)
            return seen[k]
        def arms(spot):
            out = []
            for t in bd.live():
                if t.GetClass() != "PCB_VIA" and t.GetNetname() == net and t.GetLayerName() == home:
                    for p, q in ((t.GetStart(), t.GetEnd()), (t.GetEnd(), t.GetStart())):
                        if math.dist(xy(p), spot) < 1e-3:
                            out.append((xy(q)[0] - spot[0], xy(q)[1] - spot[1]))
            return out
        arms_a, arms_c = arms(a), arms(c)

        def smooth(arm, spot, nxt):
            """no sharp bend at the joint (straight on, 90 or 135 degrees; never back along the old segment)"""
            v = (nxt[0] - spot[0], nxt[1] - spot[1])
            cos = (arm[0] * v[0] + arm[1] * v[1]) / (math.hypot(*arm) * math.hypot(*v))
            return cos <= 0.01
        cand = [pts for pts in cand if (all(smooth(u, a, pts[1]) for u in arms_a) and all(smooth(u, c, pts[-2]) for u in arms_c)
                and (len(pts) == 2 or all(math.dist(p, q) >= 0.2 for p, q in zip(pts, pts[1:]))))]
        for pad_clr in PAD_TIERS:
            for pts in cand:
                if all(ok(p, q, pad_clr) for p, q in zip(pts, pts[1:])):
                    got = pts
                    break
            if got:
                break
        if not got:
            continue
        for p, q in zip(got, got[1:]):
            t = pcbnew.PCB_TRACK(b)
            t.SetStart(V(p)); t.SetEnd(V(q)); t.SetWidth(int(round(width * M))); t.SetLayer(b.GetLayerID(home))
            t.SetNetCode(v.GetNetCode()); t.SetLocked(v.IsLocked())
            b.Add(t)
            bd.added.append(t)
        for t in chain + [v, w]:
            bd.gone.add(t.m_Uuid.AsString())
        done.append((net, a, c, home))
    for t in [t for t in bd.tracks if t.m_Uuid.AsString() in bd.gone]:
        b.Remove(t)
    return done


HAND = re.compile(r"_(0402|0603|0805)_|SOT-23")
WANT = 0.5               # mm preferred from a via ring to a foreign pad that is soldered by hand


def slide(b):
    """slide a via along its own straight line (one segment on each side, opposite directions, both layers) away from a foreign
    hand-soldered pad; -> (moved, vias still closer than WANT)"""
    bd = Board(b)
    hand = [(p, hull) for f in b.GetFootprints() if HAND.search(str(f.GetFPID().GetLibItemName())) for p in f.Pads()
            for hull in [ct.hull(ct._pad_points(p, b.GetLayerID("B.Cu")))]]

    def gap(pt, net, r):
        near = [ct.seg_hull_dist(pt, pt, h) - r for p, h in hand if p.GetNetname() != net
                and abs(p.GetPosition().x / M - pt[0]) < 3 and abs(p.GetPosition().y / M - pt[1]) < 3]
        return min(near, default=9.0)
    smd = [ct.hull(ct._pad_points(p, b.GetLayerID("B.Cu"))) for f in b.GetFootprints() for p in f.Pads()
           if not p.HasHole() and p.IsOnLayer(pcbnew.B_Cu)]
    centre = [(sum(q[0] for q in h) / len(h), sum(q[1] for q in h) / len(h)) for h in smd]

    def floor(pt, r):
        """the ring keeps the 0.15 mm mask dam to EVERY SMD pad (check_via_pad.py)"""
        return all(ct.seg_hull_dist(pt, pt, h) - r >= 0.151 for h, c in zip(smd, centre) if abs(c[0] - pt[0]) < 5 and abs(c[1] - pt[1]) < 5)
    moved, close = [], 0
    segs = collections.defaultdict(list)
    for t in bd.tracks:
        if t.GetClass() != "PCB_VIA":
            for q in (t.GetStart(), t.GetEnd()):
                segs[xy(q)].append(t)
    for v in [t for t in bd.tracks if t.GetClass() == "PCB_VIA"]:
        net, p, r = v.GetNetname(), xy(v.GetPosition()), v.GetWidth(pcbnew.F_Cu) / M / 2
        g = gap(p, net, r)
        if g >= WANT:
            continue
        close += 1
        here = segs.get(p, [])
        if SKIP.match(net) or len(here) != 2 or {t.GetLayerName() for t in here} != {"F.Cu", "B.Cu"}:
            continue
        far = [xy(t.GetEnd()) if math.dist(xy(t.GetStart()), p) < 1e-3 else xy(t.GetStart()) for t in here]
        u, w = [(f[0] - p[0], f[1] - p[1]) for f in far]
        lu, lw = math.hypot(*u), math.hypot(*w)
        if min(lu, lw) < 0.3 or (u[0] * w[0] + u[1] * w[1]) / (lu * lw) > -0.999:
            continue
        best = None
        for i, (d, ld) in enumerate(((u, lu), (w, lw))):          # toward the far end of segment i: the other one grows
            grow = here[1 - i]
            for k in range(1, 21):
                dist = 0.05 * k
                if dist > ld - 0.2:
                    break
                q = (round(p[0] + d[0] / ld * dist, 4), round(p[1] + d[1] / ld * dist, 4))
                ng = gap(q, net, r)
                if ng <= max(g + 0.1, best[0] if best else 0) or not floor(q, r):
                    continue
                lay, other_lay = grow.GetLayerName(), here[i].GetLayerName()
                local = bd.near(lay, p, q)
                if not bd.clean(local, lay, net, p, q, grow.GetWidth() / M, 0.2):
                    continue
                if not all(bd.clean(bd.near(l, q, q), l, net, q, (q[0] + 1e-3, q[1]), 2 * r, 0.2) for l in OUTER):
                    continue
                best = (ng, q, i)
        if not best:
            continue
        ng, q, i = best
        for t, end in ((here[0], far[0]), (here[1], far[1])):
            (t.SetStart if math.dist(xy(t.GetStart()), p) < 1e-3 else t.SetEnd)(V(q))
        v.SetPosition(V(q))
        segs[q] = here
        moved.append((net, p, q, g, ng))
        close -= ng >= WANT
    return moved, close


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=pcbq.DEFAULT_PCB)
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--slide", action="store_true", help="only slide vias away from foreign hand-soldered pads")
    ap.add_argument("--max-len", type=float, default=15.0)
    a = ap.parse_args()
    b = pcbq.load(a.pcb)
    if a.slide:
        moved, close = slide(b)
        for net, p, q, g, ng in moved:
            print("slide %-14s (%.2f, %.2f) -> (%.2f, %.2f): %.2f -> %.2f mm" % (net, p[0], p[1], q[0], q[1], g, ng))
        print("slide: %d vias moved away, %d still under %.1f mm from a foreign hand-soldered pad" % (len(moved), close, WANT))
        if not a.dry_run:
            b.Save(a.pcb)
        return
    done = run(b, a.max_len)
    for net, p, q, layer in done:
        print("unhop %-14s (%.2f, %.2f) - (%.2f, %.2f) stays on %s" % (net, p[0], p[1], q[0], q[1], layer))
    print("unhop: %d hops removed (%d vias)" % (len(done), 2 * len(done)))
    if not a.dry_run:
        b.Save(a.pcb)


if __name__ == "__main__":
    main()
