#!/usr/bin/env python3
"""Geometry checks on the CAD (run cad/build.py first; make cad runs both).

    ~/.cache/steno-cad-venv/bin/python cad/check.py          # exit 1 on any FAIL

Writes the report to cad/out/check-report.txt as well.
"""
import itertools, json, math, os, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import model as M                                    # noqa: E402
from build123d import Align, Box, GeomType, Location, Vector   # noqa: E402
from OCP.BRepAdaptor import BRepAdaptor_Surface                # noqa: E402

VOL_EPS = 1e-3            # mm^3: anything smaller is a touching contact, not an overlap
ALLOWED = {frozenset(("screw_top", "standoff")): "M2 thread in the standoff bore (intended)",
           frozenset(("screw_bottom", "standoff")): "M2 thread in the standoff bore (intended)"}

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
    """binary STL: every edge used by exactly two triangles (vertices merged at 1e-5 mm)"""
    import numpy as np
    raw = open(path, "rb").read()
    n = int.from_bytes(raw[80:84], "little")
    tri = np.frombuffer(raw[84:84 + n * 50], dtype=np.dtype([("n", "<f4", 3), ("v", "<f4", (3, 3)), ("a", "<u2")]))["v"]
    _, idx = np.unique(np.round(tri.reshape(-1, 3) / 1e-5).astype(np.int64), axis=0, return_inverse=True)
    f = idx.reshape(-1, 3)
    e = np.sort(np.concatenate([f[:, [0, 1]], f[:, [1, 2]], f[:, [2, 0]]]), axis=1)
    _, cnt = np.unique(e, axis=0, return_counts=True)
    return bool((cnt == 2).all())


