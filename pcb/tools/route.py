#!/usr/bin/env python3
"""Route the board that tools/generate.py placed (2 copper layers; the scripted strip asserts COPPER_LAYERS=2).

    python3 tools/route.py [--in kicad/steno.kicad_pcb] [--out kicad/steno.kicad_pcb] [--passes 4]
                           [--scripted-only]

Everything is regenerable: route.py starts from the unrouted board generate.py wrote (it deletes every track
and via except the GND rim stitching), draws almost all copper itself, hands the local rest (power chain,
USB-C CC, SWD / UART / FS test pads, LDO, a few MCU decoupling links) to Freerouting (tools/fr_roundtrip.py:
DSN -> jar on Java 25 -> SES; GND is not routed) and cleans up.  Steps:

 1. Per key, fixed geometry in key-local coordinates (rotates with the thumb keys; asserted against the pads):
    sensor VDD -> 100 nF, sensor OUT -> 2.2 k, 2.2 k -> 22 nF (SENSE), one GND via per GND pad.
 2. Sense lanes: from the 22 nF down to local y +6.6, west to a lane left of the column (lower rows outer),
    up to y LANE_TOP (7.0).  Each thumb joins the column above it as its westmost lane.  +3V3A: a 0.4 mm trunk
    per column at local x +3, tied at the front by rails below the row-6 blocks, the thumb pairs and links
    below row 5 (two of them hop one lane on F.Cu; section 2), fed from the strip by three trunks that cross
    the band where no sense line does (column 4 -> R333 + left rail, column 8 -> the F.Cu +3V3A bus line, column 10 -> mux 7 -> right rail).
 3. USB HS pair (USB_HS net class width/gap): A6/A7 -> ESD (flow-through) -> run 0.4 mm north of the pins'
    centre over the probe pads -> 0.25 mm necks into pins 57/56; A-B jumpers; ESD VBUS on F.Cu to A9.
 3b. Back strip: band river routing of the 76 sense lines (one jog each, levels from a crossing-constraint
    graph) into the mux sides in x order (generate.py deals the keys to the pins in that order), nested pin
    entry; under each SOIC: COM / select / VCC vias; F.Cu COM lines in front, straight select lines, +3V3A
    rail behind the muxes; left COMs + selects turn into the band at the USB-C and run east to vias under the
    MCU's south pins (B.Cu fan-in); right COMs to vias east of the MCU (pins 22-25); +3V3 corridor on F.Cu
    between the USB-C shell legs; MCU +3V3 under the body; crystal / NRST / VDDA / VCAP / REXT corner;
    VBUS_RAW from the USB-C to the fuse; select and MUX0/9 test pads at the bus ends.
 4. A GND via next to every remaining GND pad in the strip (search; GND is not routed).
 5. Freerouting for the rest, with track keepouts along the board edge and over the key area on F.Cu.
 6. Router leftovers (dangling vias) dropped, zones refilled with island removal, ratsnest printed.
Check with DRC, check_usb.py.
"""
import argparse, json, math, os, subprocess, sys
import pcbnew
from pcbnew import FromMM as mm, ToMM, VECTOR2I

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
ap = argparse.ArgumentParser()
ap.add_argument("--in", dest="src", default=os.path.join(ROOT, "kicad", "steno.kicad_pcb"))
ap.add_argument("--out", default=None, help="default: overwrite --in")
ap.add_argument("--passes", type=int, default=4)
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
LANE_TOP = 7.3                       # key-area y where the scripted lanes end (band in front of the strip; the
                                     # row-1 sensor pads start at y 7.75, a band line at 7.25 keeps 0.4 mm)
TRUNK_X, W_TRUNK = 3.0, 0.4          # 2-layer +3V3A trunk: key-local x, width
FCU_KEEPOUT_Y = 7.4                  # F.Cu is not routed below this key-area y (key area)
JUMPER_W = 0.25                      # A-B row jumpers in the USB-C (0.85 mm pin pitch)
NECK_W = 0.25                        # pair width at the 0.5 mm MCU pins

board = pcbnew.LoadBoard(args.src)
LAYERS = board.GetCopperLayerCount()
FCU, BCU = pcbnew.F_Cu, pcbnew.B_Cu
layout = json.load(open(os.path.join(ROOT, "layout.json")))
KEYS = sorted(layout["keys"], key=lambda k: (k["row"], k["x"], k["y"]))      # same order as generate.py
PITCH = layout["pitch"]                            # from layout.json (was 18.0 before 3bd5aba); HALF = half a key cell
HALF = PITCH / 2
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

# ================================================================ 2. SENSE LANES, +3V3A KEY NETWORK
columns = {}
for k in KEYS:
    if not k["rot"]:
        columns.setdefault(k["x"], []).append(k)
COLS = sorted(columns)
for cx in COLS:
    columns[cx].sort(key=lambda k: k["y"])
LANE = {}                                          # SENSE net -> (x of its lane at LANE_TOP, width)
for c, cx in enumerate(COLS):
    ks = columns[cx]
    w, pitch = (W_LANE1, LANE_PITCH1) if c == 0 else (W_LANE, LANE_PITCH)
    for r, k in enumerate(ks):                      # top row innermost lane
        lx = LANE_X0 - pitch * r - (0.05 if c == 0 else 0.0)
        x0, y0 = local(k, -6.4, 5.15)
        track("SENSE_" + k["id"], BCU, [(x0, y0), (x0, k["y"] + FEED_Y), (cx + lx, k["y"] + FEED_Y),
                                       (cx + lx, LANE_TOP)], w)
        LANE["SENSE_" + k["id"]] = (cx + lx, w)
# Thumb keys: each joins the column above it as that column's westmost lane.  From the 22 nF down to local
# y FEED_Y, along local -x (T2/T3/T4 to the cell edge, clear of their own 22 nF), then world-straight to the
# lane and up.  Lane x per thumb (column x + offset) keeps 0.2 mm from the thumb's own pegs and pads.
# T3's lane (column 7's westmost, x 115.59) lies over the V cut out between the middle thumbs (phase 4g outline), so T3
# runs up its own west cell edge to local y T3_UP first and crosses to the lane above the V.
_T2 = [k for k in KEYS if k["id"] == "T2"][0]
THUMB_LANE = {"T1": (-9.8, None), "T2": (-9.8, _T2["y"] - 2.747 * PITCH / 18.0), "T3": (-9.8, None),
              "T4": (-9.55, None)}             # T2 bends at its own y - 2.747 mm (18 mm pitch), scaled with the pitch
T3_UP = -2.5                                   # key-local y where T3's line leaves its cell edge for the lane (~4 mm
                                               # above the V: clear of the GND rim ring)
for k in KEYS:
    if not k["rot"]:
        continue
    cx = min(COLS, key=lambda c: abs(c - k["x"]))
    dx, ybend = THUMB_LANE[k["id"]]
    lx = cx + dx
    p0, p1 = local(k, -6.4, 5.15), local(k, -6.4, FEED_Y)
    pts = [p0, p1]
    if k["id"] == "T1":
        pts += [(lx, p1[1])]
    else:
        p2 = local(k, -HALF, FEED_Y)
        pts += [p2]
        if ybend is not None:                       # T2: up beside the T1 cell, then across to the lane
            pts += [(p2[0], ybend), (lx, ybend)]
        elif k["id"] == "T3":                       # up its west cell edge, then across to the lane above the V
            p3 = local(k, -HALF, T3_UP)
            pts += [p3, (lx, p3[1])]
        else:
            pts += [(lx, p2[1])]
    pts += [(lx, LANE_TOP)]
    track("SENSE_" + k["id"], BCU, pts, W_LANE)
    LANE["SENSE_" + k["id"]] = (lx, W_LANE)
assert len(LANE) == 76

