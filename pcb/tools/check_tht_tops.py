#!/usr/bin/env python3
"""Nothing on the bottom side may poke out of the top of the board where a switch, the plate or a keycap sits.

    python3 tools/check_tht_tops.py [BOARD.kicad_pcb]

Every through-hole or NPTH pad of every footprint is listed with the footprint it lies under.  A pad under a switch
courtyard is a failure unless its part is in ALLOWED with a stated protrusion above the board top <= 0 (the shield stakes
of the USB-C receptacle are 0.6 mm in a 1.2 mm board: they end inside the board).  Pads outside every switch courtyard
(the SWD header, test pads ...) are only counted; the case has to leave them free (docs), they cannot touch a switch.
Prints one line; exit 1 on failure."""
import os
import sys
import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
PCB = sys.argv[1] if len(sys.argv) > 1 else os.path.join(HERE, "..", "kicad", "steno.kicad_pcb")
# ref -> (protrusion above the board top in mm, why)
ALLOWED = {} if os.environ.get("STENO_THT_ALLOW") == "none" else {"J1": (0.0, "USB4105-GF-A-060: 0.6 mm shell stakes in a 1.2 mm board (distributor listing; GCT drawing to be confirmed)")}
b = pcbnew.LoadBoard(PCB)
top = b.GetDesignSettings().GetBoardThickness() / 1e6
sw = [(f.GetReference(), f.GetCourtyard(pcbnew.F_CrtYd).BBox()) for f in b.GetFootprints() if f.GetReference().startswith("SW")]
bad, ok_, outside = [], 0, 0
for f in b.GetFootprints():
    ref = f.GetReference()
    if ref.startswith(("SW", "H")):
        continue                                          # the switches themselves, the standoff holes (plate / screws, by design)
    for p in f.Pads():
        if not p.HasHole():
            continue
        pos = p.GetPosition()
        under = [n for n, bb in sw if bb.Contains(pos)]
        if not under:
            outside += 1
            continue
        prot, why = ALLOWED.get(ref, (None, None))
        if prot is None or prot > 0:
            bad.append("%s pad %s under %s (protrusion %s)" % (ref, p.GetNumber() or "NPTH", under[0], "unknown" if prot is None else prot))
        else:
            ok_ += 1
if bad:
    print("FAIL: %d through-hole pad(s) under a switch: %s" % (len(bad), "; ".join(bad[:6])))
    sys.exit(1)
print("through-hole pads under switches: %d (all allowed, no protrusion above the board), %d elsewhere; board %.2f mm" % (ok_, outside, top))
