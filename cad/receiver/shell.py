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
TAIL = 32.8                   # shell end: total length TAIL - TIP
IN_X, OUT_X = 7.45, 8.0       # outer width 16.0 (pocket 16.2 inside)
IN_Z0, IN_Z1 = -0.2, 4.0      # module top is at 3.8
OUT_Z0, OUT_Z1 = -0.8, 4.6    # outer height 5.4 (pocket 5.6 inside)
SPLIT = 0.8                   # PCB top face
BUTTON = (5.45, 7.0)          # SW1 (x, s)
LED = (4.6, 11.0)             # D1
PINS = [(-6.0, -2.2), (6.0, -2.2), (-5.5, 31.8), (5.5, 31.8)]


def box(x1, x2, s1, s2, z1, z2):
    return Box(x2 - x1, s2 - s1, z2 - z1, align=(Align.MIN,) * 3).moved(Location((x1, -s2, z1)))


def cyl(x, s, z1, z2, d):
    return Cylinder(d / 2, z2 - z1, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(Location((x, -s, z1)))


def shell():
    body = box(-OUT_X, OUT_X, NOSE, TAIL, OUT_Z0, OUT_Z1)
    body = fillet(body.edges().filter_by(Axis.Y), 0.6)
    body -= box(-IN_X, IN_X, -0.05, 30.8, IN_Z0, IN_Z1)                     # cavity: PCB + parts
    body -= box(-4.25, 4.25, NOSE - 1, 0, -0.25, 2.75)                      # plug shell (and its spring, +0.4 on top)
    for sx in (-1, 1):
        x1, x2 = sorted((sx * 6.3, sx * IN_X))
        body += box(x1, x2, 0.2, 30.6, IN_Z0, 0.0)                          # ledges the PCB rests on
        x1, x2 = sorted((sx * 5.9, sx * IN_X))
        body += box(x1, x2, 0.2, 3.4, SPLIT + 0.02, IN_Z1)                  # hold-down posts at the plug end
        x1, x2 = sorted((sx * 3.0, sx * 4.0))
        body += box(x1, x2, 19.0, 21.0, 3.85, IN_Z1)                        # pads over the module's shield
    body -= cyl(*BUTTON, IN_Z1 - 0.5, OUT_Z1 + 1, 2.0)                      # pair button: press with a pin
    body -= cyl(*LED, IN_Z1 - 0.5, OUT_Z1 + 1, 1.5)                         # light
    body -= Sphere(1.0).moved(Location((OUT_X + 0.55, -31.8, 2.2)))         # dimple for the pocket's latch (0.45 deep)
    body -= box(-5.0, 5.0, 31.3, 32.2, OUT_Z1 - 0.6, OUT_Z1 + 1)            # fingernail groove
    bottom = body & box(-20, 20, -20, 50, -10, SPLIT)
    top = body & box(-20, 20, -20, 50, SPLIT, 10)
    for x, s in PINS:                                                       # location pins (press / glue)
        top += cyl(x, s, SPLIT - 1.0, SPLIT + 0.3, 1.2)
        bottom -= cyl(x, s, SPLIT - 1.1, SPLIT + 0.1, 1.3)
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