# +3V3A on 2 layers: one 0.4 mm trunk per key column at local x +3 (F.Cu is the solid GND plane), tied together
# at the front: a rail below the row-6 keys of each outer block, the thumb pairs T1-T2 and T3-T4 (each thumb also
# hangs on its column's trunk), and links below row 5 (key-local y RAIL_DY, where no lane of a 5-row column reaches:
# no lane goes south of its own key) from column 4 to 3, 4 to 5, 9 to 8 and 9 to 10.  Two of them cross one lane
# that does reach that far (T1's, column 5's westmost; R6C10's, column 10's westmost) with an F.Cu hop of
# 2 x HOP_DX (two vias; the only F.Cu in the key area besides the GND plane).  Phase 4g: until 4f one rail ran
# through the pockets beside the thumbs and under the V between T2 and T3, all cut out of the outline now; without
# the hops columns 5, 6, T1, T2 and columns 10-13 + the right F.Cu rail were islands.  Fed from the strip by trunks that
# go straight through the band in front of the strip where no sense line crosses: column 4 (col 4 + TRUNK_X) to R333
# (the +3V3A source) and the left F.Cu rail, column 8 to the F.Cu +3V3A line of the MCU bus, column
# 10 through mux 7's body to its VCC pin and the right F.Cu rail.
RAIL_DY = 7.6                                      # key-local y of the front rail
TRUNK_TOP = {}                                     # column x -> y where its trunk starts (default: row-1 spur)
if LAYERS == 2:
    def thumb(cx):
        t = [k for k in KEYS if k["rot"] and min(COLS, key=lambda c: abs(c - k["x"])) == cx]
        return t[0] if t else None
    for cx in COLS:
        ks = columns[cx]
        tx = cx + TRUNK_X
        y0 = ks[0]["y"] + 1.9
        th = thumb(cx)
        if th is None:
            track("+3V3A", BCU, [(tx, y0), (tx, ks[-1]["y"] + RAIL_DY)], W_TRUNK)
        else:                                       # down to the thumb's own trunk
            a = local(th, TRUNK_X, -1.0)
            track("+3V3A", BCU, [(tx, y0), (tx, ks[-1]["y"] + 1.9), (tx, a[1] - 3.0), a], W_TRUNK)
    for k in KEYS:
        if k["rot"]:
            track("+3V3A", BCU, [local(k, TRUNK_X, 1.9), local(k, TRUNK_X, -1.0), local(k, TRUNK_X, RAIL_DY)], W_TRUNK)
    th = {k["id"]: k for k in KEYS if k["rot"]}
    deep = lambda cx: columns[cx][-1]["y"] + RAIL_DY
    left = [cx for cx in COLS if cx < th["T1"]["x"] - HALF and len(columns[cx]) == 6]
    right = [cx for cx in COLS if cx > th["T4"]["x"] + HALF and len(columns[cx]) == 6]
    c4 = max(cx for cx in COLS if cx < th["T1"]["x"])
    c9 = min(cx for cx in COLS if cx > th["T4"]["x"])
    y_l = deep(left[0])
    tb = lambda k: local(k, TRUNK_X, RAIL_DY)                 # bottom end of a thumb's trunk
    track("+3V3A", BCU, [(left[0] + TRUNK_X, y_l), (left[-1] + TRUNK_X, y_l)], W_TRUNK)
    track("+3V3A", BCU, [(c4 + TRUNK_X, deep(c4)), (left[-1] + TRUNK_X, deep(c4))], W_TRUNK)
    track("+3V3A", BCU, [tb(th["T1"]), tb(th["T2"])], W_TRUNK)
    track("+3V3A", BCU, [tb(th["T3"]), tb(th["T4"])], W_TRUNK)
    c8 = max(cx for cx in COLS if cx < c9)
    track("+3V3A", BCU, [(c9 + TRUNK_X, deep(c9)), (c8 + TRUNK_X, deep(c9))], W_TRUNK)
    track("+3V3A", BCU, [(right[0] + TRUNK_X, y_l), (right[-1] + TRUNK_X, y_l)], W_TRUNK)
    HOP_DX = 1.1                                              # via centre to the crossed lane (0.6 mm via: 0.7 gap)

    def hop(xa, xb, y, lane):                                 # B.Cu xa -> lane - HOP_DX, F.Cu over the lane, B.Cu -> xb
        assert xa < lane - HOP_DX and lane + HOP_DX < xb
        track("+3V3A", BCU, [(xa, y), (lane - HOP_DX, y)], W_TRUNK)
        via("+3V3A", lane - HOP_DX, y)
        track("+3V3A", FCU, [(lane - HOP_DX, y), (lane + HOP_DX, y)], W_TRUNK)
        via("+3V3A", lane + HOP_DX, y)
        track("+3V3A", BCU, [(lane + HOP_DX, y), (xb, y)], W_TRUNK)
    c5 = min(cx for cx in COLS if cx > c4)
    hop(c4 + TRUNK_X, c5 + TRUNK_X, deep(c4), LANE["SENSE_T1"][0])
    hop(c9 + TRUNK_X, right[0] + TRUNK_X, deep(c9), LANE["SENSE_" + columns[right[0]][-1]["id"]][0])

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
# flow-through: each line passes straight over both of its ESD pads (1-6 D-, 3-4 D+)
track("USB_DM", BCU, [e1, e6], UW)
track("USB_DP", BCU, [e3, e4], UW)
# ESD VBUS -> USB-C A9 on F.Cu: east of the F.Cu D+ hop, a 1 mm crossing under D+ only (the pin is boxed in
# by the pair on B.Cu)
a9 = pad_xy("J1", "A9")
track("VBUS_RAW", FCU, [(e5[0], _vy), (a9[0] - 0.4, _vy - 1.7), (a9[0], _vy - 2.4), (a9[0], a9[1])], W_PWR)
# ESD -> MCU: south, then east on the probe-pad run (D+ north, as at the MCU), neck into pins 57 / 56
xp = min(m56[0], m57[0]) - 0.9                         # start of the neck (the toe ends ~0.85 west of the pad centre)
# length match: D- is longer by the swap at the connector; D+ gets one bump north (away from D-) on the run
BUMP_X, BUMP_W, BUMP_H = e4[0] + 6.05, 1.5, 0.68      # x 124.0-125.5, past the probe pads
track("USB_DP", BCU, [e4, (e4[0], DPY), (BUMP_X, DPY), (BUMP_X, DPY - BUMP_H), (BUMP_X + BUMP_W, DPY - BUMP_H),
                      (BUMP_X + BUMP_W, DPY), (xp - 0.9, DPY)], UW)
track("USB_DM", BCU, [e6, (e6[0], DMY), (xp - 0.9, DMY)], UW)
track("USB_DP", BCU, [(xp - 0.9, DPY), (xp - 0.3, m57[1]), m57], NECK_W)   # level with the pin before the toe
track("USB_DM", BCU, [(xp - 0.9, DMY), (xp - 0.3, m56[1]), m56], NECK_W)

# ================================================================ 3b. BACK STRIP: MUX FAN-IN, BUSES, FEEDS
# Geometry (key-area mm, y < 0 = the strip):
#  * band y 0..LANE_TOP in front of the strip, B.Cu: the 76 sense lines leave their lanes in x order and are
#    river-routed (one horizontal jog each, levels from a crossing-constraint graph) to their mux side; then
#    up beside the SOIC and into the pin from outside (nested: inner lane -> front pin).  generate.py deals
#    the keys to the mux pins in exactly this order, so nothing crosses.
#  * under each mux body (between the pad rows), B.Cu: COM -> via, selects -> vias, VCC (pin 16) -> a 0.3
#    mm track to a via behind the mux into the F.Cu +3V3A rail; the 100 nF beside the select pins has its
#    own rail via.
#  * F.Cu in the strip: COM lines at the front (y -0.3 - 0.4 m), the three select lines straight through
#    all select vias (y = pin y), the +3V3A rail behind the muxes (y RAIL_Y).  Left muxes: COM + selects
#    turn into the band west of the USB-C (mux 5) and run east to vias under the MCU's south pins.  Right
#    muxes: COM lines run west to vias east of the MCU (pins 22-25); selects run west over the MCU to the
#    same select vias.  The band F.Cu also carries one +3V3A line (column 4 -> column 8 -> VDDA).
#  * the F.Cu +3V3 corridor behind everything (y -12.5) through the gap between the USB-C shell legs.
assert LAYERS == 2, "the scripted strip is drawn for the 2-layer board (COPPER_LAYERS=2)"
W_COM, W_SEL, W_RAIL, W_VCC, W_3V3 = 0.2, 0.2, 0.5, 0.3, 0.5
RAIL_Y = -6.0                        # F.Cu +3V3A rail across the mux row, between the COM vias / COM lines (front) and
                                     # the S0 line (pin 11 level): the strip behind the muxes is left to the power row
