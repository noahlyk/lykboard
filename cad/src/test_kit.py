#!/usr/bin/env python3
"""First-article test kit: small, cheap prints that prove every fit BEFORE the big order (docs/manufacturing-package/test-kit/README.md).

    ~/.cache/steno-cad-venv/bin/python cad/src/test_kit.py [OUTDIR]      # default OUTDIR = docs/manufacturing-package/test-kit (+ cad/fab/test-kit)
    RX_LATCH=pushpush ... test_kit.py                                     # the push-push pocket piece instead of the click-arm one

Writes STEP + STL for: calibration coupons (pegs / holes / tongues / slots at 0.10 .. 0.25 per side, free-standing fins 0.5 .. 1.5, pins,
engraved grooves), a case-wall slice with the USB-C funnel, one with the power-button dish and bore, the lap joint (left + right piece), and the
dongle pocket corner (slot, roof, latch arm or push-push seat, mouth, scoop).  The dongle shell halves, the three caps and the push-push carrier
+ slot piece are the real parts and are copied by fab_package.py.  Needs the model (about 45 s)."""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from build123d import Align, Box, Cylinder, Location, export_step, export_stl  # noqa: E402

import model as M  # noqa: E402
import wireless as W  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))

CLEARANCES = (0.10, 0.15, 0.20, 0.25)          # per side


def bx(x0, x1, y0, y1, z0, z1):
    return Box(x1 - x0, y1 - y0, z1 - z0, align=(Align.MIN,) * 3).moved(Location((x0, y0, z0)))


def cyl(x, y, z0, z1, d):
    return Cylinder(d / 2, z1 - z0, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(Location((x, y, z0)))


def coupon_a():
    """pegs, tongues, fins, pins and engraved grooves on a 2.0 plate (print flat)"""
    p = bx(0, 76, 0, 44, 0, 2.0)
    for i, c in enumerate(CLEARANCES):                     # round pegs dia 3.0 (the hole is 3.0 + 2c) and 8 x 2.0 tongues (the slot is 2.0 + 2c)
        p += cyl(8 + 18 * i, 7, 2.0, 5.0, 3.0)
        p += bx(8 + 18 * i - 4, 8 + 18 * i + 4, 14.0, 16.0, 2.0, 5.0)
    for i, t in enumerate((0.5, 0.8, 1.0, 1.2, 1.5)):       # free-standing fins, 10 long x 5 tall: the thinnest that stands and that is not wavy
        p += bx(6 + 14 * i, 6 + 14 * i + t, 22.0, 32.0, 2.0, 7.0)
    for i, d in enumerate((1.0, 1.5, 2.0, 3.0)):           # pins 4 tall
        p += cyl(8 + 14 * i, 38.0, 2.0, 6.0, d)
    for i, w in enumerate((0.4, 0.6, 0.8, 1.0)):           # engraved grooves 0.8 deep from a 3.0 raised bar (the cap / carrier details)
        pass
    bar = bx(60, 74, 20, 42, 2.0, 5.0)
    for i, w in enumerate((0.4, 0.6, 0.8, 1.0)):
        bar -= bx(62 + 3.0 * i, 62 + 3.0 * i + w, 22, 40, 5.0 - 0.8, 5.1)
    return p + bar


def coupon_b():
    """round holes 3.0 + 2c and slots 2.0 + 2c, through a 3.0 plate (print flat); the mating part of coupon A"""
    p = bx(0, 76, 0, 30, 0, 3.0)
    for i, c in enumerate(CLEARANCES):
        p -= cyl(8 + 18 * i, 7, -0.1, 3.1, 3.0 + 2 * c)
        p -= bx(8 + 18 * i - 4 - c, 8 + 18 * i + 4 + c, 14.0 - c + 0.0, 14.0 + 2.0 + c, -0.1, 3.1)
    for i, d in enumerate((1.0, 1.5, 2.0, 2.5)):           # free holes (a pin hole of the dongle is 2.3; JLC3DP lists 1.5 and 2.0 as the smallest)
        p -= cyl(8 + 14 * i, 24.0, -0.1, 3.1, d)
    return p


def slice_of(case, x0, x1, y0, y1, z0=-30.0, z1=10.0):
    return case & bx(x0, x1, y0, y1, z0, z1)


def write(shape, name, outs, label=None):
    shape.label = label or name
    for o in outs:
        os.makedirs(o, exist_ok=True)
        export_step(shape, os.path.join(o, name + ".step"))
        export_stl(shape, os.path.join(o, name + ".stl"), tolerance=0.02, angular_tolerance=0.2)
    bb = shape.bounding_box()
    print("%-28s %.1f x %.1f x %.1f mm  %.0f mm3" % (name, bb.size.X, bb.size.Y, bb.size.Z, shape.volume))


def main():
    outs = [sys.argv[1]] if len(sys.argv) > 1 else [os.path.join(ROOT, "docs", "manufacturing-package", "test-kit"),
                                                    os.path.join(ROOT, "cad", "fab", "test-kit")]
    m = M.Model().build()
    write(coupon_a(), "kit-coupon-A-pegs", outs)
    write(coupon_b(), "kit-coupon-B-holes", outs)
    u, c = m.usb, m.usb_cut
    cx0, cy0, cx1, cy1 = m.case_box
    write(slice_of(m.case, u["X"] - 20, u["X"] + 20, cy1 - 20, cy1 + 2), "kit-wall-usb-funnel", outs)
    g = W.switch_geom(M, m)
    write(slice_of(m.case, g["X"] - 20, g["X"] + 20, cy1 - 20, cy1 + 2), "kit-wall-button-dish", outs)
    s = m.split_x
    write(slice_of(m.case_left, s - 20, s + M.SPLIT_LAP + 0.2, cy0 - 1, cy0 + 40), "kit-lap-left", outs)
    write(slice_of(m.case_right, s - 2, s + M.SPLIT_LAP + 20, cy0 - 1, cy0 + 40), "kit-lap-right", outs)
    if M.DONGLE8:                        # the default 6 mm case has no dongle pocket
        r = W.rx_geom(M, m)
        piece = m.case & W.lbox(M, m, r["end"] - M.RX_SLOT_WALL - 2, r["face"] + 1, -r["outer"] - 3, r["outer"] + 3, m.L["floor_bot"] - 1, m.L["wall_top"] + 1)
        write(piece, "kit-pocket-" + M.RX_LATCH, outs)


if __name__ == "__main__":
    main()
