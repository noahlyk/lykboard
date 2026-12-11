#!/usr/bin/env python3
"""Move every via that sits against an SMD pad out to the mask dam of tools/check_via_pad.py, with short stubs.

    python3 tools/via_off_pads.py IN.kicad_pcb OUT.kicad_pcb          (then tools/finalize.py: zone refill, dangling ends)

Only the offending vias and the last bit of copper on them move; locked copper too (this is a pipeline step after the
routing: route_all.sh, route_delta.sh).  For each, spots around it (nearest first, octilinear moves preferred) where
 * the ring keeps the dam from every SMD pad; the via and every new segment keep the house clearance (mcu_escape: its
   own) from other nets on both outer layers, the hole and edge clearances, the standoff lands, the crystal keep-out and
   the no-trespassing hulls of 2-pad parts (check_trespass.py);
 * a decoupling cap keeps its GND via (brain table: 1.0 mm, check_decap.py; every other supply cap: 1.5 mm);
 * what was connected stays connected, with octilinear segments and no junction under 90 degrees: a track on the via is
   extended / trimmed along itself, or pulled back and bent to the new spot, or a stub is added from the old spot; a pad
   of the net that the old via served without a track gets one from its centre (flip to another side of the pad).
Ways, in this order, each with the 0.6 mm via and then the 0.5 mm one (house minimum, 0.1 mm ring): a stub to a nearby
spot; a small maze search (flip to the other side of the pad); one via per pad where a shared one has no room; one straight
track pushed aside.  Only then the same with the 0.10 mm minimum dam.  A via that cannot be moved stays and is reported; the net effect is checked by check_via_pad.py, DRC and check_all.sh.
"""
import collections
import fnmatch
import heapq
import json
import math
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import check_si  # noqa: E402
import check_trespass  # noqa: E402
import check_via_pad  # noqa: E402
from pcbq import pcbnew, M  # noqa: E402

F, B = pcbnew.F_Cu, pcbnew.B_Cu
STEP = 0.05                         # mm, maze grid
MAX_DETOUR = 2.5                    # mm of new track per layer the maze may spend before the smaller dam is better
DIRS = ((1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1))
LAYERS = (F, B)
EPS = 0.002
POWER = {"+3V3", "+3V3A", "+3V3S", "VCAP1", "VCAP2", "VDD12OTGHS"}
STANDOFF_KEEP = 1.6                 # mm from a standoff centre (router/export_board.py)


def V(p):
    return pcbnew.VECTOR2I(int(round(p[0] * M)), int(round(p[1] * M)))


def xy(v):
    return (v.x / M, v.y / M)


def sub(a, b):
    return (a[0] - b[0], a[1] - b[1])


def norm(a):
    return math.hypot(*a)


def pt_seg(p, a, b):
    return check_trespass._pt_seg(p, a, b)


def angle(u, v):
    if norm(u) < 1e-9 or norm(v) < 1e-9:        # a zero-length piece makes no wedge
        return 180.0
    c = (u[0] * v[0] + u[1] * v[1]) / (norm(u) * norm(v))
    return math.degrees(math.acos(max(-1.0, min(1.0, c))))


def octilinear(a, b):
    dx, dy = abs(b[0] - a[0]), abs(b[1] - a[1])
    return min(dx, dy) < 5e-4 or abs(dx - dy) < 5e-4


def paths(a, c):
    """octilinear polylines a -> c"""
    if norm(sub(a, c)) < 5e-4:
        return [[a]]
    if octilinear(a, c):
        return [[a, c]]
    dx, dy = c[0] - a[0], c[1] - a[1]
    d = min(abs(dx), abs(dy))
    diag = (math.copysign(d, dx), math.copysign(d, dy))
    return [[a, (a[0] + diag[0], a[1] + diag[1]), c], [a, (c[0] - diag[0], c[1] - diag[1]), c]]