CAPV_Y = -6.45                       # mux 100 nF: via in front of its +3V3A pad into the rail
CORR_Y = -10.45                      # F.Cu +3V3 corridor behind the S2 line (pin 9), between the USB-C shell legs
BAND_Y0, BAND_Y1, LEVEL = 0.6, 7.3, 0.35   # 0.2 mm lines, 0.15 mm gaps
_bb = board.GetBoardEdgesBoundingBox()
BY = ToMM(_bb.GetTop()) - KY0                          # back edge (key-area y)
DYB = BY - (-15.74)                                    # strip shift vs the 15.74 mm board these constants were drawn for
MX0_MCU, MY0_MCU = kxy(FP["U300"].GetPosition())
DYM = MY0_MCU - (-6.07)                                # MCU shift vs that board (MCU-relative constants below add it)
BUS_Y0 = 0.6 + DYM                     # F.Cu bus levels in the band (same place relative to the MCU as before)
MUXES = ["U%d" % (201 + m) for m in range(10)]
NL = 6
MX = [kxy(FP[u].GetPosition())[0] for u in MUXES]      # pad rows at mx -/+ 2.475
for u, mx in zip(MUXES, MX):
    assert abs(pad_xy(u, "16")[0] - (mx + 2.475)) < 0.02 and abs(pad_xy(u, "16")[1] + 0.8) < 0.02, u
PIN_Y = {n: pad_xy("U201", n)[1] for n in map(str, range(1, 17))}
LEFT_PINS, RIGHT_PINS = ["5", "4", "2", "1"], ["15", "14", "13", "12"]
padnet = lambda ref, n: FP[ref].FindPadByNumber(n).GetNetname()


