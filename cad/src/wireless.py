"""Wireless (rev C) additions to the case: latching power switch with a recessed button, cell bay and wire route,
receiver pocket in the back wall, and the stand-ins of the rev C underside parts.  Parameters are in model.py
(the module passed in as M); everything here is geometry in the CAD frame (Z 0 = PCB top, Y towards the back)."""
import math

from build123d import (Align, Axis, Box, Cylinder, Face, GeomType, Location, Plane, Rectangle, RectangleRounded, Sphere, Vector, Wire, Edge,
                       extrude, fillet, Solid)

REV_C_REFS = ("SW700", "J700", "U800")          # modelled by the stand-ins below, not by a courtyard box


def box(x0, x1, y0, y1, z0, z1):
    return Box(x1 - x0, y1 - y0, z1 - z0, align=(Align.MIN, Align.MIN, Align.MIN)).moved(Location((x0, y0, z0)))


def prism(pts, z0, z1):
    """vertical prism over the plan-view polygon pts"""
    v = [Vector(x, y, z0) for x, y in pts]
    w = Wire([Edge.make_line(v[i], v[(i + 1) % len(v)]) for i in range(len(v))])
    return extrude(Face(w), amount=z1 - z0, dir=(0, 0, 1))


def key_xy(m, q):
    """key-area mm (pcb/tools/placement.json) -> CAD (X, Y)"""
    ox, oy = m.data["case_outline"]["origin"]
    return m.xy(ox + q[0], oy + q[1])


def part_at(M, m, ref):
    """(CAD X, Y) of a rev C footprint (M.PCB_PENDING where the PCB side has moved it but not committed, else the board)"""
    if ref in M.PCB_PENDING:
        return key_xy(m, M.PCB_PENDING[ref])
    p = next((p for p in m.data["board"]["parts"] if p["ref"] == ref), None)
    return m.xy(p["x"], p["y"]) if p else key_xy(m, m.data["placement_wireless"][ref][:2])


# ---------------------------------------------------------------- power switch
def switch_geom(M, m):
    """numbers of the switch, its button and the bore.  yf = outer face of the back wall; t_* are depths behind it"""
    X, Y = key_xy(m, M.PWR_SW_AT)
    zc = m.L["pcb_bot"] - M.PWR_SW_AXIS                             # plunger axis
    bw, bd, bh = M.PWR_SW_BODY
    yf = m.case_box[3]
    front = Y + bd / 2                                              # body face towards the back wall
    tip = front + M.PWR_SW_GUIDE[1] + M.PWR_SW_PLUNGER[1]           # released plunger tip
    t_tip = yf - tip
    recess = M.PWR_CAP_RECESS if M.PWR_CAP_RECESS is not None else t_tip - M.PWR_CAP_FACE_T
    t_stop = M.CASE_WALL                                            # the wall's inner face: the key block stops against it
    t_key = t_stop + M.PWR_FLANGE_GAP                               # front of the key block, released
    t_rear = t_tip + M.PWR_CAP_SOCKET                               # rear of the cap = socket mouth, released
    t_cheek = t_rear + M.PWR_SW_FULL + 2 * M.PWR_SW_TOL + M.PWR_CHEEK_CLEAR        # stroke + tol, plunger - tol
    return dict(X=X, Y=Y, zc=zc, yf=yf, front=front, tip=tip, guide_end=front + M.PWR_SW_GUIDE[1], t_tip=t_tip, recess=recess, dish_d=t_stop, t_body=yf - front,
                t_guide=yf - front - M.PWR_SW_GUIDE[1], t_stop=t_stop, t_key=t_key, t_rear=t_rear, t_cheek=t_cheek, half=M.PWR_DISH[0] / 2)


def back(g, x, z, t0, t1, r):
    """cylinder along the button axis from depth t0 to t1 behind the wall face"""
    return extrude(Face(Wire([Edge.make_circle(r, Plane(origin=(x, g["yf"] - t0, z), x_dir=(1, 0, 0), z_dir=(0, -1, 0)))])),
                   amount=t1 - t0, dir=(0, -1, 0))


def key_block(M, g, t0, t1, grow=0.0):
    """the cap's key block (rectangle PWR_KEY_W wide, PWR_KEY_UP above and PWR_KEY_DOWN below the axis) from depth t0 to t1"""
    return box(g["X"] - M.PWR_KEY_W / 2 - grow, g["X"] + M.PWR_KEY_W / 2 + grow, g["yf"] - t1, g["yf"] - t0,
               g["zc"] - M.PWR_KEY_DOWN - grow, g["zc"] + M.PWR_KEY_UP + grow)


def switch_shapes(M, m):
    """(fixed body, moving keystake = the 3.6 x 3.0 stem + the 2.0 x 2.0 tip), released"""
    g = switch_geom(M, m)
    L = m.L
    bw, bd, bh = M.PWR_SW_BODY
    body = box(g["X"] - bw / 2, g["X"] + bw / 2, g["front"] - bd, g["front"], L["pcb_bot"] - bh, L["pcb_bot"])
    gw, gl, gh = M.PWR_SW_GUIDE
    stem = box(g["X"] - gw / 2, g["X"] + gw / 2, g["front"], g["front"] + gl, g["zc"] - gh / 2, g["zc"] + gh / 2)
    pw, pl, ph = M.PWR_SW_PLUNGER
    plunger = box(g["X"] - pw / 2, g["X"] + pw / 2, g["guide_end"], g["tip"], g["zc"] - ph / 2, g["zc"] + ph / 2)
    return body, stem + plunger


