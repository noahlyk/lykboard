#!/usr/bin/env python3
"""Clear part keepouts ("no trespassing", tools/check_trespass.py) by hopping the foreign track to the other outer layer.

    python3 tools/fix_trespass.py [--pcb IN] [--out OUT] [--dry-run]

For every track finding of `check_trespass.scan` (a segment of net N on layer L running between or close by the pads of a
2-pad part that N does not belong to), the stretch of the segment that comes within reach of the part's keepout is moved to
the other outer layer: two vias on the segment, one just before and one just after the keepout, and the piece between them
on the other layer.  The rest of the net is not touched, so a straight bus stays straight in plan view.

A hop is only made when it is clean, checked here with the board's own shapes:
 * each via keeps the house clearance (pcb/fab_spec.json) to every other net's copper on both outer layers, the house hole
   clearance to every drilled hole, and the keepout margin to every part keepout it does not belong to (on both layers);
 * the piece on the other layer keeps the house clearance to every other net's copper there and the keepout margin to every
   keepout there; nothing lands in a rule area;
 * the vias sit on the segment itself (not past its ends), as close to the keepout as these rules allow.
Inner planes and the outer pours are refilled afterwards (tools/finalize.py); DRC is the final judge (tools/check_all.sh).
Findings that cannot be hopped (vias, segments whose keepout stretch reaches the segment end, no clean spot) are printed
by name and left as they are."""
import argparse
import math
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import check_trespass as ct  # noqa: E402
import pcbq  # noqa: E402
from pcbq import pcbnew, M  # noqa: E402

OUTER = ("F.Cu", "B.Cu")
STEP = 0.05          # mm: via positions are tried along the segment in these steps
REACH = 3.0          # mm: furthest a via may sit from the keepout stretch


def V(x, y):
    return pcbnew.VECTOR2I(int(round(x * M)), int(round(y * M)))


class Board:
    def __init__(self, b, h):
        self.b, self.h = b, h
        self.clr, self.hclr = h["clearance"], h["hole_clearance"]
        self.margin = h["part_keepout_margin"]
        ref = next(t for t in b.GetTracks() if t.GetClass() == "PCB_VIA")
        self.via_d = ref.GetWidth(pcbnew.F_Cu) / M
        self.via_drill = ref.GetDrill() / M
        self.rules = [z for z in b.Zones() if z.GetIsRuleArea()]
        self.reload()

    def reload(self):
        b = self.b
        self.kos = ct.keepouts(b, self.h)
        self.items = {l: [] for l in OUTER}          # (net, shape, bbox) of every copper item on the layer, pads included
        self.holes = []                               # (x, y, r) drilled holes
        for f in b.GetFootprints():
            for p in f.Pads():
                for l in OUTER:
                    lid = b.GetLayerID(l)
                    if p.IsOnLayer(lid):
                        self.items[l].append((p.GetNetname(), p.GetEffectiveShape(lid), p.GetBoundingBox()))
                d = p.GetDrillSize()
                if d.x > 0:
                    self.holes.append((p.GetPosition().x / M, p.GetPosition().y / M, max(d.x, d.y) / M / 2))
        for t in b.GetTracks():
            if t.GetClass() == "PCB_VIA":
                for l in OUTER:
                    lid = b.GetLayerID(l)
                    self.items[l].append((t.GetNetname(), t.GetEffectiveShape(lid), t.GetBoundingBox()))
                self.holes.append((t.GetPosition().x / M, t.GetPosition().y / M, t.GetDrill() / M / 2))
            elif t.GetClass() == "PCB_TRACK" and t.GetLayerName() in OUTER:
                self.items[t.GetLayerName()].append((t.GetNetname(), t.GetEffectiveShape(t.GetLayer()), t.GetBoundingBox()))

    # ---- clean-ness tests ----------------------------------------------------------------------------------------------
    def _copper_free(self, layer, net, a, c, half):
        """capsule a-c of half width `half` keeps the house clearance to every other net's copper on `layer`"""
        seg = pcbnew.SEG(V(*a), V(*c))
        reach = (half + self.clr + 0.01) * M
        x0, x1 = min(a[0], c[0]) * M - reach, max(a[0], c[0]) * M + reach
        y0, y1 = min(a[1], c[1]) * M - reach, max(a[1], c[1]) * M + reach
        for n, sh, bb in self.items[layer]:
            if n == net and n:
                continue
            if bb.GetRight() < x0 or bb.GetLeft() > x1 or bb.GetBottom() < y0 or bb.GetTop() > y1:
                continue
            if sh.Collide(seg, int((half + self.clr) * M)):
                return False
        return True

    def _keepouts_free(self, layer, net, a, c, half):
        for ko in self.kos:
            if ko["layer"] != layer or net in ko["nets"]:
                continue
            if ct.seg_hull_dist(a, c, ko["hull"]) - half < self.margin + 0.01:
                return False
        return True

    def _rules_free(self, layer, a, c):
        lid = self.b.GetLayerID(layer)
        for z in self.rules:
            if not z.IsOnLayer(lid):
                continue
            n = max(2, int(math.hypot(c[0] - a[0], c[1] - a[1]) / 0.1))
            for i in range(n + 1):
                p = V(a[0] + (c[0] - a[0]) * i / n, a[1] + (c[1] - a[1]) * i / n)
                if z.Outline().Contains(p):
                    return False
        return True

    def via_ok(self, net, p):
        r = self.via_d / 2
        for l in OUTER:
            if not (self._copper_free(l, net, p, p, r) and self._keepouts_free(l, net, p, p, r) and self._rules_free(l, p, p)):
                return False
        rd = self.via_drill / 2
        for x, y, hr in self.holes:
            if math.hypot(x - p[0], y - p[1]) - hr - rd < self.hclr + 0.01 and math.hypot(x - p[0], y - p[1]) > 1e-3:
                if math.hypot(x - p[0], y - p[1]) - hr - r < self.hclr + 0.01:
                    return False
        return True

    def run_ok(self, layer, net, a, c, half):
        return self._copper_free(layer, net, a, c, half) and self._keepouts_free(layer, net, a, c, half) and self._rules_free(layer, a, c)


