"""check.py section for the wireless additions (wireless.py): receiver pocket and latch, power button, cell bay and wire,
antenna, and what the board still has to do."""
import glob, math, os

from build123d import Axis, Location, Sphere, import_step
from wireless import box as box_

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
    want = 8.0 if M.DONGLE8 else 6.0
    rec("PASS" if M.STANDOFF_LOW_H == want and abs(height - (want + M.PCB_T + M.PLATE_GAP - (M.TAPE_T or M.PLATE_WALL_GAP) + M.CASE_FLOOR_T)) < 1e-6 else "FAIL", "wireless case height",
        "%s: %g mm standoffs, case %.2f mm high = floor %.1f + standoff + PCB %.1f + plate gap %.2f - %.2f under the plate (was 10.35 with the drawing's 1.30 gap), cavity under the PCB %.2f mm" % (M.CASE_VARIANT, M.STANDOFF_LOW_H, height, M.CASE_FLOOR_T, M.PCB_T, M.PLATE_GAP, M.TAPE_T or M.PLATE_WALL_GAP, M.STANDOFF_LOW_H))
    button(M, m, by, rec)
    if M.DONGLE8:
        pocket(M, m, by, inst, rec, cad_dir)
    else:
        rec("INFO", "old dongle checks SKIPPED", "default case: no roof and no 8 mm pocket, so 'receiver slot roof / pocket / latch / shell', 'dongle eject path' "
            "and 'push-push *' are not run (CASE_VARIANT=dongle8 runs them); 'latch *' below replace them")
        latch_checks(M, m, by, inst, rec)
        floor_pocket_checks(M, m, by, rec)
    rim(M, m, rec)
    cell(M, m, by, inst, rec)
    ant = W.antenna_box(M, m)
    metal = [(ant.distance_to(s), n) for g in ("standoff", "spacer", "washer", "screw_top", "screw_bottom", "cell", "receiver", "power_sw", "usb",
                                              "batt_conn") for n, s in groups.get(g, [])]
    d, who = min(metal)
    lead = ant.distance_to(W.wire_shape(M, m))
    rec("PASS" if d >= M.RADIO_ANT_CLEAR else "FAIL", "radio antenna free of metal",
        "nearest of screws, standoffs, cell, receiver, switch, USB, cell connector: %.1f mm (%s), >= %.0f; case and feet are plastic / "
        "rubber (the plate is FR4; board copper is the PCB's job)" % (d, who, M.RADIO_ANT_CLEAR))
    rec("PASS" if lead >= M.RADIO_ANT_CLEAR else "WARN", "OPEN: cell lead vs antenna keep-out",
        "the lead pair (insulated, on the floor 3.5 mm under the module) comes within %.1f mm of the antenna end (3D, envelope of the pair), "
        "keep-out %.0f: the plug's back is fixed by J700 and the lead must leave it towards the module side" % (lead, M.RADIO_ANT_CLEAR))
    board(M, m, rec)
    capp = os.path.join(cad_dir, "stl", "button-cap.stl")
    ok = len(by["button cap"].solids()) == 1 and os.path.exists(capp) and closed(capp)
    bb = by["button cap"].bounding_box()
    sock = M.PWR_SW_PLUNGER[0] + 2 * (M.PWR_CAP_SOCKET_FIT + 0.2)             # the widest variant's socket
    thin = (M.PWR_CAP_D - sock * math.sqrt(2)) / 2                             # wall at the socket corners inside the round stem
    rec("PASS" if ok and thin >= 0.8 else "FAIL", "printable button cap", "stl/button-cap.stl one closed solid, %.1f x %.1f x %.2f mm; prints key block down "
        "(socket mouth on the bed, face up), no supports: the socket roof is a %.1f mm bridge; thinnest wall round the socket %.2f mm in the +0.2 variant (>= 0.8)"
        % (bb.size.X, bb.size.Z, bb.size.Y, sock, thin))


def latch_checks(M, m, by, inst, rec):
    """the default case's dongle pocket and hook latch (latch.py): room between the columns, latched / released / pushed states, the arm"""
    import latch
    q = latch.geom(M, m)
    n = latch.numbers(M, m)
    place = lambda s: W.rx_place(M, m, s)                                                   # noqa: E731
    rx = W.receiver_local(M, m)
    case = m.case & W.lbox(M, m, q["end"] - 4, 8, -16, 22, m.L["floor_bot"] - 2, m.L["wall_top"] + 1)
    arm0 = place(latch.arm(M, m))
    bent = place(latch.arm(M, m, n["need"]))
    fixed = case - arm0
    gaps = {}
    for dy in (-M.RX_CLEAR_SIDE, 0.0, M.RX_CLEAR_SIDE):
        d = place(rx.moved(Location((0, dy, 0))))
        bb = d.bounding_box()
        for nm, grp, s, co, r, p in inst:
            if grp not in ("switch", "standoff", "part", "pcb", "usb", "radio", "batt_conn", "cell", "power_sw", "screw_bottom"):
                continue
            b = s.bounding_box()
            if b.min.X > bb.max.X + 4 or b.max.X < bb.min.X - 4 or b.min.Y > bb.max.Y + 4 or b.max.Y < bb.min.Y - 4:
                continue
            key = {"switch": "switch posts / pegs", "part": "underside parts", "standoff": "standoffs", "pcb": "PCB"}.get(grp, grp)
            v = d.distance_to(s)
            if v < gaps.get(key, (99,))[0]:
                gaps[key] = (v, nm)
    worst = min(v for v, _ in gaps.values())
    rec("PASS" if worst >= 0.2 else "FAIL", "latch: dongle fits between the columns",
        "shell %.1f x %.1f in the column gap at x %.2f, on a floor recessed %.1f (%.2f left), no roof; nearest with the slot play taken up either way: %s; "
        "it can lift %.2f before a peg stops it (the latch holds +-0.15 at the tail)" % (M.RX_W, M.RX_T, M.RX_SLOT_X, M.LB_RECESS, m.L["floor_top"] - M.LB_RECESS - m.L["floor_bot"],
        ", ".join("%s %.2f (%s)" % (k, v, w) for k, (v, w) in sorted(gaps.items(), key=lambda i: i[1][0])[:5]),
        (m.L["pcb_bot"] - 1.8) - (q["floor"] + M.RX_T)))
    seated = vol(place(rx), case)
    pulled = max(vol(place(rx.moved(Location((d, 0, 0)))), arm0) for d in (0.3, 0.6, 1.0))
    path = [i * 0.5 for i in range(0, 13)] + [8.0, 12.0, 20.0, 30.0, 39.0]
    stay = fixed + bent
    free = max(vol(place(rx.moved(Location((d, 0, 0)))), stay) for d in path)
    rec("PASS" if zero(seated) and pulled > EPS and zero(free) else "FAIL", "latch: holds and releases",
        "latched: no overlap with the case (%.3f mm3); pulled 0.3 to 1.0 with the arm at rest the hook is in the way (%.2f mm3); with the hook moved %.1f "
        "out the dongle leaves over %d positions up to %.0f mm (%.3f mm3)" % (seated, pulled, n["need"], len(path), path[-1], free))
    bfree = vol(bent, fixed)
    rec("PASS" if zero(bfree) and n["strain"] < 0.015 and n["rake_hold"] > n["rake_need"] and len(arm0.solids()) == 1 else "FAIL", "latch: arm",
        "arm %.1f thick x %.1f high, %.1f from root to hook, hook %.2f into the ledge; moved %.1f it touches nothing (%.3f mm3); strain %.2f %%, %.2f N at the "
        "hook, button %.1f N over %.2f mm (PETG, calculated); the %.0f deg rake pulls the hook in with %.2f N against %.2f from the spring's off-centre pull"
        % (M.LB_ARM_T, n["h"], n["length"], n["engage"], n["need"], bfree, 100 * n["strain"], n["force_hook"], n["button_force"], n["travel"],
           M.RX_LATCH_RAKE, n["rake_hold"], n["rake_need"]))
    b0, b1 = place(latch.button(M, m)), place(latch.button(M, m, n["travel"]))
    rest_hit, push_fixed = vol(b0, m.case), vol(b1, fixed)
    drive, ride = vol(b1, arm0), vol(b1, bent)
    out_stop = vol(place(latch.button(M, m, -0.4)), m.case)
    rec("PASS" if zero(rest_hit) and zero(push_fixed) and drive > EPS and ride < 0.15 and out_stop > EPS else "FAIL", "latch: button",
        "%.1f x %.1f face beside the mouth, %.1f behind the wall face; released: no overlap (%.3f mm3); pushed %.2f it moves only the arm (walls / rails %.3f mm3, "
        "into the arm at rest %.3f, into the moved arm %.3f mm3); pulled outwards the collar stops it (%.2f mm3 at 0.4)"
        % (M.LB_BUTTON_W, q["top"] - 0.15 - m.L["floor_top"], M.LB_BUTTON_RECESS, rest_hit, n["travel"], push_fixed, drive, ride, out_stop))
    ph = max(vol(place(latch.pusher(M, m, d)), m.case) for d in (0.0, 1.0, 2.5, 4.0, M.LB_EJECT))
    stop = vol(place(latch.pusher(M, m, M.LB_EJECT + 0.5)), m.case)
    drop = vol(place(latch.pusher(M, m).moved(Location((0, 0, 6)))), m.case)
    rec("PASS" if zero(ph) and stop > EPS and zero(drop) and n["spring_ejected"] > 0.3 else "FAIL", "latch: pusher and spring",
        "pusher slides %.0f from latched to ejected without contact (%.3f mm3), its ears stop it there (%.2f mm3 at +0.5), drops in from above (%.3f); spring "
        "%.0f long latched, %.0f ejected: %.1f / %.1f N for an ASSUMED pen-type spring (free %.0f, %.2f N/mm, OD <= %.1f)"
        % (M.LB_EJECT, ph, stop, drop, M.LB_SPRING_LATCHED, M.LB_SPRING_LATCHED + M.LB_EJECT, n["spring_latched"], n["spring_ejected"], M.LB_SPRING_FREE,
           M.LB_SPRING_RATE, M.LB_SPRING_OD))
    files = sorted(glob.glob(os.path.join(M.HERE, M.RECEIVER_DIR, "receiver-shell-*.step")))
    halves = W.shell_in_pocket(M, m, [import_step(f) for f in files])
    hw = sum(vol(h, m.case) for h in halves)
    rec("PASS" if len(files) == 2 and zero(hw) else "FAIL", "latch: real shell halves", "%d printed shell halves seated: overlap with the case %.3f mm3" % (len(files), hw))


