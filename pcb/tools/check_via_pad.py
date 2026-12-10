#!/usr/bin/env python3
"""Every via keeps a solder-mask dam from every exposed SMD pad (same net or not).

    python3 tools/check_via_pad.py [--pcb kicad/steno.kicad_pcb] [--list]

Rule (numbers in pcb/fab_spec.json "via_pad"): the edge of a via's copper ring is at least `gap` (0.15 mm) from the copper
of every SMD pad (so the drill edge of a 0.6 / 0.3 via is >= 0.30 mm away, of a 0.5 / 0.3 via >= 0.25 mm).  Why: the mask
expansion is 0, so a ring against a pad leaves no mask web between the solder and the via: solder bridges onto the via or
runs down the hole of a tented via whose tent is thin at the rim.  0.15 mm is above the fab's 0.13 mm black-mask bridge
(fab_spec "mfg" min_mask_bridge).
Exceptions, all explicit in fab_spec.json "via_pad":
 * `tight`: {"REF PAD": reason}: no room for 0.15 mm beside this pad; `gap_min` (0.10 mm) still applies.
 * `footprint_vias`: {"REF PAD": reason}: plated holes a footprint puts inside its own SMD pad on purpose (thermal pads).
An entry that no longer matches anything fails too, so the lists cannot go stale.
Exit 1 on any violation; one summary line."""
import argparse
import collections
import json
import math
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbq  # noqa: E402
from pcbq import pcbnew, M  # noqa: E402

EPS = 0.001                                             # mm, rounding of nm coordinates
FOOTPRINT_VIA_MAX_DRILL = 0.4                           # mm; a plated pad with a smaller hole is a via, not a lead


def rule(path=None):
    with open(path or os.path.join(pcbq.PCB_DIR, "fab_spec.json")) as f:
        return json.load(f)["via_pad"]


def smd_pads(b):
    """[(pad, layer)] SMD pads with copper (paste-only apertures have none)"""
    return [(p, L) for p in pcbq.all_pads(b) if p.GetAttribute() in (pcbnew.PAD_ATTRIB_SMD, pcbnew.PAD_ATTRIB_CONN)
            for L in (pcbnew.F_Cu, pcbnew.B_Cu) if p.IsOnLayer(L)]


def point_gap(pad, layer, pos, reach):
    """distance (mm) from the point to the pad copper, or None when farther than `reach` mm; 0 inside"""
    sh = pad.GetEffectiveShape(layer)
    hi = int(reach * M)
    if not sh.Collide(pos, hi):
        return None
    if sh.Collide(pos, 0):
        return 0.0
    lo = 0
    while hi - lo > 500:
        mid = (lo + hi) // 2
        if sh.Collide(pos, mid):
            hi = mid
        else:
            lo = mid
    return hi / M


def vias(b):
    """[(position, ring radius mm, drill radius mm, net name, own "REF PAD" or None, item)]: board vias and footprint vias"""
    out = []
    for v in pcbq.tracks(b)[1]:
        out.append((v.GetPosition(), v.GetWidth(pcbnew.F_Cu) / M / 2, v.GetDrillValue() / M / 2, v.GetNetname(), None, v))
    for f in b.GetFootprints():
        for p in f.Pads():
            if p.GetAttribute() == pcbnew.PAD_ATTRIB_PTH and 0 < p.GetDrillSize().x <= FOOTPRINT_VIA_MAX_DRILL * M:
                out.append((p.GetPosition(), min(p.GetSizeX(), p.GetSizeY()) / M / 2, p.GetDrillSize().x / M / 2,
                            p.GetNetname(), "%s %s" % (f.GetReference(), p.GetNumber()), p))
    return out


def measure(b, reach=0.5):
    """[{x, y, net, own, ref, pad, ring, drill}] every (via, SMD pad) pair whose ring edge is within `reach` mm; ring /
    drill = ring edge / hole edge to pad copper, mm (negative: overlaps)"""
    grid = collections.defaultdict(list)
    for p, L in smd_pads(b):
        bb = p.GetBoundingBox()
        for i in range(int(bb.GetLeft() // (2 * M)) - 1, int(bb.GetRight() // (2 * M)) + 2):
            for j in range(int(bb.GetTop() // (2 * M)) - 1, int(bb.GetBottom() // (2 * M)) + 2):
                grid[i, j].append((p, L))
    out = []
    for pos, r, dr, net, own, _ in vias(b):
        for p, L in grid[int(pos.x // (2 * M)), int(pos.y // (2 * M))]:
            d = point_gap(p, L, pos, r + reach)
            if d is not None:
                out.append({"x": pos.x / M, "y": pos.y / M, "net": net, "own": own, "pad_net": p.GetNetname(), "pad": "%s %s" % (
                    p.GetParentFootprint().GetReference(), p.GetNumber()), "ring": d - r, "drill": d - dr})
    return out


def violations(b, s=None):
    """(problem strings, used tight keys, used footprint-via keys)"""
    s = s or rule()
    prob, tight, fpv = [], set(), set()
    for m in measure(b):
        other = m["pad_net"] != m["net"]
        need = max(s["gap"], s.get("gap_other", 0)) if other and not m["own"] else s["gap"]
        if m["ring"] >= need - EPS:
            continue
        if m["own"]:                                    # a footprint's own via
            if m["own"] in s["footprint_vias"] and m["own"] == m["pad"]:
                fpv.add(m["own"])
                continue
        elif m["pad"] in s["tight"] and not other and m["ring"] >= s["gap_min"] - EPS:
            tight.add(m["pad"])
            continue
        prob.append("via %s (%.3f, %.3f) ring %.3f mm / hole %.3f mm from %s pad copper (min %.2f)" % (
            m["net"], m["x"], m["y"], m["ring"], m["drill"], m["pad"], need))
    return prob, tight, fpv


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=pcbq.DEFAULT_PCB)
    ap.add_argument("--list", action="store_true", help="print every problem")
    a = ap.parse_args()
    b = pcbq.load(a.pcb)
    s = rule()
    prob, tight, fpv = violations(b, s)
    ms = [m for m in measure(b) if not m["own"]]
    counts = "touching a pad %d, other-net min %.3f mm, other-net under 0.3 mm: %d" % (
        len({(m["x"], m["y"]) for m in ms if m["ring"] <= EPS}),
        min([m["ring"] for m in ms if m["pad_net"] != m["net"]] or [9]),
        len({(m["x"], m["y"]) for m in ms if m["pad_net"] != m["net"] and m["ring"] < 0.3 - EPS}))
    n_bad = len(prob)
    prob += ["fab_spec via_pad.tight '%s' matches nothing: remove it" % k for k in s["tight"] if k not in tight]
    prob += ["fab_spec via_pad.footprint_vias '%s' matches nothing: remove it" % k for k in s["footprint_vias"] if k not in fpv]
    pcbq.finish("via-pad", prob, "%d vias, %d closer than %.2f mm to an SMD pad (%d pads excepted at >= %.2f, %d footprint-via pads)" % (
        len(pcbq.tracks(b)[1]), n_bad, s["gap"], len(tight), s["gap_min"], len(fpv)) + "; " + counts, limit=10 ** 6 if a.list else 12)


if __name__ == "__main__":
    main()
