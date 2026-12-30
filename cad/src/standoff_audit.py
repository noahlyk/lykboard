#!/usr/bin/env python3
"""Standoff / spacer / screw contact audit: every pair with any overlap or a gap below TOUCH_MM that involves a lower standoff,
an upper spacer or a screw, listed with the gap and the overlap volume.  check.py imports `audit` (check 'standoff vs PCB contact').

    ~/.cache/steno-cad-venv/bin/python cad/src/standoff_audit.py [--af 4.0] [--all]      (after build.py)

Candidates are the REAL shapes used in the assembly STEP: the PCB and plate solids, the underside parts with their KiCad 3D models (the
box stand-ins where there is none), the rev C parts, switches, caps and the case.  Contact rules:
  lower standoff top  = PCB bottom face (gap 0.000, planar contact)   : the one intended contact, must be a face contact (volume 0)
  upper spacer bottom = PCB top face, top = plate underside           : intended planar contacts
  screws: the thread in the bore of their standoff / spacer is the only intended overlap (ALLOWED_OVERLAP)
Anything else under TOUCH_MM, or any overlap above OVERLAP_EPS mm3, is reported as a finding."""
import math, os, sys

SRC = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, SRC)
import model as M  # noqa: E402

TOUCH_MM = float(os.environ.get("TOUCH_MM", "0.05"))   # a gap below this counts as contact (printing tolerance is 0.1)
OVERLAP_EPS = 1e-6         # mm3: volume above this is an overlap (a coplanar face contact gives exactly 0)
HW = ("standoff", "spacer", "washer", "screw_top", "screw_bottom")
PLANAR = {("standoff", "pcb"), ("spacer", "pcb"), ("spacer", "plate"), ("washer", "plate"), ("standoff", "case")}   # contacts that must be faces: any volume is a finding
INTENDED = {                # (hardware group, other group) -> what the contact is
    ("standoff", "pcb"): "lower standoff top on the PCB bottom face",
    ("spacer", "pcb"): "upper spacer bottom on the PCB top face", ("spacer", "washer"): "washer on the spacer",
    ("washer", "plate"): "washer top under the plate", ("spacer", "plate"): "printed spacer top under the plate (no washer)",
    ("standoff", "screw_top"): "thread in the standoff bore", ("standoff", "screw_bottom"): "thread in the standoff bore",
    ("spacer", "screw_top"): "screw shank in the spacer bore", ("spacer", "screw_bottom"): "thread in the tapped spacer",
    ("screw_top", "plate"): "screw head bearing on the plate top", ("screw_bottom", "case"): "bottom screw head in the floor countersink",
    ("standoff", "case"): "standoff on the floor",
}


def _world(m):
    """(label, group, solid) for every candidate, the real model wherever the assembly uses one"""
    out = []
    for p in m.parts:
        g = p["group"]
        if g in HW:
            continue
        shape = p.get("real", p["shape"])
        if g == "part" and "real" in p:
            locs = p["locs"]
            for loc, r in zip(locs, p.get("refs") or range(len(locs))):
                out.append(("%s %s" % (p["name"], r), g, shape.moved(loc)))
            continue
        if p["locs"] is None:
            out.append((p["name"], g, shape))
        else:
            for i, loc in enumerate(p["locs"]):
                out.append(("%s %d" % (p["name"], i), g, shape.moved(loc)))
    return out


def audit(m, report_all=False, look=0.5):
    """-> dict(rows, intended, near, hw, cand).  rows = findings: gap < TOUCH_MM or overlap, not an intended contact.
    near = every non-intended pair closer than `look` (gap), for the clearance numbers."""
    hw = [(n, g, s, r) for n, g, s, c, r, p in m.instances(HW)]
    world = _world(m)
    wbb = [w[2].bounding_box() for w in world]
    rows, intended, near = [], [], []
    for n, g, s, r in hw:
        b = s.bounding_box()
        for (ln, lg, ls), lb in zip(world, wbb):
            if (b.min.X > lb.max.X + look or lb.min.X > b.max.X + look or b.min.Y > lb.max.Y + look or
                    lb.min.Y > b.max.Y + look or b.min.Z > lb.max.Z + look or lb.min.Z > b.max.Z + look):
                continue
            try:
                gap = s.distance_to(ls)
            except Exception:
                gap = float("nan")
            if gap != gap or gap >= look:
                if gap != gap:
                    rows.append((n, g, ln, lg, gap, float("nan")))
                continue
            vol = 0.0
            if gap < TOUCH_MM:
                try:
                    i = s & ls
                    vol = sum(x.volume for x in i.solids()) if i is not None else 0.0
                except Exception:
                    vol = float("nan")
            row = (n, g, ln, lg, gap, vol)
            tag = INTENDED.get((g, lg))
            if tag is not None:
                intended.append(row + (tag,))
                if (g, lg) in PLANAR and (vol > OVERLAP_EPS or gap > 1e-6 or vol != vol):
                    rows.append(row)                        # a face contact that is not exact: a finding
                continue
            near.append(row)
            if gap < TOUCH_MM or vol > OVERLAP_EPS:
                rows.append(row)
    return dict(rows=rows, intended=intended, near=near, hw=len(hw), cand=len(world))


def main():
    af = None
    if "--af" in sys.argv:
        af = float(sys.argv[sys.argv.index("--af") + 1])
        M.STANDOFF_AF = af
    m = M.Model().build()
    res = audit(m, look=float(os.environ.get("LOOK_MM", "0.5")))
    print("AF %.2f: %d hardware instances vs %d candidates" % (M.STANDOFF_AF, res["hw"], res["cand"]))
    print("intended contacts: %d (planar contacts must have volume 0 and gap 0)" % len(res["intended"]))
    kinds = {}
    for n, g, ln, lg, gap, vol, tag in res["intended"]:
        k = (g, lg)
        a = kinds.setdefault(k, [0, 0.0, 0.0, tag])
        a[0] += 1
        a[1] = max(a[1], vol if vol == vol else 1e9)
        a[2] = max(a[2], gap if gap == gap else 1e9)
    for k, a in sorted(kinds.items()):
        print("  %-12s x %-9s n=%-3d max gap %.4f max vol %.4f  %s" % (k[0], k[1], a[0], a[2], a[1], a[3]))
    print("FINDINGS (gap < %.2f or overlap, or a face contact that is not exact): %d" % (TOUCH_MM, len(res["rows"])))
    for n, g, ln, lg, gap, vol in sorted(res["rows"], key=lambda r: -r[5]):
        print("  %-26s | %-34s gap %.4f  vol %.5f mm3" % (n, ln, gap, vol))
    print("NEAR (gap < look, not intended): %d" % len(res["near"]))
    for n, g, ln, lg, gap, vol in sorted(res["near"], key=lambda r: r[4])[:25]:
        print("  %-26s | %-34s gap %.4f" % (n, ln, gap))


if __name__ == "__main__":
    main()