def button_cap(M, m, fit=None):
    """fit: socket clearance per side (default M.PWR_CAP_SOCKET_FIT); build.py also writes +0.1 / +0.2 mm variants.
    Released position: round button through the wall bore, key block behind the wall, square socket over the whole plunger tip"""
    g = switch_geom(M, m)
    cap = back(g, g["X"], g["zc"], g["recess"], g["t_key"] + 0.2, M.PWR_CAP_D / 2)
    cap = fillet(cap.edges().filter_by(GeomType.CIRCLE).sort_by(Axis.Y)[-1], 0.5)
    blk = key_block(M, g, g["t_key"], g["t_rear"])
    cap += fillet(blk.edges().filter_by(Axis.Y), 0.6)
    pw, _, ph = M.PWR_SW_PLUNGER
    c = M.PWR_CAP_SOCKET_FIT if fit is None else fit
    cap -= box(g["X"] - pw / 2 - c, g["X"] + pw / 2 + c, g["yf"] - g["t_rear"] - 0.01, g["tip"], g["zc"] - ph / 2 - c, g["zc"] + ph / 2 + c)
    le = M.PWR_CAP_SOCKET_LEAD
    if le > 0:                                                      # lead-in: a 45 degree funnel at the mouth
        mouth = Plane(origin=(g["X"], g["yf"] - g["t_rear"] - 0.001, g["zc"]), x_dir=(1, 0, 0), z_dir=(0, 1, 0))
        cap -= extrude(mouth * Rectangle(pw + 2 * c + 2 * le, ph + 2 * c + 2 * le), amount=le, taper=45)
    return cap


def probe_reach(M, m, r, dx=0.0, dz=0.0):
    """deepest tip (mm behind the wall plane) of a ball of radius r pressed from outside, centre dx / dz off the button axis, before it touches the case"""
    g = switch_geom(M, m)
    lo, hi = -2.0, 8.0
    for _ in range(13):
        mid = (lo + hi) / 2
        ball = Sphere(r).moved(Location((g["X"] + dx, g["yf"] + r - mid, g["zc"] + dz)))
        c = m.case & ball
        v = sum(q.volume for q in c.solids()) if c is not None else 0.0
        lo, hi = (mid, hi) if v < 1e-3 else (lo, mid)
    return lo


def dish(M, m):
    """the finger counterbore + bore: two straight round bores on the button axis (dia PWR_DISH[0] x PWR_CB_T deep, then dia PWR_BORE_D through the wall)"""
    g = switch_geom(M, m)
    cb = back(g, g["X"], g["zc"], -1.0, M.PWR_CB_T, M.PWR_DISH[0] / 2)
    bore = back(g, g["X"], g["zc"], -1.0, M.CASE_WALL + 0.06, M.PWR_BORE_D / 2)
    return cb + bore


def cheeks(M, m):
    """two cheeks behind the wall, one each side of the cap's key block, from the floor to just under the PCB: they keep a loose cap from turning
    and stiffen the wall round the bore.  Open on top and to the rear: the cap comes down between them on the switch"""
    g = switch_geom(M, m)
    inner = g["yf"] - M.CASE_WALL
    x0 = M.PWR_KEY_W / 2 + M.PWR_KEY_FIT
    out = None
    for s in (-1, 1):
        xa, xb = sorted((g["X"] + s * x0, g["X"] + s * (x0 + M.PWR_CHEEK_T)))
        c = box(xa, xb, g["yf"] - g["t_cheek"], inner + 0.05, m.L["floor_top"] - 0.05, M.PWR_BOSS_TOP)
        out = c if out is None else out + c
    return out


# ---------------------------------------------------------------- receiver pocket
# The pocket is in the BACK wall: mouth in the outer face (+Y), slot running inward (-Y) over the floor, under the PCB.  It is drawn in a
# local frame (x along the slot, 0 = the wall's outer face, negative = into the case; y across, 0 = the slot axis; z = CAD z) and turned into
# the CAD frame by rx_place(): rotate 90 deg about Z, then move to (RX_SLOT_X, back wall face).  Local +y (the latch side, the dongle's dimple
# side) is CAD -X, i.e. to the RIGHT of someone looking at the back wall from behind.
def rx_geom(M, m):
    L = m.L
    half = M.RX_SLOT_W / 2
    outer = half + M.RX_SLOT_WALL
    floor = L["floor_top"] - M.RX_SLOT_RECESS
    top = floor + M.RX_SLOT_H
    z0 = floor + ((M.RX_SLOT_H - M.RX_T) / 2 if M.DONGLE8 else 0.0)        # dongle's shell bottom when seated (default case: it rests on the floor)
    return dict(face=0.0, yc=0.0, half=half, outer=outer, floor=floor, top=top, end=-M.RX_SLOT_DEPTH, z0=z0,
                dimple_x=-M.RX_DIMPLE_FROM_TAIL, dimple_z=z0 + M.RX_DIMPLE_Z, X=M.RX_SLOT_X, Y=m.case_box[3])


def rx_roof_t(M, m):
    """roof thickness over the receiver slot: up to RX_ROOF_MAX, but its top stays RX_ROOF_POST_AIR under the switch post ends"""
    g = rx_geom(M, m)
    post_end = m.L["post_end"]
    return round(min(M.RX_ROOF_MAX, post_end - M.RX_ROOF_POST_AIR - g["top"]), 3)


def rx_place(M, m, shape):
    """a shape drawn in the pocket's local frame -> the CAD frame"""
    g = rx_geom(M, m)
    return shape.rotate(Axis.Z, 90).moved(Location((g["X"], g["Y"], 0)))


def rx_xy(M, m, x, y):
    """local plan point -> CAD (X, Y)"""
    g = rx_geom(M, m)
    return g["X"] - y, g["Y"] + x


def rx_rect(M, m, x0, x1, y0, y1):
    """local plan rectangle -> CAD (x0, x1, y0, y1)"""
    (ax, ay), (bx, by) = rx_xy(M, m, x0, y0), rx_xy(M, m, x1, y1)
    return min(ax, bx), max(ax, bx), min(ay, by), max(ay, by)


