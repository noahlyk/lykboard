#!/usr/bin/env python3
"""Consolidated assembly STEP for SolidCraft: cad/step/lykboard-assembly-sc.step  (the full-detail per-part cad/step/lykboard-assembly.step stays the
source for every check; this file is only for looking at / animating the model in SolidCraft).

    ~/.cache/steno-cad-venv/bin/python cad/src/sc_fuse.py [OUT.step]        # needs the model (about 45 s) and then the unions

Why: SolidCraft's cost is bodies (one per solid) and joints.  The detailed STEP is ~1170 bodies / 114 components and needs ~1000 joints (a rigid
group of 856 static parts).  A body is one connected solid; a solid with two separate lumps is rejected by SolidCraft ("nonpositive mass"), so
disjoint parts cannot be merged into one body.  What CAN be merged is parts that touch: they are unioned (OCC boolean, geometry and tessellation
untouched; nothing is simplified).  Bodies made here:

  key <id> (76, MOVERS)   stem + keycap, one body per key, slider "Travel <id>"
  Power button cap        mover
  dongle shell, dongle PCB + parts (+ plug)   the dongle sub-assembly, one slider "Eject dongle"
  keyboard PCB            board + every underside part + the 76 LEDs + J1 + the rev C parts + the 76 switch housings (they all sit on the board)
  case tray               case + feet + tape
  top plate               plate + glue guide
  standoff stack <n> (22) standoff + spacer + washer + both screws of one hole (the screws tie them together)
  battery                 cell

The price: a body has ONE colour, so the clear switch tops, the teal switch bases and the small parts take the colour of the body they are fused
into (the geometry stays).  Everything else static is grounded: no per-part rigid joints."""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from build123d import Compound, Location, Shape  # noqa: E402
from OCP.BOPAlgo import BOPAlgo_GlueShift  # noqa: E402
from OCP.BRepAlgoAPI import BRepAlgoAPI_Fuse  # noqa: E402
from OCP.TopTools import TopTools_ListOfShape  # noqa: E402

import model as M  # noqa: E402
import stepasm  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
CAD = os.path.dirname(HERE)


def located(p):
    """[(shape, piece colour)] of a part with every placement applied"""
    pieces = list(zip(p["split"], p["split_colors"])) if p.get("split") else [(p.get("real", p["shape"]), p["color"])]
    out = []
    for shp, col in pieces:
        for loc in (p["locs"] if p["locs"] is not None else [None]):
            out.append((shp.moved(loc) if loc is not None else shp, col))
    return out


def fuse(shapes):
    """union of touching / overlapping solids -> list of solids (each a connected body); disjoint ones stay separate bodies"""
    shapes = [s for s in shapes if s is not None]
    if len(shapes) == 1:
        return shapes[0].solids()
    a, tools = TopTools_ListOfShape(), TopTools_ListOfShape()
    a.Append(shapes[0].wrapped)
    for s in shapes[1:]:
        tools.Append(s.wrapped)
    f = BRepAlgoAPI_Fuse()
    f.SetArguments(a)
    f.SetTools(tools)
    f.SetRunParallel(True)
    f.SetNonDestructive(True)
    f.SetGlue(BOPAlgo_GlueShift)
    f.Build()
    if f.HasErrors():
        return None
    return Shape.cast(f.Shape()).solids()


