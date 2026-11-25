#!/usr/bin/env python3
"""STALE for the phase-4 placement (237 x 136.7 mm board, back strip, 2 layers): stages 1-3 still assume the old
240 x 125 mm 4-layer board with LEDs (HANDOFF section 4).  The router part that WORKS today is
tools/fr_roundtrip.py (DSN -> Freerouting jar on Java 25 -> SES).  Stage 4 below was switched to the same jar.

Route the board that tools/generate.py placed.  Run after generate.py, system python
(needs pcbnew; numpy and matplotlib for the grid router):

    python3 tools/generate.py && python3 tools/route.py          # full run, ~10-20 min
    python3 tools/route.py --no-freerouting                       # scripted part only

Everything here is regenerable: generate.py writes an unrouted board, route.py adds all copper
again from scratch (it first deletes every track and via), so a placement change (e.g. the
real switch footprint) is a re-run, not a redo.  All copper this script draws is locked.

Order (most constrained / most important first):
 1. Per-key local wiring, drawn as fixed geometry in key-local coordinates (rotates with the
    thumb keys): sensor VCC -> Cdec (direct), VOUT -> 2.2k round the west side, 2.2k -> 4.7n
    (SENSE node), LED anode -> LED resistor, one via per GND pad to the inner GND planes and one
    +3V3A via to the F.Cu pour.  LED_5V (DNP) row buses on B.Cu + a spine on the left rim (F.Cu).
 2. USB High-Speed pair, fixed geometry: 0.27 / 0.15 mm (90 ohm, tools/diffpair.py), B.Cu over
    the In2 GND plane, through the ESD pads (flow-through, no stubs), one via on D+ to cross over
    D- (the USB-C A row has D+ above D-, the MCU the other way round), D+ lands on the A6 pin
    from F.Cu (over In1 GND).  Lengths are matched with a small bump; tools/check_usb.py checks.
 3. Grid router (tools/gridroute.py, A*, 0.25 mm grid, clearance 0.15 mm) for the regular nets,
    each net class with its own layer costs:
      - mux select bus MUX_S0..2: B.Cu only (digital stays off the analog layer),
      - mux outputs MUX0..9_OUT (analog): F.Cu preferred,
      - the 76 sensor lines SENSE_*: F.Cu vertical, B.Cu horizontal between the key rows
        (Manhattan channels), penalised near digital copper on the same layer,
      - long power nets (+3V3 0.4 mm, VBUS 0.5 mm, LED_GATE), then LED_5V leftovers,
      - GND / +3V3A fan-out vias for every SMD pad not yet connected.
 4. Freerouting (scripted DSN export -> freerouting-cli -> SES import) for what is left: the MCU
    fan-out (crystal, SWD, NRST, BOOT0, USB-FS pads, CC lines, decoupling).  All copper from
    steps 1-3 is exported as fixed, so Freerouting cannot move it.
 5. Pours refilled with island removal on; the real ratsnest count is printed.

Analog rules used (documented in BUILD-REPORT.md "Routing"):
 - Both inner layers are solid GND; every outer-layer trace has GND 0.21 mm under it, nothing
   ever crosses a plane split (there is none), no trace on In1/In2 at all.
 - Sensor lines and mux outputs never share a layer with the select bus near each other
   (select bus is B.Cu only; analog lines get a cost penalty within 1 mm of digital copper on
   the same layer) and keep away from the crystal and the USB corner (keep-out penalty).
 - The F.Cu +3V3A pour is only crossed by mostly vertical analog lines, so it stays one comb.
"""
import argparse, json, math, os, re, shutil, subprocess, sys, time
import numpy as np
import pcbnew
from pcbnew import FromMM as mm, ToMM, VECTOR2I

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, HERE)
import gridroute as gr  # noqa: E402

KICAD = os.path.join(ROOT, "kicad")
PCB = os.path.join(KICAD, "steno.kicad_pcb")
FR_DIR = os.path.expanduser("~/.local/share/freerouting")
FREEROUTING = [os.path.join(FR_DIR, "jre25", "bin", "java"), "-Djava.awt.headless=true", "-Xmx3g", "-jar",
               os.path.join(FR_DIR, "2.5.0", "freerouting-2.5.0.jar"), "--gui.enabled=false"]   # native CLI crashes
SCRATCH = os.environ.get("STENO_ROUTE_TMP", os.path.expanduser("~/.cache/steno-board-route"))

