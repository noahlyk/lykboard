#!/usr/bin/env python3
"""Checks KiCad's DRC does not do, on receiver.kicad_pcb (full mode: the board must be routed):
 * every track is at 0 / 45 / 90 degrees;
 * no visible right angle: two tracks of a net meeting on a layer outside a pad or via never turn by 90 degrees or more;
 * every net pad list matches generate.py's table (nothing lost or added);
 * pin / net audit of the BC840M against Fanstel's pin table (datasheet v1.08, p. 13-14): USB, supply, reset, SWD, LED, button,
   GND pads, and the pins that must stay open (DCCH, NFC P0.09 / P0.10, 32 kHz crystal pins);
 * antenna: the module's block hangs >= 5.5 mm beyond the board end (Fanstel p. 15), and no copper of any kind (track, via, pad,
   pour) lies in the antenna keep-out strip at the board end, on either layer;
 * USB: routed length of D+ and D- (plug to module, through the clamp and the 22 ohm part), skew < 0.5 mm, total < 20 mm, vias
   on the pair (reported);
 * placement: courtyards of all parts do not overlap and sit inside the outline (module and plug excepted, they overhang by
   design), every pad of a different part is >= 0.2 mm from the next, 3D models match the datasheet envelope (plug, module),
   hand-solder access (every non-module pad has a side with 0.5 mm of free board beside it), LDO thermal estimate;
 * every via ring is >= 0.15 mm from every SMD pad, same net or not (mask expansion 0: that is the mask dam, so solder
   cannot run into the via); every mask dam between different nets is >= 0.1 mm (DRC, solder_mask_min_width);
 * every footprint with a body names a 3D model that exists.
Run: python3 pcb/receiver/tools/check.py (also runs DRC through kicad-cli and fails on any violation or unconnected item)."""
import math
import os
import re
import subprocess
import sys
import tempfile

import pcbnew

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import generate as g  # noqa: E402

MODELS = "/usr/share/kicad/3dmodels"
bad = []
board = pcbnew.LoadBoard(g.OUT)
tracks = [t for t in board.GetTracks() if t.GetClass() == "PCB_TRACK"]
vias = [t for t in board.GetTracks() if t.GetClass() == "PCB_VIA"]
pads = [p for f in board.GetFootprints() for p in f.Pads()]
xy = lambda v: (round(pcbnew.ToMM(v.x) - g.OX, 3), round(pcbnew.ToMM(v.y) - g.OY, 3))

ROUTED = bool(g.ROUTES)
if not ROUTED:
    bad.append("board is not routed (generate.ROUTES is empty)")
ends = {}
for t in (tracks if ROUTED else []):
    a, b = xy(t.GetStart()), xy(t.GetEnd())
    ang = math.degrees(math.atan2(b[1] - a[1], b[0] - a[0])) % 45
    if min(ang, 45 - ang) > 0.6:
        bad.append(f"angle: {t.GetNetname()} {a}-{b}")
    for p, q in ((a, b), (b, a)):
        ends.setdefault((t.GetLayer(), p), []).append((math.atan2(q[1] - p[1], q[0] - p[0]), t))
for (layer, p), items in ends.items():
    pos = pcbnew.VECTOR2I(pcbnew.FromMM(g.OX + p[0]), pcbnew.FromMM(g.OY + p[1]))
    if any(pad.IsOnLayer(layer) and pad.HitTest(pos) for pad in pads) or any(v.HitTest(pos) for v in vias):
        continue
    for i in range(len(items)):
        for j in range(i + 1, len(items)):
            inner = abs(math.degrees(items[i][0] - items[j][0])) % 360
            inner = min(inner, 360 - inner)
            if len(items) == 2 and inner < 134:
                bad.append(f"corner of {inner:.0f} deg: {items[i][1].GetNetname()} at {p}")
            if len(items) > 2 and 80 < inner < 100:
                bad.append(f"right-angle T: {items[i][1].GetNetname()} at {p}")

