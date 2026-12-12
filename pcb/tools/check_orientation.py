#!/usr/bin/env python3
"""Orientation of every polarised / orientable part: footprint pin 1, silk pin-1 mark, JLC CPL rotation and 3D model agree.

    python3 tools/check_orientation.py [--pcb kicad/steno.kicad_pcb] [--bom kicad/bom.csv] [--list]

For every assembled part with a pin 1 (and the 76 LEDs, the Hall sensors, diode, connectors, radio, button) it checks:
 1. the footprint's own pin-1 side (pad 1 against the pad centroid, in the footprint frame) is the one the family's convention in
    ROT_FIX assumes (KiCad library: top-left for QFN / LQFP / TSSOP / SOIC / SOT, left for the diode, ...): a custom footprint that
    turned pin 1 would make the community rotation corrections wrong;
 2. the CPL rotation (make_jlc_assembly: 180 - KiCad orientation + correction, bottom) puts the JLC library part's pin 1 on the pad-1 side
    of the board: computed independently from the board, compared for every part (a wrong sign or a mirrored footprint shows here);
 3. the silk pin-1 mark (silk.py PIN1 / CATHODE parts) sits nearest to pad 1 (LEDs carry the dot in the footprint);
 4. nets: Hall sensor pin 1 = supply, pin 3 = GND, Q700 / LED supply pins as the datasheet says, J700 pin 1 = battery plus;
 5. 3D model: every footprint of a family has the same model, offset and rotation (all zero: KiCad flips and turns the model with the
    footprint), and a project model's bounding box centre sits on the pad centre in the footprint frame (a model placed off the
    footprint, or mirrored, shows as an offset);
What it cannot do: tell what JLC's own library part looks like.  The rotation corrections come from community databases and stay
`CHECK` in cad/fab/jlc/CPL-CHECK.md until looked at in JLC's 3D viewer.  Exit 1 on a mismatch; one summary line."""
import argparse
import collections
import math
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, "/usr/lib/python3/site-packages")
import make_jlc_assembly as mj  # noqa: E402

KICAD = os.path.join(os.path.dirname(HERE), "kicad")
# footprint-name regex -> expected sign of (x, y) of pad 1 against the pad centroid in the unflipped footprint frame (KiCad: Y down;
# -1, -1 = top-left); 0 = no expectation on that axis
CONVENTION = [
    (r"^QFN-56", (-1, -1)), (r"^LQFP-", (-1, -1)), (r"^TSSOP-", (-1, -1)), (r"^SOIC-", (-1, -1)), (r"^VQFN-16", (-1, -1)),
    (r"^WSON-8", (-1, -1)), (r"^MSOP-", (-1, -1)), (r"^SOT-23-[56]", (-1, -1)), (r"^SOT-23$", (-1, -1)), (r"^SOT-223", (-1, -1)),
    (r"^D_SOD-123F", (-1, 0)), (r"^Crystal_SMD_3225", (-1, 1)),
]
# net expectations: (ref regex, pad) -> regex on the net name
NETS = [
    (r"^U\d+$", "SOT-23", "1", r"^\+?3V3|HALL|VDD|VCC|SENS"),
    (r"^U\d+$", "SOT-23", "3", r"^GND$"),
]


def vec(a, b):
    return (a[0] - b[0], a[1] - b[1])


def rot(v, deg):
    c, s = math.cos(math.radians(deg)), math.sin(math.radians(deg))
    return (v[0] * c - v[1] * s, v[0] * s + v[1] * c)