def lbox(M, m, x0, x1, y0, y1, z0, z1):
    """box given in the pocket's local frame, returned in the CAD frame"""
    return rx_place(M, m, box(x0, x1, y0, y1, z0, z1))


def receiver_shape(M, m):
    """the receiver (cad/receiver) seated plug first, tail flush with the wall: envelope with the shell, the bare plug, the latch dimple on
    the local +y side and the fingernail groove"""
    if not M.DONGLE8:
        return rx_place(M, m, receiver_local(M, m))
    g = rx_geom(M, m)
    tail = g["face"]
    shell0 = tail - (M.RX_L - M.RX_NOSE)
    yc, z0 = g["yc"], g["z0"]
    s = box(shell0, tail, yc - M.RX_W / 2, yc + M.RX_W / 2, z0, z0 + M.RX_T)
    s = fillet(s.edges().filter_by(Axis.X), 0.6)
    pw, ph = M.RX_PLUG
    s += box(tail - M.RX_L, shell0, yc - pw / 2, yc + pw / 2, z0 + M.RX_PLUG_Z - ph / 2, z0 + M.RX_PLUG_Z + ph / 2)
    r = M.RX_DIMPLE_R
    if M.RX_LATCH == "pushpush":                                            # snap notch on both side walls (same on both: the dongle goes in either way up)
        xn = shell0 + M.RX_NOTCH_AT
        for sy in (-1, 1):
            o, i = M.RX_W / 2 + 0.2, M.RX_W / 2 - M.RX_NOTCH_D
            pts = [(xn + M.RX_NOTCH_OPEN / 2 + 0.2, yc + sy * o), (xn - M.RX_NOTCH_OPEN / 2 - 0.2, yc + sy * o), (xn - M.RX_NOTCH_OPEN / 2, yc + sy * M.RX_W / 2),
                   (xn - M.RX_NOTCH_FLOOR / 2, yc + sy * i), (xn + M.RX_NOTCH_FLOOR / 2, yc + sy * i), (xn + M.RX_NOTCH_OPEN / 2, yc + sy * M.RX_W / 2)]
            s -= prism(pts, z0 - 1, z0 + M.RX_T + 1)
    for sy in ((-1, 1) if M.RX_LATCH != "pushpush" else ()):
        s -= Sphere(r).rotate(Axis.Y, 90).moved(Location((g["dimple_x"], yc + sy * (M.RX_W / 2 + (r - M.RX_DIMPLE_DEPTH)), g["dimple_z"])))
    s -= box(tail - 2.0, tail - 1.0, yc - 4.5, yc + 4.5, z0 + M.RX_T - 0.6, z0 + M.RX_T + 1)       # fingernail groove on both faces
    s -= box(tail - 2.0, tail - 1.0, yc - 4.5, yc + 4.5, z0 - 1, z0 + 0.6)
    return rx_place(M, m, s)


def receiver_local(M, m):
    """the default (slim) dongle's envelope in the pocket's local frame, latched: shell, bare plug, the raked latch ledge on both side walls"""
    g = rx_geom(M, m)
    tail, z0 = g["face"], g["z0"]
    shell0 = tail - (M.RX_L - M.RX_NOSE)
    s = box(shell0, tail, -M.RX_W / 2, M.RX_W / 2, z0, z0 + M.RX_T)
    s = fillet(s.edges().filter_by(Axis.X), 0.6)
    pw, ph = M.RX_PLUG
    s += box(tail - M.RX_L, shell0, -pw / 2, pw / 2, z0 + M.RX_PLUG_Z - ph / 2, z0 + M.RX_PLUG_Z + ph / 2)
    k = math.tan(math.radians(M.RX_LATCH_RAKE))
    zm = z0 + M.RX_T / 2
    for sy in (-1, 1):
        o, i = M.RX_W / 2 + 0.3, M.RX_W / 2 - M.RX_LATCH_D
        pts = [(tail - M.RX_LATCH_S0 + 0.3 * k, sy * o), (tail - M.RX_LATCH_S1, sy * o), (tail - M.RX_LATCH_S1, sy * i),
               (tail - M.RX_LATCH_S0 - M.RX_LATCH_D * k, sy * i)]
        s -= prism(pts, zm - M.RX_LATCH_H / 2, zm + M.RX_LATCH_H / 2)
    s -= box(tail - 2.0, tail - 1.0, -4.4, 4.4, z0 + M.RX_T - 0.6, z0 + M.RX_T + 1)          # fingernail groove, both faces
    return s - box(tail - 2.0, tail - 1.0, -4.4, 4.4, z0 - 1, z0 + 0.6)


def real_shell(M, m):
    """the printed dongle shell halves (cad/receiver/receiver-shell-*.step) in their own frame, or [] when the folder is not there"""
    import glob
    import os
    from build123d import import_step
    d = os.environ.get("RX_STEP_DIR", os.path.join(M.HERE, M.RECEIVER_DIR))
    return [import_step(f) for f in sorted(glob.glob(os.path.join(d, "receiver-shell-*.step")))]


def shell_in_pocket(M, m, halves, pull=0.0, flip=False):
    """the shell halves seated in the pocket, plug first, tail flush with the wall, then pulled out by `pull` mm.  flip: the dongle turned 180 deg about
    its length axis (through the shell's mid-plane) first: the other way up"""
    g = rx_geom(M, m)
    off = (g["face"] - M.RX_SHELL_TAIL + pull, g["yc"], g["z0"] - M.RX_SHELL_Z0)
    if flip:
        halves = [h.rotate(Axis((0, 0, M.RX_SHELL_Z0 + M.RX_T / 2), (0, 1, 0)), 180) for h in halves]
    return [rx_place(M, m, h.rotate(Axis.Z, 90).moved(Location(off))) for h in halves]


