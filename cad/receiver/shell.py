#!/usr/bin/env python3
"""Two-half printed shell of the 2.4 GHz receiver (pcb/receiver/, board v3: BC840M module, HRO TYPE-C-31-G-03 plug), with an
interference check against the board's own STEP.

    ~/.cache/steno-cad-venv/bin/python cad/receiver/shell.py        # writes receiver-shell-{bottom,top}.{step,stl} and shell.json

The board is exported with kicad-cli and measured, so the shell follows the PLACEMENT: board size, plug position and tip, the
tallest part, the widest part, how far the module's antenna block hangs past the board, and where SW1 (pair button) and D1 (LED)
are.  After the board is routed, or any part moves, just run this again (and `make cad`: model.py reads shell.json for the pocket
in the keyboard case).  Only the clearances below are chosen by hand.

Frame of the output (and of the STEP): x across, y NEGATIVE toward the antenna (so s = -y runs from the plug edge to the tail), z = 0
= PCB underside.  Below, positions are given in s."""
import json
import math
import os
import subprocess
import sys
import tempfile

from build123d import (Align, Axis, Box, Color, Cylinder, Edge, Face, Location, Sphere, Vector, Wire, export_step, export_stl, extrude, fillet,
                       import_step)

HERE = os.path.dirname(os.path.abspath(__file__))
BOARD = os.path.join(HERE, "..", "..", "pcb", "receiver", "receiver.kicad_pcb")

# ---- chosen by hand (mm) ----
# Two shells: the default "slim" one (for the 6.0 mm keyboard case: 13.4 x 4.6, a latch ledge near the tail; written to cad/receiver/slim/) and,
# with --dongle8, the older 13.8 x 5.0 one with the snap notch and dimples (the 8 mm case, CASE_VARIANT=dongle8; written next to this file).
SLIM = "--dongle8" not in sys.argv
LATCH_S0, LATCH_S1, LATCH_D, LATCH_H, LATCH_RAKE = 2.8, 1.0, 0.6, 1.7, 12.0     # slim latch ledge: from the tail face, depth, height, hook rake (deg)
WALL = 0.8 if SLIM else 1.0   # every load-bearing wall (side, roof, floor at the groove, tail)
COLLAR_SIDE = 0.20            # plug metal shell to the collar, per side (the plug STEP is 8.24 wide: spec 8.25)
PLUG_Z0, PLUG_Z1 = -0.26, 2.65  # collar opening: 0.04 below the plug (STEP -0.16 .. 2.25), 0.2 above; the spec's 2.56 plug (2.40 tall from -0.16) fits
BARE_PLUG = 6.8               # plug in front of the shell: enough to mate
GROOVE_SIDE = 0.15 if SLIM else 0.2   # board edge to the groove, per side
PARTS_CLEAR = 0.1             # part to the cavity ceiling / side
IN_Z0 = -0.1                  # groove floor; the board rests on ledges 0.1 high
OUT_Z0 = IN_Z0 - WALL         # floor 1.0 at the groove, 0.9 under the collar
ANT_CLEAR = 0.25              # cavity past the end of the module
SPLIT = 0.8                   # PCB top face (the halves meet here)
RAIL_Z = 0.82                 # top half rails sit 0.02 above the PCB top
TONGUE_H, TONGUE_GAP = 0.8, 0.3
PIN_D, PIN_FIT = 2.0, 0.15           # location pins: 2.0 is the smallest pin JLC3DP lists for nylon (D2.0 x H2-4); 0.15 per side in the hole
NOTCH_AT, NOTCH_D, NOTCH_OPEN, NOTCH_FLOOR = 2.2, 0.55, 2.4, 1.3   # snap notch of the push-push eject (v2): vertical groove, full height, on BOTH side walls, centre 2.2 behind the nose face,
                              # 0.55 deep, 2.4 wide at the surface, 1.3 at the floor (45 deg flanks).  Symmetric about the mid-plane and about the axis: the dongle stays reversible.
TAIL_WALL = 3.3               # 1.0 wall, 1.1 groove for the tail tongue, 1.0 wall


def box(x1, x2, s1, s2, z1, z2):
    return Box(x2 - x1, s2 - s1, z2 - z1, align=(Align.MIN,) * 3).moved(Location((x1, -s2, z1)))


