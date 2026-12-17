#!/usr/bin/env python3
"""Read the real board and plate geometry out of the KiCad files (system python3 with pcbnew).

    python3 cad/src/extract.py OUT.json

Writes everything the CAD needs in KiCad board millimetres (x right, y down): edge outlines,
holes, switch footprints, the USB-C connector, and every bottom-side footprint's courtyard polygon.
build.py converts to CAD coordinates.  Read-only on pcb/: nothing is written there.
"""
import json, math, os, sys
import pcbnew

SRC = os.path.dirname(os.path.abspath(__file__))
HERE = os.path.dirname(SRC)                      # cad/ (params.json, step/, stl/, renders/, out/)
ROOT = os.path.dirname(HERE)
KICAD = os.environ.get("STENO_KICAD_DIR", os.path.join(ROOT, "pcb", "kicad"))      # a scratch copy while pcb/ is regenerated
mm = pcbnew.ToMM


def poly_pts(sps):
    out = []
    for i in range(sps.OutlineCount()):
        o = sps.COutline(i)
        out.append([(mm(o.CPoint(j).x), mm(o.CPoint(j).y)) for j in range(o.PointCount())])
    return out


def edge_outline(board):
    """Edge.Cuts as one closed polygon (lines; arcs flattened to 0.5 um, not KiCad's default 5 um, so the polygon's
    bounding box and the case cavity match the true arcs of the STEP bodies within check.py's 1 um)."""
    board.GetDesignSettings().m_MaxError = 500           # nm, in memory only (the board is not saved)
    sps = pcbnew.SHAPE_POLY_SET()
    ok = board.GetBoardPolygonOutlines(sps, True)
    assert ok, "board outline is not closed"
    outer = []
    holes = []
    for i in range(sps.OutlineCount()):
        o = sps.COutline(i)
        outer.append([(mm(o.CPoint(j).x), mm(o.CPoint(j).y)) for j in range(o.PointCount())])
        for h in range(sps.HoleCount(i)):
            hh = sps.CHole(i, h)
            holes.append([(mm(hh.CPoint(j).x), mm(hh.CPoint(j).y)) for j in range(hh.PointCount())])
    assert len(outer) == 1, "expected one outline, got %d" % len(outer)
    return outer[0], holes


def footprint_holes(fp):
    out = []
    for p in fp.Pads():
        if p.HasHole():
            pos = p.GetPosition()
            out.append(dict(x=mm(pos.x), y=mm(pos.y), dx=mm(p.GetDrillSize().x), dy=mm(p.GetDrillSize().y),
                            num=p.GetNumber(), npth=p.GetAttribute() == pcbnew.PAD_ATTRIB_NPTH))
    return out


def layer_bbox(fp, layer):
    xs, ys = [], []
    for g in fp.GraphicalItems():
        if g.GetLayer() == layer and isinstance(g, pcbnew.PCB_SHAPE):
            bb = g.GetBoundingBox()
            xs += [mm(bb.GetLeft()), mm(bb.GetRight())]
            ys += [mm(bb.GetTop()), mm(bb.GetBottom())]
    return (min(xs), min(ys), max(xs), max(ys)) if xs else None