def floor_pocket_checks(M, m, by, rec):
    """floor left under each pocket (a full slab of that thickness is solid), air under SW700 / J700 (the part moved down by the required air still
    touches nothing), nothing left inside the pocket, standoffs seated on full floor"""
    L = m.L
    for r in W.pocket_rects(M, m):
        name, x0, x1, y0, y1, d = r
        left = M.CASE_FLOOR_T - d
        slab = W.pocket_tool(M, m, r, L["floor_bot"] + 0.001, L["floor_bot"] + left - 0.001)
        full = vol(m.case, slab) / slab.volume
        empty = vol(m.case, W.pocket_tool(M, m, r, L["floor_top"] - d + 0.01, L["floor_top"] - 0.01))
        rec("PASS" if full > 0.999 and left >= M.POCKET_FLOOR_MIN - 1e-9 and zero(empty) else "FAIL", "floor pocket " + name,
            "%.1f x %.1f, %.2f deep; floor left %.2f (>= %.1f, slab %.2f %% solid); leftover inside the pocket %.3f mm3"
            % (x1 - x0, y1 - y0, d, left, M.POCKET_FLOOR_MIN, 100 * full, empty))
    for ref, label, pocket in (("SW700", "power switch", M.SW_POCKET), ("J700", "cell connector", M.CONN_POCKET)):
        s = by[ref]
        nom = s.bounding_box().min.Z - (L["floor_top"] - pocket)
        h = M.PWR_SW_BODY[2] if ref == "SW700" else M.BATT_CONN_BODY[2]
        nom = min(nom, M.STANDOFF_LOW_H + pocket - h)
        hit = vol(s.moved(Location((0, 0, -M.BOTTOM_CLEARANCE_MIN))), m.case)
        rec("PASS" if nom >= M.BOTTOM_CLEARANCE_MIN - 1e-6 and zero(hit) else "FAIL", "air under " + ref,
            "%s: %.2f mm to the pocket floor (>= %.1f); %.2f with the part +0.1 and the standoff -%.2f; moved down %.1f it touches %.3f mm3 of case"
            % (label, nom, M.BOTTOM_CLEARANCE_MIN, nom - 0.1 - M.STANDOFF_L_TOL, M.STANDOFF_L_TOL, M.BOTTOM_CLEARANCE_MIN, hit))


def rim(M, m, rec):
    """material under the button counterbore and the USB funnel, above the rounded bottom edge of the back face"""
    g = W.switch_geom(M, m)
    L = m.L
    for name, zb in (("button counterbore", g["zc"] - M.PWR_DISH[1] / 2), ("USB funnel", m.usb_funnel["z0"])):
        flat = zb - (L["floor_bot"] + M.CASE_BOTTOM_EDGE_R)
        rec("PASS" if flat >= 0.4 - 1e-9 else "FAIL", "wall below the " + name,
            "%.2f of flat face between it and the R %.1f bottom edge (>= 0.4), %.2f down to the floor underside plane" % (flat, M.CASE_BOTTOM_EDGE_R, zb - L["floor_bot"]))


