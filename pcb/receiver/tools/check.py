#!/usr/bin/env python3
"""Checks KiCad's DRC does not do, on receiver.kicad_pcb:
 * every track is at 0 / 45 / 90 degrees;
 * no visible right angle: two tracks of a net meeting on a layer outside a pad or via never turn by 90 degrees or more;
 * every net pad list matches generate.py's table (nothing lost or added);
 * no copper (tracks, vias, pads, zone fill) in the antenna keep-out;
 * every via ring is >= 0.15 mm from every SMD pad, same net or not (mask expansion 0: that is the mask dam, so solder
   cannot run into the via);
 * every footprint with a body names a 3D model that exists.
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

ends = {}
for t in tracks:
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
for v in vias:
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

zone = [z for z in board.Zones() if z.GetZoneName() == "antenna"]
if not zone:
    bad.append("no antenna keep-out")
for item, name in [(t, "track") for t in tracks] + [(v, "via") for v in vias] + [(p, "pad") for p in pads]:
    if pcbnew.ToMM(item.GetBoundingBox().GetBottom()) - g.OY > g.KEEPOUT_Y:
        bad.append(f"{name} in the antenna keep-out at {xy(item.GetPosition())}")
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
        if pcbnew.ToMM(poly.BBox().GetBottom()) - g.OY > g.KEEPOUT_Y + 0.01:
            bad.append("pour reaches into the antenna keep-out")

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

print("\n".join(bad) if bad else f"ok: {len(tracks)} tracks, {len(vias)} vias, {len(got)} netted pads, no right angles, keep-out clear")
sys.exit(1 if bad else 0)