_DONGLE_NAMES = {"receiver_PCB": ("PCB", "pcb"), "type-c-31-g-03": ("plug USB-C HRO TYPE-C-31-G-03", "usb"),
                 "bc840m": ("module BC840M", "part"), "SOT-23-5": ("LDO SOT-23-5", "part"), "SOT-23-6": ("ESD protection SOT-23-6", "part"),
                 "D_SOD-523": ("diode SOD-523", "part"), "LED_0603_1608Metric": ("LED 0603", "part"),
                 "SW_SPST_TS-1088-xR020": ("pair button TS-1088", "part")}


def dongle_pieces(M, m):
    """the dongle as built, in the shell's own frame (x across, -y towards the antenna, z = PCB underside): [(name, solid, colour key)].
    The two printed shell halves (cad/receiver/receiver-shell-*.step) and every part of the dongle PCB (pcb/receiver/receiver.kicad_pcb exported by
    kicad-cli with the library's 3D models and the project's own: USB-C plug, BC840M, LDO, ESD, LED, button, passives).  [] when either is missing.
    The frame is shell.py's, so shell_in_pocket() seats all of them the same way."""
    import glob
    import os
    import subprocess
    from build123d import Compound, import_step
    d = os.environ.get("RX_STEP_DIR", os.path.join(M.HERE, M.RECEIVER_DIR))
    halves = sorted(glob.glob(os.path.join(d, "receiver-shell-*.step")))
    board = os.path.join(M.ROOT, "pcb", "receiver", "receiver.kicad_pcb")
    if not halves or not os.path.exists(board):
        return []
    out = os.path.join(M.OUT, "dongle-board.step")
    os.makedirs(M.OUT, exist_ok=True)
    env = dict(os.environ, KICAD10_3DMODEL_DIR=os.environ.get("KICAD10_3DMODEL_DIR_RX", "/usr/share/kicad/3dmodels"))
    try:
        subprocess.run(["kicad-cli", "pcb", "export", "step", "--force", "--subst-models", "--user-origin", "0x0mm", "-o", out, board],
                       check=True, capture_output=True, env=env)
    except (OSError, subprocess.CalledProcessError):
        return []
    kids = list(import_step(out).children)
    for k in kids:
        k.parent = None
    pcb = next(k for k in kids if k.label.endswith("_PCB"))
    bb = pcb.bounding_box()
    mv = Location((-(bb.min.X + bb.max.X) / 2, -bb.max.Y, -bb.min.Z))              # shell.py: plug edge middle at x 0 / s 0, underside z 0
    pieces = []
    for f in halves:
        nm = os.path.basename(f)[len("receiver-shell-"):-len(".step")]
        pieces.append(("shell " + nm, import_step(f), "receiver"))
    count = {}
    for k in kids:
        base, col = _DONGLE_NAMES.get(k.label, (None, None))
        if base is None:                                                          # passives: C / R / L 0402, numbered
            kind = {"C": "capacitor", "R": "resistor", "L": "inductor"}[k.label[0]]
            count[kind] = count.get(kind, 0) + 1
            base, col = "%s 0402 %d" % (kind, count[kind]), "part"
        pieces.append((base, Compound(children=[s.moved(mv) for s in k.solids()]), col))
    return pieces


def dongle_in_pocket(M, m, pieces, pull=0.0, flip=False):
    """the dongle pieces in the CAD frame, seated (pull 0: tail flush) or pulled out by `pull` mm along the pocket axis (CAD +Y); flip: the other way up"""
    return [(n, s, c) for (n, _, c), s in zip(pieces, shell_in_pocket(M, m, [p[1] for p in pieces], pull, flip))]


def latch_zone(M, m):
    """box round the cantilever arm and its bump (the part of the case that flexes)"""
    g = rx_geom(M, m)
    if M.RX_LATCH != "arm":
        return lbox(M, m, 100, 101, 100, 101, 100, 101)                       # push-push: no arm, an empty zone far away
    y0 = g["yc"] + g["half"]
    return lbox(M, m, g["face"] - M.RX_LATCH_L, g["face"] + 1, y0 - M.RX_LATCH_BUMP - 0.001, y0 + M.RX_LATCH_T + 0.001,
                m.L["floor_bot"] - 1, g["top"] - M.RX_LATCH_SLIT / 3)


def rx_slits_local(M, m):
    """plan rectangles (x0, x1, y0, y1), local frame, of the slits through the floor that free the latch arm"""
    if not M.DONGLE8:
        import latch
        return latch.slits(M, m)
    g = rx_geom(M, m)
    if M.RX_LATCH != "arm":
        return []
    y0 = g["yc"] + g["half"]
    x0 = g["face"] - M.RX_LATCH_L
    s = M.RX_LATCH_SLIT
    return [(x0, g["face"] + 1, y0 - s, y0), (x0, g["face"] + 1, y0 + M.RX_LATCH_T, y0 + M.RX_LATCH_T + s)]


def rx_slits(M, m):
    """the same in CAD plan (x0, x1, y0, y1)"""
    return [rx_rect(M, m, *r) for r in rx_slits_local(M, m)]


def rx_dish(M, m):
    """the finger dish over the mouth: an elliptical countersink, half across the mouth's top edge (the same idea as the button's dish, owner
    2026-12-17), sloping to a thin ellipse RX_SCOOP_D deep; local frame"""
    g = rx_geom(M, m)
    a, b = M.RX_SCOOP_W / 2, M.RX_SCOOP_H

    def at(t, rx, rz):
        return Wire([Edge.make_ellipse(rx, rz, Plane(origin=(g["face"] - t, g["yc"], g["top"] - 0.3), x_dir=(0, 1, 0), z_dir=(-1, 0, 0)))])
    face = at(0.0, a, b)
    tool = Solid.make_loft([face, at(M.RX_SCOOP_D, a - 0.6, 0.4)], True)
    return tool + extrude(Face(face), amount=1.0, dir=(1, 0, 0))


