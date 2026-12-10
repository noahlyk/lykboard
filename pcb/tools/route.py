#!/usr/bin/env python3
"""Route the board that tools/generate.py placed (4 copper layers, electronics under the keys).

    python3 tools/route.py [--in kicad/steno.kicad_pcb] [--out kicad/steno.kicad_pcb] [--passes 4] [--scripted-only]

Everything is regenerable: route.py starts from the unrouted board generate.py wrote (it deletes every track and via
except the GND rim stitching), then

 1. fanout: every SMD pad on GND gets a stub + via into the In1 ground plane, every pad on +3V3A a stub + via into the
    In2 supply plane (a via within reach is shared between neighbouring pads);
 2. the USB HS pair (scripted, tools/route_usb.py) over the In1 ground, locked;
 3. Freerouting (tools/fr_roundtrip.py: DSN -> jar on Java 25 -> SES) for every other net on F.Cu / B.Cu; GND, +3V3A
    and the USB pair are not routed by it (net classes Ground, Analog_3V3A, USB_HS are ignored);
 4. clean-up: dangling router vias dropped, zones refilled with island removal, ratsnest printed.
Check with DRC (kicad-cli pcb drc), tools/check_usb.py.
"""
import argparse, math, os, shutil, subprocess, sys
import pcbnew
from pcbnew import FromMM as mm, ToMM, VECTOR2I

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, HERE)
import led_sites as LS  # noqa: E402
ap = argparse.ArgumentParser()
ap.add_argument("--in", dest="src", default=os.path.join(ROOT, "kicad", "steno.kicad_pcb"))
ap.add_argument("--out", default=None, help="default: overwrite --in")
ap.add_argument("--passes", type=int, default=4)
ap.add_argument("--scripted-only", action="store_true")
ap.add_argument("--resume", action="store_true", help="continue routing an already routed board (--in): only Freerouting + clean-up")
ap.add_argument("--lock-existing", action="store_true", help="with --resume: Freerouting keeps every existing track and via fixed (a pre-routed stage)")
ap.add_argument("--no-usb", action="store_true", help="skip the scripted USB pair")
ap.add_argument("--work", default=os.path.expanduser("~/.cache/steno-fr"))
args = ap.parse_args()
OUT = args.out or args.src

VIA_D, VIA_DRILL = 0.6, 0.3
W_STUB = 0.25
CLR = 0.15                       # copper-to-copper clearance used for the placement checks
FCU, BCU = pcbnew.F_Cu, pcbnew.B_Cu

board = pcbnew.LoadBoard(args.src)
assert board.GetCopperLayerCount() == 4
FP = {f.GetReference(): f for f in board.GetFootprints()}
_u1 = FP["SW1"].GetPosition()                 # the switch footprint sits exactly on key 1's centre (the sensor is offset from it)
import json  # noqa: E402
layout = json.load(open(os.path.join(ROOT, "layout.json")))
KEYS = sorted(layout["keys"], key=lambda k: (k["row"], k["x"], k["y"]))
KX0, KY0 = ToMM(_u1.x) - KEYS[0]["x"], ToMM(_u1.y) - KEYS[0]["y"]


def P(x, y):
    return VECTOR2I(mm(KX0 + x), mm(KY0 + y))


def kxy(v):
    return ToMM(v.x) - KX0, ToMM(v.y) - KY0


def net(name):
    n = board.FindNet(name)
    assert n is not None and n.GetNetCode() > 0, name
    return n


def track(netname, layer, pts, w, locked=True):
    for (x1, y1), (x2, y2) in zip(pts, pts[1:]):
        if math.hypot(x2 - x1, y2 - y1) < 1e-4:
            continue
        t = pcbnew.PCB_TRACK(board)
        t.SetStart(P(x1, y1)); t.SetEnd(P(x2, y2))
        t.SetWidth(mm(w)); t.SetLayer(layer); t.SetNet(net(netname)); t.SetLocked(locked)
        board.Add(t)


