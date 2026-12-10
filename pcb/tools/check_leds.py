#!/usr/bin/env python3
"""LED checks (docs/leds.md): chain, cut-out geometry, copper around the cut-outs, the 5 V rails.

    python3 tools/check_leds.py [--pcb kicad/steno.kicad_pcb]

 * exactly 76 LEDs, one per key; every LED of pcb/led-chain.json is on the board (B.Cu), in chain order: DIN of index i+1 is on the net DOUT of index i drives, the first
   DIN is on the net behind R504, the last DOUT is open, and no other LED exists; keys in led_chain.NO_LED have none;
 * each LED sits on the switch's clear light opening (Gateron drawing, 600 dpi: 3.95 .. 5.93 mm from the centre, opposite the sensor): lens centred
   on it, the 3.2 x 2.8 body covering it, the cut-out inside the board outline;
 * HARD RULE (owner), all 76 keys, no exceptions: Hall sensor SOUTH of the switch centre, LED window NORTH, in the key's own (tilted) frame;
 * no copper (track, via, pad, any layer) other than the LED's own pads within 0.30 mm of a cut-out edge (the house copper-to-edge rule), and
   no cut-out near a standoff, switch hole or other cut-out;
 * the lens ends below the top face of the board (0.84 mm of lens in a 1.2 mm board): nothing pokes through the top;
 * LED_5V: every track at least 0.3 mm wide away from the pads' own stubs, every LED pad 3 connected; reports the share on B.Cu.
Exit 1 on a violation."""
import argparse
import json
import math
import os
import sys

import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import led_chain  # noqa: E402
import led_sites as LS  # noqa: E402
import underkeys as UK  # noqa: E402

ap = argparse.ArgumentParser()
ap.add_argument("--pcb", default=os.path.join(HERE, "..", "kicad", "steno.kicad_pcb"))
a = ap.parse_args()
M = 1e6
b = pcbnew.LoadBoard(a.pcb)
bad = []
chain = led_chain.chain()
leds = {f.GetReference(): f for f in b.GetFootprints() if f.GetReference().startswith("LED")}
if set(leds) != {o["ref"] for o in chain}:
    bad.append("LED set differs from led-chain.json: %s" % sorted(set(leds) ^ {o["ref"] for o in chain})[:8])
prev_dout = None
net_of = lambda f, n: f.FindPadByNumber(n).GetNetname()    # noqa: E731
for i, o in enumerate(chain):
    f = leds.get(o["ref"])
    if f is None:
        continue
    if f.GetLayer() != pcbnew.B_Cu:
        bad.append("%s not on the bottom" % o["ref"])
    din, dout = net_of(f, "2"), net_of(f, "4")
    want_in = "LED_DIN0" if i == 0 else "LED_LINK%d" % (i - 1)
    want_out = "LED_LINK%d" % i if i + 1 < len(chain) else ""
    if (din, dout) != (want_in, want_out):
        bad.append("%s (chain %d): DIN %s DOUT %s, want %s / %s" % (o["ref"], i, din, dout, want_in, want_out))
    if net_of(f, "3") != "LED_5V" or net_of(f, "1") != "GND":
        bad.append("%s: VDD / GND nets wrong" % o["ref"])

# cut-outs against the switch window
keys = {k["id"]: k for k in UK.KEYS}
if len(chain) != len(keys) or len(keys) != 76:
    bad.append("%d LEDs for %d keys: every one of the 76 keys needs one" % (len(chain), len(keys)))
sw = {f.GetReference(): f for f in b.GetFootprints() if f.GetReference().startswith("SW")}
sw1 = sw["SW1"].GetPosition()
kx0, ky0 = sw1.x / M - keys["R1C1"]["x"], sw1.y / M - keys["R1C1"]["y"]
# HARD RULE (owner): all switches the same way round.  Measured from the placed parts in the key's own frame (its tilt only,
# no per-key turn): Hall sensor SOUTH of the switch centre (0, +4.30), LED cut-out NORTH of it (0, -LED_DY).  No exceptions.
def key_local(k, x, y):
    t = math.radians(k["rot"])
    dx, dy = x - kx0 - k["x"], y - ky0 - k["y"]
    return dx * math.cos(t) + dy * math.sin(t), -dx * math.sin(t) + dy * math.cos(t)