def rx_cut_and_add(M, m, case):
    g = rx_geom(M, m)
    L = m.L
    face, yc, half, outer = g["face"], g["yc"], g["half"], g["outer"]
    inner = face - M.CASE_WALL
    ft, floor, top, end = L["floor_top"], g["floor"], g["top"], g["end"]
    B = lambda *a: lbox(M, m, *a)                                           # noqa: E731
    # side walls and end stop, up to the slot top (no roof: the switch posts are just above)
    for sy in (-1, 1):
        a, b = sorted((yc + sy * half, yc + sy * outer))
        case += B(end - M.RX_SLOT_WALL, inner + 0.05, a, b, ft - 0.05, top)
    case += B(end - M.RX_SLOT_WALL, end, yc - outer, yc + outer, ft - 0.05, top)
    # roof over the whole slot (not a bridge at the mouth only): the dongle can neither lift nor rattle.  Thickness = what fits under the switch
    # post ends, RX_ROOF_MIN .. RX_ROOF_MAX; the slot recess is deepened (RX_SLOT_RECESS) so that this is at least RX_ROOF_MIN.  Printed upside
    # down it is a flat bridge of 14 mm; printed right way up it is a normal roof of the pocket and no support is needed on MJF / SLS.  In the
    # arm variant the roof ends at the arm's side edge over the arm's length (the arm bends there); elsewhere it spans the full width.
    roof_t = rx_roof_t(M, m)
    ry1 = yc + outer
    if M.RX_LATCH == "arm":
        case += B(end - M.RX_SLOT_WALL, face - M.RX_LATCH_L - 0.5, yc - outer, ry1, top - 0.01, top + roof_t)
        case += B(face - M.RX_LATCH_L - 0.5, inner + 0.05, yc - outer, yc + half - 0.001, top - 0.01, top + roof_t)
    else:
        case += B(end - M.RX_SLOT_WALL, inner + 0.05, yc - outer, ry1, top - 0.01, top + roof_t)
    # floor recess, mouth through the back wall, finger scoop over the dongle's fingernail groove
    case -= B(end, inner + 0.05, yc - half, yc + half, floor, ft + 0.01)
    case -= B(inner - 0.5, face + 1, yc - half, yc + half, floor, top)
    case -= rx_place(M, m, rx_dish(M, m))
    if M.RX_LATCH == "pushpush":
        import pp
        ridge, seat, channel = pp.case_add_cut(M, m, case)
        wadd, wcut = pp.wide_zone(M, m)
        case += rx_place(M, m, wadd)
        case -= rx_place(M, m, wcut)
        case += rx_place(M, m, ridge)
        case += rx_place(M, m, seat)
        case -= rx_place(M, m, channel)
        for d in (6.0, 14.0):                                               # crush ribs: both in front of the arm's wide zone
            case += B(face - d - 0.5, face - d + 0.5, yc - half - 0.02, yc - half + M.RX_RIB, floor, floor + M.RX_SLOT_H * 0.8)
        return case
    # latch: free a cantilever arm in the local +y side wall (slits through the floor on both sides, one above, tip at the face)
    s = M.RX_LATCH_SLIT
    for x0, x1, y0, y1 in rx_slits_local(M, m):
        top_of = floor if y0 < yc + half else top
        case -= B(x0, x1, y0, y1, L["floor_bot"] - 1, top_of)
    arm_top = top - s / 3
    case -= B(inner - 0.3, face + 1, yc + half - 0.001, yc + half + M.RX_LATCH_T + s, arm_top, top + s / 3)
    x, y, b = g["dimple_x"], yc + half, M.RX_LATCH_BUMP
    zb = g["dimple_z"]
    case += rx_place(M, m, prism([(x - 0.2 - b, y + 0.02), (x - 0.2, y - b), (x + 0.2, y - b), (x + 0.2 + b, y + 0.02)],
                                 zb - M.RX_LATCH_BUMP_H / 2, zb + M.RX_LATCH_BUMP_H / 2))
    # crush ribs on the other wall
    for d in M.RX_RIB_AT:
        case += B(face - d - 0.5, face - d + 0.5, yc - half - 0.02, yc - half + M.RX_RIB, floor, floor + M.RX_SLOT_H * 0.8)
    return case


# ---------------------------------------------------------------- cell bay
# The bay is laid out in key-area millimetres (x right, y towards the FRONT), the cell's lead end at +y, then turned into the CAD frame
# by kbox() / key_xy().  Bay, ribs, lips, exit gap and the lead route all follow M.BATT_* and the J700 position.
def kbox(m, x0, x1, y0, y1, z0, z1):
    """box given in key-area x / y"""
    (ax, ay), (bx, by) = key_xy(m, (x0, y0)), key_xy(m, (x1, y1))
    return box(min(ax, bx), max(ax, bx), min(ay, by), max(ay, by), z0, z1)


def ka_of(m, X, Y):
    """CAD (X, Y) -> key-area"""
    X0, Y0 = key_xy(m, (0.0, 0.0))
    return X - X0, Y0 - Y


def batt_geom(M, m):
    xc, yc = M.BATT_AT
    hx, hy = M.BATT_W / 2 + M.BATT_FIT_X, M.BATT_L / 2 + M.BATT_FIT_Y
    t = M.BATT_RIB_T
    z0 = m.L["floor_top"] - M.BATT_POCKET + M.BATT_TAPE            # the cell rests on the pocket floor (tape); ribs stand on floor_top
    return dict(base=m.L["floor_top"], xc=xc, yc=yc, x0=xc - hx, x1=xc + hx, y0=yc - hy, y1=yc + hy, ox0=xc - hx - t, ox1=xc + hx + t, oy0=yc - hy - t,
                oy1=yc + hy + t, yend=yc + M.BATT_L / 2, xe=xc + M.BATT_LEAD_OFF, z0=z0, z1=z0 + M.BATT_T,
                zs=z0 + M.BATT_T * (1 + M.BATT_SWELL))


