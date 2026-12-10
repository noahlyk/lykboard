"""The USB HS pair, scripted (called by route.py before the fanout vias, so everything else routes around it).

D+ / D- run  J1 (USB-C, back edge, between key columns 6 and 7) -> ESD U303 (below the shell, west of H22) -> the USB switch U304 (B.Cu) -> two vias ->
F.Cu over the In1 ground plane, coupled (0.27 mm / 0.15 mm gap, ~90 ohm, tools/diffpair.py) down the column gap, east
past the MCU and south -> two vias -> B.Cu -> MCU pins 57 (D+) / 56 (D-) on its east side.

No crossing anywhere: D+ leaves the connector through its B-row pad pair (jumper on B.Cu), D- through vias joined on
F.Cu; the ESD stands upright (D- west, D+ east, north pads in, south pads out); the switch uses channel "-" for D+ and
"+" for D- (the two are alike, FSUSB42 datasheet), so the pair passes straight through.  Intra-pair skew is trimmed
with meanders on the long vertical run.  The full-speed pins of the switch leave inward, under its body.
"""
import math

W, GAP, NECK = 0.27, 0.15, 0.25
NECK_C = 0.2                       # stubs at the connector's 0.5 mm pad pitch (0.3 mm pads)
VIA_PATH = 0.82                    # signal path through one F.Cu <-> B.Cu via (dielectrics between, as tools/check_usb.py counts it)
PITCH = W + GAP
SMALL = (0.5, 0.3)                 # 0.5 mm pad pitch: a 0.6 mm via leaves only 0.10 mm to the neighbouring stub
X_RUN = 116.9                      # key-area x of the pair on F.Cu: the gap between columns 6 and 7 (pegs at 112.0 / 119.5)
X_ROW = 113.0                     # key-area x of the B.Cu pair west of standoff H22 (R1C6's right peg ends at 112.0)
X_DOWN = 127.4                     # key-area x of the last southward piece, east of the MCU
Y_EAST = 95.2                      # key-area y of the eastward piece (north line), south of row 5's LED windows
TRIM = 2.0                          # mm: D+ measures this much shorter in tools/check_usb.py than the sum drawn here
MEANDER_Y = (42.0, 61.5, 80.5)     # where the shorter line's bumps go (between the key rows' hole lines)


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


def plen(pts):
    return sum(math.dist(p, q) for p, q in zip(pts, pts[1:]))