def via(netname, x, y, locked=True, size=None):
    v = pcbnew.PCB_VIA(board)
    board.Add(v)
    v.SetViaType(pcbnew.VIATYPE_THROUGH)
    v.SetLayerPair(FCU, BCU)
    v.SetPosition(P(x, y))
    v.SetWidth(mm(size[0] if size else VIA_D)); v.SetDrill(mm(size[1] if size else VIA_DRILL))
    v.SetNet(net(netname)); v.SetLocked(locked)
    return v


# start from an unrouted board: keep only the GND rim stitching vias generate.py drew
for t in list([] if args.resume else board.GetTracks()):
    if not (t.Type() == pcbnew.PCB_VIA_T and t.GetNetname() == "GND") and not t.IsLocked():     # locked: brain_decap.py / qfn_fanout.py ran first
        board.Remove(t)
if not args.resume:                         # (removing items first makes pcbnew's Python layer return untyped objects)
    for z in list(board.Zones()):
        if z.GetIsRuleArea() and z.GetZoneName() != "mcu_escape":      # keep the DRC scope of the MCU exception
            board.Remove(z)


_ol = pcbnew.SHAPE_POLY_SET(); board.GetBoardPolygonOutlines(_ol, True)
CUTOUTS = []                                # bounding boxes of the board cut-outs (the LED windows), grown by the copper-to-edge rule
for _i in range(_ol.HoleCount(0)):
    _h = _ol.Hole(0, _i)
    _xs = [_h.CPoint(j).x for j in range(_h.PointCount())]; _ys = [_h.CPoint(j).y for j in range(_h.PointCount())]
    CUTOUTS.append((min(_xs) - mm(0.31), min(_ys) - mm(0.31), max(_xs) + mm(0.31), max(_ys) + mm(0.31)))
STANDOFF_POS = [f.GetPosition() for f in board.GetFootprints() if f.GetReference().startswith("H")]
STANDOFF_KEEP = 1.6                         # mm from a standoff centre: hole radius 1.1 + 0.5 mm of mask-covered land


def blocked(shape, layers, clr, skip_net):
    """True if `shape` comes closer than clr to copper of another net, a hole or a cut-out, or into a standoff keep-out"""
    bb = shape.BBox()
    for x0, y0, x1, y1 in CUTOUTS:
        if bb.GetLeft() < x1 and bb.GetRight() > x0 and bb.GetTop() < y1 and bb.GetBottom() > y0:
            return True
    for c in STANDOFF_POS:
        if bb.GetLeft() - mm(3) < c.x < bb.GetRight() + mm(3) and bb.GetTop() - mm(3) < c.y < bb.GetBottom() + mm(3):
            if isinstance(shape, pcbnew.SHAPE_CIRCLE):
                d = (shape.GetCenter() - c).EuclideanNorm() - shape.GetRadius()
            else:                                           # a track segment
                a_, b_ = shape.GetSeg().A, shape.GetSeg().B
                dx, dy = b_.x - a_.x, b_.y - a_.y
                t_ = max(0.0, min(1.0, ((c.x - a_.x) * dx + (c.y - a_.y) * dy) / (dx * dx + dy * dy or 1)))
                d = math.hypot(c.x - a_.x - t_ * dx, c.y - a_.y - t_ * dy) - shape.GetWidth() / 2
            if d < mm(STANDOFF_KEEP):
                return True
    bb.Inflate(mm(clr + 1.0))
    for f in board.GetFootprints():
        if not f.GetBoundingBox().Intersects(bb):
            continue
        for p in f.Pads():
            if p.GetNetCode() == skip_net and p.GetNetCode():
                continue
            for l in layers:
                if (p.IsOnLayer(l) or p.HasHole()) and p.GetEffectiveShape(l).Collide(shape, mm(clr)):
                    return True
    for t in board.GetTracks():
        if t.GetNetCode() == skip_net or not t.GetBoundingBox().Intersects(bb):
            continue
        for l in layers:
            if t.IsOnLayer(l) and t.GetEffectiveShape(l).Collide(shape, mm(clr)):
                return True
    return False