# ================================================================ PARAMETERS
VIA_D, VIA_DRILL = 0.6, 0.3          # board minimum drill is 0.3 mm (JLC standard via)
W_SIG = 0.2                          # signals (router)
W_LOCAL = 0.25                       # per-key signal stubs
W_PWR_LOCAL = 0.3                    # per-key power / GND stubs
W_3V3 = 0.4                          # +3V3 LDO -> MCU
W_VBUS = 0.5                         # VBUS connector -> LDO
W_LED5 = 0.25                        # LED_5V (about 1 mA per LED)
CLEARANCE = 0.15                     # router clearance (KiCad minimum is 0.127)
USB_W, USB_GAP = 0.27, 0.15          # same as generate.py USB_PAIR_WIDTH / GAP
LED5_BUS_DY = 6.15                   # LED_5V row bus, key-local y below the sensor (rows 1-5)
LED5_SPINE_X = -1.8                  # F.Cu spine on the left rim (key-area x)
FREEROUTING_PASSES = 40

ap = argparse.ArgumentParser()
ap.add_argument("--no-freerouting", action="store_true")
ap.add_argument("--full", action="store_true", help="also run the untested stages 3c-5")
ap.add_argument("--stop-after", default="", help="local|usb|grid  (debugging)")
args = ap.parse_args()

# ================================================================ BOARD + COORDINATES
layout = json.load(open(os.path.join(ROOT, "layout.json")))
KEYS = sorted(layout["keys"], key=lambda k: (k["row"], k["x"], k["y"]))      # same order as generate.py
BX0, BY0, BOARD_W, BOARD_H = 40.0, 40.0, 240.0, 125.0
KX0 = BX0 + (BOARD_W - layout["keyArea"]["width"]) / 2
KY0 = BY0 + (BOARD_H - layout["keyArea"]["height"]) / 2
EX0, EY0, EX1, EY1 = BX0 - KX0, BY0 - KY0, BX0 + BOARD_W - KX0, BY0 + BOARD_H - KY0   # board edge, key mm


def P(x, y):
    return VECTOR2I(mm(KX0 + x), mm(KY0 + y))


def kxy(v):
    return ToMM(v.x) - KX0, ToMM(v.y) - KY0


def local(key, lx, ly):
    a = math.radians(key["rot"])
    return (key["x"] + lx * math.cos(a) - ly * math.sin(a),
            key["y"] + lx * math.sin(a) + ly * math.cos(a))


board = pcbnew.LoadBoard(PCB)
_edge = board.GetBoardEdgesBoundingBox()
_rim = mm(2.2)                            # generate.py's GND rim stitching vias (RIM_INSET + RIM_W / 2) stay


def _rim_via(t):
    if t.Type() != pcbnew.PCB_VIA_T:
        return False
    p = t.GetPosition()
    return min(p.x - _edge.GetLeft(), _edge.GetRight() - p.x, p.y - _edge.GetTop(), _edge.GetBottom() - p.y) < _rim


for t in list(board.GetTracks()):         # start from an unrouted board every time
    if not _rim_via(t):
        board.Delete(t)
FP = {f.GetReference(): f for f in board.GetFootprints()}
FCU, BCU = pcbnew.F_Cu, pcbnew.B_Cu
t_start = time.time()


def log(*a):
    print("[%6.1fs]" % (time.time() - t_start), *a, flush=True)


def net(name):
    n = board.FindNet(name)
    assert n is not None and n.GetNetCode() > 0, name
    return n


def add_track(netname, layer, pts, w, lock=True):
    out = []
    for (x1, y1), (x2, y2) in zip(pts, pts[1:]):
        if abs(x1 - x2) < 1e-6 and abs(y1 - y2) < 1e-6:
            continue
        t = pcbnew.PCB_TRACK(board)
        t.SetStart(P(x1, y1)); t.SetEnd(P(x2, y2))
        t.SetWidth(mm(w)); t.SetLayer(layer); t.SetNet(net(netname)); t.SetLocked(lock)
        board.Add(t)
        out.append(t)
    return out


def add_via(netname, x, y, lock=True):
    v = pcbnew.PCB_VIA(board)
    board.Add(v)
    v.SetViaType(pcbnew.VIATYPE_THROUGH)
    v.SetLayerPair(FCU, BCU)
    v.SetPosition(P(x, y))
    v.SetWidth(mm(VIA_D)); v.SetDrill(mm(VIA_DRILL))
    v.SetNet(net(netname)); v.SetLocked(lock)
    return [v]


def pad_xy(ref, num):
    return kxy(FP[ref].FindPadByNumber(num).GetPosition())


