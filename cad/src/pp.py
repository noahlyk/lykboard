"""Push-push eject for the dongle pocket (RX_LATCH = "pushpush"): carrier, heart-cam groove, follower pin, spring, case additions.
Geometry is built in the pocket's local frame (wireless.py: x along the slot, 0 = back wall face, negative inward; y across, +y = latch side;
z = CAD z) and placed with wireless.rx_place().  d = carrier displacement from the latched position, +d = out of the wall.

States: latched d = 0 (tail flush), pushed in d = -PP_PUSH, ejected d = +PP_PROUD.
Groove (in the carrier: c = distance behind the carrier front, zoff = height from the carrier mid plane), loop E -> A -> L -> B -> E:
  E ejected rest (c_L + PROUD, 0) -> A pushed (c_L - PUSH, +zA) -> L latch notch (c_L, zL) -> B pushed again (c_L - PUSH, -zA) -> E.
The follower is a steel wire along the wall, pivoting at its far end, so its tip moves up and down by the groove height (elastic)."""
import math

from build123d import Axis, Box, Cylinder, Edge, Face, Helix, Location, Plane, Solid, Vector, Wire, extrude

import wireless as W


def geom(M, m):
    g = W.rx_geom(M, m)
    G = M.PP_GROOVE
    x_n = g["face"] - (M.RX_L - M.RX_NOSE)                  # shell nose face, latched
    zm = g["floor"] + M.RX_SLOT_H / 2
    c_l = M.PP_C_LATCH
    pts = {"E": (c_l + M.PP_PROUD, 0.0), "A": (c_l - M.PP_PUSH, G["zA"]), "L": (c_l, G["zL"]), "B": (c_l - M.PP_PUSH, -G["zA"])}
    x_w = x_n - M.PP_U_WALL                                  # spring seat on the end wall
    x_wz = x_n + M.PP_PROUD + M.PP_ARM_TIP + 0.7              # the pocket is wide on the -y side from the end wall up to here (the arm tip at its furthest + 0.7)
    return dict(g=g, x_wz=x_wz, x_n=x_n, zm=zm, c_l=c_l, pts=pts, x_w=x_w, x_f=x_n - c_l, x_p=x_n - c_l + M.PP_PIN_LEVER,
                y_face=M.PP_CARRIER_W / 2, plug_z=g["z0"] + M.RX_T / 2)       # the window is centred on the shell's mid-plane: the plug is 0.36 off it, either way up


def legs(P):
    return [("push 1", P["E"], P["A"]), ("release 1", P["A"], P["L"]), ("push 2", P["L"], P["B"]), ("release 2", P["B"], P["E"])]


def seg(x0, y0, x1, y1, y_lo, y_hi, w):
    """stadium-free slot: rectangle of width w along (x0,y0)-(x1,y1) in the (x, z) plane, extruded in y"""
    dx, dz = x1 - x0, y1 - y0
    n = math.hypot(dx, dz)
    nx, nz = -dz / n * w / 2, dx / n * w / 2
    pts = [(x0 + nx, y0 + nz), (x1 + nx, y1 + nz), (x1 - nx, y1 - nz), (x0 - nx, y0 - nz)]
    v = [Vector(a, y_lo, b) for a, b in pts]
    f = Face(Wire([Edge.make_line(v[i], v[(i + 1) % 4]) for i in range(4)]))
    return extrude(f, amount=y_hi - y_lo, dir=(0, 1, 0))


