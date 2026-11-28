"""The USB HS pair, scripted (called by route.py before the fanout vias, so everything else routes around it).

D+ / D- run  J1 (USB-C, back edge) -> ESD U303 -> two vias -> 125 mm on F.Cu over the In1 ground plane, coupled
(0.27 mm / 0.15 mm gap, ~90 ohm, tools/diffpair.py) down the channel between key columns 7 and 8 -> two vias ->
B.Cu -> MCU pins 57 (D+) / 56 (D-) (0.25 mm necks at the 0.5 mm pin pitch).

No crossing anywhere: D+ leaves the connector through its B-row pad (north of the pad rows), D- through its A-row pad
(south), and the ESD (rotation 0) has D+ on its north pads and D- on its south pads.  The A / B row pads of each net
are tied by short jumpers in the 0.65 mm channel between the rows (D+ on B.Cu, D- on F.Cu: the pins are through-hole).
Intra-pair skew is trimmed with one meander at the end.
"""
import math

W, GAP, NECK = 0.27, 0.15, 0.25
PITCH = W + GAP
X_RUN = 137.7                      # key-area x of the pair on F.Cu: the channel between columns 7 and 8 (standoff holes
                                   # at x 135.5 and the column-8 pegs at 139.7 bound it)
VIA_DX = (10.6, 8.7)               # via columns (D-, D+) east of the MCU's USB pins (pad centres): beyond the east-side parts;
                                   # D- via north of the run, D+ south of it.  Y_LEFT / X_VIA are derived from the pins in route()


