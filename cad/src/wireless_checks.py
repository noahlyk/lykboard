"""check.py section for the wireless additions (wireless.py): receiver pocket and latch, power button, cell bay and wire,
antenna, and what the board still has to do."""
import glob, math, os

from build123d import Axis, Location, Sphere, import_step

import wireless as W

EPS = 1e-3


def vol(a, b):
    try:
        r = a & b
        return sum(s.volume for s in r.solids()) if r is not None else 0.0
    except Exception:                # a failed boolean is never a pass
        return float("nan")


def zero(v):
    return v == v and v < EPS


def run(M, m, inst, rec, cad_dir, closed):
    L = m.L
    by = {n: s for n, g, s, c, r, p in inst}
    groups = {}
    for n, g, s, c, r, p in inst:
        groups.setdefault(g, []).append((n, s))
    height = L["wall_top"] - L["floor_bot"]
    rec("PASS" if M.STANDOFF_LOW_H == 8.0 and abs(height - 11.95) < 1e-6 else "FAIL", "wireless case height",
        "8 mm standoffs: case %.2f mm high (wired-only case 6.95), cavity under the PCB %.2f mm" % (height, M.STANDOFF_LOW_H))
    button(M, m, by, rec)
    pocket(M, m, by, inst, rec, cad_dir)
    cell(M, m, by, inst, rec)
    ant = W.antenna_box(M, m)
    metal = [(ant.distance_to(s), n) for g in ("standoff", "spacer", "screw_top", "screw_bottom", "cell", "receiver", "power_sw", "usb",
                                              "batt_conn") for n, s in groups.get(g, [])]
    metal.append((ant.distance_to(W.wire_shape(M, m)), "cell lead"))
    d, who = min(metal)
    rec("PASS" if d >= M.RADIO_ANT_CLEAR else "FAIL", "radio antenna free of metal",
        "nearest of screws, standoffs, cell and lead, receiver, switch, USB, cell connector: %.1f mm (%s), >= %.0f; case and feet are plastic / "
        "rubber (the plate is FR4; board copper is the PCB's job)" % (d, who, M.RADIO_ANT_CLEAR))
    board(M, m, rec)
    capp = os.path.join(cad_dir, "stl", "button-cap.stl")
    ok = len(by["button cap"].solids()) == 1 and os.path.exists(capp) and closed(capp)
    bb = by["button cap"].bounding_box()
    rec("PASS" if ok else "FAIL", "printable button cap", "stl/button-cap.stl one closed solid, %.1f x %.1f x %.2f mm; side wall of the "
        "rear cavity %.2f mm" % (bb.size.X, bb.size.Z, bb.size.Y, (M.PWR_CAP_D - M.PWR_CAP_HOLLOW[0]) / 2))


