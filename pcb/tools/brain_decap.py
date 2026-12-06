#!/usr/bin/env python3
"""Wire the rev B brain's decoupling and crystal load caps to their pins and give each a GND via (delta flow step, before
tools/qfn_fanout.py combs the signal pins around them).

    python3 tools/brain_decap.py IN.kicad_pcb OUT.kicad_pcb

The caps sit where generate.py put them from placement.json brain.decap (0402, just outside the ESP32-S3's courtyard).
For each entry:
 * pad 1 to the pins in "to": a pin leaves its pad straight outward to 0.15 mm past the pad end, then runs 45 degrees and
   straight into the cap's pad 1 (or straight then 45 degrees if that collides); two pins (VDD3P3 2 / 3, VDDA 55 / 56): both
   leave that way, a bar joins the exits and the cap is fed from the bar's middle at 90 degrees (no acid trap); "to":
   ["C401"] chains a bulk cap to the previous cap's pad 1;
 * one GND via (0.6 / 0.3) beside pad 2: straight on along the cap's axis first, then to the sides, the first spot that keeps
   0.2 mm from other-net copper, 0.25 mm hole to hole and does not touch an SMD pad (no via in pad).
Espressif ESP32-S3 HW design guidelines (PCB layout): "Ground vias should be added close to the capacitor's ground pad".
All copper is locked (the router's rip-up keeps it).  Exits 1 if a connection or a via cannot be placed.
"""
import json
import math
import os
import sys

import pcbnew

M = 1e6
W_PIN, W_PWR = 0.2, 0.3            # pin exits (0.4 mm QFN pitch: 0.2 keeps 0.2 mm to the neighbour pad) / cap-to-cap, via stubs
CLR, VIA_CLR, HOLE = 0.15, 0.2, 0.25
VIA_D, VIA_DRILL = 0.6, 0.3
HERE = os.path.dirname(os.path.abspath(__file__))

src, dst = sys.argv[1], sys.argv[2]
b = pcbnew.LoadBoard(src)
TABLE = json.load(open(os.path.join(HERE, "placement.json")))["brain"]["decap"]


def P(x, y):
    return pcbnew.VECTOR2I(int(round(x * M)), int(round(y * M)))


def xy(v):
    return v.x / M, v.y / M


def pad(ref, num):
    q = [p for p in b.FindFootprintByReference(ref).Pads() if p.GetNumber() == num and p.GetAttribute() == pcbnew.PAD_ATTRIB_SMD]
    assert len(q) == 1, (ref, num)
    return q[0]


def collides(shape, code, layer, clr):
    """other-net copper on `layer` (tracks, vias, pads) within clr of shape"""
    for t in b.GetTracks():
        if t.GetNetCode() == code:
            continue
        if (t.Type() == pcbnew.PCB_VIA_T or t.GetLayer() == layer) and t.GetEffectiveShape().Collide(shape, int(clr * M)):
            return True
    for f in b.GetFootprints():
        for p in f.Pads():
            if p.GetNetCode() == code and code:
                continue
            if p.IsOnLayer(layer) and p.GetEffectiveShape(layer).Collide(shape, int(clr * M)):
                return True
            if p.HasHole() and p.GetEffectiveHoleShape().Collide(shape, int(HOLE * M)):
                return True
    return False


def path_ok(pts, w, code, layer):
    return not any(collides(pcbnew.SHAPE_SEGMENT(P(*a), P(*c), int(w * M)), code, layer, CLR) for a, c in zip(pts, pts[1:]))


def add_path(pts, w, code, layer):
    for a, c in zip(pts, pts[1:]):
        if abs(a[0] - c[0]) + abs(a[1] - c[1]) < 1e-6:
            continue
        t = pcbnew.PCB_TRACK(b)
        t.SetStart(P(*a)); t.SetEnd(P(*c)); t.SetWidth(int(w * M)); t.SetLayer(layer); t.SetNetCode(code); t.SetLocked(True)
        b.Add(t)


def octo(a, c):
    """two octilinear routes a -> c: 45 degrees first, or straight first"""
    dx, dy = c[0] - a[0], c[1] - a[1]
    d = min(abs(dx), abs(dy))
    diag = (math.copysign(d, dx), math.copysign(d, dy))
    return [[a, (a[0] + diag[0], a[1] + diag[1]), c], [a, (c[0] - diag[0], c[1] - diag[1]), c]]


def exit_point(p, ref):
    """0.15 mm past the outer end of pad p, straight out from its part's centre"""
    cx, cy = xy(b.FindFootprintByReference(ref).GetPosition())
    x, y = xy(p.GetPosition())
    bb = p.GetBoundingBox()
    if abs(x - cx) >= abs(y - cy):
        s = math.copysign(1, x - cx)
        return (x + s * (bb.GetWidth() / M / 2 + 0.15), y)
    s = math.copysign(1, y - cy)
    return (x, y + s * (bb.GetHeight() / M / 2 + 0.15))