FPS = {f.GetReference(): f for f in b.GetFootprints()}
ordered = sorted(UK.layout["keys"], key=lambda k: (k["row"], k["x"], k["y"]))
for n, k in enumerate(ordered, start=1):
    for ref, want in (("U%d" % n, 4.30), ("LED%d" % n, -LS.LED_DY)):
        f = FPS.get(ref)
        if f is None:
            bad.append("%s (%s) missing" % (ref, k["id"]))
            continue
        pads = [p.GetPosition() for p in f.Pads()]
        if ref.startswith("LED"):
            fr_ = LS.Frame(lambda q: (f.FindPadByNumber(q).GetPosition().x / M, f.FindPadByNumber(q).GetPosition().y / M))
            c_ = fr_.at(0.0, 0.0)
        else:
            c_ = (f.GetPosition().x / M, f.GetPosition().y / M)
        lx, ly = key_local(k, *c_)
        if abs(lx) > 0.1 or abs(ly - want) > 0.1:
            bad.append("%s (%s) at key-local (%.2f, %.2f), want (0, %+.2f): sensor south, LED north" % (ref, k["id"], lx, ly, want))
cuts = []
for o in chain:
    f = leds.get(o["ref"])
    if f is None:
        continue
    k = keys[o["key"]]
    sk = dict(k, rot=UK.sensor_rot(k))
    c = f.GetPosition()
    fr = LS.Frame(lambda n: (f.FindPadByNumber(n).GetPosition().x / M, f.FindPadByNumber(n).GetPosition().y / M))
    ctr = fr.at(0.0, 0.0)
    a_ = math.radians(sk["rot"])
    dx, dy = ctr[0] - kx0 - k["x"], ctr[1] - ky0 - k["y"]
    lx, ly = dx * math.cos(a_) + dy * math.sin(a_), -dx * math.sin(a_) + dy * math.cos(a_)     # key sensor frame
    if abs(lx) > 0.05 or abs(ly + LS.LED_DY) > 0.05:
        bad.append("%s centre at key-local (%.2f, %.2f), want (0, %.2f)" % (o["ref"], lx, ly, -LS.LED_DY))
    # the switch's clear light opening (Gateron drawing, 600 dpi: 3.95 .. 5.93 mm from the centre on the LED side; here -5.93 .. -3.95)
    # lies under the 3.2 x 2.8 lens body, and the lens is centred on it (4.94) within 0.05 mm
    if not (abs(lx) <= 0.05 and ly - 1.4 <= -5.93 and ly + 1.4 >= -3.95 and abs(ly + 4.94) <= 0.05):
        bad.append("%s lens not centred on the clear light opening (%.2f, %.2f)" % (o["ref"], lx, ly))
    cuts.append((o["ref"], f))
if LS.LENS_ABOVE_LEADS >= b.GetDesignSettings().GetBoardThickness() / M:
    bad.append("lens taller than the board")

# copper near the cut-outs (their real outline, taken from the board's edge cuts)
ol = pcbnew.SHAPE_POLY_SET()
b.GetBoardPolygonOutlines(ol, True)
if ol.OutlineCount() != 1 or ol.HoleCount(0) != len(cuts):
    bad.append("board outline has %d holes, expected %d cut-outs" % (ol.HoleCount(0) if ol.OutlineCount() else -1, len(cuts)))
shapes = []
for ref, f in cuts:
    c = f.GetPosition()
    for i in range(ol.HoleCount(0) if ol.OutlineCount() else 0):
        ps = pcbnew.SHAPE_POLY_SET()
        ps.AddOutline(ol.Hole(0, i))
        if ps.Contains(c):
            shapes.append((ref, ps))
            break
    else:
        bad.append("%s: no cut-out at its centre" % ref)