# ================================================================ 1. PER-KEY LOCAL WIRING
# Key-local coordinates (x right, y down, sensor at the origin, rotates with the key), matching
# generate.py: sensor pads 1 VCC (-0.938, 0.95), 2 VOUT (-0.938, -0.95), 3 GND (0.938, 0);
# passives at y 4.2: Cflt x -6.4 (GND top, SENSE bottom), Rflt -3.2 (RAW top, SENSE bottom),
# Cdec 0 (+3V3A top, GND bottom), LED R 3.2 (LEDA top, LED_5V bottom); LED at (0, -6),
# pad 1 GND (-1.8), pad 2 LEDA (+1.8).  Pad tops/bottoms at y 3.25 / 5.15 (0805 at rot 90).
LOCAL = [  # (net, layer, width, points, via at the last point?)
    ("+3V3A", BCU, W_PWR_LOCAL, [(-0.938, 0.95), (0.0, 1.9), (0.0, 3.25)], False),
    ("+3V3A", BCU, W_PWR_LOCAL, [(0.0, 1.9), (0.85, 1.9)], True),            # to the F.Cu pour
    ("RAW", BCU, W_LOCAL, [(-0.938, -0.95), (-2.1, -0.95), (-2.1, 2.45), (-3.2, 3.288)], False),
    ("SENSE", BCU, W_LOCAL, [(-3.2, 5.112), (-6.4, 5.15)], False),
    ("GND", BCU, W_PWR_LOCAL, [(0.938, 0.0), (1.9, -0.75)], True),          # sensor GND
    ("GND", BCU, W_PWR_LOCAL, [(0.0, 5.15), (1.55, 5.15)], True),            # Cdec
    ("GND", BCU, W_PWR_LOCAL, [(-6.4, 3.25), (-6.4, 2.1)], True),            # Cflt
    ("GND", BCU, W_PWR_LOCAL, [(-1.8, -6.0), (-3.4, -6.0)], True),           # LED cathode
    ("LEDA", BCU, W_LOCAL, [(1.8, -6.0), (3.2, -6.0), (3.2, 3.288)], False),
]
ROW_BUS_ROWS = (1, 2, 3, 4, 5)       # full 13-key rows get an LED_5V bus under their passives


def check_local_pads(n, key):
    """the key-local model above must match the generated pads (catches generator changes)"""
    want = {("U%d" % n, "1"): (-0.938, 0.95), ("U%d" % n, "2"): (-0.938, -0.95), ("U%d" % n, "3"): (0.938, 0.0),
            ("C%d" % n, "1"): (0.0, 3.25), ("C%d" % n, "2"): (0.0, 5.15),
            ("R%d" % n, "1"): (-3.2, 3.288), ("R%d" % n, "2"): (-3.2, 5.112),
            ("C%d" % (100 + n), "1"): (-6.4, 3.25), ("C%d" % (100 + n), "2"): (-6.4, 5.15),
            ("R%d" % (100 + n), "1"): (3.2, 3.288), ("R%d" % (100 + n), "2"): (3.2, 5.112),
            ("D%d" % n, "1"): (-1.8, -6.0), ("D%d" % n, "2"): (1.8, -6.0)}
    for (ref, pad), (lx, ly) in want.items():
        x, y = pad_xy(ref, pad)
        ex, ey = local(key, lx, ly)
        assert abs(x - ex) < 0.02 and abs(y - ey) < 0.02, (ref, pad, (x, y), (ex, ey))


for n, key in enumerate(KEYS, start=1):
    check_local_pads(n, key)
    kid = key["id"]
    for netname, layer, w, pts, v in LOCAL:
        nn = {"RAW": "RAW_" + kid, "SENSE": "SENSE_" + kid, "LEDA": "LEDA_" + kid}.get(netname, netname)
        g = [local(key, *p) for p in pts]
        add_track(nn, layer, g, w)
        if v:
            add_via(nn, *g[-1])
    if key["row"] in ROW_BUS_ROWS and not key["rot"]:
        add_track("LED_5V", BCU, [local(key, 3.2, 5.112), local(key, 3.2, LED5_BUS_DY)], W_LED5)

# LED_5V row buses (B.Cu, under the passives) and the spine on the left rim (F.Cu)
rows_y = sorted({k["y"] for k in KEYS if k["row"] in ROW_BUS_ROWS and not k["rot"]})
bus_y = []
for r in ROW_BUS_ROWS:
    ks = [k for k in KEYS if k["row"] == r and not k["rot"]]
    y = ks[0]["y"] + LED5_BUS_DY
    x1 = max(k["x"] for k in ks) + 3.2
    add_track("LED_5V", BCU, [(LED5_SPINE_X, y), (x1, y)], W_LED5)
    add_via("LED_5V", LED5_SPINE_X, y)
    bus_y.append(y)
add_track("LED_5V", FCU, [(LED5_SPINE_X, min(bus_y)), (LED5_SPINE_X, max(bus_y))], W_LED5)
log("local wiring: %d keys" % len(KEYS))
if args.stop_after == "local":
    board.Save(PCB); sys.exit(0)