def route(board, P, kxy, net, track, via, blocked):
    import pcbnew
    FCU, BCU = pcbnew.F_Cu, pcbnew.B_Cu
    FP = {f.GetReference(): f for f in board.GetFootprints()}

    def pad(ref, num):
        return kxy(FP[ref].FindPadByNumber(num).GetPosition())

    a6, a7, b6, b7 = (pad("J1", n) for n in ("A6", "A7", "B6", "B7"))
    e1, e3, e4, e6 = (pad("U303", n) for n in ("1", "3", "4", "6"))      # DM west, DP west, DP east, DM east
    s3, s4, s6, s7, s8, s9 = (pad("U304", n) for n in ("3", "4", "6", "7", "8", "9"))
    p56, p57 = pad("U300", "56"), pad("U300", "57")
    assert e1[1] < e6[1] and e3[1] < e4[1] and e1[0] < e3[0] < a6[0], ("ESD pin order or place changed", e1, e3, e4, e6)
    assert s3[0] < s4[0] and s7[0] < s6[0] and s3[1] < s7[1], "USB switch orientation changed"
    assert p56[1] < p57[1] and p56[0] < X_DOWN - 2.5, "MCU pin order or place"
    lengths = {"USB_DP": 0.0, "USB_DM": 0.0, "USB_DP_J": 0.0, "USB_DM_J": 0.0}

    def run(netname, layer, pts, w):
        track(netname, layer, pts, w)
        lengths[netname] += plen(pts)

    # ---- connector -> ESD (B.Cu; D- joins its two pads on F.Cu)
    ux = {"B7": b7[0], "A6": a6[0], "A7": a7[0], "B6": b6[0]}
    assert ux["B7"] < ux["A6"] < ux["A7"] < ux["B6"], ("J1 data pad order changed", ux)
    y_via = a6[1] + 1.2                           # DM vias, 0.4 mm below the pad ends
    y_j = a6[1] + 1.75                            # DP jumper on B.Cu, below the vias
    run("USB_DM_J", BCU, [b7, (ux["B7"], y_via)], NECK_C)
    run("USB_DM_J", BCU, [a7, (ux["A7"], y_via)], NECK_C)
    via("USB_DM_J", ux["B7"], y_via, size=SMALL); via("USB_DM_J", ux["A7"], y_via, size=SMALL)
    run("USB_DM_J", FCU, [(ux["B7"], y_via), (ux["A7"], y_via)], W)
    # both lines run down WEST of standoff H22 (between it and R1C6's right peg), the ESD sits below it between the sensor rows
    x_a, x_b = X_ROW - PITCH / 2, X_ROW + PITCH / 2        # D- west, D+ east
    xm, ym = x_a - 0.12, y_via + 1.75                      # nudged west: 0.15 mm to the D+ line beside it
    run("USB_DM_J", FCU, chamfer([(ux["B7"], y_via), (x_a, y_via), (xm, ym)], 0.9), W)
    via("USB_DM_J", xm, ym, size=SMALL)
    # D+: jumper on B.Cu below the D- vias
    run("USB_DP_J", BCU, [a6, (ux["A6"], y_j)], NECK_C)
    run("USB_DP_J", BCU, [b6, (ux["B6"], y_j)], NECK_C)
    run("USB_DP_J", BCU, [(ux["A6"], y_j), (ux["B6"], y_j)], W)
    run("USB_DM_J", BCU, [(xm, ym), (x_a, ym + (x_a - xm)), (x_a, e1[1] - (e1[0] - x_a)), e1], W)
    run("USB_DP_J", BCU, chamfer([(ux["A6"], y_j), (x_b, y_j), (x_b, e3[1] - 1.9), (x_b + 0.8, e3[1] - 1.1), (e3[0] - 0.55, e3[1] - 1.1), (e3[0], e3[1] - 0.55), e3], 0.5), W)
    # ---- straight through the ESD (north pads -> south pads), then east along the gap above U304
    run("USB_DP_J", BCU, [e3, e4], W)
    run("USB_DM_J", BCU, [e1, e6], W)
    y_a, y_b = 15.8 + PITCH, 15.8                          # heading east the D+ line is the north one
    run("USB_DM_J", BCU, chamfer([e6, (e6[0], y_a), (s3[0], y_a), s3], 0.7), W)
    run("USB_DP_J", BCU, chamfer([e4, (e4[0], y_b - 0.9), (e4[0] + 0.9, y_b), (s4[0], y_b), s4], 0.5), W)
    # ---- switch -> vias (B.Cu)
    vdm0, vdp0 = (s7[0], s7[1] + 1.7), (s6[0] + 0.55, s6[1] + 1.7)
    run("USB_DM", BCU, [s7, vdm0], W)
    run("USB_DP", BCU, [s6, (s6[0], s6[1] + 0.95), (vdp0[0], s6[1] + 1.5), vdp0], W)     # the straight leg leaves the pad before it bends
    via("USB_DM", *vdm0); via("USB_DP", *vdp0)
    # the full-speed pins leave inward, under the body (the router takes them on from the vias)
    for n_, p_, v_ in (("USB_FS_DP", s8, (s8[0], s8[1] - 2.1)), ("USB_FS_DM", s9, (s9[0] - 0.35, s9[1] - 1.35))):
        track(n_, BCU, [p_, (p_[0], v_[1] + abs(p_[0] - v_[0])), v_], 0.2)
        via(n_, *v_, size=SMALL)
    # ---- the long run on F.Cu: D- on the west line, D+ on the east, down the column gap, east, then south again
    x_dm, x_dp = X_RUN - PITCH / 2, X_RUN + PITCH / 2
    y_dm, y_dp = Y_EAST + PITCH, Y_EAST                  # heading east the D+ line is the north one
    xs_dm, xs_dp = X_DOWN - PITCH / 2, X_DOWN + PITCH / 2   # heading south again D- is west
    C_IN = 0.8
    C_OUT = C_IN + PITCH * (2 - math.sqrt(2))            # the outer line of a coupled pair needs the larger 45-degree cut
    vdm = (X_DOWN - 0.75, p56[1] - 0.35)
    vdp = (xs_dp, p57[1] + 0.35)
    y0 = vdm0[1]
    head_dm = [vdm0, (vdm0[0], y0 + 1.2), (x_dm, y0 + 1.2 + (vdm0[0] - x_dm))]
    y_s = y0 + 1.2 + PITCH * math.sqrt(2) - (vdp0[0] - vdm0[0])      # the second diagonal one pitch beside the first
    head_dp = [vdp0, (vdp0[0], y_s), (x_dp, y_s + (vdp0[0] - x_dp))]

    def tail(x_v, y_h, x_s, v_, jog):
        pts = [(x_v, y_h - 6.0), (x_v, y_h), (x_s, y_h)]
        a = chamfer(pts, C_OUT if x_v < X_RUN else C_IN)         # turning east: the west line is the outer one
        b = chamfer([(x_v, y_h), (x_s, y_h), (x_s, v_[1])], C_IN if x_v < X_RUN else C_OUT)
        out = a[:-1] + b[1:-1]
        if jog:
            out += [(x_s, v_[1] - jog), v_]
        else:
            out += [v_]
        return out

    dm_run = head_dm + tail(x_dm, y_dm, xs_dm, vdm, xs_dm - vdm[0])
    dp_run = head_dp + tail(x_dp, y_dp, xs_dp, vdp, 0.0)
    # B.Cu from the via to the pin: full width (gap 0.15 = 90 ohm) except at the 0.5 mm pins
    dm_b = [vdm, (vdm[0] - (p56[1] - vdm[1]), p56[1]), (p56[0] + 1.2, p56[1]), p56]
    y_b = p56[1] + PITCH
    dp_b = [vdp, (vdp[0] - (vdp[1] - y_b), y_b), (p57[0] + 1.3, y_b), (p57[0] + 1.1, p57[1]), p57]

    def meander(pts, x, side, h, w=1.0):
        out = []
        for p_, q_ in zip(pts, pts[1:]):
            out.append(p_)
            if abs(p_[0] - x) < 1e-6 and abs(q_[0] - x) < 1e-6:
                for y in MEANDER_Y:
                    if p_[1] < y < q_[1] - 2 * h - w:
                        out += [(x, y), (x + side * h, y + h), (x + side * h, y + h + w), (x, y + 2 * h + w)]
        out.append(pts[-1])
        return out

    base_dm = lengths["USB_DM"] + lengths["USB_DM_J"] + 2 * VIA_PATH + plen(dm_b)      # D- crosses two more layer changes
    base_dp = lengths["USB_DP"] + lengths["USB_DP_J"] + plen(dp_b) - TRIM
    short = "USB_DM" if base_dm + plen(dm_run) < base_dp + plen(dp_run) else "USB_DP"
    diff = abs(base_dm + plen(dm_run) - base_dp - plen(dp_run))
    h, step = 0.0, 0.002
    cur = dm_run if short == "USB_DM" else dp_run
    x, side = (x_dm, -1) if short == "USB_DM" else (x_dp, 1)
    pts = cur
    while plen(pts) - plen(cur) < diff - 0.01 and h < 2.5:
        h += step
        pts = meander(cur, x, side, h)
    if short == "USB_DM":
        dm_run = pts
    else:
        dp_run = pts
    run("USB_DM", FCU, dm_run, W)
    run("USB_DP", FCU, dp_run, W)
    via("USB_DM", *vdm); via("USB_DP", *vdp)
    run("USB_DM", BCU, dm_b[:3], W)
    run("USB_DP", BCU, dp_b[:3], W)
    run("USB_DM", BCU, dm_b[2:], NECK)
    run("USB_DP", BCU, dp_b[2:], NECK)
    # TRIM: the part of the D+ / D- difference this script does not see (the connector tie-in); tools/check_usb.py measures
    # ---- return-current vias: a GND via within ~1 mm of every signal layer change (nearest free spot)
    gcode = net("GND").GetNetCode()
    spots = [(xm, ym), (ux["B7"], y_via), (ux["A7"], y_via), vdm0, vdp0, vdm, vdp]
    placed = []
    for sx, sy in spots:
        done = False
        for r in [0.9 + 0.1 * k for k in range(0, 18)]:
            for ang in range(0, 360, 20):
                gx, gy = sx + r * math.cos(math.radians(ang)), sy + r * math.sin(math.radians(ang))
                if min([math.dist((gx, gy), q) for q in placed] + [9]) > 0.9 \
                        and min([math.dist((gx, gy), kxy(t_.GetPosition())) for t_ in board.GetTracks() if t_.Type() == pcbnew.PCB_VIA_T] + [9]) > 0.75 \
                        and not blocked(pcbnew.SHAPE_CIRCLE(P(gx, gy), int(0.40e6)), (FCU, BCU), 0.2, gcode):
                    via("GND", gx, gy); placed.append((gx, gy)); done = True
                    break
            if done:
                break
        if not done:
            print("  no GND return via near (%.1f, %.1f)" % (sx, sy))
    dp = lengths["USB_DP"] + lengths["USB_DP_J"]
    dm = lengths["USB_DM"] + lengths["USB_DM_J"] + 2 * VIA_PATH
    print("USB pair: D+ %.2f mm, D- %.2f mm (skew %.2f mm, meander %.2f mm on %s)" % (dp, dm, abs(dp - dm), h, short))
