#!/usr/bin/env python3
"""Take out the acid traps and stacked segments check_mfg.py reports, without changing what is connected.

    python3 tools/detrap.py IN.kicad_pcb OUT.kicad_pcb

A wedge under 90 degrees: one of its two segments is bent into a square corner (first leg perpendicular to the other
segment, second leg parallel to it), keeping both ends, so the angles stay 0 / 45 / 90.  Stacked segments (the same
direction out of one point): the longer is split at the shorter's far end and the shorter goes.  A change is made only
when the new pieces keep the clearance of everything of other nets, the holes, the cut-outs and the board edge."""
import math
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import check_mfg  # noqa: E402
import pcbq  # noqa: E402
from pcbq import pcbnew, M  # noqa: E402


def main(src, dst):
    b = pcbnew.LoadBoard(src)
    ol = pcbnew.SHAPE_POLY_SET()
    b.GetBoardPolygonOutlines(ol, True)
    edges = [ol.COutline(0)] + [ol.CHole(0, i) for i in range(ol.HoleCount(0))]
    pads = [p for f in b.GetFootprints() for p in f.Pads()]

    def clear(a, c, t):
        sh = pcbnew.SHAPE_SEGMENT(a, c, t.GetWidth())
        layer, code, name = t.GetLayer(), t.GetNetCode(), t.GetNetname()
        bb = sh.BBox()
        bb.Inflate(int(1.0 * M))
        for o in pads:
            if o.GetNetCode() == code and code or not bb.Intersects(o.GetBoundingBox()):
                continue
            gap = 0.2 if "+3V3A" in (name, o.GetNetname()) else 0.15
            if o.IsOnLayer(layer) and o.GetEffectiveShape(layer).Collide(sh, int(gap * M)):
                return False
            if o.HasHole() and o.GetEffectiveHoleShape().Collide(sh, int(0.25 * M)):
                return False
        for o in b.GetTracks():
            if o.GetNetCode() == code or not bb.Intersects(o.GetBoundingBox()):
                continue
            if o.Type() != pcbnew.PCB_VIA_T and o.GetLayer() != layer:
                continue
            gap = 0.2 if "+3V3A" in (name, o.GetNetname()) else 0.15
            if o.GetEffectiveShape().Collide(sh, int(gap * M)):
                return False
        need = int(0.3 * M + t.GetWidth() / 2)
        for p in (a, c, pcbnew.VECTOR2I((a.x + c.x) // 2, (a.y + c.y) // 2)):
            if any(e.SquaredDistance(p, True) < need ** 2 for e in edges):
                return False
        return True

    def piece(like, a, c):
        u = pcbnew.PCB_TRACK(b)
        u.SetStart(a); u.SetEnd(c); u.SetLayer(like.GetLayer()); u.SetWidth(like.GetWidth()); u.SetNetCode(like.GetNetCode())
        u.SetLocked(like.IsLocked())
        b.Add(u)

    def same(p, q):
        return abs(p.x - q.x) <= 4000 and abs(p.y - q.y) <= 4000

    def other(t, p):
        return t.GetEnd() if same(t.GetStart(), p) else t.GetStart()

    def holds_other(t):
        """True when copper of the net joins track t along its length (a bend would leave it behind)"""
        S, E = t.GetStart(), t.GetEnd()
        w = t.GetWidth()
        for o in list(b.GetTracks()):
            if o.GetNetCode() != t.GetNetCode() or o.m_Uuid.AsString() == t.m_Uuid.AsString():
                continue
            pts = [o.GetPosition()] if o.Type() == pcbnew.PCB_VIA_T else [o.GetStart(), o.GetEnd()]
            if o.Type() != pcbnew.PCB_VIA_T and o.GetLayer() != t.GetLayer():
                continue
            if any(t.GetEffectiveShape().Collide(q, 0) and (q - S).EuclideanNorm() > w and (q - E).EuclideanNorm() > w for q in pts):
                return True
        return any(p.GetNetCode() == t.GetNetCode() and p.IsOnLayer(t.GetLayer()) and p.GetEffectiveShape(t.GetLayer()).Collide(
            t.GetEffectiveShape(), 0) and not p.HitTest(S) and not p.HitTest(E) for p in pads)

    # odd angles (the grid router's snapped ends): the same two end points, one straight and one 45 degree leg
    odd = squared = 0
    for t in [t for t in b.GetTracks() if t.Type() == pcbnew.PCB_TRACE_T and (os.environ.get("DETRAP_USB") or not t.GetNetname().startswith("USB_D"))]:
        S, E = t.GetStart(), t.GetEnd()
        dx, dy = E.x - S.x, E.y - S.y
        a_ = abs(math.degrees(math.atan2(dy, dx))) % 90
        if t.GetLength() == 0 or abs(a_ - 45) < 0.5 or a_ < 0.5 or a_ > 89.5:
            continue
        odd += 1
        if holds_other(t):
            continue
        d = min(abs(dx), abs(dy))
        diag = (int(math.copysign(d, dx)), int(math.copysign(d, dy)))
        for X in (pcbnew.VECTOR2I(S.x + diag[0], S.y + diag[1]), pcbnew.VECTOR2I(E.x - diag[0], E.y - diag[1])):
            if clear(S, X, t) and clear(X, E, t):
                piece(t, X, E)
                t.SetEnd(X)
                squared += 1
                break
    print("detrap: %d of %d odd-angle segments squared" % (squared, odd), flush=True)

    done = failed = 0
    skip = set()
    work = []
    rounds = 0
    while rounds < 5:
        if not work:
            work = [j for j in check_mfg.junction_angles(b) if j[4] < 89.5 and (j[0], j[1], j[2], j[3]) not in skip
                    and not j[0].startswith("USB_D")]
            rounds += 1
            if not work:
                break
        net, layer, x, y, ang, kind = work.pop()
        key = (net, layer, x, y)
        J = pcbnew.VECTOR2I(int(round(x * M)), int(round(y * M)))
        ts = [t for t in b.GetTracks() if t.Type() == pcbnew.PCB_TRACE_T and t.GetNetname() == net
              and b.GetLayerName(t.GetLayer()) == layer and t.GetLength() > 0]
        at = [t for t in ts if same(t.GetStart(), J) or same(t.GetEnd(), J)]
        sides = [t for t in ts if t not in at and t.GetEffectiveShape().Collide(J, 4000)]
        pairs = [(s, l) for s in at for l in at + sides if s.m_Uuid.AsString() != l.m_Uuid.AsString()]
        fixed = False
        for s, l in sorted(pairs, key=lambda p: p[0].GetLength()):
            Js = s.GetStart() if same(s.GetStart(), J) else s.GetEnd()
            P = other(s, J)
            if l in at:
                Q = other(l, J)
                dx, dy = Q.x - Js.x, Q.y - Js.y
            else:
                dx, dy = l.GetEnd().x - l.GetStart().x, l.GetEnd().y - l.GetStart().y
            n = math.hypot(dx, dy)
            dx, dy = dx / n, dy / n
            u = (P.x - Js.x) * dx + (P.y - Js.y) * dy
            if l not in at and u < 0:
                dx, dy, u = -dx, -dy, -u
            # copper joining s along its length would be left behind by the bend
            mid = [q for o in b.GetTracks() if o.GetNetCode() == s.GetNetCode() and o.m_Uuid.AsString() != s.m_Uuid.AsString()
                   and (o.Type() == pcbnew.PCB_VIA_T or o.GetLayer() == s.GetLayer())
                   for q in ([o.GetPosition()] if o.Type() == pcbnew.PCB_VIA_T else [o.GetStart(), o.GetEnd()])
                   if s.GetEffectiveShape().Collide(q, 0) and (q - Js).EuclideanNorm() > s.GetWidth() and (q - P).EuclideanNorm() > s.GetWidth()]
            if mid:
                continue
            if u <= 1000:
                continue                                        # not a wedge between these two
            vx, vy = P.x - Js.x - u * dx, P.y - Js.y - u * dy
            if math.hypot(vx, vy) < 1000:                       # stacked: same direction out of J
                if l in at and s.GetLength() <= l.GetLength():
                    piece(l, P, other(l, J))
                    l.SetStart(Js); l.SetEnd(P)
                    b.RemoveNative(s)
                    fixed = True
                    break
                continue
            X = pcbnew.VECTOR2I(int(round(Js.x + vx)), int(round(Js.y + vy)))
            if clear(Js, X, s) and clear(X, P, s):
                piece(s, Js, X)
                s.SetStart(X); s.SetEnd(P)
                fixed = True
                break
        if fixed:
            done += 1
        else:
            failed += 1
            skip.add(key)
            print("  not fixed: %s %s (%.3f, %.3f) %.0f deg (%s)" % (net, layer, x, y, ang, kind))
    b.Save(dst)
    print("detrap: %d fixed, %d left" % (done, failed), flush=True)


main(sys.argv[1], sys.argv[2])
os._exit(0)
