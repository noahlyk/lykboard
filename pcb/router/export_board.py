#!/usr/bin/env python3
"""Export a KiCad board to the JSON the Rust router reads (thin: no routing logic here, pcbnew is only the file reader).

    python3 export_board.py BOARD.kicad_pcb board.json

See README.md for the format.
"""
import json
import os
import sys

import pcbnew
from pcbnew import ToMM

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "tools"))
import check_trespass  # noqa: E402  (one source of truth for the part keep-outs: the margin and the hulls)

FCU, BCU = pcbnew.F_Cu, pcbnew.B_Cu
GROW = float(os.environ.get("CUTOUT_GROW", "0.2"))   # mm the router keeps beyond its own pad halo from a board cut-out (copper to edge 0.30)
LAYER_NAMES = {FCU: "F.Cu", BCU: "B.Cu"}


def r(v):
    return round(ToMM(v), 6)


def pt(v):
    return [r(v.x), r(v.y)]


SHAPES = {pcbnew.PAD_SHAPE_CIRCLE: "circle", pcbnew.PAD_SHAPE_RECT: "rect", pcbnew.PAD_SHAPE_OVAL: "oval",
          pcbnew.PAD_SHAPE_ROUNDRECT: "roundrect"}


def pad_shape(p):
    """True shape of a circle / rect / oval / rounded-rect pad (size is unrotated, `angle` in degrees, `r` the corner
    radius); None for anything else (the router then uses the bounding box)."""
    layer = FCU if p.IsOnLayer(FCU) else BCU
    kind = SHAPES.get(p.GetShape(layer))
    off = p.GetOffset(layer)
    if kind is None or off.x or off.y:
        return None
    size = p.GetSize(layer)
    w, h = r(size.x), r(size.y)
    rad = {"circle": min(w, h) / 2, "oval": min(w, h) / 2, "rect": 0.0}.get(kind)
    if rad is None:
        rad = r(p.GetRoundRectCornerRadius(layer))
    return {"kind": kind, "size": [w, h], "angle": round(p.GetOrientationDegrees(), 6), "r": round(rad, 6)}


def main(src, dst):
    board = pcbnew.LoadBoard(src)
    bb = board.GetBoardEdgesBoundingBox()
    outlines = pcbnew.SHAPE_POLY_SET()
    board.GetBoardPolygonOutlines(outlines, True)
    ch = outlines.Outline(0)
    out = {
        "version": 1,
        "bbox": [r(bb.GetLeft()), r(bb.GetTop()), r(bb.GetRight()), r(bb.GetBottom())],
        "outline": [pt(ch.CPoint(i)) for i in range(ch.PointCount())],
        "nets": [],
        "pads": [],
        "tracks": [],
        "vias": [],
    }
    house = check_trespass.house()
    out["keepout_margin"] = house["part_keepout_margin"]
    out["keepouts"] = [{"ref": k["ref"], "layer": k["layer"], "nets": k["codes"],
                        "hull": [[round(x, 6), round(y, 6)] for x, y in k["hull"]]}
                       for k in check_trespass.keepouts(board, house)]
    for z in board.Zones():                             # rule areas without tracks (the antenna): a keep-out for every net
        if z.GetIsRuleArea() and z.GetDoNotAllowTracks():
            o = z.Outline().Outline(0)
            hull = [pt(o.CPoint(i)) for i in range(o.PointCount())]
            out["keepouts"] += [{"ref": z.GetZoneName() or "rule area", "layer": l, "nets": [], "hull": hull} for l in ("F.Cu", "B.Cu")]
    for name, ni in board.GetNetInfo().NetsByName().items():
        out["nets"].append({"code": ni.GetNetCode(), "name": str(name)})
    for fp in board.GetFootprints():
        for p in fp.Pads():
            b = p.GetBoundingBox()
            pad = {
                "net": p.GetNetCode(),
                "ref": "%s.%s" % (fp.GetReference(), p.GetNumber()),
                "layers": [LAYER_NAMES[l] for l in (FCU, BCU) if p.IsOnLayer(l)],
                "bbox": [r(b.GetLeft()), r(b.GetTop()), r(b.GetRight()), r(b.GetBottom())],
                "pos": pt(p.GetPosition()),
                "polys": {},
            }
            for l in (FCU, BCU):
                if p.IsOnLayer(l):
                    ps = p.GetEffectivePolygon(l)
                    if ps.OutlineCount():
                        c = ps.Outline(0)
                        pad["polys"][LAYER_NAMES[l]] = [pt(c.CPoint(i)) for i in range(c.PointCount())]
            shape = pad_shape(p)
            if shape:
                pad["shape"] = shape
            if p.HasHole():
                d = p.GetDrillSize()
                pad["drill"] = [r(d.x), r(d.y)]
                if fp.GetReference().startswith("H") and p.GetNetCode() == 0:
                    # mounting hole: an M2 screw head / standoff reaches ~2.3 mm from the centre, so keep tracks and
                    # vias off the hole's edge zone: 0.5 mm of solder-mask-covered land beyond the 1.1 mm hole radius
                    # (the router adds hole_margin 0.35 on top of the radius: 2.5 / 2 + 0.35 = 1.6 mm)
                    pad["drill"] = [2.5, 2.5]
            out["pads"].append(pad)
    # board cut-outs (Edge.Cuts shapes inside the outline: the LED windows): the router reads only the first outline, so each
    # hole becomes a net-less obstacle on both layers (its bounding box; the router's pad halo is the copper-to-edge clearance)
    for i in range(outlines.HoleCount(0)):
        h = outlines.Hole(0, i)
        pts = [pt(h.CPoint(j)) for j in range(h.PointCount())]
        xs, ys = [q[0] for q in pts], [q[1] for q in pts]
        out["pads"].append({"net": 0, "ref": "CUTOUT.%d" % (i + 1), "layers": ["F.Cu", "B.Cu"],
                            "bbox": [min(xs) - GROW, min(ys) - GROW, max(xs) + GROW, max(ys) + GROW],   # grown by GROW: rounded corners, copper to edge 0.30 on top of the pad halo
                            "pos": [(min(xs) + max(xs)) / 2, (min(ys) + max(ys)) / 2],
                            "polys": {"F.Cu": pts, "B.Cu": pts}})
    for t in board.GetTracks():
        if t.Type() == pcbnew.PCB_VIA_T:
            out["vias"].append({
                "uuid": t.m_Uuid.AsString(), "net": t.GetNetCode(), "pos": pt(t.GetPosition()),
                "d": r(t.GetWidth(FCU)), "drill": r(t.GetDrill()), "locked": bool(t.IsLocked()),
            })
        else:  # tracks (an arc is approximated by its chord)
            out["tracks"].append({
                "uuid": t.m_Uuid.AsString(), "net": t.GetNetCode(), "layer": LAYER_NAMES.get(t.GetLayer(), "other"),
                "w": r(t.GetWidth()), "a": pt(t.GetStart()), "b": pt(t.GetEnd()), "locked": bool(t.IsLocked()),
            })
    with open(dst, "w") as f:
        json.dump(out, f, separators=(",", ":"))
    print("exported %d pads, %d tracks, %d vias, %d part keep-outs -> %s" % (len(out["pads"]), len(out["tracks"]), len(out["vias"]), len(out["keepouts"]), dst))


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    main(sys.argv[1], sys.argv[2])