_edge = pcbnew.SHAPE_POLY_SET(); board.GetBoardPolygonOutlines(_edge, True)


def inside(x, y, d=1.2):
    return _edge.Contains(P(x, y)) and _edge.Outline(0).Distance(P(x, y), True) > mm(d)


def via_gap_ok(x, y, d=0.7):
    """True if no existing via has its centre within d mm of (x, y) (drilled hole to hole >= 0.25 mm)"""
    return all(math.dist((x, y), kxy(t.GetPosition())) > d for t in board.GetTracks() if t.Type() == pcbnew.PCB_VIA_T)


# ================================================================ 1. FANOUT VIAS (GND -> In1, +3V3A -> In2)
def fanout(netname, w=W_STUB):
    code = net(netname).GetNetCode()
    done = shared = failed = 0
    pads = [p for f in board.GetFootprints() for p in f.Pads()
            if p.GetNetCode() == code and not p.HasHole() and p.IsOnLayer(BCU) and not (netname == "GND" and f.GetReference().startswith("TP")) and f.GetReference() != "U400"]     # U400: the exposed pad has its own vias
    for p in pads:
        pxy = kxy(p.GetPosition())
        if p.GetParentFootprint().GetReference() in ("J2",):
            continue
        # a via of this net already near: share it (short straight stub)
        ok = False
        for t in list(board.GetTracks()):
            if t.Type() != pcbnew.PCB_VIA_T or t.GetNetCode() != code:
                continue
            vx, vy = kxy(t.GetPosition())
            if math.dist(pxy, (vx, vy)) <= 2.4 and not blocked(
                    pcbnew.SHAPE_SEGMENT(p.GetPosition(), t.GetPosition(), mm(w)), (BCU,), CLR, code):
                track(netname, BCU, [pxy, (vx, vy)], w)
                ok = True; shared += 1
                break
        if ok:
            continue
        placed = False
        for r in (0.9, 1.15, 1.4, 1.7, 2.0, 2.4):
            for ang in range(0, 360, 20):
                vx, vy = pxy[0] + r * math.cos(math.radians(ang)), pxy[1] + r * math.sin(math.radians(ang))
                if not inside(vx, vy) or not via_gap_ok(vx, vy):
                    continue
                circ = pcbnew.SHAPE_CIRCLE(P(vx, vy), mm(VIA_D / 2))
                seg = pcbnew.SHAPE_SEGMENT(p.GetPosition(), P(vx, vy), mm(w))
                if blocked(circ, (FCU, BCU), CLR + 0.05, code) or blocked(seg, (BCU,), CLR, code):
                    continue
                track(netname, BCU, [pxy, (vx, vy)], w)
                via(netname, vx, vy)
                placed = True; done += 1
                break
            if placed:
                break
        if not placed and netname == "GND":           # relaxed second attempt: 0.4 / 0.2 via, 0.15 stub, clearance 0.15 (the house spec)
            for r in (0.8, 1.0, 1.2, 1.5, 1.8, 2.2, 2.8):
                for ang in range(0, 360, 15):
                    vx, vy = pxy[0] + r * math.cos(math.radians(ang)), pxy[1] + r * math.sin(math.radians(ang))
                    if not inside(vx, vy) or not via_gap_ok(vx, vy, 0.6):
                        continue
                    circ = pcbnew.SHAPE_CIRCLE(P(vx, vy), mm(0.25))
                    seg = pcbnew.SHAPE_SEGMENT(p.GetPosition(), P(vx, vy), mm(0.15))
                    if blocked(circ, (FCU, BCU), 0.15, code) or blocked(seg, (BCU,), 0.15, code):
                        continue
                    track(netname, BCU, [pxy, (vx, vy)], 0.15)
                    v_ = via(netname, vx, vy, size=(0.5, 0.3))
                    placed = True; done += 1
                    break
                if placed:
                    break
        if not placed:
            failed += 1
            print("  no via spot for %s pad %s of %s" % (netname, p.GetNumber(), p.GetParentFootprint().GetReference()))
    print("fanout %-6s: %3d new vias, %3d shared, %d failed (%d pads)" % (netname, done, shared, failed, len(pads)), flush=True)


