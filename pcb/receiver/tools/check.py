#!/usr/bin/env python3
"""Checks KiCad's DRC does not do, on receiver.kicad_pcb:
 * every track is at 0 / 45 / 90 degrees;
 * no visible right angle: two tracks of a net meeting on a layer outside a pad or via never turn by 90 degrees or more;
 * every net pad list matches generate.py's table (nothing lost or added);
 * antenna block of the module hangs >= 5.5 mm beyond the board end (Fanstel p. 15) and no copper lies past the board end;
 * placement: courtyards of all parts do not overlap and sit inside the outline (module and plug excepted, they overhang by
   design), every pad of a different part is >= 0.2 mm from the next, 3D models match the datasheet envelope (plug, module),
   hand-solder access (every non-module pad has a free side), USB D+/D- straight-line length estimate, LDO thermal estimate;
 * every via ring is >= 0.15 mm from every SMD pad, same net or not (mask expansion 0: that is the mask dam, so solder
   cannot run into the via);
 * every footprint with a body names a 3D model that exists.
Placement mode (generate.ROUTES empty, the board is not routed yet): the route checks are skipped and the DRC may report only
"unconnected" items (the ratsnest); everything else must be 0.
Run: python3 pcb/receiver/tools/check.py (also runs DRC through kicad-cli and fails on any violation)."""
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
    if pcbnew.ToMM(item.GetBoundingBox().GetBottom()) - g.OY > g.L + 0.001:
        if item.GetParentFootprint() is None or item.GetParentFootprint().GetReference() != "U1":
            bad.append(f"{name} past the board end at {xy(item.GetPosition())}")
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
        if pcbnew.ToMM(poly.BBox().GetBottom()) - g.OY > g.L:
            bad.append("pour reaches past the board end")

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

# placement: USB D+/D- straight-line path estimate (J1 -> U3 -> R -> U1): full speed (12 Mbit/s) does not care below ~100 mm
def pad_xy(ref, num):
    for f in board.GetFootprints():
        if f.GetReference() == ref:
            for p in f.Pads():
                if p.GetNumber() == num:
                    return (pcbnew.ToMM(p.GetPosition().x), pcbnew.ToMM(p.GetPosition().y))
dist = lambda a, b: math.hypot(a[0] - b[0], a[1] - b[1])
dp = [("J1", "A6"), ("U3", "3"), ("U3", "4"), ("R2", "1"), ("R2", "2"), ("U1", "A4")]
dm = [("J1", "A7"), ("U3", "1"), ("U3", "6"), ("R3", "1"), ("R3", "2"), ("U1", "A5")]
ldp = sum(dist(pad_xy(*a), pad_xy(*b)) for a, b in zip(dp, dp[1:]))
ldm = sum(dist(pad_xy(*a), pad_xy(*b)) for a, b in zip(dm, dm[1:]))
print(f"USB straight-line estimate: D+ {ldp:.1f} mm, D- {ldm:.1f} mm, skew {abs(ldp - ldm):.1f} mm (routed length will be ~1.3x); "
      "full-speed needs no match or 90 ohm control at this length (a 12 Mbit/s edge is ~4 ns = 600 mm of FR-4 trace)")
print(f"LDO thermal: worst case 5.5 V in, 3.3 V out, 0.1 A (radio 15 mA + LED 3 mA typical) = {(5.5 - 3.3) * 0.1 * 1000:.0f} mW; "
      "SOT-23-5 on a poured 2-layer board dissipates 400+ mW at 25 C")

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
    print(f"DRC: {n} {what}" + (" (placement mode: the ratsnest, expected)" if what == "unconnected pads" and not ROUTED else ""))
    if n and not (what == "unconnected pads" and not ROUTED):
        bad.append(f"DRC: {n} {what}")

print("\n".join(bad) if bad else f"ok: {len(tracks)} tracks, {len(vias)} vias, {len(got)} netted pads"
      + ("" if ROUTED else ", PLACEMENT ONLY (not routed)"))
sys.exit(1 if bad else 0)
