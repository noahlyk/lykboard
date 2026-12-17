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


# ---- rev C parts, built from the makers' drawings (this folder is the only place their models live: the board file is locked) ----
from build123d import Axis, fillet

STEEL, DARK, GREYB, IVORY, SILVER = (0.78, 0.79, 0.82), (0.10, 0.10, 0.11), (0.22, 0.22, 0.24), (0.93, 0.92, 0.86), (0.74, 0.74, 0.77)


def bx(label, x0, x1, y0, y1, z0, z1, rgb, r=0.0, axis=None):
    """box in the 3D frame (x right, y up = footprint -y, z away from the board face), optional fillet r on the edges along `axis`"""
    b = Box(x1 - x0, y1 - y0, z1 - z0, align=C).moved(Location(((x0 + x1) / 2, (y0 + y1) / 2, z0)))
    if r:
        b = fillet(b.edges().filter_by(axis) if axis else b.edges(), r)
    b.color, b.label = Color(*rgb), label
    return b


# XKB5858-Z-F, drawing X-XKB5858-Z-F rev A1 (LCSC C780036): body 5.80 x 5.10 x 5.80, bushing 3.60 x 3.00, plunger 2.00 high with two grooves,
# 5.10 from the body front to the tip (bushing 2.45 + plunger 2.65, the split scaled off the drawing), four gull-wing terminals 1.0 wide
# (9.40 across the feet), pads 2.0 x 1.0 at x +-4.0.  The two NC legs 5 / 6 are NOT modelled: the board has no pads for them (clipped).
# Frame: footprint origin = body centre, plunger towards +y here (footprint -y), board face z = 0, plunger axis z = 2.9.
def xkb5858():
    kids = [bx("body", -2.9, 2.9, -2.55, 2.55, 0.0, 5.8, DARK, 0.3, Axis.Y)]
    kids.append(bx("rear window", -1.9, 1.9, -2.55, -2.40, 0.7, 5.1, GREYB))
    kids.append(bx("front cover rim", -2.9, 2.9, 1.5, 2.55, 0.0, 5.8, (0.14, 0.14, 0.15), 0.3, Axis.Y))
    kids.append(bx("bushing", -1.8, 1.8, 2.55, 5.0, 1.4, 4.4, GREYB, 0.3, Axis.Y))
    pl = bx("plunger", -1.0, 1.0, 5.0, 7.65, 1.9, 3.9, (0.93, 0.93, 0.93), 0.2, Axis.Y)
    for y in (5.9, 6.9):
        pl -= Box(2.2, 0.3, 2.2, align=C).moved(Location((0, y, 1.8))) - Box(2.2, 0.3, 1.7, align=C).moved(Location((0, y, 2.05)))
    pl.color, pl.label = Color(0.93, 0.93, 0.93), "plunger"
    kids.append(pl)
    for sx in (-1, 1):
        for y in (0.35, -1.65):                              # footprint y -0.35 / +1.65
            x0, x1 = sorted((sx * 2.9, sx * 3.5))
            kids.append(bx("terminal arm", x0, x1, y - 0.5, y + 0.5, 0.85, 1.05, SILVER))
            x0, x1 = sorted((sx * 3.4, sx * 3.6))
            kids.append(bx("terminal riser", x0, x1, y - 0.5, y + 0.5, 0.0, 1.05, SILVER))
            x0, x1 = sorted((sx * 3.4, sx * 4.7))
            kids.append(bx("terminal foot", x0, x1, y - 0.5, y + 0.5, 0.0, 0.2, SILVER))
    write("xkb5858-z-f.step", "XKB5858-Z-F", kids)