# ================================================================ 2. USB HS PAIR
if not args.no_usb and not args.resume:
    import route_usb
    route_usb.route(board, P, kxy, net, track, via, blocked)

def led_local():
    """every LED's 5 V pad to its own 100 nF (generate.py put it beside the pad): the autorouter then only joins the caps"""
    n_ok = n = 0
    code = net("LED_5V").GetNetCode()
    for ref, f in FP.items():
        if not ref.startswith("LED"):
            continue
        a_ = f.FindPadByNumber("3")
        c = FP.get("C%d" % (600 + int(ref[3:])))
        n += 1
        b_ = c.FindPadByNumber("1")
        pa, pb = kxy(a_.GetPosition()), kxy(b_.GetPosition())
        if not blocked(pcbnew.SHAPE_SEGMENT(a_.GetPosition(), b_.GetPosition(), mm(0.4)), (BCU,), CLR, code):
            track("LED_5V", BCU, [pa, pb], 0.4)
            n_ok += 1
    print("LED_5V pad -> cap: %d of %d drawn" % (n_ok, n), flush=True)
    rails(code)


RAIL_DY = 2.50                    # rail north of its row's LED centres (mm): clear of the cut-outs, standoffs and J1's shell stakes
RAIL_W = 0.5
TRUNK_X = (57.87, 173.61)         # column gaps 3 / 4 and 9 / 10: no standoff or switch hole in them


def rails(code):
    """the 5 V distribution, scripted: one F.Cu rail per key row just north of its LEDs (over the solid In1 ground, so the
    LEDs' pulsed current returns right under it), two vertical trunks, and from every LED capacitor a short B.Cu stub north
    into a via on the rail.  The thumb LEDs (tilted, off the rows) are left to the router."""
    rows = {}
    by_n = {i + 1: k for i, k in enumerate(KEYS)}
    for ref in FP:
        if ref.startswith("LED") and not by_n[int(ref[3:])]["rot"]:
            k = by_n[int(ref[3:])]
            rows.setdefault(round(k["y"], 2), []).append((k, FP["C%d" % (600 + int(ref[3:]))]))
    miss = []
    ys = []
    for ky in sorted(rows):
        y = ky - LS.LED_DY - RAIL_DY
        ys.append(y)
        taps = []
        for k, cap in rows[ky]:
            p = cap.FindPadByNumber("1")
            px, py = kxy(p.GetPosition())
            seg = pcbnew.SHAPE_SEGMENT(p.GetPosition(), P(px, y), mm(0.3))
            disc = pcbnew.SHAPE_CIRCLE(P(px, y), mm(0.3))
            if blocked(seg, (BCU,), 0.2, code) or blocked(disc, (FCU, BCU), 0.2, code):
                miss.append(k["id"])
                continue
            track("LED_5V", BCU, [(px, py), (px, y)], 0.3)
            via("LED_5V", px, y)
            taps.append(px)
        # one rail per row; row 6 has a gap in the middle (MCU, thumbs): two pieces, each reaching a trunk
        groups = [sorted(taps)] if max(b - a for a, b in zip(sorted(taps), sorted(taps)[1:])) < 40 else \
            [sorted(t for t in taps if t < 115), sorted(t for t in taps if t > 115)]
        for g in groups:
            x0, x1 = g[0], g[-1]
            for tx in TRUNK_X:
                if (len(groups) == 1) or (x0 < 115) == (tx < 115):
                    x0, x1 = min(x0, tx), max(x1, tx)
            pts = sorted(set(g + [t for t in TRUNK_X if x0 <= t <= x1] + [x0, x1]))
            for a_, b_ in zip(pts, pts[1:]):
                if blocked(pcbnew.SHAPE_SEGMENT(P(a_, y), P(b_, y), mm(RAIL_W)), (FCU,), CLR, code):
                    print("  LED_5V rail open at y %.2f x %.1f .. %.1f (USB pair / J1: the two trunks feed the halves)" % (y, a_, b_))
                    continue
                track("LED_5V", FCU, [(a_, y), (b_, y)], RAIL_W)
    for tx in TRUNK_X:
        for a_, b_ in zip(ys, ys[1:]):
            if blocked(pcbnew.SHAPE_SEGMENT(P(tx, a_), P(tx, b_), mm(RAIL_W)), (FCU,), CLR, code):
                print("  LED_5V trunk blocked at x %.2f y %.1f .. %.1f" % (tx, a_, b_))
                continue
            track("LED_5V", FCU, [(tx, a_), (tx, b_)], RAIL_W)
    print("LED_5V rails: %d rows, taps missing at %s" % (len(ys), ", ".join(miss) or "none"), flush=True)


