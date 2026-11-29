#!/usr/bin/env python3
"""Check bottom-side parts against what the top-side switches put through the board.

KiCad's DRC compares courtyards only on the same side, so a bottom part sitting under a
switch's pegs/pins (which go through the PCB) is not caught.  This script takes every
through-board feature of the switch footprints (NPTH/PTH holes: mounting pegs and pins) plus a
margin, and tests it against every bottom-side courtyard.

    python3 tools/check_bottom.py [margin_mm]      # default margin 0.5 mm; exit 1 on a hit

The switch geometry is the REAL one (Gateron spec sheet KS-33CF10B030NW-D272 v2: pegs 1.7 mm at +-5.075, centre post hole 5.2 mm).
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
        centre_post = pcbnew.ToMM(pad.GetDrillSize().x) > 3.0
        for f, cy in bottom:
            if centre_post and f.GetReference() == "U" + n:
                continue          # the Hall sensor sits right beside the 5.2 mm post hole by Gateron's own layout; its COPPER
                                  # clearance to the hole is checked by KiCad's hole_clearance rule (0.25 mm), not its courtyard
            if cy.Collide(hole, margin):
                hits.append((sw.GetReference(), f.GetReference()))
print("switches %d, through-board features %d, bottom courtyards %d, margin %.2f mm"
      % (len(switches), holes, len(bottom), pcbnew.ToMM(margin)))
for s, f in hits:
    print("HIT: %s hole within margin of %s courtyard" % (s, f))
print("hits:", len(hits))
sys.exit(1 if hits else 0)