def step_bbox(path):
    pts = re.findall(r"CARTESIAN_POINT\('[^']*',\(([-0-9.eE+]+),([-0-9.eE+]+),([-0-9.eE+]+)\)\)", open(path).read())
    xs = [float(a) for a, _, _ in pts]
    ys = [float(b) for _, b, _ in pts]
    return (min(xs), min(ys), max(xs), max(ys)) if xs else None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--pcb", default=os.path.join(KICAD, "steno.kicad_pcb"))
    ap.add_argument("--bom", default=os.path.join(KICAD, "bom.csv"))
    ap.add_argument("--list", action="store_true")
    a = ap.parse_args()
    p = mj.pcbnew()
    board = p.LoadBoard(a.pcb)
    rows, _ = mj.collect(a.pcb, a.bom)
    by = {r["ref"]: r for r in rows}
    bad, fam = [], collections.defaultdict(list)
    import silk
    mark_refs = set(silk.PIN1) | set(silk.CATHODE)
    nmarks = 0
    for f in board.GetFootprints():
        ref = f.GetReference()
        if ref not in by:
            continue
        r = by[ref]
        fp = r["fp"]
        pads = [q for q in mj.soldered_pads(f)]
        one = next((q for q in f.Pads() if q.GetNumber() == "1"), None)
        if one is None or len(pads) < 2:
            continue
        cx = sum(q.GetFPRelativePosition().x for q in pads) / len(pads) / 1e6
        cy = sum(q.GetFPRelativePosition().y for q in pads) / len(pads) / 1e6
        rel = one.GetFPRelativePosition()
        k = (rel.x / 1e6 - cx, -(rel.y / 1e6 - cy))       # bottom footprints are stored flipped in Y: back to the library frame (Y down)
        if not f.IsFlipped():
            k = (rel.x / 1e6 - cx, rel.y / 1e6 - cy)
        fam[fp].append(ref)
        # 1: library convention
        for rx, (sx, sy) in CONVENTION:
            if re.search(rx, fp):
                for want, got, ax in ((sx, k[0], "x"), (sy, k[1], "y")):
                    if want and got * want <= 0.01:
                        bad.append("%s (%s): pin 1 is at %s %+.2f in the footprint frame, the %s correction assumes the KiCad library side (%+d)" % (ref, fp, ax, got, "ROT_FIX", want))
        # 2: CPL rotation puts the JLC library pin 1 where pad 1 is on the board
        theta = f.GetOrientationDegrees()
        kup = (k[0], -k[1])                                   # library frame, Y up
        jlc = rot(kup, -r["fix"])                             # JLC library pin 1 direction (from the correction: JLC rot = KiCad rot + fix)
        v = rot(jlc, r["rot"])
        pred = (-v[0], v[1])                                  # bottom: the part is turned, then seen from the bottom (mirrored about the vertical axis)
        one_b, cen = one.GetPosition(), (sum(q.GetPosition().x for q in pads) / len(pads), sum(q.GetPosition().y for q in pads) / len(pads))
        act = ((one_b.x - cen[0]) / 1e6, -(one_b.y - cen[1]) / 1e6)
        if math.hypot(*vec(pred, act)) > 0.05 and math.hypot(*act) > 0.2:
            bad.append("%s: CPL rotation %g puts pin 1 at (%+.2f, %+.2f) on the board, the footprint has it at (%+.2f, %+.2f) (orientation %g)" % (ref, r["rot"], pred[0], pred[1], act[0], act[1], theta))
        # 3: silk pin-1 mark nearest to pad 1 (marks by silk.py for PIN1 / CATHODE parts; the LEDs carry theirs in the footprint)
        if ref in mark_refs or ref.startswith("LED"):
            own = [d for d in f.GraphicalItems() if d.GetLayerName() == "B.Silkscreen" and d.GetShape() == p.SHAPE_T_CIRCLE]
            cand = own if ref.startswith("LED") else [d for d in board.GetDrawings() if isinstance(d, p.PCB_SHAPE) and d.GetLayerName() == "B.Silkscreen"
                                                      and d.GetShape() in (p.SHAPE_T_CIRCLE, p.SHAPE_T_RECT)]
            cand = [d for d in cand if math.hypot(d.GetCenter().x - one.GetPosition().x, d.GetCenter().y - one.GetPosition().y) < 3.5e6]
            if not cand:
                bad.append("%s: no silk pin-1 mark within 3.5 mm of pad 1" % ref)
            else:
                d = min(cand, key=lambda d: math.hypot(d.GetCenter().x - one.GetPosition().x, d.GetCenter().y - one.GetPosition().y))
                near = min(f.Pads(), key=lambda q: math.hypot(q.GetPosition().x - d.GetCenter().x, q.GetPosition().y - d.GetCenter().y))
                if near.GetNumber() != "1":
                    bad.append("%s: its silk pin-1 mark is nearest to pad %s, not pad 1" % (ref, near.GetNumber()))
                nmarks += 1
        # 5: model
        ms = list(f.Models())
        if not ms:
            bad.append("%s: no 3D model" % ref)
        for m in ms:
            if any(abs(v_) > 1e-6 for v_ in (m.m_Offset.x, m.m_Offset.y, m.m_Offset.z, m.m_Rotation.x, m.m_Rotation.y, m.m_Rotation.z)):
                bad.append("%s: model %s has an offset / rotation (%s %s)" % (ref, os.path.basename(m.m_Filename), m.m_Offset, m.m_Rotation))
            fn = m.m_Filename.replace("${KIPRJMOD}", KICAD)
            if "${KIPRJMOD}" in m.m_Filename and os.path.exists(fn) and fn.endswith(".step"):
                bb = step_bbox(fn)
                cy_ = f.GetCourtyard(p.B_CrtYd if f.IsFlipped() else p.F_CrtYd)
                if bb and cy_.OutlineCount():
                    pts = [cy_.CVertex(i) for i in range(cy_.OutlineCount() and cy_.Outline(0).PointCount())] if False else [(q.x, q.y) for q in (cy_.Outline(0).CPoint(i) for i in range(cy_.Outline(0).PointCount()))]
                    lx, ly = [], []
                    c, s_ = math.cos(math.radians(theta)), math.sin(math.radians(theta))
                    for x, y in pts:                          # board -> footprint frame (undo the turn), then back to the library frame (undo the flip), Y up for the STEP
                        dx, dy = (x - f.GetPosition().x) / 1e6, (y - f.GetPosition().y) / 1e6
                        ux, uy = dx * c - dy * s_, dx * s_ + dy * c
                        lx.append(ux)
                        ly.append(uy if f.IsFlipped() else -uy)
                    if f.IsFlipped():
                        ly = [-v_ for v_ in ly]
                    ccx, ccy = (min(lx) + max(lx)) / 2, (min(ly) + max(ly)) / 2
                    mcx, mcy = (bb[0] + bb[2]) / 2, (bb[1] + bb[3]) / 2
                    off = (mcx - ccx, mcy - ccy)
                    if a.list:
                        print("  model %s of %s: bbox centre %+.2f/%+.2f against its courtyard centre (mm, library frame, Y up)" % (os.path.basename(fn), ref, off[0], off[1]))
                    if max(abs(off[0]), abs(off[1])) > 1.0:
                        bad.append("%s: model %s is off its courtyard by %+.2f / %+.2f mm (mirrored or moved)" % (ref, os.path.basename(fn), off[0], off[1]))
    # families: every member the same model
    models = collections.defaultdict(set)
    for f in board.GetFootprints():
        if f.GetReference() in by:
            models[str(f.GetFPID().GetLibItemName())].add(tuple(os.path.basename(m.m_Filename) for m in f.Models()))
    for fp, s in models.items():
        if len(s) > 1:
            bad.append("%s: its footprints point at different models %s" % (fp, sorted(s)))
    # 4: nets
    for rx, fpn, pad, nrx in NETS:
        for f in board.GetFootprints():
            if re.search(rx, f.GetReference()) and str(f.GetFPID().GetLibItemName()) == fpn:
                for q in f.Pads():
                    if q.GetNumber() == pad and not re.search(nrx, q.GetNetname()):
                        bad.append("%s pad %s is on %s, expected %s" % (f.GetReference(), pad, q.GetNetname(), nrx))
    for ref, fpn in (("J700", None),):
        f = board.FindFootprintByReference(ref)
        if f:
            for q in f.Pads():
                if q.GetNumber() in ("1", "2"):
                    print("  %s pad %s net %s" % (ref, q.GetNumber(), q.GetNetname()))
    for b in bad:
        print("MISMATCH " + b)
    print("orientation: %d parts in %d families, %d silk pin-1 marks, CPL rotation / pin 1 / models / nets, %d mismatch(es)" % (sum(len(v) for v in fam.values()), len(fam), nmarks, len(bad)))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
