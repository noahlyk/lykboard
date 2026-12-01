#!/usr/bin/env python3
"""Nudge routed copper to meet `pcb/fab_spec.json` without changing the topology (no new vias, nothing ripped up).

    python3 tools/spec_fix.py --in IN.kicad_pcb --out OUT.kicad_pcb [--rounds 8] [--target 0.16]

What it does, per round:
  * a track narrower than the house minimum is widened (only if that creates no new violation);
  * every track segment closer than the house clearance to another net's copper (pad, via, track) or closer than the
    house hole clearance to another net's via hole is moved straight away from it by the missing distance plus a small
    margin; the endpoints that sit on a pad or via stay put (the segment pivots there), free joints between segments of
    one net move together;
  * a move is kept only if it creates no new clearance problem with ANY neighbour; otherwise it is reverted.
It never removes or adds copper items, so connectivity is unchanged.  Run `finalize.py` (zone refill) and the checks after.
pcbnew rewrites the project file next to the board it saves: run it on a scratch copy and restore the project file."""
import argparse
import collections
import math
import os
import sys

import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import check_spec  # noqa: E402

M = 1e6
CU = (pcbnew.F_Cu, pcbnew.B_Cu)


def uid(o):
    return o.m_Uuid.AsString()


def cp(v):
    """a COPY of a point: pcbnew's GetStart()/GetEnd()/GetPosition() hand back a live reference, so a saved value would follow the move"""
    return pcbnew.VECTOR2I(v.x, v.y)


def v2(p):
    return (p.x / M, p.y / M)


def P(x, y):
    return pcbnew.VECTOR2I(int(round(x * M)), int(round(y * M)))


