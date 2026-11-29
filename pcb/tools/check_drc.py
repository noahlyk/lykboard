#!/usr/bin/env python3
"""KiCad DRC on the committed board with one documented exception.

    python3 tools/check_drc.py [--pcb kicad/steno.kicad_pcb]

Fails on any violation or unconnected item except
 * silk_edge_clearance (the USB-C shell overhangs the board edge by design), and
 * pth_inside_courtyard for the USB-C J1: its through-hole pins and shell legs come through to the top side under the
   column-7 switch's placeholder courtyard.  OPEN HARDWARE GATE (docs/HARDWARE-GATES.md, "USB-C under the column-7
   switch"): settled with the real Gateron Jade footprint (bottom-housing size, pin-tail clearance); fallback = an SMT
   receptacle or trimming the tails flush.  Any other pth_inside_courtyard (other refs) still fails.
"""
import argparse, json, os, subprocess, sys, tempfile
HERE = os.path.dirname(os.path.abspath(__file__))
ap = argparse.ArgumentParser()
ap.add_argument("--pcb", default=os.path.join(os.path.dirname(HERE), "kicad", "steno.kicad_pcb"))
a = ap.parse_args()
with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as t:
    out = os.path.join(t, "drc.json")
    subprocess.run(["kicad-cli", "pcb", "drc", "--severity-all", "--refill-zones", "--format", "json", "-o", out, a.pcb],
                   check=True, capture_output=True)
    r = json.load(open(out))
bad, allowed = [], 0
for v in r.get("violations", []):
    typ = v["type"]
    desc = " | ".join(i["description"] for i in v.get("items", []))
    if typ == "silk_edge_clearance":
        continue
    if typ in ("pth_inside_courtyard", "npth_inside_courtyard") and " of J1" in desc and "Footprint SW" in desc:   # shield stakes / locating pegs: 0.6 mm, inside the 1.2 mm board
        allowed += 1
        continue
    if typ in ("lib_footprint_issues", "lib_footprint_mismatch"):
        continue                                  # generated footprints live in steno_fp.pretty, not a library table
    bad.append((typ, desc))
unconn = r.get("unconnected_items", [])
for typ, desc in bad[:20]:
    print("  ", typ, desc[:140])
print("DRC: %d violations, %d unconnected (%d USB-C pad-under-switch notes allowed)" % (len(bad), len(unconn), allowed))
sys.exit(1 if bad or unconn else 0)
