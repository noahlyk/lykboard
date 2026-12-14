#!/usr/bin/env python3
"""Two-half printed shell of the 2.4 GHz receiver (pcb/receiver/), with an interference check against the board's STEP.

    ~/.cache/steno-cad-venv/bin/python cad/receiver/shell.py        # writes receiver-shell-{bottom,top}.{step,stl}

Frame = the board's STEP export (kicad-cli, user origin on the plug edge's middle): x across, y NEGATIVE toward the
antenna (so s = -y runs from the plug edge to the tail), z = 0 = PCB underside. Below, positions are given in s."""
import os
import subprocess
import sys
import tempfile

from build123d import (Align, Axis, Box, Color, Cylinder, Location, Sphere, export_step, export_stl, fillet,
                       import_step)

HERE = os.path.dirname(os.path.abspath(__file__))
BOARD = os.path.join(HERE, "..", "..", "pcb", "receiver", "receiver.kicad_pcb")

PCB_W, PCB_L = 14.6, 30.6
TIP = -11.25                  # plug tip (s)
NOSE = -4.45                  # shell front face: 6.8 mm of bare plug in front of it
TAIL = 33.9                   # shell end: total length TAIL - TIP (tail wall 3.1: 1.0 wall, 1.1 groove, 1.0 wall behind the cavity end 30.8)
IN_X, OUT_X = 7.45, 8.45      # board groove half width (board is 7.3); outer width 16.9 (pocket 17.1 inside); 1.0 wall at the groove
TOP_X = 6.6                   # cavity half width above the PCB top: module is 6.5, so the top half rails clamp the board edges
IN_Z0, IN_Z1 = -0.1, 3.9      # floor 1.0 / roof 1.0 thick; module top is at 3.8
OUT_Z0, OUT_Z1 = -1.1, 4.9    # outer height 6.0 (pocket 6.15 inside); floor 1.0 at the groove, 0.9 under the collar
SPLIT = 0.8                   # PCB top face
RAIL_Z = 0.82                 # top half rails sit 0.02 above the PCB top
PLUG_HX = 4.22                # plug metal shell is 8.34 wide (4.17): 0.05 clearance each side
PLUG_Z0, PLUG_Z1 = -0.2, 2.45  # plug shell is -0.15 .. 2.25 in the STEP (spec max height 2.56 -> 2.41): 0.05 below, 0.2 above
BUTTON = (5.45, 7.0)          # SW1 (x, s)
LED = (4.6, 11.0)             # D1
PINS = [(-5.5, 32.35), (5.5, 32.35)]   # the nose tongues locate the plug end
# tongues the bottom half pushes up into grooves in the top half (peel / shear lock); (x1, x2, s1, s2)
TONGUES = [(5.3, 7.3, -3.4, -1.2), (-7.3, -5.3, -3.4, -1.2), (-3.5, 3.5, 31.85, 32.85)]
TONGUE_H, TONGUE_GAP = 0.8, 0.1


def box(x1, x2, s1, s2, z1, z2):
    return Box(x2 - x1, s2 - s1, z2 - z1, align=(Align.MIN,) * 3).moved(Location((x1, -s2, z1)))