def button(M, m, by, rec):
    g = W.switch_geom(M, m)
    case, cap, sw = m.case, by["button cap"], by["SW700"]
    body, plunger = W.switch_shapes(M, m)
    cb, pb = cap.bounding_box(), plunger.bounding_box()
    axis = Axis((g["X"], 0, g["zc"]), (0, 1, 0))

    def moved(t):                       # the cap pushed t further in
        return cap.moved(Location((0, -t, 0)))
    off = max(abs((cb.min.X + cb.max.X) / 2 - (pb.min.X + pb.max.X) / 2), abs(g["zc"] - (pb.min.Z + pb.max.Z) / 2))
    relief = m.usb_recess["X"] + m.usb_recess["W"] / 2 if m.usb_recess else m.usb_cut["X"] + m.usb_cut["half_x"]
    wall = g["X"] - g["half"] - relief
    top = m.L["wall_top"] - (g["zc"] + M.PWR_DISH[1] / 2)
    skin = M.CASE_WALL - M.PWR_DISH_D
    rec("PASS" if off < 1e-6 and wall >= 4.0 and top >= 0.2 and skin >= 0.45 - 1e-9 else "FAIL", "power button dish",
        "round bore %.1f and button %.1f on the plunger axis; dish %.0f x %.0f x %.1f deep; %.2f mm solid wall to the USB-C relief, "
        "%.2f under the wall top, %.2f left behind the dish at the PCB" % (M.PWR_BORE_D, M.PWR_CAP_D, M.PWR_DISH[0], M.PWR_DISH[1],
                                                                          M.PWR_DISH_D, wall, top, skin))
    face = g["yf"] - cb.max.Y
    nearest = face - M.PWR_FLANGE_GAP
    on = face + M.PWR_SW_LATCH
    hits = [(d, v) for d in (0.0, M.PWR_SW_LATCH, M.PWR_SW_FULL)
            for v in [(vol(moved(d), case), vol(moved(d), body))] if not (zero(v[0]) and zero(v[1]))]
    rec("PASS" if not hits and abs(face - M.PWR_CAP_RECESS) < 1e-3 and nearest >= 0.0 and on >= M.PWR_DISH_D else "FAIL",
        "power button flush off, deep on",
        "face %.2f behind the wall plane off (%.2f at the flange stop: never proud), %.2f on, %.2f at full push; dish floor at %.1f, "
        "so on is level with or below it; nothing touches over the travel%s"
        % (face, nearest, on, face + M.PWR_SW_FULL, M.PWR_DISH_D, "" if not hits else "; HITS %s" % hits))
    out = vol(moved(-(M.PWR_FLANGE_GAP + 0.2)), case)
    turn = min(vol(cap.rotate(axis, a), case) + vol(cap.rotate(axis, a), plunger) for a in (-12, 12))
    fit = max(vol(moved(d), case) for d in (0.5, 1.5, 2.5, 4.0))
    rec("PASS" if out > EPS and turn > EPS and zero(fit) else "FAIL", "power button retained",
        "flange stops it %.2f out (overlap %.2f mm3 if forced), flats stop it turning (%.2f mm3 at 12 deg), goes in from inside "
        "before the board (%.3f mm3)" % (M.PWR_FLANGE_GAP, out, turn, fit))
    lo, hi = -2.0, 4.0                  # fingertip: deepest a ball can go along the button axis without touching the case
    for _ in range(12):
        mid = (lo + hi) / 2
        ball = Sphere(M.PWR_FINGER_R).moved(Location((g["X"], g["yf"] + M.PWR_FINGER_R - mid, g["zc"])))
        lo, hi = (mid, hi) if zero(vol(ball, case)) else (lo, mid)
    rec("PASS" if lo >= on - 0.05 else "FAIL", "fingertip reaches the button",
        "a %.0f mm radius fingertip gets %.2f behind the wall plane: latched face %.2f, full push %.2f (the pad gives the last %.1f)"
        % (M.PWR_FINGER_R, lo, on, face + M.PWR_SW_FULL, max(face + M.PWR_SW_FULL - lo, 0)))
    slide = max(vol(sw.moved(Location((0, -d, 0))), case) for d in (0.0, 0.4, 0.8, 1.2, 2.0))
    rec("PASS" if zero(slide) else "FAIL", "switch slides into place",
        "SW700 moved up to 2 mm towards the front (the board tilted in, USB first) meets nothing of the case (%.3f mm3)" % slide)
    gap, who = min((body.distance_to(s), n) for n, s in by.items() if n.startswith("standoff "))
    rec("PASS" if gap <= 0.5 else "FAIL", "power switch backed",
        "%s is %.2f mm behind the switch body and stops it if the pads give" % (who, gap))