VIA_GAP = 0.15
for v in (vias if ROUTED else []):
    c = v.GetPosition()
    r = pcbnew.ToMM(v.GetWidth(pcbnew.F_Cu)) / 2
    for p in pads:
        box = p.GetBoundingBox()
        if p.GetShape() == pcbnew.PAD_SHAPE_CIRCLE:          # exact for the module's and the test pads' round copper
            gap = pcbnew.ToMM(int(math.hypot(p.GetPosition().x - c.x, p.GetPosition().y - c.y))) - pcbnew.ToMM(box.GetWidth()) / 2 - r
        else:
            dx = max(box.GetLeft() - c.x, 0, c.x - box.GetRight())
            dy = max(box.GetTop() - c.y, 0, c.y - box.GetBottom())
            gap = pcbnew.ToMM(int(math.hypot(dx, dy))) - r
        if gap < VIA_GAP - 0.001:
            bad.append(f"via {v.GetNetname()} {xy(c)} is {gap:.3f} mm from pad {p.GetParentFootprint().GetReference()}.{p.GetNumber()}")

want = {}
for ref, row in g.PARTS.items():
    for num, net in row[6].items():
        want[(ref, num)] = g.netname(net)
for ref, net, *_ in g.SWD:
    want[(ref, "1")] = net
got = {(f.GetReference(), p.GetNumber()): p.GetNetname() for f in board.GetFootprints() for p in f.Pads() if p.GetNetname()}
for k in sorted(set(want) | set(got)):
    if want.get(k) != got.get(k):
        bad.append(f"net: {k} want {want.get(k)} got {got.get(k)}")

hang = g.STEP_Y + 4.85 - g.L
if hang < g.HANG - 0.001:
    bad.append(f"antenna block hangs only {hang:.2f} mm beyond the board (want >= {g.HANG})")
for item, name in [(t, "track") for t in tracks] + [(v, "via") for v in vias] + [(p, "pad") for p in pads]:
    if pcbnew.ToMM(item.GetBoundingBox().GetBottom()) - g.OY > g.KEEPOUT_Y + 0.001:
        bad.append(f"antenna keep-out: {name} reaches y {pcbnew.ToMM(item.GetBoundingBox().GetBottom()) - g.OY:.2f} (keep-out starts at {g.KEEPOUT_Y:.2f}) at {xy(item.GetPosition())}")
for z in board.Zones():
    if z.GetIsRuleArea():
        continue
    for layer in (pcbnew.F_Cu, pcbnew.B_Cu):
        if not z.IsOnLayer(layer):
            continue
        poly = z.GetFilledPolysList(layer)
        if poly.OutlineCount() == 0:
            bad.append(f"ground pour empty on layer {layer}")
            continue
        if pcbnew.ToMM(poly.BBox().GetBottom()) - g.OY > g.KEEPOUT_Y + 0.001:
            bad.append(f"antenna keep-out: ground pour on layer {layer} reaches y {pcbnew.ToMM(poly.BBox().GetBottom()) - g.OY:.2f}")

# placement: courtyards
fps = [f for f in board.GetFootprints() if not f.GetReference().startswith("TP")]
court = {f.GetReference(): f.GetCourtyard(pcbnew.F_CrtYd) for f in fps}
refs = sorted(court)
for i, a in enumerate(refs):
    for b in refs[i + 1:]:
        if court[a].Collide(court[b], 0):
            bad.append(f"courtyards overlap: {a} / {b}")
hw = g.W / 2
for r, c in court.items():
    bb = c.BBox()
    x1, x2 = pcbnew.ToMM(bb.GetLeft()) - g.OX, pcbnew.ToMM(bb.GetRight()) - g.OX
    y1, y2 = pcbnew.ToMM(bb.GetTop()) - g.OY, pcbnew.ToMM(bb.GetBottom()) - g.OY
    if r == "J1":
        continue
    if r == "U1":                    # module body (courtyard less its 0.25 margin) must stay on the board sideways; it overhangs the end by design
        if x1 + 0.25 < -hw + 0.2 or x2 - 0.25 > hw - 0.2 or y2 - 0.25 - g.L > 0.7:
            bad.append(f"module body out of bounds: x {x1 + 0.25:.2f}..{x2 - 0.25:.2f}, {y2 - 0.25 - g.L:.2f} mm past the end")
        continue
    if x1 < -hw + 0.2 or x2 > hw - 0.2 or y2 > g.L - 0.2:
        bad.append(f"courtyard of {r} outside the board edge keep-in: x {x1:.2f}..{x2:.2f} y {y1:.2f}..{y2:.2f}")

