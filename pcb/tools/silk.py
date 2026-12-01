#!/usr/bin/env python3
"""Silkscreen for a board that is not shown: every label printable, readable and next to what it names.

    python3 tools/silk.py [--pcb kicad/steno.kicad_pcb] [--out FILE]      lay the labels out (in place unless --out)
    python3 tools/silk.py --check [--pcb ...]                             report only; exit 1 on a violation

The limits are the fab's (pcb/fab_spec.json "silkscreen"): text at least 1.0 mm high with at least 0.15 mm strokes (the fab says smaller
characters are "unidentifiable"), silk at least 0.15 mm from pads.  The house numbers are 1.0 mm / 0.16 mm, 0.2 mm from pads, 0.2 mm from holes and 0.5 mm from the
board edge.  The board lives under a plate and in a case, so the labels that matter are on the BOTTOM silk (what you see with the case
open): every reference designator, the key name (R3C8, T1 ...) of every switch next to its sensor, the net names of the test pads, the SWD
pin names, the USB-C and the board name / revision.

What the layout step does: sizes every bottom label to the house size, then re-places each one on the nearest free spot (never on a pad,
a hole, a part outline, the board edge or another label) within a few mm of the part it names; adds the key labels; hides what cannot
be placed legibly (listed at the end: it is named in docs/assembly instead of being printed too small).  Top silk (hidden under the plate)
is switched off.  Idempotent: running it again gives the same board."""
import argparse
import collections
import json
import math
import os
import re
import sys

import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import check_spec  # noqa: E402

M = 1e6
V = pcbnew.VECTOR2I
KEY_ID = re.compile(r"^(R\d+C\d+|T\d+)$")
CELL = 2.0


def mm(x):
    return int(round(x * M))


