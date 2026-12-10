#!/usr/bin/env python3
"""LED sites on a routed board: the copper each LED needs beside its pads, and room for the cut-out.

    python3 tools/led_delta.py IN.kicad_pcb OUT.kicad_pcb

IN is the routed board plus the LED parts (tools/add_parts.py).  For every LED (footprint LED<n>, its 100 nF C<600+n>):
  * a track from the LED's VDD pad to the cap's pad 1 (LED_5V), a track and a GND via from the cap's pad 2, a track and a GND via from
    the LED's own GND pad (the vias drop into the In1 ground plane);
  * every track and via of the routed board that touches the cut-out (copper to board edge 0.30 mm) or comes within 0.22 mm of those new pads, tracks and
    vias is removed (its net is then open and the router joins it again around the site).
Everything left on the board is locked (the router's rip-up may only move what it lays itself).  Prints one line per step and, last,
the nets that lost copper (comma separated, planes excluded).
"""
import os
import sys

import pcbnew

sys.path.insert(0, __import__("os").path.dirname(__import__("os").path.abspath(__file__)))
import led_sites as LS  # noqa: E402

M = 1e6
V = pcbnew.VECTOR2I
src, dst = sys.argv[1], sys.argv[2]
b = pcbnew.LoadBoard(src)
PLANES = {"GND", "+3V3A", ""}
EDGE_CLR, FOREIGN_CLR = 0.32, 0.22
W_STUB = 0.3


def P(x, y):
    return V(int(round(x * M)), int(round(y * M)))


def pad_mm(fp, n):
    p = fp.FindPadByNumber(n).GetPosition()
    return (p.x / M, p.y / M)


def net(name):
    n = b.FindNet(name)
    assert n is not None, name
    return n


def add_track(a, c, name, w=W_STUB):
    t = pcbnew.PCB_TRACK(b)
    t.SetStart(P(*a)); t.SetEnd(P(*c)); t.SetLayer(pcbnew.B_Cu); t.SetWidth(int(w * M)); t.SetNet(net(name))
    b.Add(t)
    return t


def add_via(at, name):
    v = pcbnew.PCB_VIA(b)
    v.SetPosition(P(*at)); v.SetViaType(pcbnew.VIATYPE_THROUGH); v.SetLayerPair(pcbnew.F_Cu, pcbnew.B_Cu)
    v.SetWidth(int(LS.VIA_D * M)); v.SetDrill(int(LS.VIA_DRILL * M)); v.SetNet(net(name))
    b.Add(v)
    return v


old = set(id(t) for t in b.GetTracks())
old_items = list(b.GetTracks())
keep_shapes = []          # (shape, clearance, own net name or None): new copper that foreign copper must stay away from
cut_shapes = []
n_led = 0
for f in sorted(b.GetFootprints(), key=lambda f: f.GetReference()):
    ref = f.GetReference()
    if not (ref.startswith("LED") and f.FindPadByNumber("1") is not None and f.FindPadByNumber("4") is not None):
        continue
    n = int(ref[3:])
    cap = b.FindFootprintByReference("C%d" % (600 + n))
    fr = LS.Frame(lambda k: pad_mm(f, k))
    # the cut-out (a little rounder than this box in the corners): nothing may touch it
    hw, hh = LS.CUT_W / 2, LS.CUT_H / 2
    ps = pcbnew.SHAPE_POLY_SET()
    ps.NewOutline()
    for lx, ly in ((-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)):
        v = P(*fr.at(lx, ly))
        ps.Append(v.x, v.y)
    cut_shapes.append(ps)
    vdd, c1, c2, gnd = pad_mm(f, "3"), pad_mm(cap, "1"), pad_mm(cap, "2"), pad_mm(f, "1")
    d = (c2[0] - c1[0], c2[1] - c1[1])
    L = (d[0] ** 2 + d[1] ** 2) ** 0.5
    cv = (c2[0] + d[0] / L * 0.925, c2[1] + d[1] / L * 0.925)          # GND via beyond the cap's pad 2
    lv = fr.at(*LS.LED_GND_VIA)
    items = [add_track(vdd, c1, "LED_5V"), add_track(c2, cv, "GND"), add_track(gnd, lv, "GND"), add_via(cv, "GND"), add_via(lv, "GND")]
    for t in items:
        keep_shapes.append((t.GetEffectiveShape(), FOREIGN_CLR, t.GetNetname()))
    for fp in (f, cap):
        for p in fp.Pads():
            keep_shapes.append((p.GetEffectiveShape(pcbnew.B_Cu), FOREIGN_CLR, p.GetNetname()))
    n_led += 1