def cell_shape(M, m, swollen=False):
    g = batt_geom(M, m)
    t = M.BATT_T * (1 + M.BATT_SWELL) if swollen else M.BATT_T
    c = kbox(m, g["xc"] - M.BATT_W / 2, g["xc"] + M.BATT_W / 2, g["yc"] - M.BATT_L / 2, g["yc"] + M.BATT_L / 2, g["z0"], g["z0"] + t)
    return fillet(c.edges().filter_by(Axis.Y), 0.8)


def lead_segments(M, m):
    """centre line of the lead pair, key-area mm, from the cell end to the plug's back: ('L', a, b) and ('A', a, mid, b, radius).
    Out of the cell end heading to the front (+y), a quarter turn towards the west, along the front of the right side, a second quarter
    turn to head back (-y) into the plug's back at J700's mouth.  Radius M.BATT_BEND_R everywhere."""
    g = batt_geom(M, m)
    jx, jy = ka_of(m, *part_at(M, m, "J700"))
    R = M.BATT_BEND_R
    px, py = jx, jy + M.BATT_CONN_BODY[1] / 2 + M.BATT_PLUG_OUT          # the plug's back, leads leave it towards +y
    top = max(g["yend"], py) + R                                          # centre line of the straight run across the front
    c45 = math.sqrt(0.5)
    xe, ye = g["xe"], g["yend"]
    segs = []
    if top - R > ye + 1e-9:
        segs.append(("L", (xe, ye), (xe, top - R)))
    segs.append(("A", (xe, top - R), (xe - R + R * c45, top - R + R * c45), (xe - R, top), R, (xe - R, top - R)))
    segs.append(("L", (xe - R, top), (px + R, top)))
    segs.append(("A", (px + R, top), (px + R - R * c45, top - R + R * c45), (px, top - R), R, (px + R, top - R)))
    if top - R > py + 1e-9:
        segs.append(("L", (px, top - R), (px, py)))
    return segs


def lead_length(M, m):
    n = 0.0
    for sg in lead_segments(M, m):
        n += math.dist(sg[1], sg[2]) if sg[0] == "L" else math.pi / 2 * sg[4]
    return n


def lead_polyline(M, m, step=1.0):
    """the centre line as ka points (arcs sampled every ~step mm), for the clips, clearances and plan checks"""
    pts = [lead_segments(M, m)[0][1]]
    for sg in lead_segments(M, m):
        if sg[0] == "L":
            pts.append(sg[2])
            continue
        a, b, R = sg[1], sg[3], sg[4]
        cx, cy = sg[5]
        a0 = math.atan2(a[1] - cy, a[0] - cx)
        a1 = math.atan2(b[1] - cy, b[0] - cx)
        d = (a1 - a0 + math.pi) % (2 * math.pi) - math.pi
        n = max(2, int(abs(d) * R / step))
        pts += [(cx + R * math.cos(a0 + d * i / n), cy + R * math.sin(a0 + d * i / n)) for i in range(1, n + 1)]
    return pts


def wire_path(M, m):
    """plan points (CAD) of the lead centre line"""
    return [key_xy(m, q) for q in lead_polyline(M, m)]


def wire_shape(M, m):
    """the two leads as one swept rectangle (BATT_WIRE_D wide, half as tall) lying on the floor"""
    z0, d = m.L["floor_top"] + 0.05, M.BATT_WIRE_D
    edges = []
    for sg in lead_segments(M, m):
        pa, pb = key_xy(m, sg[1]), key_xy(m, sg[3] if sg[0] == "A" else sg[2])
        va, vb = Vector(pa[0], pa[1], z0), Vector(pb[0], pb[1], z0)
        if sg[0] == "L":
            edges.append(Edge.make_line(va, vb))
        else:
            pm = key_xy(m, sg[2])
            edges.append(Edge.make_three_point_arc(va, Vector(pm[0], pm[1], z0), vb))
    path = Wire(edges)
    first = lead_segments(M, m)[0][1]
    (ax, ay), (bx, by) = key_xy(m, first), key_xy(m, (first[0], first[1] + 1))
    px, py = d / 2, 0.0                                            # the first heading is +y: the section is across X
    prof = Wire.make_polygon([Vector(ax + px, ay + py, z0), Vector(ax - px, ay - py, z0), Vector(ax - px, ay - py, z0 + d / 2),
                              Vector(ax + px, ay + py, z0 + d / 2)], close=True)
    return Solid.sweep(Face(prof), path)


def wire_clips(M, m):
    """a pair of hooked posts the lead is pressed between, in the middle of the straight run across the front (the lead is held at
    its two ends by the exit gap and by its plug); returned as solids in the CAD frame"""
    segs = lead_segments(M, m)
    run = [sg for sg in segs if sg[0] == "L" and abs(sg[1][1] - sg[2][1]) < 1e-9 and abs(sg[1][0] - sg[2][0]) > 4]
    z0 = m.L["floor_top"]
    gap = M.BATT_WIRE_D + 0.2
    out = []
    for sg in run[:1]:
        cx, cy = (sg[1][0] + sg[2][0]) / 2, sg[1][1]
        for side in (-1, 1):
            y_in, y_out = cy + side * gap / 2, cy + side * (gap / 2 + 1.2)
            out.append(kbox(m, cx - 1.0, cx + 1.0, min(y_in, y_out), max(y_in, y_out), z0 - 0.05, z0 + 3.0))
            h = cy + side * (gap / 2 - 0.4)
            out.append(kbox(m, cx - 1.0, cx + 1.0, min(h, y_in), max(h, y_in), z0 + 2.3, z0 + 3.0))
    return out