def pocket(M, m, by, inst, rec, cad_dir):
    g = W.rx_geom(M, m)
    case, rx = m.case, by["receiver"]
    zone = W.latch_zone(M, m)
    from wireless import box
    near = case & box(g["end"] - 3, g["face"] + 2, g["yc"] - 14, g["yc"] + 14, m.L["floor_bot"] - 2, m.L["wall_top"] + 1)
    arm = near & zone
    ribs = box(g["end"], g["face"], g["yc"] - g["half"] - 0.02, g["yc"] - g["half"] + M.RX_RIB + 0.01, g["floor"] + 0.01, g["top"])
    rest = near - zone - ribs
    rb = rx.bounding_box()
    sizes = (rb.size.X, rb.size.Y, rb.size.Z)
    fit = ((M.RX_SLOT_W - M.RX_W) / 2, M.RX_SLOT_H - M.RX_T, M.RX_SLOT_DEPTH - M.RX_L)
    walls = vol(rx, case - ribs - zone)
    ribv = vol(rx, case)
    ok = abs(sizes[0] - M.RX_L) < 1e-3 and abs(rb.max.X - g["face"]) < 1e-3 and zero(walls) and min(fit) >= 0.09 and ribv < 3.0
    rec("PASS" if ok else "FAIL", "receiver pocket",
        "receiver %.2f x %.2f x %.2f seated: tail flush with the wall, %.2f per side / %.2f above / %.2f at the plug; no contact with "
        "walls or end stop (%.3f mm3), crush ribs press %.3f mm3; slot opening %.1f x %.1f, %.1f deep"
        % (sizes[0], M.RX_W, M.RX_T, fit[0], fit[1], fit[2], walls, ribv, M.RX_SLOT_W, M.RX_SLOT_H, M.RX_SLOT_DEPTH))
    # insert / pull out: step the receiver along the slot with the arm at rest and bent out of the way
    need = M.RX_W / 2 - (g["half"] - M.RX_LATCH_BUMP)
    bent = arm.moved(Location((0, need + 0.05, 0)))
    steps = [i * 0.25 for i in range(1, 17)] + [6.0, 12.0, 20.0, 28.0, 36.0, 44.0]
    rest_hit = max(vol(rx.moved(Location((d, 0, 0))), arm) for d in steps)
    seated = vol(rx, arm)
    bent_hit = max(vol(rx.moved(Location((d, 0, 0))), bent) for d in [0.0] + steps)
    fixed_hit = max(vol(rx.moved(Location((d, 0, 0))), rest) for d in [0.0] + steps)
    room = vol(bent, rest)
    arm_h = g["top"] - M.RX_LATCH_SLIT / 3 - m.L["floor_bot"]
    ln = M.RX_LATCH_L - M.RX_DIMPLE_FROM_TAIL
    strain = 3 * M.RX_LATCH_T * need / (2 * ln ** 2)
    force = 3 * 2000 * (arm_h * M.RX_LATCH_T ** 3 / 12) * need / ln ** 3
    ok = zero(seated) and rest_hit > 0.02 and zero(bent_hit) and zero(fixed_hit) and zero(room) and \
        need + 0.05 < M.RX_LATCH_SLIT and strain < 0.015 and len(arm.solids()) == 1
    rec("PASS" if ok else "FAIL", "receiver latch clicks and releases",
        "bump sits in the dimple at rest (overlap %.3f mm3); pulling needs the arm %.2f mm out (peak overlap %.3f mm3 if it did not move), "
        "then it slides free over the whole path (%.3f mm3); %.2f mm slit behind the arm; arm %.1f x %.1f x %.1f, strain %.2f %%, "
        "about %.1f N at the bump (PETG, estimate)"
        % (seated, need, rest_hit, bent_hit, M.RX_LATCH_SLIT, ln, M.RX_LATCH_T, arm_h, strain * 100, force))
    # nothing above the slot reaches into it
    low = box(g["end"] - M.RX_SLOT_WALL, g["face"] - M.CASE_WALL, g["yc"] - g["outer"], g["yc"] + g["outer"], g["floor"], g["top"] + 0.05)
    above = [(vol(low, s), n) for n, grp, s, c, r, p in inst if grp in ("part", "switch", "standoff", "pcb", "radio", "batt_conn", "cell")]
    v = max(above)
    rec("PASS" if zero(v[0]) else "FAIL", "receiver pocket clear of the board",
        "slot walls up to Z %+.1f: no switch post, part, standoff or cell inside the pocket's box (worst %.3f mm3 %s)" % (g["top"], v[0], v[1]))
    files = sorted(glob.glob(os.path.join(os.environ.get("RX_STEP_DIR", os.path.join(cad_dir, "receiver")), "receiver-shell-*.step")))
    if not files:
        rec("INFO", "receiver shell STEP", "cad/receiver/ is not in this tree (branch wireless-receiver): envelope model used")
        return
    off = (g["face"] - (M.RX_L - M.RX_NOSE - 4.45), g["yc"], g["z0"] + 1.1)       # shell.py frame: tail s TAIL, bottom z -1.1
    halves = [import_step(f).rotate(M.Axis.Z, 90).moved(Location(off)) for f in files]
    boxes = [h.bounding_box() for h in halves]
    end = max(b.max.X for b in boxes)
    dev = max(abs(end - g["face"]), abs(min(b.min.Z for b in boxes) - g["z0"]), abs(max(b.max.Z for b in boxes) - g["z0"] - M.RX_T),
              abs(max(b.max.Y for b in boxes) - min(b.min.Y for b in boxes) - M.RX_W))
    hw = sum(vol(h, case - ribs - zone) for h in halves)
    hl = sum(vol(h, arm) for h in halves)
    rec("PASS" if dev < 0.02 and zero(hw) and zero(hl) else "FAIL", "receiver shell STEP",
        "%d real shell halves seated: envelope error %.3f mm, overlap with pocket %.3f mm3, with the latch at rest %.3f mm3"
        % (len(files), dev, hw, hl))