def groove_cutter(M, m, d=None):
    """the groove with its one-way floors: push legs (E->A, L->B) flat at 0.8, end pockets at A and B 1.2 deep (the 0.4 wall where a push leg drops into its
    pocket stops the pin going back), release legs (A->L, B->E) ramp from 1.2 UP to 0.4 and stay at 0.4 for the last 0.9 mm, caps at L and E 0.8 deep: the
    cap drops 0.4 below the release leg's end, so from L (or E) the pin cannot run back up the release leg; it can only take the flat push leg"""
    G, q = M.PP_GROOVE, geom(M, m)
    y_hi = q["y_face"] + 0.1
    yf = q["y_face"]
    P = {k: (q["x_n"] - c, q["zm"] + z) for k, (c, z) in q["pts"].items()}
    shallow, deep = G["shallow"], G["deep"]
    top, pl = G["top"], G["plateau"]
    # push legs flat at `shallow`; release legs ramp from the pocket (deep) UP to `top` (0.4) and stay there for the last `plateau` mm, then the cap
    # (shallow 0.8) drops 0.4 below them: the vertical step wall that makes every junction one-way (see the module docstring)
    plan = []
    for a_, b_, d0, d1 in (("E", "A", shallow, shallow), ("A", "L", deep, top), ("L", "B", shallow, shallow), ("B", "E", deep, top)):
        if d1 == top:
            (x0_, z0_), (x1_, z1_) = P[a_], P[b_]
            n_ = math.hypot(x1_ - x0_, z1_ - z0_)
            f = 1 - pl / n_
            pm = (x0_ + (x1_ - x0_) * f, z0_ + (z1_ - z0_) * f)
            P["_" + a_ + b_] = pm
            plan += [(a_, "_" + a_ + b_, d0, top), ("_" + a_ + b_, b_, top, top)]
        else:
            plan.append((a_, b_, d0, d1))
    cut = None
    for a_, b_, d0, d1 in plan:
        (x0, z0), (x1, z1) = P[a_], P[b_]
        n = math.hypot(x1 - x0, z1 - z0)
        nx, nz = -(z1 - z0) / n * G["w"] / 2, (x1 - x0) / n * G["w"] / 2

        def quad(x, z, dd):
            v = [Vector(x + nx, y_hi, z + nz), Vector(x - nx, y_hi, z - nz), Vector(x - nx, yf - dd, z - nz), Vector(x + nx, yf - dd, z + nz)]
            return Wire([Edge.make_line(v[i], v[(i + 1) % 4]) for i in range(4)])
        s_ = Solid.make_loft([quad(x0, z0, d0), quad(x1, z1, d1)], True)
        cut = s_ if cut is None else cut + s_
    for k, (x, z) in [(k, v) for k, v in P.items() if len(k) == 1]:
        dd = deep if k in ("A", "B") else shallow
        cyl = Cylinder(G["w"] / 2, y_hi - (yf - dd), align=(Align_c, Align_c, Align_min)).rotate(Axis.X, -90)    # axis along +y
        cut += cyl.moved(Location((x, yf - dd, z)))
    return cut


Align_c = __import__("build123d").Align.CENTER
Align_min = __import__("build123d").Align.MIN


def leg_depth(M, a, b, t):
    """groove floor depth (mm below the carrier face) at the fraction t along the leg a -> b of the loop (matches groove_cutter)"""
    G = M.PP_GROOVE
    if (a, b) in (("E", "A"), ("L", "B")):
        return G["shallow"]
    pts = geom_pts(M)
    n = math.hypot(pts[b][0] - pts[a][0], pts[b][1] - pts[a][1])
    f = 1 - G["plateau"] / n
    return G["deep"] + (G["top"] - G["deep"]) * (t / f) if t < f else G["top"]


def geom_pts(M):
    G = M.PP_GROOVE
    c_l = M.PP_C_LATCH
    return {"E": (c_l + M.PP_PROUD, 0.0), "A": (c_l - M.PP_PUSH, G["zA"]), "L": (c_l, G["zL"]), "B": (c_l - M.PP_PUSH, -G["zA"])}


def carrier(M, m):
    q = geom(M, m)
    L, W_, H = M.PP_CARRIER_L, M.PP_CARRIER_W, M.PP_CARRIER_H
    x0 = q["x_n"] - L
    body = W.box(x0, q["x_n"], -W_ / 2, W_ / 2, q["zm"] - H / 2, q["zm"] + H / 2)
    ww, wh, wd = M.PP_WINDOW
    body -= W.box(q["x_n"] - wd, q["x_n"] + 0.01, -ww / 2, ww / 2, q["plug_z"] - wh / 2, q["plug_z"] + wh / 2)
    body -= groove_cutter(M, m)
    r = M.PP_GUIDE_R                                                         # guide pin inside the spring (ID/2 = 1.42), 4 mm long: the spring cannot buckle sideways
    boss = Cylinder(r, M.PP_GUIDE_L + 0.01, align=(Align_c, Align_c, Align_min)).rotate(Axis.Y, -90).moved(Location((x0 + 0.01, 0, q["zm"])))
    return body + boss + arm(M, m)


