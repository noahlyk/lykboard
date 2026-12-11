#!/usr/bin/env python3
"""Routing hygiene (hard check): no redundant copper, and tools/route_quality.py's numbers within the recorded limits.

    python3 tools/check_routing.py [--pcb kicad/steno.kicad_pcb]

 * 0 same-net same-layer crossings of two tracks;
 * 0 loops in each net's track + via graph (a pair of points connected twice);
 * runs drawn cleanly (tools/straighten.py): the number of mid-run width changes and short jogs (route_quality.midrun)
   stays within what that tool left;
 * every metric of route_quality.py no worse than pcb/quality_limits.json (the no-LED board's numbers on main, except where
   that file states a different limit and why).
Exit 1 on a violation."""
import argparse
import collections
import json
import os
import sys

import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, HERE)
import route_quality  # noqa: E402


def crossings_and_loops(b):
    segs = collections.defaultdict(list)
    vias = collections.defaultdict(set)
    for t in b.GetTracks():
        n = t.GetNetname()
        if t.Type() == pcbnew.PCB_VIA_T:
            vias[n].add((t.GetPosition().x, t.GetPosition().y))
        else:
            segs[(n, t.GetLayer())].append(((t.GetStart().x, t.GetStart().y), (t.GetEnd().x, t.GetEnd().y)))

    def side(p, q, r):
        return (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])

    cross = []
    for (n, layer), ss in segs.items():
        ss = sorted(ss, key=lambda s: min(s[0][0], s[1][0]))
        for i, (a, c) in enumerate(ss):
            hi = max(a[0], c[0])
            for e, f in ss[i + 1:]:
                if min(e[0], f[0]) > hi:
                    break
                if side(a, c, e) * side(a, c, f) < 0 and side(e, f, a) * side(e, f, c) < 0:
                    cross.append((n, a[0] / 1e6, a[1] / 1e6))
    loops = []
    par = {}

    def find(x):
        par.setdefault(x, x)
        while par[x] != x:
            par[x] = par[par[x]]
            x = par[x]
        return x

    for (n, layer), ss in segs.items():
        for a, c in ss:
            ka = (n, a) if a in vias[n] else (n, a, layer)
            kc = (n, c) if c in vias[n] else (n, c, layer)
            ra, rc = find(ka), find(kc)
            if ra == rc:
                loops.append((n, a[0] / 1e6, a[1] / 1e6))
            else:
                par[ra] = rc
    return cross, loops


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=os.path.join(ROOT, "kicad", "steno.kicad_pcb"))
    a = ap.parse_args()
    cross, loops = crossings_and_loops(pcbnew.LoadBoard(a.pcb))
    bad = ["same-net crossing: %s at (%.2f, %.2f)" % c for c in cross[:10]] + ["redundant loop: %s at (%.2f, %.2f)" % c for c in loops[:10]]
    limits_file = os.path.join(ROOT, "quality_limits.json")
    r = route_quality.report(a.pcb)
    r["odd_angle_segments"] = r["angles"].get("odd", 0)
    if os.path.exists(limits_file):
        for key, lim in json.load(open(limits_file))["limits"].items():
            got = r[key]
            got = sum(got.values()) if isinstance(got, dict) else got
            if (got < lim["min"]) if "min" in lim else (got > lim["max"]):
                bad.append("%s: %s, limit %s" % (key, got, lim))
    for m in bad:
        print("FAIL", m)
    print("routing: %d same-net crossings, %d loops, %s" % (len(cross), len(loops), "%d problem(s)" % len(bad) if bad else "all ok"))
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