# ================================================================ 2. USB HIGH-SPEED PAIR
# Fixed geometry, key-area mm.  MCU pins 34 (D-) / 35 (D+) at x 215.425, y 109.95 / 110.45;
# ESD U303 (rot 180) D- pads 6/1 at y 110.05, D+ pads 4/3 at y 111.95, x 219.863 / 222.137;
# USB-C A6 D+ (230.9, 112.575), A7 D- (230.9, 113.425), B6 D+ / B7 D- one row further out.
# The traces run over each ESD pad pair (flow-through: no stubs).  The A row has D+ above D-,
# the MCU the other way round, so D+ crosses over D- once: one via, then F.Cu into A6
# (THT pin).  The B row is reached by the two short A-B jumpers every USB-C receptacle needs.
STACK_VIA_LEN = 0.2104 + 0.0152 + 0.6 + 0.0152 + 0.2104    # B.Cu -> F.Cu signal path in a via


def poly_len(pts):
    return sum(math.hypot(b[0] - a[0], b[1] - a[1]) for a, b in zip(pts, pts[1:]))


DM_PTS = [(215.425, 109.95), (218.6, 109.95), (218.7, 110.05), "BUMP", (225.0, 110.05),
          (226.74, 111.79), (228.6, 111.79), (230.235, 113.425), (230.9, 113.425)]
DP_B = [(215.425, 110.45), (217.6, 110.45), (219.1, 111.95), (224.6, 111.95), (224.86, 112.21),
        (227.6, 112.21), (227.965, 112.575)]
DP_F = [(227.965, 112.575), (230.9, 112.575)]
dp_len = poly_len(DP_B) + STACK_VIA_LEN + poly_len(DP_F)
dm_flat = [p for p in DM_PTS if p != "BUMP"]
extra = dp_len - poly_len(dm_flat)
bump = []
if extra > 0.01:            # 45-degree bump on D- between the ESD and the diagonal, toward north
    h = extra / (2 * (math.sqrt(2) - 1))
    xa = 223.0                                      # clear of the ESD pad
    bump = [(xa, 110.05), (xa + h, 110.05 - h), (xa + h + 0.3, 110.05 - h), (xa + 2 * h + 0.3, 110.05)]
DM = []
for p in DM_PTS:
    DM += bump if p == "BUMP" else [p]
add_track("USB_DM", BCU, DM, USB_W)
add_track("USB_DP", BCU, DP_B, USB_W)
add_via("USB_DP", *DP_B[-1])
add_track("USB_DP", FCU, DP_F, USB_W)
add_track("USB_DP", FCU, [(230.9, 112.575), (232.25, 113.425)], USB_W)     # A6 -> B6
add_track("USB_DM", BCU, [(230.9, 113.425), (232.25, 112.575)], USB_W)     # A7 -> B7
# ESD side pins: GND (pin 2) via just east, between the lines; VBUS (pin 5) via under the body
add_track("GND", BCU, [pad_xy("U303", "2"), (223.4, 111.0)], 0.3); add_via("GND", 223.4, 111.0)
add_track("VBUS", BCU, [pad_xy("U303", "5"), (221.0, 111.0)], 0.3); add_via("VBUS", 221.0, 111.0)
# OTGHS1_R (pin 33) to R330 and VDD pin 36 to C322, either side of the pair's exit
add_track("USB_REXT", BCU, [(215.425, 109.45), (216.6, 109.45), pad_xy("R330", "1")], W_SIG)
add_track("+3V3", BCU, [(215.425, 110.95), (217.45, 110.95), pad_xy("C322", "1")], 0.3)
log("USB pair: D+ %.3f mm, D- %.3f mm (MCU pin to A-row pin, via counted as %.2f mm)" % (
    dp_len, poly_len(DM), STACK_VIA_LEN))
if args.stop_after == "usb":
    board.Save(PCB); sys.exit(0)

# ================================================================ 3. GRID ROUTER
grid = gr.Grid(board, P, kxy, EX0, -2.5, EX1, 122.25, pitch=0.25, clearance=CLEARANCE,
               track_w=W_SIG, via_d=VIA_D, via_drill=VIA_DRILL)
grid.set_edge(EX0, EY0, EX1, EY1)
grid.burn_board()
log("grid %d x %d, burnt" % (grid.nx, grid.ny))
F_, B_ = gr.F, gr.B
COST = {   # per-step costs (grid steps of 0.25 mm), via and turn costs
    "analog": dict(fh=2.0, fv=1.0, bh=1.0, bv=2.5, via=8.0, turn=2.0),   # F.Cu vertical, B.Cu horizontal
    "muxout": dict(fh=1.0, fv=1.0, bh=1.6, bv=1.6, via=6.0, turn=2.0),   # analog, F.Cu preferred
    "digital": dict(fh=9.0, fv=9.0, bh=1.0, bv=1.0, via=6.0, turn=2.0),  # B.Cu (F.Cu is analog land)
    "power": dict(fh=4.0, fv=4.0, bh=1.0, bv=1.0, via=4.0, turn=2.0),
}
ROUTED, FAILED = [], []
WIDTH = {}


