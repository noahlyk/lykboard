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


def main(src, res_path, dst):
    res = json.load(open(res_path))
    board = pcbnew.LoadBoard(src)
    vec = lambda p: pcbnew.VECTOR2I(mm(p[0]), mm(p[1]))
    for t in res["tracks"]:
        n = pcbnew.PCB_TRACK(board)
        n.SetStart(vec(t["a"]))
        n.SetEnd(vec(t["b"]))
        n.SetWidth(mm(t["w"]))
        n.SetLayer(LAYERS[t["layer"]])
        n.SetNetCode(t["net"])
        board.Add(n)
    for v in res["vias"]:
        n = pcbnew.PCB_VIA(board)
        board.Add(n)
        n.SetViaType(pcbnew.VIATYPE_THROUGH)
        n.SetLayerPair(pcbnew.F_Cu, pcbnew.B_Cu)
        n.SetPosition(vec(v["pos"]))
        n.SetWidth(mm(v["d"]))
        n.SetDrill(mm(v["drill"]))
        n.SetNetCode(v["net"])
    kill = set(res["removed"])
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
    print("imported %d tracks, %d vias, removed %d -> %s" % (len(res["tracks"]), len(res["vias"]), removed, dst))


if __name__ == "__main__":
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    main(*sys.argv[1:])