def batt_add(M, m, case):
    g = batt_geom(M, m)
    z0 = g["base"] - 0.05
    h = g["base"] + M.BATT_RIB_H
    ring = kbox(m, g["ox0"], g["ox1"], g["oy0"], g["oy1"], z0, h) - kbox(m, g["x0"], g["x1"], g["y0"], g["y1"], z0 - 1, h + 1)
    # exit gap in the front end rib, round the lead; the west long rib is open in the middle (to push the cell out from the side)
    ring -= kbox(m, g["xe"] - M.BATT_EXIT_W / 2, g["xe"] + M.BATT_EXIT_W / 2, g["y1"] - 0.5, g["oy1"] + 1, z0 - 1, h + 1)
    ring -= kbox(m, g["ox0"] - 1, g["x0"] + 0.5, g["yc"] - 8, g["yc"] + 8, z0 - 1, h + 1)
    case += ring
    # two lips over the west long edge: slide the cell under them tilted (east edge up), then lay it down
    zl = g["zs"] + M.BATT_LIP_GAP
    for y in ((g["yc"] - M.BATT_L / 3, g["yc"] + M.BATT_L / 3) if M.BATT_LIPS else ()):
        case += kbox(m, g["ox0"], g["x0"], y - 4, y + 4, z0, zl + M.BATT_LIP_T)
        o = M.BATT_LIP
        prof = [(-0.02, zl - 0.52), (0.5, zl), (o, zl), (o, zl + M.BATT_LIP_T), (-0.02, zl + M.BATT_LIP_T)]
        ya, yb = sorted((key_xy(m, (0, y - 4))[1], key_xy(m, (0, y + 4))[1]))
        pts = [Vector(key_xy(m, (g["x0"] + a, 0))[0], ya, b) for a, b in prof]
        case += extrude(Face(Wire([Edge.make_line(pts[i], pts[(i + 1) % len(pts)]) for i in range(len(pts))])), amount=yb - ya, dir=(0, 1, 0))
    for c in wire_clips(M, m):
        case += c
    return case


def install_poses(M, m):
    """the cell's way in: tilted with its east edge up, the west edge slid under the lips, then laid down; (angle deg, dx, dz) per pose,
    relative to the seated cell.  Removal is the same path backwards."""
    poses = []
    for ang in (12.0, 9.0, 6.0, 3.0, 1.0, 0.0):
        dx = 0.3 if ang else 0.0                # tilted, the west edge is 0.3 further east than the seated cell (clear of the west rib)
        poses.append((ang, dx))
    return poses


def cell_pose(M, m, cell, ang, dx):
    """the cell (seated shape) tilted by ang about its west bottom edge (east side up), moved dx towards +x (key-area)"""
    g = batt_geom(M, m)
    (ax, ay), (bx, by) = key_xy(m, (g["xc"] - M.BATT_W / 2, g["yc"])), key_xy(m, (g["xc"] - M.BATT_W / 2 + 1.0, g["yc"]))
    sgn = 1 if bx > ax else -1                                # key-area +x is CAD +X
    axis = Axis((ax, ay, g["z0"]), (0, 1, 0))
    c = cell.rotate(axis, -ang * sgn) if ang else cell
    return c.moved(Location((dx * sgn, 0, 0)))


# ---------------------------------------------------------------- all case features
def case_features(M, m, case):
    g = switch_geom(M, m)
    L = m.L
    # power button: the finger counterbore and the bore through the plain wall, two cheeks behind it for the cap's key block
    case += cheeks(M, m)
    case -= dish(M, m)
    case = standoff_sockets(M, m, case)                       # first: the latch and the floor pockets cut it where they run
    if M.DONGLE8:
        case = rx_cut_and_add(M, m, case)
    else:
        import latch
        case = latch.cut_and_add(M, m, case)
    case = batt_add(M, m, case)
    return floor_pockets(M, m, case)


def pocket_rects(M, m):
    """[(name, x0, x1, y0, y1, depth)] in CAD plan: the local floor pockets (empty in the dongle8 variant)"""
    out = []
    if M.SW_POCKET:
        g = switch_geom(M, m)
        bw, bd, _ = M.PWR_SW_BODY
        half = min(bw / 2 + 1.0, M.PWR_KEY_W / 2 + M.PWR_KEY_FIT)         # between the cheeks
        out.append(("SW700", g["X"] - half, g["X"] + half, g["front"] - bd - 0.6, g["yf"] - M.PWR_BOSS_BACK, M.SW_POCKET))
    if M.CONN_POCKET:
        x, y = part_at(M, m, "J700")
        w, d, _ = M.BATT_CONN_BODY
        out.append(("J700", x - w / 2 - 1.0, x + w / 2 + 1.0, y - d / 2 - M.BATT_PLUG_OUT - 2.5, y + d / 2 + 0.8, M.CONN_POCKET))
    if M.BATT_POCKET:
        g = batt_geom(M, m)
        (ax, ay), (bx, by) = key_xy(m, (g["x0"], g["y0"])), key_xy(m, (g["x1"], g["y1"]))
        out.append(("cell", min(ax, bx), max(ax, bx), min(ay, by), max(ay, by), M.BATT_POCKET))
    return out


def pocket_tool(M, m, rect, z0, z1):
    """the plan area of one pocket between z0 and z1: rounded corners, and never under a lower standoff (it keeps its full floor)"""
    _, x0, x1, y0, y1, _ = rect
    s = box(x0, x1, y0, y1, z0, z1)
    s = fillet(s.edges().filter_by(Axis.Z), 0.5)
    for h in m.holes:
        if x0 - 3 < h["X"] < x1 + 3 and y0 - 3 < h["Y"] < y1 + 3:
            s -= prism(m.lower_poly(h, h["rot_lo"]), z0 - 1, z1 + 1)
    return s


