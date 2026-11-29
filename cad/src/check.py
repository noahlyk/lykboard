#!/usr/bin/env python3
"""Geometry checks on the CAD (run cad/build.py first; make cad runs both).

    ~/.cache/steno-cad-venv/bin/python cad/check.py          # exit 1 on any FAIL

Writes the report to cad/out/check-report.txt as well.
"""
import itertools, json, math, os, sys, time

SRC = os.path.dirname(os.path.abspath(__file__))
HERE = os.path.dirname(SRC)                      # cad/ (params.json, step/, stl/, renders/, out/)
sys.path.insert(0, SRC)
import model as M                                    # noqa: E402
from build123d import Align, Box, Face, GeomType, Location, Vector, extrude   # noqa: E402
from OCP.BRepAdaptor import BRepAdaptor_Surface                # noqa: E402

VOL_EPS = 1e-3            # mm^3: anything smaller is a touching contact, not an overlap
ALLOWED = {frozenset(("screw_top", "standoff")): "M2 thread in the lower standoff bore (intended)",
           frozenset(("screw_bottom", "standoff")): "M2 thread in the lower standoff bore (intended)"}
SWITCH_PCB = frozenset(("switch", "pcb"))       # checked on its own: needs the PCB footprint holes of the real switch

rows = []


def rec(status, name, detail):
    rows.append((status, name, detail))
    print("%-4s %-34s %s" % (status, name, detail), flush=True)


def bb_overlap(a, b, eps=1e-4):
    return (a.min.X < b.max.X - eps and b.min.X < a.max.X - eps and a.min.Y < b.max.Y - eps and
            b.min.Y < a.max.Y - eps and a.min.Z < b.max.Z - eps and b.min.Z < a.max.Z - eps)


def inter_vol(a, b):
    try:
        r = a & b
        return sum(s.volume for s in r.solids()) if r is not None else 0.0
    except Exception:                # a failed boolean is reported, never silently passed
        return float("nan")


def circles(face):
    """centres and radii of the circular inner wires of a planar face"""
    out = []
    for w in face.inner_wires():
        es = w.edges()
        if all(e.geom_type == GeomType.CIRCLE for e in es):
            c = es[0].arc_center
            out.append((round(c.X, 4), round(c.Y, 4), round(es[0].radius, 4)))
    return out


def stl_closed(path):
    """binary STL: every edge used by exactly two triangles (vertices merged at 1e-4 mm; zero-area triangles whose
    corners merge are dropped first: the outline has sub-micron arc segments, harmless to a slicer)"""
    import numpy as np
    raw = open(path, "rb").read()
    n = int.from_bytes(raw[80:84], "little")
    tri = np.frombuffer(raw[84:84 + n * 50], dtype=np.dtype([("n", "<f4", 3), ("v", "<f4", (3, 3)), ("a", "<u2")]))["v"]
    _, idx = np.unique(np.round(tri.reshape(-1, 3) / 1e-4).astype(np.int64), axis=0, return_inverse=True)
    f = idx.reshape(-1, 3)
    f = f[(f[:, 0] != f[:, 1]) & (f[:, 1] != f[:, 2]) & (f[:, 0] != f[:, 2])]
    e = np.sort(np.concatenate([f[:, [0, 1]], f[:, [1, 2]], f[:, [2, 0]]]), axis=1)
    _, cnt = np.unique(e, axis=0, return_counts=True)
    return bool((cnt == 2).all())


