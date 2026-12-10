#!/usr/bin/env python3
"""Remove what check_connectivity.py would report: dangling track ends and vias used on one layer only, until none is left.

    python3 tools/prune.py IN.kicad_pcb OUT.kicad_pcb       (run tools/planarize.py first: joints end to end)

Zones must be filled.  A track with a free end goes whole (planarize has split it where something else joins it).  The USB
pair is left as drawn."""
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import check_connectivity as C  # noqa: E402
import pcbq  # noqa: E402
from pcbq import pcbnew, M  # noqa: E402


def main(src, dst):
    b = pcbnew.LoadBoard(src)
    pcbnew.ZONE_FILLER(b).Fill(b.Zones())
    total = 0
    for _ in range(40):
        segs, vias, pads, zs = C._net_items(b)
        layers = pcbq.cu_layers(b)
        # copper near a probe: a grid, not every item of the net (the zones, big polygons, are asked last)
        cell = 4 * int(M)
        grid = {}
        for kind, items in (("t", segs), ("v", vias), ("p", pads)):
            for net, lst in items.items():
                for o in lst:
                    bb = o.GetBoundingBox()
                    for i in range(bb.GetLeft() // cell, bb.GetRight() // cell + 1):
                        for j in range(bb.GetTop() // cell, bb.GetBottom() // cell + 1):
                            grid.setdefault((net, i, j), []).append((kind, o))

        def touch(probe, c, layer, net, skip, with_vias=True):
            bb = probe.BBox()
            for i in range(bb.GetLeft() // cell, bb.GetRight() // cell + 1):
                for j in range(bb.GetTop() // cell, bb.GetBottom() // cell + 1):
                    for kind, o in grid.get((net, i, j), ()):
                        if o is skip or (kind == "v" and not with_vias):
                            continue
                        if kind == "t":
                            if o.GetLayer() == layer and o.GetEffectiveShape().Collide(probe, 0):
                                return True
                        elif o.IsOnLayer(layer) and o.GetEffectiveShape(layer).Collide(probe, 0):
                            return True
            return any(z.IsOnLayer(layer) and z.HasFilledPolysForLayer(layer) and z.GetFilledPolysList(layer).Collide(c, 0)
                       for z in zs.get(net, ()))
        dead = []
        trimmed = 0
        for net, ts in segs.items():
            if not net or net.startswith("USB_D"):
                continue
            for t in ts:
                for end, p in enumerate(pcbq.seg_ends(t)):
                    if touch(C._cap(t, p), p, t.GetLayer(), net, t):
                        continue
                    # walk in from the free end to the first copper of the net that touches: what is beyond it is dead
                    q = pcbq.seg_ends(t)[1 - end]
                    steps = max(1, int(t.GetLength() / (0.02 * M)))
                    for i in range(1, steps):
                        m = pcbnew.VECTOR2I(p.x + (q.x - p.x) * i // steps, p.y + (q.y - p.y) * i // steps)
                        if touch(C._cap(t, m), m, t.GetLayer(), net, t):
                            (t.SetStart if end == 0 else t.SetEnd)(m)
                            trimmed += 1
                            break
                    else:
                        dead.append(t)
                    break
        for net, vs in vias.items():
            if net.startswith("USB_D"):
                continue
            for v in vs:
                p = v.GetPosition()
                if sum(1 for l in layers if touch(v.GetEffectiveShape(l), p, l, net, v, False)) < 2:
                    dead.append(v)
        if not dead and not trimmed:
            break
        total += len(dead)
        for t in dead:
            b.RemoveNative(t)
    pcbnew.ZONE_FILLER(b).Fill(b.Zones())
    b.Save(dst)
    print("prune: %d items removed" % total, flush=True)


main(sys.argv[1], sys.argv[2])
os._exit(0)