# ================================================================ 2b. MCU PIN FAN-OUT
# The 0.5 mm-pitch pins cannot all escape sideways on one layer: every signal pin gets a short stub and a small via,
# staggered in four rows (pitch 2 mm between vias of one row), which drops the line onto F.Cu (empty there).
FAN_PREFIX = ("MUX", "SCAN_STROBE", "SWDIO", "SWCLK", "UART_", "USB_FS_", "BRAIN_", "HOST_IRQ", "LED_")
FAN_VIA, FAN_DRILL = 0.5, 0.3


def mcu_fanout():
    mcu = FP["U300"]
    c = kxy(mcu.GetPosition())
    pads = [p for p in mcu.Pads() if p.GetNetname().startswith(FAN_PREFIX) and not p.GetNetname().endswith("_PAD")]
    sides = {}
    for p in pads:
        x, y = kxy(p.GetPosition())
        dx, dy = x - c[0], y - c[1]
        d = (1 if dx > 0 else -1, 0) if abs(dx) > abs(dy) else (0, 1 if dy > 0 else -1)
        sides.setdefault(d, []).append((p, (x, y)))
    n_ok = n_fail = 0
    for d, lst in sides.items():
        lst.sort(key=lambda t: t[1][1] if d[0] else t[1][0])
        for k, (p, (x, y)) in enumerate(lst):
            code = p.GetNetCode()
            half = ToMM(p.GetSize().x if d[0] else p.GetSize().y) / 2
            ex, ey = x + d[0] * half, y + d[1] * half                      # outer end of the pad
            placed = False
            for attempt, (clr_v, clr_s, w_s) in enumerate(((CLR + 0.05, CLR, 0.2), (0.18, 0.15, 0.15))):     # relaxed on the 2nd try (never below the 0.15 house spec)
                if placed:
                    break
                for row in ([(k + i) % 4 for i in range(4)] if attempt == 0 else range(6)):
                    for lat in ((0.0,) if attempt == 0 else (0.0, 0.25, -0.25)):         # 2nd try: also shifted sideways
                        dist = 0.7 + 0.9 * row
                        vx, vy = ex + d[0] * dist + d[1] * lat, ey + d[1] * dist + d[0] * lat
                        circ = pcbnew.SHAPE_CIRCLE(P(vx, vy), mm(FAN_VIA / 2))
                        seg = pcbnew.SHAPE_SEGMENT(P(x, y), P(vx, vy), mm(w_s))
                        if blocked(circ, (FCU, BCU), clr_v, code) or blocked(seg, (BCU,), clr_s, code):
                            continue
                        track(p.GetNetname(), BCU, [(x - d[0] * (half - 0.35), y - d[1] * (half - 0.35)), (vx, vy)], w_s)
                        v = via(p.GetNetname(), vx, vy)
                        v.SetWidth(mm(FAN_VIA)); v.SetDrill(mm(FAN_DRILL))
                        placed = True
                        break
                    if placed:
                        break
            # no room outward (an LED window or a part in the way): the via goes inward, under the LQFP's body
            for row in range(7):
                if placed:
                    break
                for lat in (0.0, 0.2, -0.2, 0.4, -0.4):
                    dist = 2 * half + 0.55 + 0.7 * ((row + k) % 7)
                    vx, vy = ex - d[0] * dist + d[1] * lat, ey - d[1] * dist + d[0] * lat
                    circ = pcbnew.SHAPE_CIRCLE(P(vx, vy), mm(FAN_VIA / 2))
                    seg = pcbnew.SHAPE_SEGMENT(P(x, y), P(vx, vy), mm(0.15))
                    if blocked(circ, (FCU, BCU), 0.18, code) or blocked(seg, (BCU,), 0.15, code) or not via_gap_ok(vx, vy, 0.6):
                        continue
                    track(p.GetNetname(), BCU, [(x - d[0] * (half - 0.35), y - d[1] * (half - 0.35)), (vx, vy)], 0.15)
                    v = via(p.GetNetname(), vx, vy)
                    v.SetWidth(mm(FAN_VIA)); v.SetDrill(mm(FAN_DRILL))
                    placed = True
                    break
            n_ok += placed
            n_fail += not placed
            if not placed:
                print("  no fan-out spot for MCU pin %s (%s)" % (p.GetNumber(), p.GetNetname()))
    print("MCU fan-out: %d pins with a via, %d left to the router" % (n_ok, n_fail), flush=True)