def button(M, m, by, rec):
    g = W.switch_geom(M, m)
    case, cap, sw = m.case, by["button cap"], by["SW700"]
    body, plunger = W.switch_shapes(M, m)               # fixed body; moving keystake (stem + tip), which the cap rides on
    cb, pb = cap.bounding_box(), plunger.bounding_box()
    axis = Axis((g["X"], 0, g["zc"]), (0, 1, 0))

    def moved(t, dz=0.0):               # the cap pushed t further in (and lifted dz)
        return cap.moved(Location((0, -t, dz)))
    off = max(abs((cb.min.X + cb.max.X) / 2 - (pb.min.X + pb.max.X) / 2), abs(g["zc"] - (pb.min.Z + pb.max.Z) / 2))
    relief = m.usb_recess["X"] + m.usb_recess["W"] / 2 if m.usb_recess else m.usb_cut["X"] + m.usb_cut["half_x"]
    wall = g["X"] - g["half"] - relief
    top = m.L["wall_top"] - (g["zc"] + M.PWR_DISH[1] / 2)
    R, FULL, LATCH, TOL = g["recess"], M.PWR_SW_FULL, M.PWR_SW_LATCH, M.PWR_SW_TOL
    D = g["dish_d"]                                         # the bore runs through the wall
    ceil_skin = M.CASE_WALL - M.PWR_CB_T                    # wall left behind the counterbore floor: the stop the key block meets
    play = (M.PWR_BORE_D - M.PWR_CAP_D) / 2
    lead = 0.5                                              # the fillet on the face edge (wireless.button_cap): it leads the cap back into the bore
    past = R + FULL + 2 * TOL - D                           # how far the face goes behind the wall's inner face at the deepest push
    rec("PASS" if off < 1e-6 and wall >= 1.2 and top >= 1.2 and ceil_skin >= 1.0 - 1e-9 and play >= 0.25 and lead >= play + 0.1 and past <= 1.0 else "FAIL",
        "power button dish",
        "round bore %.1f through the %.1f wall and button %.1f on the plunger axis (%.2f radial play: the cap rides on the switch, not in the case); straight counterbore "
        "dia %.0f x %.1f deep; cap face at full push %.2f deep: up to %.2f behind the wall's inner face at the deepest push (<= 1.0), it comes back in on its %.1f edge fillet (> the play); %.2f mm solid wall to the USB-C relief (>= 1.2), "
        "%.2f under the wall top, wall left behind the counterbore floor %.2f (>= 1.0); no funnel, no ceiling step, nothing hangs over the cap"
        % (M.PWR_BORE_D, M.CASE_WALL, M.PWR_CAP_D, play, M.PWR_DISH[0], M.PWR_CB_T, R + FULL, past, lead, wall, top, ceil_skin))
    # ---- the socket against the drawing's actuator ----
    pw, pl, ph = M.PWR_SW_PLUNGER
    c = M.PWR_CAP_SOCKET_FIT
    on_tip = vol(cap, plunger)
    shoulder = g["t_guide"] - g["t_rear"]                         # cap rear to the stem's shoulder
    turn_free = math.degrees(math.asin(min(1.0, (pw + 2 * c) / (pw * math.sqrt(2)))) - math.pi / 4)      # a square tip in a square socket
    rec("PASS" if zero(on_tip) and 0 <= shoulder <= 0.5 and M.PWR_CAP_SOCKET >= 0.75 * pl and abs(g["t_tip"] - R - M.PWR_CAP_FACE_T) < 1e-6 else "FAIL",
        "power button socket = XKB5858 actuator",
        "drawing X-XKB5858-Z-F rev A1: tip %.2f x %.2f, %.2f long, on a %.2f x %.2f stem that moves with it; socket %.2f x %.2f, %.2f deep with a %.1f lead-in "
        "(%.0f %% of the tip inside; was 0.2), tip end bottoms on the %.2f face, cap rear %.2f in front of the stem's shoulder; cap on the modelled tip overlaps %.3f mm3; "
        "square on square: free turn +-%.1f deg at this fit (variants +0.1 / +0.2: wider)"
        % (pw, ph, pl, M.PWR_SW_GUIDE[0], M.PWR_SW_GUIDE[2], pw + 2 * c, ph + 2 * c, M.PWR_CAP_SOCKET, M.PWR_CAP_SOCKET_LEAD, 100 * M.PWR_CAP_SOCKET / pl,
           M.PWR_CAP_FACE_T, shoulder, on_tip, turn_free))
    # ---- the states (and the drawing's tolerance corners): face depth, margins, clearances.  Cap and keystake move together ----
    face0 = g["yf"] - cb.max.Y                                   # released, nominal plunger
    states = [("released", 0.0, 0.0), ("latched", LATCH, 0.0), ("full push", FULL, 0.0),
              ("latched, stroke +tol", LATCH + TOL, 0.0), ("full, stroke +tol, plunger -tol", FULL + TOL, TOL)]
    allok = abs(face0 - R) < 1e-3 and face0 - M.PWR_FLANGE_GAP > 0.2
    for name, d, short in states:
        f = face0 + d + short                                       # a shorter plunger sits deeper: the cap follows it
        body_gap = g["t_body"] - (g["t_rear"] + d)                  # cap rear to the body front (both on the switch: the plunger length does not enter)
        cheek = g["t_cheek"] - (g["t_rear"] + d + short)            # the key block is still between the cheeks
        hit = max(vol(moved(d + short), case), vol(moved(d + short), body))
        ok = zero(hit) and f - (0 if d else M.PWR_FLANGE_GAP) >= 0.2 and body_gap >= M.PWR_BODY_CLEAR - 1e-9 and cheek >= -1e-9
        allok = allok and ok
        rec("PASS" if ok else "FAIL", "power button state: " + name,
            "cap face %.2f behind the wall face (never proud, >= 0.2), cap rear %.2f from the switch body, key block %.2f inside the cheeks' end; "
            "overlap with case / switch body %.3f mm3" % (f, body_gap, cheek, hit))
    pin = g["yf"] - cb.max.Y - M.PWR_FLANGE_GAP                  # released with a plunger that is too long: the key block stops the cap here
    on = face0 + LATCH
    proud_case = vol(case, box_(g["X"] - 9, g["X"] + 9, g["yf"] + 1e-3, g["yf"] + 3, g["zc"] - 8, g["zc"] + 8))
    rec("PASS" if zero(proud_case) and pin >= 0.2 and abs(g["yf"] - cb.max.Y - R) < 1e-3 else "FAIL", "power button never proud",
        "nothing of the case (dish rim included) stands out of the wall face over the button area (%.3f mm3 beyond the plane); cap face %.2f behind "
        "it released, %.2f at the stop (key block on the wall's inner face, a too-long plunger); a flat plate or soft surface on the whole back wall "
        "stays %.2f from the cap in every state" % (proud_case, face0, pin, pin))
    out = vol(moved(-(M.PWR_FLANGE_GAP + 0.2)), case)
    turn_sw = min(vol(cap.rotate(axis, a), plunger) for a in (-12, 12))
    turn_case = min(vol(cap.rotate(axis, a), case) for a in (-12, 12))
    # as it is put in: the cap already on the switch, the board tilted and held s forward, then lowered and slid back
    s_in = g["t_key"] - R + 0.1                                    # forward shift that brings the face 0.1 inside the wall's inner face... plus the block's gap
    s_in = M.CASE_WALL - R + 0.1
    drop = max(vol(moved(s_in, dz), case) for dz in (0.0, 1.0, 2.0, 4.0, 8.0))
    slide = max(vol(moved(s_in * k / 6), case) for k in range(7))
    tilt = math.degrees(math.acos(max(-1.0, 1 - s_in / m.BH)))
    rec("PASS" if out > EPS and turn_sw > EPS and turn_case > EPS and zero(drop) and zero(slide) else "FAIL", "power button retained",
        "the key block stops it %.2f out (overlap %.2f mm3 if forced); it cannot turn: at 12 deg it would cut the square tip (%.2f mm3) and the cheeks (%.2f mm3), "
        "free play of the block between the cheeks %.2f per side; goes in ON the switch: board %.2f forward, lowered between the cheeks (%.3f mm3) and slid back "
        "into the bore (%.3f mm3), i.e. the board tilted about %.0f deg, back edge first"
        % (M.PWR_FLANGE_GAP, out, turn_sw, turn_case, M.PWR_KEY_FIT, s_in, drop, slide, tilt))

    reach = lambda r, dx=0.0, dz=0.0: W.probe_reach(M, m, r, dx, dz)       # noqa: E731
    toggle_at = R + LATCH - TOL                                   # face depth at which the weakest switch latches
    big = next((r for r in (6, 7, 8, 9, 10, 12, 15, 20, 30, 50) if reach(r) < toggle_at), None)
    touch = next((r for r in (10, 15, 20, 30, 40, 60, 100, 200) if reach(r) < face0 - 0.02), None)
    ball, rod_r = reach(M.PWR_BALL_D / 2), reach(M.PWR_ROD_D / 2)
    off = [(dz, reach(M.PWR_BALL_D / 2, 0, dz)) for dz in (0.0, 2.0, 3.0, 4.0, 5.0, 6.0)]
    safe_off = next((dz for dz, rr in off if rr < face0 - 0.02), None)
    rec("PASS" if big is not None and touch is not None else "FAIL", "power button anti-toggle (objects from outside)",
        "a flat plate or any surface with curvature radius over %s mm cannot touch the cap (face %.2f behind the plane); radius over %s mm cannot push it to the "
        "latch point (face %.2f deep, %.2f from the released face); a %.0f mm ball on the axis dips %.2f (%s), a %.0f mm rod goes down the bore (%s): objects smaller "
        "than the dish go in by design, like a fingertip%s" % (touch, face0, big, toggle_at, LATCH - TOL, M.PWR_BALL_D, ball,
        "reaches the cap and could latch it" if ball >= toggle_at else "stops short of the latch point", M.PWR_ROD_D,
        "reaches the cap" if rod_r >= face0 else "stops short",
        "; the 6 mm ball misses the cap face once it is %.0f mm off the axis (down)" % safe_off if safe_off else ""))
    # fingertip: a soft pad as a ball of radius PWR_FINGER_R (10 wide); the pad gives up to PWR_FINGER_GIVE
    fr = reach(M.PWR_FINGER_R)
    full_face = face0 + FULL
    rec("PASS" if fr >= full_face - M.PWR_FINGER_GIVE else "FAIL", "fingertip reaches the button",
        "a soft fingertip pad (ball radius %.0f, 10 wide) gets %.2f behind the wall plane before the rigid model touches the dish; the cap face is "
        "%.2f released, %.2f latched, %.2f at full push: it reaches released and latched, and full push needs the pad to give %.2f (<= %.1f)"
        % (M.PWR_FINGER_R, fr, face0, on, full_face, max(full_face - fr, 0), M.PWR_FINGER_GIVE))
    full_face = face0 + FULL
    lo, hi = cb.min, cb.max
    near = [(n, s) for n, s in by.items() if n not in ("button cap", "SW700", "case") and not n.startswith(("cap", "stem", "switch")) and
            s.bounding_box().max.X > lo.X - 0.5 and s.bounding_box().min.X < hi.X + 0.5 and s.bounding_box().max.Z > lo.Z - 0.5 and
            s.bounding_box().min.Z < hi.Z + 0.5 and s.bounding_box().max.Y > lo.Y - M.PWR_SW_FULL - 0.5 and s.bounding_box().min.Y < hi.Y + 0.5]
    worst = max(((vol(moved(d), s), n) for n, s in near for d in (0.0, M.PWR_SW_LATCH, M.PWR_SW_FULL)), default=(0.0, "-"))
    rec("PASS" if zero(worst[0]) else "FAIL", "power button clear of the board",
        "the cap over its whole travel (0 to %.1f in) touches no PCB, part, standoff or screw (%d neighbours tested, worst %.3f mm3 %s); "
        "cap top %.2f under the PCB bottom" % (M.PWR_SW_FULL, len(near), worst[0], worst[1], cb.max.Z - m.L["pcb_bot"]))
    slide = max(vol(sw.moved(Location((0, -d, 0))), case) for d in (0.0, 0.4, 0.8, 1.2, 2.0))
    rec("PASS" if zero(slide) else "FAIL", "switch slides into place",
        "SW700 moved up to 2 mm towards the front (the board tilted in, USB first) meets nothing of the case (%.3f mm3)" % slide)
    gap, who = min((body.distance_to(s), n) for n, s in by.items() if n.startswith("standoff "))
    rec("PASS" if gap <= 0.5 else ("FAIL" if M.DONGLE8 else "WARN"), "power switch backed",
        "%s is %.2f mm behind the switch body and stops it if the pads give%s" % (who, gap, "" if gap <= 0.5 else
        " (more than 0.5 with a 3.0 AF standoff: the four soldered pads carry the button force alone for that distance)"))


