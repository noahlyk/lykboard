#!/usr/bin/env python3
"""Write the three footprints KiCad does not ship (rx.pretty/), from the makers' drawings.

BC840M (Fanstel BC840/M/E datasheet v1.00, p. 10, "BC840M mechanical drawings, top view"): 7.0 x 12.02 mm L-shaped module, 64 LGA
pads on an 8 x 8 matrix, 0.8 mm pitch, 0.3 mm round, first column 0.66 mm and last row 0.35 mm from the body edge; body 7.17
long, the antenna block (10.0 wide, 4.85 long) beyond it. The drawing is a top (see-through) view, used as the plan view of
the footprint without mirroring: **to confirm against Fanstel's EV-BC840M Gerbers before any fab**. Pad names are the
drawing's (A0 .. H7: letter = column, digit = row from the antenna side). Local frame: origin = centre of the pad grid,
antenna toward -y (the drawing's top).

E73-2G4M08S1C: Ebyte datasheet (v2.4, LCSC C356849) ch. 3: 13 x 18 mm, 1.27 mm castellations. Only the castellated pads
are footprinted; the inner LGA row (12-24 even, 28-42 even) carries no signal this board uses and cannot be reached with
an iron. Local frame: origin = module centre, antenna toward +y.
TYPE-C-31-G-03: HRO drawing (LCSC C840338), "recommended PCB layout". Local frame: origin = centre of the two big anchor
pads, plug toward -y, board edge at y = -1.25."""
import os

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "rx.pretty")


def pad(num, x, y, w, h):
    return (f'  (pad "{num}" smd rect (at {x:.3f} {y:.3f}) (size {w:.3f} {h:.3f}) '
            f'(layers "F.Cu" "F.Mask" "F.Paste"))\n')


def line(x1, y1, x2, y2, layer, width=0.12):
    return f'  (fp_line (start {x1:.3f} {y1:.3f}) (end {x2:.3f} {y2:.3f}) (stroke (width {width}) (type solid)) (layer "{layer}"))\n'


def rect(x1, y1, x2, y2, layer, width):
    return (line(x1, y1, x2, y1, layer, width) + line(x2, y1, x2, y2, layer, width)
            + line(x2, y2, x1, y2, layer, width) + line(x1, y2, x1, y1, layer, width))


def footprint(name, descr, body, model):
    text = (f'(footprint "{name}"\n  (version 20241229)\n  (generator "receiver_footprints")\n  (layer "F.Cu")\n'
            f'  (descr "{descr}")\n  (attr smd)\n'
            f'  (property "Reference" "REF**" (at 0 0 0) (layer "F.Fab") (effects (font (size 1 1) (thickness 0.15))))\n'
            f'  (property "Value" "{name}" (at 0 1.5 0) (layer "F.Fab") (hide yes) (effects (font (size 1 1) (thickness 0.15))))\n'
            + body +
            f'  (model "${{KIPRJMOD}}/3d/{model}" (offset (xyz 0 0 0)) (scale (xyz 1 1 1)) (rotate (xyz 0 0 0)))\n)\n')
    with open(os.path.join(OUT, name + ".kicad_mod"), "w") as f:
        f.write(text)


def e73():
    b = ""
    for n in range(1, 11):                                   # right side, pin 10 at the top
        b += pad(n, 6.25, -6.4 + (10 - n) * 1.27, 1.5, 0.8)
    for n in range(11, 26, 2):                               # top row
        b += pad(n, 4.44 - 1.27 * (n - 11) / 2, -8.75, 0.8, 1.5)
    for i, n in enumerate([26, 27, 29, 31, 33, 35, 37, 39, 41, 43]):     # left side
        b += pad(n, -6.25, -6.4 + i * 1.27, 1.5, 0.8)
    b += rect(-6.5, -9, 6.5, 9, "F.Fab", 0.1)
    b += rect(-3.8, 6.6, 3.8, 8.3, "F.Fab", 0.1)             # ceramic antenna
    b += line(-6.5, 5.9, -6.5, 8.4, "F.SilkS") + line(6.5, 5.9, 6.5, 8.4, "F.SilkS")
    b += rect(-7.25, -9.75, 7.25, 9.0, "F.CrtYd", 0.05)
    footprint("E73-2G4M08S1C", "Ebyte nRF52840 module 13x18, castellated pads only", b, "e73-2g4m08s1c.step")


def bc840m():
    b = ""
    for c in range(8):
        for r in range(8):
            b += (f'  (pad "{"ABCDEFGH"[c]}{r}" smd circle (at {(c - 3.5) * 0.8:.3f} {(r - 3.5) * 0.8:.3f}) (size 0.300 0.300) '
                  f'(layers "F.Cu" "F.Mask" "F.Paste"))\n')
    x0, x1, y0, y1 = -3.46, 3.54, -4.02, 3.15              # body 7.0 x 7.17 carrying the pads
    b += rect(x0, y0, x1, y1, "F.Fab", 0.1)
    b += rect(-6.46, -8.87, x1, y0, "F.Fab", 0.1)           # antenna block 10.0 x 4.85 (no copper under it: it hangs off the board)
    b += rect(x0 - 0.25, y0 - 0.25, x1 + 0.25, y1 + 0.25, "F.CrtYd", 0.05)
    b += line(-3.0, -3.3, -2.6, -3.3, "F.Fab") + line(-3.0, -3.3, -3.0, -2.9, "F.Fab")   # pin A0 corner marker
    footprint("BC840M", "Fanstel BC840M nRF52840 module 7.0 x 12.02, 64 LGA pads 0.8 mm pitch 0.3 mm round", b, "bc840m.step")


def plug():
    b = ""
    order = ["A1", "A2", "A3", "A4", "B12", "B11", "B10", "B9", "A5", "A6", "A7", "A12"]
    for i, n in enumerate(order):
        b += pad(n, -2.75 + 0.5 * i, 0.45, 0.3, 1.0)
    for x in (-4.7, 4.7):
        b += pad("S1", x, 0.0, 1.3, 2.1)
    for x in (-3.575, 3.575):
        b += pad("S1", x, -0.45, 0.5, 1.2)
    b += rect(-4.175, -12.5, 4.175, -1.25, "F.Fab", 0.1)     # shell beyond the board edge
    b += line(-5.05, -1.25, 5.05, -1.25, "Dwgs.User", 0.1)
    b += rect(-5.5, -1.2, 5.5, 1.2, "F.CrtYd", 0.05)
    footprint("USB_C_Plug_HRO_TYPE-C-31-G-03", "HRO right-angle USB-C male, edge sink 0.95 mm", b, "type-c-31-g-03.step")


os.makedirs(OUT, exist_ok=True)
e73()
bc840m()
plug()
