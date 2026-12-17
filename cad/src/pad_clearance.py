#!/usr/bin/env python3
"""Clearance of the 22 lower standoffs (hex, AF from model.STANDOFF_AF or --af) to every copper pad and mask opening on the PCB underside.

    python3 cad/src/pad_clearance.py [--af 4.0] [--limit 0.5]        (system python with pcbnew; read-only on pcb/kicad)

A metal standoff sits on the PCB bottom face: a pad (exposed copper) under its hex would be shorted to the standoff and both screws, and a part
pad closer than a print / turning tolerance is a collision risk.  For each hole both hex orientations (flats / corners along X) are measured against
every B.Cu pad (shape grown by its solder-mask margin) and the better one is reported.  Prints one line per hole whose nearest pad is under --limit."""
import math, os, sys
import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
KICAD = os.environ.get("STENO_KICAD_DIR", os.path.join(os.path.dirname(os.path.dirname(HERE)), "pcb", "kicad"))
mm = pcbnew.ToMM


def seg_dist(p, a, b):
    ax, ay, bx, by = a[0], a[1], b[0], b[1]
    dx, dy = bx - ax, by - ay
    t = 0 if dx == dy == 0 else max(0, min(1, ((p[0] - ax) * dx + (p[1] - ay) * dy) / (dx * dx + dy * dy)))
    return math.hypot(p[0] - ax - t * dx, p[1] - ay - t * dy)


def poly_dist(A, B):
    """distance between two simple polygons (0 if they overlap or touch)"""
    def inside(p, P):
        c = False
        for i in range(len(P)):
            a, b = P[i], P[(i + 1) % len(P)]
            if (a[1] > p[1]) != (b[1] > p[1]) and p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]:
                c = not c
        return c
    if any(inside(p, B) for p in A) or any(inside(p, A) for p in B):
        return 0.0
    d = 1e9
    for P, Q in ((A, B), (B, A)):
        for p in P:
            for i in range(len(Q)):
                d = min(d, seg_dist(p, Q[i], Q[(i + 1) % len(Q)]))
    return d


def circle(cx, cy, r, n=72):
    return [(cx + r * math.cos(2 * math.pi * i / n), cy + r * math.sin(2 * math.pi * i / n)) for i in range(n)]


def hexagon(cx, cy, af, rot):
    r = af / math.sqrt(3)
    return [(cx + r * math.cos(math.radians(rot + 60 * i)), cy + r * math.sin(math.radians(rot + 60 * i))) for i in range(6)]


def main():
    af, limit = 4.0, 0.5
    round_od = "--round" in sys.argv            # a round standoff of OD = --af instead of a hex
    if "--af" in sys.argv:
        af = float(sys.argv[sys.argv.index("--af") + 1])
    if "--limit" in sys.argv:
        limit = float(sys.argv[sys.argv.index("--limit") + 1])
    b = pcbnew.LoadBoard(os.path.join(KICAD, "steno.kicad_pcb"))
    pads = []
    for f in b.GetFootprints():
        for p in f.Pads():
            if not p.IsOnLayer(pcbnew.B_Cu) or p.GetAttribute() == pcbnew.PAD_ATTRIB_NPTH:
                continue
            ps = pcbnew.SHAPE_POLY_SET()
            p.TransformShapeToPolygon(ps, pcbnew.B_Cu, p.GetSolderMaskExpansion(pcbnew.B_Mask) if hasattr(p, "GetSolderMaskExpansion") else 0, 5000, pcbnew.ERROR_INSIDE)
            if ps.OutlineCount():
                o = ps.COutline(0)
                pads.append((f.GetReference(), p.GetNumber(), [(mm(o.CPoint(j).x), mm(o.CPoint(j).y)) for j in range(o.PointCount())]))
    holes = [(f.GetReference(), mm(f.GetPosition().x), mm(f.GetPosition().y)) for f in b.GetFootprints()
             if str(f.GetFPID().GetLibItemName()) == "Standoff_M2"]
    holes.sort(key=lambda h: int(h[0][1:]))
    worst = 1e9
    for ref, x, y in holes:
        best = None
        for rot in ((0,) if round_od else range(0, 60, 5)):
            H = circle(x, y, af / 2) if round_od else hexagon(x, y, af, rot)
            d, who = min((poly_dist(H, P), "%s.%s" % (r, n)) for r, n, P in pads
                         if abs(P[0][0] - x) < 12 and abs(P[0][1] - y) < 12)
            if best is None or d > best[0]:
                best = (d, who, rot)
        worst = min(worst, best[0])
        if best[0] < limit:
            print("%-4s AF %.1f rot %2d: nearest pad %s %.2f mm" % (ref, af, best[2], best[1], best[0]))
    print("AF %.1f: tightest hole-to-pad gap over %d holes = %.2f mm (%d B.Cu pads read)" % (af, len(holes), worst, len(pads)))


if __name__ == "__main__":
    main()
