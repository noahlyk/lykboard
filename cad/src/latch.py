"""The default case's dongle latch ("latch B", owner 2026-12-28): a printed side arm with a hook that catches a ledge in the dongle's side wall,
a small button beside the mouth that moves the arm away, and one pen-type compression spring behind a printed pusher that throws the dongle out.

Frame: the pocket's local frame of wireless.py (x along the slot, 0 = back wall face, negative inward; y across, 0 = slot axis, +y = arm side;
z = CAD z).  Everything here is a vertical prism over a plan outline, so arm, hook, ledge, button and pusher all print without supports and the
arm flexes within its printed layers.  The arm is freed from the floor by slits right through it (its underside is the case underside).

Press the button (-x): its 45 degree nose pushes the flag on the arm (+y), the hook leaves the ledge, the spring pushes pusher and dongle out
LB_EJECT mm.  Push the dongle in: its nose rides over the hook's ramp, the arm springs back into the ledge (click)."""
import math

from build123d import Axis, Box, Cylinder, Edge, Face, Location, Solid, Vector, Wire, extrude, fillet

import wireless as W


def prism(pts, z0, z1):
    return W.prism(pts, z0, z1)


def box(x0, x1, y0, y1, z0, z1):
    return W.box(x0, x1, y0, y1, z0, z1)


def geom(M, m):
    g = W.rx_geom(M, m)
    half, t = g["half"], M.LB_ARM_T
    post_end = m.L["plate_top"] - M.SW_POST_BELOW_SHOULDER
    top = post_end - M.LB_UNDER_POSTS                       # arm, side walls, rails: under the switch post ends
    nose = -(M.RX_L - M.RX_NOSE)                            # shell nose face, latched
    ya = half + t                                           # arm outer face
    y0 = ya + M.LB_BUTTON_GAP                               # button inner face
    y1 = y0 + M.LB_BUTTON_W
    xf = M.LB_FLAG_X                                        # the flag's 45 degree face: x = xf + (y - ya)
    zm = g["floor"] + M.RX_T / 2                            # hook and ledge centre height
    bf = nose - M.LB_PRONG                                  # pusher block front face, latched
    bb = bf - M.LB_BLOCK                                    # block back face = spring seat
    end = bb - M.LB_SPRING_LATCHED                          # end wall face
    return dict(g=g, half=half, ya=ya, y0=y0, y1=y1, xf=xf, zm=zm, top=top, nose=nose, bf=bf, bb=bb, end=end, floor=g["floor"],
                root=M.LB_ARM_ROOT, tip=M.LB_ARM_TIP, hook_y=half - M.LB_HOOK)


def hook_pts(M, q):
    """the hook on the arm's inner face, plan view: the deep face is raked like the ledge (drawn in under load), the mouth side is a ramp"""
    k = math.tan(math.radians(M.RX_LATCH_RAKE))
    deep = -M.RX_LATCH_S0 + M.LB_PLAY
    surf = q["half"] - M.RX_CLEAR_SIDE                      # dongle side face
    return [(deep + (q["half"] - surf) * k, q["half"] + 0.02), (deep - (surf - q["hook_y"]) * k, q["hook_y"]),
            (-M.RX_LATCH_S1 - 0.9, q["hook_y"]), (-M.RX_LATCH_S1 - 0.1, q["half"] + 0.02)]


def flag_pts(q):
    return [(q["xf"] - 2.0, q["ya"] - 0.02), (q["xf"], q["ya"] - 0.02), (q["xf"] + (q["y1"] - q["ya"]), q["y1"]), (q["xf"] - 2.0, q["y1"])]


def arm(M, m, bend=0.0):
    """the arm with hook and flag (local frame), full height from the floor underside; bend = outward deflection at the hook (rigid turn about
    the root: the checks' stand-in for the flexed shape)"""
    q = geom(M, m)
    z0 = m.L["floor_bot"]
    a = box(q["root"] - 0.02, q["tip"], q["half"], q["ya"], z0, q["top"])
    a += prism(hook_pts(M, q), q["zm"] - M.RX_LATCH_H / 2 + 0.15, q["zm"] + M.RX_LATCH_H / 2 - 0.15)
    a += prism(flag_pts(q), z0, q["top"])
    if bend:
        x_hook = -(M.RX_LATCH_S0 + M.RX_LATCH_S1) / 2
        a = a.rotate(Axis((q["root"], q["ya"], 0), (0, 0, 1)), math.degrees(math.atan(bend / (x_hook - q["root"]))))
    return a


