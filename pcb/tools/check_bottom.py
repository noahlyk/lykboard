#!/usr/bin/env python3
"""Check bottom-side parts against what the top-side switches put through the board.

KiCad's DRC compares courtyards only on the same side, so a bottom part sitting under a
switch's pegs/pins (which go through the PCB) is not caught.  This script takes every
through-board feature of the switch footprints (NPTH/PTH holes: mounting pegs, pins and the
LED window) plus a margin, and tests it against every bottom-side courtyard.  The LED that
belongs to a window is allowed to straddle it.

    python3 tools/check_bottom.py [margin_mm]      # default margin 0.5 mm; exit 1 on a hit

The switch geometry is still the PLACEHOLDER from generate.py: re-run after the real
Gateron footprint is in.
"""
import os, sys
import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
PCB = os.path.join(os.path.dirname(HERE), "kicad", "steno.kicad_pcb")
margin = pcbnew.FromMM(float(sys.argv[1]) if len(sys.argv) > 1 else 0.5)

board = pcbnew.LoadBoard(PCB)
fps = list(board.GetFootprints())
bottom = [(f, f.GetCourtyard(pcbnew.B_CrtYd)) for f in fps if f.GetLayer() == pcbnew.B_Cu]
bottom = [(f, c) for f, c in bottom if c.OutlineCount()]
switches = [f for f in fps if f.GetReference().startswith("SW") and f.GetLayer() == pcbnew.F_Cu
            and f.GetFPID().GetLibNickname() == "steno_fp"]
hits, holes = [], 0
for sw in switches:
    n = sw.GetReference()[2:]
    for pad in sw.Pads():
        if not pad.HasHole():
            continue
        holes += 1
        hole = pad.GetEffectiveHoleShape()            # oval/circle segment with width
        for f, cy in bottom:
            if f.GetReference() == "D" + n:           # the LED that shines through this window
                continue
            if cy.Collide(hole, margin):
                hits.append((sw.GetReference(), f.GetReference()))
print("switches %d, through-board features %d, bottom courtyards %d, margin %.2f mm"
      % (len(switches), holes, len(bottom), pcbnew.ToMM(margin)))
for s, f in hits:
    print("HIT: %s hole within margin of %s courtyard" % (s, f))
print("hits:", len(hits))
sys.exit(1 if hits else 0)