class Index:
    """copper items of the two outer layers in a 1 mm grid"""

    def __init__(self, board):
        self.b = board
        self.cell = 1.0
        self.grid = collections.defaultdict(list)
        self.items = []
        for t in board.GetTracks():
            if t.GetClass() == "PCB_VIA":
                self.add(("via", t), t.GetPosition(), t.GetWidth(pcbnew.F_Cu) / M / 2 + 0.6)
            elif t.GetLayer() in CU:
                self.add(("track", t), None, 0.0)
        for f in board.GetFootprints():
            for p in f.Pads():
                if p.GetAttribute() == pcbnew.PAD_ATTRIB_NPTH:
                    continue
                bb = p.GetBoundingBox()
                self.add(("pad", p), None, 0.0, bb)

    def add(self, item, centre, rad, bbox=None):
        if bbox is None:
            bbox = item[1].GetBoundingBox()
        x0, y0, x1, y1 = bbox.GetX() / M - 0.6, bbox.GetY() / M - 0.6, bbox.GetRight() / M + 0.6, bbox.GetBottom() / M + 0.6
        for cx in range(int(x0 // self.cell), int(x1 // self.cell) + 1):
            for cy in range(int(y0 // self.cell), int(y1 // self.cell) + 1):
                self.grid[(cx, cy)].append(item)

    def near(self, bbox, margin=0.4):
        x0, y0, x1, y1 = bbox.GetX() / M - margin, bbox.GetY() / M - margin, bbox.GetRight() / M + margin, bbox.GetBottom() / M + margin
        seen = {}
        for cx in range(int(x0 // self.cell), int(x1 // self.cell) + 1):
            for cy in range(int(y0 // self.cell), int(y1 // self.cell) + 1):
                for it in self.grid.get((cx, cy), ()):
                    seen[uid(it[1])] = it
        return list(seen.values())


def shape_of(item, layer):
    kind, o = item
    if kind == "pad":
        return o.GetEffectiveShape(layer) if o.IsOnLayer(layer) else None
    if kind == "via":
        return o.GetEffectiveShape(layer)
    return o.GetEffectiveShape() if o.GetLayer() == layer else None


def seg_dist(a, b, c, d):
    """distance between segments ab and cd (plain geometry, mm) and the closest point of ab / cd"""
    def ps(p, s, e):
        dx, dy = e[0] - s[0], e[1] - s[1]
        L = dx * dx + dy * dy
        u = 0.0 if L == 0 else max(0.0, min(1.0, ((p[0] - s[0]) * dx + (p[1] - s[1]) * dy) / L))
        q = (s[0] + u * dx, s[1] + u * dy)
        return math.hypot(p[0] - q[0], p[1] - q[1]), q
    best = None
    for p, s, e, flip in ((a, c, d, False), (b, c, d, False), (c, a, b, True), (d, a, b, True)):
        dist, q = ps(p, s, e)
        cand = (dist, q, p) if not flip else (dist, p, q)
        if best is None or cand[0] < best[0]:
            best = cand
    return best


class Fixer:
    def __init__(self, board, spec):
        self.b = board
        h = spec["house"]
        self.clr = h["clearance"]
        self.min_w = h["track_width"]
        self.hole_clr = h["hole_clearance"]
        self.idx = Index(board)

    # ---- queries ------------------------------------------------------------------------------------------------
    def conflicts(self, t, clr=None, skip=()):
        """other-net items of the same layer closer to track `t` than `clr` (and via holes closer than the hole clearance)"""
        clr = self.clr if clr is None else clr
        layer = t.GetLayer()
        sh = t.GetEffectiveShape()
        out = []
        for it in self.idx.near(t.GetBoundingBox(), clr + 0.5):
            kind, o = it
            if uid(o) == uid(t) or any(uid(o) == uid(s) for s in skip) or o.GetNetCode() == t.GetNetCode():
                continue
            s2 = shape_of(it, layer)
            if s2 is not None and sh.Collide(s2, int(clr * M)):
                out.append(it)
            elif kind == "via":     # the hole: copper of another net must stay hole_clr from the drill edge
                r = o.GetDrillValue() / M / 2
                p = v2(o.GetPosition())
                d = seg_dist(v2(t.GetStart()), v2(t.GetEnd()), p, p)[0] - t.GetWidth() / M / 2 - r
                if d < self.hole_clr:
                    out.append(it)
        return out

    def gap(self, t, it):
        """distance between the copper of track t and item it (mm), by bisection on the shape collision"""
        layer = t.GetLayer()
        a, b = t.GetEffectiveShape(), shape_of(it, layer)
        if b is None:
            return None
        lo, hi = 0.0, self.clr + 0.01
        if not a.Collide(b, int(hi * M)):
            return hi
        for _ in range(14):
            mid = (lo + hi) / 2
            if a.Collide(b, int(mid * M)):
                hi = mid
            else:
                lo = mid
        return hi

    def centre_dir(self, t, it):
        """unit vector pointing from the item towards the nearest point of the track"""
        kind, o = it
        a, b = v2(t.GetStart()), v2(t.GetEnd())
        if kind == "track":
            _, q1, q2 = seg_dist(a, b, v2(o.GetStart()), v2(o.GetEnd()))
        else:
            c = v2(o.GetPosition())
            _, q1, q2 = seg_dist(a, b, c, c)
        dx, dy = q2[0] - q1[0], q2[1] - q1[1]          # seg_dist gives (distance, point on the item, point on the track): from the item to the track
        n = math.hypot(dx, dy)
        return (dx / n, dy / n) if n > 1e-9 else (0.0, 0.0)

    # ---- joints -------------------------------------------------------------------------------------------------
    def joint(self, t, end):
        """('fixed', None) if the endpoint sits on a pad or via (or 3+ segments meet), else ('free', [(track, 'S'|'E'), ...])"""
        pt = t.GetStart() if end == "S" else t.GetEnd()
        net, layer = t.GetNetCode(), t.GetLayer()
        mates = [(t, end)]
        for it in self.idx.near(t.GetBoundingBox(), 0.3):
            kind, o = it
            if uid(o) == uid(t) or o.GetNetCode() != net:
                continue
            if kind in ("pad", "via"):
                s = shape_of(it, layer)
                if s is not None and s.Collide(pt, 0):
                    return "fixed", None
            elif o.GetLayer() == layer:
                if o.GetStart() == pt:
                    mates.append((o, "S"))
                elif o.GetEnd() == pt:
                    mates.append((o, "E"))
        if len(mates) > 2:
            return "fixed", None
        return "free", mates

    # ---- moves --------------------------------------------------------------------------------------------------
    def try_move(self, t, d):
        """move track t by d (mm) with its free joints; keep only if no new conflict; True if kept"""
        moves, fixed_ends = [], 0
        for end in ("S", "E"):
            kind, mates = self.joint(t, end)
            if kind == "fixed":
                fixed_ends += 1
            else:
                moves.append(mates)
        if fixed_ends == 2:
            return False
        saved, touched = [], {uid(t): t}
        for mates in moves:
            for o, e in mates:
                touched[uid(o)] = o
        for o in touched.values():
            saved.append((o, cp(o.GetStart()), cp(o.GetEnd())))
        before = {uid(o): len(self.conflicts(o)) for o in touched.values()}
        before_gap = self.min_gap(t, self.conflicts(t))
        for mates in moves:
            for o, e in mates:
                p = o.GetStart() if e == "S" else o.GetEnd()
                np_ = P(p.x / M + d[0], p.y / M + d[1])
                if e == "S":
                    o.SetStart(np_)
                else:
                    o.SetEnd(np_)
        # the moved segment must be clean or at least better (a pair of too-close tracks gets its half each, so the first mover is
        # still short of the clearance), and nothing it touches may get worse
        now = self.conflicts(t)
        better = not now or (len(now) <= before[uid(t)] and self.min_gap(t, now) > before_gap + 1e-6)
        ok = better and all(len(self.conflicts(o)) <= before[uid(o)] for o in touched.values())
        if not ok:
            for o, s, e in saved:
                o.SetStart(s)
                o.SetEnd(e)
            return False
        return True

    def min_gap(self, t, items):
        gaps = [self.gap(t, it) for it in items]
        gaps = [g for g in gaps if g is not None]
        return min(gaps) if gaps else float("inf")

    def fix_widths(self):
        n = 0
        for t in list(self.b.GetTracks()):
            if t.GetClass() != "PCB_VIA" and t.GetLayer() in CU and t.GetWidth() / M < self.min_w - 1e-6:
                old = t.GetWidth()
                t.SetWidth(int(self.min_w * M))
                if self.conflicts(t):
                    t.SetWidth(old)
                else:
                    n += 1
        return n

    def fix_vias(self, want=None):
        """enlarge a via with less than the house ring to the house diameter when nothing of another net is then too close"""
        want = want or 0.5
        n = 0
        for v in self.b.GetTracks():
            if v.GetClass() != "PCB_VIA" or v.GetWidth(pcbnew.F_Cu) / M >= want - 1e-6:
                continue
            old = v.GetWidth(pcbnew.F_Cu)
            v.SetWidth(int(want * M))
            bad = False
            for layer in CU:
                sh = v.GetEffectiveShape(layer)
                for it in self.idx.near(v.GetBoundingBox(), self.clr + 0.5):
                    kind, o = it
                    if uid(o) == uid(v) or o.GetNetCode() == v.GetNetCode():
                        continue
                    s2 = shape_of(it, layer)
                    if s2 is not None and sh.Collide(s2, int(self.clr * M)):
                        bad = True
            if bad:
                v.SetWidth(old)
            else:
                n += 1
        return n

    def violations(self):
        out = []
        for t in self.b.GetTracks():
            if t.GetClass() == "PCB_VIA" or t.GetLayer() not in CU:
                continue
            for it in self.conflicts(t):
                out.append((t, it))
        return out

    def round(self, margin=0.012, max_shift=0.08):
        by = collections.defaultdict(list)
        for t, it in self.violations():
            by[uid(t)].append((t, it))
        fixed = 0
        for lst in by.values():
            t = lst[0][0]
            dx = dy = 0.0
            for _, it in lst:
                g = self.gap(t, it)
                if g is None:
                    continue
                need = self.clr - g + margin
                if it[0] == "via":      # hole clearance is measured from the drill edge
                    r = it[1].GetDrillValue() / M / 2
                    a, b = v2(t.GetStart()), v2(t.GetEnd())
                    c = v2(it[1].GetPosition())
                    dd = seg_dist(a, b, c, c)[0] - t.GetWidth() / M / 2 - r
                    need = max(need, self.hole_clr - dd + margin) if dd < self.hole_clr else need
                if it[0] == "track":
                    need /= 2.0         # the other track gets its half in its own pass
                ux, uy = self.centre_dir(t, it)
                dx += ux * need
                dy += uy * need
            n = math.hypot(dx, dy)
            if n < 1e-6:
                continue
            if n > max_shift:
                dx, dy = dx / n * max_shift, dy / n * max_shift
            for scale in (1.0, 1.5, 2.0):
                if self.try_move(t, (dx * scale, dy * scale)):
                    fixed += 1
                    break
        return fixed


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--in", dest="src", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--rounds", type=int, default=8)
    a = ap.parse_args()
    spec = check_spec.load_spec()
    board = pcbnew.LoadBoard(a.src)
    fx = Fixer(board, spec)
    print("widened %d narrow tracks, enlarged %d small vias" % (fx.fix_widths(), fx.fix_vias()))
    for r in range(a.rounds):
        before = len(fx.violations())
        moved = fx.round()
        after = len(fx.violations())
        print("round %d: %d track/item conflicts -> %d (%d segments moved)" % (r + 1, before, after, moved))
        if after == 0 or moved == 0:
            break
    board.Save(a.out)


if __name__ == "__main__":
    main()