def river(lines, ysrc, ytgt, levels, ymin=lambda l: -1e9, ymax=lambda l: 1e9):
    """lines: list of dicts with sx, tx, w (sorted west to east, order kept).  Each runs from (sx, ysrc)
    to (sx, y), (tx, y), (tx, ytgt).  Returns y per line from `levels` (ordered target side first) so that
    no two lines cross or come closer than 0.2 mm: pairwise order from a geometric test, longest path."""
    n = len(lines)
    def poly(l, y):
        return [(l["sx"], l.get("ys", ysrc)), (l["sx"], y), (l["tx"], y), (l["tx"], ytgt)]
    def ok(a, ya, b, yb):
        pa, pb = poly(a, ya), poly(b, yb)
        for p1, p2 in zip(pa, pa[1:]):
            for q1, q2 in zip(pb, pb[1:]):
                if seg_dist(p1, p2, q1, q2) < (a["w"] + b["w"]) / 2 + 0.145:
                    return False
        return True
    mid = levels[len(levels) // 2]
    step = levels[1] - levels[0]
    before = {i: set() for i in range(n)}             # j in before[i]: j must be on the target side of i
    for i in range(n):
        for j in range(i + 1, n):
            a, b = lines[i], lines[j]
            ab = ok(a, mid, b, mid + step)               # a nearer the target than b
            ba = ok(a, mid + step, b, mid)
            if ab and ba:
                continue
            assert ab or ba, ("river: lines cannot be ordered", a, b)
            (before[j] if ab else before[i]).add(i if ab else j)
    order = []
    seen = set()
    def visit(i):
        if i in seen:
            return
        seen.add(i)
        for j in before[i]:
            visit(j)
        order.append(i)
    for i in range(n):
        visit(i)
    y = {}
    for i in order:
        lo = max([ymin(lines[i])] + [y[j] + step for j in before[i]])
        cand = [v for v in levels if v >= lo - 1e-9 and v <= ymax(lines[i]) + 1e-9]
        assert cand, ("river: out of levels", lines[i], lo)
        y[i] = cand[0]
    return [y[i] for i in range(n)]


def seg_dist(p1, p2, q1, q2):
    def pd(p, a, b):
        ax, ay = b[0] - a[0], b[1] - a[1]
        L = ax * ax + ay * ay
        t = 0.0 if L == 0 else max(0.0, min(1.0, ((p[0] - a[0]) * ax + (p[1] - a[1]) * ay) / L))
        return math.hypot(p[0] - a[0] - t * ax, p[1] - a[1] - t * ay)
    def cross(a, b, c, d):
        def o(p, q, r):
            v = (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
            return (v > 1e-12) - (v < -1e-12)
        return o(a, b, c) * o(a, b, d) < 0 and o(c, d, a) * o(c, d, b) < 0
    if cross(p1, p2, q1, q2):
        return 0.0
    return min(pd(p1, q1, q2), pd(p2, q1, q2), pd(q1, p1, p2), pd(q2, p1, p2))


# ---- band: sense lines from LANE_TOP to their mux side lanes
targets = {}                                            # SENSE net -> (lane x, pin y, pad entry x)
for m, (u, mx) in enumerate(zip(MUXES, MX)):
    used = [n for n in LEFT_PINS if padnet(u, n).startswith("SENSE_")]
    for j, n in enumerate(used):
        targets[padnet(u, n)] = (mx - 4.955 + 0.4 * j, PIN_Y[n], mx - 3.0)
    used = [n for n in RIGHT_PINS if padnet(u, n).startswith("SENSE_")]
    for j, n in enumerate(used):
        targets[padnet(u, n)] = (mx + 3.755 + 0.4 * j, PIN_Y[n], mx + 3.0)
assert set(targets) == set(LANE), set(LANE) ^ set(targets)
lines = sorted(({"net": nn, "sx": LANE[nn][0], "w": LANE[nn][1], "tx": targets[nn][0]} for nn in LANE),
               key=lambda l: l["sx"])
assert [l["net"] for l in lines] == [l["net"] for l in sorted(lines, key=lambda l: l["tx"])], "lane order != pin order"
MCU = "U300"
MCU_X = kxy(FP[MCU].GetPosition())[0]                   # MCU centre x (generate.py MCU_X); positions below are relative
VDDA_V = (MCU_X + 17.0, 0.3 + DYM)                      # VDDA feed via east of the MCU, north of the column-9 lines'
                                                        # second jog (y >= 3.05)
levels = [round(BAND_Y0 + LEVEL * i, 3) for i in range(int((BAND_Y1 - BAND_Y0) / LEVEL + 1e-6) + 1)]
# Obstacles that reach into the band from the strip (B.Cu pads of the MCU front pins and its support columns, the VDDA
# via): a line whose horizontal run passes over one keeps 0.17 mm from it (ymin per line).
OBST = []
for f in board.GetFootprints():
    for p in f.Pads():
        if not p.IsOnLayer(BCU) or p.GetNetname().startswith(("SENSE_", "RAW_")):
            continue
        _pb = p.GetBoundingBox()                         # keep the box alive (SWIG temporaries)
        (ox0, oy0), (ox1, oy1) = kxy(_pb.GetOrigin()), kxy(_pb.GetEnd())
        if oy1 > 0.0 and oy0 < BAND_Y1:
            OBST.append((ox0, ox1, oy1))
OBST.append((VDDA_V[0] - 0.3, VDDA_V[0] + 0.3, VDDA_V[1] + 0.3 + 0.05))      # +3V3A via: 0.2 mm class clearance
def band_ymin(l):
    lo, hi = min(l["sx"], l["tx"]) - l["w"] / 2 - 0.17, max(l["sx"], l["tx"]) + l["w"] / 2 + 0.17
    return max([-1e9] + [oy1 + l["w"] / 2 + 0.17 for ox0, ox1, oy1 in OBST if ox1 > lo and ox0 < hi])
# Column 9 (its lanes rise inside the MCU's x range) passes in front of the MCU, then jogs north once more east of
# C322: first leg at Y1 levels (>= the MCU front pads), nested (westmost lane = northmost level = first turn), second leg
# at a river level like every other line.  So the MCU can reach 5 mm into the band without pushing column 10 south.
_mp = [kxy(q.GetPosition())[0] for q in FP["U300"].Pads()]
MCU_X0, MCU_X1 = min(_mp) - 1.2, max(_mp) + 1.2          # toe tips (pads 1.9 mm long) + 0.25 mm
front = [l for l in lines if MCU_X0 < l["sx"] < MCU_X1]
assert all(l["tx"] > l["sx"] for l in front), "lines in front of the MCU must all run east"
if front:
    _fy = max(oy1 for ox0, ox1, oy1 in OBST if ox1 > min(l["sx"] for l in front) and ox0 < MCU_X1 + 3.5)
    _l1 = [v for v in levels if v >= _fy + W_LANE / 2 + 0.17]
    assert len(_l1) >= len(front), ("no room in front of the MCU", _fy, _l1)
    XT0 = max(ox1 for ox0, ox1, oy1 in OBST if oy1 > 3.0 and ox0 < MCU_X1 + 3.5 and ox1 > MCU_X0) + 0.6
    for i, l in enumerate(sorted(front, key=lambda l: l["sx"])):
        l.update(lane=l["sx"], l1=_l1[i], sx=round(XT0 + 0.4 * i, 3), ys=_l1[i])
lines.sort(key=lambda l: l["sx"])
assert [l["net"] for l in lines] == [l["net"] for l in sorted(lines, key=lambda l: l["tx"])], "lane order != pin order"
ys = river(lines, LANE_TOP, 0.0, levels, ymin=band_ymin, ymax=lambda l: l.get("ys", 99) - LEVEL + 1e-6)
for l, y in zip(lines, ys):
    lx, py, ex = targets[l["net"]]
    pts = [(l["sx"], LANE_TOP), (l["sx"], y), (lx, y), (lx, py), (ex, py)]
    if "lane" in l:
        pts = [(l["lane"], LANE_TOP), (l["lane"], l["l1"]), (l["sx"], l["l1"])] + pts[1:]
    track(l["net"], BCU, pts, l["w"])
FEED_X = {"col4": COLS[3] + TRUNK_X, "col8": COLS[7] + TRUNK_X, "col10": COLS[9] + TRUNK_X}
for fx in FEED_X.values():                              # the feed trunks cross the band where no line does
    for l, y in zip(lines, ys):
        assert not (min(l["sx"], l["tx"]) - 0.6 < fx < max(l["sx"], l["tx"]) + 0.6), ("feed crossed", fx, l)
print("band: %d sense lines, %d levels used (y %.2f..%.2f)" % (len(lines), len(set(ys)), min(ys), max(ys)), flush=True)

# ---- under each mux; spares
YS = {"MUX_S0": PIN_Y["11"], "MUX_S1": PIN_Y["10"], "MUX_S2": PIN_Y["9"]}
COMV, CAPV = {}, {}
for m, (u, mx) in enumerate(zip(MUXES, MX)):
    com = padnet(u, "3")
    track(com, BCU, [(mx - 2.48, PIN_Y["3"]), (mx - 1.3, PIN_Y["3"]), (mx - 0.75, -3.0)], W_COM)
    via(com, mx - 0.75, -3.0)
    COMV[m] = (mx - 0.75, -3.0)
    for n, sn in (("11", "MUX_S0"), ("10", "MUX_S1"), ("9", "MUX_S2")):
        track(sn, BCU, [(mx + 2.48, PIN_Y[n]), (mx + 0.9, PIN_Y[n])], W_SEL)
        via(sn, mx + 0.9, PIN_Y[n])
    feed = (m == 7)
    pts = [(mx + 2.48, PIN_Y["16"]), (mx + 1.2, PIN_Y["16"]), (mx + 0.15, -1.85), (mx + 0.15, RAIL_Y)]
    track("+3V3A", BCU, pts, W_VCC)
    via("+3V3A", mx + 0.15, RAIL_Y)
    cap = "C%d" % (201 + m)
    c1 = pad_xy(cap, "1")
    assert padnet(cap, "1") == "+3V3A" and c1[1] > pad_xy(cap, "2")[1]      # +3V3A pad toward the front
    CAPV[m] = (c1[0] + 0.1, CAPV_Y)
    track("+3V3A", BCU, [c1, CAPV[m]], W_VCC)
    via("+3V3A", *CAPV[m])
    for n in RIGHT_PINS:                                 # spare inputs (GND)
        if padnet(u, n) != "GND":
            continue
        if n == "15":                                    # inner pin: via under the body
            track("GND", BCU, [(mx + 2.48, PIN_Y[n]), (mx + 0.9, PIN_Y[n])], W_COM)
            via("GND", mx + 0.9, PIN_Y[n])
        else:
            track("GND", BCU, [(mx + 3.0, PIN_Y[n]), (mx + 3.0, PIN_Y["12"])], W_COM)
    if padnet(u, "12") == "GND":                         # spare via in front of the F.Cu rail
        track("GND", BCU, [(mx + 3.0, PIN_Y["12"]), (mx + 3.95, -5.2)], W_COM)
        via("GND", mx + 3.95, -5.2)
    for n in LEFT_PINS:
        assert padnet(u, n).startswith("SENSE_"), (u, n)

# ---- F.Cu rails (+3V3A) behind the muxes
for grp in (range(0, NL), range(NL, 10)):
    xs = [MX[m] + 0.15 for m in grp] + [CAPV[m][0] for m in grp]
    track("+3V3A", FCU, [(min(xs), RAIL_Y), (max(xs), RAIL_Y)], W_RAIL)

# ---- F.Cu selects: straight lines through every select via, both groups
for sn, y in YS.items():
    track(sn, FCU, [(MX[0] + 0.9, y), (MX[NL - 1] + 0.9, y)], W_SEL)
    track(sn, FCU, [(MX[NL] + 0.9, y), (MX[-1] + 0.9, y)], W_SEL)

# ---- left group into the MCU south pins: F.Cu COM lines, turn into the band, bus east, vias under the MCU
bus = [("MUX%d_OUT" % m, -0.3 - 0.4 * m) for m in range(NL)] + [(sn, YS[sn]) for sn in ("MUX_S0", "MUX_S1", "MUX_S2")]
TURN_X0 = MX[NL - 1] - 1.0                               # front line turns first (westmost)
SEL_TURN0 = CAPV[NL - 1][0] + 0.7                        # the selects cross the rail's y: they turn east of its end
V0 = MCU_X - 1.85                                        # via row under the MCU south pins, 0.9 mm pitch
VIA_Y = -1.6 + DYM
south = {padnet(MCU, n): n for n in map(str, range(26, 51))}
vias_x = {}
for i, (nn, _) in enumerate(reversed(bus)):              # backmost line (S2) -> westmost via
    vias_x[nn] = V0 + 0.9 * i
for k, (nn, y) in enumerate(bus):
    tx = TURN_X0 + 0.4 * k if k < NL else SEL_TURN0 + 0.4 * (k - NL)
    by = BUS_Y0 + LEVEL * (len(bus) - 1 - k)             # front line -> southmost band level
    vx = vias_x[nn]
    if nn.startswith("MUX") and nn.endswith("_OUT"):
        m = int(nn[3:-4])
        cx, cy = COMV[m]
        pts = [(cx, cy), (cx, y)]
    else:
        pts = [(MX[NL - 1] + 0.9, y)]
    pts += [(tx, y), (tx, by), (vx, by), (vx, VIA_Y)]
    track(nn, FCU, pts, W_COM)
    via(nn, vx, VIA_Y)
# B.Cu fan from the south pins (0.5 mm) to the vias (0.9 mm): a small river route
fan = sorted(({"net": nn, "sx": pad_xy(MCU, south[nn])[0], "tx": vias_x[nn], "w": 0.2} for nn, _ in bus),
             key=lambda l: l["sx"])
FAN_Y = 1.3 + DYM                                        # inside the south pads
fys = river(fan, FAN_Y, VIA_Y, [round(VIA_Y + 0.85 + 0.4 * i, 3) for i in range(4)])
for l, y in zip(fan, fys):
    track(l["net"], BCU, [(l["sx"], FAN_Y), (l["sx"], y), (l["tx"], y), (l["tx"], VIA_Y)], 0.2)

# ---- right group: F.Cu COM lines west to vias east of the MCU, B.Cu stair into pins 22-25
RV = MCU_X + 10.8
east = {padnet(MCU, n): n for n in ("22", "23", "24", "25")}
rcom = ["MUX%d_OUT" % m for m in range(NL, 10)]
assert set(rcom) == set(east), east
rv_y = [v + DYM for v in (-1.3, -0.45, 0.4, 1.25)]       # via column, north to south
for j, m in enumerate(range(NL, 10)):                    # mux 6 (westmost) = backmost line -> northmost via
    nn = "MUX%d_OUT" % m
    y = -1.5 + 0.4 * j
    cx, cy = COMV[m]
    xj = RV + 0.7 + 0.8 * j
    track(nn, FCU, [(cx, cy), (cx, y), (xj, y), (xj, rv_y[j]), (RV, rv_y[j])], W_COM)
    via(nn, RV, rv_y[j])
    px, py = pad_xy(MCU, east[nn])
    assert abs(py - (-1.57 + DYM + 0.5 * j)) < 0.02, (nn, py)  # mux 6..9 -> pins 22..25
    stair = [(px + 0.6, py), (px + 1.0, py), (px + 1.12, py + 0.12), (MCU_X + 10.45, py + 0.12), (RV, rv_y[j])] if j == 0 else \
            [(px + 0.6, py), (MCU_X + 9.9 - 0.4 * (j - 1), py),
             (MCU_X + 9.9 - 0.4 * (j - 1), rv_y[j]), (RV, rv_y[j])]
    if j == 3:
        stair = [(px + 0.6, py), (MCU_X + 9.1, py), (MCU_X + 9.1, rv_y[j]), (RV, rv_y[j])]
    track(nn, BCU, stair, 0.2)
# right selects: west over the MCU to the select vias
for sn, y in YS.items():
    vx = vias_x[sn]
    track(sn, FCU, [(MX[NL] + 0.9, y), (vx, y), (vx, VIA_Y)], W_SEL)

# ---- +3V3A feeds and the band F.Cu +3V3A line (column 4 -> column 8 -> VDDA)
P3A_Y = 6.9                                   # F.Cu +3V3A line in the band, in front of the MCU and the F.Cu bus
r333 = pad_xy("R333", "2")
assert padnet("R333", "2") == "+3V3A"
fx4 = FEED_X["col4"]
k1 = columns[COLS[3]][0]["y"] + 1.9
track("+3V3A", BCU, [(fx4, k1), (fx4, r333[1] + 1.2), (r333[0], r333[1] + 0.6), r333], W_TRUNK)
via("+3V3A", fx4, RAIL_Y)
track("+3V3A", FCU, [(fx4, RAIL_Y), (MX[2] + 5.2, RAIL_Y)], W_RAIL)    # left rail continues to the feed
track("+3V3A", FCU, [(MX[3] + 0.15, RAIL_Y), (fx4, RAIL_Y)], W_RAIL)
via("+3V3A", fx4, P3A_Y)
fx8 = FEED_X["col8"]
track("+3V3A", BCU, [(fx8, columns[COLS[7]][0]["y"] + 1.9), (fx8, P3A_Y)], W_TRUNK)
via("+3V3A", fx8, P3A_Y)
track("+3V3A", FCU, [(fx4, P3A_Y), (VDDA_V[0], P3A_Y), VDDA_V], 0.4)
via("+3V3A", *VDDA_V)
# VDDA / VREF+: pins 20/21 straight east into the +3V3A (south) pads of C324, C325, C318, C317, chained; the
# link from the bus via joins the chain's east end.  VSSA 19 and the caps' GND (north) pads are chained too.
vpads = [pad_xy(c, "1") for c in ("C324", "C325", "C318", "C317")]
gpads = [pad_xy(c, "2") for c in ("C324", "C325", "C318", "C317")]
assert all(padnet(c, "1") == "+3V3A" for c in ("C324", "C325", "C318", "C317")) and vpads[0][1] > gpads[0][1]
p20, p21, p19 = pad_xy(MCU, "20"), pad_xy(MCU, "21"), pad_xy(MCU, "19")
assert padnet(MCU, "20") == padnet(MCU, "21") == "+3V3A" and padnet(MCU, "19") == "GND"
track("+3V3A", BCU, [p21, p20], 0.25)
track("+3V3A", BCU, [(p20[0] + 0.6, p20[1]), (vpads[0][0] - 0.9, p20[1]), (vpads[0][0] - 0.5, vpads[0][1]), vpads[-1]], 0.3)
track("+3V3A", BCU, [vpads[-1], (vpads[-1][0] + 0.9, vpads[-1][1] + 0.9), VDDA_V], 0.4)
track("GND", BCU, [p19, (gpads[0][0] - 0.9, p19[1]), (gpads[0][0] - 0.9, gpads[0][1]), gpads[-1]], 0.3)
fx10, m7 = FEED_X["col10"], MX[7]
track("+3V3A", BCU, [(fx10, columns[COLS[9]][0]["y"] + 1.9), (fx10, 1.5), (m7 + 0.15, -0.15), (m7 + 0.15, -1.85)],
      W_TRUNK)

# ---- +3V3 corridor: LDO pin 2 -> via right behind it -> F.Cu behind the S2 line, between the USB-C shell legs -> C310
# (VDD 75).  The power row lies behind the corridor on B.Cu.
ldo2 = [kxy(p.GetPosition()) for p in FP["U301"].Pads() if p.GetNumber() == "2"]
ldo2 = min(ldo2, key=lambda p: p[1])                     # the pin (back), not the tab
cv = (ldo2[0], CORR_Y)
track("+3V3", BCU, [ldo2, cv], W_3V3)
via("+3V3", *cv)
c310 = pad_xy("C310", "1")
assert padnet("C310", "1") == "+3V3"
ev = (c310[0] - 1.3, c310[1])
_legs = sorted(kxy(p.GetPosition()) for p in FP["J1"].Pads() if p.GetNumber() == "SH")
assert _legs[0][1] < CORR_Y < _legs[1][1], ("corridor not between the USB-C shell legs", _legs)
track("+3V3", FCU, [cv, (ev[0] - 0.3, CORR_Y), ev], W_3V3)
via("+3V3", *ev)
track("+3V3", BCU, [ev, c310], W_3V3)

# ---- MCU +3V3 under the body: west column (VDD 75, VDDPHYHS 54, VDD 50), north row (VDD 100), east column
# (VBAT 6, VDD 11, VDD 27); the corridor arrives at C310 / pin 75
W3 = 0.3
pin = lambda n: pad_xy(MCU, n)
MX0_MCU, MY0_MCU = kxy(FP[MCU].GetPosition())
for n in ("75", "54", "50", "100", "6", "11", "27"):
    assert padnet(MCU, n) == "+3V3", n
XW, XE, YN = pin("75")[0] + 2.3, pin("6")[0] - 1.4, pin("100")[1] + 2.4   # XW leaves room for vias inside the west pins
track("+3V3", BCU, [(pin("75")[0] + 0.6, pin("75")[1]), (XW, pin("75")[1]), (XW, YN)], W3)
track("+3V3", BCU, [(pin("54")[0] + 0.6, pin("54")[1]), (XW, pin("54")[1])], W3)
assert padnet(MCU, "99") == "GND"
XD = pin("99")[0] - 1.0                              # the north row detours round VSS 99's via
XEN = pin("6")[0] - 2.42                             # east column, north part: room for vias inside pins 10 / 14
track("+3V3", BCU, [(pin("50")[0], pin("50")[1] - 0.6), (pin("50")[0], 0.3 + DYM), (XW, -0.2 + DYM), (XW, YN), (XD, YN),
                    (XD, YN + 1.3), (XEN, YN + 1.3), (XEN, pin("6")[1]), (pin("6")[0] - 0.6, pin("6")[1])], W3)
track("+3V3", BCU, [(pin("100")[0], pin("100")[1] + 0.6), (pin("100")[0], YN + 1.3), (XEN, YN + 1.3)], W3)
v99 = (pin("99")[0] - 0.1, YN + 0.4)
track("GND", BCU, [(pin("99")[0], pin("99")[1] + 0.6), v99], 0.25)
via("GND", *v99)

# VDD 11 -> the east column -> VDD 27 (the column steps east past the south pins' via row)
track("+3V3", BCU, [(pin("11")[0] - 0.6, pin("11")[1]), (XEN, pin("11")[1]), (XEN, -2.6 + DYM), (XE, -2.0 + DYM),
                    (XE, 0.5 + DYM), (pin("27")[0], 0.5 + DYM), (pin("27")[0], pin("27")[1] - 0.6)], W3)

# VSS 10 (between the two east +3V3 pieces): via between the F.Cu S0 / S1 lines
assert padnet(MCU, "10") == "GND"
track("+3V3", BCU, [(XEN, pin("6")[1]), (XEN, pin("11")[1])], W3)     # the column passes VSS 10's via
v10 = (XEN + 0.85, pin("10")[1] - 0.75)               # inside the +3V3 loop (pins 6 / 11 and the east column)
assert padnet(MCU, "74") == "GND"                    # VSS 74: via inside the west pins
v74 = (pin("74")[0] + 1.67, pin("74")[1] + 0.57)
track("GND", BCU, [(pin("74")[0] + 0.6, pin("74")[1]), (pin("74")[0] + 1.32, pin("74")[1]), v74], 0.25); via("GND", *v74)
track("GND", BCU, [(pin("10")[0] - 0.6, pin("10")[1]), (XEN + 1.0, pin("10")[1]), v10], 0.25); via("GND", *v10)
# BOOT0 94: inward via (north row, inside the pins), F.Cu east to a via south of R331 (10 k pull-down, NE corner),
# R331 -> R332 (470 ohm) behind it; BOOT0_PAD (behind the 470 ohm) on B.Cu behind the right muxes to PP1
assert padnet(MCU, "94") == "BOOT0" and padnet("R331", "1") == "BOOT0" and padnet("R332", "1") == "BOOT0"
vb = (pin("94")[0], pin("94")[1] + 1.6)
r331, r332a, r332b = pad_xy("R331", "1"), pad_xy("R332", "1"), pad_xy("R332", "2")
assert padnet("R332", "2") == "BOOT0_PAD" and r332a[1] < r332b[1]
vb2 = (r331[0], r331[1] + 0.85)
track("BOOT0", BCU, [(pin("94")[0], pin("94")[1] + 0.6), vb], 0.2); via("BOOT0", *vb)
track("BOOT0", FCU, [vb, (vb2[0] - 0.4, vb[1]), vb2], 0.2); via("BOOT0", *vb2)      # behind the F.Cu S2 line
track("BOOT0", BCU, [vb2, r331, (r331[0], -14.2 + DYB), (r332a[0], -14.2 + DYB), r332a], 0.2)
pp1 = pad_xy("PP1", "1")
assert padnet("PP1", "1") == "BOOT0_PAD"
BP_Y = -10.6                                             # B.Cu behind the right muxes' back pins, in front of PP1
track("BOOT0_PAD", BCU, [r332b, (r332b[0], BP_Y), (pp1[0], BP_Y), pp1], 0.2)
# C320 (VDD 100 cap, NE corner): +3V3 pad straight west into pin 100
c320 = pad_xy("C320", "1")
assert padnet("C320", "1") == "+3V3"
track("+3V3", BCU, [c320, (pin("100")[0] + 0.3, c320[1]), (pin("100")[0], c320[1] - 0.3)], W3)
# C321 / C319 (NW corner, beside C310 at VDD 75): +3V3 pads chained to C310's
c321, c319, c310b = pad_xy("C321", "1"), pad_xy("C319", "1"), pad_xy("C310", "1")
assert padnet("C321", "1") == padnet("C319", "1") == "+3V3" and abs(c319[0] - c310b[0]) < 0.01
track("+3V3", BCU, [c321, c319, c310b], W3)
# VDD 75 -> C310 (+3V3) outside the pins, between C310's GND pad and C315 (scripted before the strip GND vias)
p75 = pin("75")
track("+3V3", BCU, [(p75[0] - 0.6, p75[1]), (p75[0] - 1.18, p75[1]), (p75[0] - 1.38, p75[1] + 0.2),
                    (c310b[0], p75[1] + 0.2), c310b], 0.25)

# ---- MCU west cluster (south of the USB run): VDD12OTGHS 55 west under the run (and under R330) into C314; REXT 53
# straight west into R330 (review S2); a +3V3 spine at y 1.33 joins C312 / C313 / C311 to VDD 50; C311 GND to VSS 49;
# VCAP1 48 to C316
for n, nn in (("55", "VDD12OTGHS"), ("53", "USB_REXT"), ("50", "+3V3"), ("49", "GND"), ("48", "VCAP1")):
    assert padnet(MCU, n) == nn, n
c314 = pad_xy("C314", "1")
track("VDD12OTGHS", BCU, [(pin("55")[0] - 0.6, pin("55")[1]), (c314[0], pin("55")[1]), c314], 0.25)
r330 = pad_xy("R330", "1")
assert r330[0] < pin("53")[0] - 1.0 and abs(r330[1] - pin("53")[1]) < 0.3, r330
track("USB_REXT", BCU, [(pin("53")[0] - 0.6, pin("53")[1]), r330], 0.25)
SPINE_Y = 1.33 + DYM
caps = [pad_xy(c, "1") for c in ("C312", "C313", "C311")]
assert all(padnet(c, "1") == "+3V3" for c in ("C312", "C313", "C311"))
track("+3V3", BCU, [(caps[0][0], SPINE_Y), (pin("50")[0], SPINE_Y)], W3)
for c in caps:
    track("+3V3", BCU, [c, (c[0], SPINE_Y)], W3)
g311 = pad_xy("C311", "2")
track("GND", BCU, [g311, (g311[0], 3.05 + DYM), (pin("49")[0], 3.05 + DYM), (pin("49")[0], pin("49")[1] + 0.7)], 0.3)
c316a, c316b = pad_xy("C316", "1"), pad_xy("C316", "2")
assert padnet("C316", "1") == "VCAP1" and abs(c316a[0] - pin("48")[0]) < 0.01 and c316b[0] < c316a[0]
track("VCAP1", BCU, [(pin("48")[0], pin("48")[1] + 0.5), c316a], 0.25)     # straight down from the pin
track("GND", BCU, [c316b, (c316b[0] - 1.4, c316b[1] + 0.15)], 0.3)
via("GND", c316b[0] - 1.4, c316b[1] + 0.15)             # between the F.Cu bus (<= 5.5) and the +3V3A line (>= 6.7)
c315 = pad_xy("C315", "1")
assert padnet("C315", "1") == "VCAP2" and padnet(MCU, "73") == "VCAP2"
track("VCAP2", BCU, [c315, (pin("73")[0] - 0.6, pin("73")[1])], 0.25)
# C322 (VDD 27 decoupling, outside the SE corner): F.Cu hop from the east +3V3 column
c322 = pad_xy("C322", "1")
assert padnet("C322", "1") == "+3V3"
cv1, cv2 = (XE - 0.3, -0.3 + DYM), (c322[0] - 1.1, c322[1])
track("+3V3", BCU, [(XE, -0.3 + DYM), cv1], W3); via("+3V3", *cv1)
track("+3V3", FCU, [cv1, cv2], W3); via("+3V3", *cv2)
track("+3V3", BCU, [cv2, c322], W3)
# Crystal corner (east pins 12 PH0, 13 PH1, 14 NRST; review S3/S5).  generate.py puts the crystal right at the pins:
# PH0 climbs beside the toes into crystal pad 1 (NW), on north into C328; PH1 runs east under the crystal (between its
# pads and the NRST cap, 0.15 mm line) into pad 3 (SE), on east into C327; NRST goes straight into C326 at its toe,
# and inward to a via, F.Cu east to the SWD row (pin 4) and the RESET pad pair (B.Cu drops).  Crystal GND: pad 4 ->
# pad 2 diagonally through the pad gap, C328 GND -> pad 2, a via east of pad 2.
for n, nn in (("12", "HSE_IN"), ("13", "HSE_OUT"), ("14", "NRST")):
    assert padnet(MCU, n) == nn
y1 = {n: pad_xy("Y1", n) for n in "1234"}
assert padnet("Y1", "1") == "HSE_IN" and padnet("Y1", "3") == "HSE_OUT"
assert y1["1"][0] < y1["3"][0] and y1["1"][1] < y1["3"][1] and y1["4"][1] > y1["1"][1], y1
c327, c328 = pad_xy("C327", "1"), pad_xy("C328", "1")
assert padnet("C327", "1") == "HSE_OUT" and padnet("C328", "1") == "HSE_IN"
XH = pin("12")[0] + 1.345                         # PH0 riser: 0.3 mm outside the toes, 0.5 mm west of the crystal pads
track("HSE_IN", BCU, [(pin("12")[0] + 0.6, pin("12")[1]), (XH, pin("12")[1]), (XH, y1["1"][1]), y1["1"]], 0.2)
track("HSE_IN", BCU, [y1["1"], (y1["1"][0], c328[1]), c328], 0.2)
YO = y1["4"][1] + 0.87                            # under the crystal's south pads, above the NRST cap
track("HSE_OUT", BCU, [(pin("13")[0] + 0.6, pin("13")[1]), (pin("13")[0] + 1.3, YO), (y1["3"][0], YO), y1["3"]], 0.15)
track("HSE_OUT", BCU, [y1["3"], c327], 0.2)
track("GND", BCU, [y1["4"], ((y1["4"][0] + y1["2"][0]) / 2, (y1["4"][1] + y1["2"][1]) / 2), y1["2"]], 0.2)
g328 = pad_xy("C328", "2")
xg = (g328[0] + y1["2"][0]) / 2 + 0.05
track("GND", BCU, [g328, (xg, g328[1]), (xg, y1["2"][1]), y1["2"]], 0.25)
vx2 = (y1["2"][0] + 1.6, (YS["MUX_S1"] + YS["MUX_S2"]) / 2)     # between the F.Cu select lines over this corner
track("GND", BCU, [y1["2"], vx2], 0.3); via("GND", *vx2)
c326 = pad_xy("C326", "1")
assert padnet("C326", "1") == "NRST" and abs(c326[1] - pin("14")[1]) < 0.4
track("NRST", BCU, [(pin("14")[0] + 0.6, pin("14")[1]), (c326[0] - 0.3, pin("14")[1]), c326], 0.2)
vn1 = (pin("14")[0] - 1.6, pin("14")[1])
track("NRST", BCU, [(pin("14")[0] - 0.6, pin("14")[1]), vn1], 0.2); via("NRST", *vn1)
j2 = {FP["J2"].FindPadByNumber(n).GetNetname(): pad_xy("J2", n) for n in "12345"}
pp2 = pad_xy("PP2", "1")
assert padnet("PP2", "1") == "NRST"
vn_j, vn_p = (j2["NRST"][0], vn1[1]), (pp2[0] + 0.8, vn1[1])
track("NRST", FCU, [vn1, vn_j, vn_p], 0.2); via("NRST", *vn_j); via("NRST", *vn_p)
track("NRST", BCU, [vn_j, j2["NRST"]], 0.2)
track("NRST", BCU, [vn_p, (vn_p[0], pp2[1] + 0.9), pp2], 0.2)

# ---- VBUS_RAW: USB-C VBUS pins (A4/B9, A9/B4) -> between the west shell legs on B.Cu -> fuse F1 (VBUS_RAW pad east)
a4, b9, a9_, b4 = pad_xy("J1", "A4"), pad_xy("J1", "B9"), pad_xy("J1", "A9"), pad_xy("J1", "B4")
f1 = pad_xy("F1", "1")
assert padnet("F1", "1") == "VBUS_RAW" and f1[0] > pad_xy("F1", "2")[0]
legy = (pad_xy("J1", "SH")[1])
_lb = sorted((ToMM(p.GetPosition().y - p.GetSize().y // 2) - KY0, ToMM(p.GetPosition().y + p.GetSize().y // 2) - KY0)
             for p in FP["J1"].Pads() if p.GetNumber() == "SH")      # (top, bottom) of the 4 leg pads: 2 rear, 2 front
LEG_Y = (_lb[1][1] + _lb[2][0]) / 2                       # middle of the gap between the rear and front shell legs
LEG_X = min(x for x, _ in _legs) - 0.9                    # west of the west legs, then down to the power row
track("VBUS_RAW", BCU, [a4, b9, (b9[0], LEG_Y), (LEG_X, LEG_Y), (LEG_X - 1.2, f1[1]), f1], 0.4)
track("VBUS_RAW", BCU, [a9_, b4, (b4[0], LEG_Y), (b9[0], LEG_Y)], 0.4)

# ---- test pads at the ends of the buses
tpn = {FP[r].Pads()[0].GetNetname(): kxy(FP[r].GetPosition()) for r in FP if r.startswith("TP")}
x_end = MX[-1] + 0.9
for sn, y in YS.items():
    vx = MX[-1] + 7.5                                   # past the last mux's 100 nF
    track(sn, FCU, [(x_end, y), (vx, y)], W_SEL)
    via(sn, vx, y)
    t = tpn[sn]
    r = "R%d" % (340 + int(sn[-1]))
    track(sn, BCU, [(vx, y), (t[0] - 1.0, t[1]), t, pad_xy(r, "1")], W_SEL)
c9 = COMV[9]
t9 = tpn["MUX9_OUT"]
track("MUX9_OUT", FCU, [c9, (t9[0] - 2.5, c9[1])], W_COM)
via("MUX9_OUT", t9[0] - 2.5, c9[1])
track("MUX9_OUT", BCU, [(t9[0] - 2.5, c9[1]), t9], W_COM)
c0 = COMV[0]
t8 = tpn["MUX0_OUT"]
track("MUX0_OUT", FCU, [c0, (t8[0], c0[1]), (t8[0], t8[1] + 1.4)], W_COM)
via("MUX0_OUT", t8[0], t8[1] + 1.4)
track("MUX0_OUT", BCU, [(t8[0], t8[1] + 1.4), t8], W_COM)
t10 = tpn["SCAN_STROBE"]
p40 = pad_xy(MCU, "40")
assert padnet(MCU, "40") == "SCAN_STROBE"
track("SCAN_STROBE", BCU, [(p40[0], p40[1] - 0.5), t10], 0.2)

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


# ---- 4a. MCU ground (review S6): a via right inside every VSS pin that has none within 1.5 mm, plus GND vias spread
# over the empty B.Cu under the body (the B.Cu GND fill there then stays and joins the F.Cu plane).
all_vias = lambda: [(kxy(t.GetPosition()), t.GetNetname()) for t in board.GetTracks() if t.Type() == pcbnew.PCB_VIA_T]
mcu_gnd_vias = 0
for n in [p.GetNumber() for p in FP[MCU].Pads() if p.GetNetname() == "GND"]:
    px, py = pin(n)
    ux, uy = ((1, 0) if px < MX0_MCU else (-1, 0)) if abs(py - MY0_MCU) < 6.5 else ((0, 1) if py < MY0_MCU else (0, -1))
    a0, a1 = (px + ux * 0.6, py + uy * 0.6), (px + ux * 1.05, py + uy * 1.05)    # in the pad, at its inner end
    if any(nn == "GND" and math.dist(a1, q) < 1.6 for q, nn in all_vias()):
        continue
    done = False
    for r in (0.75, 0.9, 1.1, 1.3, 1.5, 1.7, 2.0):
        for ang in range(0, 360, 15):
            vx, vy = a1[0] + r * math.cos(math.radians(ang)), a1[1] + r * math.sin(math.radians(ang))
            if (vx - px) * ux + (vy - py) * uy < 1.2:            # stay inside the pad ring
                continue
            circ = pcbnew.SHAPE_CIRCLE(P(vx, vy), mm(VIA_D / 2))
            if blocked(circ, (FCU, BCU), 0.2, GND) or \
               blocked(pcbnew.SHAPE_SEGMENT(P(*a0), P(*a1), mm(0.25)), (BCU,), 0.2, GND) or \
               blocked(pcbnew.SHAPE_SEGMENT(P(*a1), P(vx, vy), mm(0.25)), (BCU,), 0.2, GND):
                continue
            track("GND", BCU, [a0, a1, (vx, vy)], 0.25); via("GND", vx, vy)
            mcu_gnd_vias += 1; done = True
            break
        if done:
            break
    print("VSS pin %s: %s" % (n, "via added" if done else "NO via"), flush=True)
_inner = [kxy(p.GetPosition()) for p in FP[MCU].Pads()]
IX0, IX1 = min(x for x, _ in _inner) + 1.9, max(x for x, _ in _inner) - 1.9      # inside the pad rings
IY0, IY1 = min(y for _, y in _inner) + 1.9, max(y for _, y in _inner) - 1.9
body_vias = []
cands = [(IX0 + 0.25 * i, IY0 + 0.25 * j) for i in range(int((IX1 - IX0) / 0.25) + 1) for j in range(int((IY1 - IY0) / 0.25) + 1)]
for _ in range(6):                                   # farthest-point picks among the free spots
    near = [q for q, _ in all_vias() if IX0 - 2 < q[0] < IX1 + 2 and IY0 - 2 < q[1] < IY1 + 2]
    best = None
    for dmin, c in sorted(((min([math.dist(c, q) for q in near] + [9.0]), c) for c in cands), reverse=True):
        if dmin < 1.6:
            break
        if not blocked(pcbnew.SHAPE_CIRCLE(P(*c), mm(VIA_D / 2)), (FCU, BCU), 0.25, GND):
            best = c
            break
    if not best:
        break
    via("GND", *best); body_vias.append(best)
print("MCU GND: %d pin vias, %d vias under the body" % (mcu_gnd_vias, len(body_vias)), flush=True)

# ---- 4b. LDO heat (review S4): +3V3 thermal vias around the SOT-223 tab (not in the pad: hand soldering) and under
# the body, joining the B.Cu +3V3 area to the F.Cu island generate.py draws
tab = max((p for p in FP["U301"].Pads() if p.GetNumber() == "2"), key=lambda p: p.GetSize().x * p.GetSize().y)
tx, ty = kxy(tab.GetPosition())
tw, th = ToMM(tab.GetBoundingBox().GetWidth()), ToMM(tab.GetBoundingBox().GetHeight())
ldo_vias = 0
for vx in [tx + 1.1 * i for i in range(-4, 5)]:
    for vy in [ty - 0.9, ty + 0.15]:                  # inside the F.Cu island (generate.py LDO_HEAT_F)
        if abs(vx - tx) < tw / 2 + 0.55 and abs(vy - ty) < th / 2 + 0.55:
            continue                                 # not in or against the tab pad
        if blocked(pcbnew.SHAPE_CIRCLE(P(vx, vy), mm(VIA_D / 2)), (FCU, BCU), 0.25, net("+3V3").GetNetCode()):
            continue
        via("+3V3", vx, vy); ldo_vias += 1
print("LDO thermal vias:", ldo_vias, flush=True)

# SWCLK (pin 76, north row) -> J2 pin 3: Freerouting leaves it open on the shallow strip, so it is scripted: an inward via
# just inside the north pins, F.Cu behind the MCU and the right muxes (behind the J2 pads, in front of the edge keepout),
# down into J2's through-hole pad
assert padnet(MCU, "76") == "SWCLK" and padnet("J2", "3") == "SWCLK"
p76, j23 = pin("76"), pad_xy("J2", "3")
SWCLK_Y = j23[1] - 0.86                                  # behind the J2 pads (1.0 mm), 0.2 mm track
_sc = net("SWCLK").GetNetCode()
_a0 = (p76[0], p76[1] + 0.6)                             # inner part of the pad
_vs = None
for _i in range(0, 41):                                  # nearest free via spot reachable by a straight stub
    for _j in range(0, 41):
        _c = (p76[0] - 1.0 + 0.1 * _i, p76[1] + 0.9 + 0.1 * _j)
        if _vs and math.dist(_c, _a0) >= math.dist(_vs, _a0):
            continue
        if blocked(pcbnew.SHAPE_CIRCLE(P(*_c), mm(VIA_D / 2)), (FCU, BCU), 0.2, _sc) or \
           blocked(pcbnew.SHAPE_SEGMENT(P(*_a0), P(*_c), mm(0.2)), (BCU,), 0.2, _sc) or \
           blocked(pcbnew.SHAPE_SEGMENT(P(*_c), P(_c[0], SWCLK_Y), mm(0.2)), (FCU,), 0.2, _sc):
            continue
        _vs = _c
assert _vs, "no via spot for SWCLK"
track("SWCLK", BCU, [_a0, _vs], 0.2); via("SWCLK", *_vs)
track("SWCLK", FCU, [_vs, (_vs[0], SWCLK_Y), (j23[0], SWCLK_Y), j23], 0.2)
print("SWCLK via at %.2f, %.2f" % _vs, flush=True)
# generate.py's rim stitching vias (unlocked) know only the courtyards: drop any that the scripted copper crowds
_rim_drop = 0
for _v in [t for t in board.GetTracks() if t.Type() == pcbnew.PCB_VIA_T and not t.IsLocked() and t.GetNetCode() == GND]:
    if blocked(pcbnew.SHAPE_CIRCLE(_v.GetPosition(), mm(VIA_D / 2)), (FCU, BCU), 0.2, GND):
        board.Remove(_v); _rim_drop += 1
print("rim vias dropped (crowded by scripted copper):", _rim_drop, flush=True)
# One GND via under each mux body (between the VCC riser and the east pad row, level with pin 13): it ties the B.Cu
# GND fill around the mux (boxed in by its sense lanes) to the F.Cu GND between the COM lines and the +3V3A rail;
# without it the fill around mux 4 hung only on the slivers between the F.Cu select lines (an unconnected island)
mux_gnd_vias = 0
for mx in MX:
    _g = (mx + 0.9, PIN_Y["13"])
    if not blocked(pcbnew.SHAPE_CIRCLE(P(*_g), mm(VIA_D / 2)), (FCU, BCU), 0.2, GND):
        via("GND", *_g); mux_gnd_vias += 1
print("mux body GND vias:", mux_gnd_vias, flush=True)
# C313 (VDDPHYHS 100 nF) GND pad: boxed in by the F.Cu bus (south), the +3V3 spine and R330, so no via fits beside it;
# a short B.Cu link north-west to R330's GND pad (which has its via) instead
g313, g330 = pad_xy("C313", "2"), pad_xy("R330", "2")
assert padnet("C313", "2") == "GND" and padnet("R330", "2") == "GND"
_p313 = [g313, (g313[0] - 0.78, g313[1] - 0.83), g330]
if not any(blocked(pcbnew.SHAPE_SEGMENT(P(*a), P(*b_), mm(0.25)), (BCU,), 0.2, GND) for a, b_ in zip(_p313, _p313[1:])):
    track("GND", BCU, _p313, 0.25)
else:
    print("C313 GND link blocked: left to the via search", flush=True)
strip_vias = 0
placed_vias = [kxy(t.GetPosition()) for t in board.GetTracks() if t.Type() == pcbnew.PCB_VIA_T]
if True:
    _poly = pcbnew.SHAPE_POLY_SET(); board.GetBoardPolygonOutlines(_poly, True)
    for f in board.GetFootprints():
        for p in f.Pads():
            if p.GetNetCode() != GND or p.HasHole():
                continue
            px, py = kxy(p.GetPosition())
            if py > 7.0:                             # key area: done by the per-key wiring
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
                    if any(math.dist((vx, vy), q) < 0.95 for q in placed_vias):
                        continue
                    track("GND", BCU, [(px, py), (vx, vy)], W_PWR)
                    via("GND", vx, vy)
                    placed_vias.append((vx, vy))
                    strip_vias += 1
                    done = True
                    break
                if done:
                    break
print("strip GND vias:", strip_vias, flush=True)

# ================================================================ 5. FREEROUTING
# Track keepout along the board edge (both layers): Freerouting does not know KiCad's copper-to-edge rule
EDGE_KO = 0.75
_ol = pcbnew.SHAPE_POLY_SET(); board.GetBoardPolygonOutlines(_ol, True)
_in = pcbnew.SHAPE_POLY_SET(_ol); _in.Inflate(-mm(EDGE_KO), pcbnew.CORNER_STRATEGY_ROUND_ALL_CORNERS, mm(0.05))
_band = pcbnew.SHAPE_POLY_SET(_ol); _band.BooleanSubtract(_in); _band.Simplify()
for L in (FCU, BCU):
    ek = pcbnew.ZONE(board)
    ek.SetIsRuleArea(True); ek.SetLayer(L)
    ek.SetDoNotAllowTracks(True); ek.SetDoNotAllowVias(False); ek.SetDoNotAllowPads(False)
    ek.SetDoNotAllowZoneFills(False); ek.SetDoNotAllowFootprints(False)
    ek.Outline().Append(_band)
    board.Add(ek)
# F.Cu keepout over the key area (tracks only; vias allowed) so the router leaves the top plane alone
ko = pcbnew.ZONE(board)
ko.SetIsRuleArea(True); ko.SetLayer(FCU)
ko.SetDoNotAllowTracks(True); ko.SetDoNotAllowVias(False); ko.SetDoNotAllowPads(False)
ko.SetDoNotAllowZoneFills(False); ko.SetDoNotAllowFootprints(False)
ol = ko.Outline(); ol.NewOutline()
_kw, _kh = layout["keyArea"]["width"], layout["keyArea"]["height"]
for x, y in ((-5, FCU_KEEPOUT_Y), (_kw + 5, FCU_KEEPOUT_Y), (_kw + 5, _kh + 10), (-5, _kh + 10)):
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
# Freerouting leftovers: unlocked vias with copper on one side only (a pad or one track) are dropped
_ends = {}
for t in b.GetTracks():
    if t.Type() == pcbnew.PCB_TRACE_T:
        for q in (t.GetStart(), t.GetEnd()):
            _ends.setdefault(t.GetNetCode(), []).append((q, t.GetLayer()))
dropped = 0
for v in [t for t in b.GetTracks() if t.Type() == pcbnew.PCB_VIA_T and not t.IsLocked()]:
    r = v.GetWidth(pcbnew.F_Cu) // 2
    lay = {L for q, L in _ends.get(v.GetNetCode(), []) if (q - v.GetPosition()).EuclideanNorm() <= r}
    pads = [p for f in b.GetFootprints() for p in f.Pads() if p.GetNetCode() == v.GetNetCode()
            and p.HitTest(v.GetPosition())]
    # also tracks that pass through the via without ending at its centre (Freerouting does that)
    lay |= {t.GetLayer() for t in b.GetTracks() if t.Type() == pcbnew.PCB_TRACE_T
            and t.GetNetCode() == v.GetNetCode() and t.HitTest(v.GetPosition(), int(r))}
    for p in pads:
        lay |= {L for L in (pcbnew.F_Cu, pcbnew.B_Cu) if p.IsOnLayer(L)}
    if len(lay) < 2 and v.GetNetname() != "GND":
        b.Remove(v); dropped += 1
print("dropped %d dangling router vias" % dropped)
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
