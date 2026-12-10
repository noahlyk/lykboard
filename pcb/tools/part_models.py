#!/usr/bin/env python3
"""Write the 3D model KiCad's library does not have, into kicad/3d/ (needs build123d: the cad/ venv).

    <cad venv>/bin/python pcb/tools/part_models.py

Footprint frame (KiCad 3D: x right, y up, z away from the board on the footprint's side, here the underside), z = 0 = the
board's bottom face.
 * wson-8-8x6.step: U401, Winbond W25Q01JVZEIQ (WSON-8 8 x 6 x 0.8 max, 1.27 mm pitch): body, side lands, pin-1 dot."""
import os

from build123d import Align, Box, Color, Compound, Cylinder, Location, export_step

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "..", "kicad", "3d")
C = (Align.CENTER, Align.CENTER, Align.MIN)

def write(name, label, children):
    export_step(Compound(label=label, children=children), os.path.join(OUT, name), timestamp="1970-01-01T00:00:00")
    print("wrote", name)


dot = Cylinder(0.35, 0.02, align=C).moved(Location((-3.0, 2.0, 0.8)))
dot.color, dot.label = Color(0.85, 0.85, 0.85), "pin 1"
wson = Box(8.0, 6.0, 0.75, align=C).moved(Location((0, 0, 0.05)))
wson.color, wson.label = Color(0.12, 0.12, 0.12), "body"
lands = [dot, wson]
for sx in (-1, 1):
    for y in (-1.905, -0.635, 0.635, 1.905):
        land = Box(0.55, 0.4, 0.05, align=C).moved(Location((sx * 3.725, y, 0)))
        land.color, land.label = Color(0.75, 0.75, 0.78), "land"
        lands.append(land)
write("wson-8-8x6.step", "WSON-8 8x6", lands)