def arm(M, m):
    """the snap arm: on the carrier's -y side, root web at the carrier's rear, free beside the body (slit PP_ARM_SLIT) and 3.8 past the front face, a trapezoid
    bump at its tip that snaps into the notch of the dongle's side wall.  Mirror-symmetric about the carrier's mid plane."""
    q = geom(M, m)
    t, slit, H, Wb = M.PP_ARM_T, M.PP_ARM_SLIT, M.PP_ARM_H, M.PP_CARRIER_W
    y_in = -(Wb / 2 + slit)
    y_out = y_in - t
    x_rear = q["x_n"] - M.PP_CARRIER_L
    x_tip = q["x_n"] + M.PP_ARM_TIP
    zm = q["zm"]
    a = W.box(x_rear, x_tip, y_out, y_in + 0.001, zm - H / 2, zm + H / 2)
    a += W.box(x_rear, x_rear + 1.6, y_out, -Wb / 2 + 0.05, zm - H / 2, zm + H / 2)       # root web into the body
    B = M.PP_BUMP
    xb = q["x_n"] + M.RX_NOTCH_AT
    a += W.prism([(xb - B["base"] / 2, y_in + 0.001), (xb + B["base"] / 2, y_in + 0.001), (xb + B["tip"] / 2, y_in + B["h"]), (xb - B["tip"] / 2, y_in + B["h"])],
                 zm - B["z"] / 2, zm + B["z"] / 2)
    return a


def arm_bent(M, m, bend=None):
    """the arm pushed sideways by `bend` (default PP_ARM_BEND) as while the bump rides over the shell wall (rigid shift: a worst-case envelope for the clearance check)"""
    return arm(M, m).moved(Location((0, -(M.PP_ARM_BEND if bend is None else bend), 0)))


def spring_shape(M, m, d=0.0):
    q = geom(M, m)
    S = M.PP_SPRING
    x_rear = q["x_n"] + d - M.PP_CARRIER_L
    length = x_rear - q["x_w"]
    dm = S["od"] - S["wire"]
    pitch = (length - S["wire"]) / S["na"]
    try:
        helix = Helix(pitch=pitch, height=length - S["wire"], radius=dm / 2)
        prof = Plane(origin=(dm / 2, 0, 0), x_dir=(1, 0, 0), z_dir=(0, 1, 0))
        circle = Wire([Edge.make_circle(S["wire"] / 2, prof)])
        sp = Solid.sweep(Face(circle), Wire(helix.edges()) if hasattr(helix, "edges") else helix, is_frenet=True)
        if sp.volume < 1e-3:
            raise ValueError("empty sweep")
    except Exception:
        sp = Cylinder(S["od"] / 2, length, align=(Align_c, Align_c, Align_min)) - Cylinder(S["od"] / 2 - S["wire"], length, align=(Align_c, Align_c, Align_min))
        sp = sp.moved(Location((0, 0, -S["wire"] / 2)))
    sp = sp.moved(Location((0, 0, S["wire"] / 2)))
    sp = sp.rotate(Axis.Y, 90)                                               # axis z -> +x
    return sp.moved(Location((q["x_w"], 0, q["zm"])))


def rod(p0, p1, r):
    a, b = Vector(*p0), Vector(*p1)
    v = b - a
    return Solid.make_cylinder(r, v.length, Plane(origin=a, z_dir=v))


def tip_depth(M, key):
    """how deep the follower tip is in the groove at each stop: it rides the shallow floor at E and L, drops into the pockets at A and B"""
    G = M.PP_GROOVE
    return G["deep"] - 0.1 if key in ("A", "B") else G["shallow"] - 0.05


