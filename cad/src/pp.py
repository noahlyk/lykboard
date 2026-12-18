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
    return dict(g=g, x_n=x_n, zm=zm, c_l=c_l, pts=pts, x_w=x_w, x_f=x_n - c_l, x_p=x_n - c_l + M.PP_PIN_LEVER,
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
    """the groove with its one-way floor: push legs (E->A, L->B) 0.4 deep and flat, end pockets at A and B 0.8 deep (the vertical wall where a leg drops into
    its pocket stops the pin going back), release legs (A->L, B->E) ramp from 0.8 up to 0.4 (the follower wire lifts over the ramp), caps at L and E 0.4"""
    G, q = M.PP_GROOVE, geom(M, m)
    y_hi = q["y_face"] + 0.1
    yf = q["y_face"]
    P = {k: (q["x_n"] - c, q["zm"] + z) for k, (c, z) in q["pts"].items()}
    shallow, deep = G["shallow"], G["deep"]
    plan = [("E", "A", shallow, shallow), ("A", "L", deep, shallow), ("L", "B", shallow, shallow), ("B", "E", deep, shallow)]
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
    for k, (x, z) in P.items():
        dd = deep if k in ("A", "B") else shallow
        cyl = Cylinder(G["w"] / 2, y_hi - (yf - dd), align=(Align_c, Align_c, Align_min)).rotate(Axis.X, -90)    # axis along +y
        cut += cyl.moved(Location((x, yf - dd, z)))
    return cut


Align_c = __import__("build123d").Align.CENTER
Align_min = __import__("build123d").Align.MIN


def carrier(M, m):
    q = geom(M, m)
    L, W_, H = M.PP_CARRIER_L, M.PP_CARRIER_W, M.PP_CARRIER_H
    x0 = q["x_n"] - L
    body = W.box(x0, q["x_n"], -W_ / 2, W_ / 2, q["zm"] - H / 2, q["zm"] + H / 2)
    ww, wh, wd = M.PP_WINDOW
    body -= W.box(q["x_n"] - wd, q["x_n"] + 0.01, -ww / 2, ww / 2, q["plug_z"] - wh / 2, q["plug_z"] + wh / 2)
    body -= groove_cutter(M, m)
    r = M.PP_SPRING["od"] / 2 - M.PP_SPRING["wire"] - 0.05                   # seat boss inside the spring (ID = od - 2 wire)
    boss = Cylinder(r, 2.0 + 0.01, align=(Align_c, Align_c, Align_min)).rotate(Axis.Y, -90).moved(Location((x0 + 0.01, 0, q["zm"])))
    return body + boss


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
    r = M.PP_SPRING["od"] / 2 - M.PP_SPRING["wire"] - 0.05
    seat = Cylinder(r, 2.0 + 0.01, align=(Align_c, Align_c, Align_min)).rotate(Axis.Y, 90).moved(Location((q["x_w"] - 0.01, 0, q["zm"])))
    # channel: tapered (narrow at the pivot, wide where the follower swings), 0.8 deep into the inner face
    zt = M.PP_GROOVE["zA"] + M.PP_PIN_D / 2 + 0.3
    pts = [(q["x_p"] + 1.0, q["zm"] - 0.6), (q["x_f"] + 4.0, q["zm"] - 0.6 - (zt - 0.6) * 16 / 17), (q["x_f"] - 1.5, q["zm"] - zt),
           (q["x_f"] - 1.5, q["zm"] + zt), (q["x_f"] + 4.0, q["zm"] + 0.6 + (zt - 0.6) * 16 / 17), (q["x_p"] + 1.0, q["zm"] + 0.6)]
    v = [Vector(a, g["half"] - 0.05, b) for a, b in pts]
    ch = extrude(Face(Wire([Edge.make_line(v[i], v[(i + 1) % len(v)]) for i in range(len(v))])), amount=0.85, dir=(0, 1, 0))
    return ridge, seat, ch


def spring_numbers(M):
    S = M.PP_SPRING
    dm = S["od"] - S["wire"]
    k = S["g"] * S["wire"] ** 4 / (8 * dm ** 3 * S["na"])
    solid = (S["na"] + 2) * S["wire"]
    c = dm / S["wire"]
    kw = (4 * c - 1) / (4 * c - 4) + 0.615 / c
    return dict(k=k, solid=solid, kw=kw, dm=dm)