def _pt(v):
    return (v.x / M, v.y / M)


def chain(B, t):
    """the run of same-net, same-layer segments through t, joined end to end with nothing else at the joints
    (no via, no pad, no third segment): [(segment, reversed)] in path order, and the path's points"""
    b, layer, net = B.b, t.GetLayer(), t.GetNetname()
    segs = [s for s in b.GetTracks() if s.GetClass() == "PCB_TRACK" and s.GetLayer() == layer and s.GetNetname() == net]
    key = lambda p: (round(p[0], 4), round(p[1], 4))  # noqa: E731
    ends = {}
    for s in segs:
        for p in (_pt(s.GetStart()), _pt(s.GetEnd())):
            ends.setdefault(key(p), []).append(s)
    stops = set()
    for v in b.GetTracks():
        if v.GetClass() == "PCB_VIA" and v.GetNetname() == net:
            stops.add(key(_pt(v.GetPosition())))
    for f in b.GetFootprints():
        for p in f.Pads():
            if p.GetNetname() == net and p.IsOnLayer(layer):
                for k in list(ends):
                    if p.GetEffectiveShape(layer).Collide(V(*k), 0):
                        stops.add(k)

    def walk(s, p):                                    # from segment s out through its end p
        out = []
        while True:
            k = key(p)
            nxt = [x for x in ends.get(k, []) if x.m_Uuid.AsString() != s.m_Uuid.AsString()]
            if k in stops or len(nxt) != 1:
                return out
            s = nxt[0]
            rev = key(_pt(s.GetEnd())) == k
            out.append((s, rev))
            p = _pt(s.GetStart()) if rev else _pt(s.GetEnd())
    back = walk(t, _pt(t.GetStart()))
    fwd = walk(t, _pt(t.GetEnd()))
    path = [(s, not r) for s, r in reversed(back)] + [(t, False)] + fwd
    pts = []
    for s, r in path:
        a, c = (_pt(s.GetEnd()), _pt(s.GetStart())) if r else (_pt(s.GetStart()), _pt(s.GetEnd()))
        if not pts:
            pts.append(a)
        pts.append(c)
    return path, pts


def at(pts, cum, s):
    for i in range(len(pts) - 1):
        if s <= cum[i + 1] + 1e-9:
            l = cum[i + 1] - cum[i]
            f = 0 if l == 0 else (s - cum[i]) / l
            return (pts[i][0] + (pts[i + 1][0] - pts[i][0]) * f, pts[i][1] + (pts[i + 1][1] - pts[i][1]) * f)
    return pts[-1]


def sub(pts, cum, sa, sb):
    """polyline points of the path between arc lengths sa and sb"""
    out = [at(pts, cum, sa)]
    out += [pts[i] for i in range(1, len(pts) - 1) if sa < cum[i] < sb]
    out.append(at(pts, cum, sb))
    return out