def mcu_local():
    """every MCU supply / regulator capacitor straight to its pin (45 degrees then straight, or straight then 45), before
    anything can wall the pin or the capacitor in"""
    mcu = FP["U300"]
    n = ok = 0
    for ref in ("C310", "C311", "C312", "C313", "C314", "C315", "C316", "C319", "C320", "C321", "C322", "C324", "C325",
                "C317", "C318", "C326", "R330"):
        c = FP[ref].FindPadByNumber("1")
        code = c.GetNetCode()
        cx, cy = kxy(c.GetPosition())
        pins = sorted((math.dist(kxy(p.GetPosition()), (cx, cy)), p.GetNumber(), p) for p in mcu.Pads() if p.GetNetCode() == code)
        if not pins:
            continue
        n += 1
        for d, num, p in pins[:2]:
            if d > 7.0:
                break
            px, py = kxy(p.GetPosition())
            mx_, my_ = kxy(mcu.GetPosition())
            half = ToMM(max(p.GetSize().x, p.GetSize().y)) / 2
            if abs(px - mx_) > abs(py - my_):
                ex, ey = px + math.copysign(half + 0.2, px - mx_), py
            else:
                ex, ey = px, py + math.copysign(half + 0.2, py - my_)
            dx, dy = cx - ex, cy - ey
            m = min(abs(dx), abs(dy))
            diag = (math.copysign(m, dx), math.copysign(m, dy))
            done = False
            for w in (0.25, 0.15):
                for mid in ((ex + diag[0], ey + diag[1]), (cx - diag[0], cy - diag[1])):
                    pts = [(px, py), (ex, ey), mid, (cx, cy)]
                    segs = [(u_, v_) for u_, v_ in zip(pts, pts[1:]) if math.dist(u_, v_) > 1e-3]
                    if not any(blocked(pcbnew.SHAPE_SEGMENT(P(*u_), P(*v_), mm(w)), (BCU,), CLR if w > 0.2 else 0.13, code) for u_, v_ in segs):
                        track(c.GetNetname(), BCU, pts, w)
                        done = True
                        break
                if done:
                    break
            if done:
                ok += 1
                break
        else:
            print("  %s (%s): not drawn" % (ref, c.GetNetname()))
    print("MCU capacitor -> pin: %d of %d drawn" % (ok, n), flush=True)