# placement: pad-to-pad gap between different parts (DRC already enforces 0.15 on different nets; this is the hand-solder habit)
worst = 9.0
for i, a in enumerate(fps):
    for b in fps[i + 1:]:
        for pa in a.Pads():
            for pb in b.Pads():
                if pa.GetLayer() != pb.GetLayer() and not (pa.IsOnLayer(pcbnew.F_Cu) and pb.IsOnLayer(pcbnew.F_Cu)):
                    continue
                ba, bb_ = pa.GetBoundingBox(), pb.GetBoundingBox()
                dx = max(ba.GetLeft() - bb_.GetRight(), bb_.GetLeft() - ba.GetRight(), 0)
                dy = max(ba.GetTop() - bb_.GetBottom(), bb_.GetTop() - ba.GetBottom(), 0)
                d = pcbnew.ToMM(int(math.hypot(dx, dy)))
                if d < 0.2:
                    bad.append(f"pads {a.GetReference()}.{pa.GetNumber()} / {b.GetReference()}.{pb.GetNumber()} only {d:.2f} mm apart")
                worst = min(worst, d)
print(f"placement: smallest pad-to-pad gap between different parts ~{worst:.2f} mm (bounding-circle estimate, pessimistic)")

# placement: models match the datasheet envelope (build123d from the cad venv; skipped if absent)
VENV = os.path.expanduser("~/.cache/steno-cad-venv/bin/python")
ENVELOPE = {"type-c-31-g-03.step": (-5.05, 5.05, -1.05, 12.5, -0.95, 1.45),      # HRO drawing: 10.10 ears, 13.60 tip to tail, sunk 0.95, 2.40 high
            "bc840m.step": (-6.46, 3.54, -3.15, 8.87, 0.0, 1.5)}                  # Fanstel p. 10: 7.0 x 12.02, 1.5 high, grid-centred
if os.path.exists(VENV):
    for name, want in ENVELOPE.items():
        out = subprocess.run([VENV, "-I", "-c", "import sys;from build123d import import_step;b=import_step(sys.argv[1]).bounding_box();"
                              "print(b.min.X,b.max.X,b.min.Y,b.max.Y,b.min.Z,b.max.Z)", os.path.join(g.ROOT, "3d", name)],
                             capture_output=True, text=True).stdout.split()
        bbox = tuple(float(v) for v in out)
        if len(bbox) != 6 or any(abs(a - b) > 0.06 for a, b in zip(bbox, want)):
            bad.append(f"3D model {name}: bbox {bbox} differs from datasheet envelope {want}")
else:
    print("note: cad venv missing, 3D envelope check skipped")

# USB: routed length of D+ / D- (the three net segments of each line: plug-clamp, clamp-resistor, resistor-module)
def routed_len(nets_):
    return sum(pcbnew.ToMM(t.GetLength()) for t in tracks if t.GetNetname() in nets_)
ldp, ldm = routed_len({"USB_DP", "ESD_DP", "DP"}), routed_len({"USB_DM", "ESD_DM", "DM"})
nvia = {n: sum(1 for v in vias if v.GetNetname() in grp) for n, grp in (("D+", {"USB_DP", "ESD_DP", "DP"}), ("D-", {"USB_DM", "ESD_DM", "DM"}))}
print(f"USB routed length (track only): D+ {ldp:.2f} mm, D- {ldm:.2f} mm, skew {abs(ldp - ldm):.2f} mm, vias D+ {nvia['D+']} / D- {nvia['D-']}")
if ROUTED:
    if abs(ldp - ldm) >= 0.5:
        bad.append(f"USB skew {abs(ldp - ldm):.2f} mm (limit 0.5)")
    if max(ldp, ldm) > 20:
        bad.append(f"USB line {max(ldp, ldm):.1f} mm long (limit 20)")

print(f"LDO thermal: worst case 5.5 V in, 3.3 V out, 0.1 A (radio 15 mA + LED 3 mA typical) = {(5.5 - 3.3) * 0.1 * 1000:.0f} mW; "
      "SOT-23-5 on a poured 2-layer board dissipates 400+ mW at 25 C")

