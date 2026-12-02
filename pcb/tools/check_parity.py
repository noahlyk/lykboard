#!/usr/bin/env python3
"""Schematic / board parity: the netlist kicad-cli exports from the schematic equals the nets on the board.

    python3 tools/check_parity.py [--pcb kicad/steno.kicad_pcb] [--sch kicad/steno.kicad_sch]

Asserts, against `kicad-cli sch export netlist --format kicadxml` of the schematic:
 * the set of footprint references on the board = the schematic's components, except the board-only mechanical parts
   (switch footprints `SW<n>` and standoff holes `H<n>`, which the schematic does not draw);
 * every component's footprint library id is the schematic's footprint field;
 * every pad's net on the board = the net of that (reference, pin) in the schematic (names compared without the
   sheet prefix; pins the schematic leaves unconnected must have no net on the board);
 * no pad on the board that the schematic does not have, and no schematic pin without a pad.
Exit 1 on any finding; one summary line."""
import argparse
import os
import re
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbq  # noqa: E402

BOARD_ONLY = re.compile(r"^(SW\d+|H\d+)$")        # switch footprints and standoff holes: mechanical, not in the schematic


def schematic_netlist(sch):
    """(components {ref: footprint}, pins {(ref, pin): net name or ''}) from kicad-cli"""
    with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR") or os.path.expanduser("~/.cache/tmp")) as t:
        out = os.path.join(t, "n.xml")
        r = subprocess.run(["kicad-cli", "sch", "export", "netlist", "--format", "kicadxml", "-o", out, sch],
                           capture_output=True, text=True)
        if not os.path.exists(out):
            raise RuntimeError("kicad-cli netlist export failed: " + (r.stdout + r.stderr)[-300:])
        root = ET.parse(out).getroot()
    comps = {c.get("ref"): (c.findtext("footprint") or "") for c in root.find("components")}
    pins = {}
    for n in root.find("nets"):
        name = n.get("name")
        name = "" if name.startswith("unconnected-") else name.lstrip("/")
        for nd in n:
            pins[(nd.get("ref"), nd.get("pin"))] = name
    return comps, pins


def compare(b, comps, pins):
    """list of problem strings"""
    prob = []
    fps = {f.GetReference(): f for f in b.GetFootprints()}
    for ref in sorted(set(comps) - set(fps)):
        prob.append("missing footprint %s (in the schematic, not on the board)" % ref)
    for ref in sorted(set(fps) - set(comps)):
        if not BOARD_ONLY.match(ref):
            prob.append("extra footprint %s (on the board, not in the schematic)" % ref)
    for ref, fp in sorted(comps.items()):
        f = fps.get(ref)
        if f is not None and fp and fp != f.GetFPIDAsString():
            prob.append("%s footprint %s on the board, %s in the schematic" % (ref, f.GetFPIDAsString(), fp))
    seen = set()
    for ref, f in fps.items():
        if ref not in comps:
            continue
        for p in f.Pads():
            k = (ref, p.GetNumber())
            seen.add(k)
            if k not in pins:
                if p.GetNetname():
                    prob.append("%s pad %s has net %s on the board, no such pin in the schematic" % (ref, k[1], p.GetNetname()))
                continue
            if pins[k] != p.GetNetname():
                prob.append("%s pad %s: board net %r, schematic net %r" % (ref, k[1], p.GetNetname(), pins[k]))
    for k in sorted(set(pins) - seen):
        if k[0] in fps and pins[k]:
            prob.append("%s pin %s (net %s) has no pad on the board" % (k[0], k[1], pins[k]))
    return prob


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=pcbq.DEFAULT_PCB)
    ap.add_argument("--sch", default=os.path.join(pcbq.PCB_DIR, "kicad", "steno.kicad_sch"))
    a = ap.parse_args()
    comps, pins = schematic_netlist(a.sch)
    b = pcbq.load(a.pcb)
    prob = compare(b, comps, pins)
    pcbq.finish("parity", prob, "%d components, %d schematic pins, %d differences" % (len(comps), len(pins), len(prob)))


if __name__ == "__main__":
    main()
