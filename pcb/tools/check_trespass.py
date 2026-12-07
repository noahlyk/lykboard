#!/usr/bin/env python3
"""No-trespassing audit: what may pass a 2-pad part it does not belong to.

    python3 tools/check_trespass.py [--pcb kicad/steno.kicad_pcb] [--list] [--strict]

A mask-covered track MAY run between or beside the pads of a passive (owner, 2026-12-07: a via hop to avoid it is worse than
the hop's absence).  What is still a finding (numbers in pcb/fab_spec.json "house": part_keepout_margin, part_keepout_refs,
part_keepout_groups, part_keepout_group_gap):
 * Tracks: a foreign track whose copper edge comes closer than `part_keepout_margin` (0.2 mm) to any pad of the part on that
   layer (house clearance is 0.15; 0.2 leaves a mask web and room for the solder fillet).
 * Sensitive nets (SENSITIVE: the USB pair, the QSPI bus, the crystals) may not run between the pads at all: for them the
   keepout is the CONVEX HULL of the part's pad copper grown by the margin.
 * Vias: no foreign via inside that grown hull (a via between the pads sits under the part, next to both joints).
 * Groups of single-pad test pads (copper within `part_keepout_group_gap`, 1.0 mm): one hull, tracks kept out as before
   (their gaps are probed and soldered by hand).
Which parts: footprints whose reference letters are in `part_keepout_refs` (R, C, D, LED, FB, F, L, PP, JP) with 2 or more
pads on the layer.  Parts of 3 or more pads are left to DRC.  The part's own nets may enter; the other copper layer is not
covered.  Exception (not for the hull core): a track segment with an end inside a pad of its own net on that layer is
escaping that pad.  The Rust router (router/export_board.py, `keepouts()`) still keeps whole hulls clear: it is stricter.
Findings are grouped per (part, layer, net, kind).  Exit 1 on any finding; one summary line.  --list prints every finding
with coordinates; the optional pcb/audit_known.json key "trespass" lists known ones as "REF NET" (they do not fail unless --strict)."""
import argparse
import json
import math
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbq  # noqa: E402
from pcbq import pcbnew, M  # noqa: E402

LAYERS = ("F.Cu", "B.Cu")
SENSITIVE = re.compile(r"^(USB_D|QSPI_|HSE|BRAIN_X)")     # these never pass between the pads of a foreign part


def house(path=None):
    with open(path or os.path.join(pcbq.PCB_DIR, "fab_spec.json")) as f:
        return json.load(f)["house"]


# ---------------------------------------------------------------- geometry (mm)
def hull(points):
    """convex hull (monotone chain), counter-clockwise, no repeated first point"""
    pts = sorted(set((round(x, 6), round(y, 6)) for x, y in points))
    if len(pts) <= 2:
        return pts

    def cross(o, a, b):
        return (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
    lo, up = [], []
    for p in pts:
        while len(lo) >= 2 and cross(lo[-2], lo[-1], p) <= 0:
            lo.pop()
        lo.append(p)
    for p in reversed(pts):
        while len(up) >= 2 and cross(up[-2], up[-1], p) <= 0:
            up.pop()
        up.append(p)
    return lo[:-1] + up[:-1]


def inside(poly, p):
    """point in convex polygon (counter-clockwise), border included"""
    n = len(poly)
    if n < 3:
        return False
    for i in range(n):
        a, b = poly[i], poly[(i + 1) % n]
        if (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]) < -1e-9:
            return False
    return True


def _pt_seg(p, a, b):
    dx, dy = b[0] - a[0], b[1] - a[1]
    L2 = dx * dx + dy * dy
    u = 0.0 if L2 == 0 else max(0.0, min(1.0, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / L2))
    return math.hypot(p[0] - a[0] - u * dx, p[1] - a[1] - u * dy)