def route(board, P, kxy, net, track, via, blocked):
    import pcbnew
    FCU, BCU = pcbnew.F_Cu, pcbnew.B_Cu
    FP = {f.GetReference(): f for f in board.GetFootprints()}

    def pad(ref, num):
        return kxy(FP[ref].FindPadByNumber(num).GetPosition())

    a6, a7, b6, b7 = (pad("J1", n) for n in ("A6", "A7", "B6", "B7"))
    e1, e3, e4, e6 = (pad("U303", n) for n in ("1", "3", "4", "6"))      # DM west, DP west, DP east, DM east
    p56, p57 = pad("U300", "56"), pad("U300", "57")
    assert FP["U303"].GetOrientationDegrees() % 360 == 0, "route_usb expects the ESD at rotation 0"
    assert e3[1] < e1[1] and e4[1] < e6[1], "ESD pin order (D+ north, D- south) changed"
    assert p56[1] < p57[1] and p56[0] > FP["U300"].GetPosition().x / 1e6 - 400, "MCU pin order"
    Y_LEFT = p56[1]
    X_VIA = (p56[0] + VIA_DX[0], p56[0] + VIA_DX[1])
    assert X_VIA[0] + 2.5 < X_RUN, ("MCU too far east for the USB channel", X_VIA)
    lengths = {"USB_DP": 0.0, "USB_DM": 0.0}

    def run(netname, layer, pts, w):
        track(netname, layer, pts, w)
        lengths[netname] += sum(math.dist(p, q) for p, q in zip(pts, pts[1:]))

    def chamfer(pts, c=0.6):
        """round the corners of a polyline with 45 degree cuts of size c (returns the new point list)"""
        out = [pts[0]]
        for p, q, r in zip(pts, pts[1:], pts[2:]):
            d1 = (q[0] - p[0], q[1] - p[1]); d2 = (r[0] - q[0], r[1] - q[1])
            l1, l2 = math.hypot(*d1), math.hypot(*d2)
            cc = min(c, l1 / 2, l2 / 2)
            out += [(q[0] - d1[0] / l1 * cc, q[1] - d1[1] / l1 * cc), (q[0] + d2[0] / l2 * cc, q[1] + d2[1] / l2 * cc)]
        out.append(pts[-1])
        return out

    # ---- CC2 first (it must get out before the pair boxes pad B5 in): B5 north on F.Cu, west through the gap between
    # the shell legs (y 0.6 .. 1.9), a via beside R302 pad 1, B.Cu into the pad
    b5 = pad("J1", "B5")
    r302 = pad("R302", "1")
    assert FP["R302"].FindPadByNumber("1").GetNetname() == "CC2"
    y_cc = 1.25
    via_pos = None
    for dx, dy in ((1.6, 0), (-1.6, 0), (0, -1.6), (0, 1.6), (1.6, -1.0), (1.6, 1.0), (2.2, 0)):
        vx, vy = r302[0] + dx, y_cc
        if blocked(pcbnew.SHAPE_CIRCLE(P(vx, vy), int(0.35e6)), (FCU, BCU), 0.2, net("CC2").GetNetCode()):
            continue
        via_pos = (vx, vy)
        break
    assert via_pos, "no via spot for CC2"
    track("CC2", FCU, chamfer([b5, (b5[0], y_cc), via_pos], 0.5), 0.2)
    via("CC2", *via_pos)
    track("CC2", BCU, [via_pos, (via_pos[0], r302[1]), r302] if abs(via_pos[0] - r302[0]) < 0.2 else [via_pos, (r302[0], via_pos[1]), r302], 0.2)
    # ---- connector: jumpers between the A and B row pads (through-hole pins: both layers)
    run("USB_DP", BCU, [a6, b6], NECK)
    jumper_dm = [a7, b7]
    track("USB_DM", FCU, jumper_dm, NECK)                                  # not counted: D- is the longer exit anyway
    # ---- connector -> ESD (B.Cu)
    y_n = 1.5
    run("USB_DP", BCU, chamfer([b6, (b6[0], y_n), (e3[0] - 1.7, y_n), (e3[0] - 1.7, e3[1]), e3], 0.7), W)
    run("USB_DM", BCU, chamfer([a7, (a7[0], e1[1]), e1], 0.7), W)
    # ---- through the ESD: its two D+ pads (3, 4) and two D- pads (1, 6) are separate pads of one net each: bridge them
    run("USB_DP", BCU, [e3, e4], W)
    run("USB_DM", BCU, [e1, e6], W)
    # ---- ESD -> F.Cu: vias just east of the east pads
    xv = e4[0] + 1.6
    for n_, e, y in (("USB_DP", e4, e4[1]), ("USB_DM", e6, e6[1])):
        run(n_, BCU, [e, (xv, y)], W)
        via(n_, xv, y)
    # ---- the long run on F.Cu: D- on the inner line (west), D+ on the outer (east)
    x_dm, x_dp = X_RUN - PITCH / 2, X_RUN + PITCH / 2
    y_dm, y_dp = Y_LEFT, Y_LEFT + PITCH
    C_IN = 0.8
    C_OUT = C_IN + PITCH * (2 - math.sqrt(2))            # the outer line of a coupled pair needs the larger 45-degree cut (constant gap)
    run("USB_DP", FCU, chamfer([(xv, e4[1]), (x_dp, e4[1]), (x_dp, y_dp), (X_VIA[0] + 2.0, y_dp)], C_OUT), W)
    dm_pts = chamfer([(xv, e6[1]), (x_dm, e6[1]), (x_dm, y_dm), (X_VIA[0] + 2.0, y_dm)], C_IN)

    def meander(pts, h, ys=(64.0, 70.0, 76.0), w=1.0):
        """insert one bump (west, height h, flat width w, 45-degree flanks) at each y in ys on the vertical run x = x_dm"""
        out = []
        for p_, q_ in zip(pts, pts[1:]):
            out.append(p_)
            if abs(p_[0] - x_dm) < 1e-6 and abs(q_[0] - x_dm) < 1e-6:
                for y in ys:
                    if p_[1] < y < q_[1]:
                        out += [(x_dm, y), (x_dm - h, y + h), (x_dm - h, y + h + w), (x_dm, y + 2 * h + w)]
        out.append(pts[-1])
        return out

    def plen(pts):
        return sum(math.dist(p_, q_) for p_, q_ in zip(pts, pts[1:]))

    # skew: the exact length of everything still to be drawn is computed first, then the meander height solved
    def free_via(x, y, netname):
        """nearest free via spot to (x, y) (0.2 mm steps, up to 4 mm): clear of every other net on both layers"""
        code = net(netname).GetNetCode()
        for r in [0.0] + [0.2 * k for k in range(1, 21)]:
            for ang in range(0, 360, 30) if r else (0,):
                vx, vy = x + r * math.cos(math.radians(ang)), y + r * math.sin(math.radians(ang))
                if not blocked(pcbnew.SHAPE_CIRCLE(P(vx, vy), int(0.35e6)), (FCU, BCU), 0.2, code):
                    return (vx, vy)
        raise AssertionError("no via spot for " + netname)
    vdm = free_via(X_VIA[0], y_dm - 0.7, "USB_DM")
    vdp = free_via(X_VIA[1], y_dp + 0.7, "USB_DP")
    dm_stub = [(X_VIA[0] + 2.0, y_dm), (X_VIA[0] + 0.7, y_dm), vdm]
    dp_stub = [(X_VIA[0] + 2.0, y_dp), (vdp[0] + 0.7, y_dp), vdp]
    # B.Cu from the via to the pin: full width (0.27 mm, gap 0.15 mm = 90 ohm) except the last 2 mm at the 0.5 mm pins
    y_a, y_b = p56[1], p56[1] + PITCH
    dm_neck = chamfer([vdm, (vdm[0] - 0.7, y_a), (p56[0] + 1.9, y_a)], 0.5)
    dp_neck = chamfer([vdp, (vdp[0] - 0.7, y_b), (p57[0] + 1.9, y_b)], 0.5)
    dm_pin = [(p56[0] + 1.9, y_a), p56]
    dp_pin = [(p57[0] + 1.9, y_b), (p57[0] + 1.0, p57[1]), p57]
    dp_total = lengths["USB_DP"] + plen(dp_stub) + plen(dp_neck) + plen(dp_pin)       # (D+'s F.Cu run is already drawn)
    h = 0.0
    for _ in range(200):
        pts = meander(dm_pts, h) if h > 0 else dm_pts
        dm_total = lengths["USB_DM"] + plen(pts) + plen(dm_stub) + plen(dm_neck) + plen(dm_pin)
        if abs(dp_total - dm_total) < 0.05:
            break
        h = max(0.0, h + 0.02 * (1 if dm_total < dp_total else -1))
    run("USB_DM", FCU, pts, W)
    # ---- near the MCU: D- via north of the run, D+ via south of it, then B.Cu west along the pin rows
    run("USB_DM", FCU, dm_stub, W)
    run("USB_DP", FCU, dp_stub, W)
    via("USB_DM", *vdm); via("USB_DP", *vdp)
    run("USB_DM", BCU, dm_neck, W)
    run("USB_DP", BCU, dp_neck, W)
    run("USB_DM", BCU, dm_pin, NECK)
    run("USB_DP", BCU, dp_pin, NECK)
    print("USB pair: D+ %.2f mm, D- %.2f mm (skew %.2f mm)" % (lengths["USB_DP"], lengths["USB_DM"],
                                                                  abs(lengths["USB_DP"] - lengths["USB_DM"])))
