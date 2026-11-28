#!/usr/bin/env python3
"""BOM sanity check: every footprint on the board is in kicad/bom.csv exactly once (or is a
non-populated mechanical/test part), every populated row has a supplier part number, and
reference counts match the quantities.  Offline: it does not look at stock or prices.
Run with the system python: python3 pcb/tools/check_bom.py [--pcb kicad/steno.kicad_pcb]"""
import csv, os, sys, argparse
sys.path.insert(0, "/usr/lib/python3/site-packages")
import pcbnew

ap = argparse.ArgumentParser()
here = os.path.dirname(os.path.abspath(__file__))
ap.add_argument("--pcb", default=os.path.join(here, "..", "kicad", "steno.kicad_pcb"))
ap.add_argument("--bom", default=os.path.join(here, "..", "kicad", "bom.csv"))
a = ap.parse_args()

board = pcbnew.LoadBoard(a.pcb)
on_board = {f.GetReference() for f in board.GetFootprints()}
rows = list(csv.DictReader(open(a.bom)))
errors, seen = [], {}
for r in rows:
    refs = r["refs"].split()
    if int(r["qty"]) != len(refs):
        errors.append("qty %s != %d refs for %s" % (r["qty"], len(refs), r["value"]))
    if r["populate"].strip().lower() == "yes" and not r["supplier_pn"].strip():
        errors.append("populated row without supplier part number: %s %s" % (r["value"], refs[:3]))
    for ref in refs:
        if ref in seen:
            errors.append("%s listed twice (%s and %s)" % (ref, seen[ref], r["value"]))
        seen[ref] = r["value"]
        if ref not in on_board:
            errors.append("%s in the BOM but not on the board" % ref)
# switches (SW), standoff holes (H), solder-pad pairs (PP) and test pads (TP) are not electronics BOM lines
MECH = ("SW", "H", "PP", "TP")
missing = sorted(r for r in on_board - set(seen) if not (r.rstrip("0123456789") in MECH))
if missing:
    errors.append("on the board but not in the BOM: %s" % " ".join(missing[:20]) + (" ..." if len(missing) > 20 else ""))
print("BOM rows %d, refs %d, board footprints %d" % (len(rows), len(seen), len(on_board)))
for e in errors:
    print("FAIL", e)
print("BOM check:", "FAILED" if errors else "passed")
sys.exit(1 if errors else 0)