def pads_of(netname):
    return [p for fp in board.GetFootprints() for p in fp.Pads() if p.GetNetname() == netname]


def tracks_of(netname):
    return [t for t in board.GetTracks() if t.GetNetname() == netname]


def pad(ref, num):
    return FP[ref].FindPadByNumber(num)


def connect(netname, tree, target, cls, width=W_SIG, layers=(F_, B_), pen=None, wide=False, limit=4_000_000):
    """route one connection from the copper `tree` (list of items) to `target` (list of items).
    On success the new copper and the target join `tree`."""
    start = grid.mask(tree)
    goal = grid.mask(target)
    if (start & goal).any():
        tree += target
        return True
    path = grid.route(netname, start, goal, COST[cls], layers=layers, pen=pen, wide=wide, limit=limit)
    if path is None:
        FAILED.append((netname, [getattr(t, "GetParentFootprint", lambda: None)() and
                                 "%s.%s" % (t.GetParentFootprint().GetReference(), t.GetNumber()) for t in target]))
        return False
    items = grid.commit(netname, path, width, lambda n, l, pts, w: add_track(n, l, pts, w),
                        lambda n, x, y: add_via(n, x, y))
    tree += items + target
    ROUTED.append(netname)
    return True


def route_tree(netname, root, targets, cls, **kw):
    """grow a tree from `root` items to every target pad, nearest target first"""
    tree = list(root)
    todo = list(targets)
    while todo:
        tx = np.mean([kxy(t.GetPosition()) for t in tree if isinstance(t, pcbnew.PAD)] or
                     [kxy(tree[0].GetPosition())], axis=0)
        todo.sort(key=lambda p: min(math.dist(kxy(p.GetPosition()), kxy(t.GetPosition())) for t in tree
                                    if isinstance(t, pcbnew.PAD) or isinstance(t, pcbnew.PCB_VIA)) if any(
            isinstance(t, (pcbnew.PAD, pcbnew.PCB_VIA)) for t in tree) else 0)
        p = todo.pop(0)
        connect(netname, tree, [p], cls, **kw)
    return tree


MUX_REFS = ["U%d" % (201 + m) for m in range(10)]
MCU = "U300"

# ---------------------------------------------------------------- 3a. mux select bus (B.Cu only)
# Fixed "snake" through each mux group: a 3-line trunk just above the muxes (y 105.1 / 105.55 /
# 106.0 for S2 / S1 / S0), at each mux the lines dive between the two pad rows (x X+0.6 / X /
# X-0.6), turn into their pins (9 = C = S2 on top, 10 = S1, 11 = S0) from the inside, leave
# through the pad's outer end and climb back to the trunk (x X+3.8 / 4.25 / 4.7).  No crossings,
# nothing on F.Cu, and the Y-input pins below stay free.  The grid router then joins the left
# group to the right group (under the thumbs, along the bottom edge) and the right group to the
# MCU (pins 9-11 = PC1-PC3).
SEL = {"MUX_S0": dict(pin="11", y=106.0, dive=-0.6, out=4.7),
       "MUX_S1": dict(pin="10", y=105.55, dive=0.0, out=4.25),
       "MUX_S2": dict(pin="9", y=105.1, dive=0.6, out=3.8)}
GROUPS = [MUX_REFS[:7], MUX_REFS[7:]]
sel_ends = {s: [] for s in SEL}            # per group: (first dive top item, last exit top item)
for grp in GROUPS:
    for s, d in SEL.items():
        prev = None
        first = last = None
        for ref in grp:
            X = kxy(FP[ref].GetPosition())[0]
            py = pad_xy(ref, d["pin"])[1]
            pts = [(X + d["dive"], d["y"]), (X + d["dive"], py), (X + d["out"], py), (X + d["out"], d["y"])]
            if prev is not None:
                pts = [prev] + pts
            items = add_track(s, BCU, pts, W_SIG)
            if first is None:
                first = items[0]
            last = items[-1]
            prev = (X + d["out"], d["y"])
        sel_ends[s].append((first, last))
# GND pins 6-8 of every mux joined on their outer ends, one GND via west of them
for ref in MUX_REFS:
    X = kxy(FP[ref].GetPosition())[0]
    y6, y8 = pad_xy(ref, "6")[1], pad_xy(ref, "8")[1]
    add_track("GND", BCU, [(X - 2.9, y8), (X - 2.9, y6)], 0.3)
    add_track("GND", BCU, [(X - 2.9, (y6 + y8) / 2), (X - 4.3, (y6 + y8) / 2)], 0.3)
    add_via("GND", X - 4.3, (y6 + y8) / 2)