def button(M, m, pushed=0.0):
    """the release button: a flat bar in the wall window, 45 degree nose on the flag, a collar behind the wall (above and outboard) so it stays
    in.  pushed = travel into the case.  Drops in from above before the board; print it lying on its inner side face."""
    q = geom(M, m)
    z0, z1 = m.L["floor_top"] + 0.05, q["top"] - 0.1
    g = M.LB_NOSE_GAP
    pts = [(q["xf"] + (q["y0"] - q["ya"]) + g, q["y0"]), (-M.LB_BUTTON_RECESS, q["y0"]), (-M.LB_BUTTON_RECESS, q["y1"]),
           (q["xf"] + (q["y1"] - q["ya"]) + g, q["y1"])]
    b = prism(pts, z0, z1)
    c1 = -M.CASE_WALL - 0.1
    b += box(c1 - 0.9, c1, q["y0"], q["y1"] + 1.0, z0, z1 + 0.7)
    return b.moved(Location((-pushed, 0, 0)))


def pusher(M, m, out=0.0):
    """spring pusher: a block behind the plug, two prongs beside the plug to the shell's nose face, two ears that stop it at the eject travel,
    a boss for the spring.  out = distance from the latched position"""
    q = geom(M, m)
    z0 = q["floor"] + 0.02
    z1 = z0 + M.LB_PUSHER_H
    w = q["half"] - M.LB_PLAY - 0.05
    p = box(q["bb"], q["bf"], -w, w, z0, z1)
    for s in (-1, 1):
        a, b = sorted((s * M.LB_PRONG_IN, s * w))
        p += box(q["bf"] - 0.02, q["nose"], a, b, z0, z1)
        a, b = sorted((s * (w - 0.02), s * (q["half"] + M.LB_EAR)))
        p += box(q["bb"], q["bf"], a, b, z0, z0 + 2.4)
    sq = M.LB_BOSS
    p += box(q["bb"] - 2.5, q["bb"] + 0.02, -sq / 2, sq / 2, q["floor"] + M.LB_SPRING_Z - sq / 2, q["floor"] + M.LB_SPRING_Z + sq / 2)
    return p.moved(Location((out, 0, 0)))


def spring(M, m, out=0.0):
    """stand-in (a tube) of the spring between the end wall and the pusher"""
    q = geom(M, m)
    ln = M.LB_SPRING_LATCHED + out
    s = Cylinder(M.LB_SPRING_OD / 2, ln) - Cylinder(M.LB_SPRING_OD / 2 - 0.4, ln)
    s = s.rotate(Axis.Y, 90).moved(Location((q["end"] + ln / 2, 0, q["floor"] + M.LB_SPRING_Z)))
    sq = M.LB_BOSS
    s -= box(q["end"] - 1, q["end"] + 2.5, -sq / 2, sq / 2, q["floor"] + M.LB_SPRING_Z - sq / 2, q["floor"] + M.LB_SPRING_Z + sq / 2)
    return s - pusher(M, m, out)


def cut_and_add(M, m, case):
    """slot floor, side walls under the post ends, end wall, mouth, the freed arm, button window and guide, pusher stop grooves"""
    q = geom(M, m)
    L = m.L
    B = lambda *a: W.lbox(M, m, *a)                                          # noqa: E731
    P = lambda pts, z0, z1: W.rx_place(M, m, prism(pts, z0, z1))             # noqa: E731
    half, ya, top, floor, end = q["half"], q["ya"], q["top"], q["floor"], q["end"]
    ft, fb = L["floor_top"], L["floor_bot"]
    inner = -M.CASE_WALL
    mouth_top = floor + M.RX_SLOT_H
    stop = q["bf"] + M.LB_EJECT                                              # ears' front face, ejected
    # walls: both sides and the end, on the floor, under the switch post ends
    wide = half + M.LB_EAR + 0.15 + 1.2
    case += B(end - M.LB_WALL, inner + 0.05, -half - M.LB_WALL, -half, ft - 0.05, top)
    case += B(end - M.LB_WALL, q["root"], half, ya, ft - 0.05, top)
    case += B(end - M.LB_WALL, stop + 1.2, -wide, -half, ft - 0.05, top)
    case += B(end - M.LB_WALL, stop + 1.2, half, wide, ft - 0.05, top)
    case += B(end - M.LB_WALL, end, -wide, wide, ft - 0.05, top)
    case -= B(end, inner + 0.05, -half, half, floor, ft + 0.01)              # slot floor recess
    case -= B(inner - 0.05, 1.0, -half, half, floor, mouth_top)              # mouth
    for s in (-1, 1):                                                        # ear grooves (open upwards: the pusher drops in)
        a, b = sorted((s * (half - 0.02), s * (half + M.LB_EAR + 0.15)))
        case -= B(end, stop, a, b, floor, top + 1)
    case += W.rx_place(M, m, box(end - 0.02, end + 2.5, -M.LB_BOSS / 2, M.LB_BOSS / 2, floor + M.LB_SPRING_Z - M.LB_BOSS / 2,
                                 floor + M.LB_SPRING_Z + M.LB_BOSS / 2))
    # the arm: clear everything round it (through the floor), then put it back
    s, room = M.LB_SLIT, M.LB_ROOM
    case -= B(q["root"], q["tip"] + 0.25, half - s, ya + room, fb - 1, top + 0.5)
    k = q["y1"] - ya
    case -= P([(q["xf"] - 2.0 - s, ya), (q["xf"] + s, ya), (q["xf"] + k + s * 1.4, q["y1"] + room), (q["xf"] - 2.0 - s, q["y1"] + room)], fb - 1, top + 0.5)
    case += W.rx_place(M, m, arm(M, m))
    # button: window through the wall, pocket for the collar behind it, a rail on the arm side that takes the flag's side thrust
    z0, z1 = ft, q["top"]
    case -= B(inner - 0.05, 1.0, q["y0"] - 0.15, q["y1"] + 0.15, z0, z1 + 0.05)
    case += B(M.LB_RAIL[0], M.LB_RAIL[1], ya + room + 0.1, q["y0"] - 0.1, ft - 0.05, top)
    case += B(M.LB_RAIL[0], M.LB_RAIL[1], q["y1"] + 1.15, q["y1"] + 2.15, ft - 0.05, top)
    return case