def roof(M, m, case, rec):
    """the roof over the whole receiver slot (both latch variants): thick enough for a bureau, under the switch post ends, covers the whole
    plan of the slot, and the dongle's play under it and beside it is small"""
    g = W.rx_geom(M, m)
    B = lambda *a: W.lbox(M, m, *a)                                                  # noqa: E731
    t = W.rx_roof_t(M, m)
    post_end = m.L["post_end"]
    x0, x1 = g["end"] - 0.5, g["face"] - M.CASE_WALL - 0.5                           # the length of the slot proper (ends before the wall's own mouth)
    plan = (x1 - x0) * 2 * g["half"]
    cov = []
    for dz in (0.05, t / 2, t - 0.05):                                               # solid at three heights through the roof: nothing is cut away
        sl = case & B(x0, x1, -g["half"], g["half"] if M.RX_LATCH != "arm" else g["half"] - 0.02, g["top"] + dz, g["top"] + dz + 0.01)
        cov.append(sum(q.volume for q in sl.solids()) / 0.01 / plan if sl is not None else 0.0)
    gap_posts = post_end - (g["top"] + t)
    floor_left = g["floor"] - m.L["floor_bot"]
    play_v = M.RX_SLOT_H - M.RX_T
    play_side = M.RX_CLEAR_SIDE
    ok = t >= M.RX_ROOF_MIN - 1e-6 and gap_posts >= M.RX_ROOF_POST_AIR - 1e-6 and min(cov) > 0.97 and play_v <= 0.15 + 1e-9 and \
        floor_left >= 0.9 and play_side <= 0.15 + 1e-9
    rec("PASS" if ok else "FAIL", "receiver slot roof",
        "roof %.2f thick (>= %.1f: JLC3DP wall for a small area) from Z %+.2f to %+.2f, %.2f under the switch post ends (Z %+.2f, spec +-0.05); covers %.0f / %.0f / %.0f %% of the "
        "slot plan at bottom / middle / top; dongle play: %.2f vertical (<= 0.15), %.2f per side (the 0.30 crush ribs take up one side: net about 0 on the rib side, "
        "<= 0.30 total; 0.10 per side is below what any bureau holds, 3d); floor left under the slot %.2f (>= 0.9); sweep: see 'dongle eject path'"
        % (t, M.RX_ROOF_MIN, g["top"], g["top"] + t, gap_posts, post_end, 100 * cov[0], 100 * cov[1], 100 * cov[2], play_v, play_side, floor_left))


def pocket(M, m, by, inst, rec, cad_dir):
    roof(M, m, m.case, rec)
    if M.RX_LATCH != "arm":
        return pocket_pp(M, m, by, inst, rec, cad_dir)
    g = W.rx_geom(M, m)
    case, rx = m.case, by["receiver"]
    zone = W.latch_zone(M, m)
    B = lambda *a: W.lbox(M, m, *a)                                                  # noqa: E731  (box in the pocket's local frame)
    near = case & B(g["end"] - 3, g["face"] + 2, -14, 14, m.L["floor_bot"] - 2, m.L["wall_top"] + 1)
    arm = near & zone
    ribs = B(g["end"], g["face"], g["yc"] - g["half"] - 0.02, g["yc"] - g["half"] + M.RX_RIB + 0.01, g["floor"] + 0.01, g["top"])
    rest = near - zone - ribs
    rb = rx.bounding_box()
    sizes = (rb.size.Y, rb.size.X, rb.size.Z)                                       # along the slot (CAD Y), across (CAD X), height
    fit = ((M.RX_SLOT_W - M.RX_W) / 2, M.RX_SLOT_H - M.RX_T, M.RX_SLOT_DEPTH - M.RX_L)
    walls = vol(rx, case - ribs - zone)
    ribv = vol(rx, case)
    ok = abs(sizes[0] - M.RX_L) < 1e-3 and abs(rb.max.Y - g["Y"]) < 1e-3 and abs(sizes[1] - M.RX_W) < 1e-3 and zero(walls) and min(fit) >= 0.09 and ribv < 3.0
    rec("PASS" if ok else "FAIL", "receiver pocket",
        "receiver %.2f x %.2f x %.2f seated in the BACK wall (centre x %.1f): tail flush with the wall, %.2f per side / %.2f above / %.2f at the plug; no contact with "
        "walls or end stop (%.3f mm3), crush ribs press %.3f mm3; slot opening %.1f x %.1f, %.1f deep"
        % (sizes[0], M.RX_W, M.RX_T, g["X"], fit[0], fit[1], fit[2], walls, ribv, M.RX_SLOT_W, M.RX_SLOT_H, M.RX_SLOT_DEPTH))
    # insert / pull out: step the receiver along the slot (CAD +Y = out) with the arm at rest and bent out of the way (local +y = CAD -X)
    need = M.RX_W / 2 - (g["half"] - M.RX_LATCH_BUMP)
    bent = arm.moved(Location((-(need + 0.05), 0, 0)))
    steps = [i * 0.25 for i in range(1, 17)] + [6.0, 12.0, 20.0, 28.0, 36.0, 44.0]
    rest_hit = max(vol(rx.moved(Location((0, d, 0))), arm) for d in steps)
    seated = vol(rx, arm)
    bent_hit = max(vol(rx.moved(Location((0, d, 0))), bent) for d in [0.0] + steps)
    fixed_hit = max(vol(rx.moved(Location((0, d, 0))), rest) for d in [0.0] + steps)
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
    low = B(g["end"] - M.RX_SLOT_WALL, g["face"] - M.CASE_WALL, -g["outer"], g["outer"], g["floor"], g["top"] + 0.05)
    above = [(vol(low, s), n) for n, grp, s, c, r, p in inst if grp in ("part", "switch", "standoff", "pcb", "radio", "batt_conn", "cell", "usb", "power_sw")]
    v = max(above)
    rec("PASS" if zero(v[0]) else "FAIL", "receiver pocket clear of the board",
        "slot walls up to Z %+.1f: no switch post, part, standoff, USB-C, power switch or cell inside the pocket's box (worst %.3f mm3 %s)" % (g["top"], v[0], v[1]))
    # position on the back wall: the search of rx_search.py at the chosen centre
    import rx_search
    res = rx_search.evaluate(m, g["X"], rx_search.obstacles(m), rx_search.wall_features(m))
    rec("PASS" if res[0][0] >= 0 else "FAIL", "receiver pocket position",
        "centre x %.1f on the back wall: nearest obstacles %s; the free stretch it sits in is %s (table: `python cad/src/rx_search.py`; wanted %.1f mm to "
        "standoffs / parts / ribs, %.1f mm of wall between the mouth and the USB-C relief / button dish)"
        % (g["X"], ", ".join("%s %.1f" % (n, c + (rx_search.WALL if "relief" in n or "dish" in n or "boss" in n else rx_search.CLEAR)) for c, n in res[:3]),
           "%.1f .. %.1f" % rx_search.stretch(m, g["X"]), rx_search.CLEAR, rx_search.WALL))
    files = sorted(glob.glob(os.path.join(os.environ.get("RX_STEP_DIR", os.path.join(M.HERE, M.RECEIVER_DIR)), "receiver-shell-*.step")))
    if not files:
        rec("INFO", "receiver shell STEP", "cad/receiver/ is not in this tree (branch wireless-receiver): envelope model used")
        return
    halves = W.shell_in_pocket(M, m, [import_step(f) for f in files])
    boxes = [h.bounding_box() for h in halves]
    end = max(b.max.Y for b in boxes)
    dev = max(abs(end - g["Y"]), abs(min(b.min.Z for b in boxes) - g["z0"]), abs(max(b.max.Z for b in boxes) - g["z0"] - M.RX_T),
              abs(max(b.max.X for b in boxes) - min(b.min.X for b in boxes) - M.RX_W))
    hw = sum(vol(h, case - ribs - zone) for h in halves)
    hl = sum(vol(h, arm) for h in halves)
    rec("PASS" if dev < 0.02 and zero(hw) and zero(hl) else "FAIL", "receiver shell STEP",
        "%d real shell halves seated: envelope error %.3f mm, overlap with pocket %.3f mm3, with the latch at rest %.3f mm3"
        % (len(files), dev, hw, hl))
    # the same dongle turned 180 deg about its length axis (USB-C is reversible; the shell's outer shape is mirror-symmetric): seated, latch, and the whole path
    halves_f = [W.shell_in_pocket(M, m, [import_step(f) for f in files], d, flip=True) for d in [0.0] + steps]
    seated_hw = sum(vol(h, case - ribs - zone) for h in halves_f[0])
    seated_hl = sum(vol(h, arm) for h in halves_f[0])
    rest_f = max(sum(vol(h, arm) for h in hs) for hs in halves_f[1:])
    bent_f = max(sum(vol(h, bent) for h in hs) for hs in halves_f)
    fixed_f = max(sum(vol(h, rest) for h in hs) for hs in halves_f)
    rec("PASS" if zero(seated_hw) and zero(seated_hl) and rest_f > 0.02 and zero(bent_f) and zero(fixed_f) else "FAIL", "receiver shell flipped (either way up)",
        "the real shell halves turned 180 deg about the length axis: seated overlap with pocket %.3f mm3 and with the latch arm at rest %.3f mm3 (the other side's dimple takes "
        "the bump); pulling needs the arm out (peak overlap %.3f mm3 if it did not move), then free over %d positions (arm bent %.3f mm3, roof / walls / floor / ribs %.3f mm3)"
        % (seated_hw, seated_hl, rest_f, len(halves_f), bent_f, fixed_f))


    dongle_path(M, m, case, rest, rec)
    dongle_path(M, m, case, rest, rec, flip=True)