for it in list(board.GetTracks()):
    grid.burn(it)
# left group -> right group: down past U207's right side, along the bottom edge under the thumb
# cluster, up west of U208 (fixed geometry; order kept without crossings)
X7 = kxy(FP[GROUPS[0][-1]].GetPosition())[0]
for s, (xl, yb, xr) in (("MUX_S0", (X7 + 5.2, 121.5, 148.9)), ("MUX_S1", (X7 + 5.65, 121.05, 148.45)),
                        ("MUX_S2", (X7 + 6.1, 120.6, 148.0))):
    (l_first, l_last), (r_first, r_last) = sel_ends[s]
    y = SEL[s]["y"]
    xa = kxy(l_last.GetEnd())[0]
    xb = kxy(r_first.GetStart())[0]
    add_track(s, BCU, [(xa, y), (xl, y), (xl, yb), (xr, yb), (xr, y), (xb, y)], W_SIG)
for it in list(board.GetTracks()):
    grid.burn(it)
# right group -> MCU: over the SWD header, down at x 190.5-191.5, straight east into pins 9-11
for s, xd in (("MUX_S0", 190.5), ("MUX_S1", 191.0), ("MUX_S2", 191.5)):
    (l_first, l_last), (r_first, r_last) = sel_ends[s]
    y = SEL[s]["y"]
    xa = kxy(r_last.GetEnd())[0]
    pin = [p for p in pads_of(s) if p.GetParentFootprint().GetReference() == MCU][0]
    px, py = kxy(pin.GetPosition())
    add_track(s, BCU, [(xa, y), (xd, y), (xd, py), (px, py)], W_SIG)
for it in list(board.GetTracks()):
    grid.burn(it)
log("select bus done, failed so far: %d" % len(FAILED), FAILED)
if args.stop_after == "select":
    board.Save(PCB); sys.exit(0)

# ---------------------------------------------------------------- analog penalty map
DIGITAL = ["MUX_S0", "MUX_S1", "MUX_S2", "USB_DP", "USB_DM", "HEXT_IN", "HEXT_OUT", "LED_GATE",
           "SWDIO", "SWCLK", "NRST", "BOOT0", "SCAN_STROBE", "USB_FS_DM", "USB_FS_DP", "LED_5V"]
ANALOG_KEEPOUT = [(190.0, 112.8, 202.0, 122.3),     # crystal + its caps (key-area mm box)
                  (214.0, 104.0, 237.0, 122.3)]     # USB connector / ESD / pair corner


def analog_pen():
    pen = np.zeros((2, grid.ny, grid.nx), np.float32)
    for d in DIGITAL:
        grid.penalise(pen, d, (F_, B_), 1.0, 2.0)
    for x0, y0, x1, y1 in ANALOG_KEEPOUT:
        pen[:, (grid.ys >= y0) & (grid.ys <= y1), :][:, :, (grid.xs >= x0) & (grid.xs <= x1)] += 0
        jj = (grid.ys >= y0) & (grid.ys <= y1)
        ii = (grid.xs >= x0) & (grid.xs <= x1)
        pen[np.ix_([0, 1], jj, ii)] += 30.0
    return pen


# ---------------------------------------------------------------- 3b. mux outputs (analog)
PEN_A = analog_pen()
mux_inputs = [n for n in ["MUX%d_OUT" % m for m in range(10)]]
order = sorted(mux_inputs, key=lambda n: kxy([p for p in pads_of(n) if
                                              p.GetParentFootprint().GetReference() == MCU][0].GetPosition()))
order.sort(key=lambda n: (0 if n == "MUX9_OUT" else 1))
for n_ in order:
    com = [p for p in pads_of(n_) if p.GetParentFootprint().GetReference() != MCU]
    pin = [p for p in pads_of(n_) if p.GetParentFootprint().GetReference() == MCU]
    connect(n_, com + tracks_of(n_), pin, "muxout", pen=PEN_A)
log("mux outputs done, failed so far: %d" % len(FAILED), FAILED)
if not args.full:
    # Default stops here: everything above is tested; the stages below (sense lines, power,
    # fan-out, LED_5V, Freerouting) are written but not yet run to completion (see HANDOFF.md).
    for z in board.Zones():
        z.SetIslandRemovalMode(pcbnew.ISLAND_REMOVAL_MODE_ALWAYS)
    pcbnew.ZONE_FILLER(board).Fill(board.Zones())
    board.Save(PCB)
    board = pcbnew.LoadBoard(PCB)
    c = board.GetConnectivity(); c.RecalculateRatsnest()
    log("saved partial board; unrouted connections (ratsnest) %d" % c.GetUnconnectedCount(False))
    for f in os.listdir(KICAD):
        if f.endswith(".lck"):
            os.remove(os.path.join(KICAD, f))
    sys.exit(0)