def source_checks(m, inst):
    """parts present, PCB facts, outline vs caps, plate windows, switch orientation, hole fits, standoff reach,
    stack heights, plate = enclosure top, USB-C placement, open stack reading"""
    L, d, b = m.L, m.data, m.data["board"]
    by = {n: s for n, g, s, c, r, p in inst}
    # parts present
    NH = len(m.holes)                               # one standoff stack per PCB hole (21 now)
    want = {"pcb": 1, "plate": 1, "case": 1, "switch": 76, "stem": 76, "cap": 76, "standoff": NH, "spacer": NH,
            "screw_top": NH, "screw_bottom": NH, "usb": 1}
    if M.TAPE_T > 0:
        want["tape"] = 1
    got = {}
    for n, g, s, c, r, p in inst:
        got[g] = got.get(g, 0) + 1
    bad = {g: (got.get(g, 0), w) for g, w in want.items() if got.get(g, 0) != w}
    rec("PASS" if not bad else "FAIL", "parts present",
        ", ".join("%s %d" % (g, got.get(g, 0)) for g in want) + (", %d bottom parts, %d USB tail sets" % (got.get("part", 0), got.get("usb_tail", 0)))
        + ("" if not bad else "; WRONG: %s" % bad))

    # PCB: 4 layers, every electronic part on the underside
    front = [p["ref"] for p in b["parts"] if p["side"] == "F"]
    nl = b.get("copper_layers")
    rec("PASS" if nl == M.PCB_COPPER_LAYERS and not front else "FAIL", "PCB layers / parts on the underside",
        "%s copper layers (want %d), %.2f mm; %d parts on the bottom, %d on the top%s; top side = 76 switches + %d standoffs only"
        % (nl, M.PCB_COPPER_LAYERS, b["thickness"], sum(1 for p in b["parts"] if p["side"] == "B"), len(front),
           "" if not front else " (%s)" % ", ".join(front[:8]), len(m.holes)))

    # outline: uniform EDGE_FROM_CAP from the keycaps, EDGE_FROM_CAP - (pitch - cap) / 2 beyond the key cells
    out = [m.xy(*q) for q in b["outline"]]
    grid = [k for k in m.keys if abs(k["rot"]) < 1e-6]
    pitch = min(math.hypot(a["X"] - c["X"], a["Y"] - c["Y"]) for a, c in itertools.combinations(grid, 2))
    half = M.CAP_W / 2

    def corners(k, h):
        a = math.radians(k["rot"])
        return [(k["X"] + sx * h * math.cos(a) - sy * h * math.sin(a), k["Y"] + sx * h * math.sin(a) + sy * h * math.cos(a))
                for sx, sy in ((-1, -1), (1, -1), (1, 1), (-1, 1))]
    dv = [min(M._square_dist(p, k, half) for k in m.keys) for p in out]
    dc = [min(M._seg_dist(c, out[i], out[(i + 1) % len(out)]) for i in range(len(out))) for k in m.keys for c in corners(k, half)]
    dmin = min(min(dv), min(dc))
    on = sum(1 for v in dv if abs(v - M.EDGE_FROM_CAP) < 0.02)
    cell = dmin - (pitch - M.CAP_W) / 2
    rec("PASS" if abs(dmin - M.EDGE_FROM_CAP) < 0.01 else "FAIL", "PCB outline vs keycaps",
        "nearest cap edge to Edge.Cuts %.3f mm (want %.1f), key cells (pitch %.2f) %.3f mm; %d of %d outline vertices at %.1f +-0.02 "
        "(the rest: filled pockets / thumb wedge); plate / case outline = this + %.1f"
        % (dmin, M.EDGE_FROM_CAP, pitch, cell, on, len(out), M.EDGE_FROM_CAP, M.CASE_GAP + M.CASE_WALL))

    # plate windows: PLATE_WINDOW square in each key's frame
    worst, nwin = 0.0, 0
    for h in d["plate"]["outline_holes"]:
        pts = [m.xy(*q) for q in h]
        cx, cy = sum(p[0] for p in pts) / len(pts), sum(p[1] for p in pts) / len(pts)
        k = min(m.keys, key=lambda k: math.hypot(k["X"] - cx, k["Y"] - cy))
        a = math.radians(k["rot"])
        loc = [((p[0] - k["X"]) * math.cos(a) + (p[1] - k["Y"]) * math.sin(a), -(p[0] - k["X"]) * math.sin(a) + (p[1] - k["Y"]) * math.cos(a))
               for p in pts]
        w = max(q[0] for q in loc) - min(q[0] for q in loc)
        hh = max(q[1] for q in loc) - min(q[1] for q in loc)
        worst = max(worst, abs(w - M.PLATE_WINDOW), abs(hh - M.PLATE_WINDOW))
        nwin += 1
    rec("PASS" if nwin == 76 and worst < 0.005 else "FAIL", "plate switch windows",
        "%d windows, %.2f square in the key frame (worst error %.4f mm; 0.5 corner radii); switch lower body %.2f leaves %.3f per side "
        "(spec 14.00 -0.05; body corner radius UNVERIFIED, must be >= 0.5 to clear the window corners)"
        % (nwin, M.PLATE_WINDOW, worst, M.SW_BOTTOM_W, (M.PLATE_WINDOW - M.SW_BOTTOM_W) / 2))

    # switch orientation: turned 180 except SW_TURN_EXCEPT, sensor at SW_SENSOR_OFFSET
    wrong = [k["id"] for k in m.keys if (k["turn"] == 0) != (k["id"] in M.SW_TURN_EXCEPT)]
    serr = max(max(abs(k["sensor_local"][0]), abs(abs(k["sensor_local"][1]) - M.SW_SENSOR_OFFSET)) for k in m.keys)
    nt = sum(1 for k in m.keys if k["turn"])
    rec("PASS" if not wrong and serr < 0.01 else "FAIL", "switch orientation (sensor side)",
        "%d switches turned 180 deg, %d as drawn (%s); every key's Hall sensor %.2f mm from the switch centre (worst error %.4f)%s"
        % (nt, 76 - nt, ", ".join(sorted(k["id"] for k in m.keys if not k["turn"])), M.SW_SENSOR_OFFSET, serr,
           "" if not wrong else "; WRONG: %s" % wrong))

    # switch holes in the PCB: drawing values and fit
    pegs = [hh["dx"] for s in b["switches"] for hh in s["holes"] if hh["dx"] < 3]
    posts = [hh["dx"] for s in b["switches"] for hh in s["holes"] if hh["dx"] >= 3]
    spec_ok = len(pegs) == 152 and len(posts) == 76 and all(abs(x - M.SW_PCB_PEG_HOLE) < 1e-3 for x in pegs) and \
        all(abs(x - M.SW_PCB_POST_HOLE) < 1e-3 for x in posts)
    c_peg, c_post = (min(pegs) - M.SW_PEG_D) / 2, (min(posts) - M.SW_POST_D) / 2
    rec("PASS" if spec_ok else "FAIL", "switch PCB holes = drawing", "%d peg holes dia %.2f, %d post holes dia %.2f (drawing: %.2f / %.2f)"
        % (len(pegs), min(pegs), len(posts), min(posts), M.SW_PCB_PEG_HOLE, M.SW_PCB_POST_HOLE))
    rec("PASS" if min(c_peg, c_post) >= M.SW_PCB_HOLE_FIT_MIN - 1e-9 else "WARN", "switch peg / post fit",
        "radial clearance peg %.3f mm (peg %.2f +-0.05 in a %.2f hole: line-to-line, up to 0.025 interference per side at max "
        "peg + min drill), post %.3f mm (want >= %.2f); the drawing asks for these holes, so test-fit a sample before ordering"
        % (c_peg, M.SW_PEG_D, min(pegs), c_post, M.SW_PCB_HOLE_FIT_MIN))

    # standoff reach: each lower standoff spans floor top -> PCB bottom, each spacer PCB top -> plate underside, touching both
    bad, worst = [], 0.0
    for h in m.holes:
        lo, up = by["standoff " + h["ref"]], by["spacer " + h["ref"]]
        bl, bu = lo.bounding_box(), up.bounding_box()
        e = max(abs(bl.min.Z - L["floor_top"]), abs(bl.max.Z - L["pcb_bot"]), abs(bu.min.Z - L["pcb_top"]), abs(bu.max.Z - L["plate_bot"]))
        t = max(lo.distance_to(m.case), lo.distance_to(m.pcb), up.distance_to(m.pcb), up.distance_to(m.plate))
        worst = max(worst, e, t)
        if e > 1e-6 or t > 1e-6:
            bad.append(h["ref"])
    rec("PASS" if not bad else "FAIL", "standoff reach", "%d posts: lower %.2f from floor top %+.2f to PCB bottom %+.2f, upper %.2f from PCB top "
        "to plate underside %+.2f; each part touches both neighbours (worst gap %.1e mm)%s"
        % (len(m.holes), M.STANDOFF_LOW_H, L["floor_top"], L["pcb_bot"], M.STANDOFF_HEIGHT, L["plate_bot"], worst,
           "" if not bad else "; NOT REACHING: %s" % bad))

    # stack heights against the switch drawing: case bottom on the PCB top, shoulder on the plate top
    e = []
    for k in (m.keys[0], next(k for k in m.keys if k["turn"])):
        s = by["switch " + k["ref"]]
        bb = s.bounding_box()
        e += [abs(bb.max.Z - (L["plate_top"] + M.SW_ABOVE_PLATE)), s.distance_to(m.pcb), s.distance_to(m.plate),
              abs(bb.min.Z - (L["plate_top"] - M.SW_POST_BELOW_SHOULDER))]
    st = [abs(L["plate_top"] - L["pcb_top"] - M.SW_SHOULDER_TO_CASE), abs(M.PLATE_T - 1.2), abs(M.PCB_T - 1.2),
          abs(L["sw_top"] - L["plate_top"] - 3.35), abs(L["plate_bot"] - L["pcb_top"] - 1.30), abs(L["pcb_bot"] - L["floor_top"] - 4.0)]
    rec("PASS" if max(e) < 1e-6 and max(st) < 1e-6 else "FAIL", "stack heights vs sources",
        "PCB top -> plate top %.2f (= shoulder to case bottom 2.50), housing %.2f above the plate (3.35), post end %.2f below the PCB "
        "bottom; switch touches the PCB top and the plate top (gaps %.1e); plate %.1f, PCB %.1f, spacer %.2f, lower standoff %.1f"
        % (L["plate_top"] - L["pcb_top"], L["sw_top"] - L["plate_top"], L["pcb_bot"] - (L["plate_top"] - M.SW_POST_BELOW_SHOULDER),
           max(e), M.PLATE_T, M.PCB_T, M.STANDOFF_HEIGHT, M.STANDOFF_LOW_H))
    rec("WARN", "OPEN: upper spacer reading",
        "1.30 = 2.50 - 1.20 assumes the 1.20 board in Gateron's section is the PCB and the case bottom rests on it; the sheet also "
        "gives 1.20 as latch-to-shoulder (= plate). If the case bottom does not touch the PCB the spacer is set by the latches, not "
        "by 2.50: measure a sample (ASSEMBLY.md)")

    # plate top = top of the enclosure, flush: nothing of the case above the plate underside
    cbb = m.case.bounding_box()
    enc = [s.bounding_box().max.Z for n, g, s, c, r, p in inst if g in ("case", "pcb", "standoff", "spacer", "tape", "usb", "usb_tail", "part")]
    pbb = m.plate.bounding_box()
    ok = cbb.max.Z <= L["plate_bot"] + 1e-6 and max(enc) <= L["plate_bot"] + 1e-6 and abs(pbb.max.Z - L["plate_top"]) < 1e-6
    rec("PASS" if ok else "FAIL", "plate top = enclosure top",
        "plate top Z %+.2f is the top surface (case rim Z %+.2f under the plate, highest enclosed part %+.2f); side face runs from %+.2f "
        "to %+.2f in one plane with a %.2f tape line at Z %+.2f; only switches, caps and the %.1f mm screw heads stand above it"
        % (pbb.max.Z, cbb.max.Z, max(enc), L["floor_bot"], pbb.max.Z, M.TAPE_T, L["wall_top"], M.SCREW_HEAD_K))

    # USB-C: middle of the back edge, mouth out, cutout parameter vs the receptacle on the PCB
    u, uc = m.usb, m.usb_cut
    j1 = next(p for p in b["parts"] if p["ref"] == "J1")
    dx = u["X"] - m.BW / 2
    ok = abs(dx) < 0.05 and j1["side"] == "B" and abs(j1["rot"] % 360) < 1e-6 and u["Y_mouth"] > m.BH
    rec("PASS" if ok else "FAIL", "USB-C on the back edge centre", "%s %s side, rot %g, X %.3f vs board centre %.3f (dX %+.3f), mouth Y %.2f "
        "past the PCB back edge %.2f (straight out)" % (j1["fp"], j1["side"], j1["rot"], u["X"], m.BW / 2, dx, u["Y_mouth"], m.BH))
    diff = max(abs(uc["W"] - uc["W_auto"]), abs(uc["H"] - uc["H_auto"]))
    rec("PASS" if diff < 0.01 else "WARN", "USB-C cutout parameter",
        "USB_CUTOUT %.2f x %.2f (%s); auto from the PCB receptacle %.2f x %.2f%s; choice: %s"
        % (uc["W"], uc["H"], "fixed" if uc["fixed"] else "auto", uc["W_auto"], uc["H_auto"],
           "" if diff < 0.01 else " -- receptacle changed: review USB_CUTOUT_W/H in model.py", M.USB_RECEPTACLE))
    t = getattr(m, "usb_tails", None)
    if t and t["n"]:
        tl = by["J1 tails"]
        dpl = tl.distance_to(m.plate)
        dsw = min(by["switch " + k["ref"]].distance_to(tl) for k in m.keys if math.hypot(k["X"] - u["X"], k["Y"] - u["Y_in"]) < 25)
        rec("PASS" if dpl > 0.1 and dsw > 0.1 else "FAIL", "USB-C leads above the PCB",
            "%d THT leads of %s stick %.2f (signal) / %.2f (shell) out of the PCB top%s; to plate underside %.2f mm, nearest switch %.2f mm"
            % (t["n"], t["fp"], t["signal"], t["shell"], "" if t["known"] else " (UNVERIFIED default)", dpl, dsw))
    else:
        rec("PASS", "USB-C leads above the PCB", "none (%s)" % (t["fp"] if t else "no J1"))