if not args.resume:
    mcu_local()
    mcu_fanout()          # before the plane fan-out: a GND via beside a signal pin walls the pin in
    led_local()
    fanout("+3V3A")
    fanout("GND")

# ---- 2a. GND islands on In2 under the B.Cu pieces of the USB pair: In2 is the +3V3A plane, and the pair's return current
# must not flow in the analog supply.  Each island is a GND zone on In2 (priority above the +3V3A plane) tied to the In1
# ground plane by a via; tools/check_usb.py requires the pair to run over filled GND.
if not args.no_usb and not args.resume:
    ISL = pcbnew.SHAPE_POLY_SET()
    for t in board.GetTracks():
        if t.Type() == pcbnew.PCB_TRACE_T and t.GetLayer() == BCU and t.GetNetname() in ("USB_DP", "USB_DM", "USB_DP_J", "USB_DM_J"):
            t.TransformShapeToPolygon(ISL, BCU, mm(1.6), mm(0.01), pcbnew.ERROR_INSIDE)
    ISL.Simplify()
    for i in range(ISL.OutlineCount()):                  # one zone per island piece (a multi-outline append keeps only one)
        piece = pcbnew.SHAPE_POLY_SET()
        piece.AddOutline(ISL.Outline(i))
        gz = pcbnew.ZONE(board)
        gz.SetLayer(pcbnew.In2_Cu); gz.SetNet(net("GND")); gz.SetAssignedPriority(6)
        gz.SetLocalClearance(mm(0.3)); gz.SetMinThickness(mm(0.2))
        gz.SetPadConnection(pcbnew.ZONE_CONNECTION_FULL)
        gz.SetIslandRemovalMode(pcbnew.ISLAND_REMOVAL_MODE_NEVER)
        gz.Outline().Append(piece)
        board.Add(gz)
    # one GND via inside each island piece: nearest free spot to the piece's centre
    for i in range(ISL.OutlineCount()):
        o = ISL.Outline(i)
        xs = [ToMM(o.CPoint(j).x) - KX0 for j in range(o.PointCount())]
        ys = [ToMM(o.CPoint(j).y) - KY0 for j in range(o.PointCount())]
        cx0, cy0 = sum(xs) / len(xs), sum(ys) / len(ys)
        done = False
        for r in [0.0] + [0.4 * k for k in range(1, 25)]:
            for ang in range(0, 360, 20) if r else (0,):
                vx, vy = cx0 + r * math.cos(math.radians(ang)), cy0 + r * math.sin(math.radians(ang))
                if not ISL.Contains(P(vx, vy)) or not via_gap_ok(vx, vy):
                    continue
                if blocked(pcbnew.SHAPE_CIRCLE(P(vx, vy), mm(VIA_D / 2)), (FCU, BCU), CLR + 0.1, net("GND").GetNetCode()):
                    continue
                via("GND", vx, vy)
                done = True
                break
            if done:
                break
        print("USB GND island %d: %s" % (i + 1, "tied to In1 by a via" if done else "NO via spot"), flush=True)

# ================================================================ 3. FREEROUTING
if not args.scripted_only:          # keep-outs for an autorouter that does not know KiCad's rules; the Rust router needs none
    EDGE_KO = 0.75
    _in = pcbnew.SHAPE_POLY_SET(_edge); _in.Inflate(-mm(EDGE_KO), pcbnew.CORNER_STRATEGY_ROUND_ALL_CORNERS, mm(0.05))
    _band = pcbnew.SHAPE_POLY_SET(_edge); _band.BooleanSubtract(_in); _band.Simplify()
    for L in (FCU, BCU):                       # Freerouting does not know KiCad's copper-to-edge rule
        ek = pcbnew.ZONE(board)
        ek.SetIsRuleArea(True); ek.SetLayer(L)
        ek.SetDoNotAllowTracks(True); ek.SetDoNotAllowVias(False); ek.SetDoNotAllowPads(False)
        ek.SetDoNotAllowZoneFills(False); ek.SetDoNotAllowFootprints(False)
        ek.Outline().Append(_band)
        board.Add(ek)
    _full = pcbnew.SHAPE_POLY_SET(_edge)
    for L in (pcbnew.In1_Cu, pcbnew.In2_Cu):  # the inner layers are planes: no tracks (vias pass), Freerouting would route them
        ek = pcbnew.ZONE(board)
        ek.SetIsRuleArea(True); ek.SetLayer(L)
        ek.SetDoNotAllowTracks(True); ek.SetDoNotAllowVias(False); ek.SetDoNotAllowPads(False)
        ek.SetDoNotAllowZoneFills(False); ek.SetDoNotAllowFootprints(False)
        ek.Outline().Append(_full)
        board.Add(ek)