# ---------------------------------------------------------------- 3c. sensor lines (analog)
PEN_A = analog_pen()
jobs = []
for n, key in enumerate(KEYS, start=1):
    nn = "SENSE_" + key["id"]
    src = [pad("R%d" % n, "2"), pad("C%d" % (100 + n), "2")] + tracks_of(nn)
    dst = [p for p in pads_of(nn) if p.GetParentFootprint().GetReference() in MUX_REFS]
    d = math.dist(kxy(src[0].GetPosition()), kxy(dst[0].GetPosition()))
    jobs.append((d, nn, src, dst))
jobs.sort(key=lambda j: -j[0])            # longest first: they get the straightest channels
for d, nn, src, dst in jobs:
    connect(nn, src, dst, "analog", pen=PEN_A)
log("sense lines done, failed so far: %d" % len(FAILED), FAILED)
if args.stop_after == "analog":
    board.Save(PCB); sys.exit(0)

# ---------------------------------------------------------------- helpers: copper islands
def islands(netname):
    """group a net's pads/tracks/vias into electrically joined islands (shared grid cells on a
    layer; vias and through-hole pads join F and B).  Returns a list of item lists."""
    items = pads_of(netname) + tracks_of(netname)
    parent = list(range(len(items)))

    def find(a):
        while parent[a] != a:
            parent[a] = parent[parent[a]]
            a = parent[a]
        return a
    seen = {}
    for k, it in enumerate(items):
        m = grid.mask([it])
        for l, j, i in zip(*np.nonzero(m)):
            c = (int(l), int(j), int(i))
            if c in seen:
                ra, rb = find(k), find(seen[c])
                if ra != rb:
                    parent[ra] = rb
            else:
                seen[c] = k
    groups = {}
    for k, it in enumerate(items):
        groups.setdefault(find(k), []).append(it)
    return list(groups.values())


def has_via(group):
    return any(isinstance(t, pcbnew.PCB_VIA) or (isinstance(t, pcbnew.PAD) and t.HasHole()) for t in group)


POUR_F = np.zeros((grid.ny, grid.nx), bool)          # where the F.Cu +3V3A pour exists
POUR_F[:, grid.xs >= -1.2 + 0.6] = True
POUR_F[np.ix_(grid.ys >= 104.0, grid.xs >= 191.0)] = False


def fanout(netname, group, radius=4.0, region=None):
    """short B.Cu track from the group's copper to the nearest cell where a via fits, plus via"""
    net_ = net(netname).GetNetCode()
    vok = (((grid.vown[0] == 0) | (grid.vown[0] == net_)) & ((grid.vown[1] == 0) | (grid.vown[1] == net_)) &
           ((grid.own[0] == 0) | (grid.own[0] == net_)) & ((grid.own[1] == 0) | (grid.own[1] == net_)))
    if region is not None:
        vok &= region
    start = grid.mask(group)
    js, is_ = np.nonzero(start[1] | start[0])
    if not len(js):
        return False
    win = np.zeros_like(vok)
    r = int(radius / grid.g)
    win[max(0, js.min() - r):js.max() + r + 1, max(0, is_.min() - r):is_.max() + r + 1] = True
    goal = np.zeros((2, grid.ny, grid.nx), bool)
    goal[1] = vok & win
    goal[0] = vok & win
    if (goal & start).any():                       # a via fits right on the copper
        l, j, i = [int(v[0]) for v in np.nonzero(goal & start)]
        x, y = grid.xs[i], grid.ys[j]
        for it in add_via(netname, x, y):
            grid.burn(it)
        return True
    path = grid.route(netname, start, goal, COST["power"], layers=(B_,), via_ok=False, limit=300_000)
    if path is None:
        return False
    items = grid.commit(netname, path, 0.3, lambda n, l, pts, w: add_track(n, l, pts, w),
                        lambda n, x, y: add_via(n, x, y))
    x, y = grid.cxy(path[-1][1])
    for it in add_via(netname, x, y):
        grid.burn(it)
    return True


# ---------------------------------------------------------------- 3d. long power and control nets
PEN_D = np.zeros((2, grid.ny, grid.nx), np.float32)      # digital / power: keep off analog copper
for n in [x for x in (net_.GetNetname() for net_ in board.GetNetsByName().values())
          if x.startswith("SENSE_") or x.endswith("_OUT")]:
    grid.penalise(PEN_D, n, (F_, B_), 1.0, 2.0)
