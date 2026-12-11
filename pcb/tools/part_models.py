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


def block(label, x0, y0, x1, y1, z0, z1, rgb):
    """box from footprint coordinates (x right, y DOWN) to the 3D frame (y up)"""
    b = Box(x1 - x0, y1 - y0, z1 - z0, align=C).moved(Location(((x0 + x1) / 2, -(y0 + y1) / 2, z0)))
    b.color, b.label = Color(*rgb), label
    return b


# Ebyte E73-2G4M08S1C (user manual section 3: 13 x 18 x 3.0 mm): carrier board, shield can, ceramic antenna at +y
write("e73-2g4m08s1c.step", "E73-2G4M08S1C", [
    block("board", -6.5, -9.0, 6.5, 9.0, 0.0, 1.0, (0.08, 0.2, 0.1)),
    block("shield", -5.0, -7.5, 5.0, 4.9, 1.0, 3.0, (0.75, 0.75, 0.78)),
    block("antenna", -4.0, 6.3, 4.0, 8.0, 1.0, 2.2, (0.9, 0.9, 0.85))])
# XKB5858-Z-F (drawing X-XKB5858-Z-F: body 5.8 wide x 5.1 deep x 5.8 high, plunger 5.1 past the front face, here released)
write("xkb5858-z-f.step", "XKB5858-Z-F", [
    block("body", -2.9, -2.55, 2.9, 2.55, 0.0, 5.8, (0.1, 0.1, 0.12)),
    block("guide", -1.8, -4.75, 1.8, -2.55, 1.4, 4.4, (0.2, 0.2, 0.22)),
    block("plunger", -1.2, -7.65, 1.2, -4.75, 1.9, 3.9, (0.85, 0.85, 0.85))])

# J700: JST PH 2-pin right angle SMD (S2B-PH-SM4-TB land; KiCad ships no model for the SMD version): 7.9 x 7.6 x 5.5 body,
# mouth at the footprint's +y end (the mounting-pad side), two pins out of the back
write("ph-s2b-sm.step", "PH S2B SMD", [
    block("back", -3.95, -3.2, 3.95, -1.6, 0.0, 5.5, (0.93, 0.92, 0.86)),
    block("floor", -3.95, -1.6, 3.95, 4.4, 0.0, 1.0, (0.93, 0.92, 0.86)),
    block("roof", -3.95, -1.6, 3.95, 4.4, 4.5, 5.5, (0.93, 0.92, 0.86)),
    block("left", -3.95, -1.6, -3.0, 4.4, 1.0, 4.5, (0.93, 0.92, 0.86)),
    block("right", 3.0, -1.6, 3.95, 4.4, 1.0, 4.5, (0.93, 0.92, 0.86)),
    block("pin 1", -1.25, -4.4, -0.75, -3.2, 0.0, 0.5, (0.75, 0.75, 0.78)),
    block("pin 2", 0.75, -4.4, 1.25, -3.2, 0.0, 0.5, (0.75, 0.75, 0.78)),
    block("tab 1", -3.95, 1.9, -2.9, 3.9, -0.01, 0.4, (0.75, 0.75, 0.78)),
    block("tab 2", 2.9, 1.9, 3.95, 3.9, -0.01, 0.4, (0.75, 0.75, 0.78))])
# TH700: MF52 leaded bead (epoxy drop about 2.5 x 3.5) on its two leads, bent away from the board towards the cell
write("ntc-mf52.step", "NTC MF52", [
    block("lead 1", -1.55, -0.2, -1.15, 0.2, 0.0, 3.0, (0.75, 0.75, 0.78)),
    block("lead 2", 1.15, -0.2, 1.55, 0.2, 0.0, 3.0, (0.75, 0.75, 0.78)),
    block("bar 1", -1.35, -0.2, -0.5, 0.2, 2.6, 3.0, (0.75, 0.75, 0.78)),
    block("bar 2", 0.5, -0.2, 1.35, 0.2, 2.6, 3.0, (0.75, 0.75, 0.78)),
    block("bead", -1.25, -1.75, 1.25, 1.75, 2.8, 4.0, (0.08, 0.08, 0.1))])