# JST S2B-PH-SM4-TB (side entry, SMD, 2 circuits, 2.00 pitch): body 7.9 x 7.6 (KiCad's fab outline, JST drawing), 5.5 high, open at the +y mouth;
# 1.0 deep floor, a 6.3 wide cavity with a roof, two tin pins on the 2.0 pitch standing in the cavity, two hold-down tabs (mounting pads MP).
# Frame: footprint origin = pad-row centre; footprint y down, the mouth is at footprint +y (3D here: y = -footprint y, so the mouth is at 3D -y).
def ph_s2b():
    kids = []
    H = 5.5
    body = bx("housing", -3.95, 3.95, -4.4, 3.2, 0.0, H, IVORY, 0.15, Axis.Z)
    body -= Box(6.3, 6.0, 3.9, align=C).moved(Location((0, -4.4 + 3.0 - 0.01, 0.8)))          # the cavity, open at the mouth (3D y = -4.4)
    body -= Box(3.6, 3.4, 0.7, align=C).moved(Location((0, 1.5, 4.5)))                        # roof relief (guide slot over the cavity)
    body.color, body.label = Color(*IVORY), "housing"
    kids.append(body)
    for sx in (-1, 1):
        kids.append(bx("pin", sx * 1.0 - 0.25, sx * 1.0 + 0.25, -1.8, 2.85, 1.2, 1.7, SILVER, 0.0))   # contact blade in the cavity
        kids.append(bx("pin tail", sx * 1.0 - 0.25, sx * 1.0 + 0.25, 2.2, 3.7, 0.0, 0.3, SILVER))     # tail out of the back to the pad (footprint y -2.85)
        kids.append(bx("pin riser", sx * 1.0 - 0.25, sx * 1.0 + 0.25, 2.85, 3.15, 0.0, 1.7, SILVER))
        kids.append(bx("hold-down tab", sx * 3.35 - 0.75, sx * 3.35 + 0.75, -4.4, -1.5, 0.0, 0.3, SILVER))   # MP pads at footprint y +2.9, 1.5 x 3.4
        kids.append(bx("hold-down tab riser", sx * 3.95 - 0.1, sx * 3.95 + 0.1, -3.9, -2.0, 0.0, 2.3, SILVER))
    write("ph-s2b-sm.step", "JST S2B-PH-SM4-TB", kids)


# Ebyte E73-2G4M08S1C (user manual: 13 x 18 x 3.0): carrier laminate 13 x 18 x 0.8 with 28 castellated edge pads (1.8 x 0.8, KiCad footprint),
# shield can 10.0 x 11.6 over the module, ceramic chip antenna and its feed pad at the +y (footprint) end; the antenna strip is copper-free.
# Frame: footprint origin = module centre, antenna at footprint +y = 3D -y, z = 0 the board face the module hangs on.
def e73():
    kids = [bx("module laminate", -6.5, 6.5, -9.0, 9.0, 0.0, 0.8, (0.06, 0.26, 0.12))]
    import re
    t = open(os.path.join(HERE, "..", "kicad", "steno_fp.pretty", "E73-2G4M08S1C_EdgePads.kicad_mod")).read()
    for n, kind, shape, x, y, w, h in re.findall(r'\(pad "(\w+)" (\w+) (\w+)\s*\(at ([-\d.]+) ([-\d.]+)\)\s*\(size ([-\d.]+) ([-\d.]+)\)', t):
        x, y, w, h = float(x), -float(y), float(w), float(h)
        sx = 1 if x > 0 else -1
        x0, x1 = sorted((x - w / 2, x + w / 2))
        kids.append(bx("castellation " + n, max(x0, -6.5), min(x1, 6.5), max(y - h / 2, -9.0), min(y + h / 2, 9.0), 0.0, 0.8, GOLD))
    can = bx("shield can", -5.0, 5.0, -5.5, 6.1, 0.8, 3.0, STEEL, 0.3, Axis.Z)
    can -= bx("can top relief", -4.4, 4.4, -4.9, 5.5, 2.85, 3.1, STEEL)
    can.color, can.label = Color(*STEEL), "shield can"
    kids.append(can)
    kids.append(bx("antenna feed trace", -1.0, 1.0, -6.4, -5.6, 0.8, 0.85, GOLD))
    ant = bx("ceramic antenna", -3.6, 3.6, -8.0, -6.4, 0.8, 1.9, (0.88, 0.86, 0.80))
    kids.append(ant)
    for sx in (-1, 1):
        kids.append(bx("antenna termination", 3.0 if sx > 0 else -3.6, 3.6 if sx > 0 else -3.0, -8.0, -6.4, 0.8, 1.95, SILVER))
    write("e73-2g4m08s1c.step", "E73-2G4M08S1C", kids)


GOLD = (0.85, 0.70, 0.20)
xkb5858()
ph_s2b()
e73()
