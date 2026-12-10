#!/usr/bin/env python3
"""Manufacturing spec check: spacing, widths, via rings, hole and edge clearances against `pcb/fab_spec.json`.

    python3 tools/check_spec.py [--pcb kicad/steno.kicad_pcb] [--json]

Runs KiCad's DRC on a private copy of the board with the "house" rules from fab_spec.json (stricter than the fab's
stated minimums, which are listed there with their source) and reports every violation of: copper clearance, track
width, via diameter and annular ring, copper-to-hole clearance, hole-to-hole, copper-to-edge.  The board's own project
rules are not used, so the result does not depend on the settings the router worked with.  Exit 1 on any violation.
With --json prints {"violations": [{rule, layer, x, y, gap, min, items}], "counts": {rule: n}} (mm)."""
import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, HERE)
import led_sites as LS  # noqa: E402
RULES = ("clearance", "track_width", "via_diameter", "annular_width", "hole_clearance", "hole_to_hole",
         "copper_edge_clearance")


def load_spec(path=None):
    with open(path or os.path.join(ROOT, "fab_spec.json")) as f:
        return json.load(f)


def dru(h, exceptions=None):
    r = [("clearance", "clearance", h["clearance"]), ("track width", "track_width", h["track_width"]),
         ("via diameter", "via_diameter", h["via_diameter_min"]), ("annular", "annular_width", h["via_annular"]),
         ("hole clearance", "hole_clearance", h["hole_clearance"]), ("hole to hole", "hole_to_hole", h["hole_to_hole"]),
         ("edge", "edge_clearance", h["edge_clearance"])]
    text = "(version 1)\n" + "".join('(rule "spec %s" (constraint %s (min %.3fmm)))\n' % (n, c, v) for n, c, v in r)
    # an LED's own pads may come to led_sites.EDGE_PAD of its routed window (the part's footprint fixes them; fab minimum 0.2)
    text += ('(rule "spec exception LED window" (condition "A.Type == \'Pad\' && A.memberOfFootprint(\'LED*\')") '
             '(constraint edge_clearance (min %.3fmm)))\n' % LS.EDGE_PAD)
    # documented exceptions, after the general rules (the last matching rule wins): a smaller minimum inside the named rule area of the same name on the board
    for name, e in (exceptions or {}).items():
        cond = "A.insideArea('%s') || B.insideArea('%s')" % (name, name)
        for c, key in (("clearance", "clearance"), ("track_width", "track_width")):
            text += '(rule "spec exception %s %s" (condition "%s") (constraint %s (min %.3fmm)))\n' % (name, c, cond, c, e[key])
    return text


def project(h):
    """a minimal KiCad project whose own minimums equal the house values, so nothing looser can apply"""
    return {"board": {"design_settings": {"rules": {
        "min_clearance": h["clearance"], "min_track_width": h["track_width"], "min_via_diameter": h["via_diameter_min"],
        "min_via_annular_width": h["via_annular"], "min_hole_clearance": h["hole_clearance"],
        "min_hole_to_hole": h["hole_to_hole"], "min_copper_edge_clearance": h["edge_clearance"],
        "min_through_hole_diameter": 0.3}}},
        "net_settings": {"classes": [{"name": "Default", "clearance": h["clearance"], "track_width": 0.2,
                                      "via_diameter": 0.6, "via_drill": 0.3, "priority": 2147483647}], "meta": {"version": 3}},
        "meta": {"filename": "spec.kicad_pro", "version": 3}}


def check(pcb, spec=None):
    """list of violations (dicts); raises if kicad-cli fails"""
    spec = spec or load_spec()
    h = spec["house"]
    with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as t:
        shutil.copy(pcb, os.path.join(t, "spec.kicad_pcb"))
        with open(os.path.join(t, "spec.kicad_dru"), "w") as f:
            f.write(dru(h, spec.get("exceptions")))
        with open(os.path.join(t, "spec.kicad_pro"), "w") as f:
            json.dump(project(h), f)
        out = os.path.join(t, "drc.json")
        r = subprocess.run(["kicad-cli", "pcb", "drc", "--severity-all", "--refill-zones", "--format", "json", "-o", out,
                            os.path.join(t, "spec.kicad_pcb")], capture_output=True, text=True)
        if not os.path.exists(out):
            raise RuntimeError("kicad-cli drc failed: %s %s" % (r.stdout[-300:], r.stderr[-300:]))
        with open(out) as f:
            rep = json.load(f)
    viol = []
    for v in rep.get("violations", []):
        if v["type"] not in RULES:
            continue
        items = v.get("items", [])
        desc = " | ".join(i["description"] for i in items)
        m = re.search(r"actual ([0-9.]+) mm", v["description"])
        mn = re.search(r"min ([0-9.]+) mm", v["description"])
        pos = items[0]["pos"] if items else {"x": 0, "y": 0}
        lay = next((l for l in ("B.Cu", "F.Cu", "In1.Cu", "In2.Cu") if l in desc), "")
        viol.append({"rule": v["type"], "layer": lay, "x": round(pos["x"], 3), "y": round(pos["y"], 3),
                     "gap": float(m.group(1)) if m else None, "min": float(mn.group(1)) if mn else None,
                     "items": [i["description"] for i in items]})
    return viol


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=os.path.join(ROOT, "kicad", "steno.kicad_pcb"))
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args()
    viol = check(a.pcb)
    counts = {}
    for v in viol:
        counts[v["rule"]] = counts.get(v["rule"], 0) + 1
    if a.json:
        print(json.dumps({"violations": viol, "counts": counts}))
    else:
        for v in sorted(viol, key=lambda v: (v["gap"] if v["gap"] is not None else 9))[:12]:
            print("  %-22s %-5s (%.2f, %.2f) gap %s min %s  %s" % (v["rule"], v["layer"], v["x"], v["y"], v["gap"], v["min"],
                                                                      v["items"][0][:60] if v["items"] else ""))
        print("fab spec: %d violations %s" % (len(viol), counts if counts else ""))
    sys.exit(1 if viol else 0)


if __name__ == "__main__":
    main()
