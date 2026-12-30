#!/usr/bin/env python3
"""Geometry checks on the CAD (run cad/src/build.py first; make cad runs both).

    ~/.cache/steno-cad-venv/bin/python cad/src/check.py          # exit 1 on any FAIL

Writes the report to cad/out/check-report.txt as well.
"""
import itertools, json, math, os, re, sys, time

SRC = os.path.dirname(os.path.abspath(__file__))
HERE = os.path.dirname(SRC)                      # cad/ (params.json, step/, stl/, renders/, out/)
sys.path.insert(0, SRC)
import model as M                                    # noqa: E402
import wireless_checks                                 # noqa: E402
from build123d import Align, Box, Face, GeomType, Location, Plane, RectangleRounded, Vector, extrude   # noqa: E402
from OCP.BRepAdaptor import BRepAdaptor_Surface                # noqa: E402

VOL_EPS = 1e-3            # mm^3: anything smaller is a touching contact, not an overlap
ALLOWED = {frozenset(("screw_top", "standoff")): "M2 thread in the lower standoff bore (intended)",
           frozenset(("screw_bottom", "standoff")): "M2 thread in the lower standoff bore (intended)",
           frozenset(("screw_bottom", "spacer")): "M2 thread in the tapped upper spacer (TOP_SCREW_MODE below, intended)"}
if M.DONGLE8:
    ALLOWED[frozenset(("case", "receiver"))] = "crush ribs of the receiver pocket (size checked in 'receiver pocket')"
