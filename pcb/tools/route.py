#!/usr/bin/env python3
"""Route the board that tools/generate.py placed (2 or 4 copper layers; the stackup is read from the board).

    python3 tools/route.py [--in kicad/steno.kicad_pcb] [--out kicad/steno.kicad_pcb] [--passes 6]
                           [--scripted-only]

Everything is regenerable: route.py starts from the unrouted board generate.py wrote (it deletes every track
and via except the GND rim stitching), draws the regular copper itself, hands the rest to Freerouting
(tools/fr_roundtrip.py: DSN -> jar on Java 25 -> SES) and cleans up.  Steps:

 1. Per key, fixed geometry in key-local coordinates (rotates with the thumb keys; asserted against the pads):
    sensor VDD -> 100 nF, sensor OUT -> 2.2 k round the west side, 2.2 k -> 22 nF (the SENSE node), one GND
    via per GND pad (sensor, 100 nF, 22 nF) into the GND plane, and +3V3A:
      4 layers: one via into the F.Cu +3V3A pour (In1/In2 are solid GND),
      2 layers: a 0.4 mm trunk per key column on the bottom at local x +3.0 (F.Cu is solid GND) with a
                spur to every key; the trunk runs up to the band in front of the strip.
 2. Sense lines of the 72 grid keys: from the 22 nF down to local y +6.6, west to a vertical lane left of
    the column (x -7.4 - pitch * k, lower rows outermost so nothing crosses), up to the band in front of the
    strip (y LANE_TOP).  Column 1 uses 0.15 mm lanes (the rim leaves less room).  The 4 thumb keys get
    their local wiring only; Freerouting connects their sense lines.
 3. USB HS pair (fixed geometry, width/gap from the USB_HS net class = tools/diffpair.py): USB-C A6/A7 ->
    ESD (flow-through, D+ reaches the ESD on F.Cu so D+/D- cross once without a stub) -> straight run over
    the two probe pads -> neck to the 0.5 mm MCU pins 56/57.  A6-B6 / A7-B7 jumpers 0.25 mm (one per layer).
 4. A GND via next to every GND pad in the back strip (pre-placed so the router keeps clear; GND is not routed).
 5. Freerouting for everything else (mux fan-in, select bus, mux outputs, MCU, power, thumbs).  F.Cu is kept
    out of the key area (rule area, removed again afterwards): on 2 layers the top is the analog return,
    on 4 layers it is the +3V3A pour (In1/In2 stay solid GND).
 6. Zones refilled with island removal, keepouts removed, ratsnest printed.  Check with DRC, check_usb.py.
"""
import argparse, json, math, os, subprocess, sys
import pcbnew
from pcbnew import FromMM as mm, ToMM, VECTOR2I

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
ap = argparse.ArgumentParser()
ap.add_argument("--in", dest="src", default=os.path.join(ROOT, "kicad", "steno.kicad_pcb"))
ap.add_argument("--out", default=None, help="default: overwrite --in")
ap.add_argument("--passes", type=int, default=6)
ap.add_argument("--scripted-only", action="store_true")
ap.add_argument("--work", default=os.path.expanduser("~/.cache/steno-fr"))
args = ap.parse_args()
OUT = args.out or args.src

# ================================================================ PARAMETERS
VIA_D, VIA_DRILL = 0.6, 0.3
W_LOCAL, W_PWR = 0.25, 0.3           # per-key signal / power stubs
W_LANE = 0.2                         # sense lanes (column 1: W_LANE1)
LANE_X0, LANE_PITCH = -7.4, 0.45     # key-local x of the innermost lane, lane pitch
W_LANE1, LANE_PITCH1 = 0.15, 0.30    # column 1 (between the 22 nF and the GND rim)
FEED_Y = 6.6                         # key-local y of the feed from the 22 nF to the lane
LANE_TOP = 7.0                       # key-area y where the scripted lanes / trunks end (band in front of the strip)
TRUNK_X, W_TRUNK = 3.0, 0.4          # 2-layer +3V3A trunk: key-local x, width
FCU_KEEPOUT_Y = 7.4                  # F.Cu is not routed below this key-area y (key area)
JUMPER_W = 0.25                      # A-B row jumpers in the USB-C (0.85 mm pin pitch)
NECK_W = 0.25                        # pair width at the 0.5 mm MCU pins