print("site copper for %d LEDs" % n_led)

# parts that moved or changed (add_parts.py --apply-moves): their pads keep other copper away; a pad on +3V3A (a plane on In2) gets a via beside it
mv_file = src + ".moved"
moved_refs = open(mv_file).read().split("\n")[0].split() if os.path.exists(mv_file) else []
extra_nets = set(filter(None, open(mv_file).read().split("\n")[1].split(","))) if os.path.exists(mv_file) else set()
for ref in moved_refs:
    fp = b.FindFootprintByReference(ref)
    for p in fp.Pads():
        keep_shapes.append((p.GetEffectiveShape(pcbnew.B_Cu), FOREIGN_CLR, p.GetNetname()))


def free_spot(at, name, clr=0.3):
    """a via position 0.9 .. 1.8 mm from `at` that keeps `clr` from all other-net copper"""
    import math
    for r in (0.9, 1.1, 1.3, 1.5, 1.8):
        for k in range(16):
            ang = 2 * math.pi * k / 16
            x, y = at[0] + r * math.cos(ang), at[1] + r * math.sin(ang)
            v = pcbnew.PCB_VIA(b)
            v.SetPosition(P(x, y)); v.SetViaType(pcbnew.VIATYPE_THROUGH); v.SetLayerPair(pcbnew.F_Cu, pcbnew.B_Cu)
            v.SetWidth(int(LS.VIA_D * M)); v.SetDrill(int(LS.VIA_DRILL * M)); v.SetNet(net(name))
            sh = v.GetEffectiveShape()
            hit = any(o.GetNetname() != name and o.GetEffectiveShape().Collide(sh, int(clr * M)) for o in b.GetTracks()) or \
                any(p.GetNetname() != name and p.GetEffectiveShape(pcbnew.B_Cu).Collide(sh, int(clr * M)) for f in b.GetFootprints() for p in f.Pads()) or \
                any(fp.IsOnLayer(pcbnew.Edge_Cuts) and False for fp in [])
            if not hit:
                # the track from the pad to the via must not hit foreign copper either
                seg = pcbnew.PCB_TRACK(b); seg.SetStart(P(*at)); seg.SetEnd(P(x, y)); seg.SetLayer(pcbnew.B_Cu); seg.SetWidth(int(0.25 * M))
                ssh = seg.GetEffectiveShape()
                if not (any(o.GetNetname() != name and o.GetEffectiveShape().Collide(ssh, int(0.2 * M)) for o in b.GetTracks()) or
                        any(p.GetNetname() != name and p.GetEffectiveShape(pcbnew.B_Cu).Collide(ssh, int(0.2 * M)) for f in b.GetFootprints() for p in f.Pads())):
                    return (x, y)
    return None


plane_vias = []
for ref in moved_refs:
    fp = b.FindFootprintByReference(ref)
    for p in fp.Pads():
        if p.GetNetname() == "+3V3A":
            at = pad_mm(fp, p.GetNumber())
            spot = free_spot(at, "+3V3A")
            if spot is None:
                print("WARNING: no via spot for %s.%s (+3V3A)" % (ref, p.GetNumber()))
                continue
            plane_vias.append((at, spot))
for at, spot in plane_vias:
    add_track(at, spot, "+3V3A", 0.25)
    add_via(spot, "+3V3A")
print("plane vias for moved parts: %d" % len(plane_vias))

removed, nets = 0, set()
for t in old_items:
    sh = t.GetEffectiveShape()
    hit = any(sh.Collide(c, int(EDGE_CLR * M)) for c in cut_shapes) or \
        any(t.GetNetname() != own and sh.Collide(k, int(c * M)) for k, c, own in keep_shapes)
    if hit:
        nets.add(t.GetNetname())
        b.Remove(t)
        removed += 1
print("removed %d tracks / vias in the way, nets: %d" % (removed, len(nets)))
for t in b.GetTracks():
    t.SetLocked(True)
b.Save(dst)
nets |= extra_nets
print(",".join(sorted(n for n in nets if n not in PLANES)))