def cyl(x, s, z1, z2, d):
    return Cylinder(d / 2, z2 - z1, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(Location((x, -s, z1)))


def shell():
    body = box(-OUT_X, OUT_X, NOSE, TAIL, OUT_Z0, OUT_Z1)
    body = fillet(body.edges().filter_by(Axis.Y), 0.6)
    body -= box(-IN_X, IN_X, -0.05, 30.8, IN_Z0, RAIL_Z)                    # board groove: PCB edge sits between floor ledges and top rails
    body -= box(-TOP_X, TOP_X, -0.05, 30.8, RAIL_Z - 0.01, IN_Z1)           # parts space; the walls above the PCB edge are the rails
    body -= box(-PLUG_HX, PLUG_HX, NOSE - 1, 0, PLUG_Z0, PLUG_Z1)           # collar: plug shell passes through, 0.05 / 0.2 clear
    for sx in (-1, 1):
        x1, x2 = sorted((sx * 6.3, sx * IN_X))
        body += box(x1, x2, 0.2, 30.6, IN_Z0, 0.0)                          # ledges the PCB rests on
    body += box(-6.3, 6.3, 0.2, 5.0, IN_Z0, 0.0)                            # floor pad under the plug end of the board (nothing on the underside)
    body += box(-TOP_X, TOP_X, 0.0, 3.3, 1.75, IN_Z1)                       # saddle over the plug's rear body (top 1.7); parts start at s 3.5
    body -= box(3.8, 7.05, 4.4, 9.6, RAIL_Z - 0.01, IN_Z1)                  # room for SW1 (reaches x 6.95)
    body -= cyl(*BUTTON, IN_Z1 - 0.5, OUT_Z1 + 1, 2.0)                      # pair button: press with a pin
    body -= cyl(*LED, IN_Z1 - 0.5, OUT_Z1 + 1, 1.5)                         # light
    body -= Sphere(1.0).moved(Location((OUT_X + 0.55, -(TAIL - 1.0), 2.2)))         # dimple for the pocket's latch (0.45 deep)
    body -= box(-5.0, 5.0, TAIL - 2.0, TAIL - 1.0, OUT_Z1 - 0.6, OUT_Z1 + 1)            # fingernail groove (1.0 lip behind it)
    tongue = None
    groove = None
    for x1, x2, s1, s2 in TONGUES:
        t = box(x1, x2, s1, s2, SPLIT, SPLIT + TONGUE_H)
        g = box(x1 - TONGUE_GAP / 2, x2 + TONGUE_GAP / 2, s1 - TONGUE_GAP / 2, s2 + TONGUE_GAP / 2, SPLIT, SPLIT + TONGUE_H + TONGUE_GAP / 2)
        tongue = t if tongue is None else tongue + t
        groove = g if groove is None else groove + g
    bottom = (body & box(-20, 20, -20, 50, -10, SPLIT)) + (body & tongue)
    top = (body & box(-20, 20, -20, 50, SPLIT, 10)) - groove
    for x, s in PINS:                                                       # location pins (press / glue)
        top += cyl(x, s, SPLIT - 0.9, SPLIT + 0.3, 1.2)
        bottom -= cyl(x, s, SPLIT - 1.0, SPLIT + 0.1, 1.3)
    return bottom, top


def board_step(tmp):
    out = os.path.join(tmp, "board.step")
    env = dict(os.environ, KICAD10_3DMODEL_DIR="/usr/share/kicad/3dmodels")
    subprocess.run(["kicad-cli", "pcb", "export", "step", "--force", "--subst-models", "--user-origin", "100x60mm",
                    "-o", out, BOARD], check=True, capture_output=True, env=env)
    return import_step(out)


def main():
    bottom, top = shell()
    bad = False
    with tempfile.TemporaryDirectory() as tmp:
        board = board_step(tmp)
        parts = board.solids()          # placed solids (booleans on the labelled children misplace them)
        for name, half in (("bottom", bottom), ("top", top)):
            for part in parts:
                common = half & part
                volume = 0.0 if common is None else sum(s.volume for s in common.solids())
                if volume > 0.002:
                    print(f"INTERFERENCE {name} / board solid at {part.bounding_box()}: {volume:.3f} mm3")
                    bad = True
        for part in parts:              # the board must drop straight down into the bottom half: nothing of it above the part's final spot
            bb = part.bounding_box()
            column = Box(bb.size.X, bb.size.Y, 12, align=(Align.MIN,) * 3).moved(Location((bb.min.X, bb.min.Y, bb.min.Z + 0.001)))
            common = bottom & column
            volume = 0.0 if common is None else sum(s.volume for s in common.solids())
            if volume > 0.002:
                print(f"BOARD DOES NOT DROP IN: bottom blocks the column over {bb}: {volume:.3f} mm3")
                bad = True
        plug = next(p for p in parts if abs(p.bounding_box().min.Y) < 0.01 and p.bounding_box().max.Y > 5)
        bb = plug.bounding_box()
        print(f"plug STEP {2 * bb.max.X:.2f} W x {bb.size.Z:.2f} T, {bb.size.Y:.2f} long; collar clearance {PLUG_HX - bb.max.X:.2f} each side, "
              f"{bb.min.Z - PLUG_Z0:.2f} below, {PLUG_Z1 - bb.max.Z:.2f} above; collar {-NOSE:.2f} long, bare plug {bb.size.Y + NOSE:.2f}")
        common = bottom & top
        volume = 0.0 if common is None else sum(s.volume for s in common.solids())
        if volume > 0.002:
            print(f"INTERFERENCE bottom / top: {volume:.3f} mm3")
            bad = True
    for name, half, colour in (("bottom", bottom, (0.15, 0.15, 0.17)), ("top", top, (0.2, 0.2, 0.23))):
        if len(half.solids()) != 1:
            print(f"{name}: {len(half.solids())} separate solids")
            bad = True
        half.color, half.label = Color(*colour), f"receiver shell {name}"
        export_step(half, os.path.join(HERE, f"receiver-shell-{name}.step"), timestamp="1970-01-01T00:00:00")
        export_stl(half, os.path.join(HERE, f"receiver-shell-{name}.stl"), tolerance=0.01, angular_tolerance=0.1)
        bb = half.bounding_box()
        print(f"{name}: {bb.size.X:.2f} x {bb.size.Y:.2f} x {bb.size.Z:.2f} mm, {half.volume:.0f} mm3")
    print(f"assembled with plug: {2 * OUT_X} W x {OUT_Z1 - OUT_Z0:.1f} T x {TAIL - TIP:.2f} L mm; {len(parts)} board solids checked")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