board = pcbnew.LoadBoard(args.src)
LAYERS = board.GetCopperLayerCount()
FCU, BCU = pcbnew.F_Cu, pcbnew.B_Cu
layout = json.load(open(os.path.join(ROOT, "layout.json")))
KEYS = sorted(layout["keys"], key=lambda k: (k["row"], k["x"], k["y"]))      # same order as generate.py
FP = {f.GetReference(): f for f in board.GetFootprints()}
# key-area origin: U1 sits on key 1's centre (SENSOR_OFFSET (0, 0) in generate.py)
_u1 = FP["U1"].GetPosition()
KX0, KY0 = ToMM(_u1.x) - KEYS[0]["x"], ToMM(_u1.y) - KEYS[0]["y"]


def P(x, y):
    return VECTOR2I(mm(KX0 + x), mm(KY0 + y))


def kxy(v):
    return ToMM(v.x) - KX0, ToMM(v.y) - KY0


def local(key, lx, ly):
    a = math.radians(key["rot"])
    return (key["x"] + lx * math.cos(a) - ly * math.sin(a), key["y"] + lx * math.sin(a) + ly * math.cos(a))


def net(name):
    n = board.FindNet(name)
    assert n is not None and n.GetNetCode() > 0, name
    return n


def track(netname, layer, pts, w):
    for (x1, y1), (x2, y2) in zip(pts, pts[1:]):
        if math.hypot(x2 - x1, y2 - y1) < 1e-4:
            continue
        t = pcbnew.PCB_TRACK(board)
        t.SetStart(P(x1, y1)); t.SetEnd(P(x2, y2))
        t.SetWidth(mm(w)); t.SetLayer(layer); t.SetNet(net(netname)); t.SetLocked(True)
        board.Add(t)


def via(netname, x, y):
    v = pcbnew.PCB_VIA(board)
    board.Add(v)
    v.SetViaType(pcbnew.VIATYPE_THROUGH)
    v.SetLayerPair(FCU, BCU)
    v.SetPosition(P(x, y))
    v.SetWidth(mm(VIA_D)); v.SetDrill(mm(VIA_DRILL))
    v.SetNet(net(netname)); v.SetLocked(True)
    return v


def pad_xy(ref, num):
    return kxy(FP[ref].FindPadByNumber(num).GetPosition())


# start from an unrouted board: keep only the GND rim stitching vias generate.py drew
for t in list(board.GetTracks()):
    if not (t.Type() == pcbnew.PCB_VIA_T and t.GetNetname() == "GND"):
        board.Remove(t)
for z in list(board.Zones()):
    if z.GetIsRuleArea():
        board.Remove(z)

# ================================================================ 1. PER-KEY LOCAL WIRING
# Key-local pads (generate.py): sensor 1 VDD (-0.938, 0.95), 2 OUT (-0.938, -0.95), 3 GND (0.938, 0);
# 0805 row at y 4.2 (pads at 3.25 / 5.15): 22 nF x -6.4 (GND top, SENSE bottom), 2.2 k x -3.2 (RAW top,
# SENSE bottom), 100 nF x 0 (+3V3A top, GND bottom).  Switch NPTH pegs at (+-5, 0).
LOCAL = [  # (net, width, points, via at the last point)
    ("+3V3A", W_PWR, [(-0.938, 0.95), (0.0, 1.9), (0.0, 3.25)], False),
    ("RAW", W_LOCAL, [(-0.938, -0.95), (-2.1, -0.95), (-2.1, 2.45), (-3.2, 3.288)], False),
    ("SENSE", W_LOCAL, [(-3.2, 5.112), (-6.4, 5.15)], False),
    ("GND", W_PWR, [(0.938, 0.0), (1.9, -0.75)], True),             # sensor
    ("GND", W_PWR, [(0.0, 5.15), (1.55, 5.15)], True),              # 100 nF
    ("GND", W_PWR, [(-6.4, 3.25), (-6.4, 2.1)], True),              # 22 nF
]
if LAYERS == 4:
    LOCAL.append(("+3V3A", W_PWR, [(0.0, 1.9), (0.85, 1.9)], True))  # into the F.Cu +3V3A pour
else:
    LOCAL.append(("+3V3A", W_PWR, [(0.0, 1.9), (TRUNK_X, 1.9)], False))  # spur to the column trunk


