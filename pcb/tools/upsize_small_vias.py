#!/usr/bin/env python3
"""Enlarge every via with a drill below 0.3 mm to 0.5 / 0.3 mm (the JLC standard via; smaller drills cost about $40 extra).

    python3 tools/upsize_small_vias.py IN.kicad_pcb OUT.kicad_pcb

Only the via size changes (the centres stay), so run tools/check_drc.py afterwards: a bigger via can touch a neighbour."""
import sys
import pcbnew

M = 1e6
b = pcbnew.LoadBoard(sys.argv[1])
n = 0
for t in b.GetTracks():
    if t.GetClass() == "PCB_VIA" and t.GetDrill() < 0.3 * M - 1:
        print("via %s at %.2f %.2f: %.2f/%.2f -> 0.50/0.30" % (t.GetNetname(), t.GetPosition().x / M, t.GetPosition().y / M, t.GetWidth(pcbnew.F_Cu) / M, t.GetDrill() / M))
        t.SetWidth(int(0.5 * M)); t.SetDrill(int(0.3 * M)); n += 1

# a bigger via can touch a neighbouring pad or track of another net: nudge it (and the stub tracks that end on it) to the nearest clear spot
import math
CLR = 0.16
def clear(shape, net, layers):
    global CLR
    for t in b.GetTracks():
        if t.GetNetCode() == net:
            continue
        if t.GetClass() == "PCB_VIA":
            if t.GetEffectiveShape().Collide(shape, int(CLR * M)):
                return False
        elif t.GetLayer() in layers and t.GetEffectiveShape().Collide(shape, int(CLR * M)):
            return False
    for f in b.GetFootprints():
        for pd in f.Pads():
            if pd.GetNetCode() == net:
                continue
            for L in layers:
                if pd.IsOnLayer(L) and pd.GetEffectiveShape(L).Collide(shape, int(CLR * M)):
                    return False
            if pd.HasHole() and pd.GetEffectiveShape(pcbnew.F_Cu).Collide(shape, int(CLR * M)):
                return False
    return True
moved = 0
for v in [t for t in b.GetTracks() if t.GetClass() == "PCB_VIA" and abs(t.GetDrill() - 0.3 * M) < 2 and abs(t.GetWidth(pcbnew.F_Cu) - 0.5 * M) < 2]:
    net, pos = v.GetNetCode(), v.GetPosition()
    circ = lambda q: pcbnew.SHAPE_CIRCLE(q, int(0.25 * M))
    if clear(circ(pos), net, (pcbnew.F_Cu, pcbnew.B_Cu)):
        continue
    stubs = [t for t in b.GetTracks() if t.GetClass() != "PCB_VIA" and t.GetNetCode() == net and (t.GetStart() == pos or t.GetEnd() == pos)]
    done = False
    for r in [0.05 * k for k in range(1, 13)] + [0.7 + 0.1 * k for k in range(0, 9)]:
        for a in range(0, 360, 15):
            q = pcbnew.VECTOR2I(pos.x + int(r * M * math.cos(math.radians(a))), pos.y + int(r * M * math.sin(math.radians(a))))
            if not clear(circ(q), net, (pcbnew.F_Cu, pcbnew.B_Cu)):
                continue
            ok = True
            for t in stubs:
                far = t.GetEnd() if t.GetStart() == pos else t.GetStart()
                seg = pcbnew.SHAPE_SEGMENT(far, q, t.GetWidth())
                if not clear(seg, net, (t.GetLayer(),)):
                    ok = False; break
            if not ok:
                continue
            v.SetPosition(q)
            for t in stubs:
                if t.GetStart() == pos: t.SetStart(q)
                else: t.SetEnd(q)
            print("moved via %s %.2f mm to %.2f %.2f" % (v.GetNetname(), r, q.x / M, q.y / M)); moved += 1; done = True; break
        if done:
            break
    for dia in (0.45, 0.4):                         # last resort: JLC standard option (0.3 mm drill) allows 0.4 / 0.45 mm via pads
        if done:
            break
        CLR = 0.15                                  # the house spec clearance (pcb/fab_spec.json)
        if clear(pcbnew.SHAPE_CIRCLE(pos, int(dia / 2 * M)), net, (pcbnew.F_Cu, pcbnew.B_Cu)):
            v.SetWidth(int(dia * M)); done = True
            print("via %s at %.2f %.2f: %.2f / 0.3 (0.50 would touch a neighbour)" % (v.GetNetname(), pos.x / M, pos.y / M, dia))
    if not done:
        print("COULD NOT clear via %s at %.2f %.2f" % (v.GetNetname(), pos.x / M, pos.y / M))
pcbnew.SaveBoard(sys.argv[2], b)
print("upsized %d vias, nudged %d" % (n, moved))