def main():
    out_path = sys.argv[1] if len(sys.argv) > 1 else os.path.join(CAD, "step", "lykboard-assembly-sc.step")
    m = M.Model().build()
    keyid = {k["ref"]: k["id"] for k in m.keys}
    by = {}
    for p in m.parts:
        by.setdefault(p["group"], []).append(p)

    def shapes(*groups):
        return [s for g in groups for p in by.get(g, []) for s, _ in located(p)]

    bodies = []                                    # (name, colour, [solids], kind)  kind: mover / static

    def add(name, col, sol, kind="static"):
        if sol is None:
            print("FUSE FAILED:", name)
            return False
        n = 0
        for s in sol:
            n += 1
            bodies.append((name if len(sol) == 1 else "%s %d" % (name, n), col, s, kind))
        print("%-34s %4d body(ies)" % (name, len(sol)))
        return True
    # keys: stem + cap fused per key
    stems, caps = by["stem"][0], by["cap"][0]
    refs = stems["refs"]
    for i, ref in enumerate(refs):
        ss = stems["shape"].moved(stems["locs"][i])
        cc = caps["shape"].moved(caps["locs"][i])
        add("key " + keyid[ref], caps["color"], fuse([ss, cc]), "mover")
    for p in by.get("button_cap", []):
        add("Power button cap", p["color"], p["shape"].solids(), "mover")
    # dongle
    for p in by.get("receiver", []):
        if p.get("split"):
            names = p["split_names"]
            shell = [s for n, s in zip(names, p["split"]) if n.startswith("shell")]
            rest = [s for n, s in zip(names, p["split"]) if not n.startswith("shell")]
            add("dongle shell", p["color"], fuse(shell), "mover")
            add("dongle PCB and parts", M.COLORS["pcb"], fuse([s for s in rest]), "mover")
    # keyboard PCB: everything that sits on the board
    pcb_pieces = shapes("pcb", "part", "usb", "usb_tail", "power_sw", "batt_conn", "radio", "switch")
    add("keyboard PCB", by["pcb"][0]["color"], fuse(pcb_pieces))
    add("case tray", by["case"][0]["color"], fuse(shapes("case", "foot", "tape")))
    add("top plate", by["plate"][0]["color"], fuse(shapes("plate", "guide")))
    hw = shapes("standoff", "spacer", "washer", "screw_top", "screw_bottom")
    add("standoff stack", by["standoff"][0]["color"], fuse(hw))
    add("battery", by["cell"][0]["color"], by["cell"][0]["shape"].solids())
    # write the STEP: one component per body, named and coloured
    from OCP.TDocStd import TDocStd_Document
    from OCP.TCollection import TCollection_ExtendedString
    from OCP.TopLoc import TopLoc_Location
    from OCP.XCAFDoc import XCAFDoc_DocumentTool
    from OCP.STEPCAFControl import STEPCAFControl_Writer
    from OCP.STEPControl import STEPControl_AsIs
    from OCP.Interface import Interface_Static
    from OCP.IFSelect import IFSelect_RetDone
    doc = TDocStd_Document(TCollection_ExtendedString("XmlOcaf"))
    st = XCAFDoc_DocumentTool.ShapeTool_s(doc.Main())
    ct = XCAFDoc_DocumentTool.ColorTool_s(doc.Main())
    root = st.NewShape()
    stepasm._name(root, "lykboard (consolidated for SolidCraft)")
    from OCP.Quantity import Quantity_Color, Quantity_ColorRGBA, Quantity_TOC_RGB
    from OCP.XCAFDoc import XCAFDoc_ColorType
    for name, col, solid, kind in bodies:
        proto = st.AddShape(solid.wrapped, False)
        stepasm._name(proto, name)
        if len(col) == 4:
            ct.SetColor(proto, Quantity_ColorRGBA(Quantity_Color(*col[:3], Quantity_TOC_RGB), col[3]), XCAFDoc_ColorType.XCAFDoc_ColorSurf)
        else:
            ct.SetColor(proto, Quantity_Color(*col, Quantity_TOC_RGB), XCAFDoc_ColorType.XCAFDoc_ColorSurf)
        comp = st.AddComponent(root, proto, TopLoc_Location())
        stepasm._name(comp, name)
    st.UpdateAssemblies()
    w = STEPCAFControl_Writer()
    w.SetNameMode(True)
    w.SetColorMode(True)
    Interface_Static.SetCVal_s("write.step.schema", "AP214IS")
    assert w.Transfer(doc, STEPControl_AsIs)
    assert w.Write(out_path) == IFSelect_RetDone
    stepasm.fix_timestamp(out_path)
    print("%d bodies written to %s (%.1f MB)" % (len(bodies), out_path, os.path.getsize(out_path) / 1e6))


if __name__ == "__main__":
    main()
