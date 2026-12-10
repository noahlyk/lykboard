#!/usr/bin/env python3
"""Tie off B.Cu / F.Cu GND pour islands that contain a GND pad but no via (KiCad reports them as an unconnected zone).

    python3 tools/gnd_islands.py IN.kicad_pcb OUT.kicad_pcb

A via goes on the free spot inside the island nearest to its first GND pad, off every SMD pad (also on test points).
Run tools/finalize.py afterwards (zone refill)."""
import sys
import pcbnew

M = 1e6
b = pcbnew.LoadBoard(sys.argv[1])
gnd = b.FindNet("GND").GetNetCode()
vias = [t.GetPosition() for t in b.GetTracks() if t.GetClass() == "PCB_VIA" and t.GetNetCode() == gnd]
others = [t for t in b.GetTracks() if t.GetNetCode() != gnd] + [p for f in b.GetFootprints() for p in f.Pads() if p.GetNetCode() != gnd]


def free(shape, clr):
    """no other-net copper or hole within clr of shape, on both outer layers"""
    for o in others:
        cl = o.GetClass()
        for L in (pcbnew.F_Cu, pcbnew.B_Cu):
            if cl == "PCB_TRACK" and o.GetLayer() != L:
                continue
            if cl != "PCB_TRACK" and not (o.IsOnLayer(L) or o.HasHole()):
                continue
            sh = o.GetEffectiveShape(L) if cl == "PAD" else o.GetEffectiveShape()
            if sh.Collide(shape, int(clr * M)):
                return False
    return True


added = 0
gpads = [p for f in b.GetFootprints() for p in f.Pads() if p.GetNetCode() == gnd]
pcbnew.ZONE_FILLER(b).Fill(b.Zones())
for lay in (pcbnew.B_Cu, pcbnew.F_Cu):
    pads = [(f, p) for f in b.GetFootprints() for p in f.Pads() if p.GetNetCode() == gnd and p.IsOnLayer(lay) and not p.HasHole()]
    for z in b.Zones():
        if z.GetNetCode() != gnd or z.GetIsRuleArea() or list(z.GetLayerSet().Seq()) != [lay]:
            continue
        fp = z.GetFilledPolysList(lay)
        for i in range(fp.OutlineCount()):
            ol = fp.Outline(i)
            if any(ol.PointInside(v) for v in vias):
                continue
            inside = [(f, p) for f, p in pads if ol.PointInside(p.GetPosition())]
            if not inside:
                continue
            f, p = inside[0]
            pos = p.GetPosition()                              # a free spot inside the island (0.6 / 0.3, then 0.5 / 0.3 via)
            bb = ol.BBox(); spot = None
            for d, dr in ((0.6, 0.3), (0.5, 0.3)):
                pts = [(x, y) for x in range(bb.GetLeft(), bb.GetRight(), int(0.1 * M)) for y in range(bb.GetTop(), bb.GetBottom(), int(0.1 * M))]
                pts.sort(key=lambda q: (q[0] - pos.x) ** 2 + (q[1] - pos.y) ** 2)
                for x, y in pts:
                    c = pcbnew.VECTOR2I(x, y)
                    if not ol.PointInside(c) or min([((v_.x - x) ** 2 + (v_.y - y) ** 2) ** 0.5 for v_ in vias] + [9e9]) <= 0.75 * M:
                        continue
                    # off every SMD pad (tools/check_via_pad.py: 0.15 mm, 0.2 mm to another net's) and 0.2 mm from foreign copper
                    if free(pcbnew.SHAPE_CIRCLE(c, int(d / 2 * M)), 0.2) and not any(
                            q_.GetEffectiveShape(L).Collide(c, int((d / 2 + 0.15) * M)) for q_ in gpads for L in (pcbnew.F_Cu, pcbnew.B_Cu) if q_.IsOnLayer(L)):
                        spot = (x, y, d, dr)
                        break
                if spot:
                    break
            if not spot:
                print("island with GND pad %s.%s and no via: no free spot inside" % (f.GetReference(), p.GetNumber()))
                continue
            pos = pcbnew.VECTOR2I(spot[0], spot[1]); dv, dd = spot[2], spot[3]
            v = pcbnew.PCB_VIA(b); v.SetPosition(pos); v.SetDrill(int(dd * M)); v.SetWidth(int(dv * M))
            v.SetNetCode(gnd); v.SetViaType(pcbnew.VIATYPE_THROUGH); b.Add(v); vias.append(v.GetPosition()); added += 1
            print("via %.2f/%.2f for the island of %s.%s at %.2f %.2f" % (dv, dd, f.GetReference(), p.GetNumber(), pos.x / M, pos.y / M))
pcbnew.SaveBoard(sys.argv[2], b)
print("gnd_islands: %d via(s) added" % added)