def check_local_pads(n, key):
    want = {("U%d" % n, "1"): (-0.938, 0.95), ("U%d" % n, "2"): (-0.938, -0.95), ("U%d" % n, "3"): (0.938, 0.0),
            ("C%d" % n, "1"): (0.0, 3.25), ("C%d" % n, "2"): (0.0, 5.15),
            ("R%d" % n, "1"): (-3.2, 3.288), ("R%d" % n, "2"): (-3.2, 5.112),
            ("C%d" % (100 + n), "1"): (-6.4, 3.25), ("C%d" % (100 + n), "2"): (-6.4, 5.15)}
    for (ref, pad), (lx, ly) in want.items():
        x, y = pad_xy(ref, pad)
        ex, ey = local(key, lx, ly)
        assert abs(x - ex) < 0.02 and abs(y - ey) < 0.02, (ref, pad, (x, y), (ex, ey))


for n, key in enumerate(KEYS, start=1):
    check_local_pads(n, key)
    for netname, w, pts, v in LOCAL:
        nn = {"RAW": "RAW_" + key["id"], "SENSE": "SENSE_" + key["id"]}.get(netname, netname)
        g = [local(key, *p) for p in pts]
        track(nn, BCU, g, w)
        if v:
            via(nn, *g[-1])

# ================================================================ 2. SENSE LANES (+ 2-layer +3V3A trunks)
columns = {}
for k in KEYS:
    if not k["rot"]:
        columns.setdefault(k["x"], []).append(k)
for c, (cx, ks) in enumerate(sorted(columns.items())):
    ks.sort(key=lambda k: k["y"])
    w, pitch = (W_LANE1, LANE_PITCH1) if c == 0 else (W_LANE, LANE_PITCH)
    for r, k in enumerate(ks):                      # top row innermost lane
        lx = LANE_X0 - pitch * r - (0.05 if c == 0 else 0.0)
        x0, y0 = local(k, -6.4, 5.15)
        track("SENSE_" + k["id"], BCU, [(x0, y0), (x0, k["y"] + FEED_Y), (cx + lx, k["y"] + FEED_Y),
                                       (cx + lx, LANE_TOP)], w)
    if LAYERS == 2:
        track("+3V3A", BCU, [(cx + TRUNK_X, LANE_TOP), (cx + TRUNK_X, ks[-1]["y"] + 1.9)], W_TRUNK)
if LAYERS == 2:                                    # thumb keys: a short trunk stub for the router to join
    for k in KEYS:
        if k["rot"]:
            track("+3V3A", BCU, [local(k, TRUNK_X, 1.9), local(k, TRUNK_X, -1.0)], W_TRUNK)

# ================================================================ 3. USB HS PAIR
cls = json.load(open(os.path.splitext(args.src)[0] + ".kicad_pro"))["net_settings"]["classes"]
USB = [c for c in cls if c["name"] == "USB_HS"][0]
UW, UG = USB["diff_pair_width"], USB["diff_pair_gap"]
a6, a7, b6, b7 = pad_xy("J1", "A6"), pad_xy("J1", "A7"), pad_xy("J1", "B6"), pad_xy("J1", "B7")
e1, e3, e4, e6 = pad_xy("U303", "1"), pad_xy("U303", "3"), pad_xy("U303", "4"), pad_xy("U303", "6")
e2, e5 = pad_xy("U303", "2"), pad_xy("U303", "5")
assert a6[0] < a7[0] and e1[0] < e3[0] and e4[0] > e6[0] and e1[1] < e6[1], "USB-C / ESD orientation changed"
m56, m57 = pad_xy("U300", "56"), pad_xy("U300", "57")
tp = {FP[r].Pads()[0].GetNetname(): kxy(FP[r].GetPosition()) for r in FP if r.startswith("TP")
      and FP[r].Pads()[0].GetNetname() in ("USB_DP", "USB_DM")}