def _crosses(a, b, c, d):
    def o(p, q, r):
        return (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
    return o(a, b, c) * o(a, b, d) < 0 and o(c, d, a) * o(c, d, b) < 0


def seg_hull_dist(a, b, poly):
    """distance between the segment ab and a convex polygon (0 when they touch or overlap), mm"""
    if len(poly) == 1:
        return _pt_seg(poly[0], a, b)
    if len(poly) == 2:
        edges = [(poly[0], poly[1])]
    else:
        if inside(poly, a) or inside(poly, b):
            return 0.0
        edges = [(poly[i], poly[(i + 1) % len(poly)]) for i in range(len(poly))]
    best = math.inf
    for c, d in edges:
        if _crosses(a, b, c, d):
            return 0.0
        best = min(best, _pt_seg(a, c, d), _pt_seg(b, c, d), _pt_seg(c, a, b), _pt_seg(d, a, b))
    return best


def nearest_on_hull(a, b, poly):
    """the point of the segment ab closest to the polygon (for the report coordinates)"""
    best, bp = math.inf, a
    n = max(1, int(math.hypot(b[0] - a[0], b[1] - a[1]) / 0.05))
    for i in range(n + 1):
        p = (a[0] + (b[0] - a[0]) * i / n, a[1] + (b[1] - a[1]) * i / n)
        d = seg_hull_dist(p, p, poly)
        if d < best:
            best, bp = d, p
    return bp


# ---------------------------------------------------------------- keepouts
def _prefix(ref):
    m = re.match(r"[A-Za-z]+", ref)
    return m.group(0) if m else ""


def _pad_points(p, layer):
    ps = p.GetEffectivePolygon(layer)
    pts = []
    for i in range(ps.OutlineCount()):
        c = ps.Outline(i)
        pts += [(c.CPoint(j).x / M, c.CPoint(j).y / M) for j in range(c.PointCount())]
    return pts


def pad_gap(a, c, pads):
    """distance (mm) from the segment a-c to the nearest of the pad polygons"""
    return min(seg_hull_dist(a, c, p) for p in pads)


def keepouts(b, h=None):
    """[{ref, layer, nets, codes, hull}] one per part / test-pad group and copper layer; hull = convex hull of the pad copper, mm
    (the keepout is that hull grown by h["part_keepout_margin"]); `nets` / `codes` = names / net codes of the pads' nets (unnamed dropped)"""
    h = h or house()
    refs, groups = set(h["part_keepout_refs"]), set(h["part_keepout_groups"])
    out = []
    singles = {l: [] for l in LAYERS}
    for f in b.GetFootprints():
        pre = _prefix(f.GetReference())
        for lname in LAYERS:
            layer = b.GetLayerID(lname)
            pads = [p for p in f.Pads() if p.IsOnLayer(layer)]
            if pre in refs and len(pads) >= 2:
                pts = [q for p in pads for q in _pad_points(p, layer)]
                out.append({"ref": f.GetReference(), "layer": lname, "nets": sorted({p.GetNetname() for p in pads if p.GetNetname()}),
                            "codes": sorted({p.GetNetCode() for p in pads if p.GetNetCode()}), "hull": hull(pts),
                            "pads": [hull(_pad_points(p, layer)) for p in pads]})
            elif pre in groups and pads:
                singles[lname].append((f.GetReference(), pads))
    gap = h["part_keepout_group_gap"]
    for lname, items in singles.items():
        layer = b.GetLayerID(lname)
        polys = [(ref, [q for p in pads for q in _pad_points(p, layer)], pads) for ref, pads in items]
        parent = list(range(len(polys)))

        def find(i):
            while parent[i] != i:
                parent[i] = parent[parent[i]]
                i = parent[i]
            return i
        for i in range(len(polys)):
            for j in range(i + 1, len(polys)):
                hi, hj = hull(polys[i][1]), hull(polys[j][1])
                if min(seg_hull_dist(hj[k], hj[(k + 1) % len(hj)], hi) for k in range(len(hj))) < gap:
                    parent[find(i)] = find(j)
        comp = {}
        for i in range(len(polys)):
            comp.setdefault(find(i), []).append(polys[i])
        for members in comp.values():
            if len(members) < 2:
                continue
            pts = [q for m in members for q in m[1]]
            out.append({"ref": "+".join(sorted(m[0] for m in members)), "layer": lname,
                        "nets": sorted({p.GetNetname() for m in members for p in m[2] if p.GetNetname()}),
                        "codes": sorted({p.GetNetCode() for m in members for p in m[2] if p.GetNetCode()}), "hull": hull(pts)})
    return out


# ---------------------------------------------------------------- findings
def _escapes(t, pads_by_net, layer):
    """does the track have an end inside a pad of its own net on this layer"""
    for q in pads_by_net.get(t.GetNetname(), ()):
        if not q.IsOnLayer(layer):
            continue
        sh = q.GetEffectiveShape(layer)
        for pt in (t.GetStart(), t.GetEnd()):
            if sh.Collide(pt, 0):
                return True
    return False


def scan(b, h=None, kos=None):
    """yields (keepout, item, kind 'track'|'via', zone 'core'|'ring', gap mm, (x, y)) for every foreign track segment / via
    that breaks a keepout (the exception of the module docstring applied); gap = copper edge to hull, 0 when overlapping"""
    h = h or house()
    margin = h["part_keepout_margin"]
    kos = kos if kos is not None else keepouts(b, h)
    segs, vias = pcbq.tracks(b)
    pads_by_net = pcbq.by_net(pcbq.all_pads(b))
    for ko in kos:
        poly = ko["hull"]
        xs, ys = [p[0] for p in poly], [p[1] for p in poly]
        x0, x1, y0, y1 = min(xs) - margin, max(xs) + margin, min(ys) - margin, max(ys) + margin
        layer = b.GetLayerID(ko["layer"])
        for t in segs:
            if t.GetLayer() != layer or t.GetNetname() in ko["nets"]:
                continue
            a, c = (t.GetStart().x / M, t.GetStart().y / M), (t.GetEnd().x / M, t.GetEnd().y / M)
            hw = t.GetWidth() / M / 2
            if max(a[0], c[0]) + hw < x0 or min(a[0], c[0]) - hw > x1 or max(a[1], c[1]) + hw < y0 or min(a[1], c[1]) - hw > y1:
                continue
            gap = seg_hull_dist(a, c, poly) - hw
            if gap >= margin - 1e-6:
                continue
            if "pads" in ko and not SENSITIVE.match(t.GetNetname()):         # a passive: only closeness to a pad counts
                gap = pad_gap(a, c, ko["pads"]) - hw
                if gap >= margin - 1e-6 or (gap > 1e-6 and _escapes(t, pads_by_net, layer)):
                    continue
                yield ko, t, "track", "core" if gap <= 1e-6 else "ring", max(gap, 0.0), nearest_on_hull(a, c, poly)
                continue
            core = gap <= 1e-6
            if not core and _escapes(t, pads_by_net, layer):
                continue
            yield ko, t, "track", "core" if core else "ring", max(gap, 0.0), nearest_on_hull(a, c, poly)
        for v in vias:
            if v.GetNetname() in ko["nets"]:
                continue
            p = (v.GetPosition().x / M, v.GetPosition().y / M)
            r = v.GetWidth(layer) / M / 2
            if p[0] + r < x0 or p[0] - r > x1 or p[1] + r < y0 or p[1] - r > y1:
                continue
            gap = seg_hull_dist(p, p, poly) - r
            if gap < margin - 1e-6:
                yield ko, v, "via", "core" if gap <= 1e-6 else "ring", max(gap, 0.0), p


def trespassers(b, h=None, kos=None):
    """[{ref, layer, net, kind 'track'|'via', zone 'core'|'ring', x, y, gap}] findings, merged per (ref, layer, net, kind,
    zone) keeping the worst (smallest) gap"""
    found = {}
    for ko, item, kind, zone, gap, xy in scan(b, h, kos):
        k = (ko["ref"], ko["layer"], item.GetNetname(), kind, zone)
        if k not in found or gap < found[k]["gap"]:
            found[k] = {"ref": ko["ref"], "layer": ko["layer"], "net": item.GetNetname(), "kind": kind, "zone": zone,
                        "x": round(xy[0], 3), "y": round(xy[1], 3), "gap": round(gap, 3)}
    return sorted(found.values(), key=lambda f: (f["net"], f["ref"], f["layer"], f["kind"]))


def known_list():
    return set(pcbq.known("trespass", "findings", []) or [])


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=pcbq.DEFAULT_PCB)
    ap.add_argument("--list", action="store_true", help="print every finding with coordinates")
    ap.add_argument("--strict", action="store_true", help="ignore the known list in audit_known.json")
    a = ap.parse_args()
    b = pcbq.load(a.pcb)
    h = house()
    kos = keepouts(b, h)
    fs = trespassers(b, h, kos)
    kn = set() if a.strict else known_list()
    new = [f for f in fs if "%s %s" % (f["ref"], f["net"]) not in kn]
    def line(f):
        return "%s %s on %s (%s, %s): copper edge %.3f mm from the part's pads, at (%.2f, %.2f)%s" % (
            f["net"], f["kind"], f["ref"], f["layer"], f["zone"], f["gap"], f["x"], f["y"],
            " [known]" if "%s %s" % (f["ref"], f["net"]) in kn else "")
    pcbq.finish("trespass", [line(f) for f in (fs if a.list else new)] if (a.list or new) else [],
                "%d trespassers (%d keepouts, margin %.2f mm, %d known)" % (
                    len(new), len(kos), h["part_keepout_margin"], len(fs) - len(new)), limit=10 ** 6 if a.list else 12)


if __name__ == "__main__":
    main()