def cell(M, m, by, inst, rec):
    g = W.batt_geom(M, m)
    c, case = by["cell"], m.case
    cb = c.bounding_box()
    others = [(c.distance_to(s), n) for n, grp, s, co, r, p in inst
              if n not in ("cell", "case") and abs(s.center().X - g["X"]) < 70 and abs(s.center().Y - g["Y"]) < 60]
    d, who = min(others)
    held_up = vol(c.moved(Location((0, 0, M.BATT_LIP_GAP + 0.6))), case)
    held = [vol(c.moved(Location((dx, dy, 0))), case) for dx, dy in ((1, 0), (-1, 0), (0, 1), (0, -1))]
    rec("PASS" if zero(vol(c, case)) and d >= 1.0 and held_up > EPS and min(held) > EPS else "FAIL", "cell bay fits and holds",
        "%.0f x %.0f x %.1f cell on the floor, %.1f play per side; ribs stop it in all four directions, two lips %.1f above it; nearest "
        "part / post / standoff %.2f mm (%s)" % (cb.size.X, cb.size.Y, cb.size.Z, M.BATT_FIT, M.BATT_LIP_GAP, d, who))
    w = W.wire_shape(M, m)
    hit = [(vol(w, s), n) for n, grp, s, co, r, p in inst if n not in ("cell", "J700") and s.bounding_box().min.Z < w.bounding_box().max.Z]
    bad = [h for h in hit if not zero(h[0])]
    pts = W.wire_path(M, m)
    length = sum(math.dist(a, b) for a, b in zip(pts, pts[1:]))
    rec("PASS" if not bad else "FAIL", "cell lead route",
        "%.0f mm from the bay's exit gap to J700, %d clips, %.1f dia pair on the floor: %s"
        % (length, len(W.wire_clips(M, m)) // 2, M.BATT_WIRE_D, "clear" if not bad else "BLOCKED by %s" % bad[:4]))


def board(M, m, rec):
    """what the PCB must do for this case"""
    ox, oy = m.data["case_outline"]["origin"]
    b = m.data["board"]
    pw = m.data["placement_wireless"]
    holes = [(h["x"] - ox, h["y"] - oy, h["dx"] / 2, s["ref"]) for s in b["switches"] for h in s["holes"]]
    holes += [(h["x"] - ox, h["y"] - oy, h["drill"] / 2, h["ref"]) for h in b["standoffs"]]
    X, Y = M.PWR_SW_AT

    def pad_gap(dx, dy, w, hh):
        return min((math.hypot(max(abs(hx - X - dx) - w / 2, 0), max(abs(hy - Y - dy) - hh / 2, 0)) - r, ref) for hx, hy, r, ref in holes)
    used = min(pad_gap(dx, dy, 2.0, 1.0) for dx in (-4.0, 4.0) for dy in (-0.35, 1.65))
    rec("PASS" if used[0] >= 0.3 else "FAIL", "SW700 pads at the case's position",
        "pads 1-4 at key-area %s: %.2f mm to the nearest hole (%s, >= 0.3); NC leads 5 / 6 clipped" % (M.PWR_SW_AT, used[0], used[1]))
    onboard = [p for p in b["parts"] if p["ref"] == "SW700"]
    at = (onboard[0]["x"] - ox, onboard[0]["y"] - oy) if onboard else tuple(pw["SW700"][:2])
    same = math.dist(at, M.PWR_SW_AT) < 0.05
    rec("PASS" if same else "FAIL", "BOARD: SW700 position", "%s says %s, the case is built for %s"
        % ("the board" if onboard else "placement.json", [round(v, 2) for v in at], M.PWR_SW_AT))
    for ref, want in M.PCB_PENDING.items():
        p = next((p for p in b["parts"] if p["ref"] == ref), None)
        at = (p["x"] - ox, p["y"] - oy) if p else tuple(pw[ref][:2])
        same = math.dist(at, want) < 0.5
        rec("PASS" if same else "WARN", "BOARD: %s position" % ref, "the case is built for key-area %s%s"
            % (want, "" if same else "; the committed board still has %s" % [round(v, 2) for v in at]))