def main():
    t0 = time.time()
    m = M.Model().build()
    L, d = m.L, m.data
    xy = m.xy

    # ---------- 1. boards match KiCad ----------
    b = d["board"]
    xs = [p[0] for p in b["outline"]]
    ys = [p[1] for p in b["outline"]]
    cb0 = m.case_box                        # plate = case outer outline (plate-outline.json, 2.3 mm beyond the PCB outline)
    for name, solid, z0, t, ex in (("pcb", m.pcb, L["pcb_bot"], M.PCB_T, (0, 0, max(xs) - min(xs), max(ys) - min(ys))),
                                   ("plate", m.plate, L["plate_bot"], M.PLATE_T, cb0)):
        bb = solid.bounding_box()
        err = max(abs(bb.min.X - ex[0]), abs(bb.min.Y - ex[1]), abs(bb.max.X - ex[2]), abs(bb.max.Y - ex[3]),
                  abs(bb.min.Z - z0), abs(bb.max.Z - z0 - t))
        rec("PASS" if err < 1e-3 else "FAIL", name + " outline bbox", "%.3f x %.3f x %.2f mm, max error %.1e mm vs %s"
            % (bb.size.X, bb.size.Y, bb.size.Z, err, "Edge.Cuts" if name == "pcb" else "plate-outline.json"))
    top = m.pcb.faces().sort_by(M.Axis.Z)[-1]
    got = sorted(circles(top))
    want = []
    for p in b["parts"]:
        want += [(h["x"], h["y"], h["dx"] / 2) for h in p["holes"] if abs(h["dx"] - h["dy"]) < 1e-6]
    for s in b["switches"]:
        want += [(h["x"], h["y"], h["dx"] / 2) for h in s["holes"]]
    want += [(h["x"], h["y"], h["drill"] / 2) for h in b["standoffs"]]
    want = sorted((round(xy(x, y)[0], 4), round(xy(x, y)[1], 4), round(r, 4)) for x, y, r in want)
    oval = sum(1 for p in b["parts"] for h in p["holes"] if abs(h["dx"] - h["dy"]) > 1e-6)
    match = len(got) == len(want) and all(abs(a[0] - c[0]) < 0.005 and abs(a[1] - c[1]) < 0.005 and abs(a[2] - c[2]) < 0.005
                                          for a, c in zip(got, want))
    rec("PASS" if match else "FAIL", "pcb round holes vs KiCad pads", "%d in the solid, %d drilled round pads in KiCad (+%d slots)"
        % (len(got), len(want), oval))
    ptop = m.plate.faces().sort_by(M.Axis.Z)[-1]
    pc = circles(ptop)
    plate_holes = sorted((x, y) for x, y, r in pc)
    pcb_holes = sorted((round(h["X"], 4), round(h["Y"], 4)) for h in m.holes)
    kplate = sorted((round(xy(h["x"], h["y"])[0], 4), round(xy(h["x"], h["y"])[1], 4)) for h in d["plate"]["standoffs"])
    ok = len(plate_holes) == len(m.holes) and all(math.dist(a, c) < 0.005 for a, c in zip(plate_holes, pcb_holes)) and \
        all(math.dist(a, c) < 0.005 for a, c in zip(kplate, pcb_holes))
    rec("PASS" if ok else "FAIL", "plate holes = PCB holes", "%d plate M2 holes, all within 0.005 mm of the PCB standoff holes"
        % len(plate_holes))
    ncut = len(ptop.inner_wires()) - len(pc)
    cuts = []
    for w in ptop.inner_wires():
        if not all(e.geom_type == GeomType.CIRCLE for e in w.edges()):
            c = w.bounding_box().center()
            cuts.append((c.X, c.Y))
    worst = max(min(math.hypot(k["X"] - cx, k["Y"] - cy) for cx, cy in cuts) for k in m.keys)
    rec("PASS" if ncut == 76 and worst < 0.01 else "FAIL", "plate cut-outs at switch centres",
        "%d cut-outs, worst centre offset %.4f mm" % (ncut, worst))
    # layout.json consistency
    lay = {k["id"]: k for k in d["layout"]["keys"]}
    worst_p, worst_r = 0, 0
    # key-area origin = SW1 (R1C1) minus its layout position
    r1 = next(s for s in b["switches"] if s["ref"] == "SW1")
    ox, oy = r1["x"] - lay["R1C1"]["x"], r1["y"] - lay["R1C1"]["y"]
    for q in lay.values():
        s = min(b["switches"], key=lambda s: math.hypot(s["x"] - ox - q["x"], s["y"] - oy - q["y"]))
        worst_p = max(worst_p, math.hypot(s["x"] - ox - q["x"], s["y"] - oy - q["y"]))
        worst_r = max(worst_r, abs(((s["rot"] + q["rot"]) + 180) % 360 - 180))
    rec("PASS" if worst_p < 0.01 and worst_r < 0.01 else "FAIL", "switches vs pcb/layout.json",
        "76 keys, worst position %.4f mm, worst rotation %.4f deg (4 at +-20)" % (worst_p, worst_r))

    # ---------- 2. stack consistency ----------
    mism = M.STANDOFF_HEIGHT + M.PLATE_T - M.SW_BELOW_PLATE_TOP
    rec("PASS" if abs(mism) < 0.01 else "FAIL", "upper spacer = switch geometry",
        "STANDOFF_HEIGHT %.2f + plate %.2f vs switch shoulder to case bottom %.2f [SPEC KS-33CF10B030NW-D272]: %+.2f mm"
        % (M.STANDOFF_HEIGHT, M.PLATE_T, M.SW_BELOW_PLATE_TOP, mism))
    post = L["plate_bot"] - L["floor_top"]
    ok = abs(post - (M.STANDOFF_LOW_H + M.PCB_T + M.STANDOFF_HEIGHT)) < 1e-6 and abs(L["plate_bot"] - L["pcb_top"] - M.STANDOFF_HEIGHT) < 1e-6 \
        and abs(L["pcb_bot"] - L["floor_top"] - M.STANDOFF_LOW_H) < 1e-6
    rec("PASS" if ok else "FAIL", "post stack",
        "floor top %+.2f | lower standoff %.1f | PCB %.1f | upper spacer %.1f | plate %.1f: floor top to plate underside %.2f mm "
        "(one post of two parts per hole; the floor never touches the PCB)" % (L["floor_top"], M.STANDOFF_LOW_H, M.PCB_T, M.STANDOFF_HEIGHT,
                                                                       M.PLATE_T, post))
    air = M.STANDOFF_LOW_H - m.tallest[1]
    rec("PASS" if air >= M.BOTTOM_CLEARANCE_MIN - 1e-9 else "FAIL", "floor clears the tallest bottom part",
        "lower standoff %.2f - tallest %s %.2f = %.2f mm air (>= %.1f); next tallest %s"
        % (M.STANDOFF_LOW_H, m.tallest[0], m.tallest[1], air, M.BOTTOM_CLEARANCE_MIN,
           ", ".join("%s %.2f" % (n, h) for n, h in sorted(((n, h) for n, h in m.bottom_heights.items()), key=lambda x: -x[1])[1:4])))
    bo = M.SW_CAP_SEAT - M.SW_TRAVEL
    rec("PASS" if bo > 0 else "FAIL", "cap clears housing at bottom-out",
        "%.2f mm (cap seat %.2f - travel %.2f; cap seat scaled off the Gateron drawing, F5 cap UNVERIFIED)" % (bo, M.SW_CAP_SEAT, M.SW_TRAVEL))

    # ---------- 3. case outline, wall, plate flush, PCB clearance ----------
    pf = Face(m.plate.faces().sort_by(M.Axis.Z)[-1].outer_wire())          # plate outline without its holes / cut-outs
    pf = pf.moved(Location((0, 0, -pf.center().Z)))                        # to Z 0, where the case outline is
    cf = m.outer_face
    eps = 0.005                                  # coincident identical outlines confuse OCC booleans: test containment with a 5 um margin
    pa, pc_ = extrude(pf, amount=1.0, dir=(0, 0, 1)), extrude(cf, amount=1.0, dir=(0, 0, 1))
    pa_big, pc_big = extrude(M._off(pf, eps), amount=1.0, dir=(0, 0, 1)), extrude(M._off(cf, eps), amount=1.0, dir=(0, 0, 1))
    out_a = pa.volume - inter_vol(pa, pc_big)                                # plate area outside the case outline (+ 5 um)
    out_c = pc_.volume - inter_vol(pc_, pa_big)                              # case area outside the plate outline (+ 5 um)
    sym = out_a + out_c
    pb, cb = m.plate.bounding_box(), m.case.bounding_box()
    edge = max(abs(pb.min.X - cb.min.X), abs(pb.min.Y - cb.min.Y), abs(pb.max.X - cb.max.X), abs(pb.max.Y - cb.max.Y))
    ring = m.case.intersect(Face.make_rect(1000, 1000, M.Plane.XY.offset(0.5)))      # wall section at Z 0.5 (above the USB opening)
    ring = max(ring.faces(), key=lambda f: f.area)
    wmin = ring.outer_wire().distance_to(ring.inner_wires()[0])
    rec("PASS" if sym < 0.01 and edge < 1e-3 else "FAIL", "plate flush with the case outer face",
        "plate outline vs case outer outline: area difference %.4f mm2 of %.0f, bounding boxes %.1e mm apart; plate %s, "
        "case top face at Z %.2f, plate underside %.2f (tape %.2f)" % (sym, cf.area, edge, "on the wall tops", L["wall_top"],
                                                                      L["plate_bot"], M.TAPE_T))
    rec("PASS" if wmin >= 2.0 - 1e-3 and wmin >= M.CASE_WALL - 1e-3 else "FAIL", "wall thickness >= 2.0",
        "thinnest wall %.3f mm (CASE_WALL %.1f) all round the outline; floor %.1f mm" % (wmin, M.CASE_WALL, M.CASE_FLOOR_T))
    slab = Box(1000, 1000, L["wall_top"] - L["pcb_bot"] - 0.1, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(
        Location((0, 0, L["pcb_bot"] + 0.05)))
    walls = m.case & slab
    dpcb = m.pcb.distance_to(walls)
    rec("PASS" if abs(dpcb - M.CASE_GAP) < 2e-3 else "FAIL", "case walls clear the PCB by CASE_GAP",
        "min %.3f mm (CASE_GAP %.2f, uniform: the PCB outline is the case outline offset by 2.3)" % (dpcb, M.CASE_GAP))
    dpl = m.plate.distance_to(m.case)
    rec("PASS" if abs(dpl - M.TAPE_T) < 1e-3 else "FAIL", "plate sits on the wall tops",
        "plate to case %.3f mm = tape %.2f (wall top Z %.2f, plate underside Z %.2f); switch / cap footprint beyond the plate: none"
        % (dpl, M.TAPE_T, L["wall_top"], L["plate_bot"]))
    # edge fixing: how far is any point of the plate edge from the nearest screw
    sam = [m.outer_face.outer_wire().position_at(i / 600) for i in range(600)]
    far = max(min(math.hypot(p.X - h["X"], p.Y - h["Y"]) for h in m.holes) for p in sam)
    rec("INFO", "plate edge vs screws", "farthest plate-edge point is %.1f mm from the nearest of the %d screws; the walls (2.0 mm) "
        "cannot take a boss, so the edge is held by %.2f mm film tape on the wall tops (README)" % (far, len(m.holes), M.TAPE_T))

    # ---------- 4. overlaps between all parts ----------
    inst = list(m.instances())
    bbs = [s.bounding_box() for _, _, s, _, _, _ in inst]
    over, allowed, checked, failed_bool, swpcb = [], {}, 0, [], []
    for i, j in itertools.combinations(range(len(inst)), 2):
        gi, gj = inst[i][1], inst[j][1]
        if not bb_overlap(bbs[i], bbs[j]):
            continue
        checked += 1
        v = inter_vol(inst[i][2], inst[j][2])
        key = frozenset((gi, gj))
        if key == SWITCH_PCB:
            if v != v:
                failed_bool.append((inst[i][0], inst[j][0]))      # a failed boolean is never a pass
            elif v > VOL_EPS:
                swpcb.append(v)
            continue
        if v != v:
            failed_bool.append((inst[i][0], inst[j][0]))
        elif v > VOL_EPS:
            if key in ALLOWED:
                allowed.setdefault(key, []).append(v)
            else:
                over.append((inst[i][0], inst[j][0], v))
    rec("PASS" if not over and not failed_bool else "FAIL", "no part overlaps",
        "%d parts, %d bbox-overlapping pairs intersected, %d real overlaps%s" % (
            len(inst), checked, len(over), "" if not over else ": " + "; ".join("%s / %s %.3f mm3" % o for o in over[:8])))
    rec("PASS" if not swpcb else "FAIL", "switch pegs / post fit the PCB holes",
        "no overlap between the 76 switches (2 pegs dia %.2f at +-%.3f, post dia %.1f) and the PCB" % (M.SW_PEG_D, M.SW_PEG_X, M.SW_POST_D)
        if not swpcb else "%d switches overlap the PCB (%.2f mm3 each at most): the PCB footprint is not yet the Gateron one "
        "(needs 2 holes >= dia %.2f at +-%.3f and a dia 5.20 centre hole); regenerate the PCB, then re-run" % (len(swpcb), max(swpcb), M.SW_PEG_D, M.SW_PEG_X))
    if failed_bool:
        rec("FAIL", "boolean failures", "; ".join("%s / %s" % p for p in failed_bool[:8]))
    for key, vs in allowed.items():
        rec("INFO", "intended fit " + "/".join(sorted(key)), "%d pairs, %.3f mm3 each: %s" % (len(vs), max(vs), ALLOWED[key]))

    # bottom-out: caps and stems moved down by the travel
    caps = [(n, s.moved(Location((0, 0, -M.SW_TRAVEL)))) for n, g, s, c, r, p in inst if g in ("cap", "stem")]
    others = [(n, s) for n, g, s, c, r, p in inst if g in ("switch", "screw_top", "plate")]
    bo_over, bo_min = [], 1e9
    for cn, cs in caps:
        cb = cs.bounding_box()
        for on, os_ in others:
            ob = os_.bounding_box()
            if not bb_overlap(cb, ob, -3.0):
                continue
            v = inter_vol(cs, os_)
            if v > VOL_EPS or v != v:
                bo_over.append((cn, on, v))
            if on.startswith("screw"):
                bo_min = min(bo_min, cs.distance_to(os_))
    rec("PASS" if not bo_over else "FAIL", "caps at bottom-out", "caps + stems moved -%.1f: no contact with switch housings, "
        "plate or top screw heads%s" % (M.SW_TRAVEL, "" if bo_min > 1e8 else "; closest cap-to-screw-head %.2f mm" % bo_min)
        if not bo_over else str(bo_over[:5]))

    # ---------- 5. cap gaps ----------
    capsr = [(n, s) for n, g, s, c, r, p in inst if g == "cap"]
    kk = {r: k for k in m.keys for r in [k["ref"]]}
    gmin, gpair, bad = 1e9, None, []
    for (na, sa), (nb, sb) in itertools.combinations(capsr, 2):
        ka, kb = kk[na.split()[-1]], kk[nb.split()[-1]]
        if math.hypot(ka["X"] - kb["X"], ka["Y"] - kb["Y"]) > 27:
            continue
        g = sa.distance_to(sb)
        if g < gmin:
            gmin, gpair = g, (na, nb)
        if g < M.MIN_CAP_GAP:
            bad.append((na, nb, g))
    rec("PASS" if not bad else "FAIL", "cap gap >= %.2f mm" % M.MIN_CAP_GAP,
        "min %.3f mm (%s / %s)%s" % (gmin, gpair[0], gpair[1], "" if not bad else "; %d pairs below" % len(bad)))

    # ---------- 6. USB-C opening ----------
    j1 = next(p for p in d["board"]["parts"] if p["ref"] == "J1")
    sh = [h for h in j1["holes"] if h["num"] == "SH"]
    jx = sum(xy(h["x"], h["y"])[0] for h in sh) / len(sh)
    u, uc = m.usb, m.usb_cut
    cx0, cy0, cx1, cy1 = m.case_box
    ywall = uc["y_outer"] - M.CASE_WALL / 2
    r_ = M.USB_CUTOUT_R
    empty = all(not m.case.is_inside(Vector(uc["X"] + sx * (uc["W"] / 2 - 0.2), ywall, uc["Z"] + sz * (uc["H"] / 2 - 0.2 - (r_ if sx else 0))))
                for sx in (-1, 0, 1) for sz in (-1, 1))
    solid_out = all(m.case.is_inside(Vector(uc["X"] + sx * (uc["W"] / 2 + 0.3), ywall, uc["Z"])) for sx in (-1, 1)) and \
        m.case.is_inside(Vector(uc["X"], ywall, uc["Z"] - uc["H"] / 2 - 0.1)) and m.case.is_inside(Vector(uc["X"], ywall, uc["Z"] + uc["H"] / 2 + 0.1))
    uw = Box(u["W"], u["Y_mouth"] - u["Y_in"], u["H"], align=(Align.CENTER, Align.MIN, Align.MAX)).moved(
        Location((u["X"], u["Y_in"], L["pcb_bot"])))
    clr = uw.distance_to(m.case)
    side_w, side_h = (uc["W"] - u["W"]) / 2, (uc["H"] - u["H"]) / 2
    ok = abs(uc["X"] - jx) < 0.01 and abs(uc["X"] - u["X"]) < 0.01 and empty and solid_out and clr >= 0.2 - 1e-3 and \
        min(side_w, side_h) >= M.USB_CLEARANCE_MIN - 1e-6
    rec("PASS" if ok else "FAIL", "USB-C opening clears the connector",
        "opening X %.3f, connector shell-pin centre X %.3f (dX %.4f), Z centre %.3f = shell centre; probes inside %s, "
        "outside %s; %.2f x %.2f mm opening (shell %.2f x %.2f + %.2f / %.2f each side, >= %.1f; R %.1f), shell box (sharp corners) to case %.2f mm, "
        "%.1f mm lead-in chamfer; receptacle mouth %.2f mm %s the outer wall face"
        % (uc["X"], jx, uc["X"] - jx, uc["Z"], "empty" if empty else "HIT", "solid" if solid_out else "EMPTY",
           uc["W"], uc["H"], u["W"], u["H"], side_w, side_h, M.USB_CLEARANCE_MIN, M.USB_CUTOUT_R, clr, M.USB_CHAMFER,
           abs(u["Y_mouth"] - uc["y_outer"]), "beyond" if u["Y_mouth"] > uc["y_outer"] else "behind"))
    mouth = u["Y_mouth"] - uc["y_outer"]
    rec("INFO", "USB-C mouth position", "mouth %+.2f mm from the case outer face (+ = receptacle sticks out of the opening); "
        "a plug body larger than the opening seats against the wall face" % mouth)

    # ---------- 7. floor holes and posts on the 20 holes ----------
    axes = []
    for f in m.case.faces():
        if f.geom_type == GeomType.CYLINDER and abs(f.radius - M.BOSS_HOLE / 2) < 1e-6:
            c = BRepAdaptor_Surface(f.wrapped).Cylinder().Axis().Location()
            axes.append((c.X(), c.Y()))
    found = [min(math.hypot(a[0] - h["X"], a[1] - h["Y"]) for a in axes) if axes else 1e9 for h in m.holes]
    sc = [s.center() for n, g, s, c, r, p in inst if g in ("screw_top", "screw_bottom", "standoff", "spacer")]
    sdev = max(min(math.hypot(c.X - h["X"], c.Y - h["Y"]) for h in m.holes) for c in sc)
    rec("PASS" if max(found) < 0.005 and len(m.holes) >= 20 else "FAIL", "floor holes on the PCB holes",
        "%d floor holes (M2 clearance %.1f) found, worst axis offset %.4f mm from the KiCad holes; screws, standoffs and spacers %.4f mm"
        % (len(m.holes), M.BOSS_HOLE, max(found), sdev))
    lc = min(m.holes, key=lambda h: h["lower_clear_2d"])
    uc_ = min(m.holes, key=lambda h: h["standoff_clear_2d"])
    st = "PASS" if lc["lower_clear_2d"] > 0.1 else "WARN"
    rec(st, "lower standoffs vs bottom parts",
        "hex AF %.1f; tightest plan-view clearance to a part body (courtyard - %.2f) or switch peg: %.2f mm at %s (%s); "
        "all others >= %.2f mm" % (M.STANDOFF_AF, M.COURTYARD_EXCESS, lc["lower_clear_2d"], lc["ref"], lc["lower_nearest"],
                                   sorted(h["lower_clear_2d"] for h in m.holes)[1]))
    rec("PASS" if uc_["standoff_clear_2d"] > 0.3 else "WARN", "upper spacers vs switch housings",
        "tightest plan-view clearance to a switch bottom housing %.2f mm at %s (lower body 13.95 = spec 14.00 -0.05)" % (uc_["standoff_clear_2d"], uc_["ref"]))

    # ---------- 8. bottom side clearance ----------
    parts = [(n, s) for n, g, s, c, r, p in inst if g in ("part", "usb")]
    lowest = min(s.bounding_box().min.Z for n, s in parts)
    dfloor = lowest - L["floor_top"]
    dcase = min(s.distance_to(m.case) for n, s in parts)
    dpcbcase = m.pcb.distance_to(m.case & Box(1000, 1000, L["wall_top"] - L["floor_top"], align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(
        Location((0, 0, L["floor_top"]))))
    ipcb = inter_vol(m.pcb, m.case)
    rec("PASS" if dfloor >= M.BOTTOM_CLEARANCE_MIN - 1e-6 and dcase > 0 and ipcb < VOL_EPS else "FAIL",
        "PCB and bottom parts clear the case",
        "tallest %s %.2f mm; lowest part Z %.2f, floor top %.2f: %.2f mm air (>= %.1f); nearest any case surface %.2f mm; "
        "PCB to case %.2f mm, overlap %.3f mm3; %s" % (m.tallest[0], m.tallest[1], lowest, L["floor_top"], dfloor,
                                                    M.BOTTOM_CLEARANCE_MIN, dcase, dpcbcase, ipcb, M.DNP_NOTE))

    # ---------- 9. screws ----------
    th = M.STANDOFF_LOW_H
    e_top = m.top_screw_l - m.top_stack
    e_bot = m.bot_screw_l - M.CASE_FLOOR_T
    gap = th - e_top - e_bot
    st = "PASS" if gap >= M.SCREW_TIP_GAP - 1e-9 and min(e_top, e_bot) >= M.ENGAGE_MIN - 1e-9 else "FAIL"
    rec(st, "screw lengths / thread", "top M2x%g (plate %.1f + spacer %.1f + PCB %.1f = %.1f, engages %.2f mm), bottom M2x%g (floor %.1f, "
        "engages %.2f mm) in the %.1f mm lower standoff; tips %.2f apart (>= %.1f); both stock lengths; thread %.1f mm = %d threads at 0.4 pitch minimum"
        % (m.top_screw_l, M.PLATE_T, M.STANDOFF_HEIGHT, M.PCB_T, m.top_stack, e_top, m.bot_screw_l, M.CASE_FLOOR_T, e_bot, th, gap,
           M.SCREW_TIP_GAP, M.ENGAGE_MIN, round(M.ENGAGE_MIN / 0.4)))
    rec("PASS" if M.FOOT_H >= M.SCREW_HEAD_K + 0.3 else "FAIL", "bottom screw heads clear the desk",
        "head %.1f mm below the floor, feet %.1f mm" % (M.SCREW_HEAD_K, M.FOOT_H))

    # ---------- 10. split halves ----------
    lv, rv, cv = m.case_left.volume, m.case_right.volume, m.case.volume
    lr = inter_vol(m.case_left, m.case_right)
    bl, br = m.case_left.bounding_box(), m.case_right.bounding_box()
    s = m.split_x
    lap = M.SPLIT_LAP + M.SPLIT_FIT_GAP
    post_cl = min(min(abs(h["X"] - s), abs(h["X"] - (s + lap))) if not (s < h["X"] < s + lap) else 0.0 for h in m.holes)
    cut_post = [h["ref"] for h in m.holes if s - M.SPLIT_POST_CLEAR < h["X"] < s + lap + M.SPLIT_POST_CLEAR]
    usb_cl = min(abs(uc["X"] - uc["W"] / 2 - M.USB_CHAMFER - (s + lap)), abs(uc["X"] + uc["W"] / 2 + M.USB_CHAMFER - s)) \
        if not (uc["X"] - uc["W"] / 2 - M.USB_CHAMFER < s + lap and s < uc["X"] + uc["W"] / 2 + M.USB_CHAMFER) else 0.0
    ok = lr < VOL_EPS and not cut_post and usb_cl >= M.SPLIT_USB_CLEAR - 1e-6 and abs((lv + rv) - cv) < 0.01 * cv and \
        max(bl.size.X, bl.size.Y, br.size.X, br.size.Y) < 180
    rec("PASS" if ok else "FAIL", "case split", "plane X %.2f (board centre %+.1f), lap %.1f, fit gap %.2f; halves %.1f x %.1f "
        "and %.1f x %.1f mm (height %.1f, fit a 180 x 180 bed); overlap %.4f mm3; volumes %.1f + %.1f = %.1f of %.1f cm3 (fit gap removes %.2f); "
        "nearest post %.1f mm from the lap zone, USB opening %.1f mm"
        % (s, s - m.BW / 2, M.SPLIT_LAP, M.SPLIT_FIT_GAP, bl.size.X, bl.size.Y, br.size.X, br.size.Y, bl.size.Z, lr,
           lv / 1e3, rv / 1e3, (lv + rv) / 1e3, cv / 1e3, (cv - lv - rv) / 1e3, post_cl, usb_cl))

    # printable solids: valid B-rep and closed (manifold) STL from build.py
    for name, shp in (("case", m.case), ("case-left", m.case_left), ("case-right", m.case_right)):
        f = os.path.join(HERE, "stl", name + ".stl")
        tight = stl_closed(f) if os.path.exists(f) else None
        rec("PASS" if shp.is_valid and tight else "FAIL", "printable " + name,
            "B-rep valid %s, %s" % (shp.is_valid, "STL missing (run build.py)" if tight is None else
                                    "STL closed (every edge shared by 2 triangles)" if tight else "STL has open edges"))

    # ---------- 11. feet ----------
    fc = min(math.hypot(fx - h["X"], fy - h["Y"]) - M.FOOT_D / 2 - M.SCREW_HEAD_D / 2 for fx, fy in m.feet for h in m.holes)
    rec("PASS" if fc > 0 else "WARN", "feet clear of screw heads", "%d feet D%.0f x %.1f; nearest bottom screw head %.1f mm"
        % (len(m.feet), M.FOOT_D, M.FOOT_H, fc))

    # ---------- 12. params.json = the model ----------
    pj = os.path.join(HERE, "params.json")
    if os.path.exists(pj):
        P = json.load(open(pj))
        ok = (abs(P["case"]["wall"] - M.CASE_WALL) < 1e-9 and abs(P["case"]["gap_pcb_to_wall"] - M.CASE_GAP) < 1e-9 and
              abs(P["case"]["floor"] - M.CASE_FLOOR_T) < 1e-9 and abs(P["standoff"]["lower_height"] - M.STANDOFF_LOW_H) < 1e-9 and
              abs(P["standoff"]["upper_height"] - M.STANDOFF_HEIGHT) < 1e-9 and abs(P["tallest_bottom_part"]["height"] - m.tallest[1]) < 1e-9 and
              P["screws"]["top"]["length"] == m.top_screw_l and P["screws"]["bottom"]["length"] == m.bot_screw_l)
        rec("PASS" if ok else "FAIL", "params.json", "wall %.1f, gap %.1f, floor %.1f, standoffs %.1f + %.1f, tallest %.2f, screws M2x%g / M2x%g"
            % (P["case"]["wall"], P["case"]["gap_pcb_to_wall"], P["case"]["floor"], P["standoff"]["lower_height"], P["standoff"]["upper_height"],
               P["tallest_bottom_part"]["height"], P["screws"]["top"]["length"], P["screws"]["bottom"]["length"]))
    else:
        rec("FAIL", "params.json", "missing (run build.py)")

    # ---------- 13. the assembly against the source facts (ASSEMBLY.md) ----------
    source_checks(m, inst)

    # ---------- 14. heights ----------
    lv_ = sorted(L.items(), key=lambda kv: kv[1])
    print("\nZ levels (mm, Z 0 = PCB top):")
    for k, v in reversed(lv_):
        print("  %-10s %+7.2f" % (k, v))
    cs = m.summary()["case_size"]
    rec("INFO", "heights", "cap top %.2f above PCB top; case floor bottom -> cap top %.2f mm, + feet %.2f mm; "
        "case %.2f x %.2f x %.2f mm; PCB bottom -> floor top %.2f mm"
        % (L["cap_top"], L["cap_top"] - L["floor_bot"], L["cap_top"] - L["foot_bot"], cs[0], cs[1], cs[2], m.floor_gap))
    rec("INFO", "placeholders", "switch corner radii and stem well, cap corner + wall, USB-C body height, part heights, feet, standoff AF, tape: UNVERIFIED (switch dimensions otherwise from the Gateron spec sheet)")

    nf = sum(1 for r in rows if r[0] == "FAIL")
    nw = sum(1 for r in rows if r[0] == "WARN")
    print("\n%s: %d FAIL, %d WARN (%.0f s)" % ("CHECKS FAILED" if nf else "ALL CHECKS PASSED", nf, nw, time.time() - t0))
    os.makedirs(M.OUT, exist_ok=True)
    with open(os.path.join(M.OUT, "check-report.txt"), "w") as f:
        for r in rows:
            f.write("%-4s %-34s %s\n" % r)
        f.write("%d FAIL, %d WARN\n" % (nf, nw))
    return 1 if nf else 0


if __name__ == "__main__":
    sys.exit(main())