def slits(M, m):
    """plan rectangles (local) of the openings through the floor (feet keep off them)"""
    q = geom(M, m)
    return [(q["root"], q["tip"] + 0.25, q["half"] - M.LB_SLIT, q["y1"] + M.LB_ROOM)]


def numbers(M, m, E=2000.0):
    """arm as a cantilever, PETG E 2000 MPa: deflection need, strain, forces"""
    q = geom(M, m)
    L = m.L
    h = q["top"] - L["floor_bot"]
    x_hook = -(M.RX_LATCH_S0 + M.RX_LATCH_S1) / 2
    ln = x_hook - q["root"]
    y_c = (q["y0"] + q["y1"]) / 2
    a = q["xf"] + (y_c - q["ya"]) - q["root"]                  # load point of the button
    need = M.LB_RELEASE
    inertia = h * M.LB_ARM_T ** 3 / 12
    p_hook = 3 * E * inertia * need / ln ** 3
    ratio = 1 + 1.5 * (ln - a) / a                             # deflection at the hook / at the load point, end load at a
    at_a = need / ratio
    p_a = 3 * E * inertia * at_a / a ** 3
    strain = 3 * M.LB_ARM_T * at_a / (2 * a ** 2)
    travel = at_a + M.LB_NOSE_GAP
    mu = math.radians(17)                                      # friction angle, PETG on PETG (assumed)
    f_btn = p_a * math.tan(math.radians(45) + mu)
    k = M.LB_SPRING_RATE
    f_lat = k * (M.LB_SPRING_FREE - M.LB_SPRING_LATCHED)
    f_ej = k * (M.LB_SPRING_FREE - M.LB_SPRING_LATCHED - M.LB_EJECT)
    rake_in = f_lat * math.tan(math.radians(M.RX_LATCH_RAKE))
    off = (q["half"] + M.LB_ARM_T / 2) - (q["hook_y"] + M.LB_HOOK / 2)
    moment_eq = f_lat * off * 1.5 / ln                         # the spring's eccentric pull on the hook, as an equivalent side force
    return dict(h=h, length=ln, load_at=a, need=need, strain=strain, force_hook=p_hook, travel=travel, button_force=f_btn,
                spring_latched=f_lat, spring_ejected=f_ej, rake_hold=rake_in, rake_need=moment_eq,
                engage=M.LB_HOOK - M.RX_CLEAR_SIDE)


def test_piece(M, m):
    """the printable latch test: the floor and walls round the pocket and the back wall there, cut under the wall top (button, pusher, spring
    and a dongle or the test dongle go in from above)"""
    q = geom(M, m)
    return m.case & W.lbox(M, m, q["end"] - M.LB_WALL - 1.5, 1.0, -q["half"] - 5.0, q["y1"] + 4.0, m.L["floor_bot"] - 1, -2.5)


def test_dongle(M, m):
    """a solid print-only dongle with the real outline and ledges, without the plug (local frame, latched): for trying the latch without the
    PCB.  The pusher bears on the shell's nose face, so the plug is not needed."""
    nose = -(M.RX_L - M.RX_NOSE)
    return W.receiver_local(M, m) & box(nose, 1, -10, 10, m.L["floor_bot"], 0)
