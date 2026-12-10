#!/usr/bin/env python3
"""Close what the routers leave a fraction of a millimetre to a few millimetres open (DRC "unconnected" pairs of signal nets).

    python3 tools/close_gaps.py IN.kicad_pcb OUT.kicad_pcb

For every unconnected pair KiCad reports (not GND), the net's copper is split into connected groups, and the shortest legal
bridge between two groups is drawn: from an anchor (track end, via, pad centre) of one to an anchor of the other, as a
via where they differ only in layer, or one or two octilinear pieces on a common layer, or via + pieces.  Legal = 0.15 mm
from other nets' copper and holes on the layer(s), outside cut-outs (0.3) and standoff lands, vias off SMD pads.  join_gaps.py
only does the straight same-layer case."""
import json
import math
import os
import subprocess
import sys
import tempfile

import pcbnew

M = 1e6
W, CLR, VIA_D, VIA_DRILL = 0.15, 0.15, 0.5, 0.3
src, dst = sys.argv[1], sys.argv[2]
b = pcbnew.LoadBoard(src)
F, B = pcbnew.F_Cu, pcbnew.B_Cu


def drc_unconnected(path):
    with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as t:
        out = os.path.join(t, "d.json")
        subprocess.run(["kicad-cli", "pcb", "drc", "--severity-all", "--refill-zones", "--format", "json", "-o", out, path],
                       check=True, capture_output=True)
        return json.load(open(out))["unconnected_items"]


ol = pcbnew.SHAPE_POLY_SET()
b.GetBoardPolygonOutlines(ol, True)
boxes = []
for i in range(ol.HoleCount(0)):
    h = ol.Hole(0, i)
    xs = [h.CPoint(j).x for j in range(h.PointCount())]
    ys = [h.CPoint(j).y for j in range(h.PointCount())]
    boxes.append((min(xs) - 0.3 * M, min(ys) - 0.3 * M, max(xs) + 0.3 * M, max(ys) + 0.3 * M))
stand = [f.GetPosition() for f in b.GetFootprints() if f.GetReference().startswith("H")]
pads = [p for f in b.GetFootprints() for p in f.Pads()]


def vec(p):
    return pcbnew.VECTOR2I(int(p[0]), int(p[1]))


def free(shape, layers, code, via):
    bb = shape.BBox()
    for x0, y0, x1, y1 in boxes:
        if bb.GetLeft() < x1 and bb.GetRight() > x0 and bb.GetTop() < y1 and bb.GetBottom() > y0:
            return False
    for c in stand:
        if isinstance(shape, pcbnew.SHAPE_CIRCLE):
            q = shape.GetCenter()
            d = math.hypot(q.x - c.x, q.y - c.y) - shape.GetRadius()
        else:
            a_, b_ = shape.GetSeg().A, shape.GetSeg().B
            dx, dy = b_.x - a_.x, b_.y - a_.y
            t_ = max(0.0, min(1.0, ((c.x - a_.x) * dx + (c.y - a_.y) * dy) / (dx * dx + dy * dy or 1)))
            d = math.hypot(c.x - a_.x - t_ * dx, c.y - a_.y - t_ * dy) - shape.GetWidth() / 2
        if d < 1.6 * M:
            return False
    bb.Inflate(int(1.0 * M))
    for t in b.GetTracks():
        if t.GetNetCode() == code or not t.GetBoundingBox().Intersects(bb):
            continue
        if any(t.IsOnLayer(L) for L in layers) and t.GetEffectiveShape().Collide(shape, int(CLR * M)):
            return False
    for p in pads:
        if not p.GetBoundingBox().Intersects(bb):
            continue
        own = p.GetNetCode() == code
        if p.HasHole() and not own and p.GetEffectiveHoleShape().Collide(shape, int(0.25 * M)):
            return False
        for L in layers:
            if p.IsOnLayer(L) and p.GetEffectiveShape(L).Collide(shape, int(CLR * M)) and (not own or (via and not p.HasHole())):
                return False
    return True


def anchors(item):
    c = item.GetClass()
    if c == "PCB_VIA":
        p = item.GetPosition()
        return [((p.x, p.y), (F, B))]
    if c == "PAD":
        p = item.GetPosition()
        return [((p.x, p.y), tuple(L for L in (F, B) if item.IsOnLayer(L)))]
    return [((q.x, q.y), (item.GetLayer(),)) for q in (item.GetStart(), item.GetEnd())]