def pin_shape(M, m, zoff=None, key="L"):
    """follower wire: along the wall from its pivot (far end) to the groove, tip bent into the groove; zoff = tip height from the mid plane"""
    q = geom(M, m)
    G = M.PP_GROOVE
    zoff = G["zL"] if zoff is None else zoff
    y_w = q["g"]["half"] + 0.4                                               # wire axis inside the channel (channel y 6.9 .. 7.7)
    r = M.PP_PIN_D / 2
    z_tip = q["zm"] + zoff
    wire = rod((q["x_p"], y_w, q["zm"]), (q["x_f"], y_w, z_tip), r)
    tip = rod((q["x_f"], y_w, z_tip), (q["x_f"], q["y_face"] - tip_depth(M, key), z_tip), r)
    return wire + tip


def case_add_cut(M, m, case):
    """end seat, thickened +y wall, pin channel (applied in the pocket frame by the caller through rx_place)"""
    q = geom(M, m)
    g = q["g"]
    L = m.L
    out = []
    ridge = W.box(q["x_n"] - 6.0, q["x_p"] + 1.5, g["outer"] - 0.05, g["outer"] + M.PP_WALL_EXTRA, L["floor_top"] - 0.05, g["top"])
    r = M.PP_GUIDE_R
    seat = Cylinder(r, M.PP_SEAT_L + 0.01, align=(Align_c, Align_c, Align_min)).rotate(Axis.Y, 90).moved(Location((q["x_w"] - 0.01, 0, q["zm"])))
    # channel: tapered (narrow at the pivot, wide where the follower swings), 0.8 deep into the inner face
    zt = M.PP_GROOVE["zA"] + M.PP_PIN_D / 2 + 0.3
    pts = [(q["x_p"] + 1.0, q["zm"] - 0.6), (q["x_f"] + 4.0, q["zm"] - 0.6 - (zt - 0.6) * 16 / 17), (q["x_f"] - 1.5, q["zm"] - zt),
           (q["x_f"] - 1.5, q["zm"] + zt), (q["x_f"] + 4.0, q["zm"] + 0.6 + (zt - 0.6) * 16 / 17), (q["x_p"] + 1.0, q["zm"] + 0.6)]
    v = [Vector(a, g["half"] - 0.05, b) for a, b in pts]
    ch = extrude(Face(Wire([Edge.make_line(v[i], v[(i + 1) % len(v)]) for i in range(len(v))])), amount=0.85, dir=(0, 1, 0))
    return ridge, seat, ch


def wide_zone(M, m):
    """(add, cut) boxes in the pocket frame for the arm's side: from the end wall to x_wz the pocket is widened on the -y side to PP_WIDE_NEG, with RX_SLOT_WALL of
    wall and the same roof; the narrow slot (mouth, 14.1) stays from x_wz to the wall face"""
    q = geom(M, m)
    g = q["g"]
    x0 = g["end"]
    ya, yb = -(M.PP_WIDE_NEG + M.RX_SLOT_WALL), -g["outer"] + 0.05
    add = W.box(x0 - M.RX_SLOT_WALL, q["x_wz"] + M.RX_SLOT_WALL, ya, yb, m.L["floor_top"] - 0.05, g["top"] + W_roof(M, m))
    cut = W.box(x0, q["x_wz"], -M.PP_WIDE_NEG, -g["half"] + 0.001, g["floor"], g["top"])
    return add, cut


def W_roof(M, m):
    return W.rx_roof_t(M, m)


def spring_numbers(M):
    S = M.PP_SPRING
    dm = S["od"] - S["wire"]
    k = S["g"] * S["wire"] ** 4 / (8 * dm ** 3 * S["na"])
    solid = (S["na"] + 2) * S["wire"]
    c = dm / S["wire"]
    kw = (4 * c - 1) / (4 * c - 4) + 0.615 / c
    return dict(k=k, solid=solid, kw=kw, dm=dm)