def board_data(path, with_parts):
    b = pcbnew.LoadBoard(path)
    outline, cut_holes = edge_outline(b)
    d = dict(file=os.path.relpath(path, ROOT), thickness=mm(b.GetDesignSettings().GetBoardThickness()),
             copper_layers=b.GetCopperLayerCount(),
             outline=outline, outline_holes=cut_holes, standoffs=[], switches=[], parts=[])
    for fp in b.GetFootprints():
        ref = fp.GetReference()
        name = str(fp.GetFPID().GetLibItemName())
        pos = fp.GetPosition()
        side = "B" if fp.IsFlipped() else "F"
        rec = dict(ref=ref, fp=name, x=mm(pos.x), y=mm(pos.y), rot=fp.GetOrientationDegrees(), side=side)
        if name.startswith("Standoff"):
            h = footprint_holes(fp)
            assert len(h) == 1, ref
            d["standoffs"].append(dict(ref=ref, x=h[0]["x"], y=h[0]["y"], drill=h[0]["dx"]))
            continue
        if not with_parts:
            continue
        if name.startswith("SW_") and ref != "SW700":          # SW700 is the power switch, not a key
            rec["holes"] = footprint_holes(fp)
            d["switches"].append(rec)
            continue
        crt = fp.GetCourtyard(pcbnew.B_CrtYd if side == "B" else pcbnew.F_CrtYd)
        rec["courtyard"] = poly_pts(crt)
        rec["dnp"] = bool(fp.IsDNP())
        rec["holes"] = footprint_holes(fp)
        if ref.startswith("J1"):
            rec["fab_bbox"] = layer_bbox(fp, pcbnew.B_Fab if side == "B" else pcbnew.F_Fab)
        d["parts"].append(rec)
    d["standoffs"].sort(key=lambda s: int(s["ref"][1:]))
    if with_parts:                       # copper pads on the underside near each standoff hole (a metal standoff must stay off them)
        near = []
        for fp in b.GetFootprints():
            for p in fp.Pads():
                if not p.IsOnLayer(pcbnew.B_Cu) or p.GetAttribute() == pcbnew.PAD_ATTRIB_NPTH:
                    continue
                ps = pcbnew.SHAPE_POLY_SET()
                p.TransformShapeToPolygon(ps, pcbnew.B_Cu, 0, 5000, pcbnew.ERROR_INSIDE)
                if ps.OutlineCount():
                    o = ps.COutline(0)
                    near.append(("%s.%s" % (fp.GetReference(), p.GetNumber()), [(mm(o.CPoint(j).x), mm(o.CPoint(j).y)) for j in range(o.PointCount())]))
        for s in d["standoffs"]:
            s["pads"] = [dict(name=n, pts=pts) for n, pts in near if min(math.hypot(q[0] - s["x"], q[1] - s["y"]) for q in pts) < 7.0]
    return d


if __name__ == "__main__":
    out = sys.argv[1]
    data = dict(board=board_data(os.path.join(KICAD, "steno.kicad_pcb"), True),
                plate=board_data(os.path.join(KICAD, "plate.kicad_pcb"), False),
                layout=json.load(open(os.environ.get("STENO_LAYOUT_JSON", os.path.join(ROOT, "pcb", "layout.json")))),
                case_outline=json.load(open(os.path.join(KICAD, "plate-outline.json"))),
                placement_wireless=json.load(open(os.path.join(ROOT, "pcb", "tools", "placement.json")))["wireless"])
    import hashlib, re as _re
    sha = lambda f: hashlib.sha256(open(os.path.join(KICAD, f), "rb").read()).hexdigest()           # noqa: E731
    txt = open(os.path.join(KICAD, "steno.kicad_pcb")).read()
    data["source"] = {"files": {f: sha(f) for f in ("steno.kicad_pcb", "plate.kicad_pcb", "plate-outline.json")},
                      "footprints": {"total": len(_re.findall(r'^\t\(footprint "', txt, _re.M)),
                                     "bottom": len(_re.findall(r'^\t\(footprint "[^"]*"\s*\n\t\t\(layer "B\.Cu"\)', txt, _re.M))}}
    # key-area origin (layout.json coordinates) in KiCad mm: SW1 sits on key R1C1
    r1 = next(s for s in data["board"]["switches"] if s["ref"] == "SW1")
    k1 = next(k for k in data["layout"]["keys"] if k["id"] == "R1C1")
    data["case_outline"]["origin"] = [r1["x"] - k1["x"], r1["y"] - k1["y"]]
    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    json.dump(data, open(out, "w"), indent=1)
    b = data["board"]
    print("extract: board %d outline pts, %d standoffs, %d switches, %d parts; plate %d outline pts, %d holes, %d standoffs"
          % (len(b["outline"]), len(b["standoffs"]), len(b["switches"]), len(b["parts"]),
             len(data["plate"]["outline"]), len(data["plate"]["outline_holes"]), len(data["plate"]["standoffs"])))
