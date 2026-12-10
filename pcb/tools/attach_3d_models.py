#!/usr/bin/env python3
"""Give the custom footprints a 3D model so KiCad's 3D viewer shows the whole board: the switch (built from Gateron's dimensioned datasheet drawing,
no manufacturer STEP exists) with its stem and keycap, the M2 standoffs and the reverse-mounted per-key LEDs (KiCad's model).  The standard parts already carry KiCad's own models (pcb/tools/fetch_3d_models.sh downloads them).

    python3 pcb/tools/attach_3d_models.py [--in BOARD] [--out BOARD]      (default: edits pcb/kicad/steno.kicad_pcb in place)
Also called by generate.py, so a regenerated board has them too."""
import argparse, os, sys
import pcbnew

MODELS = {"SW_PLACEHOLDER_GateronLP_Magnetic": ("${KIPRJMOD}/3d/gateron-lp-jade.step", "${KIPRJMOD}/3d/stem.step", "${KIPRJMOD}/3d/cap.step"),
          "Standoff_M2": ("${KIPRJMOD}/3d/standoff-m2.step",),
          "LED_SK6812MINI-E_ThroughBoard": ("${KICAD10_3DMODEL_DIR}/LED_SMD.3dshapes/LED_SK6812MINI-E_3.2x2.8mm_P1.5mm_ReverseMount.step",),   # KiCad's own
          "WSON-8-1EP_8x6mm_P1.27mm_EP3.4x4.3mm_HandSolder": ("${KIPRJMOD}/3d/wson-8-8x6.step",)}      # tools/part_models.py
REPLACE = ("WSON-8-1EP_8x6mm_P1.27mm_EP3.4x4.3mm_HandSolder",)     # the library footprint names a model KiCad does not ship


def attach(board):
    n = 0
    for f in board.GetFootprints():
        if str(f.GetFPID().GetLibItemName()) in REPLACE:
            f.Models().clear()
        for path in MODELS.get(str(f.GetFPID().GetLibItemName()), ()):
            if not any(m.m_Filename == path for m in f.Models()):
                m = pcbnew.FP_3DMODEL()
                m.m_Filename = path
                f.Add3DModel(m)
                n += 1
    return n


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    root = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "kicad", "steno.kicad_pcb")
    ap.add_argument("--in", dest="src", default=root)
    ap.add_argument("--out", default=None)
    a = ap.parse_args()
    b = pcbnew.LoadBoard(a.src)
    n = attach(b)
    b.Save(a.out or a.src)
    print("attached %d models" % n)


if __name__ == "__main__":
    main()
