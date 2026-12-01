#!/usr/bin/env python3
"""A copy of the board for looking at, not for the fab: the keyboard as it will be built, in KiCad's 3D viewer.

    python3 pcb/tools/showcase.py [--out pcb/kicad/steno-showcase.kicad_pcb]
    kicad pcb/kicad/steno-showcase.kicad_pcb       (View > 3D Viewer; File > Export > STEP / Render also work)

Adds three footprints at the front-left corner of the PCB box, each carrying one model from pcb/kicad/3d/ (made by cad/src/kicad_models.py):
PLATE (top plate + glue guide), CASE (tray + tape) and HARDWARE (standoffs, spacers, screws, feet).  Each is excluded from the BOM and the
position files and sits on no copper.  To hide one in the viewer: select it, Properties > 3D Models > untick Show (the case is off by
default: it hides the underside parts).  The standoff footprints' own models are removed here (the HARDWARE model has them, rotated as built).
The real board (steno.kicad_pcb) is not touched and nothing from this file goes to the fab."""
import argparse
import os

import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
KICAD = os.path.join(os.path.dirname(HERE), "kicad")
KX0, KY1 = 40.000, 172.764                  # the CAD frame's origin on the board (printed by cad/src/kicad_models.py)
PARTS = (("PLATE", "showcase-plate.step", True), ("CASE", "showcase-case.step", False), ("HARDWARE", "showcase-hardware.step", True))


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--in", dest="src", default=os.path.join(KICAD, "steno.kicad_pcb"))
    ap.add_argument("--out", default=os.path.join(KICAD, "steno-showcase.kicad_pcb"))
    a = ap.parse_args()
    b = pcbnew.LoadBoard(a.src)
    for f in b.GetFootprints():
        if str(f.GetFPID().GetLibItemName()) == "Standoff_M2":
            f.Models().clear()
    for ref, step, shown in PARTS:
        fp = pcbnew.FOOTPRINT(b)
        fp.SetFPID(pcbnew.LIB_ID("steno_fp", "SHOWCASE_" + ref))
        fp.SetReference(ref)
        fp.SetValue("3D only")
        fp.Reference().SetVisible(False)
        fp.Value().SetVisible(False)
        fp.SetPosition(pcbnew.VECTOR2I(pcbnew.FromMM(KX0), pcbnew.FromMM(KY1)))
        fp.SetAttributes(pcbnew.FP_EXCLUDE_FROM_BOM | pcbnew.FP_EXCLUDE_FROM_POS_FILES | pcbnew.FP_BOARD_ONLY)
        m = pcbnew.FP_3DMODEL()
        m.m_Filename = "${KIPRJMOD}/3d/" + step
        m.m_Show = shown
        fp.Add3DModel(m)
        b.Add(fp)
    b.Save(a.out)
    print("showcase board ->", a.out)


if __name__ == "__main__":
    main()
