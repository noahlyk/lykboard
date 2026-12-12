#!/usr/bin/env python3
"""Thermal relief for the SMD pads that sit in the outer GND / +3V3 pours (hand soldering: a pad solid to a pour carries the heat away
and tombstones).  Zone setting only: no track, via, pad or footprint moves.  The outer pours (F.Cu GND, B.Cu GND, B.Cu +3V3 strip) go to
thermal relief (0.25 mm gap, 0.3 mm spokes, set in generate.zone()); the pads below keep a SOLID connection because heat or current matters.

  python3 tools/pour_relief.py [--pcb steno.kicad_pcb] [--dry-run]

generate.py calls apply() on the board it builds; audit_fix.py ("pour-relief") calls it on a hand-routed board.  Idempotent."""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbq  # noqa: E402
from pcbq import pcbnew  # noqa: E402

# (ref, pad) or (ref, None) for every pad of the part.  Solid on purpose:
SOLID = {
    ("U301", None),      # LDO: pad 2 is the +3V3 tab that sheds 0.65 W (pcb/README.md 5.4), pad 1 the GND tab of the same part
    ("U402", "1"),       # SOT-223 tab
    ("U700", None),      # charger: exposed pad and its GND pins (pin 8 starves to one spoke anyway)
    ("U401", "9"),       # flash exposed pad
    ("U400", "57"),      # MCU / radio exposed pad
    ("J1", None),        # USB-C shield stakes and contacts
    ("J700", None),      # battery connector: big GND tab, takes the charge current
    ("Q700", None), ("Q701", None), ("Q702", None),   # power switch FETs
    # DRC starved_thermal with a relief (only one spoke fits between the neighbours; measured on the rev C routing):
    ("C614", "2"), ("C666", "2"), ("U206", "6"), ("LED69", "1"), ("LED70", "1"),
}


def solid_pad(ref, num):
    return (ref, None) in SOLID or (ref, num) in SOLID


def apply(b, relief=True):
    """outer GND / +3V3 zones -> thermal; the SOLID pads get a local FULL connection.  Returns (zones changed, pads set solid)"""
    nz = 0
    if relief:
        for z in b.Zones():
            if z.GetLayer() in (pcbnew.F_Cu, pcbnew.B_Cu) and z.GetNetname() in ("GND", "+3V3") and z.GetPadConnection() != pcbnew.ZONE_CONNECTION_THERMAL:
                z.SetPadConnection(pcbnew.ZONE_CONNECTION_THERMAL)
                nz += 1
    npad = 0
    for f in b.GetFootprints():
        for p in f.Pads():
            if p.GetNetname() in ("GND", "+3V3") and solid_pad(f.GetReference(), p.GetNumber()) and p.GetLocalZoneConnection() != pcbnew.ZONE_CONNECTION_FULL:
                p.SetLocalZoneConnection(pcbnew.ZONE_CONNECTION_FULL)
                npad += 1
    return nz, npad


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=pcbq.DEFAULT_PCB)
    ap.add_argument("--dry-run", action="store_true")
    a = ap.parse_args()
    b = pcbnew.LoadBoard(a.pcb)
    print("%d zone(s) set to thermal relief, %d pad(s) set solid" % apply(b))
    if not a.dry_run:
        pcbnew.SaveBoard(a.pcb, b)
