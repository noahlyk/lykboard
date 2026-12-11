#!/usr/bin/env python3
"""Write the 3D models KiCad does not ship, into 3d/, from the makers' dimensions (needs build123d: the cad/ venv).

    ~/.cache/steno-cad-venv/bin/python pcb/receiver/tools/models.py

KiCad 3D frame: x right, y up (footprint -y), z away from the board, z = 0 = the board face the part is on."""
import os

from build123d import Align, Box, Color, Compound, Location, export_step

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "3d")


def box(x1, x2, y1, y2, z1, z2, color, label):
    b = Box(x2 - x1, y2 - y1, z2 - z1, align=(Align.MIN, Align.MIN, Align.MIN)).moved(Location((x1, y1, z1)))
    b.color, b.label = Color(*color), label
    return b


def write(name, label, children):
    export_step(Compound(label=label, children=children), os.path.join(OUT, name), timestamp="1970-01-01T00:00:00")
    print("wrote", name)


GREEN, METAL, BLACK, WHITE = (0.05, 0.3, 0.12), (0.75, 0.75, 0.78), (0.1, 0.1, 0.1), (0.9, 0.9, 0.85)

# E73-2G4M08S1C: 13 x 18 x 3.0 overall; antenna at footprint +y = model -y
write("e73-2g4m08s1c.step", "E73-2G4M08S1C", [
    box(-6.5, 6.5, -9, 9, 0, 0.8, GREEN, "module board"),
    box(-5.1, 5.1, -4.6, 7.6, 0.8, 3.0, METAL, "shield can"),
    box(-3.8, 3.8, -8.3, -6.6, 0.8, 1.8, WHITE, "ceramic antenna"),
])
# TYPE-C-31-G-03: origin on the anchor pads, board edge at footprint y = -1.25 (model +1.25), shell 0.95 below the top face
write("type-c-31-g-03.step", "TYPE-C-31-G-03", [
    box(-4.175, 4.175, 1.25, 12.5, -0.95, 1.45, METAL, "shell"),
    box(-5.05, 5.05, -0.75, 1.25, 0.0, 0.3, METAL, "anchor ears"),
    box(-4.1, 4.1, -1.1, 1.25, 0.0, 0.9, BLACK, "terminal block"),
])