def dongle_path(M, m, case, rest, rec, flip=False):
    """the real dongle (shell halves + PCB with every part) pulled out along the pocket axis from seated to EJECT_MAX, 1 mm steps: it must touch nothing of
    the case round the pocket (the latch arm is bent aside as in 'receiver latch clicks and releases', the crush ribs are the printed fit)"""
    pieces = getattr(m, "dongle_local", None)
    if not pieces:
        rec("INFO", "dongle eject path", "no real dongle model (cad/receiver or pcb/receiver missing): envelope only")
        return
    top = M.RX_L + 7.5
    worst, hit_at, clear = 0.0, None, 1e9
    rb = rest.bounding_box()
    # booleans are done solid by solid (a compound of touching solids, like the plug, gives wrong results); the PCB and its parts sit inside the
    # shell halves, so the halves, the PCB and the plug (the only piece outside the shell) stand for the whole dongle
    for k in range(0, int(top) + 1):
        for n, s, c in W.dongle_in_pocket(M, m, pieces, float(k), flip):
            if not (n.startswith(("shell", "PCB")) or n.startswith("plug") and k % 2 == 0):
                continue
            for so in s.solids():
                b = so.bounding_box()
                if b.max.X < rb.min.X or b.min.X > rb.max.X or b.max.Y < rb.min.Y or b.min.Y > rb.max.Y or b.max.Z < rb.min.Z or b.min.Z > rb.max.Z:
                    continue
                v = vol(so, rest)
                if v != v:
                    worst, hit_at = v, (k, n)
                    continue
                if v > worst and worst == worst:
                    worst, hit_at = v, (k, n)
                if k in (0, 12, 24, 36) and n.startswith(("shell", "PCB")):
                    clear = min(clear, so.distance_to(rest))
    rec("PASS" if zero(worst) else "FAIL", "dongle eject path (real parts%s)" % (", FLIPPED 180 deg" if flip else ""),
        "%d pieces (2 shell halves, PCB, plug, BC840M, LDO, ESD, LED, button, passives) pulled out 0 to %.1f mm in 1 mm steps (the whole shell %.1f mm past the "
        "wall face and %.1f mm more): worst overlap with the walls / floor / roof round the pocket %.4f mm3%s; nearest approach %.2f mm (the slot fit is %.2f per side)"
        % (len(pieces), top, M.RX_L, top - M.RX_L, worst, "" if hit_at is None else " (at %s mm, %s)" % hit_at, clear, M.RX_CLEAR_SIDE))


