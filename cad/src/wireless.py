"""Wireless (rev C) additions to the case: latching power switch with a recessed button, cell bay and wire route,
receiver pocket in the right side wall, and the stand-ins of the rev C underside parts.  Parameters are in model.py
(the module passed in as M); everything here is geometry in the CAD frame (Z 0 = PCB top, Y towards the back)."""
import math

from build123d import (Align, Axis, Box, Cylinder, Face, GeomType, Location, Plane, RectangleRounded, Sphere, Vector, Wire, Edge,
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
    """numbers of the switch, its button and the dish.  yf = outer face of the back wall; t_* are depths behind it"""
    X, Y = key_xy(m, M.PWR_SW_AT)
    zc = m.L["pcb_bot"] - M.PWR_SW_AXIS                             # plunger axis
    bw, bd, bh = M.PWR_SW_BODY
    yf = m.case_box[3]
    front = Y + bd / 2                                              # body face towards the back wall
    tip = front + M.PWR_SW_GUIDE[1] + M.PWR_SW_PLUNGER[1]           # released plunger tip
    t_web = M.PWR_DISH_D + M.PWR_WEB_T
    t_flange = t_web + M.PWR_FLANGE_GAP
    return dict(X=X, Y=Y, zc=zc, yf=yf, front=front, tip=tip, guide_end=front + M.PWR_SW_GUIDE[1], t_tip=yf - tip,
                t_guide=yf - front - M.PWR_SW_GUIDE[1], t_web=t_web, t_flange=t_flange, half=M.PWR_DISH[0] / 2,
                t_hollow=yf - tip + M.PWR_CAP_SOCKET)


def back(g, x, z, t0, t1, r):
    """cylinder along the button axis from depth t0 to t1 behind the wall face"""
    return extrude(Face(Wire([Edge.make_circle(r, Plane(origin=(x, g["yf"] - t0, z), x_dir=(1, 0, 0), z_dir=(0, -1, 0)))])),
                   amount=t1 - t0, dir=(0, -1, 0))


def flange_profile(M, g, t0, t1, grow=0.0):
    """round flange with flats at the top (under the PCB) and the sides (against turning)"""
    c = back(g, g["X"], g["zc"], t0, t1, M.PWR_CAP_FLANGE_R + grow)
    return c & box(g["X"] - M.PWR_CAP_FLANGE_X - grow, g["X"] + M.PWR_CAP_FLANGE_X + grow, g["yf"] - t1 - 1, g["yf"] - t0 + 1,
                   g["zc"] - 10, g["zc"] + M.PWR_CAP_D / 2 + grow)


def switch_shapes(M, m):
    g = switch_geom(M, m)
    L = m.L
    bw, bd, bh = M.PWR_SW_BODY
    body = box(g["X"] - bw / 2, g["X"] + bw / 2, g["front"] - bd, g["front"], L["pcb_bot"] - bh, L["pcb_bot"])
    gw, gl, gh = M.PWR_SW_GUIDE
    body += box(g["X"] - gw / 2, g["X"] + gw / 2, g["front"], g["front"] + gl, g["zc"] - gh / 2, g["zc"] + gh / 2)
    pw, pl, ph = M.PWR_SW_PLUNGER
    plunger = box(g["X"] - pw / 2, g["X"] + pw / 2, g["guide_end"], g["tip"], g["zc"] - ph / 2, g["zc"] + ph / 2)
    return body, plunger


def button_cap(M, m, fit=None):
    """fit: socket clearance per side (default M.PWR_CAP_SOCKET_FIT); the fab pack also writes +0.1 / +0.2 mm variants.
    round printed button, released position: solid face with the plunger socket, hollow rear round the bushing, flange"""
    g = switch_geom(M, m)
    rear = g["t_flange"] + M.PWR_CAP_FLANGE_T
    cap = back(g, g["X"], g["zc"], M.PWR_CAP_RECESS, rear, M.PWR_CAP_D / 2)
    cap = fillet(cap.edges().filter_by(GeomType.CIRCLE).sort_by(Axis.Y)[-1], 0.5)
    cap += flange_profile(M, g, g["t_flange"], rear)
    hw, hh = M.PWR_CAP_HOLLOW
    hollow = box(g["X"] - hw / 2, g["X"] + hw / 2, g["yf"] - rear - 1, g["yf"] - g["t_hollow"], g["zc"] - hh / 2, g["zc"] + hh / 2)
    cap -= fillet(hollow.edges().filter_by(Axis.Y), 0.5)
    pw, _, ph = M.PWR_SW_PLUNGER
    c = M.PWR_CAP_SOCKET_FIT if fit is None else fit
    cap -= box(g["X"] - pw / 2 - c, g["X"] + pw / 2 + c, g["yf"] - g["t_hollow"] - 0.01, g["tip"], g["zc"] - ph / 2 - c, g["zc"] + ph / 2 + c)
    return cap


def dish(M, m):
    """the finger dish: an ellipse on the wall face sloping down to the bore"""
    g = switch_geom(M, m)

    def at(t):
        return Plane(origin=(g["X"], g["yf"] - t, g["zc"]), x_dir=(1, 0, 0), z_dir=(0, -1, 0))
    a, b, r, d = M.PWR_DISH[0] / 2, M.PWR_DISH[1] / 2, M.PWR_BORE_D / 2, M.PWR_DISH_D
    face = Wire([Edge.make_ellipse(a, b, at(0.0))])
    cone = Solid.make_loft([face, Wire([Edge.make_circle(r, at(d))])], True)
    return cone + extrude(Face(face), amount=1.0, dir=(0, 1, 0))


# ---------------------------------------------------------------- receiver pocket
def rx_geom(M, m):
    L = m.L
    face = m.case_box[2]                                                    # right outer wall face
    half = M.RX_SLOT_W / 2
    outer = half + M.RX_SLOT_WALL
    yc = m.BH - (M.RX_SLOT_FROM_BACK + outer)
    floor = L["floor_top"] - M.RX_SLOT_RECESS
    top = floor + M.RX_SLOT_H
    z0 = floor + (M.RX_SLOT_H - M.RX_T) / 2                                 # dongle's shell bottom when seated
    return dict(face=face, yc=yc, half=half, outer=outer, floor=floor, top=top, end=face - M.RX_SLOT_DEPTH, z0=z0,
                dimple_x=face - M.RX_DIMPLE_FROM_TAIL, dimple_z=z0 + M.RX_DIMPLE_Z)


def receiver_shape(M, m):
    """the receiver (cad/receiver on branch wireless-receiver) seated plug first, tail flush with the wall: envelope with the
    shell, the bare plug, the latch dimple on the +Y side and the fingernail groove"""
    g = rx_geom(M, m)
    tail = g["face"]
    shell0 = tail - (M.RX_L - M.RX_NOSE)
    yc, z0 = g["yc"], g["z0"]
    s = box(shell0, tail, yc - M.RX_W / 2, yc + M.RX_W / 2, z0, z0 + M.RX_T)
    s = fillet(s.edges().filter_by(Axis.X), 0.6)
    pw, ph = M.RX_PLUG
    s += box(tail - M.RX_L, shell0, yc - pw / 2, yc + pw / 2, z0 + M.RX_PLUG_Z - ph / 2, z0 + M.RX_PLUG_Z + ph / 2)
    r = M.RX_DIMPLE_R
    s -= Sphere(r).moved(Location((g["dimple_x"], yc + M.RX_W / 2 + (r - M.RX_DIMPLE_DEPTH), g["dimple_z"])))
    s -= box(tail - 2.0, tail - 1.0, yc - 5, yc + 5, z0 + M.RX_T - 0.6, z0 + M.RX_T + 1)
    return s


def latch_zone(M, m):
    """box round the cantilever arm and its bump (the part of the case that flexes)"""
    g = rx_geom(M, m)
    y0 = g["yc"] + g["half"]
    return box(g["face"] - M.RX_LATCH_L, g["face"] + 1, y0 - M.RX_LATCH_BUMP - 0.001, y0 + M.RX_LATCH_T + 0.001,
               m.L["floor_bot"] - 1, g["top"] - M.RX_LATCH_SLIT / 3)


def rx_slits(M, m):
    """plan rectangles (x0, x1, y0, y1) of the slits through the floor that free the latch arm"""
    g = rx_geom(M, m)
    y0 = g["yc"] + g["half"]
    x0 = g["face"] - M.RX_LATCH_L
    s = M.RX_LATCH_SLIT
    return [(x0, g["face"] + 1, y0 - s, y0), (x0, g["face"] + 1, y0 + M.RX_LATCH_T, y0 + M.RX_LATCH_T + s)]


def rx_cut_and_add(M, m, case):
    g = rx_geom(M, m)
    L = m.L
    face, yc, half, outer = g["face"], g["yc"], g["half"], g["outer"]
    inner = face - M.CASE_WALL
    ft, floor, top, end = L["floor_top"], g["floor"], g["top"], g["end"]
    # side walls and end stop, up to the slot top (no roof: the switch posts are just above)
    for sy in (-1, 1):
        a, b = sorted((yc + sy * half, yc + sy * outer))
        case += box(end - M.RX_SLOT_WALL, inner + 0.05, a, b, ft - 0.05, top)
    case += box(end - M.RX_SLOT_WALL, end, yc - outer, yc + outer, ft - 0.05, top)
    # floor recess, mouth through the side wall, finger scoop over the dongle's fingernail groove
    case -= box(end, inner + 0.05, yc - half, yc + half, floor, ft + 0.01)
    case -= box(inner - 0.5, face + 1, yc - half, yc + half, floor, top)
    sc = box(face - M.RX_SCOOP_D, face + 1, yc - M.RX_SCOOP_W / 2, yc + M.RX_SCOOP_W / 2, top - 0.5, top + M.RX_SCOOP_H)
    case -= fillet([e for e in sc.edges().filter_by(Axis.X) if e.center().Z > top], 1.5)
    # latch: free a cantilever arm in the +Y wall (slits through the floor on both sides, one above, tip at the face)
    s = M.RX_LATCH_SLIT
    for x0, x1, y0, y1 in rx_slits(M, m):
        top_of = floor if y0 < yc + half else top
        case -= box(x0, x1, y0, y1, L["floor_bot"] - 1, top_of)
    arm_top = top - s / 3
    case -= box(inner - 0.3, face + 1, yc + half - 0.001, yc + half + M.RX_LATCH_T + s, arm_top, top + s / 3)
    x, y, b = g["dimple_x"], yc + half, M.RX_LATCH_BUMP
    zb = g["dimple_z"]
    case += prism([(x - 0.2 - b, y + 0.02), (x - 0.2, y - b), (x + 0.2, y - b), (x + 0.2 + b, y + 0.02)],
                  zb - M.RX_LATCH_BUMP_H / 2, zb + M.RX_LATCH_BUMP_H / 2)
    # crush ribs on the other wall
    for d in M.RX_RIB_AT:
        case += box(face - d - 0.5, face - d + 0.5, yc - half - 0.02, yc - half + M.RX_RIB, floor, floor + M.RX_SLOT_H * 0.8)
    return case


# ---------------------------------------------------------------- cell bay
def batt_geom(M, m):
    X, Y = key_xy(m, M.BATT_AT)
    hl, hw = M.BATT_L / 2 + M.BATT_FIT, M.BATT_W / 2 + M.BATT_FIT
    t = M.BATT_RIB_T
    return dict(X=X, Y=Y, x0=X - hl, x1=X + hl, y0=Y - hw, y1=Y + hw, ox0=X - hl - t, ox1=X + hl + t, oy0=Y - hw - t,
                oy1=Y + hw + t, z0=m.L["floor_top"], z1=m.L["floor_top"] + M.BATT_T,
                gap_y=Y - hw + M.BATT_EXIT_FROM_FRONT)


def cell_shape(M, m):
    g = batt_geom(M, m)
    c = box(g["X"] - M.BATT_L / 2, g["X"] + M.BATT_L / 2, g["Y"] - M.BATT_W / 2, g["Y"] + M.BATT_W / 2, g["z0"], g["z1"])
    return fillet(c.edges().filter_by(Axis.X), 1.0)


def wire_path(M, m):
    """plan points (CAD) of the cell's lead from the bay's exit gap round into the connector's mouth (faces the front)"""
    g = batt_geom(M, m)
    jx, jy = part_at(M, m, "J700")
    pts = [(g["x1"] - 2.0, g["gap_y"]), (g["ox1"] + 1.0, g["gap_y"])]
    pts += [key_xy(m, q) for q in M.BATT_WIRE_VIA]
    pts.append((jx, jy - M.BATT_CONN_BODY[1] / 2 - 1.5))
    return pts


def wire_shape(M, m):
    """the two leads as a square tube resting on the floor (for the clearance check)"""
    z0, d = m.L["floor_top"] + 0.05, M.BATT_WIRE_D
    pts = wire_path(M, m)
    out = None
    for (ax, ay), (bx, by) in zip(pts, pts[1:]):
        n = math.hypot(bx - ax, by - ay)
        px, py = -(by - ay) / n * d / 2, (bx - ax) / n * d / 2
        seg = prism([(ax + px, ay + py), (bx + px, by + py), (bx - px, by - py), (ax - px, ay - py)], z0, z0 + d / 2)
        seg += Cylinder(d / 2, d / 2, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(Location((bx, by, z0)))
        out = seg if out is None else out + seg
    return out


def wire_clips(M, m):
    """a pair of hooked posts the lead is pressed between, at the middle of the first BATT_WIRE_VIA segment (further on
    the lead is held by its plug)"""
    pts = wire_path(M, m)[2:4]
    z0 = m.L["floor_top"]
    gap = M.BATT_WIRE_D + 0.2
    out = []
    for (ax, ay), (bx, by) in zip(pts, pts[1:]):
        n = math.hypot(bx - ax, by - ay)
        ux, uy = (bx - ax) / n, (by - ay) / n
        cx, cy = (ax + bx) / 2, (ay + by) / 2
        for side in (-1, 1):
            def at(u, v):
                return (cx + ux * u - uy * v * side, cy + uy * u + ux * v * side)
            post = prism([at(-1.0, gap / 2), at(1.0, gap / 2), at(1.0, gap / 2 + 1.2), at(-1.0, gap / 2 + 1.2)], z0 - 0.05, z0 + 3.0)
            post += prism([at(-1.0, gap / 2 - 0.4), at(1.0, gap / 2 - 0.4), at(1.0, gap / 2 + 0.05), at(-1.0, gap / 2 + 0.05)],
                          z0 + 2.3, z0 + 3.0)
            out.append(post)
    return out


def batt_add(M, m, case):
    g = batt_geom(M, m)
    z0 = m.L["floor_top"] - 0.05
    h = m.L["floor_top"] + M.BATT_RIB_H
    ring = box(g["ox0"], g["ox1"], g["oy0"], g["oy1"], z0, h) - box(g["x0"], g["x1"], g["y0"], g["y1"], z0 - 1, h + 1)
    # exit gap in the right end rib (towards the connector); the front long rib is open in the middle (to push the cell out)
    ring -= box(g["x1"] - 0.5, g["ox1"] + 1, g["gap_y"] - M.BATT_EXIT_W / 2, g["gap_y"] + M.BATT_EXIT_W / 2, z0 - 1, h + 1)
    ring -= box(g["X"] - 8, g["X"] + 8, g["oy0"] - 1, g["y0"] + 0.5, z0 - 1, h + 1)
    case += ring
    # two lips over the front long edge: slide the cell under them, then lay it down
    zl = g["z1"] + M.BATT_LIP_GAP
    for x in (g["X"] - M.BATT_L / 3, g["X"] + M.BATT_L / 3):
        post = box(x - 4, x + 4, g["oy0"], g["y0"], z0, zl + 0.8)
        o = M.BATT_LIP
        v = [Vector(x - 4, g["y0"] + a, b) for a, b in ((-0.02, zl - 0.52), (0.5, zl), (o, zl), (o, zl + 0.8), (-0.02, zl + 0.8))]
        lip = extrude(Face(Wire([Edge.make_line(v[i], v[(i + 1) % len(v)]) for i in range(len(v))])), amount=8, dir=(1, 0, 0))
        case += post + lip
    for c in wire_clips(M, m):
        case += c
    return case


# ---------------------------------------------------------------- all case features
def case_features(M, m, case):
    g = switch_geom(M, m)
    L = m.L
    inner = g["yf"] - M.CASE_WALL
    # power button: a boss thickens the wall inward below the PCB, then dish, bore and the flange pocket are cut
    case += box(g["X"] - M.PWR_BOSS_HALF, g["X"] + M.PWR_BOSS_HALF, g["yf"] - M.PWR_BOSS_BACK, inner + 0.05, L["floor_top"] - 0.05,
                M.PWR_BOSS_TOP)
    case -= dish(M, m)
    case -= back(g, g["X"], g["zc"], M.PWR_DISH_D - 0.1, g["t_web"] + 0.01, M.PWR_BORE_D / 2)
    case -= flange_profile(M, g, g["t_web"], M.PWR_BOSS_BACK + 1, M.PWR_FLANGE_FIT)
    case = rx_cut_and_add(M, m, case)
    case = batt_add(M, m, case)
    return case


def keep_out_spans(M, m):
    """X ranges the lap joint of the split must stay out of"""
    s, b, r = switch_geom(M, m), batt_geom(M, m), rx_geom(M, m)
    return [(s["X"] - s["half"], s["X"] + s["half"]), (b["ox0"], b["ox1"]), (r["end"] - M.RX_SLOT_WALL, r["face"])]


def add_parts(M, m):
    """stand-ins and loose parts for the assembly: switch, button cap, cell connector, radio module, cell, receiver"""
    L = m.L
    body, plunger = switch_shapes(M, m)
    m.add("SW700", "power_sw", body + plunger, "part", ref="SW700")
    m.add("button cap", "button_cap", button_cap(M, m), "case")
    x, y = part_at(M, m, "J700")
    w, d, h = M.BATT_CONN_BODY
    m.add("J700", "batt_conn", box(x - w / 2, x + w / 2, y - d / 2, y + d / 2, L["pcb_bot"] - h, L["pcb_bot"]), "spacer", ref="J700")
    x, y = part_at(M, m, "U800")
    w, d, h = M.RADIO_BODY
    m.add("U800", "radio", box(x - w / 2, x + w / 2, y - d / 2, y + d / 2, L["pcb_bot"] - h, L["pcb_bot"]), "part", ref="U800")
    m.add("cell", "cell", cell_shape(M, m), "cell")
    m.add("receiver", "receiver", receiver_shape(M, m), "receiver")


def antenna_box(M, m):
    """the radio module's antenna end (it points to the front edge)"""
    x, y = part_at(M, m, "U800")
    w, d, h = M.RADIO_BODY
    return box(x - w / 2, x + w / 2, y - d / 2, y - d / 2 + M.RADIO_ANT_L, m.L["pcb_bot"] - h, m.L["pcb_bot"])
