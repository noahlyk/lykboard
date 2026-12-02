#!/usr/bin/env python3
"""Apply the Rust router's result JSON to a board file (thin: adds the new tracks / vias, removes the ripped-up ones).

    python3 import_tracks.py BOARD.kicad_pcb result.json OUT.kicad_pcb

One process, the removals last, nothing after them but Save (pcbnew's Python layer hands back untyped objects after a
Remove).  Zones are NOT refilled here: run `tools/finalize.py` (or kicad-cli with --refill-zones) afterwards.
"""
import json
import shutil
import sys
from os.path import splitext

import pcbnew
from pcbnew import FromMM as mm

LAYERS = {"F.Cu": pcbnew.F_Cu, "B.Cu": pcbnew.B_Cu}


SNAP_TOL = 0.45        # mm: the router's grid cell centre can end a little short of an off-grid stub end


def P(q):
    return pcbnew.VECTOR2I(int(round(q[0] * 1e6)), int(round(q[1] * 1e6)))


def snap_open_ends(board, new_tracks, new_vias=()):
    """A path the router found ends on a grid cell next to the island it joins, which is not always the exact end of a
    pre-routed stub (the MCU fan-out stubs end off the grid).  KiCad then sees a gap, calls the copper dangling and the
    clean-up deletes the whole route.  Move every new track end that touches nothing of its net onto the nearest free end
    of the same net within SNAP_TOL (the route is a little longer or shorter by under half a millimetre, nothing else)."""
    M = 1e6
    by_net = {}
    for t in board.GetTracks():
        if t.GetClass() != "PCB_VIA":
            by_net.setdefault(t.GetNetCode(), []).append(t)
    pads = {}
    for f in board.GetFootprints():
        for p in f.Pads():
            pads.setdefault(p.GetNetCode(), []).append(p)
    vias = {}
    for t in board.GetTracks():
        if t.GetClass() == "PCB_VIA":
            vias.setdefault(t.GetNetCode(), []).append(t)
    fresh = {v.m_Uuid.AsString() for v in new_vias}      # the router's own layer-change vias are never dropped
    drop = set()                         # uuids of fan-out vias that only one layer of copper uses: KiCad calls them dangling
    for net in {t.GetNetCode() for t in new_tracks}:
        if board.FindNet(net).GetNetname() in ("GND", "+3V3A"):
            continue                     # plane vias do their job through the zone
        for v in vias.get(net, ()):
            if v.m_Uuid.AsString() in fresh:
                continue
            c = v.GetPosition()
            rad = v.GetWidth(pcbnew.F_Cu) / 2
            layers = set()
            for o in by_net.get(net, ()):
                for q in (o.GetStart(), o.GetEnd()):
                    if ((q.x - c.x) ** 2 + (q.y - c.y) ** 2) ** 0.5 <= rad:
                        layers.add(o.GetLayer())
            for p in pads.get(net, ()):
                if p.HitTest(c):
                    layers.update(l for l in (pcbnew.F_Cu, pcbnew.B_Cu) if p.IsOnLayer(l))
            if len(layers) == 1 and any(((q.x - c.x) ** 2 + (q.y - c.y) ** 2) ** 0.5 <= rad
                                        for t in new_tracks if t.GetNetCode() == net for q in (t.GetStart(), t.GetEnd())):
                drop.add(v.m_Uuid.AsString())
                for o in by_net.get(net, ()):      # every end that touches the via copper moves onto its centre
                    if o.GetLayer() not in layers:
                        continue
                    if ((o.GetStart().x - c.x) ** 2 + (o.GetStart().y - c.y) ** 2) ** 0.5 <= rad:
                        o.SetStart(c)
                    if ((o.GetEnd().x - c.x) ** 2 + (o.GetEnd().y - c.y) ** 2) ** 0.5 <= rad:
                        o.SetEnd(c)
    vias = {n: [v for v in lst if v.m_Uuid.AsString() not in drop] for n, lst in vias.items()}
    snapped = 0

    def seg_proj(pt, a, b):
        """the point of segment ab nearest to pt (mm tuples) and its distance"""
        dx, dy = b[0] - a[0], b[1] - a[1]
        L = dx * dx + dy * dy
        u = 0.0 if L == 0 else max(0.0, min(1.0, ((pt[0] - a[0]) * dx + (pt[1] - a[1]) * dy) / L))
        q = (a[0] + u * dx, a[1] + u * dy)
        return q, ((pt[0] - q[0]) ** 2 + (pt[1] - q[1]) ** 2) ** 0.5

    for t in new_tracks:
        net = t.GetNetCode()
        layer = t.GetLayer()
        for end in ("S", "E"):
            pt = t.GetStart() if end == "S" else t.GetEnd()
            p_mm = (pt.x / M, pt.y / M)
            half = t.GetWidth() / M / 2
            touching, best, hard = False, None, False
            for p in pads.get(net, ()):
                if p.IsOnLayer(layer) and p.HitTest(pt):
                    touching = hard = True
            for v in vias.get(net, ()):
                if v.HitTest(pt):
                    touching = hard = True
                else:
                    c = v.GetPosition()
                    d = ((c.x - pt.x) ** 2 + (c.y - pt.y) ** 2) ** 0.5 / M
                    if d <= SNAP_TOL and (best is None or d < best[0]):
                        best = (d, c)
            for p in pads.get(net, ()):
                if p.IsOnLayer(layer) and not touching:
                    c = p.GetPosition()
                    d = ((c.x - pt.x) ** 2 + (c.y - pt.y) ** 2) ** 0.5 / M
                    if d <= SNAP_TOL + max(p.GetSize().x, p.GetSize().y) / M / 2 and (best is None or d < best[0]):
                        best = (d, c)
            for o in by_net.get(net, ()):
                if o.m_Uuid.AsString() == t.m_Uuid.AsString() or o.GetLayer() != layer:
                    continue
                a, b = (o.GetStart().x / M, o.GetStart().y / M), (o.GetEnd().x / M, o.GetEnd().y / M)
                q, d = seg_proj(p_mm, a, b)
                if d <= half + o.GetWidth() / M / 2 - 1e-4:
                    touching = True                    # the end cap overlaps the other track's copper: connected
                elif d <= SNAP_TOL and (best is None or d < best[0]):
                    best = (d, P(q))
            # an end that only overlaps the copper of another end of the net (not coincident) is moved onto that end, so
            # KiCad's DRC sees one joint, not a dangling end laid over another
            for o in by_net.get(net, ()):
                if o.m_Uuid.AsString() == t.m_Uuid.AsString() or o.GetLayer() != layer:
                    continue
                for q in (o.GetStart(), o.GetEnd()):
                    d = ((q.x - pt.x) ** 2 + (q.y - pt.y) ** 2) ** 0.5 / M
                    if 0 < d <= half and not hard and (best is None or d < best[0] or touching):
                        best, touching = (d, q), False
            if not touching and best is not None:
                if end == "S":
                    t.SetStart(best[1])
                else:
                    t.SetEnd(best[1])
                snapped += 1
    if snapped:
        print("snapped %d open track ends onto the end they were meant to join" % snapped)
    if drop:
        print("dropped %d single-layer fan-out vias the route now ends on" % len(drop))
    return drop