class Grid:
    def __init__(self):
        self.g = collections.defaultdict(list)

    def add(self, r):
        for cx in range(int(r[0] // CELL), int(r[2] // CELL) + 1):
            for cy in range(int(r[1] // CELL), int(r[3] // CELL) + 1):
                self.g[(cx, cy)].append(r)

    def hit(self, r):
        for cx in range(int(r[0] // CELL), int(r[2] // CELL) + 1):
            for cy in range(int(r[1] // CELL), int(r[3] // CELL) + 1):
                for o in self.g.get((cx, cy), ()):
                    if o[0] < r[2] and r[0] < o[2] and o[1] < r[3] and r[1] < o[3]:
                        return True
        return False


def rect(bb, m=0.0):
    return (bb.GetLeft() / M - m, bb.GetTop() / M - m, bb.GetRight() / M + m, bb.GetBottom() / M + m)


def silk_spec():
    spec = check_spec.load_spec()
    s = spec.get("silkscreen") or {}
    return {"min_h": s.get("fab_min_text_height", 1.0), "min_t": s.get("fab_min_stroke", 0.15), "h": s.get("text_height", 1.0),
            "t": s.get("stroke", 0.16), "pad": s.get("to_pad", 0.2), "hole": s.get("to_hole", 0.2), "edge": s.get("to_edge", 0.5),
            "ref_radius": s.get("ref_radius", 4.0), "key_radius": s.get("key_radius", 7.0), "gap": s.get("text_gap", 0.1)}


class Silk:
    def __init__(self, board):
        self.b = board
        self.s = silk_spec()
        self.BS = board.GetLayerID("B.Silkscreen")
        self.FS = board.GetLayerID("F.Silkscreen")
        ol = pcbnew.SHAPE_POLY_SET()
        board.GetBoardPolygonOutlines(ol, True)
        self.inner = pcbnew.SHAPE_POLY_SET(ol)
        self.inner.Inflate(-mm(self.s["edge"]), pcbnew.CORNER_STRATEGY_ROUND_ALL_CORNERS, mm(0.05))

    # ---- geometry ------------------------------------------------------------------------------------------------
    def fixed(self):
        """pads / holes / part outlines that silk must stay off, on the bottom side"""
        g = Grid()
        for f in self.b.GetFootprints():
            for p in f.Pads():
                if p.GetAttribute() == pcbnew.PAD_ATTRIB_NPTH:
                    g.add(rect(p.GetBoundingBox(), self.s["hole"]))
                elif p.IsOnLayer(pcbnew.B_Cu) or p.GetDrillSize().x > 0:
                    g.add(rect(p.GetBoundingBox(), self.s["pad"]))
            for sh in f.GraphicalItems():
                if sh.GetLayer() == self.BS and sh.GetClass() == "PCB_SHAPE":
                    g.add(rect(sh.GetBoundingBox(), 0.1))
        return g                                     # vias are tented (covered by mask): silk may run over them

    def inside(self, bb):
        pts = [(bb.GetLeft(), bb.GetTop()), (bb.GetRight(), bb.GetTop()), (bb.GetLeft(), bb.GetBottom()), (bb.GetRight(), bb.GetBottom())]
        return all(self.inner.Contains(V(x, y)) for x, y in pts)

    def style(self, t, h=None):
        h = self.s["h"] if h is None else h
        t.SetTextSize(V(mm(h), mm(h)))
        t.SetTextThickness(mm(self.s["t"]))

    def place(self, t, ax, ay, radius, grid, angles=(0, 90)):
        """put text t on the free spot nearest to (ax, ay) mm within radius; True if one was found (and the spot is then taken)"""
        steps = int(radius / 0.25)
        cands = [(i * 0.25, j * 0.25) for i in range(-steps, steps + 1) for j in range(-steps, steps + 1)
                 if (i * 0.25) ** 2 + (j * 0.25) ** 2 <= radius * radius]
        cands.sort(key=lambda d: d[0] * d[0] + d[1] * d[1])
        for ang in angles:
            t.SetTextAngleDegrees(ang)
            for dx, dy in cands:
                t.SetPosition(V(mm(ax + dx), mm(ay + dy)))
                bb = t.GetBoundingBox()
                r = rect(bb, self.s["gap"])
                if grid.hit(r) or not self.inside(bb):
                    continue
                grid.add(r)
                return True
        return False

    # ---- the layout ----------------------------------------------------------------------------------------------
    def layout(self):
        b, s = self.b, self.s
        grid = self.fixed()
        report = {"hidden": [], "keys": 0, "moved": 0, "labels": 0}
        # top silk is under the plate and the switches: nothing is printed there
        for f in b.GetFootprints():
            if f.Reference().GetLayer() == self.FS:
                f.Reference().SetVisible(False)
            f.Value().SetVisible(False)
        # key labels are re-made every time
        old = [d for d in b.GetDrawings() if d.GetClass() == "PCB_TEXT" and d.GetLayer() == self.BS and KEY_ID.match(d.GetText())]
        for d in old:
            b.Remove(d)
        # board labels (test pad names, SWD pins, board name): keep where they are if the spot is free, else move close by
        labels = [d for d in b.GetDrawings() if d.GetClass() == "PCB_TEXT" and d.GetLayer() == self.BS]
        for d in sorted(labels, key=lambda d: -len(d.GetText())):
            self.style(d, s["h"] if len(d.GetText()) < 12 else 1.2)
            p = d.GetPosition()
            tps = [f.GetPosition() for f in b.GetFootprints() if str(f.GetFPID().GetLibItemName()) == "TestPoint_Pad_D1.0mm"
                   and math.hypot(f.GetPosition().x - p.x, f.GetPosition().y - p.y) / M < 2.5]
            if tps:                                  # a test pad's name stays by its pad
                p = min(tps, key=lambda q: math.hypot(q.x - p.x, q.y - p.y))
            if not self.place(d, p.x / M, p.y / M, 3.5, grid, angles=(d.GetTextAngleDegrees() % 180, 90 if d.GetTextAngleDegrees() % 180 == 0 else 0)):
                d.SetText(d.GetText())
                report["hidden"].append("label " + d.GetText())
                b.Remove(d)
            else:
                report["labels"] += 1
        # reference designators: bigger parts first, then the crowded passives
        refs = []
        for f in b.GetFootprints():
            r = f.Reference()
            if r.GetLayer() == self.BS and (r.IsVisible() or f.GetFPID().GetLibItemName() not in ("SW_PLACEHOLDER_GateronLP_Magnetic", "TestPoint_Pad_D1.0mm", "Standoff_M2", "PadPair_P2.54mm")):
                refs.append(f)
        refs.sort(key=lambda f: (-len(list(f.Pads())), f.GetReference()))
        for f in refs:
            r = f.Reference()
            self.style(r)
            r.SetVisible(True)
            c = f.GetPosition()
            before = (r.GetPosition().x, r.GetPosition().y)
            ref = f.GetReference()
            far = 9.0 if not ref.startswith(("C", "R")) else s["ref_radius"] + 2.0       # chips and diodes are searched further than passives
            if (self.place(r, c.x / M, c.y / M, s["ref_radius"], grid) or self.place(r, c.x / M, c.y / M, far, grid)):
                report["moved"] += (r.GetPosition().x, r.GetPosition().y) != before
            else:
                r.SetVisible(False)
                report["hidden"].append(f.GetReference())
        # key names next to the switches
        for f in b.GetFootprints():
            if str(f.GetFPID().GetLibItemName()) != "SW_PLACEHOLDER_GateronLP_Magnetic":
                continue
            key = f.GetValue().replace("PLACEHOLDER_", "")
            t = pcbnew.PCB_TEXT(b)
            t.SetText(key)
            t.SetLayer(self.BS)
            t.SetMirrored(True)
            self.style(t)
            c = f.GetPosition()
            if self.place(t, c.x / M, c.y / M, s["key_radius"], grid) or self.place(t, c.x / M, c.y / M, s["key_radius"] + 3.0, grid):
                b.Add(t)
                report["keys"] += 1
            else:
                report["hidden"].append("key " + key)
        return report

    # ---- the checks ----------------------------------------------------------------------------------------------
    def check(self):
        b, s = self.b, self.s
        bad = []
        grid = self.fixed()
        texts = []                                   # (name, text object)
        for f in b.GetFootprints():
            r = f.Reference()
            if r.IsVisible() and r.GetLayer() == self.BS:
                texts.append((f.GetReference(), r))
            if r.IsVisible() and r.GetLayer() == self.FS:
                bad.append("%s: top silk (hidden under the plate)" % f.GetReference())
        keys = collections.Counter()
        tp_nets = set()
        for d in b.GetDrawings():
            if d.GetClass() == "PCB_TEXT" and d.GetLayer() == self.BS:
                texts.append(("'%s'" % d.GetText(), d))
                if KEY_ID.match(d.GetText()):
                    keys[d.GetText()] += 1
        placed = Grid()
        for name, t in texts:
            if t.GetTextHeight() / M < s["min_h"] - 1e-6:
                bad.append("%s: text %.2f mm high (fab minimum %.2f)" % (name, t.GetTextHeight() / M, s["min_h"]))
            if t.GetTextThickness() / M < s["min_t"] - 1e-6:
                bad.append("%s: stroke %.3f mm (fab minimum %.2f)" % (name, t.GetTextThickness() / M, s["min_t"]))
            bb = t.GetBoundingBox()
            if grid.hit(rect(bb, -0.02)):
                bad.append("%s: over a pad, hole, via or part outline" % name)
            if not self.inside(bb):
                bad.append("%s: too near the board edge" % name)
            if placed.hit(rect(bb, -0.02)):
                bad.append("%s: overlaps another label" % name)
            placed.add(rect(bb))
        wanted = {f.GetValue().replace("PLACEHOLDER_", "") for f in b.GetFootprints()
                  if str(f.GetFPID().GetLibItemName()) == "SW_PLACEHOLDER_GateronLP_Magnetic"}
        for k in sorted(wanted):
            if keys[k] != 1:
                bad.append("key %s has %d labels (want 1)" % (k, keys[k]))
        for f in b.GetFootprints():
            if str(f.GetFPID().GetLibItemName()) == "TestPoint_Pad_D1.0mm":
                pos = f.GetPosition()
                if not any(d.GetClass() == "PCB_TEXT" and d.GetLayer() == self.BS and math.hypot(d.GetPosition().x - pos.x, d.GetPosition().y - pos.y) / M < 4.0
                           for d in b.GetDrawings()):
                    bad.append("test pad %s has no label within 4 mm" % f.GetReference())
        return bad, len(texts), len(wanted)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=os.path.join(os.path.dirname(HERE), "kicad", "steno.kicad_pcb"))
    ap.add_argument("--out")
    ap.add_argument("--check", action="store_true")
    a = ap.parse_args()
    board = pcbnew.LoadBoard(a.pcb)
    sk = Silk(board)
    if a.check:
        bad, n, keys = sk.check()
        for line in bad[:40]:
            print("  " + line)
        print("silk: %d bottom labels, %d keys, %d problems" % (n, keys, len(bad)))
        sys.exit(1 if bad else 0)
    rep = sk.layout()
    board.Save(a.out or a.pcb)
    print("silk: %d refs moved, %d labels kept, %d key names added, %d not placed %s" % (
        rep["moved"], rep["labels"], rep["keys"], len(rep["hidden"]), json.dumps(rep["hidden"])))


if __name__ == "__main__":
    main()
