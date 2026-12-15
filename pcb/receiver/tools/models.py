#!/usr/bin/env python3
"""Write the 3D models KiCad does not ship, into 3d/, from the makers' dimensions (needs build123d: the cad/ venv).

    ~/.cache/steno-cad-venv/bin/python pcb/receiver/tools/models.py

KiCad 3D frame: x right, y up (footprint -y), z away from the board, z = 0 = the board face the part is on."""
import os

from build123d import Align, Axis, Box, Color, Compound, Cylinder, Location, export_step

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "3d")


def box(x1, x2, y1, y2, z1, z2, color, label):
    b = Box(x2 - x1, y2 - y1, z2 - z1, align=(Align.MIN, Align.MIN, Align.MIN)).moved(Location((x1, y1, z1)))
    b.color, b.label = Color(*color), label
    return b


def write(name, label, children):
    export_step(Compound(label=label, children=children), os.path.join(OUT, name), timestamp="1970-01-01T00:00:00")
    print("wrote", name)


GOLD = (0.85, 0.7, 0.2)
GREEN, METAL, BLACK, WHITE = (0.05, 0.3, 0.12), (0.6, 0.62, 0.66), (0.1, 0.1, 0.1), (0.9, 0.9, 0.85)

# E73-2G4M08S1C: 13 x 18 x 3.0 overall; antenna at footprint +y = model -y
write("e73-2g4m08s1c.step", "E73-2G4M08S1C", [
    box(-6.5, 6.5, -9, 9, 0, 0.8, GREEN, "module board"),
    box(-5.1, 5.1, -4.6, 7.6, 0.8, 3.0, METAL, "shield can"),
    box(-3.8, 3.8, -8.3, -6.6, 0.8, 1.8, WHITE, "ceramic antenna"),
])

def oval_y(w, h, y1, y2, zc):
    """stadium cross-section w x h centred on (0, zc), extruded along y from y1 to y2"""
    n = y2 - y1
    body = Box(w - h, h, n, align=(Align.CENTER, Align.CENTER, Align.MIN))
    for sx in (-1, 1):
        body += Cylinder(h / 2, n, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(Location((sx * (w - h) / 2, 0, 0)))
    body = body.rotate(Axis.X, -90)                # z (length) -> +y, local y -> z
    return body.moved(Location((0, y1, zc)))


# TYPE-C-31-G-03 (HRO drawing, LCSC C840338, "TYPE-C-31-G-03.pdf"): right-angle male USB-C, 12 contacts.
# Frame: origin on the anchor pads, board top face z = 0, board edge at y = +1.25 (model y = -footprint y), tip at y = 12.5.
# Shell: 8.25 x 2.40 oval, 0.15 steel, sunk 0.95 below the board top (z -0.95 .. 1.45), 10.07 long from the tip; black housing behind it
# (7.0 wide) with the 12 contact tails (0.3 x 1.0, 0.5 pitch) at y = -0.45; four stake ears: two 1.3 x 2.1 at x = +-4.7 and two 0.5 x 1.2
# at x = +-3.575 (drawing: 10.10 across the big ears, 13.60 tip to rear tail, 11.25 tip to board edge).
def plug():
    kids = []
    W, H, T = 8.25, 2.40, 0.15
    zc = 0.25                                   # shell centre height: -0.95 .. 1.45
    outer = oval_y(W, H, 2.43, 12.5, zc)
    inner = oval_y(W - 2 * T, H - 2 * T, 2.43, 12.5, zc)
    tube = outer - inner
    tube.color, tube.label = Color(*METAL), "shell"
    kids.append(tube)
    kids.append(box(-3.4, 3.4, 2.43, 7.85, zc - 0.6, zc + 0.6, BLACK, "insulator in the tube (4.65 deep, rear)"))
    kids.append(box(-3.4, 3.4, 1.25, 2.43, zc - 0.9, zc + 0.9, BLACK, "housing beyond the board edge"))
    kids.append(box(-3.5, 3.5, -0.6, 1.25, 0.12, 1.45, BLACK, "housing over the board (top flush with the shell top, drawing side view)"))
    kids.append(box(-4.0, 4.0, 0.75, 2.43, 1.30, 1.45, METAL, "shell top plate to the shoulder (11.75 from the tip)"))
    for i in range(12):
        x = -2.75 + 0.5 * i
        kids.append(box(x - 0.15, x + 0.15, -0.95, 0.05, 0.0, 0.1, GOLD, f"tail {i + 1}"))
    for sx in (-1, 1):
        kids.append(box(sx * 4.05 if sx > 0 else -5.05, 5.05 if sx > 0 else -4.05, -1.05, 1.05, 0.0, 0.2, METAL, "stake ear (big)"))
        kids.append(box(sx * 4.0 if sx > 0 else -4.15, 4.15 if sx > 0 else -4.0, -1.05, 1.05, 0.0, 1.45, METAL, "shoulder"))
        x1, x2 = sorted((sx * 3.325, sx * 3.825))
        kids.append(box(x1, x2, -0.15, 1.05, 0.0, 0.2, METAL, "stake ear (small)"))
    write("type-c-31-g-03.step", "TYPE-C-31-G-03", kids)


# BC840M (Fanstel BC840/M/E datasheet v1.00 p. 10): 7.0 x 12.02, antenna block 10.0 x 4.85. Outline, pad grid and the 1.5 overall
# height are from the drawing; the shield can is NOT drawn there: its size is an estimate. Frame: pad-grid centre, model y = -footprint y.
def bc840m():
    kids = []
    lam = box(-3.46, 3.54, -3.15, 4.02, 0.05, 0.85, GREEN, "laminate")
    lam += box(-6.46, 3.54, 4.02, 8.87, 0.05, 0.85, GREEN, "laminate antenna block")
    lam.color, lam.label = Color(*GREEN), "laminate"
    kids.append(lam)
    kids.append(box(-3.2, 3.3, -2.95, 3.85, 0.85, 1.5, (0.5, 0.52, 0.56), "shield can (size estimated)"))
    kids.append(box(-6.2, 3.3, 4.2, 8.7, 0.85, 0.9, WHITE, "antenna trace area"))
    for c in range(8):
        for r in range(8):
            p = Cylinder(0.15, 0.05, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(Location(((c - 3.5) * 0.8, -(r - 3.5) * 0.8, 0)))
            p.color, p.label = Color(*GOLD), f"pad {'ABCDEFGH'[c]}{r}"
            kids.append(p)
    write("bc840m.step", "BC840M", kids)


GOLD = (0.85, 0.7, 0.2)
plug()
bc840m()