def cyl(x, s, z1, z2, d):
    return Cylinder(d / 2, z2 - z1, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(Location((x, -s, z1)))


def ceil_to(v, step):
    return math.ceil(v / step - 1e-9) * step


def board_solids(tmp):
    """the board's solids (kicad-cli STEP, user origin 0), moved to the shell frame: plug edge middle at x 0 / s 0, board underside z 0"""
    out = os.path.join(tmp, "board.step")
    env = dict(os.environ, KICAD10_3DMODEL_DIR="/usr/share/kicad/3dmodels")
    subprocess.run(["kicad-cli", "pcb", "export", "step", "--force", "--subst-models", "--user-origin", "0x0mm",
                    "-o", out, BOARD], check=True, capture_output=True, env=env)
    solids = import_step(out).solids()
    pcb = max(solids, key=lambda s: s.bounding_box().size.X * s.bounding_box().size.Y)
    bb = pcb.bounding_box()
    cx, y0, z0 = (bb.min.X + bb.max.X) / 2, bb.max.Y, bb.min.Z           # plug edge middle, board underside
    solids = [s.moved(Location((-cx, -y0, -z0))) for s in solids]
    pcb = max(solids, key=lambda s: s.bounding_box().size.X * s.bounding_box().size.Y)
    at = {}
    return solids, pcb, at


def measure(solids, pcb, at):
    pb = pcb.bounding_box()
    g = dict(PCB_W=pb.size.X, PCB_L=pb.size.Y)
    parts = [s for s in solids if s is not pcb]
    plug = [s for s in parts if -s.bounding_box().max.Y < 0.1]               # s_min below the board edge: the plug shell and its inner pieces
    rest = [s for s in parts if s not in plug]
    allp = [s.bounding_box() for s in plug]
    g["TIP"] = min(-b.max.Y for b in allp)
    g["PLUG_HX"] = max(b.max.X for b in allp)
    g["PLUG_ZLO"], g["PLUG_ZHI"] = min(b.min.Z for b in allp), max(b.max.Z for b in allp)
    g["PLUG_TOP_REAR"] = max(b.max.Z for b in rest_near(parts, plug, 0.0, 2.4)) if rest_near(parts, plug, 0.0, 2.4) else g["PLUG_ZHI"]
    top = [s.bounding_box() for s in rest]
    g["TOP_Z"] = max(b.max.Z for b in top)
    g["TOP_X"] = max(max(abs(b.min.X), abs(b.max.X)) for b in top if b.max.Z > SPLIT + 0.2)
    g["MODULE_END"] = max(-b.min.Y for b in top)
    tall = max(rest, key=lambda s: s.bounding_box().max.Z).bounding_box()
    g["SW1"] = ((tall.min.X + tall.max.X) / 2, -(tall.min.Y + tall.max.Y) / 2)
    # SW1 = the tallest part; D1 = the 1.6 x 0.8 LED near the middle line
    g["LED"] = None
    for s in rest:
        b = s.bounding_box()
        if abs(b.size.X - 1.6) < 0.25 and abs(b.size.Y - 0.8) < 0.25 and b.max.Z > SPLIT + 0.5 and abs((b.min.X + b.max.X) / 2) < 3:
            g["LED"] = ((b.min.X + b.max.X) / 2, -(b.min.Y + b.max.Y) / 2)
    return g, plug, rest


def rest_near(parts, plug, s0, s1):
    out = []
    for s in plug:
        b = s.bounding_box()
        if -b.max.Y < s1 and -b.min.Y > s0 - 0.01:
            out.append(b)
    return out


def shell(g):
    pcb_w, pcb_l = g["PCB_W"], g["PCB_L"]
    in_x = pcb_w / 2 + GROOVE_SIDE
    out_x = in_x + WALL
    top_x = ceil_to(g["TOP_X"] + PARTS_CLEAR, 0.05)
    plug_hx = round(g["PLUG_HX"] + COLLAR_SIDE, 3)
    in_z1 = ceil_to(g["TOP_Z"] + PARTS_CLEAR, 0.05)
    out_z1 = in_z1 + WALL
    nose = g["TIP"] + BARE_PLUG                                             # shell front face (s)
    cav_end = ceil_to(g["MODULE_END"] + ANT_CLEAR, 0.05)
    tail = cav_end + TAIL_WALL
    saddle_z0 = round(g["PLUG_TOP_REAR"] + 0.05, 3)
    btn, led = g["SW1"], g["LED"]
    d = dict(IN_X=in_x, OUT_X=out_x, TOP_X=top_x, PLUG_HX=plug_hx, IN_Z1=in_z1, OUT_Z1=out_z1, NOSE=nose, CAV_END=cav_end, TAIL=tail,
             SADDLE_Z0=saddle_z0)
    body = box(-out_x, out_x, nose, tail, OUT_Z0, out_z1)
    body = fillet(body.edges().filter_by(Axis.Y), 0.6)
    body -= box(-in_x, in_x, -0.05, cav_end, IN_Z0, RAIL_Z)                 # board groove: PCB edge sits between floor ledges and top rails
    body -= box(-top_x, top_x, -0.05, cav_end, RAIL_Z - 0.01, in_z1)        # parts space; the walls above the PCB edge are the rails
    body -= box(-plug_hx, plug_hx, nose - 1, 0, PLUG_Z0, PLUG_Z1)           # collar: plug shell passes through
    ledge_in = pcb_w / 2 - 1.0
    for sx in (-1, 1):
        x1, x2 = sorted((sx * ledge_in, sx * in_x))
        body += box(x1, x2, 0.2, pcb_l - 0.1, IN_Z0, 0.0)                   # ledges the PCB rests on (the edge strip)
    body += box(-(pcb_w / 2 - 0.4), pcb_w / 2 - 0.4, 0.2, 4.8, IN_Z0, 0.0)  # floor pad under the plug end of the board (nothing on the underside there)
    body += box(-top_x, top_x, 0.0, 3.3, saddle_z0, in_z1)                  # saddle over the plug's rear body; parts start at s 3.2
    if btn:
        body -= cyl(btn[0], btn[1], in_z1 - 0.5, out_z1 + 1, 2.0)           # pair button: press with a pin
    if led:
        body -= cyl(led[0], led[1], in_z1 - 0.5, out_z1 + 1, 1.5)           # light
    # The OUTER shape is mirror-symmetric about the mid-plane (z = mid): the dongle goes into the pocket either way up (USB-C is reversible).
    # Latch dimple on BOTH side walls at mid height (0.45 deep, r 1.0 sphere: the side wall there is the solid tail, 1.0 from the end, so the wall is not
    # thinned), fingernail groove on BOTH faces.  The pair-button pin hole and the LED hole exist on the PCB-top side only (the button and the LED are on
    # the PCB's top face; a mirrored hole on the underside would be a blind 0.3 deep mark below every bureau's 0.8 engrave minimum, so it is left out).
    mid = (OUT_Z0 + out_z1) / 2
    for sx in (() if SLIM else (-1, 1)):
        body -= Sphere(1.0).rotate(Axis.Y, 90).moved(Location((sx * (out_x + 0.55), -(tail - 1.0), mid)))   # (rotated: OCC's boolean mishandles the seam of the plain sphere on the -x face)
    body -= box(-(out_x - 2.3), out_x - 2.3, tail - 2.0, tail - 1.0, out_z1 - 0.6, out_z1 + 1)   # fingernail groove, top face (1.0 lip behind it)
    body -= box(-(out_x - 2.3), out_x - 2.3, tail - 2.0, tail - 1.0, OUT_Z0 - 1, OUT_Z0 + 0.6)   # ... and the same on the bottom face
    if SLIM:
        return halves(body, latch_ledges(body, out_x, tail, (OUT_Z0 + out_z1) / 2), g, d, cav_end, in_z1, 3.2, 4.6)
    sn = nose + NOTCH_AT                                                    # notch centre (s); the collar there is solid (nose .. nose + 4.4)
    for sx in (-1, 1):
        o, i = out_x + 0.2, out_x - NOTCH_D
        pts = [(sx * o, -(sn - NOTCH_OPEN / 2 - 0.2)), (sx * o, -(sn + NOTCH_OPEN / 2 + 0.2)), (sx * (out_x), -(sn + NOTCH_OPEN / 2)),
               (sx * i, -(sn + NOTCH_FLOOR / 2)), (sx * i, -(sn - NOTCH_FLOOR / 2)), (sx * out_x, -(sn - NOTCH_OPEN / 2))]
        v = [Vector(a, b, OUT_Z0 - 1) for a, b in pts]
        body -= extrude(Face(Wire([Edge.make_line(v[k], v[(k + 1) % len(v)]) for k in range(len(v))])), amount=out_z1 - OUT_Z0 + 2, dir=(0, 0, 1))
    return halves(body, body, g, d, cav_end, in_z1, 3.5, 5.1)


def latch_ledges(body, out_x, tail, mid):
    """slim: a closed ledge pocket in BOTH side walls at mid height (reversible), in the solid tail; its nose-side face is raked LATCH_RAKE deg so the
    case hook is drawn into it under load (cad/src/latch.py)"""
    k = math.tan(math.radians(LATCH_RAKE))
    for sx in (-1, 1):
        o, i = out_x + 0.3, out_x - LATCH_D
        pts = [(sx * o, tail - LATCH_S0 + 0.3 * k), (sx * o, tail - LATCH_S1), (sx * i, tail - LATCH_S1), (sx * i, tail - LATCH_S0 - LATCH_D * k)]
        v = [Vector(a, -b, mid - LATCH_H / 2) for a, b in pts]
        body -= extrude(Face(Wire([Edge.make_line(v[j], v[(j + 1) % 4]) for j in range(4)])), amount=LATCH_H, dir=(0, 0, 1))
    return body


def halves(_, body, g, d, cav_end, in_z1, tongue_hx, pin_x):
    """split the body into the two printed halves with the tail tongue and the two location pins"""
    # DFM (docs/manufacturing.md 3d): the two 0.9 wide nose tongues are gone (below every bureau's 1.0 wall / 0.8 feature minimum, and the
    # 0.2 per side print gap would have left 0.6 of wall beside them); the halves are located by the tail tongue and the two pins
    tongues = [(-tongue_hx, tongue_hx, cav_end + 1.15, cav_end + 2.15)]
    tongue = groove = None
    for x1, x2, s1, s2 in tongues:
        t = box(x1, x2, s1, s2, SPLIT, SPLIT + TONGUE_H)
        gr = box(x1 - TONGUE_GAP / 2, x2 + TONGUE_GAP / 2, s1 - TONGUE_GAP / 2, s2 + TONGUE_GAP / 2, SPLIT, SPLIT + TONGUE_H + TONGUE_GAP / 2)
        tongue = t if tongue is None else tongue + t
        groove = gr if groove is None else groove + gr
    bottom = (body & box(-20, 20, -20, 50, -10, SPLIT)) + (body & tongue)
    top = (body & box(-20, 20, -20, 50, SPLIT, 10)) - groove
    pins = [(-pin_x, cav_end + 1.65), (pin_x, cav_end + 1.65)]
    for x, s in pins:                                                       # location pins (press / glue)
        top += cyl(x, s, SPLIT - 1.2, SPLIT + 0.6, PIN_D)
        bottom -= cyl(x, s, SPLIT - 1.3, SPLIT + 0.1, PIN_D + 2 * PIN_FIT)
    d["tongues"], d["pins"] = tongues, pins
    return bottom, top, d


def main():
    with tempfile.TemporaryDirectory() as tmp:
        solids, pcb, at = board_solids(tmp)
    g, plug, rest = measure(solids, pcb, at)
    print("board %.2f x %.2f, plug tip s %.2f, plug %.2f W x %.2f..%.2f z, tallest part z %.2f, widest part |x| %.2f, module end s %.2f, "
          "SW1 %s, D1 %s" % (g["PCB_W"], g["PCB_L"], g["TIP"], 2 * g["PLUG_HX"], g["PLUG_ZLO"], g["PLUG_ZHI"], g["TOP_Z"], g["TOP_X"],
                             g["MODULE_END"], tuple(round(v, 2) for v in g["SW1"]), g["LED"] and tuple(round(v, 2) for v in g["LED"])))
    bottom, top, d = shell(g)
    bad = False
    if g["LED"] is None:
        print("D1 not found among the board solids (expected a 1.6 x 0.8 part near the middle)")
        bad = True
    for name, half in (("bottom", bottom), ("top", top)):
        for part in solids:
            common = half & part
            volume = 0.0 if common is None else sum(s.volume for s in common.solids())
            if volume > 0.002:
                print(f"INTERFERENCE {name} / board solid at {part.bounding_box()}: {volume:.3f} mm3")
                bad = True
    for part in solids:              # the board must drop straight down into the bottom half: nothing of it above the part's final spot
        bb = part.bounding_box()
        column = Box(bb.size.X, bb.size.Y, 12, align=(Align.MIN,) * 3).moved(Location((bb.min.X, bb.min.Y, bb.min.Z + 0.001)))
        common = bottom & column
        volume = 0.0 if common is None else sum(s.volume for s in common.solids())
        if volume > 0.002:
            print(f"BOARD DOES NOT DROP IN: bottom blocks the column over {bb}: {volume:.3f} mm3")
            bad = True
    pb = max((p.bounding_box() for p in plug), key=lambda b: b.size.Y)
    print(f"plug STEP {2 * g['PLUG_HX']:.2f} W x {g['PLUG_ZHI'] - g['PLUG_ZLO']:.2f} T, tip s {g['TIP']:.2f}; collar clearance {d['PLUG_HX'] - g['PLUG_HX']:.2f} each side, "
          f"{g['PLUG_ZLO'] - PLUG_Z0:.2f} below, {PLUG_Z1 - g['PLUG_ZHI']:.2f} above (spec max 2.56 tall: {PLUG_Z1 - (g['PLUG_ZLO'] + 2.56):.2f} above); "
          f"collar {-d['NOSE'] + 0:.2f} long, bare plug {BARE_PLUG:.2f}; saddle bottom {d['SADDLE_Z0']:.2f} over the plug body top {g['PLUG_TOP_REAR']:.2f}")
    common = bottom & top
    volume = 0.0 if common is None else sum(s.volume for s in common.solids())
    if volume > 0.002:
        print(f"INTERFERENCE bottom / top: {volume:.3f} mm3")
        bad = True
    dest = os.path.join(HERE, "slim") if SLIM else HERE
    os.makedirs(dest, exist_ok=True)
    for name, half, colour in (("bottom", bottom, (0.05, 0.05, 0.055)), ("top", top, (0.05, 0.05, 0.055))):
        if len(half.solids()) != 1:
            print(f"{name}: {len(half.solids())} separate solids")
            bad = True
        half.color, half.label = Color(*colour), f"receiver shell {name}"
        export_step(half, os.path.join(dest, f"receiver-shell-{name}.step"), timestamp="1970-01-01T00:00:00")
        export_stl(half, os.path.join(dest, f"receiver-shell-{name}.stl"), tolerance=0.01, angular_tolerance=0.1)
        bb = half.bounding_box()
        print(f"{name}: {bb.size.X:.2f} x {bb.size.Y:.2f} x {bb.size.Z:.2f} mm, {half.volume:.0f} mm3")
    outer_w, outer_t, length = 2 * d["OUT_X"], d["OUT_Z1"] - OUT_Z0, d["TAIL"] - g["TIP"]
    print(f"assembled with plug: {outer_w:.2f} W x {outer_t:.2f} T x {length:.2f} L mm; {len(solids)} board solids checked")
    dims = dict(W=round(outer_w, 3), T=round(outer_t, 3), L=round(length, 3), NOSE=BARE_PLUG, TAIL_S=round(d["TAIL"], 3), Z0=OUT_Z0,
                PLUG_W=round(2 * g["PLUG_HX"], 3), PLUG_H=round(g["PLUG_ZHI"] - g["PLUG_ZLO"], 3),
                PLUG_Z=round((g["PLUG_ZHI"] + g["PLUG_ZLO"]) / 2 - OUT_Z0, 3), NOSE_S=round(d["NOSE"], 3), TIP_S=round(g["TIP"], 3),
                DIMPLE_FROM_TAIL=1.0, DIMPLE_Z=round((d["OUT_Z1"] - OUT_Z0) / 2, 3))
    dims.update(dict(LATCH_S0=LATCH_S0, LATCH_S1=LATCH_S1, LATCH_D=LATCH_D, LATCH_H=LATCH_H, LATCH_RAKE=LATCH_RAKE) if SLIM else
                dict(NOTCH_AT=NOTCH_AT, NOTCH_D=NOTCH_D, NOTCH_OPEN=NOTCH_OPEN, NOTCH_FLOOR=NOTCH_FLOOR))
    json.dump(dims, open(os.path.join(dest, "shell.json"), "w"), indent=1)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