os.makedirs(args.work, exist_ok=True)
stage = os.path.join(args.work, "scripted.kicad_pcb")
board.Save(stage)
shutil.copy(os.path.splitext(args.src)[0] + ".kicad_pro", os.path.join(args.work, "scripted.kicad_pro"))
if args.scripted_only:
    print("scripted copper saved to", stage)
    sys.exit(0)
routed = os.path.join(args.work, "routed.kicad_pcb")
subprocess.run([sys.executable, os.path.join(HERE, "fr_roundtrip.py"), "--in", stage, "--out", routed,
                "--passes", str(args.passes)] + (["--resume"] if args.resume and not args.lock_existing else ["--keep-tracks"]), check=True)

# ================================================================ 4. CLEAN UP, SAVE
b = pcbnew.LoadBoard(routed)
_ends = {}
for t in b.GetTracks():
    if t.Type() == pcbnew.PCB_TRACE_T:
        for q in (t.GetStart(), t.GetEnd()):
            _ends.setdefault(t.GetNetCode(), []).append((q, t.GetLayer()))
dropped = 0
for v in [t for t in b.GetTracks() if t.Type() == pcbnew.PCB_VIA_T and not t.IsLocked()]:
    r = v.GetWidth(pcbnew.F_Cu) // 2
    lay = {L for q, L in _ends.get(v.GetNetCode(), []) if (q - v.GetPosition()).EuclideanNorm() <= r}
    lay |= {t.GetLayer() for t in b.GetTracks() if t.Type() == pcbnew.PCB_TRACE_T
            and t.GetNetCode() == v.GetNetCode() and t.HitTest(v.GetPosition(), int(r))}
    for p in [p for f in b.GetFootprints() for p in f.Pads() if p.GetNetCode() == v.GetNetCode() and p.HitTest(v.GetPosition())]:
        lay |= {L for L in (pcbnew.F_Cu, pcbnew.B_Cu) if p.IsOnLayer(L)}
    if len(lay) < 2:
        b.Remove(v); dropped += 1
print("dropped %d dangling router vias" % dropped)
narrow = 0
for t in b.GetTracks():                    # Freerouting necks tracks down at fine-pitch pins (0.1 mm): below the fab minimum
    if t.Type() == pcbnew.PCB_TRACE_T and t.GetWidth() < mm(0.13):
        t.SetWidth(mm(0.13)); narrow += 1
print("widened %d tracks below 0.13 mm" % narrow)
for z in list(b.Zones()):
    if z.GetIsRuleArea():
        b.Remove(z)
for z in b.Zones():
    z.SetIslandRemovalMode(pcbnew.ISLAND_REMOVAL_MODE_ALWAYS)
pcbnew.ZONE_FILLER(b).Fill(b.Zones())
b.Save(OUT)
if OUT != args.src:
    shutil.copy(os.path.splitext(args.src)[0] + ".kicad_pro", os.path.splitext(OUT)[0] + ".kicad_pro")
b = pcbnew.LoadBoard(OUT)
c = b.GetConnectivity(); c.RecalculateRatsnest()
print("saved %s: ratsnest (unconnected) %d" % (OUT, c.GetUnconnectedCount(False)))
