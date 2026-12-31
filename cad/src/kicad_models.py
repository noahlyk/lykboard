#!/usr/bin/env python3
"""Coloured 3D models for KiCad's 3D viewer, written into pcb/kicad/3d/ from the same CAD model as the assembly STEP.

    python3 cad/src/kicad_models.py          (needs the build123d venv, see cad/README.md; reads cad/step/lykboard-assembly.step, so run
                                              `make cad` first; about 20 s, 1 GB)

Per-switch models sit in the switch's own frame (KiCad places them with the footprint, turned like the footprint):
    gateron-lp-jade.step   clear top over teal base (from the datasheet drawing: no manufacturer model exists)
    stem.step              white stem
    cap.step               black keycap
    standoff-m2.step       the lower hex standoff (the footprints' own M2 hole)
and three whole-keyboard models in the CAD frame (origin = front-left corner of the PCB box, Y toward the back), meant for a
footprint at that corner (pcb/tools/showcase.py):
    showcase-plate.step    top plate and its glue guide
    showcase-case.step     case tray and tape
    showcase-hardware.step standoffs, spacers, screws, feet
Colours are written into the STEP (KiCad's viewer reads them)."""
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
from build123d import Color, Compound, Location, export_step, import_step  # noqa: E402
import model as M  # noqa: E402            (only its COLORS: the model itself is not rebuilt)

OUT = os.path.join(ROOT, "pcb", "kicad", "3d")


ASSEMBLY = os.path.join(ROOT, "cad", "step", "lykboard-assembly.step")


def write(path, kids, name):
    """one STEP, every piece in its own colour (build123d writes the colours); reproducible time stamp"""
    full = os.path.join(OUT, path)
    export_step(Compound(children=kids, label=name), full)
    txt = open(full, newline="").read()
    txt = re.sub(r"(FILE_NAME\('[^']*',\s*')[^']*(')", lambda m: m.group(1) + "1970-01-01T00:00:00" + m.group(2), txt, count=1)
    open(full, "w", newline="").write(txt)
    print("wrote", path, "(%d pieces)" % len(kids))


def paint(shape, colour):
    shape.color = Color(*M.COLORS[colour])
    return shape


def unplaced(shape):
    """an instance of the assembly back at the origin of its own frame, keeping its height (stems, caps and standoffs carry their z
    in the placement, not in the geometry)"""
    z = shape.location.position.Z
    return shape.moved(shape.location.inverse()).moved(Location((0, 0, z)))


def main():
    tree = {c.label: c for c in import_step(ASSEMBLY).children}
    os.makedirs(OUT, exist_ok=True)
    sw = tree["Switches"].children
    top = next(x for x in sw if x.label.startswith("switch_top"))
    base = next(x for x in sw if x.label.startswith("switch_base"))
    write("gateron-lp-jade.step", [paint(unplaced(base), "switch"), paint(unplaced(top), "switch_top")], "gateron-lp-jade")
    kc = {c.label: c for c in tree["Keycaps"].children}
    write("stem.step", [paint(unplaced(kc["Stems"].children[0]), "stem")], "stem")
    write("cap.step", [paint(unplaced(kc["Caps"].children[0]), "cap")], "cap")
    mount = {c.label: c for c in tree["Mounting"].children}
    write("standoff-m2.step", [paint(unplaced(mount["Standoffs"].children[0]), "standoff")], "standoff-m2")
    plate = {c.label: c for c in tree["Top_plate"].children}
    write("showcase-plate.step", [paint(plate["plate"], "plate"), paint(plate["guide"], "guide")], "plate")
    case = {c.label: c for c in tree["Case"].children}
    write("showcase-case.step", [paint(case["case"], "case")] + ([paint(case["tape"], "tape")] if "tape" in case else []), "case")      # no tape since 2026-12-29 (TAPE_T 0)
    hw = []
    for label, colour in (("Standoffs", "standoff"), ("Spacers", "spacer"), ("Washers", "washer"), ("Screws__top_", "screw"), ("Screws__bottom_", "screw")):
        if label in mount:                                    # no washers since the one-piece printed spacer (WASHER_T 0)
            hw += [paint(x, colour) for x in mount[label].children]
    hw += [paint(x, "foot") for x in case["Feet"].children]
    write("showcase-hardware.step", hw, "hardware")


if __name__ == "__main__":
    main()