# BC840M pin audit against Fanstel's pin table (datasheet v1.08 p. 13-14); module pad -> (Fanstel name, nRF52840 pin, net or None = open)
DS = {"A4": ("D+", "USB D+", "DP"), "A5": ("D-", "USB D-", "DM"), "B5": ("VBUS", "5 V for the USB regulator", "VBUSF"),
      "A7": ("VDDH", "high-voltage supply", "+3V3"), "F5": ("VDD", "supply 1.7-3.6 V", "+3V3"), "A6": ("DCCH", "DC/DC out (VDDH mode only)", None),
      "B4": ("P0.18", "GPIO / nRESET", "RESET"), "B1": ("SWDIO", "debug data", "SWDIO"), "C1": ("SWDCLK", "debug clock", "SWCLK"),
      "G7": ("P0.05", "LED", "LED"), "G1": ("P0.30", "button", "BTN"),
      "D2": ("P0.09", "NFC antenna pin", None), "E2": ("P0.10", "NFC antenna pin", None),
      "F6": ("P0.00/XL1", "32.768 kHz crystal", None), "F7": ("P0.01/XL2", "32.768 kHz crystal", None)}
DS.update({p: ("GND", "ground", "GND") for p in ("G0", "G4", "G5", "G6", "H4", "H5", "H6", "H7")})
u1 = {p.GetNumber(): p.GetNetname() for f in board.GetFootprints() if f.GetReference() == "U1" for p in f.Pads()}
for pad_, (name, what, want_net) in DS.items():
    have = u1.get(pad_, "")
    if have != (want_net or ""):
        bad.append(f"pin audit: U1.{pad_} ({name}, {what}) is on '{have}', datasheet use wants '{want_net or 'open'}'")
used = {k for k, v in u1.items() if v}
if used != {k for k, v in DS.items() if v[2]}:
    bad.append(f"pin audit: module pads with a net {sorted(used ^ {k for k, v in DS.items() if v[2]})} are not in the audit table")

# hand-solder access: every pad of a non-module part has a side with 0.5 mm of board free of any other part's courtyard
def courtyard_hit(rect, skip):
    poly = pcbnew.SHAPE_POLY_SET()
    poly.NewOutline()
    for x, y in rect:
        poly.Append(pcbnew.VECTOR2I(pcbnew.FromMM(g.OX + x), pcbnew.FromMM(g.OY + y)))
    return any(court[r].Collide(poly, 0) for r in court if r not in skip)
for f in fps:
    ref = f.GetReference()
    if ref == "U1":
        continue
    for p in f.Pads():
        bb = p.GetBoundingBox()
        x1, x2 = pcbnew.ToMM(bb.GetLeft()) - g.OX, pcbnew.ToMM(bb.GetRight()) - g.OX
        y1, y2 = pcbnew.ToMM(bb.GetTop()) - g.OY, pcbnew.ToMM(bb.GetBottom()) - g.OY
        strips = [[(x1 - 0.5, y1), (x1, y1), (x1, y2), (x1 - 0.5, y2)], [(x2, y1), (x2 + 0.5, y1), (x2 + 0.5, y2), (x2, y2)],
                  [(x1, y1 - 0.5), (x2, y1 - 0.5), (x2, y1), (x1, y1)], [(x1, y2), (x2, y2), (x2, y2 + 0.5), (x1, y2 + 0.5)]]
        free = [s_ for s_ in strips if not courtyard_hit(s_, {ref}) and all(-hw + 0.1 < px < hw - 0.1 and 0.1 < py < g.L - 0.1 for px, py in s_)]
        if not free and not (ref == "J1" or ref.startswith("TP")):
            bad.append(f"hand-solder access: {ref}.{p.GetNumber()} has no side with 0.5 mm free")

for f in board.GetFootprints():
    if f.GetReference().startswith("TP"):
        continue
    paths = [m.m_Filename for m in f.Models()]
    if not paths:
        bad.append(f"{f.GetReference()}: no 3D model")
    for m in paths:
        real = m.replace("${KIPRJMOD}", g.ROOT).replace("${KICAD10_3DMODEL_DIR}", MODELS)
        if not os.path.exists(real):
            bad.append(f"{f.GetReference()}: 3D model missing: {m}")

with tempfile.TemporaryDirectory() as tmp:
    rpt = os.path.join(tmp, "drc.rpt")
    subprocess.run(["kicad-cli", "pcb", "drc", "--severity-all", "--refill-zones", "-o", rpt, g.OUT],
                   check=True, capture_output=True)
    text = open(rpt).read()
for what in ("DRC violations", "unconnected pads", "Footprint errors"):
    n = int(re.search(rf"Found (\d+) {what}", text).group(1))
    print(f"DRC: {n} {what}")
    if n:
        bad.append(f"DRC: {n} {what}")

print("\n".join(bad) if bad else f"ok: {len(tracks)} tracks, {len(vias)} vias, {len(got)} netted pads")
sys.exit(1 if bad else 0)