class Grid:
    """items bucketed in 2 mm cells by their bounding box"""

    def __init__(self):
        self.d = collections.defaultdict(list)

    def add(self, item, x0, y0, x1, y1):
        for i in range(int((x0 - 0.1) // 2), int((x1 + 0.1) // 2) + 1):
            for j in range(int((y0 - 0.1) // 2), int((y1 + 0.1) // 2) + 1):
                self.d[i, j].append(item)

    def add_box(self, item, bb):
        self.add(item, bb.GetLeft() / M, bb.GetTop() / M, bb.GetRight() / M, bb.GetBottom() / M)

    def near(self, x0, y0, x1, y1):
        out = {}
        for i in range(int((x0 - 0.7) // 2), int((x1 + 0.7) // 2) + 1):
            for j in range(int((y0 - 0.7) // 2), int((y1 + 0.7) // 2) + 1):
                for it in self.d.get((i, j), ()):
                    out[id(it)] = it
        return list(out.values())


class Board:
    def __init__(self, path):
        self.b = pcbnew.LoadBoard(path)
        spec = json.load(open(os.path.join(HERE, "..", "fab_spec.json")))
        self.house, self.rule = spec["house"], spec["via_pad"]
        self.exc = spec["exceptions"]["mcu_escape"]
        self.mcu = next((z.GetBoundingBox() for z in self.b.Zones() if z.GetIsRuleArea() and z.GetZoneName() == "mcu_escape"), None)
        pro = json.load(open(os.path.join(HERE, "..", "kicad", "steno.kicad_pro")))["net_settings"]
        cls = {c["name"]: c["clearance"] for c in pro["classes"]}
        self.nc = {}
        for n in self.b.GetNetsByName().asdict():
            for pat in pro["netclass_patterns"]:
                if fnmatch.fnmatch(str(n), pat["pattern"]):
                    self.nc[str(n)] = cls[pat["netclass"]]
        self.touched = {}                       # tracks that had an end in a via that moved
        self.grid = Grid()                      # tracks and vias
        self.pgrid = Grid()                     # pads
        items = list(self.b.GetTracks())        # one wrapper object per item: `is` tells them apart
        for t in items:
            self.grid.add_box(t, t.GetBoundingBox())
        for p in (p for f in self.b.GetFootprints() for p in f.Pads()):
            self.pgrid.add_box(p, p.GetBoundingBox())
        self.smd = Grid()
        for q in check_via_pad.smd_pads(self.b):
            self.smd.add_box(q, q[0].GetBoundingBox())
        self.vias = [t for t in items if t.Type() == pcbnew.PCB_VIA_T]
        self.kos = Grid()
        for ko in check_trespass.keepouts(self.b, self.house):
            xs, ys = [p[0] for p in ko["hull"]], [p[1] for p in ko["hull"]]
            ko["layer_id"] = self.b.GetLayerID(ko["layer"])
            self.kos.add(ko, min(xs) - 0.3, min(ys) - 0.3, max(xs) + 0.3, max(ys) + 0.3)
        self.standoffs = [xy(p.GetPosition()) for f in self.b.GetFootprints() for p in f.Pads()
                          if p.GetAttribute() == pcbnew.PAD_ATTRIB_NPTH and abs(p.GetDrillSize().x / M - 2.2) < 0.01]
        self.edges = [d for d in self.b.GetDrawings() if d.GetLayer() == pcbnew.Edge_Cuts]
        self.edges += [g for f in self.b.GetFootprints() for g in f.GraphicalItems() if g.GetLayer() == pcbnew.Edge_Cuts]     # LED windows
        self.egrid = Grid()                     # hundreds of window segments: look only at the near ones
        for g in self.edges:
            self.egrid.add_box(g, g.GetBoundingBox())
        y1 = self.b.FindFootprintByReference("Y1")
        self.xtal = None
        if y1 is not None:
            bb = y1.GetBoundingBox(False)
            area = pcbnew.BOX2I(bb.GetOrigin(), bb.GetSize())
            area.Inflate(int(check_si.LIMITS["xtal_margin_mm"] * M))
            self.xtal = (area, {p.GetNetname() for p in y1.Pads()} | set(check_si.QUIET), y1.GetLayer())
        # decoupling: (position of a cap's GND pad, reach) that a GND via must stay inside
        table = {e["ref"] for e in json.load(open(os.path.join(HERE, "placement.json")))["brain"]["decap"]}
        self.caps = []
        for f in self.b.GetFootprints():
            nets = {p.GetNetname(): p for p in f.Pads()}
            if not f.GetReference().startswith("C") or "GND" not in nets:
                continue
            if f.GetReference() in table:
                self.caps.append((xy(nets["GND"].GetPosition()), 1.0))
            elif POWER & set(nets):
                self.caps.append((xy(nets["GND"].GetPosition()), 1.5))

    # ------------------------------------------------------------ clearance
    def clearance(self, other, net, *pts):
        """between `net` and the item `other`: the net classes of the project (the larger one), the MCU rule area's own"""
        if self.mcu is not None and any(self.mcu.Contains(V(p)) for p in pts):
            return self.exc["clearance"] + EPS
        return max(self.house["clearance"], self.nc.get(net, 0), self.nc.get(other.GetNetname(), 0)) + EPS

    def edge_ok(self, shape):
        e = int(self.house["edge_clearance"] * M)
        bb = shape.BBox()
        near = self.egrid.near(bb.GetLeft() / M - 0.5, bb.GetTop() / M - 0.5, bb.GetRight() / M + 0.5, bb.GetBottom() / M + 0.5)
        return not any(d.GetEffectiveShape().Collide(shape, e) for d in near)

    def keepouts_ok(self, a, c, half, layer, net, escape):
        for ko in self.kos.near(min(a[0], c[0]), min(a[1], c[1]), max(a[0], c[0]), max(a[1], c[1])):
            if net in ko["nets"] or (layer is not None and ko["layer_id"] != layer):
                continue
            gap = check_trespass.seg_hull_dist(a, c, ko["hull"]) - half
            if gap < self.house["part_keepout_margin"] - 1e-6 and (gap <= 1e-6 or not escape):
                return False
        return all(pt_seg(s, a, c) - half >= STANDOFF_KEEP for s in self.standoffs)

    def xtal_ok(self, shape, net, layers):
        if self.xtal is None or net in self.xtal[1] or self.xtal[2] not in layers:
            return True
        return not self.xtal[0].Intersects(shape.BBox())

    def via_ok(self, via, p, r, dr, strict_gap, skip=None):
        """a via of ring radius r, drill radius dr at p"""
        net, code = via.GetNetname(), via.GetNetCode()
        pos = V(p)
        for pad, L in self.smd.near(p[0] - r, p[1] - r, p[0] + r, p[1] + r):
            if pad.GetEffectiveShape(L).Collide(pos, int((r + self.need(pad, code, strict_gap) - 0.0005) * M)):
                return False
        h = self.house
        disc = pcbnew.SHAPE_CIRCLE(pos, int(r * M))
        hole = pcbnew.SHAPE_CIRCLE(pos, int(dr * M))
        box = (p[0] - r, p[1] - r, p[0] + r, p[1] + r)
        for pad in self.pgrid.near(*box):
            if pad.HasHole() and pad.GetEffectiveHoleShape().Collide(hole, int((h["hole_to_hole"] + EPS) * M)):
                return False
            if pad.GetNetCode() == code and code:
                continue
            for L in LAYERS:
                if pad.IsOnLayer(L) and pad.GetEffectiveShape(L).Collide(disc, int(self.clearance(pad, net, p) * M)):
                    return False
            if pad.HasHole() and pad.GetEffectiveHoleShape().Collide(disc, int((h["hole_clearance"] + EPS) * M)):
                return False
        for t in self.grid.near(*box):
            if t is via or t is skip:
                continue
            if t.Type() == pcbnew.PCB_VIA_T:
                d = norm(sub(p, xy(t.GetPosition())))
                if d < dr + t.GetDrillValue() / M / 2 + h["hole_to_hole"] + EPS:
                    return False
                if t.GetNetCode() != code and d < r + t.GetWidth(F) / M / 2 + self.clearance(t, net, p):
                    return False
                continue
            if t.GetNetCode() == code:
                continue
            a, c, hw = xy(t.GetStart()), xy(t.GetEnd()), t.GetWidth() / M / 2
            d = pt_seg(p, a, c) - hw
            if d < r + self.clearance(t, net, p) or d < dr + h["hole_clearance"] + EPS:
                return False
        return (self.edge_ok(disc) and self.keepouts_ok(p, p, r, None, net, False) and self.xtal_ok(disc, net, LAYERS))

    def seg_ok(self, a, c, w, layer, code, net, skip, escape):
        seg = pcbnew.SHAPE_SEGMENT(V(a), V(c), int(w * M))
        hw = w / 2
        hclr = int((self.house["hole_clearance"] + EPS) * M)
        box = (min(a[0], c[0]) - hw, min(a[1], c[1]) - hw, max(a[0], c[0]) + hw, max(a[1], c[1]) + hw)
        for pad in self.pgrid.near(*box):
            if pad.GetNetCode() == code and code:
                continue
            if pad.IsOnLayer(layer) and pad.GetEffectiveShape(layer).Collide(seg, int(self.clearance(pad, net, a, c) * M)):
                return False
            if pad.HasHole() and pad.GetEffectiveHoleShape().Collide(seg, hclr):
                return False
        for t in self.grid.near(*box):
            if t is skip or t.GetNetCode() == code:
                continue
            if t.Type() == pcbnew.PCB_VIA_T:
                d = pt_seg(xy(t.GetPosition()), a, c) - hw
                if d < t.GetWidth(layer) / M / 2 + self.clearance(t, net, a, c) or d < t.GetDrillValue() / M / 2 + self.house["hole_clearance"] + EPS:
                    return False
            elif t.GetLayer() == layer and t.GetEffectiveShape().Collide(seg, int(self.clearance(t, net, a, c) * M)):
                return False
        return self.edge_ok(seg) and self.keepouts_ok(a, c, hw, layer, net, escape) and self.xtal_ok(seg, net, (layer,))

    # ------------------------------------------------------------ connectivity around a via
    def attached(self, via):
        """[(track, 'S'|'E')] same-net track ends inside the via copper, and the net's pads the via serves without a track"""
        p, code, r = xy(via.GetPosition()), via.GetNetCode(), via.GetWidth(F) / M / 2
        ends = []
        near = self.grid.near(p[0] - 1, p[1] - 1, p[0] + 1, p[1] + 1)
        for t in near:
            if t.Type() == pcbnew.PCB_VIA_T or t.GetNetCode() != code:
                continue
            ds, de = norm(sub(xy(t.GetStart()), p)), norm(sub(xy(t.GetEnd()), p))
            if self.vestigial(t, p, r, near):
                continue                # carries nothing
            if min(ds, de) <= r:
                ends.append((t, "S" if ds <= de else "E"))
        # a short chain of segments inside the via: only the one nearest the centre is on the via, the rest hang on it
        pt = lambda t, e: xy(t.GetStart() if e == "S" else t.GetEnd())                      # noqa: E731
        ends.sort(key=lambda te: norm(sub(pt(*te), p)))
        keep = []
        for t, e in ends:
            if norm(sub(pt(t, e), p)) > 0.01 and any(t.GetLayer() == o.GetLayer() and min(
                    norm(sub(pt(t, e), xy(o.GetStart()))), norm(sub(pt(t, e), xy(o.GetEnd())))) < 1e-3 for o, _ in keep):
                continue
            keep.append((t, e))
        ends = keep
        through = []                    # tracks that cross the via without ending on it
        for t in near:
            if (t.Type() == pcbnew.PCB_VIA_T or t.GetNetCode() != code or any(t is e for e, _ in ends)
                    or self.vestigial(t, p, r, near)):
                continue
            a, c = xy(t.GetStart()), xy(t.GetEnd())
            if pt_seg(p, a, c) < r:
                dx, dy = c[0] - a[0], c[1] - a[1]
                u = max(0.0, min(1.0, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy or 1)))
                q = (a[0] + u * dx, a[1] + u * dy)
                if not any(e.GetLayer() == t.GetLayer() and e.GetEffectiveShape().Collide(V(q), 1000) for e, _ in ends):
                    through.append((t.GetLayer(), q, t.GetWidth() / M))
        pads = []
        for pad, L in self.smd.near(p[0] - r, p[1] - r, p[0] + r, p[1] + r):
            if pad.GetNetCode() != code or not pad.GetEffectiveShape(L).Collide(via.GetPosition(), int((r + self.rule["gap"]) * M)):
                continue
            if self.wired(pad, L, [t for t, _ in ends], near):
                continue
            pads.append((pad, L))
        return ends, pads, through

    @staticmethod
    def ends_in(pad, layer, t):
        """joined to the pad properly: the track's centre line meets its copper (widths merely overlapping do not count)"""
        return pad.GetEffectiveShape(layer).Collide(pcbnew.SHAPE_SEGMENT(t.GetStart(), t.GetEnd(), 2), 0)

    def wired(self, pad, layer, ends, near):
        """does the pad's copper already lead along tracks to one of the tracks on the via"""
        mine = [t for t in near if t.Type() != pcbnew.PCB_VIA_T and t.GetNetCode() == pad.GetNetCode() and t.GetLayer() == layer]
        todo = [t for t in mine if self.ends_in(pad, layer, t)]
        seen = {id(t) for t in todo}
        while todo:
            t = todo.pop()
            if any(t is e for e in ends):
                return True
            for o in mine:
                if id(o) not in seen and (o.GetEffectiveShape().Collide(t.GetStart(), 1000) or o.GetEffectiveShape().Collide(t.GetEnd(), 1000)
                                          or t.GetEffectiveShape().Collide(o.GetStart(), 1000)
                                          or t.GetEffectiveShape().Collide(o.GetEnd(), 1000)):
                    seen.add(id(o))
                    todo.append(o)
        return False

    def vestigial(self, t, p, r, near):
        """a bit of track wholly inside the via that no other track or pad continues from: nothing depends on it"""
        qs = (xy(t.GetStart()), xy(t.GetEnd()))
        if max(norm(sub(q, p)) for q in qs) > r:
            return False
        if any(o is not t and o.Type() != pcbnew.PCB_VIA_T and o.GetNetCode() == t.GetNetCode() and o.GetLayer() == t.GetLayer()
               and any(norm(sub(q, w)) < 1e-3 for q in qs for w in (xy(o.GetStart()), xy(o.GetEnd()))) for o in near):
            return False
        return not any(q.GetNetCode() == t.GetNetCode() and q.IsOnLayer(t.GetLayer()) and self.ends_in(q, t.GetLayer(), t)
                       for q in self.pgrid.near(p[0], p[1], p[0], p[1]))

    def solid(self, via, new_pos, r, plan):
        """every track end that sat in the old via is still joined end to end (in the via, on a track's centre line or in a
        pad), not merely by two widths overlapping"""
        edits, added = plan
        old, code, r0 = xy(via.GetPosition()), via.GetNetCode(), via.GetWidth(F) / M / 2
        moved = {(id(t), e): q for t, e, q in edits}
        near = [t for t in self.grid.near(old[0] - 4, old[1] - 4, old[0] + 4, old[1] + 4)
                if t.Type() != pcbnew.PCB_VIA_T and t.GetNetCode() == code]
        segs = [(moved.get((id(t), "S"), xy(t.GetStart())), moved.get((id(t), "E"), xy(t.GetEnd())), t.GetLayer()) for t in near]
        segs += [(a, c, L) for a, c, L, _ in added]
        for i, (a, c, layer) in enumerate(segs):
            for q in (a, c):
                if i < len(near):
                    was = norm(sub(q, old)) <= r0
                    if not was:
                        continue
                if norm(sub(q, new_pos)) <= r or any(j != i and L == layer and pt_seg(q, s_, e) < 2e-3
                                                     and norm(sub(s_, e)) > 1e-3 for j, (s_, e, L) in enumerate(segs)):
                    continue
                if any(p.GetNetCode() == code and p.IsOnLayer(layer) and p.GetEffectiveShape(layer).Collide(V(q), 1)
                       for p in self.pgrid.near(q[0], q[1], q[0], q[1])):
                    continue
                if i < len(near) and self.vestigial(near[i], old, r0, near):
                    continue
                return False
        return True

    def trim_limit(self, t, end, via):
        """how far (mm) track t may be pulled back from its via end without losing something connected to that part"""
        a = xy(t.GetStart() if end == "S" else t.GetEnd())
        c = xy(t.GetEnd() if end == "S" else t.GetStart())
        L = norm(sub(c, a))
        limit = L
        code, layer, hw = t.GetNetCode(), t.GetLayer(), t.GetWidth() / M / 2
        pts = []
        for o in self.grid.near(min(a[0], c[0]), min(a[1], c[1]), max(a[0], c[0]), max(a[1], c[1])):
            if o is t or o is via or o.GetNetCode() != code:
                continue
            if o.Type() == pcbnew.PCB_VIA_T:
                pts.append((xy(o.GetPosition()), o.GetWidth(F) / M / 2))
            elif o.GetLayer() == layer:
                pts += [(xy(o.GetStart()), o.GetWidth() / M / 2), (xy(o.GetEnd()), o.GetWidth() / M / 2)]
        for q, rr in pts:
            if pt_seg(q, a, c) < max(rr, 0.01) + 1e-4:
                s = ((q[0] - a[0]) * (c[0] - a[0]) + (q[1] - a[1]) * (c[1] - a[1])) / L if L else 0
                if s > 0.011:                       # junctions at the via centre itself move with it
                    limit = min(limit, s)
        for pad in self.pgrid.near(*[min(a[0], c[0]), min(a[1], c[1]), max(a[0], c[0]), max(a[1], c[1])]):
            if pad.GetNetCode() != code or not pad.IsOnLayer(layer):
                continue
            n = max(1, int(L / 0.05))
            for i in range(n + 1):
                s = L * i / n
                q = (a[0] + (c[0] - a[0]) * i / n, a[1] + (c[1] - a[1]) * i / n)
                if s > limit:
                    break
                if pad.GetEffectiveShape(layer).Collide(V(q), 0):
                    # the far end sits in the pad: pulling back into it is fine up to the pad centre's side
                    if not pad.GetEffectiveShape(layer).Collide(V(c), 0):
                        limit = min(limit, s)
                    break
        return limit

    def angles_ok(self, new, existing):
        """no junction under 90 degrees between a new segment and any segment of the net on its layer"""
        for i, (a, c, layer) in enumerate(new):
            others = existing.get(layer, []) + [(x, y) for j, (x, y, l) in enumerate(new) if j != i and l == layer]
            for p, q in ((a, c), (c, a)):
                u = sub(q, p)
                for s, e in others:
                    if norm(sub(s, e)) < 1e-4:
                        continue
                    if norm(sub(p, s)) < 4e-3:
                        if angle(u, sub(e, s)) < 89:
                            return False
                    elif norm(sub(p, e)) < 4e-3:
                        if angle(u, sub(s, e)) < 89:
                            return False
                    elif pt_seg(p, s, e) < 4e-3:
                        a1 = angle(u, sub(e, s))
                        if min(a1, 180 - a1) < 89:
                            return False
            # the other segments' ends on the side of this new one
            for s, e in others:
                for p, q in ((s, e), (e, s)):
                    if min(norm(sub(p, a)), norm(sub(p, c))) > 4e-3 and pt_seg(p, a, c) < 4e-3:
                        a1 = angle(sub(q, p), sub(c, a))
                        if min(a1, 180 - a1) < 89:
                            return False
        return True

    def reconnect(self, via, new_pos, ends, pads, through):
        """(edits {track: (end, point)}, added [(a, c, layer, width)]) that keep `ends` and `pads` connected to the via at
        new_pos, or None"""
        old = xy(via.GetPosition())
        code, net = via.GetNetCode(), via.GetNetname()
        edits, added = [], []
        move = norm(sub(new_pos, old))
        done_tracks = set()

        def existing(skip_edits):
            out = collections.defaultdict(list)
            changed = {id(t): (e, q) for t, e, q in skip_edits}
            for t in self.grid.near(old[0] - 3.5, old[1] - 3.5, old[0] + 3.5, old[1] + 3.5):
                if t.Type() == pcbnew.PCB_VIA_T or t.GetNetCode() != code:
                    continue
                s, e = xy(t.GetStart()), xy(t.GetEnd())
                if id(t) in changed:
                    end, q = changed[id(t)]
                    s, e = (q, e) if end == "S" else (s, q)
                out[t.GetLayer()].append((s, e))
            return out

        def ok_path(pts, w, layer, escape):
            return all(self.seg_ok(a, c, w, layer, code, net, via, escape) for a, c in zip(pts, pts[1:]))

        def try_set(trial_edits, trial_added):
            segs = [(a, c, L) for a, c, L, w in trial_added]
            check = list(segs)
            ex = existing(trial_edits)
            for t, end, q in trial_edits:
                other = xy(t.GetEnd() if end == "S" else t.GetStart())
                if norm(sub(q, other)) > 1e-4:
                    ex[t.GetLayer()].remove((q, other) if end == "S" else (other, q))
                    check.append((q, other, t.GetLayer()))
            return self.angles_ok(check, ex)

        def escapes(t):
            return any(q.IsOnLayer(t.GetLayer()) and (q.HitTest(t.GetStart()) or q.HitTest(t.GetEnd()))
                       for q in self.pgrid.near(*(xy(t.GetPosition()) + xy(t.GetPosition()))) if q.GetNetCode() == code)

        # pads served without a track: a stub from inside the pad
        for pad, L in pads:
            c = xy(pad.GetPosition())
            bb = pad.GetBoundingBox()
            small = min(bb.GetWidth(), bb.GetHeight()) / M
            found = False
            for w in (0.25, 0.2, 0.15):
                if w > small:
                    continue
                for pts in paths(c, new_pos):
                    if ok_path(pts, w, L, True):
                        trial = [(a, d, L, w) for a, d in zip(pts, pts[1:])]
                        if try_set(edits, added + trial):
                            added += trial
                            found = True
                            break
                if found:
                    break
            if not found:
                return None

        for L, q, tw in through:
            for pts in paths(q, new_pos):
                w = min(tw, 0.25)
                trial = [(a, d, L, w) for a, d in zip(pts, pts[1:])]
                if ok_path(pts, w, L, True) and try_set(edits, added + trial):
                    added += trial
                    break
            else:
                return None

        # tracks: first try each on its own (pull back, bend to the new spot), else a stub from the old spot
        by_layer = collections.defaultdict(list)
        for t, end in ends:
            by_layer[t.GetLayer()].append((t, end))
        for layer, lst in by_layer.items():
            options_found = True
            mine_e, mine_a = [], []
            for t, end in lst:
                a = xy(t.GetStart() if end == "S" else t.GetEnd())
                c = xy(t.GetEnd() if end == "S" else t.GetStart())
                L = norm(sub(c, a))
                w = t.GetWidth() / M
                if L < 1e-4:
                    continue
                u = ((c[0] - a[0]) / L, (c[1] - a[1]) / L)
                limit = self.trim_limit(t, end, via)
                esc = escapes(t)
                found, options = False, []
                # along itself: extend or shorten
                along = (new_pos[0] - a[0]) * u[0] + (new_pos[1] - a[1]) * u[1]
                off = abs((new_pos[0] - a[0]) * u[1] - (new_pos[1] - a[1]) * u[0])
                if off < 5e-4 and along < limit - 0.05:
                    if ok_path([new_pos, c], w, layer, esc) and try_set(edits + mine_e + [(t, end, new_pos)], added + mine_a):
                        mine_e.append((t, end, new_pos))
                        continue
                for k in (along, along + off, along - off, move, move + 0.25, 2 * move + 0.25, 0.0, L, limit):
                    if k > limit + 1e-6 or k < 0:
                        continue
                    q = a if k == 0.0 else (a[0] + u[0] * k, a[1] + u[1] * k)
                    if k >= L - 1e-6:
                        q = c
                    for pts in paths(q, new_pos):
                        if len(pts) < 2:
                            continue
                        full = norm(sub(q, c)) < 1e-4
                        trial_e, trial_a = [], []
                        if k == 0.0:
                            trial_a = [(x, y, layer, w) for x, y in zip(pts, pts[1:])]
                        elif full:
                            # the track becomes the first new segment (end at pts[1], the far end stays)
                            trial_e = [(t, end, pts[1])] if len(pts) == 2 else [(t, end, pts[1])]
                            trial_a = [(x, y, layer, w) for x, y in zip(pts[1:], pts[2:])]
                        else:
                            trial_e = [(t, end, q)]
                            trial_a = [(x, y, layer, w) for x, y in zip(pts, pts[1:])]
                        if not all(self.seg_ok(x, y, w, layer, code, net, via, esc) for x, y in zip(pts, pts[1:])):
                            continue
                        if try_set(edits + mine_e + trial_e, added + mine_a + trial_a):
                            # segments left over: the trimmed rest of the track and the new ones; short ones count double
                            lengths = [norm(sub(x, y)) for x, y, _, _ in trial_a]
                            lengths += [norm(sub(x, c)) for _, _, x in trial_e]
                            lengths += [L] if not trial_e else []
                            lengths = [v for v in lengths if v > 1e-3]
                            options.append((len(lengths) + 2 * sum(v < 0.2 for v in lengths), len(options), trial_e, trial_a))
                if options:
                    _, _, trial_e, trial_a = min(options)
                    mine_e += trial_e
                    mine_a += trial_a
                    found = True
                if not found:
                    options_found = False
                    break
            if not options_found:                   # keep the tracks, a stub from each of their end points
                mine_e, mine_a = [], []
                points = {}
                for t, end in lst:
                    q = t.GetStart() if end == "S" else t.GetEnd()
                    points[q.x, q.y] = max(points.get((q.x, q.y), 0), t.GetWidth() / M)
                for (qx, qy), w in points.items():
                    q = (qx / M, qy / M)
                    for ww, pts in ((ww, pts) for ww in (w, 0.25, 0.2, 0.15) if ww <= w + 1e-6 for pts in paths(q, new_pos)):
                        trial = [(x, y, layer, ww) for x, y in zip(pts, pts[1:])]
                        if ok_path(pts, ww, layer, True) and try_set(edits, added + mine_a + trial):
                            mine_a += trial
                            break
                    else:
                        return None
            edits += mine_e
            added += mine_a
        return edits, added

    # ------------------------------------------------------------ one via
    def caps_ok(self, via, new_pos):
        if via.GetNetname() != "GND":
            return True
        old = xy(via.GetPosition())
        for p, reach in self.caps:
            if norm(sub(old, p)) <= reach < norm(sub(new_pos, p)):
                if not any(v is not via and v.GetNetname() == "GND" and norm(sub(xy(v.GetPosition()), p)) <= reach for v in self.vias):
                    return False
        return True

    def apply(self, via, new_pos, size, plan):
        edits, added = plan
        old, r0 = xy(via.GetPosition()), via.GetWidth(F) / M / 2
        for t in self.grid.near(old[0] - r0, old[1] - r0, old[0] + r0, old[1] + r0):
            if t.Type() != pcbnew.PCB_VIA_T and t.GetNetCode() == via.GetNetCode() and min(
                    norm(sub(xy(t.GetStart()), old)), norm(sub(xy(t.GetEnd()), old))) <= r0:
                self.touched[t.m_Uuid.AsString()] = t
        for t, end, q in edits:
            other = xy(t.GetEnd() if end == "S" else t.GetStart())
            if norm(sub(q, other)) < 1e-4:
                q = other                           # becomes zero length: finalize.py drops it
            (t.SetStart if end == "S" else t.SetEnd)(V(q))
            self.grid.add_box(t, t.GetBoundingBox())
        locked = via.IsLocked()
        via.SetPosition(V(new_pos))
        via.SetWidth(int(round(size * M)))
        self.grid.add_box(via, via.GetBoundingBox())
        for a, c, layer, w in added:
            t = pcbnew.PCB_TRACK(self.b)
            t.SetStart(V(a)); t.SetEnd(V(c)); t.SetWidth(int(round(w * M))); t.SetLayer(layer)
            t.SetNetCode(via.GetNetCode()); t.SetLocked(locked)
            self.b.Add(t)
            self.grid.add_box(t, t.GetBoundingBox())

    def sweep(self):
        """remove what is left of the old connection and now ends in mid-air or only in the overlap of two widths"""
        alive = {t.m_Uuid.AsString(): t for t in self.b.GetTracks()}
        vias = [t for t in alive.values() if t.Type() == pcbnew.PCB_VIA_T]
        dead = 0
        while True:
            for key, t in list(self.touched.items()):
                if key not in alive or t.GetLength() > 0.5 * M:      # only what fitted inside a via
                    continue
                code, layer = t.GetNetCode(), t.GetLayer()
                (ax, ay), (bx, by) = xy(t.GetStart()), xy(t.GetEnd())
                box = (min(ax, bx), min(ay, by), max(ax, bx), max(ay, by))
                near = self.grid.near(*box)
                others = [o for o in near if o.Type() != pcbnew.PCB_VIA_T and o.GetNetCode() == code and o.GetLayer() == layer
                          and o.m_Uuid.AsString() in alive and o.m_Uuid.AsString() != key]
                pads = [q for q in self.pgrid.near(*box) if q.GetNetCode() == code and q.IsOnLayer(layer)]

                def joined(p):
                    return (any(norm(sub(xy(p), xy(v.GetPosition()))) <= v.GetWidth(F) / M / 2 for v in vias if v.GetNetCode() == code)
                            or any(q.GetEffectiveShape(layer).Collide(p, 1) for q in pads)
                            or any(pt_seg(xy(p), xy(o.GetStart()), xy(o.GetEnd())) < 2e-3 for o in others))
                hung = any(pt_seg(xy(p), xy(t.GetStart()), xy(t.GetEnd())) < 2e-3 and not joined(p)
                           for o in others for p in (o.GetStart(), o.GetEnd()))
                if not (joined(t.GetStart()) and joined(t.GetEnd())) and not hung:
                    del alive[key]
                    self.b.RemoveNative(t)
                    dead += 1
                    break
            else:
                return dead

    def need(self, pad, code, gap):
        """the dam wanted from this pad: more from another net's (a bridge there is a short)"""
        return max(gap, float(os.environ.get("VIAPAD_OTHER") or self.rule["gap_other"])) if pad.GetNetCode() != code else gap

    def offending(self, via, gap):
        p, r, code = via.GetPosition(), via.GetWidth(F) / 2, via.GetNetCode()
        x, y = xy(p)
        return any(pad.GetEffectiveShape(L).Collide(p, int(r + (self.need(pad, code, gap) - 0.0005) * M))
                   for pad, L in self.smd.near(x - 0.5, y - 0.5, x + 0.5, y + 0.5))

    def move(self, via, size, gap, reach):
        old = xy(via.GetPosition())
        r, dr = size / 2, via.GetDrillValue() / M / 2
        ends, pads, through = self.attached(via)
        step = 0.05
        n = int(reach / step)
        cands = []
        for i in range(-n, n + 1):
            for j in range(-n, n + 1):
                d = math.hypot(i, j) * step
                if d <= reach:
                    octi = i == 0 or j == 0 or abs(i) == abs(j)
                    cands.append((d * (1.0 if octi else 1.3) + (0.1 if 0 < d < 0.2 else 0), d, i, j))
        cands.sort()
        tried, good = 0, []
        for cost, d, i, j in cands:
            if good and (cost > good[0][2] + 0.25 or len(good) >= 40):
                break
            p = (old[0] + i * step, old[1] + j * step)
            if not self.via_ok(via, p, r, dr, gap) or not self.caps_ok(via, p):
                continue
            plan = ([], []) if i == 0 and j == 0 else self.reconnect(via, p, ends, pads, through)
            if plan is None or not self.solid(via, p, r, plan):
                tried += 1
                if tried > 600:
                    break
                continue
            lengths = [norm(sub(x, y)) for x, y, _, _ in plan[1]]
            score = cost + 0.1 * len(lengths) + 0.2 * sum(v < 0.2 for v in lengths)
            good.append((score, len(good), cost, d, p, plan))
        if not good:
            return None
        _, _, _, d, p, plan = min(good)
        self.apply(via, p, size, plan)
        return d

    # ------------------------------------------------------------ what the simple stubs cannot do: a small maze search
    def segments(self, code, layer, around, but=None):
        return [(xy(t.GetStart()), xy(t.GetEnd())) for t in self.grid.near(around[0] - 4, around[1] - 4, around[0] + 4, around[1] + 4)
                if t is not but and t.Type() != pcbnew.PCB_VIA_T and t.GetNetCode() == code and t.GetLayer() == layer]

    def maze(self, via, layer, width, starts, origin, reach):
        """Dijkstra over a STEP grid (origin = old via spot), octilinear, from the `starts` {node: tag} on `layer`:
        {node: (cost, [nodes from the start], tag)}; turns of 45 degrees preferred, none sharper than 90"""
        code, net = via.GetNetCode(), via.GetNetname()
        P = lambda n: (origin[0] + n[0] * STEP, origin[1] + n[1] * STEP)  # noqa: E731
        existing = {layer: self.segments(code, layer, origin)}
        edges = {}

        def free(n, m):
            k = (n, m) if n < m else (m, n)
            if k not in edges:
                a, c = P(n), P(m)
                inpad = any(q.IsOnLayer(layer) and (q.HitTest(V(a)) or q.HitTest(V(c)))
                            for q in self.pgrid.near(a[0], a[1], a[0], a[1]) if q.GetNetCode() == code)
                edges[k] = self.seg_ok(a, c, width, layer, code, net, via, inpad)
            return edges[k]

        best, done = {}, {}
        heap = [(0.0, n, -1, (n,)) for n in starts]
        heapq.heapify(heap)
        limit = int(reach / STEP)
        while heap:
            cost, n, d, path = heapq.heappop(heap)
            if (n, d) in done:
                continue
            done[n, d] = True
            if n not in best and len(path) > 1:
                best[n] = (cost, path, starts[path[0]])
            for k, (i, j) in enumerate(DIRS):
                turn = 0 if d < 0 else min((k - d) % 8, (d - k) % 8)
                m = (n[0] + i, n[1] + j)
                if turn > 2 or max(abs(m[0]), abs(m[1])) > limit or m in starts or (m, k) in done or not free(n, m):
                    continue
                if d < 0 and not self.angles_ok([(P(n), P(m), layer)], existing):
                    continue
                heapq.heappush(heap, (cost + STEP * math.hypot(i, j) + (0, 0.05, 0.3)[turn], m, k, path + (m,)))
        return best

    def nodes_on(self, origin, a, c, s_max):
        """grid nodes on the segment a -> c no farther than s_max from a"""
        L = norm(sub(c, a))
        out = []
        for k in range(int(min(s_max, L) / 0.005) + 1):
            s_ = k * 0.005
            q = (a[0] + (c[0] - a[0]) * s_ / L, a[1] + (c[1] - a[1]) * s_ / L)
            n = (round((q[0] - origin[0]) / STEP), round((q[1] - origin[1]) / STEP))
            m = (origin[0] + n[0] * STEP, origin[1] + n[1] * STEP)
            if pt_seg(m, a, c) < 5e-4 and norm(sub(m, q)) < 3e-3:
                out.append(n)
        return out

    def pad_nodes(self, origin, pad, layer):
        c = xy(pad.GetPosition())
        n0 = (round((c[0] - origin[0]) / STEP), round((c[1] - origin[1]) / STEP))
        return [n for n in ((n0[0] + i, n0[1] + j) for i in range(-6, 7) for j in range(-6, 7))
                if pad.GetEffectiveShape(layer).Collide(V((origin[0] + n[0] * STEP, origin[1] + n[1] * STEP)), 0)
                and norm(sub((origin[0] + n[0] * STEP, origin[1] + n[1] * STEP), c)) < 0.3]

    def clusters(self, ends):
        """the track ends grouped by shared end points (per layer): what stays joined without the via"""
        out = []
        for t, e in ends:
            qs = (xy(t.GetStart()), xy(t.GetEnd()))
            new = {"layer": t.GetLayer(), "pts": list(qs), "ends": [(t, e)]}
            for c in [c for c in out if c["layer"] == t.GetLayer() and any(norm(sub(q, w)) < 1e-3 for q in qs for w in c["pts"])]:
                new["pts"] += c["pts"]
                new["ends"] += c["ends"]
                out.remove(c)
            out.append(new)
        return out

    def groups(self, via):
        """what a moved via must reach: [(layer, width, {grid node: (track, end) to cut back there, or None})]"""
        old = xy(via.GetPosition())
        ends, pads, through = self.attached(via)
        out = []
        clusters = self.clusters(ends)
        for cl in clusters:
            layer, mine = cl["layer"], cl["ends"]
            starts = {}
            for t, e in mine:
                a = xy(t.GetStart() if e == "S" else t.GetEnd())
                c = xy(t.GetEnd() if e == "S" else t.GetStart())
                if norm(sub(c, a)) < 1e-3:
                    continue
                if len(mine) == 1:                  # one track: join anywhere on the part nothing else hangs on
                    for n in self.nodes_on(old, a, c, self.trim_limit(t, e, via)):
                        starts[n] = (t, e)
                else:                               # a junction: it stays, join anywhere on its tracks
                    for n in self.nodes_on(old, a, c, norm(sub(c, a))):
                        starts[n] = None
            w = max(t.GetWidth() for t, _ in mine) / M
            out.append((layer, w, starts))
        for pad, layer in pads:
            bb = pad.GetBoundingBox()
            out.append((layer, min(0.25, min(bb.GetWidth(), bb.GetHeight()) / M), {n: None for n in self.pad_nodes(old, pad, layer)}))
        for layer, q, w in through:
            n = (round((q[0] - old[0]) / STEP), round((q[1] - old[1]) / STEP))
            out.append((layer, min(w, 0.25), {n: None}))
        return out

    def maze_place(self, via, groups, size, gap, reach=3.0):
        """put `via` where every group reaches it; False if nowhere"""
        old = xy(via.GetPosition())
        r, dr = size / 2, via.GetDrillValue() / M / 2
        maps = []
        for layer, w, starts in groups:
            for ww in (w, 0.2, 0.15):
                if ww > w + 1e-6:
                    continue
                m = self.maze(via, layer, ww, starts, old, reach)
                if any(self.via_ok(via, (old[0] + n[0] * STEP, old[1] + n[1] * STEP), r, dr, gap) for n in m):
                    break
            maps.append((layer, ww, m))
        if not maps:
            return False
        common = set(maps[0][2]).intersection(*[set(m) for _, _, m in maps[1:]])
        for n in sorted(common, key=lambda n: (sum(m[n][0] for _, _, m in maps), n)):
            if max(m[n][0] for _, _, m in maps) > MAX_DETOUR:       # a long snake to a pin is worse than a 0.10 mm dam
                break
            p = (old[0] + n[0] * STEP, old[1] + n[1] * STEP)
            if not self.via_ok(via, p, r, dr, gap) or not self.caps_ok(via, p):
                continue
            edits, added = [], []
            for layer, w, m in maps:
                _, path, cut = m[n]
                pts = [(old[0] + q[0] * STEP, old[1] + q[1] * STEP) for q in path]
                keep = [pts[0]] + [b for a, b, c in zip(pts, pts[1:], pts[2:]) if angle(sub(b, a), sub(c, b)) > 1] + [pts[-1]]
                added += [(a, c, layer, w) for a, c in zip(keep, keep[1:])]
                if cut:
                    edits.append((cut[0], cut[1], pts[0]))
            ok = True
            for layer in LAYERS:
                mine = [(a, c, L) for a, c, L, _ in added if L == layer]
                skip = {id(t) for t, _, _ in edits}
                ex = [(xy(t.GetStart()), xy(t.GetEnd())) for t in self.grid.near(old[0] - 4, old[1] - 4, old[0] + 4, old[1] + 4)
                      if t.Type() != pcbnew.PCB_VIA_T and t.GetNetCode() == via.GetNetCode() and t.GetLayer() == layer
                      and id(t) not in skip]
                for t, end, q in edits:
                    other = xy(t.GetEnd() if end == "S" else t.GetStart())
                    if t.GetLayer() == layer and norm(sub(q, other)) > 1e-3:
                        ex.append((q, other))
                ok = ok and self.angles_ok(mine, {layer: ex})
            if ok and self.solid(via, p, r, (edits, added)):
                self.apply(via, p, size, (edits, added))
                return True
        return False

    def split(self, via, size, gap):
        """a GND / plane via shared by several pads with no room for it between them: one via per pad instead.  The old
        tracks to the old spot dangle and finalize.py removes them."""
        if via.GetNetname() not in ("GND", "+3V3S"):
            return False
        old, code = xy(via.GetPosition()), via.GetNetCode()
        ends, pads, _ = self.attached(via)
        served = [q for q, L in pads]
        for t, e in ends:
            c = V(xy(t.GetEnd() if e == "S" else t.GetStart()))
            served += [q for q in self.pgrid.near(*(xy(c) + xy(c))) if q.GetNetCode() == code and q.IsOnLayer(B)
                       and q.GetAttribute() == pcbnew.PAD_ATTRIB_SMD and q.HitTest(c) and not any(q is x for x in served)]
        if not served:
            return False
        for k, pad in reversed(list(enumerate(served))):
            v = via if k == 0 else pcbnew.PCB_VIA(self.b)
            if k:
                v.SetPosition(pad.GetPosition()); v.SetWidth(int(size * M)); v.SetDrill(via.GetDrill())
                v.SetNetCode(code); v.SetViaType(pcbnew.VIATYPE_THROUGH); v.SetLocked(via.IsLocked())
                self.b.Add(v)
            at = xy(v.GetPosition())
            starts = {n: None for n in self.pad_nodes(at, pad, B)}
            if not self.maze_place(v, [(B, 0.25, starts)], size, gap):
                if k:
                    self.b.RemoveNative(v)
                print("  split: no spot for pad %s %s" % (pad.GetParentFootprint().GetReference(), pad.GetNumber()))
                return False
            if k:
                self.vias.append(v)
                self.grid.add_box(v, v.GetBoundingBox())
        print("  split: the %s via at (%.3f, %.3f) became %d, one per pad" % (via.GetNetname(), old[0], old[1], len(served)))
        return True

    # ------------------------------------------------------------ push one straight track aside
    def jogged(self, t, delta, lo, hi, axis):
        """the straight track t (running along `axis` 0 = x, 1 = y) pushed `delta` sideways between lo and hi:
        (edits, added) with 45 degree ramps, or a joint slid along the 45 degree track it continues as; None if neither"""
        a, c = xy(t.GetStart()), xy(t.GetEnd())
        ends = sorted((("S", a), ("E", c)), key=lambda e: e[1][axis])
        level = a[1 - axis]
        mk = lambda u, v: (u, v) if axis == 0 else (v, u)                                    # noqa: E731
        d = abs(delta)
        edits, pts = [], []
        for side, (end, q) in zip((-1, 1), ends):
            edge = lo if side < 0 else hi
            if (q[axis] - edge) * side > d + 0.05:                  # room for a ramp
                pts.append([q, mk(edge + side * d, level), mk(edge, level + delta)])
                continue
            others = [(o, e) for o in self.grid.near(q[0], q[1], q[0], q[1]) for e in ("S", "E")
                      if o is not t and o.Type() != pcbnew.PCB_VIA_T and o.GetNetCode() == t.GetNetCode()
                      and o.GetLayer() == t.GetLayer() and norm(sub(xy(o.GetStart() if e == "S" else o.GetEnd()), q)) < 1e-3]
            if len(others) != 1:
                return None
            o, e = others[0]
            far = xy(o.GetEnd() if e == "S" else o.GetStart())
            du, dv = far[axis] - q[axis], far[1 - axis] - level
            if abs(dv) < 1e-3:
                return None
            joint = mk(q[axis] + du * delta / dv, level + delta)
            if du * delta / dv * du > 0 and abs(delta) >= abs(dv):  # would run past its far end
                return None
            edits.append((o, e, joint))
            pts.append([joint])
        low, high = pts
        line = low + high[::-1]
        return edits, [(u, v, t.GetLayer(), t.GetWidth() / M) for u, v in zip(line, line[1:]) if norm(sub(u, v)) > 1e-3]

    def shove(self, via, size, gap, reach=1.6):
        """a spot just outside the pad whose only obstacle is one horizontal / vertical track: jog that track aside"""
        old = xy(via.GetPosition())
        r, dr, code = size / 2, via.GetDrillValue() / M / 2, via.GetNetCode()
        ends, pads, through = self.attached(via)
        n = int(reach / 0.025)
        cands = sorted(((math.hypot(i, j) * 0.025, i, j) for i in range(-n, n + 1) for j in range(-n, n + 1)
                        if i == 0 or j == 0), key=lambda c: c)
        for d_, i, j in cands:
            p = (old[0] + i * 0.025, old[1] + j * 0.025)
            near = [t for t in self.grid.near(p[0] - 1, p[1] - 1, p[0] + 1, p[1] + 1)
                    if t.Type() != pcbnew.PCB_VIA_T and t.GetNetCode() != code]
            for t in near:
                a, c = xy(t.GetStart()), xy(t.GetEnd())
                axis = 0 if abs(a[1] - c[1]) < 1e-4 else 1 if abs(a[0] - c[0]) < 1e-4 else None
                hw = t.GetWidth() / M / 2
                if axis is None or pt_seg(p, a, c) >= r + hw + self.clearance(t, via.GetNetname(), p):
                    continue
                if not self.via_ok(via, p, r, dr, gap, skip=t) or not self.caps_ok(via, p):
                    continue
                need = r + hw + self.clearance(t, via.GetNetname(), p) + 0.001
                sign = 1 if a[1 - axis] > p[1 - axis] else -1
                delta = math.ceil((need - abs(a[1 - axis] - p[1 - axis])) / 0.05) * 0.05 * sign
                if abs(delta) > 0.6:
                    continue
                flat = need
                plan = self.jogged(t, delta, p[axis] - flat, p[axis] + flat, axis)
                if plan is None:
                    continue
                edits, added = plan
                tc, tn = t.GetNetCode(), t.GetNetname()
                if not all(self.seg_ok(u, v, w, L, tc, tn, t, False) for u, v, L, w in added):
                    continue
                if not all(self.seg_ok(q, xy(o.GetEnd() if e == "S" else o.GetStart()), o.GetWidth() / M, o.GetLayer(), tc, tn, o,
                                       False) for o, e, q in edits):
                    continue
                if any(vo_pt < r + hw + self.clearance(t, via.GetNetname(), p) - 0.002
                       for vo_pt in (pt_seg(p, u, v) for u, v, _, _ in added)):
                    continue
                before = (xy(t.GetStart()), xy(t.GetEnd()))
                saved = [(o, e, xy(o.GetStart() if e == "S" else o.GetEnd())) for o, e, _ in edits]
                first = added[0]
                t.SetStart(V(first[0])); t.SetEnd(V(first[1]))      # the track itself is the first piece
                for o, e, q in edits:
                    (o.SetStart if e == "S" else o.SetEnd)(V(q))
                back = self.reconnect(via, p, ends, pads, through)
                if back is None or not self.via_ok(via, p, r, dr, gap, skip=t) or not self.solid(via, p, r, back):
                    t.SetStart(V(before[0])); t.SetEnd(V(before[1]))
                    for o, e, q in saved:
                        (o.SetStart if e == "S" else o.SetEnd)(V(q))
                    continue
                for o in [t] + [o for o, _, _ in edits]:
                    self.grid.add_box(o, o.GetBoundingBox())
                for u, v, L, w in added[1:]:
                    s_ = pcbnew.PCB_TRACK(self.b)
                    s_.SetStart(V(u)); s_.SetEnd(V(v)); s_.SetWidth(int(round(w * M))); s_.SetLayer(L)
                    s_.SetNetCode(tc); s_.SetLocked(t.IsLocked())
                    self.b.Add(s_)
                    self.grid.add_box(s_, s_.GetBoundingBox())
                self.apply(via, p, size, back)
                print("  shove: %s pushed %.2f mm for the %s via" % (tn, abs(delta), via.GetNetname()))
                return True
        return False


def main():
    src, dst = sys.argv[1], sys.argv[2]
    bd = Board(src)
    gap, gap_min = bd.rule["gap"], bd.rule["gap_min"]
    todo = [v for v in bd.vias if bd.offending(v, gap)]
    todo.sort(key=lambda v: (v.GetPosition().x // (10 * M), v.GetPosition().y))
    print("%d vias closer than %.2f mm to an SMD pad" % (len(todo), gap))
    stats = collections.Counter()
    tiers = [("stub", 0.6, gap, 1.2), ("stub", 0.5, gap, 1.2), ("stub", 0.6, gap, 2.0), ("stub", 0.5, gap, 3.0),
             ("maze", 0.6, gap, 3.0), ("maze", 0.5, gap, 3.0), ("split", 0.6, gap, 3.0), ("split", 0.5, gap, 3.0),
             ("shove", 0.6, gap, 1.6), ("shove", 0.5, gap, 1.6),
             # only then give up part of the dam
             ("stub", 0.6, gap_min, 2.0), ("stub", 0.5, gap_min, 3.0), ("maze", 0.5, gap_min, 3.0), ("split", 0.5, gap_min, 3.0),
             ("shove", 0.5, gap_min, 1.6)]
    for how, size, g, reach in tiers:
        left = []
        for v in todo:
            if not bd.offending(v, g):
                stats["already at %.2f" % g if g < gap else "freed by a neighbour"] += 1
                continue
            s = min(size, v.GetWidth(F) / M)
            p = v.GetPosition()
            at = "(%.3f, %.3f)" % (p.x / M, p.y / M)
            if how == "stub":
                ok = bd.move(v, s, g, reach) is not None
            elif how == "maze":
                ok = bd.maze_place(v, bd.groups(v), s, g, reach)
            else:
                ok = bd.split(v, s, g) if how == "split" else bd.shove(v, s, g, reach)
            if not ok:
                left.append(v)
                continue
            stats["%s %.1f via at %.2f" % (how, s, g)] += 1
            if how != "stub" or g < gap:
                q = v.GetPosition()
                print("  %s: %s via %s -> (%.3f, %.3f), %.1f mm, dam %.2f" % (how, v.GetNetname(), at, q.x / M, q.y / M, s, g))
        todo = left
        if not todo:
            break
        print("%s, %.1f mm via, gap %.2f, within %.1f mm: %d left" % (how, size, g, reach, len(todo)), flush=True)
    for v in todo:
        p = v.GetPosition()
        print("  cannot move: %s via at (%.3f, %.3f)" % (v.GetNetname(), p.x / M, p.y / M))
    print("removed %d dead stubs" % bd.sweep())
    bd.b.Save(dst)
    print("via_off_pads: %s; %d left" % (", ".join("%s: %d" % kv for kv in sorted(stats.items())), len(todo)))


if __name__ == "__main__":
    main()