def cell(M, m, by, inst, rec):
    g = W.batt_geom(M, m)
    c, case = by["cell"], m.case
    swollen = W.cell_shape(M, m, swollen=True)
    cb = c.bounding_box()
    cx, cy = cb.center().X, cb.center().Y
    others = [(swollen.distance_to(s), n) for n, grp, s, co, r, p in inst
              if n not in ("cell", "case") and abs(s.center().X - cx) < 80 and abs(s.center().Y - cy) < 70 and not n.startswith(("cap", "stem", "plate"))]
    d, who = min(others)
    lift = (g["zs"] - g["z1"]) + M.BATT_LIP_GAP + 0.6
    held_up = vol(c.moved(Location((0, 0, lift))), case)
    held = [vol(c.moved(Location((dx, dy, 0))), case) for dx, dy in ((1, 0), (-1, 0), (0, 1), (0, -1))]
    swell_hit = vol(swollen, case)
    free_lip = W.kbox(m, g["x0"], g["x0"] + M.BATT_LIP + 0.5, g["y0"], g["y1"], g["zs"] + 0.001, g["zs"] + M.BATT_LIP_GAP - 0.001)
    ok = zero(vol(c, case)) and zero(swell_hit) and d >= (1.0 if M.DONGLE8 else 0.4) and (held_up > EPS or not M.BATT_LIPS) and min(held) > EPS
    rec("PASS" if ok else "FAIL", "cell bay fits and holds",
        "%s %.0f x %.0f x %.1f (protection board at the lead end) %s, %.1f / %.1f play per side (across / along); ribs stop it in "
        "all four directions, %s; swollen by %.0f %% (%.2f thick) the cell touches nothing of the case (%.3f mm3) "
        "and is %.2f mm from the nearest part / post / standoff (%s)"
        % ("YDL 403450" if M.DONGLE8 else "304050-size cell", cb.size.Y, cb.size.X, cb.size.Z,
           "on the floor" if not M.BATT_POCKET else "in the %.1f floor pocket" % M.BATT_POCKET, M.BATT_FIT_X, M.BATT_FIT_Y, ("two lips %.1f above the cell" % M.BATT_LIP_GAP) if M.BATT_LIPS else ("held by %.2f mm double-sided tape, no lips; nothing over the cell" % M.BATT_TAPE), M.BATT_SWELL * 100, M.BATT_T * (1 + M.BATT_SWELL),
           swell_hit, d, who))
    pcb_bot, post_end = m.L["pcb_bot"], -3.7
    post = max((s.bounding_box().min.Z for n, grp, s, co, r, p in inst if grp == "switch"), default=post_end)
    zpost = min(min(s.bounding_box().min.Z for n, grp, s, co, r, p in inst if grp == "switch"), m.L["post_end"])     # seated as drawn, whatever the lift
    if M.BATT_LIPS:
        rec("PASS" if g["zs"] + M.CELL_POST_AIR <= zpost + 1e-6 else "FAIL", "cell swell margin",
            "cavity %.1f (floor to PCB underside); cell %.1f -> %.2f swollen (+%.2f); margin to the PCB underside %.2f, to the lowest switch post end "
            "(Z %+.2f, %.2f above the floor = the standoff-height limit) %.2f; lip underside %.2f over the swollen top, lip top Z %+.2f"
            % (pcb_bot - g["z0"], M.BATT_T, M.BATT_T * (1 + M.BATT_SWELL), M.BATT_T * M.BATT_SWELL, pcb_bot - g["zs"], zpost,
               zpost - g["z0"], zpost - g["zs"], M.BATT_LIP_GAP, g["zs"] + M.BATT_LIP_GAP + M.BATT_LIP_T)
            + ("" if M.BATT_LIPS else "; NO lips in this case (ignore those two)"))
    else:
        need = M.CELL_POST_AIR
        rec("PASS" if g["zs"] + need <= zpost + 1e-6 else "FAIL", "cell swell margin",
            "cell %.1f, %.2f swollen, on %.2f tape in a %.1f floor recess: %.2f to the lowest switch post end (Z %+.2f), want >= %.1f (%.2f with the standoff "
            "%.2f short); to the PCB underside %.2f.  Thickest cell for this bay: %.2f nominal"
            % (M.BATT_T, M.BATT_T * (1 + M.BATT_SWELL), M.BATT_TAPE, M.BATT_POCKET, zpost - g["zs"], zpost, need, zpost - g["zs"] - M.STANDOFF_L_TOL,
               M.STANDOFF_L_TOL, pcb_bot - g["zs"], (zpost - g["z0"] - need) / (1 + M.BATT_SWELL)))
    # in and out: tilted with the east edge up, west edge under the lips, laid down; removal is the same path backwards
    zone = case & W.kbox(m, g["ox0"] - 3, g["ox1"] + 3, g["oy0"] - 3, g["oy1"] + 3, m.L["floor_bot"] - 1, g["zs"] + 6)
    poses = W.install_poses(M, m) if M.BATT_LIPS else [(0.0, 0.0)]           # no lips: laid straight in from above
    worst = [(vol(W.cell_pose(M, m, c, ang, dx), zone), ang) for ang, dx in poses]
    bad = [w for w in worst if not zero(w[0])]
    if M.BATT_LIPS:
        rec("PASS" if not bad else "FAIL", "cell goes in and out",
            "tilted %.0f deg (east edge up) with the west edge %.1f under a lip, then laid down in %d steps: the cell touches nothing of the bay (worst "
            "%.3f mm3%s); out = the same backwards; the west rib is open in the middle to push it out"
            % (W.install_poses(M, m)[0][0], M.BATT_LIP - M.BATT_FIT_X + W.install_poses(M, m)[0][1], len(worst), max(w[0] for w in worst),
               "" if not bad else ", HITS at %s deg" % [w[1] for w in bad]))
    else:
        rec("PASS" if not bad else "FAIL", "cell goes in and out",
            "no lips: laid straight in from above onto the tape (%.3f mm3); a %.0f wide cell (303450) also fits, %.1f of side play taken by the tape"
            % (max(w[0] for w in worst), M.BATT_W_ALT, M.BATT_W - M.BATT_W_ALT + 2 * M.BATT_FIT_X))
    w = W.wire_shape(M, m)
    hit = [(vol(w, s), n) for n, grp, s, co, r, p in inst if n not in ("cell", "J700") and s.bounding_box().min.Z < w.bounding_box().max.Z]
    bad = [h for h in hit if not zero(h[0])]
    length = W.lead_length(M, m)
    slack = M.BATT_LEAD_L - length
    rin = M.BATT_BEND_R - M.BATT_WIRE_D / 4
    dia = M.BATT_WIRE_D / 2
    rec("PASS" if not bad and slack >= 4.0 and rin >= M.BATT_BEND_MIN * dia - 1e-9 else "FAIL", "cell lead route",
        "cell end to the plug's back %.1f mm of the %.0f mm lead: slack %.1f mm (>= 4, goes into a looser curve); smallest bend radius %.1f on the "
        "centre line, %.1f on the inner lead = %.2f x the %.1f lead diameter (>= %.0f); %d clip pair, %.1f dia pair on the floor, exit gap %.0f: %s"
        % (length, M.BATT_LEAD_L, slack, M.BATT_BEND_R, rin, rin / dia, dia, M.BATT_BEND_MIN, len(W.wire_clips(M, m)) // 4, M.BATT_WIRE_D,
           M.BATT_EXIT_W, "clear" if not bad else "BLOCKED by %s" % bad[:4]))
    near = min((w.distance_to(s), n) for n, grp, s, co, r, p in inst if grp in ("standoff", "screw_bottom") )
    rec("PASS" if near[0] >= 0.5 else "FAIL", "cell lead clear of standoffs", "%.2f mm from the lead to the nearest standoff or screw head (%s, >= 0.5)"
        % near)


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