bad = 0
for d in TABLE:
    cap = b.FindFootprintByReference(d["ref"])
    layer = cap.GetLayer()
    s_pad, g_pad = pad(d["ref"], "1"), pad(d["ref"], "2")
    code = s_pad.GetNetCode()
    assert s_pad.GetNetname() == d["net"] and g_pad.GetNetname() == "GND", d["ref"]
    target = xy(s_pad.GetPosition())
    pins = [t for t in d["to"] if ":" in t]
    for t in d["to"]:
        if ":" in t:
            continue
        a = xy(pad(t, "1").GetPosition())                  # chained: from the other cap's pad 1
        ok = next((r for r in octo(a, target) if path_ok(r, W_PWR, code, layer)), None)
        if ok is None:
            print("%s: no clear path from %s" % (d["ref"], t)); bad += 1; continue
        add_path(ok, W_PWR, code, layer)
    if pins:
        legs, exits = [], []
        for t in pins:
            ref, num = t.split(":")
            p = pad(ref, num)
            assert p.GetNetCode() == code, (d["ref"], t)
            exits.append(exit_point(p, ref))
            legs.append([xy(p.GetPosition()), exits[-1]])
        if len(pins) == 1:
            routes = [legs[0][:1] + r for r in octo(exits[0], target)]
        else:
            # several pins (VDD3P3 2 / 3, VDDA 55 / 56): their exits joined by a bar, the cap fed from the middle of the bar,
            # leaving it at 90 degrees (a 45-degree branch off the bar would be an acid trap)
            ex = sorted(exits)
            legs.append([ex[0], ex[-1]])
            tee = ((ex[0][0] + ex[-1][0]) / 2, (ex[0][1] + ex[-1][1]) / 2)
            routes = octo(tee, target)[::-1]
        if not all(path_ok(g, W_PIN, code, layer) for g in legs):
            print("%s: pin exits blocked" % d["ref"]); bad += 1
        else:
            for g in legs:
                add_path(g, W_PIN, code, layer)
            ok = next((r for r in routes if path_ok(r, W_PIN, code, layer)), None)
            if ok is None:
                print("%s: no clear path to its pins" % d["ref"]); bad += 1
            else:
                add_path(ok, W_PIN, code, layer)
    # GND via beside pad 2
    g, s = xy(g_pad.GetPosition()), xy(s_pad.GetPosition())
    ux, uy = g[0] - s[0], g[1] - s[1]
    n = math.hypot(ux, uy); ux, uy = ux / n, uy / n
    vx, vy = -uy, ux
    bb = g_pad.GetBoundingBox()
    ha, hp = (bb.GetWidth(), bb.GetHeight()) if abs(ux) > abs(uy) else (bb.GetHeight(), bb.GetWidth())
    da, dp = ha / M / 2 + VIA_D / 2 + 0.07, hp / M / 2 + VIA_D / 2 + 0.07
    gcode = g_pad.GetNetCode()
    placed = False
    for ca, cp in ((da, 0), (0, dp), (0, -dp), (da, dp), (da, -dp), (da + 0.3, 0), (0, dp + 0.3), (0, -dp - 0.3)):
        c = (g[0] + ux * ca + vx * cp, g[1] + uy * ca + vy * cp)
        disc = pcbnew.SHAPE_CIRCLE(P(*c), int(VIA_D / 2 * M))
        if any(collides(disc, gcode, L, VIA_CLR) for L in (pcbnew.F_Cu, pcbnew.B_Cu)):
            continue
        if any(q.GetAttribute() == pcbnew.PAD_ATTRIB_SMD and q.GetEffectiveShape(q.GetPrincipalLayer()).Collide(disc, 0)
               for f in b.GetFootprints() for q in f.Pads()):
            continue                                           # no via touching pad copper (strip_pad_vias would remove it)
        if any(v.Type() == pcbnew.PCB_VIA_T and v.GetEffectiveHoleShape().Collide(pcbnew.SHAPE_CIRCLE(P(*c), int(VIA_DRILL / 2 * M)),
                                                                                  int(HOLE * M)) for v in b.GetTracks()):
            continue
        stub = [g, c] if cp == 0 or ca == 0 else [g, (g[0] + ux * ca, g[1] + uy * ca), c]
        if not path_ok(stub, W_PWR, gcode, layer):
            continue
        add_path(stub, W_PWR, gcode, layer)
        v = pcbnew.PCB_VIA(b)
        v.SetPosition(P(*c)); v.SetWidth(int(VIA_D * M)); v.SetDrill(int(VIA_DRILL * M)); v.SetNetCode(gcode); v.SetLocked(True)
        b.Add(v)
        placed = True
        break
    if not placed:
        print("%s: no spot for its GND via" % d["ref"]); bad += 1
    else:
        print("%s: wired to %s, GND via at (%.2f, %.2f)" % (d["ref"], " ".join(d["to"]), *c))
b.Save(dst)
print("brain decoupling: %d caps, %d problems" % (len(TABLE), bad))
sys.exit(1 if bad else 0)
