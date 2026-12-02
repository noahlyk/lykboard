#!/usr/bin/env python3
"""Connectivity audit of the routed board: nothing open, nothing dangling, no stub vias, no floating copper islands.

    python3 tools/check_connectivity.py [--pcb kicad/steno.kicad_pcb]

Asserts (each is a manufacturing-quality rule, not a fab capability):
 * unrouted: pcbnew's ratsnest has 0 unconnected items (every net is one piece of copper).
 * dangling track ends: every end of every track segment touches another track of its net (end or side), a pad, a via
   or a filled zone of the same net on that layer.  A free end is a dead stub: an antenna, an acid trap and usually a
   leftover of the router.  (A track end may legitimately end in a pad; that counts as touching.)
 * stub vias: every via is connected to copper of its net on at least 2 of the copper layers (a via that is used on one
   layer only does nothing but cost a drill and leaves a plated barrel hanging off the net).  Zones count as copper.
 * zone islands: every filled polygon of a net zone contains at least one pad, via or track of that net (a fill piece
   with nothing in it is floating copper: an antenna and, on a plane, an unsoldered patch).
Exit 1 on any finding; prints one summary line."""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import pcbq
from pcbq import pcbnew, M

TOL = 2000            # nm: end-point snap tolerance (2 um; KiCad itself snaps to 1 nm, files are written on a 1 nm / 10 nm grid)


def unrouted(b):
    b.BuildConnectivity()
    c = b.GetConnectivity()
    c.RecalculateRatsnest()
    return c.GetUnconnectedCount(False)


def _net_items(b):
    segs, vias = pcbq.tracks(b)
    return pcbq.by_net(segs), pcbq.by_net(vias), pcbq.by_net(pcbq.all_pads(b)), pcbq.by_net(pcbq.zones(b))


def _touch(probe, c, layer, net, segs, vias, pads, zs, skip=None):
    """does copper of `net` on `layer` (other than the item `skip`) touch the probe shape (copper-to-copper overlap)"""
    for t in segs.get(net, ()):
        if t is not skip and t.GetLayer() == layer and t.GetEffectiveShape().Collide(probe, 0):
            return True
    for v in vias.get(net, ()):
        if v is not skip and v.IsOnLayer(layer) and v.GetEffectiveShape(layer).Collide(probe, 0):
            return True
    for q in pads.get(net, ()):
        if q.IsOnLayer(layer) and q.GetEffectiveShape(layer).Collide(probe, 0):
            return True
    for z in zs.get(net, ()):
        if z.IsOnLayer(layer) and z.HasFilledPolysForLayer(layer) and z.GetFilledPolysList(layer).Collide(c, 0):
            return True
    return False


def _cap(t, p):
    """the round end cap of track t at p: copper of another item touching it is a connection"""
    return pcbnew.SHAPE_CIRCLE(p, max(1, t.GetWidth() // 2))


def dangling_ends(b):
    """[(net, layer name, x, y)] track ends that touch nothing of their net"""
    segs, vias, pads, zs = _net_items(b)
    out = []
    for net, ts in segs.items():
        if not net:
            continue
        for t in ts:
            if t.GetLength() == 0:
                continue
            for p in pcbq.seg_ends(t):
                if not _touch(_cap(t, p), p, t.GetLayer(), net, segs, vias, pads, zs, skip=t):
                    out.append((net, b.GetLayerName(t.GetLayer()), p.x / M, p.y / M))
    return out


def stub_vias(b):
    """[(net, x, y, n_layers_connected)] vias joined to copper of their net on fewer than 2 layers"""
    segs, vias, pads, zs = _net_items(b)
    layers = pcbq.cu_layers(b)
    out = []
    for net, vs in vias.items():
        for v in vs:
            p = v.GetPosition()
            n = sum(1 for l in layers if _touch(v.GetEffectiveShape(l), p, l, net, segs, {}, pads, zs, skip=v))
            if n < 2:
                out.append((net, p.x / M, p.y / M, n))
    return out


def zone_islands(b):
    """[(net, layer name, x, y, area mm2)] filled zone pieces with no pad / via / track of the zone's net inside"""
    segs, vias, pads, zs = _net_items(b)
    out = []
    for net, zl in zs.items():
        for z in zl:
            for layer in pcbq.cu_layers(b):
                if not z.IsOnLayer(layer) or not z.HasFilledPolysForLayer(layer):
                    continue
                ps = z.GetFilledPolysList(layer)
                pts = [q.GetPosition() for q in pads.get(net, ()) if q.IsOnLayer(layer)]
                pts += [v.GetPosition() for v in vias.get(net, ())]
                pts += [t.GetStart() for t in segs.get(net, ()) if t.GetLayer() == layer]
                for i in range(ps.OutlineCount()):
                    outline = ps.COutline(i)
                    bb = outline.BBox()
                    hit = any(bb.Contains(q) and ps.Contains(q, i) for q in pts)
                    if not hit:
                        c = bb.Centre()
                        out.append((net, b.GetLayerName(layer), c.x / M, c.y / M, abs(outline.Area()) / M / M))
    return out


def audit(b):
    return {"unrouted": unrouted(b), "dangling": dangling_ends(b), "stub_vias": stub_vias(b), "islands": zone_islands(b)}


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=pcbq.DEFAULT_PCB)
    a = ap.parse_args()
    r = audit(pcbq.load(a.pcb))
    prob = ["dangling %s %s (%.3f, %.3f)" % d for d in r["dangling"]]
    prob += ["stub via %s (%.3f, %.3f) on %d layer(s)" % d for d in r["stub_vias"]]
    prob += ["island %s %s (%.2f, %.2f) %.2f mm2" % d for d in r["islands"]]
    if r["unrouted"]:
        prob.insert(0, "%d unrouted connection(s)" % r["unrouted"])
    pcbq.finish("connectivity", prob, "%d unrouted, %d dangling ends, %d stub vias, %d zone islands" % (
        r["unrouted"], len(r["dangling"]), len(r["stub_vias"]), len(r["islands"])))


if __name__ == "__main__":
    main()