def main(src, res_path, dst):
    res = json.load(open(res_path))
    board = pcbnew.LoadBoard(src)
    vec = lambda p: pcbnew.VECTOR2I(mm(p[0]), mm(p[1]))
    new_tracks = []
    for t in res["tracks"]:
        n = pcbnew.PCB_TRACK(board)
        n.SetStart(vec(t["a"]))
        n.SetEnd(vec(t["b"]))
        n.SetWidth(mm(t["w"]))
        n.SetLayer(LAYERS[t["layer"]])
        n.SetNetCode(t["net"])
        board.Add(n)
        new_tracks.append(n)
    new_vias = []
    for v in res["vias"]:
        n = pcbnew.PCB_VIA(board)
        new_vias.append(n)
        board.Add(n)
        n.SetViaType(pcbnew.VIATYPE_THROUGH)
        n.SetLayerPair(pcbnew.F_Cu, pcbnew.B_Cu)
        n.SetPosition(vec(v["pos"]))
        n.SetWidth(mm(v["d"]))
        n.SetDrill(mm(v["drill"]))
        n.SetNetCode(v["net"])
    drop = snap_open_ends(board, new_tracks, new_vias)
    kill = set(res["removed"]) | drop
    removed = 0
    for t in list(board.GetTracks()):
        if t.m_Uuid.AsString() in kill:
            board.Remove(t)
            removed += 1
    board.Save(dst)
    pro = splitext(src)[0] + ".kicad_pro"
    try:
        shutil.copy(pro, splitext(dst)[0] + ".kicad_pro")
    except (OSError, shutil.SameFileError):
        pass
    try:
        shutil.copy(splitext(src)[0] + ".kicad_dru", splitext(dst)[0] + ".kicad_dru")     # custom DRC rules travel with the board
    except (OSError, shutil.SameFileError):
        pass
    print("imported %d tracks, %d vias, removed %d -> %s" % (len(res["tracks"]), len(res["vias"]), removed, dst))


if __name__ == "__main__":
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    main(*sys.argv[1:])
