#!/usr/bin/env python3
"""Write the 3D models KiCad's library does not have, into kicad/3d/ (needs build123d: the cad/ venv).

    <cad venv>/bin/python pcb/tools/part_models.py

Footprint frame (KiCad 3D: x right, y up, z away from the board on the footprint's side, here the underside), z = 0 = the
board's bottom face.
 * sk6812mini-e.step: the per-key LED as this board mounts it, upside down: the four flat leads are soldered at z = 0, its
   lens part (0.84 mm) goes INTO the cut-out (z < 0), the 0.94 mm below the lead plane stays under the board.  Body 3.2 x 2.8
   x 1.78 mm, leads 5.88 mm tip to tip at y = +-0.75 (OPSCO SK6812MINI-E-012 datasheet p.4); lead width and thickness are
   approximate.
 * wson-8-8x6.step: U401, Winbond W25Q01JVZEIQ (WSON-8 8 x 6 x 0.8 max, 1.27 mm pitch): body, side lands, pin-1 dot."""
import os

from build123d import Align, Box, Color, Compound, Cylinder, Location, export_step

import led_sites as LS

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "..", "kicad", "3d")
C = (Align.CENTER, Align.CENTER, Align.MIN)

body = Box(3.2, 2.8, LS.BODY_BELOW_LEADS, align=C)
body.color, body.label = Color(0.92, 0.92, 0.90), "body"
lens_case = Box(3.2, 2.8, LS.LENS_ABOVE_LEADS, align=C).moved(Location((0, 0, -LS.LENS_ABOVE_LEADS))) \
    - Cylinder(1.2, LS.LENS_ABOVE_LEADS, align=C).moved(Location((0, 0, -LS.LENS_ABOVE_LEADS)))
lens_case.color, lens_case.label = Color(0.92, 0.92, 0.90), "cup"
lens = Cylinder(1.2, LS.LENS_ABOVE_LEADS, align=C).moved(Location((0, 0, -LS.LENS_ABOVE_LEADS)))
lens.color, lens.label = Color(0.95, 0.85, 0.35), "lens"
parts = [body, lens_case, lens]
for sx in (-1, 1):
    for sy in (-1, 1):
        lead = Box(2.94 - 1.6, 0.7, 0.12, align=C).moved(Location((sx * (1.6 + 2.94) / 2, sy * LS.PAD_Y, 0)))
        lead.color, lead.label = Color(0.75, 0.75, 0.78), "lead"
        parts.append(lead)
def write(name, label, children):
    export_step(Compound(label=label, children=children), os.path.join(OUT, name), timestamp="1970-01-01T00:00:00")
    print("wrote", name)


write("sk6812mini-e.step", "SK6812MINI-E", parts)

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