def groups(code):
    items = [t for t in b.GetTracks() if t.GetNetCode() == code] + [p for p in pads if p.GetNetCode() == code]
    par = list(range(len(items)))

    def find(i):
        while par[i] != i:
            par[i] = par[par[i]]
            i = par[i]
        return i
    shapes = []
    for it in items:
        ls = (F, B) if it.GetClass() == "PCB_VIA" else (tuple(L for L in (F, B) if it.IsOnLayer(L)))
        shapes.append({L: (it.GetEffectiveShape(L) if it.GetClass() != "PCB_TRACK" else it.GetEffectiveShape()) for L in ls})
    bbs = [it.GetBoundingBox() for it in items]
    for i in range(len(items)):
        for j in range(i):
            if find(i) == find(j) or not bbs[i].Intersects(bbs[j]):
                continue
            for L in shapes[i]:
                if L in shapes[j] and shapes[i][L].Collide(shapes[j][L], 0):
                    par[find(i)] = find(j)
                    break
    out = {}
    for i, it in enumerate(items):
        out.setdefault(find(i), []).append(it)
    return list(out.values())


def octo(a, c):
    dx, dy = c[0] - a[0], c[1] - a[1]
    d = min(abs(dx), abs(dy))
    diag = (math.copysign(d, dx), math.copysign(d, dy))
    return [[a, (a[0] + diag[0], a[1] + diag[1]), c], [a, (c[0] - diag[0], c[1] - diag[1]), c], [a, (c[0], a[1]), c], [a, (a[0], c[1]), c]]


def path_free(pts, layer, code):
    return all(math.dist(p, q) < 100 or free(pcbnew.SHAPE_SEGMENT(vec(p), vec(q), int(W * M)), (layer,), code, False)
               for p, q in zip(pts, pts[1:]))


def draw(pts, layer, code):
    for p, q in zip(pts, pts[1:]):
        if math.dist(p, q) < 100:
            continue
        t = pcbnew.PCB_TRACK(b)
        t.SetStart(vec(p)); t.SetEnd(vec(q)); t.SetWidth(int(W * M)); t.SetLayer(layer); t.SetNetCode(code)
        b.Add(t)


def add_via(p, code):
    v = pcbnew.PCB_VIA(b)
    b.Add(v)
    v.SetPosition(vec(p)); v.SetWidth(int(VIA_D * M)); v.SetDrill(int(VIA_DRILL * M)); v.SetNetCode(code)


def via_free(p, code):
    return free(pcbnew.SHAPE_CIRCLE(vec(p), int(VIA_D / 2 * M)), (F, B), code, True) and not any(
        t.Type() == pcbnew.PCB_VIA_T and 0 < math.dist((t.GetPosition().x, t.GetPosition().y), p) < 0.55 * M for t in b.GetTracks())


def bridge(code, a_id, b_id):
    """join the group holding item a_id to the one holding b_id with new copper; None = already joined, False = no legal bridge"""
    gs = groups(code)
    ga = next((g for g in gs if any(it.m_Uuid.AsString() == a_id for it in g)), None)
    gb = next((g for g in gs if any(it.m_Uuid.AsString() == b_id for it in g)), None)
    if ga is None or gb is None or ga is gb:
        return None
    cands = []
    for x in (a for it in ga for a in anchors(it)):
        for y in (a for it in gb for a in anchors(it)):
            d = math.dist(x[0], y[0])
            if d < 8 * M:
                cands.append((d, x, y))
    cands.sort(key=lambda c: c[0])
    for d, (p, lp), (q, lq) in cands[:150]:
        common = [L for L in lp if L in lq]
        for L in common:
            for pts in octo(p, q):
                if path_free(pts, L, code):
                    draw(pts, L, code)
                    return True
        if not common:
            for L, other, v_at, a_, z_ in ((lp[0], lq[0], q, p, q), (lq[0], lp[0], p, q, p)):
                if not via_free(v_at, code):
                    continue
                for pts in octo(a_, z_):
                    if path_free(pts, L, code):
                        draw(pts, L, code)
                        add_via(v_at, code)
                        return True
        # via somewhere beside p, then on the other layer to q
        for L in lp:
            other = B if L == F else F
            if other not in lq:
                continue
            for r in (0.0, 0.5, 0.8, 1.2, 1.8):
                for k in range(8):
                    v = (p[0] + r * M * math.cos(k * math.pi / 4), p[1] + r * M * math.sin(k * math.pi / 4))
                    if not via_free(v, code) or not path_free([p, v], L, code):
                        continue
                    for pts in octo(v, q):
                        if path_free(pts, other, code):
                            draw([p, v], L, code)
                            draw(pts, other, code)
                            add_via(v, code)
                            return True
                    if r == 0.0:
                        break
    return False


done, left = 0, set()
for u in drc_unconnected(src):
    i, j = u["items"][:2]
    n = i["description"][i["description"].find("[") + 1:i["description"].find("]")]
    if n == "GND" or "Zone" in i["description"] + j["description"]:
        continue
    r = bridge(b.FindNet(n).GetNetCode(), i["uuid"], j["uuid"])
    if r:
        done += 1
    elif r is False:
        left.add(n)
for z in [z for z in b.Zones() if z.GetIsRuleArea() and z.GetZoneName() != "mcu_escape"]:      # router keep-outs, not part of the board
    b.Remove(z)
b.Save(dst)
print("close_gaps: %d bridges drawn; still open: %s" % (done, ", ".join(sorted(left)) or "none"))