def floor_pockets(M, m, case):
    ft = m.L["floor_top"]
    for r in pocket_rects(M, m):
        case -= pocket_tool(M, m, r, ft - r[5], ft + 0.001)
    return case


def standoff_sockets(M, m, case):
    """a hex collar on the floor round each lower standoff, turned like the standoff (model._lower_rot: the flats clear the pads)"""
    if not M.STANDOFF_SOCKET_H:
        return case
    ft, r = m.L["floor_top"], M.STANDOFF_SOCKET_AF / math.sqrt(3)
    g = switch_geom(M, m)                                     # H2 is next to SW700: keep the collar out of the switch and its way in
    half = M.PWR_SW_BODY[0] / 2 + 0.5
    sw = box(g["X"] - half, g["X"] + half, g["front"] - M.PWR_SW_BODY[1] - 2.3, g["yf"], ft - 1, ft + M.STANDOFF_SOCKET_H + 1)
    for h in m.holes:
        hexa = [(h["X"] + r * math.cos(math.radians(h["rot_lo"] + 60 * i)), h["Y"] + r * math.sin(math.radians(h["rot_lo"] + 60 * i)))
                for i in range(6)]
        ring = Cylinder(M.STANDOFF_SOCKET_OD / 2, M.STANDOFF_SOCKET_H + 0.05, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(
            Location((h["X"], h["Y"], ft - 0.05)))
        case += ring - prism(hexa, ft - 1, ft + M.STANDOFF_SOCKET_H + 1) - sw
    return case


def keep_out_spans(M, m):
    """X ranges the lap joint of the split must stay out of"""
    s, b, r = switch_geom(M, m), batt_geom(M, m), rx_geom(M, m)
    bx = sorted(key_xy(m, (b["ox0"], 0))[0:1] + key_xy(m, (b["ox1"], 0))[0:1])
    sh = max(s["half"], M.PWR_BOSS_HALF)                      # finger counterbore and the cheeks
    spans = [(s["X"] - sh, s["X"] + sh), (bx[0], bx[1])]
    if M.DONGLE8:
        spans.append((r["X"] - r["outer"], r["X"] + r["outer"]))
    else:
        import latch
        q = latch.geom(M, m)
        spans.append((r["X"] - q["y1"] - 3.0, r["X"] + q["half"] + M.LB_EAR + 1.4))
    return spans + [(p[1], p[2]) for p in pocket_rects(M, m)]        # the lap joint halves the floor: never through a pocket


def add_parts(M, m):
    """stand-ins and loose parts for the assembly: switch, button cap, cell connector, radio module, cell, receiver"""
    L = m.L
    body, plunger = switch_shapes(M, m)
    pool = getattr(m, "real_pool", [])

    def real(ref, label):
        x, y = part_at(M, m, ref)
        r = m.real_for(pool, x, y, label=label) if pool else None
        if r:
            m.parts[-1]["real"] = m.to_cad(r[2])
            m.real_used += 1
    m.add("SW700", "power_sw", body + plunger, "part", ref="SW700")
    real("SW700", "xkb5858")
    m.add("button cap", "button_cap", button_cap(M, m), "case")
    x, y = part_at(M, m, "J700")
    w, d, h = M.BATT_CONN_BODY
    m.add("J700", "batt_conn", box(x - w / 2, x + w / 2, y - d / 2, y + d / 2, L["pcb_bot"] - h, L["pcb_bot"]), "spacer", ref="J700")
    real("J700", "ph-s2b")
    x, y = part_at(M, m, "U800")
    w, d, h = M.RADIO_BODY
    m.add("U800", "radio", box(x - w / 2, x + w / 2, y - d / 2, y + d / 2, L["pcb_bot"] - h, L["pcb_bot"]), "part", ref="U800")
    real("U800", "e73")
    m.add("cell", "cell", cell_shape(M, m), "cell")
    m.dongle_local = []
    if not M.DONGLE8:                               # the stowed dongle (envelope above), then pusher, spring and button, latched
        import latch
        m.add("receiver", "receiver", receiver_shape(M, m), "receiver")
        m.add("latch pusher", "latch_pusher", rx_place(M, m, latch.pusher(M, m)), "receiver")
        m.add("latch button", "latch_button", rx_place(M, m, latch.button(M, m)), "case")
        m.add("latch spring", "latch_spring", rx_place(M, m, latch.spring(M, m)), "metal")
        return
    m.add("receiver", "receiver", receiver_shape(M, m), "receiver")
    m.dongle_local = dongle_pieces(M, m)
    if m.dongle_local:                      # the assembly STEP / SolidCraft get the real dongle; the checks keep the envelope above
        pcs = dongle_in_pocket(M, m, m.dongle_local)
        p = m.parts[-1]
        p["step_name"] = "dongle"
        p["split"] = [s for n, s, c in pcs]
        p["split_names"] = [n for n, s, c in pcs]
        p["split_colors"] = [M.COLORS[c] for n, s, c in pcs]
    if M.RX_LATCH == "pushpush":                    # carrier (printed, black), spring and follower wire (natural steel), latched state
        import pp
        m.add("pp carrier", "pp_carrier", rx_place(M, m, pp.carrier(M, m)), "receiver")
        m.add("pp spring", "pp_spring", rx_place(M, m, pp.spring_shape(M, m, 0.0)), "metal")
        m.add("pp pin", "pp_pin", rx_place(M, m, pp.pin_shape(M, m, key="L")), "metal")


def antenna_box(M, m):
    """the radio module's antenna end (it points to the front edge)"""
    x, y = part_at(M, m, "U800")
    w, d, h = M.RADIO_BODY
    return box(x - w / 2, x + w / 2, y - d / 2, y - d / 2 + M.RADIO_ANT_L, m.L["pcb_bot"] - h, m.L["pcb_bot"])