def hop(B, t, ko):
    """move the stretch of t's segment chain near ko to the other outer layer; returns a description or raises ValueError"""
    net, layer = t.GetNetname(), t.GetLayerName()
    other = OUTER[1 - OUTER.index(layer)]
    r, hw = B.via_d / 2, t.GetWidth() / M / 2
    path, pts = chain(B, t)
    cum = [0.0]
    for i in range(len(pts) - 1):
        cum.append(cum[-1] + math.hypot(pts[i + 1][0] - pts[i][0], pts[i + 1][1] - pts[i][1]))
    L = cum[-1]
    reach = B.margin + r + 0.02
    n = max(1, int(L / 0.01))
    hit = [i * L / n for i in range(n + 1) if ct.seg_hull_dist(at(pts, cum, i * L / n), at(pts, cum, i * L / n), ko["hull"]) - hw < reach]
    if not hit:
        raise ValueError("no stretch")
    s0, s1 = hit[0], hit[-1]
    lo = [s0 - k * STEP for k in range(int(REACH / STEP) + 1) if s0 - k * STEP >= r]
    hi = [s1 + k * STEP for k in range(int(REACH / STEP) + 1) if s1 + k * STEP <= L - r]
    if not lo or not hi:
        raise ValueError("keepout stretch reaches the end of the track run (a pad or via): needs a re-route, not a hop")
    lo = [s for s in lo if B.via_ok(net, at(pts, cum, s))]
    hi = [s for s in hi if B.via_ok(net, at(pts, cum, s))]
    for sa, sb in sorted(((x, y) for x in lo for y in hi), key=lambda xy: xy[1] - xy[0]):
        run = sub(pts, cum, sa, sb)
        if all(B.run_ok(other, net, run[k], run[k + 1], hw) for k in range(len(run) - 1)):
            apply(B, path, pts, cum, sa, sb, other)
            p, q = run[0], run[-1]
            return "%s %s %s: hop to %s from (%.2f, %.2f) to (%.2f, %.2f), %.2f mm" % (
                net, ko["ref"], layer, other, p[0], p[1], q[0], q[1], sb - sa)
    raise ValueError("no clean via pair / free run on %s (%d / %d via spots clean)" % (other, len(lo), len(hi)))


def apply(B, path, pts, cum, sa, sb, other):
    b = B.b
    oid = b.GetLayerID(other)

    def add(u, v_, lid, like):
        n = pcbnew.PCB_TRACK(b)
        n.SetLayer(lid)
        n.SetNetCode(like.GetNetCode())
        n.SetWidth(like.GetWidth())
        n.SetStart(V(*u))
        n.SetEnd(V(*v_))
        b.Add(n)
    for i, (s, rev) in enumerate(path):
        c0, c1 = cum[i], cum[i + 1]
        a, c = pts[i], pts[i + 1]
        cuts = [x for x in (sa, sb) if c0 + 1e-6 < x < c1 - 1e-6]
        mid = lambda x0, x1: sa - 1e-6 <= (x0 + x1) / 2 <= sb + 1e-6  # noqa: E731
        if not cuts:
            if mid(c0, c1):
                s.SetLayer(oid)
            continue
        bounds = [c0] + cuts + [c1]
        pieces = [(at(pts, cum, bounds[k]), at(pts, cum, bounds[k + 1]), mid(bounds[k], bounds[k + 1])) for k in range(len(bounds) - 1)]
        lid = s.GetLayer()
        u, v_, on = pieces[0]
        s.SetStart(V(*u))
        s.SetEnd(V(*v_))
        if on:
            s.SetLayer(oid)
        for u, v_, on in pieces[1:]:
            add(u, v_, oid if on else lid, s)
    for x in (sa, sb):
        v = pcbnew.PCB_VIA(b)
        v.SetPosition(V(*at(pts, cum, x)))
        v.SetNetCode(path[0][0].GetNetCode())
        v.SetWidth(int(round(B.via_d * M)))
        v.SetDrill(int(round(B.via_drill * M)))
        v.SetLayerPair(pcbnew.F_Cu, pcbnew.B_Cu)
        b.Add(v)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=os.path.join(HERE, "..", "kicad", "steno.kicad_pcb"))
    ap.add_argument("--out")
    ap.add_argument("--dry-run", action="store_true")
    a = ap.parse_args()
    out = a.out or a.pcb
    b = pcbnew.LoadBoard(a.pcb)
    h = ct.house()
    B = Board(b, h)
    done, failed, tried = [], [], set()
    while True:
        B.reload()
        todo = None
        for ko, item, kind, zone, gap, xy in ct.scan(b, h, B.kos):
            key = (ko["ref"], ko["layer"], item.GetNetname(), kind, round(xy[0], 1), round(xy[1], 1))
            if key in tried:
                continue
            todo = (ko, item, kind, key)
            break
        if todo is None:
            break
        ko, item, kind, key = todo
        tried.add(key)
        if kind != "track":
            failed.append("%s via on %s (%s): vias are not hopped" % (item.GetNetname(), ko["ref"], ko["layer"]))
            continue
        try:
            done.append(hop(B, item, ko))
        except ValueError as e:
            failed.append("%s track on %s (%s) at (%.2f, %.2f): %s" % (item.GetNetname(), ko["ref"], ko["layer"], key[4], key[5], e))
    for d in done:
        print("fixed  ", d)
    for f in failed:
        print("LEFT   ", f)
    print("fix_trespass: %d hops, %d left" % (len(done), len(failed)))
    if done and not a.dry_run:
        tmp = out + ".hop.kicad_pcb"
        b.Save(tmp)
        r = subprocess.run([sys.executable, os.path.join(HERE, "finalize.py"), "--in", tmp, "--out", out])
        os.remove(tmp)
        for ext in (".kicad_pro", ".kicad_prl", ".kicad_dru"):
            p = tmp[: -len(".kicad_pcb")] + ext
            if os.path.exists(p):
                os.remove(p)
        sys.exit(r.returncode)


if __name__ == "__main__":
    main()