def pocket_pp(M, m, by, inst, rec, cad_dir):
    """push-push variant (RX_LATCH = pushpush): seat, position, then the mechanism in its three states"""
    import pp
    import rx_search
    from build123d import import_step
    g = W.rx_geom(M, m)
    B = lambda *a: W.lbox(M, m, *a)                                                  # noqa: E731
    case, rx, car, spr, pin = m.case, by["receiver"], by["pp carrier"], by["pp spring"], by["pp pin"]
    q = pp.geom(M, m)
    G = M.PP_GROOVE
    ribs = B(g["end"], g["face"], g["yc"] - g["half"] - 0.02, g["yc"] - g["half"] + M.RX_RIB + 0.01, g["floor"] + 0.01, g["top"])
    walls = vol(rx, case - ribs)
    rb = rx.bounding_box()
    ok = abs(rb.max.Y - g["Y"]) < 1e-3 and zero(walls)
    rec("PASS" if ok else "FAIL", "receiver pocket (push-push)",
        "receiver seated flush in the back wall (centre x %.1f), no contact with walls or end stop (%.3f mm3); slot %.1f x %.1f x %.2f deep (click-arm slot 37.65: +%.2f for carrier and spring)"
        % (g["X"], walls, M.RX_SLOT_W, M.RX_SLOT_H, M.RX_SLOT_DEPTH, M.RX_SLOT_DEPTH - 37.65))
    res = rx_search.evaluate(m, g["X"], rx_search.obstacles(m), rx_search.wall_features(m))
    rec("PASS" if res[0][0] >= 0 else "FAIL", "receiver pocket position (push-push)",
        "centre x %.1f, footprint %.1f deep: nearest obstacles %s; free stretch %.1f .. %.1f"
        % (g["X"], M.RX_SLOT_DEPTH + M.RX_SLOT_WALL, ", ".join("%s %.1f" % (n, c + rx_search.CLEAR) for c, n in res[:3]), *rx_search.stretch(m, g["X"])))
    # ---- mechanism ----
    S = pp.spring_numbers(M)
    Sp = M.PP_SPRING
    states = [("ejected", M.PP_PROUD, "E"), ("pushed in (first push)", -M.PP_PUSH, "A"), ("latched", 0.0, "L"), ("pushed in (second push)", -M.PP_PUSH, "B")]
    fr = lambda d: Location((0, d, 0))                                               # noqa: E731  (local +x = CAD +Y)
    allgood = True
    wire_i = 3.14159265 * (M.PP_PIN_D ** 4) / 64
    for name, d, key in states:
        zoff = q["pts"][key][1]
        car_d = car.moved(fr(d))
        rx_d = rx.moved(fr(d))
        sp_d = W.rx_place(M, m, pp.spring_shape(M, m, d))
        pin_d = W.rx_place(M, m, pp.pin_shape(M, m, zoff, key))
        hits = dict(carrier_case=vol(car_d, case), carrier_pin=vol(car_d, pin_d), pin_case=vol(pin_d, case),
                    spring_case=vol(sp_d, case), spring_carrier=vol(sp_d, car_d), dongle_carrier=vol(rx_d, car_d), dongle_pin=vol(rx_d, pin_d))
        c, zc = q["pts"][key]
        length = d + (M.PP_U_WALL - M.PP_CARRIER_L)
        comp = Sp["free"] - length
        force = S["k"] * comp
        tau = 8 * force * S["dm"] / (3.14159265 * Sp["wire"] ** 3) * S["kw"]
        to_solid = length - S["solid"]
        good = all(zero(v) for k, v in hits.items() if k != "pin_case") and to_solid >= 1.0 and length < Sp["free"]
        allgood = allgood and good
        rec("PASS" if good else "FAIL", "push-push state: " + name,
            "carrier %+.1f from latched, dongle tail %+.1f at the wall face; spring %.1f long (free %.0f, solid %.2f, %.2f above solid), compressed %.1f, %.2f N, shear %.0f MPa = %.0f %% of 2000; "
            "follower tip at groove point %s (height %+.1f); overlaps mm3: carrier/case %.3f carrier/pin %.3f spring/case %.3f spring/carrier %.3f dongle/carrier %.3f dongle/pin %.3f"
            % (d, d, length, Sp["free"], S["solid"], to_solid, comp, force, tau, 100 * tau / 2000, key, zc, hits["carrier_case"], hits["carrier_pin"],
               hits["spring_case"], hits["spring_carrier"], hits["dongle_carrier"], hits["dongle_pin"]))
    # ---- cam routing: simulate the pin tip (0.5 wire, engaged to the floor - 0.05) against the real carrier solid: the right leg is free, the wrong leg is a wall ----
    P = pp.geom_pts(M)
    yf = q["y_face"]

    def probe(c, z, depth):
        x = q["x_n"] - c
        zz = q["zm"] + z
        tip = pp.rod((x, yf - depth, zz), (x, yf + 0.5, zz), M.PP_PIN_D / 2)
        return vol(W.rx_place(M, m, tip), car)

    def at(a, b, r):
        (c0, z0), (c1, z1) = P[a], P[b]
        n = ((c1 - c0) ** 2 + (z1 - z0) ** 2) ** 0.5
        return c0 + (c1 - c0) * r / n, z0 + (z1 - z0) * r / n, r / n

    route_rows, route_ok = [], True
    G_ = M.PP_GROOVE
    for jn, wrong, right in (("E", ("E", "B"), ("E", "A")), ("L", ("L", "A"), ("L", "B"))):         # the wrong leg is entered backwards: probe on it 1.7 / 1.0 from the junction
        r = 1.7 if jn == "E" else 1.0
        for lab, (u, v), want_free in (("wrong", wrong, False), ("right", right, True)):
            a, b = (v, u) if (v, u) in (("B", "E"), ("A", "L")) else (u, v)
            n_ = ((P[b][0] - P[a][0]) ** 2 + (P[b][1] - P[a][1]) ** 2) ** 0.5
            rr = r if a == u else n_ - r
            c, z, t = at(a, b, rr)
            d_floor = pp.leg_depth(M, a, b, t)
            hit = probe(c, z, G_["shallow"] - 0.05)
            free = zero(hit)
            route_ok = route_ok and (free == want_free)
            route_rows.append("%s: %s leg %s%s floor %.2f, pin tip %.2f -> %s" % (jn, lab, u, v, d_floor, G_["shallow"] - 0.05, "free" if free else "WALL %.3f mm3" % hit))
    for jn, u, v in (("A", "A", "E"), ("B", "B", "L")):                                               # a pocket: the push leg entered backwards (floor 0.8, tip at 1.1)
        a, b = (v, u)
        n_ = ((P[b][0] - P[a][0]) ** 2 + (P[b][1] - P[a][1]) ** 2) ** 0.5
        c, z, t = at(a, b, n_ - 0.9)
        hit = probe(c, z, G_["deep"] - 0.1)
        route_ok = route_ok and not zero(hit)
        route_rows.append("%s: backwards leg %s%s floor %.2f, pin tip %.2f -> %s" % (jn, u, v, pp.leg_depth(M, a, b, t), G_["deep"] - 0.1, "free" if zero(hit) else "WALL"))
    ramp_free = True
    for a, b in (("A", "L"), ("B", "E")):                                                             # release legs: the tip rides the floor all along
        for i in range(0, 21):
            c, z, t = at(a, b, i / 20 * ((P[b][0] - P[a][0]) ** 2 + (P[b][1] - P[a][1]) ** 2) ** 0.5)
            nn = ((P[b][0] - P[a][0]) ** 2 + (P[b][1] - P[a][1]) ** 2) ** 0.5
            slope = (G_["deep"] - G_["top"]) / (nn - G_["plateau"]) if t < 1 - G_["plateau"] / nn else 0.0      # the wire's flat end rides up the ramp on its leading edge
            ramp_free = ramp_free and zero(probe(c, z, pp.leg_depth(M, a, b, min(t, 1.0)) - 0.05 - M.PP_PIN_D / 2 * slope))
    for a, b in (("E", "A"), ("L", "B")):
        for i in range(0, 21):
            c, z, t = at(a, b, i / 20 * ((P[b][0] - P[a][0]) ** 2 + (P[b][1] - P[a][1]) ** 2) ** 0.5)
            ramp_free = ramp_free and zero(probe(c, z, G_["shallow"] - 0.05))
    rec("PASS" if route_ok and ramp_free else "FAIL", "push-push cam routing (one-way steps)",
        "pin simulated against the carrier solid; wrong exits are walls, right exits free: %s; every leg is free along its length for a tip that rides the floor: %s"
        % ("; ".join(route_rows), ramp_free))
    # ---- snap arm: free to bend by PP_ARM_BEND in every state (envelope check), bump / notch numbers, wide-zone walls ----
    bend_ok = True
    worst_arm = 0.0
    for name, d, key in states[:3]:
        a_bent = pp.arm_bent(M, m)
        a_bent = W.rx_place(M, m, a_bent).moved(fr(d))
        v = vol(a_bent, case)
        worst_arm = max(worst_arm, v)
        bend_ok = bend_ok and zero(v)
    E_ = 1300.0                                                       # N/mm2, printed PETG along the layers (conservative)
    t_, H_, L_ = M.PP_ARM_T, M.PP_ARM_H, M.PP_CARRIER_L - 1.6 + M.RX_NOTCH_AT       # free length: web 1.6 at the rear to the bump
    k_arm = 3 * E_ * (H_ * t_ ** 3 / 12) / L_ ** 3
    F_lat = k_arm * M.PP_ARM_BEND
    eps = 1.5 * t_ * M.PP_ARM_BEND / L_ ** 2
    import math as _m
    mu = 0.3
    ang_in = _m.atan(M.PP_BUMP["h"] / ((M.PP_BUMP["base"] - M.PP_BUMP["tip"]) / 2))
    ang_out = _m.atan(M.RX_NOTCH_D / ((M.RX_NOTCH_OPEN - M.RX_NOTCH_FLOOR) / 2))
    f_ins = F_lat * (_m.tan(ang_in) + mu) / (1 - mu * _m.tan(ang_in))
    f_pull = F_lat * (_m.tan(ang_out) + mu) / (1 - mu * _m.tan(ang_out))
    arm_gap = M.PP_WIDE_NEG - (M.PP_CARRIER_W / 2 + M.PP_ARM_SLIT + t_ + M.PP_ARM_BEND)
    rec("PASS" if bend_ok and eps < 0.02 and F_lat < 3.0 and 2.0 < f_pull < 6.0 else "FAIL", "push-push snap arm (dongle notch)",
        "arm %.1f thick x %.1f high x %.1f free; bump %.1f tall rides %.1f sideways (clears the shell wall by 0.1); bent envelope vs case at ejected / latched / pushed %.3f mm3; "
        "gap behind the bent arm %.2f; stiffness %.2f N/mm (E %.0f), strain %.1f %% (PETG limit about 3), side force %.1f N; push-in force over the bump (%.0f deg flank, mu %.1f) %.1f N, "
        "pull-out (%.0f deg notch flank) %.1f N; notch %.2f deep x %.1f wide on both side walls (wall left %.2f), dongle outer unchanged 13.8 x 5.0"
        % (t_, H_, L_, M.PP_BUMP["h"], M.PP_ARM_BEND, worst_arm, arm_gap, k_arm, E_, 100 * eps, F_lat, _m.degrees(ang_in), mu, f_ins,
           _m.degrees(ang_out), f_pull, M.RX_NOTCH_D, M.RX_NOTCH_OPEN, (M.RX_W - 2 * 4.325) / 2 - M.RX_NOTCH_D))
    # follower elasticity: cantilever of PP_PIN_LEVER, tip deflection up to zA
    dz = max(abs(v[1]) for v in q["pts"].values())
    Fp = 3 * 200000 * wire_i * dz / M.PP_PIN_LEVER ** 3
    sig = Fp * M.PP_PIN_LEVER / (3.14159265 * M.PP_PIN_D ** 3 / 32)
    # pin always inside the groove: along every leg the groove centre line passes the pin (carrier moves in x, the wire bends in z); sampled
    P = q["pts"]
    worst = 0.0
    for _, a, b in pp.legs(P):
        for i in range(21):
            t = i / 20
            cc, zz = a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t
            # distance of that point to the nearest leg centre line = 0 by construction; what matters is it is inside the carrier and the groove depth holds the pin
            worst = max(worst, abs(zz) + G["w"] / 2 + 0.0)
    inside = q["pts"]["E"][0] + G["w"] / 2 <= M.PP_CARRIER_L - 1.0 and q["pts"]["A"][0] - G["w"] / 2 >= 1.0 and worst <= M.PP_CARRIER_H / 2 - 0.5 + 1e-9
    play = (G["w"] - M.PP_PIN_D) / 2
    # pin tip vs groove bottom: tip is 0.25 above the bottom, the wire lies 0.2 off the carrier face (channel in the wall)
    rec("PASS" if inside and play >= 0.075 and sig < 1000 else "FAIL", "push-push pin stays in the groove",
        "groove %.1f wide, floor %.1f deep on the push legs / %.1f in the end pockets A, B / release legs ramp %.1f up to %.1f, flat for the last %.1f, caps %.1f (one-way: every junction is a 0.4 wall), follower wire %.1f: %.3f mm play per side; groove spans c %.2f .. %.2f of the %.0f mm carrier and z +-%.2f of +-%.2f (%.2f of material above); "
        "tip travels %.1f in z: wire lever %.0f mm, %.2f N and %.0f MPa at the tip (elastic limit of music wire about 1100); the tip rides the shallow floor at E and L and drops 0.4 into the pockets at A and B; wire y-flex 0.3 over a 20 mm lever = %.2f N"
        % (G["w"], G["shallow"], G["deep"], G["deep"], G["top"], G["plateau"], G["shallow"], M.PP_PIN_D, play, q["pts"]["A"][0] - G["w"] / 2, q["pts"]["E"][0] + G["w"] / 2, M.PP_CARRIER_L, worst, M.PP_CARRIER_H / 2,
           M.PP_CARRIER_H / 2 - worst, 2 * dz, M.PP_PIN_LEVER, Fp, sig, 3 * 200000 * wire_i * 0.3 / M.PP_PIN_LEVER ** 3))
    # island between grooves (non-adjacent legs): wall >= 0.5
    import math

    def pd(p, a, b):
        t = max(0, min(1, ((p[0] - a[0]) * (b[0] - a[0]) + (p[1] - a[1]) * (b[1] - a[1])) / ((b[0] - a[0]) ** 2 + (b[1] - a[1]) ** 2)))
        return math.hypot(p[0] - a[0] - t * (b[0] - a[0]), p[1] - a[1] - t * (b[1] - a[1]))

    def sd(s1, s2):
        return min(min(pd(p, *s2) for p in s1), min(pd(p, *s1) for p in s2))
    isl = min(sd((P["E"], P["A"]), (P["L"], P["B"])), sd((P["A"], P["L"]), (P["B"], P["E"]))) - G["w"]
    bars = (M.PP_CARRIER_H - M.PP_WINDOW[1]) / 2
    prong = (M.PP_CARRIER_W - M.PP_WINDOW[0]) / 2
    ch = M.PP_CARRIER_H / 2 - worst
    mf = min(isl, bars, prong, ch, M.PP_SPRING["od"] / 2 - M.PP_SPRING["wire"] - 0.05)
    rec("PASS" if mf >= 0.5 - 1e-9 else "FAIL", "push-push printable",
        "carrier printed on its side (cam face up), no supports: groove is open upward, the window and the seat boss are straight; smallest wall: island between grooves %.2f, "
        "window bars %.2f, prongs %.2f, material over the groove %.2f (all >= 0.5); the +y slot wall is %.1f thick (%.1f + %.1f ridge) with a 0.85 deep channel: %.2f left over the channel "
        "(UNDER the 1.2 rule: the channel is a local relief)"
        % (isl, bars, prong, ch, M.RX_SLOT_WALL + M.PP_WALL_EXTRA, M.RX_SLOT_WALL, M.PP_WALL_EXTRA, M.RX_SLOT_WALL + M.PP_WALL_EXTRA - 0.85))
    ej = M.PP_PROUD
    rec("PASS" if ej >= 5.0 else "FAIL", "push-push grip and travel",
        "ejected: tail %.1f proud of the wall face (grip), %.1f of the %.1f dongle still in the slot; carrier travel %.1f (%.1f push + %.1f eject); spring lengths %.1f / %.1f / %.1f (ejected / latched / pushed), "
        "rate %.2f N/mm; latched force on the notch %.2f N (3 g dongle = 0.03 N, a 10 g knock 0.3 N, rib friction about 0.5 N)"
        % (ej, M.RX_L - ej, M.RX_L, M.PP_PROUD + M.PP_PUSH, M.PP_PUSH, M.PP_PROUD, M.PP_U_WALL - M.PP_CARRIER_L + ej, M.PP_U_WALL - M.PP_CARRIER_L,
           M.PP_U_WALL - M.PP_CARRIER_L - M.PP_PUSH, S["k"], S["k"] * (Sp["free"] - (M.PP_U_WALL - M.PP_CARRIER_L))))
    files = sorted(glob.glob(os.path.join(os.environ.get("RX_STEP_DIR", os.path.join(M.HERE, M.RECEIVER_DIR)), "receiver-shell-*.step")))
    if files:
        halves = W.shell_in_pocket(M, m, [import_step(f) for f in files])
        hw = sum(vol(h, case - ribs) for h in halves)
        hc = sum(vol(h, car) for h in halves)
        rec("PASS" if zero(hw) and zero(hc) else "FAIL", "receiver shell STEP (push-push)",
            "%d real shell halves seated: overlap with the pocket %.3f mm3, with the carrier %.3f mm3 (the plug passes through the window)" % (len(files), hw, hc))
        worst_f = 0.0
        for d in (M.PP_PROUD, 0.0, -M.PP_PUSH):                 # ejected, latched, pushed in: the dongle moves with the carrier
            hf = W.shell_in_pocket(M, m, [import_step(f) for f in files], d, flip=True)
            cd = car.moved(Location((0, d, 0)))
            worst_f = max(worst_f, sum(vol(h, case - ribs) for h in hf), sum(vol(h, cd) for h in hf))
        rec("PASS" if zero(worst_f) else "FAIL", "receiver shell flipped (push-push)",
            "the real shell halves turned 180 deg about the length axis (the plug sits 0.36 off the mid-plane the other way; the window is 3.4 tall, centred on it): worst overlap "
            "with the pocket and the carrier at the three carrier positions %.3f mm3" % worst_f)