POWER_JOBS = [  # (net, root pads, target pads, width)
    ("VBUS", [pad("J1", "A4"), pad("J1", "A9"), pad("J1", "B4"), pad("J1", "B9")],
     [pad("C301", "1"), pad("U301", "1"), pad("U301", "3"), pad("R400", "1"), pad("Q1", "2")], W_VBUS),
    ("+3V3", [pad("U301", "5")], [pad("C303", "1"), pad("FB1", "1"), pad("C323", "1")], W_3V3),
    ("LED_GATE", [pad("U300", "61")], [pad("Q1", "1"), pad("R400", "2")], W_SIG),
]
for n_, root, targets, w in POWER_JOBS:
    route_tree(n_, root + tracks_of(n_), targets, "power", width=w, pen=PEN_D, wide=w > 0.3)
log("power nets done, failed so far: %d" % len(FAILED), FAILED)

# ---------------------------------------------------------------- 3e. +3V3A in the MCU corner
# (no F.Cu pour there): VDDA pin 13, its caps and TP4 joined, then one via into the pour
corner = [pad("C325", "1"), pad("C324", "1"), pad("U300", "13"), pad("TP4", "1")]
route_tree("+3V3A", [corner[0]], corner[1:], "power", width=0.3, pen=PEN_D)
fanout("+3V3A", [corner[0]] + tracks_of("+3V3A"), radius=8.0, region=POUR_F)

# ---------------------------------------------------------------- 3f. plane fan-out vias
for n_ in ("GND", "+3V3A"):
    groups = islands(n_)
    todo = [g for g in groups if not has_via(g) and any(isinstance(t, pcbnew.PAD) for t in g)]
    ok = 0
    for g in todo:
        if fanout(n_, g, region=POUR_F if n_ == "+3V3A" else None):
            ok += 1
    log("%s fan-out: %d islands without a via, %d given one" % (n_, len(todo), ok))

# ---------------------------------------------------------------- 3g. LED_5V leftovers (DNP)
groups = islands("LED_5V")
groups.sort(key=lambda g: -len(g))
tree = list(groups[0])
for g in groups[1:]:
    connect("LED_5V", tree, g, "power", width=W_LED5, pen=PEN_D)
log("LED_5V done; grid router failures: %d" % len(FAILED), FAILED)
if args.stop_after == "grid":
    board.Save(PCB); sys.exit(0)

# ================================================================ 4. FREEROUTING FOR THE REST
for t in board.GetTracks():
    t.SetLocked(True)                       # exported as (type fix): Freerouting may not move them
os.makedirs(SCRATCH, exist_ok=True)
dsn, ses = os.path.join(SCRATCH, "steno.dsn"), os.path.join(SCRATCH, "steno.ses")
for f in (dsn, ses):
    if os.path.exists(f):
        os.remove(f)
if not args.no_freerouting:
    assert pcbnew.ExportSpecctraDSN(board, dsn)
    txt = open(dsn).read()
    # inner layers are solid GND planes: no routing there
    txt = re.sub(r"\(layer (In\d\.Cu)\s*\(type signal\)", r"(layer \1 (type power)", txt)
    open(dsn, "w").write(txt)
    cmd = ["nice", "-n", "10"] + FREEROUTING + ["-de", dsn, "-do", ses, "-mp", str(FREEROUTING_PASSES), "-mt", "4"]
    log("freerouting:", " ".join(cmd))
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=3600)
    open(os.path.join(SCRATCH, "freerouting.log"), "w").write(r.stdout + r.stderr)
    if os.path.exists(ses):
        n_before = len(list(board.GetTracks()))
        assert pcbnew.ImportSpecctraSES(board, ses)
        log("freerouting added %d track/via items" % (len(list(board.GetTracks())) - n_before))
    else:
        log("freerouting produced no session file; see", os.path.join(SCRATCH, "freerouting.log"))

# ================================================================ 5. POURS, SAVE, REPORT
for z in board.Zones():
    z.SetIslandRemovalMode(pcbnew.ISLAND_REMOVAL_MODE_ALWAYS)
pcbnew.ZONE_FILLER(board).Fill(board.Zones())
board.Save(PCB)
board = pcbnew.LoadBoard(PCB)
c = board.GetConnectivity()
c.RecalculateRatsnest()
n_tracks = sum(1 for t in board.GetTracks() if t.Type() == pcbnew.PCB_TRACE_T)
n_vias = sum(1 for t in board.GetTracks() if t.Type() == pcbnew.PCB_VIA_T)
log("saved %s: %d tracks, %d vias, unrouted connections (ratsnest) %d"
    % (PCB, n_tracks, n_vias, c.GetUnconnectedCount(False)))
for f in os.listdir(KICAD):
    if f.endswith(".lck"):
        os.remove(os.path.join(KICAD, f))