DPY, DMY = tp["USB_DP"][1], tp["USB_DM"][1]
s = UW + UG
# connector -> ESD.  The A row has D+ west of D-, the ESD (flow-through, rot -90) D- west: D- runs on B.Cu,
# D+ leaves its THT pin on F.Cu, crosses over D- and drops to the ESD through one via just north of pin 3.
dp_via = (e3[0], e3[1] - 1.2)
_d0 = max(0.0, dp_via[1] - (e3[0] - a6[0]) - a6[1])        # straight drop, then 45 degrees
track("USB_DM", BCU, [a7, (a7[0], a7[1] + _d0), (e1[0], a7[1] + _d0 + (a7[0] - e1[0])), e1], UW)
track("USB_DP", FCU, [a6, (a6[0], a6[1] + _d0), dp_via], UW)
via("USB_DP", *dp_via)
track("USB_DP", BCU, [dp_via, e3], UW)
track("USB_DP", FCU, [a6, b6], JUMPER_W)              # A-B jumpers (cross each other: one per layer)
track("USB_DM", BCU, [a7, b7], JUMPER_W)
# ESD pins 2 (GND) and 5 (VBUS_RAW) sit between the lines: one via each
via("GND", e2[0], e2[1] - 1.1); track("GND", BCU, [e2, (e2[0], e2[1] - 1.1)], W_PWR)
_vy = min((e5[1] + 0.66 + DMY - UW / 2) / 2, DMY - UW / 2 - 0.5)   # VBUS via between pin 5 and the D- run
via("VBUS_RAW", e5[0], _vy); track("VBUS_RAW", BCU, [e5, (e5[0], _vy)], W_PWR)
# ESD -> MCU: south, then east on the probe-pad run (D+ north, as at the MCU), neck into pins 57 / 56
xp = min(m56[0], m57[0]) - 0.9                         # start of the neck (the toe ends ~0.85 west of the pad centre)
track("USB_DP", BCU, [e4, (e4[0], DPY), (xp - 0.6, DPY)], UW)
track("USB_DM", BCU, [e6, (e6[0], DMY), (xp - 0.6, DMY)], UW)
track("USB_DP", BCU, [(xp - 0.6, DPY), (xp, m57[1]), m57], NECK_W)
track("USB_DM", BCU, [(xp - 0.6, DMY), (xp, m56[1]), m56], NECK_W)

# ================================================================ 4. GND VIAS IN THE STRIP
GND = net("GND").GetNetCode()


def blocked(shape, layers, clr, skip_net):
    """True if `shape` comes closer than clr to copper of another net, a hole or the edge"""
    bb = shape.BBox()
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


strip_vias = 0
if True:
    _poly = pcbnew.SHAPE_POLY_SET(); board.GetBoardPolygonOutlines(_poly, True)
    for f in board.GetFootprints():
        for p in f.Pads():
            if p.GetNetCode() != GND or p.HasHole():
                continue
            px, py = kxy(p.GetPosition())
            if py > 4.0:                             # key area: done by the per-key wiring
                continue
            done = False
            for r in (1.0, 1.3, 1.6, 2.0, 2.5):
                for ang in range(0, 360, 30):
                    vx, vy = px + r * math.cos(math.radians(ang)), py + r * math.sin(math.radians(ang))
                    if not (_poly.Contains(P(vx, vy)) and _poly.Outline(0).Distance(P(vx, vy), True) > mm(1.5)):
                        continue
                    circ = pcbnew.SHAPE_CIRCLE(P(vx, vy), mm(VIA_D / 2))
                    seg = pcbnew.SHAPE_SEGMENT(p.GetPosition(), P(vx, vy), mm(W_PWR))
                    if blocked(circ, (FCU, BCU), 0.2, GND) or blocked(seg, (BCU,), 0.2, GND):
                        continue
                    track("GND", BCU, [(px, py), (vx, vy)], W_PWR)
                    via("GND", vx, vy)
                    strip_vias += 1
                    done = True
                    break
                if done:
                    break
print("strip GND vias:", strip_vias, flush=True)

# ================================================================ 5. FREEROUTING
# F.Cu keepout over the key area (tracks only; vias allowed) so the router leaves the top plane alone
ko = pcbnew.ZONE(board)
ko.SetIsRuleArea(True); ko.SetLayer(FCU)
ko.SetDoNotAllowTracks(True); ko.SetDoNotAllowVias(False); ko.SetDoNotAllowPads(False)
ko.SetDoNotAllowZoneFills(False); ko.SetDoNotAllowFootprints(False)
ol = ko.Outline(); ol.NewOutline()
for x, y in ((-5, FCU_KEEPOUT_Y), (245, FCU_KEEPOUT_Y), (245, 130), (-5, 130)):
    v = P(x, y); ol.Append(v.x, v.y)
board.Add(ko)
os.makedirs(args.work, exist_ok=True)
stage = os.path.join(args.work, "scripted.kicad_pcb")
board.Save(stage)
import shutil
shutil.copy(os.path.splitext(args.src)[0] + ".kicad_pro", os.path.join(args.work, "scripted.kicad_pro"))
if args.scripted_only:
    print("scripted copper saved to", stage)
    sys.exit(0)
routed = os.path.join(args.work, "routed.kicad_pcb")
subprocess.run([sys.executable, os.path.join(HERE, "fr_roundtrip.py"), "--in", stage, "--out", routed,
                "--passes", str(args.passes), "--keep-tracks"] + (["--planes"] if LAYERS == 4 else []), check=True)

# ================================================================ 6. CLEAN UP, SAVE
b = pcbnew.LoadBoard(routed)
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