# the window at the fab's worst case: cut ROUTE_TOL under size it still takes the largest body; own pads, router bit, web to holes
bw, bh = (LS.BODY_W + LS.BODY_TOL) / 2, (LS.BODY_H + LS.BODY_TOL) / 2
npth = [(f.GetReference(), p) for f in b.GetFootprints() for p in f.Pads() if p.GetAttribute() == pcbnew.PAD_ATTRIB_NPTH]
web_min, fit_bad = 9.0, 0
for ref, ps in shapes:
    f = leds[ref]
    fr = LS.Frame(lambda n: (f.FindPadByNumber(n).GetPosition().x / M, f.FindPadByNumber(n).GetPosition().y / M))
    under = pcbnew.SHAPE_POLY_SET(ps)
    under.Inflate(-int(LS.ROUTE_TOL / 2 * M), pcbnew.CORNER_STRATEGY_ROUND_ALL_CORNERS, int(0.002 * M))
    pts = [(sx * bw, sy * bh * t) for sx in (-1, 1) for sy in (-1, 1) for t in (0, 0.5, 1)] + \
          [(sx * bw * t, sy * bh) for sx in (-1, 1) for sy in (-1, 1) for t in (0, 0.5, 1)]
    if not all(under.Contains(pcbnew.VECTOR2I(*(int(v * M) for v in fr.at(*q)))) for q in pts):
        bad.append("%s: the %.1f x %.1f body does not drop into the window cut %.1f mm under size" % (ref, 2 * bw, 2 * bh, LS.ROUTE_TOL))
    for p in f.Pads():
        if p.GetEffectiveShape(pcbnew.B_Cu).Collide(ps, int((LS.EDGE_PAD - 0.002) * M)):
            bad.append("%s.%s: pad closer than %.2f mm to its window" % (ref, p.GetNumber(), LS.EDGE_PAD))
    for g in f.GraphicalItems():
        if g.GetLayer() == pcbnew.Edge_Cuts and g.GetShape() == pcbnew.SHAPE_T_ARC and g.GetRadius() < LS.CUT_R * M - 2000:
            bad.append("%s: window corner radius under the router bit" % ref)
    bb = ps.BBox()
    bb.Inflate(int(1.0 * M))
    for owner, p in npth:
        if bb.Intersects(p.GetBoundingBox()):
            r = max(p.GetDrillSizeX(), p.GetDrillSizeY()) / 2
            lo, hi = 0.0, 2.0                       # web = distance from the hole's edge to the window
            for _ in range(12):
                m = (lo + hi) / 2
                lo, hi = (lo, m) if ps.Collide(p.GetPosition(), int(r + m * M)) else (m, hi)
            web_min = min(web_min, lo)
            if lo < 0.35:
                bad.append("%s: %.2f mm of board left between the window and a hole of %s" % (ref, lo, owner))
print("led windows: %.1f x %.1f with R%.1f corner reliefs, body %.1f x %.1f, fits at -%.1f mm routing tolerance; thinnest web to a hole %.2f mm"
      % (LS.CUT_W, LS.CUT_H, LS.CUT_R, 2 * bw, 2 * bh, LS.ROUTE_TOL, web_min))
n_near = 0
items = []
for t in b.GetTracks():
    items.append(("track/via %s" % t.GetNetname(), t.GetEffectiveShape(), None))
for f in b.GetFootprints():
    for p in f.Pads():
        if p.IsOnLayer(pcbnew.F_Cu) or p.IsOnLayer(pcbnew.B_Cu):
            items.append(("%s.%s" % (f.GetReference(), p.GetNumber()), p.GetEffectiveShape(pcbnew.B_Cu if p.IsOnLayer(pcbnew.B_Cu) else pcbnew.F_Cu), f.GetReference()))
for ref, ps in shapes:
    bb = ps.BBox()
    bb.Inflate(int(1.0 * M))
    for name, sh, owner in items:
        if owner == ref or not bb.Intersects(sh.BBox()):       # own pads: LS.EDGE_PAD, checked above
            continue
        if sh.Collide(ps, int((0.30 - 0.002) * M)):
            bad.append("%s: %s within 0.30 mm of the cut-out" % (ref, name))
            n_near += 1
    for ref2, ps2 in shapes:
        if ref2 < ref and ps.BBox().Intersects(ps2.BBox()):
            bad.append("%s and %s cut-outs touch" % (ref, ref2))
for f in b.GetFootprints():
    if f.GetReference().startswith("H"):
        pos = f.GetPosition()
        for ref, ps in shapes:
            if ps.Collide(pos, int((1.1 + 1.0) * M)):
                bad.append("%s cut-out within 1 mm of standoff hole %s" % (ref, f.GetReference()))

# the 5 V rail
w_min, tot, bcu = 9.0, 0.0, 0.0
for t in b.GetTracks():
    if t.GetNetname() == "LED_5V" and t.Type() != pcbnew.PCB_VIA_T:
        L = t.GetLength() / M
        tot += L
        if t.GetLayer() == pcbnew.B_Cu:
            bcu += L
        if L > 1.0:
            w_min = min(w_min, t.GetWidth() / M)
if tot and w_min < 0.3 - 1e-6:
    bad.append("LED_5V has a rail narrower than 0.3 mm (%.2f)" % w_min)
print("leds: %d LEDs in chain order, %d cut-outs, LED_5V %.0f mm of track (%.0f %% on B.Cu), narrowest rail %.2f mm, %s"
      % (len(chain), len(cuts), tot, 100 * bcu / tot if tot else 0, w_min if tot else 0, "%d problem(s)" % len(bad) if bad else "all ok"))
for m in bad[:30]:
    print("FAIL", m)
sys.exit(1 if bad else 0)