def main():
    t0 = time.time()
    m = M.Model().build()
    L, d = m.L, m.data
    xy = m.xy

    # ---------- 1. boards match KiCad ----------
    b = d["board"]
    xs = [p[0] for p in b["outline"]]
    ys = [p[1] for p in b["outline"]]
    for name, solid, z0, t in (("pcb", m.pcb, L["pcb_bot"], M.PCB_T), ("plate", m.plate, L["plate_bot"], M.PLATE_T)):
        bb = solid.bounding_box()
        err = max(abs(bb.min.X), abs(bb.min.Y), abs(bb.max.X - (max(xs) - min(xs))), abs(bb.max.Y - (max(ys) - min(ys))),
                  abs(bb.min.Z - z0), abs(bb.max.Z - z0 - t))
        rec("PASS" if err < 1e-3 else "FAIL", name + " outline bbox", "%.3f x %.3f x %.2f mm, max error %.1e mm vs Edge.Cuts"
            % (bb.size.X, bb.size.Y, bb.size.Z, err))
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
    ok = len(plate_holes) == 16 and all(math.dist(a, c) < 0.005 for a, c in zip(plate_holes, pcb_holes)) and \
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
    rec("PASS" if abs(mism) < 0.01 else "FAIL", "standoff = switch geometry",
        "STANDOFF_HEIGHT %.2f + plate %.2f vs switch below plate top %.2f (UNVERIFIED): %+.2f mm"
        % (M.STANDOFF_HEIGHT, M.PLATE_T, M.SW_BELOW_PLATE_TOP, mism))
    bo = M.SW_CAP_SEAT - M.SW_TRAVEL
    rec("PASS" if bo > 0 else "FAIL", "cap clears housing at bottom-out",
        "%.2f mm (cap seat %.2f - travel %.2f; both UNVERIFIED for the Jade/F5)" % (bo, M.SW_CAP_SEAT, M.SW_TRAVEL))

    # ---------- 3. case clears the PCB outline ----------
    slab = Box(1000, 1000, L["wall_top"] - L["pcb_bot"] - 0.1, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(
        Location((0, 0, L["pcb_bot"] + 0.05)))
    walls = m.case & slab
    dpcb = m.pcb.distance_to(walls)
    rec("PASS" if dpcb >= M.CASE_MARGIN - 1e-3 else "FAIL", "case walls clear PCB",
        "min %.3f mm (CASE_MARGIN %.2f; the bosses carry the PCB from below)" % (dpcb, M.CASE_MARGIN))
    dpl = m.plate.distance_to(m.case)
    rec("PASS" if dpl >= M.CASE_MARGIN - 1e-3 else "FAIL", "case clears plate", "min %.3f mm (plate rests on the standoffs, "
        "wall top = plate underside Z %.2f)" % (dpl, L["wall_top"]))

    # ---------- 4. overlaps between all parts ----------
    inst = list(m.instances())
    bbs = [s.bounding_box() for _, _, s, _, _, _ in inst]
    over, allowed, checked, failed_bool = [], {}, 0, []
    for i, j in itertools.combinations(range(len(inst)), 2):
        gi, gj = inst[i][1], inst[j][1]
        if not bb_overlap(bbs[i], bbs[j]):
            continue
        checked += 1
        v = inter_vol(inst[i][2], inst[j][2])
        key = frozenset((gi, gj))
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
    ywall = (cy1 + m.BH + M.CASE_MARGIN) / 2
    empty = all(not m.case.is_inside(Vector(uc["X"] + sx * (uc["W"] / 2 - 0.2), ywall, uc["Z"] + sz * (uc["H"] / 2 - 0.2 - (M.USB_CUTOUT_R if sx else 0))))
                for sx in (-1, 0, 1) for sz in (-1, 1))
    solid_out = all(m.case.is_inside(Vector(uc["X"] + sx * (uc["W"] / 2 + 0.3), ywall, uc["Z"])) for sx in (-1, 1))
    uw = Box(u["W"], u["Y_mouth"] - u["Y_in"], u["H"], align=(Align.CENTER, Align.MIN, Align.MAX)).moved(
        Location((u["X"], u["Y_in"], L["pcb_bot"])))
    clr = uw.distance_to(m.case)
    ok = abs(uc["X"] - jx) < 0.01 and abs(uc["X"] - u["X"]) < 0.01 and empty and solid_out
    rec("PASS" if ok else "FAIL", "USB-C opening on the connector",
        "opening X %.3f, connector shell-pin centre X %.3f (dX %.4f), Z centre %.3f = shell centre; probes inside %s, "
        "outside %s; %.1f x %.1f mm opening, connector body to case %.2f mm, mouth %.2f mm behind the outer wall face"
        % (uc["X"], jx, uc["X"] - jx, uc["Z"], "empty" if empty else "HIT", "solid" if solid_out else "EMPTY",
           uc["W"], uc["H"], clr, cy1 - u["Y_mouth"]))

    # ---------- 7. bosses on the 16 holes ----------
    axes = []
    for f in m.case.faces():
        if f.geom_type == GeomType.CYLINDER and abs(f.radius - M.BOSS_HOLE / 2) < 1e-6:
            c = BRepAdaptor_Surface(f.wrapped).Cylinder().Axis().Location()
            axes.append((c.X(), c.Y()))
    found = []
    for h in m.holes:
        dmin = min(math.hypot(a[0] - h["X"], a[1] - h["Y"]) for a in axes) if axes else 1e9
        found.append(dmin)
    sc = [s.center() for n, g, s, c, r, p in inst if g in ("screw_top", "screw_bottom")]
    sdev = max(min(math.hypot(c.X - h["X"], c.Y - h["Y"]) for h in m.holes) for c in sc)
    rec("PASS" if max(found) < 0.005 and len(m.holes) == 16 else "FAIL", "screw bosses on the 16 holes",
        "16 boss holes found in the case, worst axis offset %.4f mm from the KiCad holes; screws %.4f mm"
        % (max(found), sdev))
    nk = [n for n in m.necks if n["neck_h"] > 0]
    thin = [n for n in nk if n["r"] - M.BOSS_HOLE / 2 < M.BOSS_NECK_MIN_WALL]
    rec("PASS" if not thin else "WARN", "boss vs bottom parts",
        "boss OD %.1f; nearest part to a hole centre %.2f mm (%s); %d bosses need a neck%s"
        % (M.BOSS_OD, min(n["nearest_dist"] for n in m.necks),
           min(m.necks, key=lambda n: n["nearest_dist"])["nearest"], len(nk), "" if not thin else ", thin: " + str(thin)))

    # ---------- 8. bottom side clearance ----------
    parts = [(n, s) for n, g, s, c, r, p in inst if g in ("part", "usb")]
    floor_only = m.case & Box(1000, 1000, L["floor_top"] - L["floor_bot"] + 0.01, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(
        Location((0, 0, L["floor_bot"])))
    lowest = min(s.bounding_box().min.Z for n, s in parts)
    dfloor = lowest - L["floor_top"]
    dcase = min(s.distance_to(m.case) for n, s in parts)
    rec("PASS" if dfloor >= M.BOTTOM_CLEARANCE - 1e-6 else "FAIL", "bottom parts clear the floor",
        "tallest %s %.2f mm; lowest part Z %.2f, floor top %.2f: %.2f mm air (BOTTOM_CLEARANCE %.1f); "
        "nearest any case surface %.2f mm; %s" % (m.tallest[0], m.tallest[1], lowest, L["floor_top"], dfloor,
                                               M.BOTTOM_CLEARANCE, dcase, M.DNP_NOTE))
    del floor_only

    # ---------- 9. screws ----------
    th = M.STANDOFF_HEIGHT
    e_top = m.top_screw_l - M.PLATE_T
    e_bot = m.bot_screw_l - (L["pcb_top"] - L["cbore_top"])
    gap = th - e_top - e_bot
    st = "PASS" if gap >= 0 and min(e_top, e_bot) >= 1.5 else ("WARN" if gap >= 0 else "FAIL")
    rec(st, "screw lengths / thread", "top M2x%.2f (next shorter common %s), bottom M2x%.2f (next shorter common %s, from under the case floor); "
        "engagement %.2f / %.2f mm in a %.2f mm standoff, tips %.2f apart%s"
        % (m.top_screw_l, M.std_len(m.top_screw_l), m.bot_screw_l, M.std_len(m.bot_screw_l), e_top, e_bot, th, gap,
           "" if st == "PASS" else ": under 1.5 mm (~4 threads) each, see README"))

    # ---------- 10. split halves ----------
    lv, rv, cv = m.case_left.volume, m.case_right.volume, m.case.volume
    lr = inter_vol(m.case_left, m.case_right)
    bl, br = m.case_left.bounding_box(), m.case_right.bounding_box()
    s = m.split_x
    boss_cl = min(min(abs(h["X"] - s), abs(h["X"] - (s + M.SPLIT_LAP + M.SPLIT_FIT_GAP))) - M.BOSS_OD / 2 for h in m.holes
                  if s - M.BOSS_OD < h["X"] < s + M.SPLIT_LAP + M.BOSS_OD + 1) if any(
        s - M.BOSS_OD < h["X"] < s + M.SPLIT_LAP + M.BOSS_OD + 1 for h in m.holes) else 99
    usb_cl = min(abs(uc["X"] - uc["W"] / 2 - (s + M.SPLIT_LAP + M.SPLIT_FIT_GAP)), abs(uc["X"] + uc["W"] / 2 - s))
    cut_boss = [h["ref"] for h in m.holes if s - M.BOSS_OD / 2 < h["X"] < s + M.SPLIT_LAP + M.SPLIT_FIT_GAP + M.BOSS_OD / 2]
    ok = lr < VOL_EPS and not cut_boss and usb_cl > 0.5
    rec("PASS" if ok else "FAIL", "case split", "plane X %.2f (board centre %+.1f), lap %.1f, fit gap %.2f; halves %.1f x %.1f "
        "and %.1f x %.1f mm (height %.1f); overlap %.4f mm3; volumes %.1f + %.1f = %.1f of %.1f cm3 (fit gap removes %.2f); "
        "nearest boss edge %.1f mm, USB opening %.1f mm from the joint"
        % (s, M.SPLIT_X_OFFSET, M.SPLIT_LAP, M.SPLIT_FIT_GAP, bl.size.X, bl.size.Y, br.size.X, br.size.Y, bl.size.Z, lr,
           lv / 1e3, rv / 1e3, (lv + rv) / 1e3, cv / 1e3, (cv - lv - rv) / 1e3, boss_cl, usb_cl))

    # printable solids: valid B-rep and closed (manifold) STL from build.py
    for name, shp in (("case", m.case), ("case-left", m.case_left), ("case-right", m.case_right)):
        f = os.path.join(HERE, "stl", name + ".stl")
        tight = stl_closed(f) if os.path.exists(f) else None
        rec("PASS" if shp.is_valid and tight else "FAIL", "printable " + name,
            "B-rep valid %s, %s" % (shp.is_valid, "STL missing (run build.py)" if tight is None else
                                    "STL closed (every edge shared by 2 triangles)" if tight else "STL has open edges"))

    # ---------- 11. feet ----------
    fc = min(math.hypot(fx - h["X"], fy - h["Y"]) - M.FOOT_D / 2 - M.CBORE_D / 2 for fx, fy in m.feet for h in m.holes)
    rec("PASS" if fc > 0 else "WARN", "feet clear of screw heads", "%d feet D%.0f x %.1f; nearest counterbore %.1f mm"
        % (len(m.feet), M.FOOT_D, M.FOOT_H, fc))

    # ---------- 12. heights ----------
    lv_ = sorted(L.items(), key=lambda kv: kv[1])
    print("\nZ levels (mm, Z 0 = PCB top):")
    for k, v in reversed(lv_):
        print("  %-10s %+7.2f" % (k, v))
    cs = m.summary()["case_size"]
    rec("INFO", "heights", "cap top %.2f above PCB top; case floor bottom -> cap top %.2f mm, + feet %.2f mm; "
        "case %.2f x %.2f x %.2f mm; floor gap %.2f mm (PCB bottom -> floor top)"
        % (L["cap_top"], L["cap_top"] - L["floor_bot"], L["cap_top"] - L["foot_bot"], cs[0], cs[1], cs[2], m.floor_gap))
    rec("INFO", "placeholders", "switch housing / stem / pegs, cap corner + wall, USB-C body height, part heights, feet: UNVERIFIED")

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