STANDIN_ELEC = ("batt_conn", "radio")           # rev C stand-ins at provisional spots: a clash with board items is the board's to fix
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
    NH = len(m.holes)                               # one standoff stack per PCB hole (22 now)
    want = {"pcb": 1, "plate": 1, "case": 1, "switch": 76, "stem": 76, "cap": 76, "standoff": NH, "spacer": NH, "washer": NH if M.WASHER_T > 0 else 0,
            "screw_top": NH if M.TOP_SCREW_MODE != "below" else 0, "screw_bottom": NH, "usb": 1,
            "power_sw": 1, "button_cap": 1, "batt_conn": 1, "radio": 1, "cell": 1, "receiver": 1}
    if not M.DONGLE8:
        want.update(latch_pusher=1, latch_button=1, latch_spring=1)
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

    # switch orientation: every switch as drawn (sensor south), sensor at SW_SENSOR_OFFSET
    wrong = [k["id"] for k in m.keys if k["turn"] != 0 or k["id"] in M.SW_TURN_EXCEPT]
    serr = max(max(abs(k["sensor_local"][0]), abs(abs(k["sensor_local"][1]) - M.SW_SENSOR_OFFSET)) for k in m.keys)
    nt = sum(1 for k in m.keys if k["turn"])
    rec("PASS" if not wrong and serr < 0.01 else "FAIL", "switch orientation (sensor side)",
        "%d switches turned 180 deg, %d as drawn (all must be: sensor south, LED window north); every key's Hall sensor %.2f mm "
        "from the switch centre (worst error %.4f)%s" % (nt, 76 - nt, M.SW_SENSOR_OFFSET, serr,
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
        lo, sp = by["standoff " + h["ref"]], by["spacer " + h["ref"]]
        wa = by["washer " + h["ref"]] if M.WASHER_T > 0 else sp          # no washer: the printed spacer reaches the plate itself
        bl, bs, bw = lo.bounding_box(), sp.bounding_box(), wa.bounding_box()
        e = max(abs(bl.min.Z - L["floor_top"]), abs(bl.max.Z - L["pcb_bot"]), abs(bs.min.Z - L["pcb_top"]), abs(bs.max.Z - bw.min.Z) if M.WASHER_T > 0 else 0.0,
                abs(bw.max.Z - L["plate_bot"]))
        t = max(lo.distance_to(m.case), lo.distance_to(m.pcb), sp.distance_to(m.pcb), sp.distance_to(wa) if M.WASHER_T > 0 else 0.0, wa.distance_to(m.plate))
        worst = max(worst, e, t)
        if e > 1e-6 or t > 1e-6:
            bad.append(h["ref"])
    rec("PASS" if not bad else "FAIL", "standoff reach", "%d posts: lower %.2f from floor top %+.2f to PCB bottom %+.2f, upper %.2f from PCB top "
        "to plate underside %+.2f (optional printed spacer %.2f, washer %.2f); each part touches both neighbours (worst gap %.1e mm)%s"
        % (len(m.holes), M.STANDOFF_LOW_H, L["floor_top"], L["pcb_bot"], M.STANDOFF_HEIGHT, L["plate_bot"], M.SPACER_H, M.WASHER_T, worst,
           "" if not bad else "; NOT REACHING: %s" % bad))

    # stack heights: the shoulder on the plate top (drawing), the plate PLATE_GAP above the PCB (measured on the owner's build), so the bottom of
    # the switch's lower case stands SW_SEAT_LIFT above the PCB top (0 = as drawn)
    e = []
    for k in (m.keys[0], next(k for k in m.keys if k["rot"])):
        s = by["switch " + k["ref"]]
        bb = s.bounding_box()
        e += [abs(bb.max.Z - (L["plate_top"] + M.SW_ABOVE_PLATE)), s.distance_to(m.plate),
              abs(bb.min.Z - (L["plate_top"] - M.SW_POST_BELOW_SHOULDER))]
    drawn = M.SW_SHOULDER_TO_CASE - M.PLATE_T                       # 1.30: the drawing's plate underside above the PCB top
    st = [abs(L["plate_top"] - L["pcb_top"] - (M.SW_SHOULDER_TO_CASE + M.SW_SEAT_LIFT)), abs(M.PLATE_T - 1.2), abs(M.PCB_T - 1.2),
          abs(L["sw_top"] - L["plate_top"] - 3.35), abs(L["plate_bot"] - L["pcb_top"] - M.PLATE_GAP), abs(L["pcb_bot"] - L["floor_top"] - M.STANDOFF_LOW_H),
          abs(L["sw_foot"] - L["pcb_top"] - M.SW_SEAT_LIFT), abs(L["post_end"] + 3.70)]
    post_now = L["pcb_bot"] - (L["plate_top"] - M.SW_POST_BELOW_SHOULDER)
    rec("PASS" if max(e) < 1e-6 and max(st) < 1e-6 and M.SW_SEAT_LIFT >= -1e-9 else "FAIL", "stack heights vs sources",
        "PCB top -> plate underside %.2f [MEASURED on the build: plate top to PCB bottom %.2f] = plate top %.2f above the PCB top; drawing: shoulder to case "
        "bottom 2.50, so the lower case stands %.2f above the PCB; housing %.2f above the plate (3.35); post end %.2f below the PCB bottom as "
        "modelled (%.2f when seated as drawn: every check under the board uses that); switch shoulder on the plate top (gaps %.1e); plate %.1f, PCB %.1f, lower standoff %.1f"
        % (M.PLATE_GAP, M.PLATE_T + M.PLATE_GAP + M.PCB_T, L["plate_top"] - L["pcb_top"], M.SW_SEAT_LIFT, L["sw_top"] - L["plate_top"], post_now,
           L["pcb_bot"] - L["post_end"], max(e), M.PLATE_T, M.PCB_T, M.STANDOFF_LOW_H))
    if abs(M.SW_SEAT_LIFT) > 0.05:
        rec("WARN", "OPEN: switch seat",
            "the build measures %.2f between PCB and plate, the Gateron drawing (KS-33CF10B030NW-D272, front view and section) gives %.2f with the lower "
            "case ON the PCB: the drawing does not support %.2f, so the switches stand %.2f above the board.  Likely cause, NOT verified: the 3.00 pegs "
            "(dia 1.70 +-0.05, tip taper about 0.8) stand on their tapers in the line-to-line 1.70 holes (3.00 - %.2f = %.2f of peg in the hole).  Look "
            "under the board: seated as drawn the pegs stand 1.8 and the posts 2.5 below the PCB; now the model says pegs not through, posts %.2f.  The Hall "
            "sensors then see the magnets %.2f further away than the drawing's section.  The case is built for the measured %.2f; one constant "
            "(model.PLATE_GAP) takes it back to %.2f"
            % (M.PLATE_GAP, drawn, M.PLATE_GAP, M.SW_SEAT_LIFT, M.SW_SEAT_LIFT, M.SW_PEG_LEN - M.SW_SEAT_LIFT, post_now, M.SW_SEAT_LIFT, M.PLATE_GAP, drawn))

    # plate top = top of the enclosure, flush: nothing of the case above the plate underside
    cbb = m.case.bounding_box()
    enc = [s.bounding_box().max.Z for n, g, s, c, r, p in inst if g in ("case", "pcb", "standoff", "spacer", "washer", "tape", "usb", "usb_tail", "part")]
    pbb = m.plate.bounding_box()
    ok = cbb.max.Z <= L["plate_bot"] + 1e-6 and max(enc) <= L["plate_bot"] + 1e-6 and abs(pbb.max.Z - L["plate_top"]) < 1e-6
    rec("PASS" if ok else "FAIL", "plate top = enclosure top",
        "plate top Z %+.2f is the top surface (case rim Z %+.2f under the plate, highest enclosed part %+.2f); side face runs from %+.2f "
        "to %+.2f in one plane with a %.2f tape line at Z %+.2f; only switches, caps%s stand above it"
        % (pbb.max.Z, cbb.max.Z, max(enc), L["floor_bot"], pbb.max.Z, M.TAPE_T, L["wall_top"],
           {"button": " and the %.1f mm screw heads" % M.SCREW_HEAD_K, "countersunk": " (screw heads are flush, %.2f below the face)" % M.CSK_RECESS,
            "below": " (no hardware on the plate top)"}[M.TOP_SCREW_MODE]))

    # USB-C: on the back edge in line with the gap between the middle thumb keys (pcb/tools/generate.py USB_X: half a key
    # pitch left of the board's middle, between the LED windows), mouth out, cutout parameter vs the receptacle on the PCB
    u, uc = m.usb, m.usb_cut
    j1 = next(p for p in b["parts"] if p["ref"] == "J1")
    thumbs = {k["id"]: k["X"] for k in m.keys}
    mid = (thumbs["T2"] + thumbs["T3"]) / 2
    dx = u["X"] - mid
    ok = abs(dx) < 0.05 and j1["side"] == "B" and abs(j1["rot"] % 360) < 1e-6 and u["Y_mouth"] > m.BH
    rec("PASS" if ok else "FAIL", "USB-C on the back edge", "%s %s side, rot %g, X %.3f vs the thumb gap %.3f (dX %+.3f), mouth Y %.2f "
        "past the PCB back edge %.2f (straight out)" % (j1["fp"], j1["side"], j1["rot"], u["X"], mid, dx, u["Y_mouth"], m.BH))
    diff = max(abs(uc["W"] - uc["W_auto"]), abs(uc["H"] - uc["H_auto"]))
    rec("PASS" if diff < 0.02 else "WARN", "USB-C cutout parameter",
        "USB_CUTOUT %.2f x %.2f (%s); auto from the PCB receptacle %.2f x %.2f%s; choice: %s"
        % (uc["W"], uc["H"], "fixed" if uc["fixed"] else "auto", uc["W_auto"], uc["H_auto"],
           "" if diff < 0.02 else " -- receptacle changed: review USB_CUTOUT_W/H in model.py", M.USB_RECEPTACLE))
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


def pocket_checks(m, inst):
    """plug pocket in the back wall: skins, no cut into plate / floor, plug overmould clearance, full mating depth, no part touched"""
    pk, u, uc, L = m.usb_recess, m.usb, m.usb_cut, m.L
    if pk is None:
        recess = -(u["Y_mouth"] - uc["y_outer"])
        rec("INFO" if recess <= M.USB_PLUG_FACE_MIN else "WARN", "USB-C plug pocket",
            "off (USB_POCKET_W/H/D None): mouth %.2f behind the face, mated overmould face %.2f in front of the mouth (GCT, min)" % (recess, M.USB_PLUG_FACE_MIN))
        return
    by_g = {}
    for n, g, sh, c, r, p in inst:
        by_g.setdefault(g, []).append(sh)
    recess = uc["y_outer"] - u["Y_mouth"]                       # mouth behind the outer face (+ = inside)
    skin_back = M.CASE_WALL - pk["D"]
    skin_top = L["wall_top"] - pk["z1"]
    skin_bot = float("inf") if pk["open_bottom"] else pk["z0"] - L["floor_bot"]
    skin = min(skin_back, skin_top, skin_bot)
    # volume actually removed vs the pocket box: nothing but wall (not the plate, floor outside the box, ...)
    box = Box(pk["W"], pk["D"] + 1.0, pk["z1"] - pk["z0"], align=(Align.CENTER, Align.MIN, Align.MIN)).moved(Location((pk["X"], pk["y_floor"], pk["z0"])))
    plate_hit = max([inter_vol(box, s) for s in by_g.get("plate", [])] or [0.0])
    other = []
    for g in ("pcb", "standoff", "spacer", "washer", "usb", "part", "screw_top", "screw_bottom"):
        for s_ in by_g.get(g, []):
            d = box.distance_to(s_)
            other.append((d, g))
    dmin, gmin = min(other)
    dneed = {"usb": M.USB_POCKET_FLUSH_GAP if M.USB_POCKET_D == "flush" else 0.2}.get(gmin, 0.2)   # a flush pocket stops just short of the mouth
    ok = skin >= M.USB_POCKET_SKIN - 1e-6 and plate_hit < VOL_EPS and dmin >= dneed - 1e-6 and pk["z1"] <= L["wall_top"] + 1e-9 and \
        (pk["open_bottom"] or pk["z0"] >= L["floor_bot"] + M.USB_POCKET_SKIN - 1e-6)
    rec("PASS" if ok else "FAIL", "USB-C plug pocket",
        "%.2f x %.2f x %.2f deep (X %.2f, Z %+.2f .. %+.2f%s); skin kept: back %.2f, top %.2f, floor %s (>= %.1f); plate overlap %.3f mm3, "
        "nearest PCB / part / standoff / USB-C body %.2f mm (%s, >= %.2f)"
        % (pk["W"], pk["z1"] - pk["z0"], pk["D"], pk["X"], pk["z0"], pk["z1"], " open to the floor underside" if pk["open_bottom"] else "",
           skin_back, skin_top, "open" if pk["open_bottom"] else "%.2f" % skin_bot, M.USB_POCKET_SKIN, plate_hit, dmin, gmin, dneed))
    # plug overmoulds: fits the pocket with clearance; mating depth: the mated overmould face sits USB_PLUG_FACE_MIN in front of the mouth
    need = max(0.0, recess - M.USB_PLUG_FACE_MIN)               # depth the overmould needs behind the wall face
    margin = M.USB_PLUG_FACE_MIN - recess                       # mated face stands this far outside the wall face (- = inside)
    parts = []
    bad = []
    for name, w, h in M.USB_PLUGS:
        cw = (pk["W"] - w) / 2
        ch = min(pk["z1"] - (uc["Z"] + h / 2), float("inf") if pk["open_bottom"] else (uc["Z"] - h / 2) - pk["z0"])
        fits = cw >= M.USB_PLUG_CLEAR - 1e-9 and ch >= M.USB_PLUG_CLEAR - 1e-9
        mates = need <= 1e-9 or (fits and pk["D"] >= need - 1e-9)
        if not mates:
            bad.append(name)
        parts.append("%s: side %+.2f, vertical %+.2f -> %s" % (name, cw, ch, ("fits the pocket" if fits else "does not enter") + (", mates" if mates else ", BLOCKED")))
    st = "FAIL" if bad else ("PASS" if margin >= 0.3 else "WARN")
    rec(st, "USB-C plug mating depth",
        "mouth %.2f behind the wall face; mated overmould face %.2f in front of the mouth (GCT: 1.85 min) = %+.2f vs the wall face%s; pocket depth %.2f "
        "covers a mouth up to %.2f behind the face; overmould needs %.2f deep. %s"
        % (recess, M.USB_PLUG_FACE_MIN, margin, "" if margin >= 0.3 else " (WARN under 0.3: a mouth deeper than 1.85 would need the pocket)", pk["D"],
           M.USB_PLUG_FACE_MIN + pk["D"], need, "; ".join(parts)))


def reduction_checks(m, inst):
    """the thickness reductions: lower standoff + USB-C floor pocket, floor, feet, and the overall height before / after"""
    L = m.L
    by_g = {}
    for n, g, sh, c, r, p in inst:
        by_g.setdefault(g, []).append(sh)
    # lower standoff: stock length, clearance to the tallest underside part other than the pocketed USB-C
    stock = M.STANDOFF_LOW_H in M.STOCK_STANDOFF_L
    others = sorted(((h, n) for n, h in m.bottom_heights.items() if m.pocket_z is None or n != m.tallest[0].split()[-1]), reverse=True)
    low = min(s.bounding_box().min.Z for g in ("part",) for s in by_g.get(g, []))
    post_bot = L["post_end"]
    deep = min(low, post_bot)                                  # lowest of the small parts and the 76 switch posts
    air = deep - L["floor_top"]
    rec("PASS" if stock and air >= M.BOTTOM_CLEARANCE_MIN - 1e-6 else ("WARN" if air >= M.BOTTOM_CLEARANCE_MIN - 1e-6 else "FAIL"),
        "lowest practical standoff",
        "lower standoff %.2f (%s); lowest point under the PCB outside the USB-C = switch post / parts at Z %+.2f, floor top %+.2f: %.2f mm air "
        "(>= %.1f; worst case post +0.05 tolerance %.2f); tallest list: %s%s"
        % (M.STANDOFF_LOW_H, "stock M2 F-F length" if stock else "NOT a stock length: turned part, WARN", deep, L["floor_top"], air,
           M.BOTTOM_CLEARANCE_MIN, air - 0.05, ", ".join("%s %.2f" % (n, h) for h, n in others[:4]),
           "" if m.pocket_z is None else "; the USB-C (%.2f) needs the floor pocket" % m.tallest[1]))
    # USB-C floor pocket
    if m.pocket_z is not None:
        pk = m.usb_pocket
        j1 = by_g["usb"][0]
        yb = m.usb_cut["y_outer"]
        cav = Box(1000, (yb - M.CASE_WALL) - 0 - (-100), 1000, align=(Align.CENTER, Align.MIN, Align.MIN)).moved(Location((0, -100, L["floor_bot"] - 1)))
        floorreg = m.case & Box(1000, 1000, L["floor_top"] - L["floor_bot"] + 1, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(
            Location((0, 0, L["floor_bot"] - 1)))
        floorreg = floorreg & cav                               # the floor under the cavity only (not the walls / the opening)
        dj = j1.distance_to(floorreg)
        left = m.pocket_z - L["floor_bot"]
        far = min(math.hypot(h["X"] - min(max(h["X"], pk["x0"]), pk["x1"]), h["Y"] - min(max(h["Y"], pk["y0"]), pk["y1"])) for h in m.holes)
        ok = dj >= M.BOTTOM_CLEARANCE_MIN - 1e-3 and left >= M.FOOT_FLOOR_MIN * 0.75 and far >= M.STANDOFF_AF
        rec("PASS" if ok else "FAIL", "USB-C floor pocket",
            "pocket %.2f x %.2f plan (receptacle + %.1f each side), floor %+.2f: receptacle %+.2f to the pocket floor %.2f mm (>= %.1f, measured), "
            "%.2f mm of floor left under it, pocket %.1f mm from the nearest post centre (>= %.1f, the hex)"
            % (pk["x1"] - pk["x0"], pk["y1"] - pk["y0"], M.USB_POCKET_MARGIN, pk["z"], L["pcb_bot"] - m.j1_h, dj, M.BOTTOM_CLEARANCE_MIN,
               left, far, M.STANDOFF_AF))
    else:
        rec("INFO", "USB-C floor pocket", "off: the lower standoff clears the USB-C itself (%.2f)" % m.tallest[1])
    # overall height: before / after, every contributor
    items = M.stack_items()
    before = M.stack_items(M.BASELINE["STANDOFF_LOW_H"], M.BASELINE["CASE_FLOOR_T"], M.BASELINE["FOOT_H"], M.BASELINE["FOOT_RECESS"])
    tot, tot0 = sum(v for n, v in items), sum(v for n, v in before)
    ok = abs(tot - (L["cap_top"] - L["foot_bot"])) < 1e-6 and abs(tot0 - (22.05 + M.SW_SEAT_LIFT)) < 1e-6 and abs(tot - ((25.05 if M.DONGLE8 else 23.05) + M.SW_SEAT_LIFT)) < 1e-6
    rec("PASS" if ok else "FAIL", "overall thickness",
        "cap top to feet bottom %.2f mm (%s variant, with the measured 3.60 plate gap: +2.30 over the drawing's stack; wired-only case was 20.05); plate top to feet bottom %.2f; items: %s"
        % (tot, M.CASE_VARIANT, L["plate_top"] - L["foot_bot"],
           "; ".join("%s %.2f" % (n.split(" (")[0], v) for n, v in items)))


def standoff_contacts(m):
    """every standoff / spacer / washer / screw pair with any overlap or a gap under standoff_audit.TOUCH_MM, against the PCB (dielectric, as the
    assembly uses it), the plate, the real underside part models (stand-in boxes where there is none), the rev C parts, switches and the case.
    The only contacts allowed are the face contacts of the stack (gap 0.000, volume 0), the screw head bearings and the thread in the bore."""
    import standoff_audit
    res = standoff_audit.audit(m, look=0.5)
    rows = res["rows"]
    nvol = sum(1 for r in rows if r[5] == r[5] and r[5] > standoff_audit.OVERLAP_EPS)
    near = sorted(res["near"], key=lambda r: r[4])
    kinds = {}
    for n, g, ln, lg, gap, vol, tag in res["intended"]:
        a = kinds.setdefault((g, lg), [0, 0.0, 0.0])
        a[0] += 1
        a[1] = max(a[1], gap)
        a[2] = max(a[2], vol if vol == vol else 9e9)
    planar = ", ".join("%s/%s %d (gap <= %.4f, overlap <= %.4f mm3)" % (g, lg, a[0], a[1], a[2]) for (g, lg), a in sorted(kinds.items())
                       if (g, lg) in standoff_audit.PLANAR)
    first = near[0] if near else None
    rec("PASS" if not rows else "FAIL", "standoff vs PCB contact",
        "%d standoffs / spacers / washers / screws vs %d PCB, plate, part, switch and case solids: %d findings (gap < %.2f or overlap: %d with volume); "
        "stack contacts are exact faces: %s; nearest non-intended neighbour %s%s"
        % (res["hw"], res["cand"], len(rows), standoff_audit.TOUCH_MM, nvol, planar,
           "none within 0.5 mm" if not first else "%s to %s %.2f mm" % (first[0], first[2], first[4]),
           "" if not rows else "; " + "; ".join("%s / %s gap %.3f vol %.4f" % (r[0], r[2], r[4], r[5]) for r in rows[:6])))
    pads = []                                  # copper pads on the PCB underside vs the standoff outline, from the KiCad file itself
    for h in m.holes:
        poly = m.lower_poly(h, h["rot_lo"])
        for name, pp in h["pads"]:
            pads.append((M._poly_dist(poly, pp), h["ref"], name))
    pads.sort()
    rec("PASS" if pads and pads[0][0] >= M.STANDOFF_PAD_MIN - 1e-9 else "FAIL", "lower standoffs vs copper pads",
        "%d B.Cu pads within 7 mm of a hole: nearest to a standoff outline (hex AF %.1f%s) %.2f mm (%s pad %s, >= %.1f; the standoff sits on the PCB bottom face, "
        "so a pad under it would be pressed / shorted); next %s"
        % (sum(len(h["pads"]) for h in m.holes), M.STANDOFF_AF, ", round OD %s at %s" % (", ".join("%g" % v for v in M.STANDOFF_ROUND.values()),
           ", ".join(M.STANDOFF_ROUND)) if M.STANDOFF_ROUND else "", pads[0][0], pads[0][1], pads[0][2], M.STANDOFF_PAD_MIN,
           ", ".join("%s %s %.2f" % (r, n, d) for d, r, n in pads[1:4])))
    lo = [r for r in near if r[1] == "standoff"]
    hexw = [r for r in near if r[1] in ("spacer", "washer")]
    rec("PASS" if not lo or lo[0][4] >= 0.1 else "FAIL", "lower standoffs vs parts (real models)",
        "hex AF %.1f (corner R %.2f): nearest part %s; %s; every other standoff-to-part gap is 0.5 mm or more%s"
        % (M.STANDOFF_AF, M.STANDOFF_AF / math.sqrt(3), "none within 0.5 mm" if not lo else "%s to %s %.2f mm" % (lo[0][0], lo[0][2], lo[0][4]),
           "second %s to %s %.2f mm" % (lo[1][0], lo[1][2], lo[1][4]) if len(lo) > 1 else "no second one within 0.5 mm",
           "" if not hexw else "; spacer / washer to a switch within 0.5: %d" % len(hexw)))


STD_AF = (3.0, 4.0)                     # M2 F-F hex standoff across flats offered by the catalogs (Wurth WA-SBRII, Essentra, Accu)
ISO7092_M2 = (2.2, 4.5, 0.3)          # M2 small-series plain washer: ID, OD, thickness
ISO7380_M2_L = (4, 5, 6, 8, 10, 12, 14, 16)       # button head M2 lengths
ISO7046_M2_L = (3, 4, 5, 6, 8, 10, 12, 14, 16)    # countersunk M2 lengths


def hardware_standard(m):
    """every hardware size is a catalog size, with the stack tolerances worked out"""
    tol = M.STANDOFF_L_TOL
    air_min = m.least_air()[0] - tol
    cell_margin_min = (m.L["pcb_bot"] - 2.5) - (m.L["floor_top"] - M.BATT_POCKET + M.BATT_TAPE + tol + M.BATT_T * (1 + M.BATT_SWELL))      # post end to the swollen cell, standoff short by tol
    spacer = M.SPACER_H + M.WASHER_T
    ok = (M.STANDOFF_AF in STD_AF and abs(spacer - M.STANDOFF_HEIGHT) <= 0.05 + 1e-9 and (M.WASHER_T == 0 or (M.WASHER_OD, M.WASHER_T) == ISO7092_M2[1:])
          and M.TOP_SCREW_L in (ISO7380_M2_L if M.TOP_SCREW_MODE == "button" else ISO7046_M2_L) and m.bot_screw_l in ISO7046_M2_L and air_min >= 0.3 and cell_margin_min >= (0.8 if M.DONGLE8 else 0.35) - 1e-9)
    st = "PASS" if ok else "FAIL"
    if ok and M.STANDOFF_LOW_H not in M.STOCK_STANDOFF_L:
        st = "WARN"
    rec(st, "hardware is standard sizes",
        "lower standoff M2 F-F hex AF %.1f x %.1f (%s; +-%.2f: air to the tallest part %.2f, cell margin %.2f at the short end); upper spacer (optional, printed) %.2f + ISO 7092 "
        "M2 washer %.1f x %.1f OD (0 = none) = %.2f (measured gap %.2f, print it within +-%.2f); top screw %s M2x%g, bottom ISO 7046 M2x%g (bottom reaches %.2f mm of thread)"
        % (M.STANDOFF_AF, M.STANDOFF_LOW_H, "stocked length" if M.STANDOFF_LOW_H in M.STOCK_STANDOFF_L else "NOT seen stocked", tol, air_min,
           cell_margin_min, M.SPACER_H, M.WASHER_T, M.WASHER_OD, spacer, M.STANDOFF_HEIGHT, M.SPACER_STACK_TOL, "ISO 7380" if M.TOP_SCREW_MODE == "button" else "ISO 7046", M.TOP_SCREW_L, m.bot_screw_l, m.bot_engage))


AF_RANGE = (3.0, 4.0)
SOCKET_AF_RANGE = (3.0, 3.2)            # the owner's standoffs: "probably 3 mm"


def af_range(m):
    """the lower standoffs are bought without a stated across-flats size: check the smallest and the largest at every one of the 22 posts"""
    keep = M.STANDOFF_AF
    socket = M.STANDOFF_SOCKET_H > 0                  # a floor socket fixes each hex at rot_lo and takes 3.0 to 3.2 AF only
    for af in (SOCKET_AF_RANGE if socket else AF_RANGE):
        M.STANDOFF_AF = af
        rots = [(h, h["rot_lo"] if socket else max((0, 30), key=lambda r: m.lower_clearance(h, r)[0])) for h in m.holes]
        pad = min((M._poly_dist(m.lower_poly(h, r), pp), h["ref"], n) for h, r in rots for n, pp in h["pads"])
        part = min(m.lower_clearance(h, r) + (h["ref"],) for h, r in rots)
        area = 3 ** 0.5 / 2 * af * af - math.pi / 4 * M.BOSS_HOLE ** 2
        st = "PASS" if min(pad[0], part[0]) >= M.STANDOFF_PAD_MIN else "WARN"
        rec(st, "standoffs %.1f AF at all 22 posts" % af,
            "%s: nearest copper pad %.2f mm (%s, pad %s; want >= %.1f, 0.00 = the standoff sits on it), nearest part / peg / pad %.2f mm "
            "(%s at %s); floor contact round the %.1f hole %.1f mm2%s"
            % ("turned as the floor socket holds it" if socket else "best rotation per post", pad[0], pad[1], pad[2], M.STANDOFF_PAD_MIN, part[0], part[1], part[2], M.BOSS_HOLE, area,
               "" if st == "PASS" else "; FIX: Kapton on that pad or a flat filed on that one standoff"))
        if socket:
            seat, held = [], []
            for h in m.holes:
                at = Location((h["X"], h["Y"], m.L["floor_top"]))
                for turn, out in ((0, seat), (30, held)):           # as seated, and turned as far as a hex can be
                    s = m.standoff_shape(h["rot_lo"] + turn, M.STANDOFF_SOCKET_H, M.STANDOFF_BORE).moved(at)
                    out.append((inter_vol(s, m.case), h["ref"]))
            loose = [ref for v, ref in held if not v > 0.01]
            worst = max(seat)
            rec("PASS" if worst[0] < 1e-3 and not loose else "FAIL", "floor sockets hold %.1f AF" % af,
                "socket %.2f AF x %.1f: seated hex overlaps the case by at most %.4f mm3 (%s); a hex turned 30 deg is blocked at %d of %d posts%s"
                % (M.STANDOFF_SOCKET_AF, M.STANDOFF_SOCKET_H, worst[0], worst[1], len(m.holes) - len(loose), len(m.holes),
                   "" if not loose else " (not at %s)" % ", ".join(loose)))
    M.STANDOFF_AF = keep


def screw_lengths(m):
    """top M2x8 + bottom M2x4 countersunk in a 6.0 standoff.  The top stack is 6.0 (plate 1.2 + measured gap 3.6 + PCB 1.2).  The owner's M2x6 from the plate
    top ended at the PCB bottom: its thread reaches 6.0 below the plate top, which is either a screw whose length includes the head, sunk flush, or one
    sold without the head (0.9 more) standing proud on a plate that is not countersunk.  Both are checked (PASS needs both); the third combination, the
    longer screw sunk flush in a countersunk plate, is reported and WARNed: there the two tips meet"""
    stack = M.PLATE_T + M.STANDOFF_HEIGHT + M.PCB_T
    bl = M.BOTTOM_SCREW_L if M.BOTTOM_SCREW_L is not None else m.bot_screw_l
    bdep = m.bot_head_depth                                        # flush in the printed floor countersink (0 for a button head)

    def case(top_reach, extra_bottom, bottom_l=bl):
        t = top_reach - stack
        b = bottom_l + extra_bottom + bdep - M.CASE_FLOOR_T
        return t, b, M.STANDOFF_LOW_H - t - b
    seen = [("length includes the head, both flush", case(M.TOP_SCREW_L + M.CSK_RECESS, 0.0)),
            ("sold without the head (0.9 more), top head proud on the plain plate", case(M.TOP_SCREW_L, 0.9))]
    ok = all(min(t, b) >= M.ENGAGE_MIN - 1e-9 and g - M.STANDOFF_L_TOL > 0 for _, (t, b, g) in seen)
    six = 6 + M.CSK_RECESS - stack
    rec("PASS" if ok else "FAIL", "screw lengths, both readings",
        "top M2x%g / bottom M2x%g in the %.1f standoff, top stack %.2f: %s (engagement >= %.1f; the tips must not meet with the standoff %.2f short); a top M2x6 "
        "reaches %.2f past the PCB bottom: no thread (the owner's finding)" % (M.TOP_SCREW_L, bl, M.STANDOFF_LOW_H, stack,
        "; ".join("%s: top %.2f, bottom %.2f, gap %.2f" % ((w,) + r) for w, r in seen), M.ENGAGE_MIN, M.STANDOFF_L_TOL, six))
    if M.TOP_SCREW_MODE == "countersunk" and bdep > 0:
        worst = [("head 0.9 extra", case(M.TOP_SCREW_L + 0.9 + M.CSK_RECESS, 0.9)), ("head 1.2 extra", case(M.TOP_SCREW_L + 1.2 + M.CSK_RECESS, 1.2))]
        fix = [("head 0.9 extra", case(M.TOP_SCREW_L + 0.9 + M.CSK_RECESS, 0.9, 3)), ("head 1.2 extra", case(M.TOP_SCREW_L + 1.2 + M.CSK_RECESS, 1.2, 3))]
        bad = any(g - M.STANDOFF_L_TOL <= 0 for _, (t, b, g) in worst)
        fixed = all(min(t, b) >= M.ENGAGE_MIN - 1e-9 and g - M.STANDOFF_L_TOL > 0 for _, (t, b, g) in fix)
        rec("WARN" if bad else "PASS", "screw tips if the plate is countersunk",
            "screws sold WITHOUT the head (overall = length + 0.9 to 1.2: caliper one) sunk flush in a countersunk plate: with the bottom M2x%g %s%s.  "
            "Then use M2x3 below (%s%s) or leave the plate plain"
            % (bl, "; ".join("%s: top %.2f, bottom %.2f, gap %.2f" % ((w,) + r) for w, r in worst), ": the tips meet inside the %.1f standoff" % M.STANDOFF_LOW_H if bad else "",
               "; ".join("%s: top %.2f, bottom %.2f, gap %.2f" % ((w,) + r) for w, r in fix), "" if fixed else ": NOT enough either"))


def foam(m):
    post_end = m.L["post_end"]
    rec("INFO", "foam sheet height", "floor top to the switch post ends %.2f mm (to the pegs / tallest small parts %.2f); use at most about 3 mm, NON-conductive; keep "
        "out: cell bay and lead, dongle pocket with arm, button and pusher, SW700 and J700 pockets, standoffs" % (post_end - m.L["floor_top"], m.L["pcb_bot"] - 1.8 - m.L["floor_top"]))


def pcb_currency(m, inst):
    """proof that the keyboard-board model (cad/step/pcb.step, the underside part set, the holes) comes from the CURRENT pcb/kicad files:
    SHA-256 of steno.kicad_pcb / plate.kicad_pcb / plate-outline.json on disk now vs the ones the last build recorded (params.json "pcb_source"
    and out/board.json), the footprint counts of the file vs the parts the model made, and the SHA-256 of the STEP files vs the recorded ones.
    A board edited after the build, or STEP files from an older build, FAIL here: run `make cad`."""
    import hashlib, re
    root = os.path.dirname(HERE)
    kic = os.path.join(root, "pcb", "kicad")

    def sha(p):
        return hashlib.sha256(open(p, "rb").read()).hexdigest()
    try:
        rec_p = json.load(open(os.path.join(M.OUTPUT, "params.json")))["pcb_source"]
    except (OSError, KeyError, ValueError):
        rec("FAIL", "PCB model is current", "cad/params.json has no pcb_source: run `make cad` (build.py records the hashes)")
        return
    snap = m.data["source"]
    live = {f: sha(os.path.join(kic, f)) for f in rec_p["files"]}
    stale = [f for f in live if live[f] != rec_p["files"][f] or live[f] != snap["files"][f]]
    txt = open(os.path.join(kic, "steno.kicad_pcb")).read()
    n_fp = len(re.findall(r'^\t\(footprint "', txt, re.M))
    n_bot = len(re.findall(r'^\t\(footprint "[^"]*"\s*\n\t\t\(layer "B\.Cu"\)', txt, re.M))
    bparts = [p for p in m.data["board"]["parts"] if p["side"] == "B"]
    expect = [p for p in bparts if not p["dnp"] and p["ref"] not in M.W.REV_C_REFS + M.DROPPED_REFS]
    modelled = sum(1 for n, g, s, c, r, p in inst if g == "part") + sum(1 for n, g, s, c, r, p in inst if g == "usb")
    revc = [r for r in M.W.REV_C_REFS if any(p["ref"] == r for p in bparts)]
    revc_inst = {g for n, g, s, c, r, p in inst if g in ("power_sw", "batt_conn", "radio")}
    counts_ok = (n_fp == snap["footprints"]["total"] == rec_p["footprints"]["total"] and n_bot == snap["footprints"]["bottom"] == len(bparts)
                 and modelled == len(expect) and len(m.holes) == rec_p["holes"] == n_fp - len(m.data["board"]["parts"]) - len(m.keys)
                 and len(m.keys) == rec_p["switches"] and len(revc) == 3 and len(revc_inst) == 3)
    steps = {n: sha(os.path.join(M.OUTPUT, "step", n)) for n in rec_p["step_sha256"]}
    sbad = [n for n in steps if steps[n] != rec_p["step_sha256"][n]]
    rx = os.path.join(root, "pcb", "receiver", "receiver.kicad_pcb")
    if rec_p.get("dongle_pcb_sha256") and os.path.exists(rx) and sha(rx) != rec_p["dongle_pcb_sha256"]:
        stale.append("pcb/receiver/receiver.kicad_pcb")                     # the dongle board changed after the build
        live["pcb/receiver/receiver.kicad_pcb"] = sha(rx)
    ok = not stale and counts_ok and not sbad
    rec("PASS" if ok else "FAIL", "PCB model is current",
        "steno.kicad_pcb %s, plate.kicad_pcb %s, plate-outline.json %s match the build (params.json + board.json)%s; %d footprints (%d on the bottom: %d fitted modelled "
        "as %d solids, DNP / rev C stand-ins excluded; %d holes, %d switches; rev C %s present in the board and the model); STEP %s match params.json%s"
        % tuple([live[f][:10] + ("" if f not in stale else " STALE") for f in ("steno.kicad_pcb", "plate.kicad_pcb", "plate-outline.json")]
                + ["" if not stale else ": STALE " + ", ".join(stale) + " (the board changed after the build: run make cad)", n_fp, n_bot, len(expect),
                   modelled, len(m.holes), len(m.keys), "/".join(M.W.REV_C_REFS), ", ".join(n + " " + steps[n][:10] for n in steps),
                   "" if not sbad else ": STALE " + ", ".join(sbad)]))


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
    mism = M.STANDOFF_HEIGHT + M.PLATE_T - M.SW_BELOW_PLATE_TOP - M.SW_SEAT_LIFT
    rec("PASS" if abs(mism) < 0.01 and abs(M.STANDOFF_HEIGHT - M.PLATE_GAP) < 1e-9 else "FAIL", "upper spacer = switch geometry",
        "STANDOFF_HEIGHT %.2f (= PLATE_GAP, measured) + plate %.2f vs switch shoulder to case bottom %.2f [SPEC KS-33CF10B030NW-D272] + seat lift %.2f: %+.2f mm"
        % (M.STANDOFF_HEIGHT, M.PLATE_T, M.SW_BELOW_PLATE_TOP, M.SW_SEAT_LIFT, mism))
    post = L["plate_bot"] - L["floor_top"]
    ok = abs(post - (M.STANDOFF_LOW_H + M.PCB_T + M.STANDOFF_HEIGHT)) < 1e-6 and abs(L["plate_bot"] - L["pcb_top"] - M.STANDOFF_HEIGHT) < 1e-6 \
        and abs(L["pcb_bot"] - L["floor_top"] - M.STANDOFF_LOW_H) < 1e-6
    rec("PASS" if ok else "FAIL", "post stack",
        "floor top %+.2f | lower standoff %.1f | PCB %.1f | upper spacer %.1f | plate %.1f: floor top to plate underside %.2f mm "
        "(one post of two parts per hole; the floor never touches the PCB)" % (L["floor_top"], M.STANDOFF_LOW_H, M.PCB_T, M.STANDOFF_HEIGHT,
                                                                       M.PLATE_T, post))
    air, aname, ah = m.least_air()
    rec("PASS" if air >= M.BOTTOM_CLEARANCE_MIN - 1e-9 else "FAIL", "floor clears the tallest bottom part",
        "lower standoff %.2f + floor pocket %.2f - %s %.2f = %.2f mm air, the least of any part (>= %.1f)%s; tallest after %s: %s"
        % (M.STANDOFF_LOW_H, m.floor_pocket(aname), aname, ah, air, M.BOTTOM_CLEARANCE_MIN,
           "" if m.pocket_z is None else " (the USB-C %.2f is excluded: it stands in the floor pocket, checked below)" % m.tallest[1],
           m.tallest_open[0], ", ".join("%s %.2f" % (n, h) for n, h in sorted(((n, h) for n, h in m.bottom_heights.items()
                                                            if m.pocket_z is None or n != m.tallest[0].split()[-1]), key=lambda x: -x[1])[1:4])))
    unk = sorted(m.unknown_heights)
    rec("FAIL" if unk else "PASS", "bottom part heights known",
        ("no PART_HEIGHT for %s (modelled 2.0 mm; add the datasheet maximum to model.PART_HEIGHT)" % ", ".join(unk)) if unk else
        "every fitted underside footprint has a datasheet height in PART_HEIGHT (%d footprints)" % len(m.bottom_heights))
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
    ring = m.case.intersect(Face.make_rect(1000, 1000, M.Plane.XY.offset(max(0.5, (m.usb_recess["z1"] + getattr(M, "USB_POCKET_RIM", 0) + 0.05) if m.usb_recess else 0.5))))      # wall section above the USB opening / plug pocket
    ring = max(ring.faces(), key=lambda f: f.area)
    wmin = ring.outer_wire().distance_to(ring.inner_wires()[0])
    rec("PASS" if sym < 0.01 and edge < 1e-3 else "FAIL", "plate flush with the case outer face",
        "plate outline vs case outer outline: area difference %.4f mm2 of %.0f, bounding boxes %.1e mm apart; plate %s, "
        "case top face at Z %.2f, plate underside %.2f (tape %.2f; 0 = none, %.2f air)" % (sym, cf.area, edge, "over the wall tops", L["wall_top"],
                                                                      L["plate_bot"], M.TAPE_T, L["plate_bot"] - L["wall_top"]))
    rec("PASS" if wmin >= 2.0 - 1e-3 and wmin >= M.CASE_WALL - 1e-3 else "FAIL", "wall thickness >= 2.0",
        "thinnest wall %.3f mm (CASE_WALL %.1f) all round the outline; floor %.1f mm" % (wmin, M.CASE_WALL, M.CASE_FLOOR_T))
    slab = Box(1000, 1000, L["wall_top"] - L["pcb_bot"] - 0.1, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(
        Location((0, 0, L["pcb_bot"] + 0.05)))
    walls = m.case & slab
    dpcb = m.pcb.distance_to(walls)
    rec("PASS" if abs(dpcb - M.CASE_GAP) < 2e-3 else "FAIL", "case walls clear the PCB by CASE_GAP",
        "min %.3f mm (CASE_GAP %.2f, uniform: the PCB outline is the case outline offset by 2.3)" % (dpcb, M.CASE_GAP))
    dpl = m.plate.distance_to(m.case)
    wgap = M.TAPE_T if M.TAPE_T > 0 else M.PLATE_WALL_GAP
    rec("PASS" if abs(dpl - wgap) < 1e-3 else "FAIL", "plate sits on the wall tops",
        "plate to case %.3f mm = %s %.2f (wall top Z %.2f, plate underside Z %.2f); switch / cap footprint beyond the plate: none"
        % (dpl, "tape" if M.TAPE_T > 0 else "no tape, nothing bonded: the posts carry the plate, air", wgap, L["wall_top"], L["plate_bot"]))
    # edge fixing: how far is any point of the plate edge from the nearest screw
    sam = [m.outer_face.outer_wire().position_at(i / 600) for i in range(600)]
    far = max(min(math.hypot(p.X - h["X"], p.Y - h["Y"]) for h in m.holes) for p in sam)
    rec("INFO", "plate edge vs screws", "farthest plate-edge point is %.1f mm from the nearest of the %d screws; the walls (2.0 mm) "
        "cannot take a boss; edge fixing: %s" % (far, len(m.holes), "%.2f mm film tape on the wall tops" % M.TAPE_T if M.TAPE_T > 0 else "none (screws only, the case opens without tools other than a driver); the stiff FR4 plate spans it"))

    # ---------- 4. overlaps between all parts ----------
    inst = list(m.instances())
    bbs = [s.bounding_box() for _, _, s, _, _, _ in inst]
    over, allowed, checked, failed_bool, swpcb, placing = [], {}, 0, [], [], []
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
            elif "case" not in key and (key & set(STANDIN_ELEC) or key == frozenset(("power_sw", "part"))):
                placing.append("%s / %s %.1f mm3" % (inst[i][0], inst[j][0], v))
            else:
                over.append((inst[i][0], inst[j][0], v))
    rec("PASS" if not over and not failed_bool else "FAIL", "no part overlaps",
        "%d parts, %d bbox-overlapping pairs intersected, %d real overlaps%s" % (
            len(inst), checked, len(over), "" if not over else ": " + "; ".join("%s / %s %.3f mm3" % o for o in over[:8])))
    rec("WARN" if placing else "PASS", "rev C stand-ins vs board items",
        "the rev C parts are not placed on the board yet; clashes to solve there: " + "; ".join(placing) if placing else "no clash")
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
    pk_d = m.usb_recess["D"] if m.usb_recess else 0.0
    ywall = uc["y_outer"] - (pk_d + M.CASE_WALL) / 2               # mid-depth of the straight part of the opening
    r_ = uc["R"]
    s_ = uc["shell"]
    empty = all(not m.case.is_inside(Vector(uc["X"] + sx * (uc["W"] / 2 - 0.2), ywall, uc["Z"] + sz * (uc["H"] / 2 - 0.2 - (r_ if sx else 0))))
                for sx in (-1, 0, 1) for sz in (-1, 1))
    solid_out = all(m.case.is_inside(Vector(uc["X"] + sx * (uc["W"] / 2 + 0.3), ywall, uc["Z"])) for sx in (-1, 1)) and \
        m.case.is_inside(Vector(uc["X"], ywall, uc["Z"] - uc["H"] / 2 - 0.1)) and m.case.is_inside(Vector(uc["X"], ywall, uc["Z"] + uc["H"] / 2 + 0.1))
    # the shell as its real rounded outline (from the receptacle model), and the real model itself when it is loaded
    uw = extrude(RectangleRounded(s_["W"], s_["H"], s_["R"]), amount=u["Y_mouth"] - u["Y_in"]).moved(
        Location(Plane(origin=(s_["X"], u["Y_in"], s_["Z"]), x_dir=(1, 0, 0), z_dir=(0, 1, 0))))
    clr = uw.distance_to(m.case)
    j1p = next((p for p in m.parts if p["name"] == "J1"), None)
    clr_real = j1p["real"].distance_to(m.case) if j1p and "real" in j1p else None
    side_w, side_h = (uc["W"] - s_["W"]) / 2, (uc["H"] - s_["H"]) / 2
    ok = abs(uc["X"] - jx) < 0.01 and abs(uc["X"] - u["X"]) < 0.01 and empty and solid_out and clr >= M.USB_CLEARANCE_MIN - 1e-3 and \
        (clr_real is None or clr_real >= M.USB_CLEARANCE_MIN - 1e-3) and min(side_w, side_h) >= M.USB_CLEARANCE_MIN - 1e-6
    rec("PASS" if ok else "FAIL", "USB-C opening clears the connector",
        "opening X %.3f, connector shell-pin centre X %.3f (dX %.4f), Z centre %.3f = shell centre; probes inside %s, "
        "outside %s; %.2f x %.2f mm opening R %.2f = shell %.2f x %.2f R %.2f (%s) + %.2f / %.2f each side (>= %.2f); shell outline to case %.2f mm, "
        "real receptacle model to case %s; %.1f mm lead-in chamfer; receptacle mouth %.2f mm %s the outer wall face"
        % (uc["X"], jx, uc["X"] - jx, uc["Z"], "empty" if empty else "HIT", "solid" if solid_out else "EMPTY",
           uc["W"], uc["H"], r_, s_["W"], s_["H"], s_["R"], s_["src"], side_w, side_h, M.USB_CLEARANCE_MIN, clr,
           "%.2f mm" % clr_real if clr_real is not None else "n/a", uc["chamfer"],
           abs(u["Y_mouth"] - uc["y_outer"]), "beyond" if u["Y_mouth"] > uc["y_outer"] else "behind"))
    mouth = u["Y_mouth"] - uc["y_outer"]
    rec("INFO", "USB-C mouth position", "mouth %+.2f mm from the case outer face (+ = receptacle sticks out of the opening); "
        "a plug body larger than the opening seats against the wall face" % mouth)
    pocket_checks(m, inst)

    # ---------- 7. floor holes and posts on the 20 holes ----------
    axes = []
    for f in m.case.faces():
        if f.geom_type == GeomType.CYLINDER and f.radius is not None and abs(f.radius - M.BOSS_HOLE / 2) < 1e-6:
            c = BRepAdaptor_Surface(f.wrapped).Cylinder().Axis().Location()
            axes.append((c.X(), c.Y()))
    found = [min(math.hypot(a[0] - h["X"], a[1] - h["Y"]) for a in axes) if axes else 1e9 for h in m.holes]
    sc = [s.center() for n, g, s, c, r, p in inst if g in ("screw_top", "screw_bottom", "standoff", "spacer", "washer")]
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
    rec("PASS" if uc_["standoff_clear_2d"] > M.WASHER_SWITCH_MIN else "FAIL", "upper spacers vs switch housings",
        "round stack (printed spacer OD %.1f; washer OD %.1f only if WASHER_T > 0; loose parts centred by the 2.0 screw in the 2.2 hole = +-0.1): tightest plan-view clearance of the widest part to a "
        "switch bottom housing %.2f mm at %s (>= %.2f; lower body 13.95 = spec 14.00 -0.05); ISO 7089 (OD 5.0) would leave %.2f"
        % (M.SPACER_OD, M.WASHER_OD, uc_["standoff_clear_2d"], uc_["ref"], M.WASHER_SWITCH_MIN, uc_["standoff_clear_2d"] - 0.25))
    standoff_contacts(m)
    hardware_standard(m)
    if not M.DONGLE8:
        af_range(m)
        screw_lengths(m)
        foam(m)
    pcb_currency(m, inst)

    # ---------- 8. bottom side clearance ----------
    parts = [(n, s) for n, g, s, c, r, p in inst if g in ("part", "usb")]
    if m.pocket_z is not None:                       # the receptacle is judged against its floor pocket in section 15
        parts_flat = [(n, s) for n, g, s, c, r, p in inst if g == "part"]
    else:
        parts_flat = parts
    lowest = min(s.bounding_box().min.Z for n, s in parts_flat)
    dfloor = lowest - L["floor_top"]
    dcase = min(s.distance_to(m.case) for n, s in parts)
    dpcbcase = m.pcb.distance_to(m.case & Box(1000, 1000, L["wall_top"] - L["floor_top"], align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(
        Location((0, 0, L["floor_top"]))))
    ipcb = inter_vol(m.pcb, m.case)
    rec("PASS" if dfloor >= M.BOTTOM_CLEARANCE_MIN - 1e-6 and dcase > 0 and ipcb < VOL_EPS else "FAIL",
        "PCB and bottom parts clear the case",
        "tallest %s %.2f mm; lowest part Z %.2f, floor top %.2f: %.2f mm air (>= %.1f); nearest any case surface %.2f mm; "
        "PCB to case %.2f mm, overlap %.3f mm3; %s" % (m.tallest_open[0], m.tallest_open[1], lowest, L["floor_top"], dfloor,
                                                    M.BOTTOM_CLEARANCE_MIN, dcase, dpcbcase, ipcb, M.DNP_NOTE))

    # rev B brain on the underside (refs 400-499 and its test pads): clearance of each part to the floor top and to any case surface / post
    brain = [(r, s) for n, g, s, c, r, p in inst if g == "part" and (re.fullmatch(r"[A-Z]+4\d\d", r) or r in ("TP17", "TP18"))]
    if brain:
        posts = [s for n, g, s, c, r, p in inst if g in ("standoff", "screw_bottom")]
        brows = []
        for r, s in brain:
            bb = s.bounding_box()
            brows.append((bb.min.Z - L["floor_top"], min([s.distance_to(m.case)] + [s.distance_to(q) for q in posts]), r, bb.max.Z - bb.min.Z))
        worst = min(brows)
        big = sorted((x for x in brows if x[3] > 0.7), key=lambda x: x[2])
        rec("PASS" if worst[0] >= M.BOTTOM_CLEARANCE_MIN - 1e-6 and min(x[1] for x in brows) > 0 else "FAIL", "rev B brain parts clear the case",
            "%d parts; least air to the floor top %.2f mm (%s, %.2f tall); nearest case surface or post %.2f mm (%s); %s"
            % (len(brows), worst[0], worst[2], worst[3], min(x[1] for x in brows), min(brows, key=lambda x: x[1])[2],
               ", ".join("%s %.2f tall %.2f air" % (r, h, a) for a, d, r, h in big)))

    # ---------- 9. screws ----------
    th = M.STANDOFF_LOW_H
    e_top, e_bot = m.top_engage, m.bot_engage
    std = all(x in M.M2_STANDARD_L for x in (m.bot_screw_l, m.top_screw_l) if x is not None)
    if M.TOP_SCREW_MODE == "below":
        spacer_top_tip = m.bot_screw_l + m.bot_head_depth - (M.CASE_FLOOR_T + M.STANDOFF_LOW_H + M.PCB_T + M.STANDOFF_HEIGHT)
        st = "PASS" if std and e_bot >= M.ENGAGE_MIN - 1e-9 and spacer_top_tip <= M.PLATE_T - 0.2 + 1e-9 else "FAIL"
        rec(st, "screw lengths / thread", "no top screw; bottom M2x%g from under the floor (floor %.1f + standoff %.1f + PCB %.1f + spacer %.2f), "
            "thread engages the %.2f mm tapped spacer for %.2f mm (>= %.1f), tip %.2f into the plate hole (plate %.1f, stops 0.2 under the face); "
            "stock length %s" % (m.bot_screw_l, M.CASE_FLOOR_T, M.STANDOFF_LOW_H, M.PCB_T, M.STANDOFF_HEIGHT, M.STANDOFF_HEIGHT, e_bot, M.ENGAGE_MIN,
                                 spacer_top_tip, M.PLATE_T, "yes" if std else "NO"))
    else:
        gap = th - e_top - e_bot
        st = "PASS" if gap >= M.SCREW_TIP_GAP - 1e-9 and min(e_top, e_bot) >= M.ENGAGE_MIN - 1e-9 and std else "FAIL"
        rec(st, "screw lengths / thread", "top M2x%g %s (plate %.1f + spacer %.2f + PCB %.1f = %.2f, engages %.2f mm), bottom M2x%g %s (floor %.1f, "
            "engages %.2f mm) in the %.1f mm lower standoff; tips %.2f apart (>= %.1f); stock lengths %s; engagement >= %.1f mm = %d threads at 0.4 pitch"
            % (m.top_screw_l, M.TOP_SCREW_MODE, M.PLATE_T, M.STANDOFF_HEIGHT, M.PCB_T, m.top_stack, e_top, m.bot_screw_l, M.BOTTOM_SCREW_MODE,
               M.CASE_FLOOR_T, e_bot, th, gap, M.SCREW_TIP_GAP, "yes" if std else "NO", M.ENGAGE_MIN, round(M.ENGAGE_MIN / 0.4)))
    # ---- measured head heights, countersinks, feet (the reductions) ----
    flat_bot = min(s.bounding_box().min.Z for n, g, s, c, r, p in inst if g == "screw_bottom")
    proud_bot = L["floor_bot"] - flat_bot
    ok = abs(proud_bot - m.bot_head_proud) < 1e-3
    if M.BOTTOM_SCREW_MODE == "countersunk":
        dep = (M.CSK_SINK_D - M.BOSS_HOLE) / 2
        land = M.CASE_FLOOR_T - dep
        ok = ok and land >= M.CSK_MIN_LAND and proud_bot <= 0 and M.CSK_SINK_D >= M.CSK_HEAD_D + 0.05
        extra = "90 deg countersink dia %.1f at the face down to the %.1f hole (%.2f deep), %.2f mm of floor left; M2 flat head dk %.1f / k %.1f" % (
            M.CSK_SINK_D, M.BOSS_HOLE, dep, land, M.CSK_HEAD_D, M.CSK_HEAD_K)
    elif M.BOTTOM_SCREW_MODE == "counterbore":
        land = M.CASE_FLOOR_T - M.SCREW_HEAD_K
        ok = ok and land >= 0.5 and proud_bot <= 1e-6
        extra = "counterbore dia %.1f, head crown flush, %.2f mm of floor left (>= 0.5)" % (M.SCREW_HEAD_D + 0.4, land)
    else:
        extra = "button head stands proud (no recess)"
    rec("PASS" if ok else "FAIL", "bottom screw heads vs the floor underside",
        "%s: head crown %+.2f mm below the floor face (+ = proud, - = recessed); %s" % (M.BOTTOM_SCREW_MODE, proud_bot, extra))
    top_s = [s for n, g, s, c, r, p in inst if g == "screw_top"]
    if top_s:
        proud_top = max(s.bounding_box().max.Z for s in top_s) - L["plate_top"]
        ok = abs(proud_top - m.top_head_proud) < 1e-3
        if M.TOP_SCREW_MODE == "countersunk":
            cs = m.csk_plate
            land = M.PLATE_T - cs["depth"]
            wins = [[m.xy(*q) for q in w] for w in d["plate"]["outline_holes"]]
            lig = min(min(M._seg_dist((h["X"], h["Y"]), w[i], w[(i + 1) % len(w)]) for w in wins for i in range(len(w))) - M.CSK_SINK_D / 2
                      for h in m.plate_holes)
            samp = [m.outer_face.outer_wire().position_at(i / 800) for i in range(800)]
            rim = min(math.hypot(q.X - h["X"], q.Y - h["Y"]) for q in samp for h in m.plate_holes) - M.CSK_SINK_D / 2
            lig = min(lig, rim)
            ok = ok and land >= M.CSK_MIN_LAND and lig >= M.PLATE_LIGAMENT_MIN and proud_top <= 0
            rec("PASS" if ok else "FAIL", "top screw heads vs the plate top",
                "countersunk: head crown %+.2f mm from the plate face (- = recessed); 90 deg countersink dia %.1f, %.2f deep in the %.1f plate, "
                "%.2f mm land (>= %.1f); nearest switch window %.2f mm from a countersink rim (>= %.1f); NEEDS A COUNTERSUNK PLATE (owner decision)"
                % (proud_top, M.CSK_SINK_D, cs["depth"], M.PLATE_T, land, M.CSK_MIN_LAND, lig, M.PLATE_LIGAMENT_MIN))
        else:
            rec("PASS" if ok else "FAIL", "top screw heads vs the plate top",
                "button head crown %+.2f mm above the plate face (ISO 7380 k %.1f); no machining of the plate" % (proud_top, M.SCREW_HEAD_K))
    else:
        ph = [h for h in m.plate_holes]
        rec("PASS", "top screw heads vs the plate top", "none: the plate top carries no hardware (%d open M2 holes in the plate, screw tips stop 0.2 under "
            "the face); plate bonded to the tapped spacers" % len(ph))
    prot = M.FOOT_H - M.FOOT_RECESS
    need = max(m.bot_head_proud, 0.0) + M.FOOT_MIN_CLEAR
    if M.FOOT_H <= 0:
        ok = m.bot_head_proud <= 0
        msg = "no feet: the floor sits on the desk, screw heads %+.2f (must be flush or recessed)" % m.bot_head_proud
    else:
        ok = prot >= need - 1e-9 and (M.FOOT_RECESS == 0 or M.CASE_FLOOR_T - M.FOOT_RECESS >= M.FOOT_FLOOR_MIN - 1e-9)
        msg = "pad %.1f high, %.1f in a floor pocket: stands %.2f below the floor face, lowest screw head %+.2f, so %.2f below the head (>= %.1f)%s" % (
            M.FOOT_H, M.FOOT_RECESS, prot, m.bot_head_proud, prot - max(m.bot_head_proud, 0.0), M.FOOT_MIN_CLEAR,
            "" if M.FOOT_RECESS == 0 else "; floor left under the pocket %.2f (>= %.1f)" % (M.CASE_FLOOR_T - M.FOOT_RECESS, M.FOOT_FLOOR_MIN))
    rec("PASS" if ok else "FAIL", "bottom screw heads clear the desk", msg)

    wireless_checks.run(M, m, inst, rec, M.OUTPUT, stl_closed)

    # ---------- 10. split halves ----------
    lv, rv, cv = m.case_left.volume, m.case_right.volume, m.case.volume
    lr = inter_vol(m.case_left, m.case_right)
    bl, br = m.case_left.bounding_box(), m.case_right.bounding_box()
    s = m.split_x
    lap = M.SPLIT_LAP + M.SPLIT_FIT_GAP
    post_cl = min(min(abs(h["X"] - s), abs(h["X"] - (s + lap))) if not (s < h["X"] < s + lap) else 0.0 for h in m.holes)
    cut_post = [h["ref"] for h in m.holes if s - M.SPLIT_POST_CLEAR < h["X"] < s + lap + M.SPLIT_POST_CLEAR]
    usb_cl = min(abs(uc["X"] - uc["half_x"] - (s + lap)), abs(uc["X"] + uc["half_x"] - s)) \
        if not (uc["X"] - uc["half_x"] < s + lap and s < uc["X"] + uc["half_x"]) else 0.0
    ok = lr < VOL_EPS and not cut_post and usb_cl >= M.SPLIT_USB_CLEAR - 1e-6 and abs((lv + rv) - cv) < 0.01 * cv and \
        max(bl.size.X, bl.size.Y, br.size.X, br.size.Y) < 180
    rec("PASS" if ok else "FAIL", "case split", "plane X %.2f (board centre %+.1f), lap %.1f, fit gap %.2f; halves %.1f x %.1f "
        "and %.1f x %.1f mm (height %.1f, fit a 180 x 180 bed); overlap %.4f mm3; volumes %.1f + %.1f = %.1f of %.1f cm3 (fit gap removes %.2f); "
        "nearest post %.1f mm from the lap zone, USB opening %.1f mm"
        % (s, s - m.BW / 2, M.SPLIT_LAP, M.SPLIT_FIT_GAP, bl.size.X, bl.size.Y, br.size.X, br.size.Y, bl.size.Z, lr,
           lv / 1e3, rv / 1e3, (lv + rv) / 1e3, cv / 1e3, (cv - lv - rv) / 1e3, post_cl, usb_cl))

    # printable solids: valid B-rep and closed (manifold) STL from build.py
    for name, shp in (("case", m.case), ("case-left", m.case_left), ("case-right", m.case_right)):
        f = os.path.join(M.OUTPUT, "stl", name + ".stl")
        tight = stl_closed(f) if os.path.exists(f) else None
        rec("PASS" if shp.is_valid and tight else "FAIL", "printable " + name,
            "B-rep valid %s, %s" % (shp.is_valid, "STL missing (run build.py)" if tight is None else
                                    "STL closed (every edge shared by 2 triangles)" if tight else "STL has open edges"))

    # ---------- 11. feet ----------
    hd_ = max(M.SCREW_HEAD_D, M.CSK_SINK_D) if M.BOTTOM_SCREW_MODE != "countersunk" else M.CSK_SINK_D
    fc = min(math.hypot(fx - h["X"], fy - h["Y"]) - M.FOOT_D / 2 - hd_ / 2 for fx, fy in m.feet for h in m.holes)
    rec("PASS" if fc > 0 else "WARN", "feet clear of screw heads", "%d feet D%.0f x %.1f; nearest bottom screw head / countersink %.1f mm"
        % (len(m.feet), M.FOOT_D, M.FOOT_H, fc))

    # ---------- 12. params.json = the model ----------
    pj = os.path.join(M.OUTPUT, "params.json")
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

    # ---------- 13b. thin / flush reductions ----------
    reduction_checks(m, inst)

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
