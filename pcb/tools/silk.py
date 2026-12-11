#!/usr/bin/env python3
"""Silkscreen for a board that is not shown: every label printable, readable and next to what it names.

    python3 tools/silk.py [--pcb kicad/steno.kicad_pcb] [--out FILE]      lay the labels out (in place unless --out)
    python3 tools/silk.py --check [--pcb ...]                             report only; exit 1 on a violation

The limits are the fab's (pcb/fab_spec.json "silkscreen"): text at least 1.0 mm high with at least 0.15 mm strokes (the fab says smaller
characters are "unidentifiable"), silk at least 0.15 mm from pads.  The house numbers are 1.0 mm / 0.16 mm, 0.2 mm from pads, 0.2 mm from holes and 0.5 mm from the
board edge.  The board lives under a plate and in a case, so the labels that matter are on the BOTTOM silk (what you see with the case
open): every reference designator, the key name (R3C8, T1 ...) of every switch next to its sensor, the net names of the test pads, the SWD
pin names, the USB-C and the board name / revision.  A name beside a bare pad (test pad, J2 pin, pad pair) must be nearer to
its own pad than to any other named pad, and a J2 pin name square to its pad; both are laid out and checked here.  So are the
big pin-1 dots of the ICs (PIN1) and the cathode bar and "K" of D300, for hand soldering: outside every courtyard, nearest to pad 1.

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
import check_spec

M = 1e6
V = pcbnew.VECTOR2I
# the six parts of every key cell (sensor U, decoupling C, filter C+100, filter R, LED, LED cap C+600): one key name (R1C1) stands for all of
# them on the silk; their references stay in the PCB data, schematic, BOM and position files
CELL_PART = re.compile(r"^(?:U|R|LED)(\d{1,2})$|^C(\d{1,2}|1\d\d|6\d\d)$")


def cell_part(ref):
    m = CELL_PART.match(ref)
    if not m:
        return False
    n = int(m.group(1) or m.group(2))
    n = n - 100 if 101 <= n <= 176 else n - 600 if 601 <= n <= 676 else n
    return 1 <= n <= 76


KEY_NUDGE = 0.3                  # mm, see layout(): key names sit this much (down and left from the back) nearer the switch centre
KEY_ID = re.compile(r"^(R\d+C\d+|T\d+)$")
CELL = 2.0
REF_STEP, REF_ROUNDS = 0.1, 14    # mm between the spots tried for a reference; orders tried to leave as few out as possible
# what is printed beside bare pads (generate.py imports these): test pads by net, J2 by pin, one name per pad pair / row
TP_LABEL = {"VBUS": "VBUS", "+3V3": "3V3", "+3V3A": "3V3A", "GND": "GND", "MUX_S0": "S0", "MUX_S1": "S1",
            "MUX_S2": "S2", "MUX0_OUT": "M0", "MUX9_OUT": "M9", "SCAN_STROBE": "STB", "USB_DP": "D+", "USB_DM": "D-",
            "USB_FS_DP": "FS+", "USB_FS_DM": "FS-", "UART_RX": "RX", "UART_TX": "TX",
            "BRAIN_USB_DP": "B+", "BRAIN_USB_DM": "B-", "LED_5V": "L5V", "LED_DATA5V": "LD"}
SWD_LABEL = {"+3V3": "3V3", "SWDIO": "DIO", "SWCLK": "CLK", "NRST": "RST", "GND": "GND"}
GROUP_LABEL = {"PP1": "BOOT0", "PP2": "RESET", "J400": "BRAIN", "J2": "SWD"}
J2_LEGEND = "1:3V3 DIO\nCLK RST GND"      # J2's pin names as one line, where the board has no room to name each pin beside it
PIN_ALIGN = 0.2          # mm a pin name (or its leader's end) may sit off its pad along the row
FAN_PITCH = 1.75         # mm between J2's pin names
LEADER_SLOPE = 1.0       # a leader runs at most this far along the row per mm toward it (45 degrees): flatter ones merge into one line
LEADER_END = 1.55        # mm from J2's pad centres to the end of a leader (outside the header's outline)


PIN1 = ["U300", "U301", "U303", "U304", "U400", "U401", "U402", "U500", "U501", "J2", "U700", "U800", "J700", "J800", "J400"] + ["U%d" % n for n in range(201, 211)]
# the 76 LEDs carry their pin-1 dot in the footprint (generate.py led_footprint); sensors (SOT-23) only fit one way
NORTH_W, NORTH_H, NORTH_DY = 3.0, 0.6, 7.9   # top-silk bar at every key, this far NORTH of the switch centre: the side the LED window goes
CATHODE = ["D300"]       # pad 1 = cathode: a bar and "K"
DOT, DOT_TIGHT = 1.0, 0.9   # mm diameter of a pin-1 dot (never under the body: still visible with the part soldered on)
BAR = (0.5, 1.6)         # mm cathode bar: along the diode, across it


def mm(x):
    return int(round(x * M))


class Grid:
    def __init__(self):
        self.g = collections.defaultdict(list)

    def add(self, r):
        for cx in range(int(r[0] // CELL), int(r[2] // CELL) + 1):
            for cy in range(int(r[1] // CELL), int(r[3] // CELL) + 1):
                self.g[(cx, cy)].append(r)

    def copy(self):
        g = Grid()
        g.g.update((k, list(v)) for k, v in self.g.items())
        return g

    def hit(self, r):
        for cx in range(int(r[0] // CELL), int(r[2] // CELL) + 1):
            for cy in range(int(r[1] // CELL), int(r[3] // CELL) + 1):
                for o in self.g.get((cx, cy), ()):
                    if o[0] < r[2] and r[0] < o[2] and o[1] < r[3] and r[1] < o[3]:
                        return True
        return False


def strips(poly, h=0.2):
    """boxes covering the polygon (mm points), one per horizontal strip of height h: its x extent inside the strip"""
    y, top = min(p[1] for p in poly), max(p[1] for p in poly)
    while y < top - 1e-9:
        y1 = min(y + h, top)
        xs = [p[0] for p in poly if y <= p[1] <= y1]
        for (ax, ay), (bx, by) in zip(poly, poly[1:] + poly[:1]):
            for v in (y + 1e-6, y1 - 1e-6):
                if (ay - v) * (by - v) < 0:
                    xs.append(ax + (bx - ax) * (v - ay) / (by - ay))
        if xs:
            yield (min(xs), y, max(xs), y1)
        y = y1


def rect(bb, m=0.0):
    return (bb.GetLeft() / M - m, bb.GetTop() / M - m, bb.GetRight() / M + m, bb.GetBottom() / M + m)


def silk_spec():
    spec = check_spec.load_spec()
    s = spec.get("silkscreen") or {}
    return {"min_h": s.get("fab_min_text_height", 1.0), "min_t": s.get("fab_min_stroke", 0.15), "h": s.get("text_height", 1.0),
            "t": s.get("stroke", 0.16), "pad": s.get("to_pad", 0.2), "hole": s.get("to_hole", 0.2), "edge": s.get("to_edge", 0.5),
            "board_label_at": s.get("board_label_at"), "ref_at": s.get("ref_at", {}), "ref_radius": s.get("ref_radius", 4.0), "key_radius": s.get("key_radius", 7.0), "gap": s.get("text_gap", 0.1)}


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
            cut = self.window(f)
            if cut:
                g.add(cut)
        return g                                     # vias are tented (covered by mask): silk may run over them

    def window(self, f):
        """(x0, y0, x1, y1) of the cut-out a footprint routes into the board (the LED windows)"""
        r = [rect(d.GetBoundingBox()) for d in f.GraphicalItems() if d.GetLayer() == pcbnew.Edge_Cuts]
        if not r:
            return None
        return (min(q[0] for q in r), min(q[1] for q in r), max(q[2] for q in r), max(q[3] for q in r))

    def line_art(self):
        """problems of the footprints' own silk lines: on a pad, a hole or a cut-out (of any part)"""
        shapes, bad = [], []
        for f in self.b.GetFootprints():
            for p in f.Pads():
                if p.GetAttribute() == pcbnew.PAD_ATTRIB_NPTH:
                    shapes.append((f.GetReference(), rect(p.GetBoundingBox()), p.GetEffectiveHoleShape()))
                elif p.IsOnLayer(pcbnew.B_Cu):
                    shapes.append((f.GetReference(), rect(p.GetBoundingBox()), p.GetEffectiveShape(pcbnew.B_Cu)))
        near = collections.defaultdict(list)
        for ref, r, sh in shapes:
            for cx in range(int(r[0] // CELL), int(r[2] // CELL) + 1):
                for cy in range(int(r[1] // CELL), int(r[3] // CELL) + 1):
                    near[(cx, cy)].append((ref, sh))
        windows = Grid()
        for f in self.b.GetFootprints():
            cut = self.window(f)
            if cut:
                windows.add(cut)
        for f in self.b.GetFootprints():
            for g in f.GraphicalItems():
                if g.GetLayer() != self.BS or g.GetClass() != "PCB_SHAPE":
                    continue
                r, sh = rect(g.GetBoundingBox()), g.GetEffectiveShape()
                cand = {id(o): (ref, o) for cx in range(int(r[0] // CELL), int(r[2] // CELL) + 1)
                        for cy in range(int(r[1] // CELL), int(r[3] // CELL) + 1) for ref, o in near.get((cx, cy), ())}
                hit = sorted({ref for ref, o in cand.values() if sh.Collide(o, 0)})
                if hit:
                    bad.append("%s: silk line on a pad or hole of %s" % (f.GetReference(), " ".join(hit)))
                if g.GetShape() == pcbnew.SHAPE_T_SEGMENT and windows.hit(rect(g.GetBoundingBox())) and not self.window(f):
                    bad.append("%s: silk line over a cut-out" % f.GetReference())
        return bad

    def inside(self, bb):
        pts = [(bb.GetLeft(), bb.GetTop()), (bb.GetRight(), bb.GetTop()), (bb.GetLeft(), bb.GetBottom()), (bb.GetRight(), bb.GetBottom())]
        return all(self.inner.Contains(V(x, y)) for x, y in pts)

    @staticmethod
    def core(t, m=0.0):
        """the box of the glyphs of a key name: the text box less its line padding (0.25 mm above and below), so a name can sit
        close beside a hole (the hole's own box already keeps 0.2 mm off the glyphs)"""
        r = rect(t.GetBoundingBox(), m)
        return (r[0], r[1] + 0.25, r[2], r[3] - 0.25)

    def style(self, t, h=None):
        h = self.s["h"] if h is None else h
        t.SetTextSize(V(mm(h), mm(h)))
        t.SetTextThickness(mm(self.s["t"]))

    def place(self, t, ax, ay, radius, grid, angles=(0, 90), step=0.25, under=None, accept=None):
        """put text t on the free spot nearest to (ax, ay) mm within radius; True if one was found (and the spot is then taken).
        The text box is measured once per angle and moved arithmetically (so a fine step stays quick); the spot found is
        then measured for real.  `under`: a second grid to stay off (part bodies); `accept(box)`: a further test."""
        steps = int(radius / step)
        cands = [(i * step, j * step) for i in range(-steps, steps + 1) for j in range(-steps, steps + 1)
                 if (i * step) ** 2 + (j * step) ** 2 <= radius * radius]
        cands.sort(key=lambda d: d[0] * d[0] + d[1] * d[1])
        for ang in angles:
            t.SetTextAngleDegrees(ang)
            t.SetPosition(V(mm(ax), mm(ay)))
            base = rect(t.GetBoundingBox(), self.s["gap"])
            for dx, dy in cands:
                box = (base[0] + dx, base[1] + dy, base[2] + dx, base[3] + dy)
                if grid.hit(box) or (under and under.hit(box)) or (accept and not accept(box)):
                    continue
                t.SetPosition(V(mm(ax + dx), mm(ay + dy)))
                bb = t.GetBoundingBox()
                r = rect(bb, self.s["gap"])
                if grid.hit(r) or not self.inside(bb):
                    continue
                grid.add(r)
                return True
        return False

    # ---- names of bare pads --------------------------------------------------------------------------------------
    def pad_names(self):
        """[(ref, pad number, x, y, pin name or None, group name or None)] for every pad that is named on the silk"""
        out = []
        for f in self.b.GetFootprints():
            ref = f.GetReference()
            if not (ref in GROUP_LABEL or ref.startswith("TP")):
                continue
            for p in f.Pads():
                pin = None
                if ref == "J2":
                    pin = SWD_LABEL[p.GetNetname()]
                elif ref.startswith("TP"):
                    pin = TP_LABEL.get(p.GetNetname(), p.GetNetname())
                out.append((ref, p.GetNumber(), p.GetPosition().x / M, p.GetPosition().y / M, pin, GROUP_LABEL.get(ref)))
        return out

    @staticmethod
    def points_at(pads, x, y):
        """the named pad a label centred at (x, y) reads as belonging to: the nearest one"""
        return min(pads, key=lambda q: math.hypot(q[2] - x, q[3] - y))

    @staticmethod
    def row_axis(pads, ref):
        r = [q for q in pads if q[0] == ref]
        return 0 if max(q[2] for q in r) - min(q[2] for q in r) >= max(q[3] for q in r) - min(q[3] for q in r) else 1

    def leaders(self):
        """leader lines on the bottom silk (board drawings; footprint outlines are not meant)"""
        return [d for d in self.b.GetDrawings() if d.GetClass() == "PCB_SHAPE" and d.GetLayer() == self.BS
                and d.GetShape() == pcbnew.SHAPE_T_SEGMENT]

    def marks(self):
        """pin-1 dots (filled circles) and cathode bars (filled rectangles) on the bottom silk"""
        return [d for d in self.b.GetDrawings() if d.GetClass() == "PCB_SHAPE" and d.GetLayer() == self.BS
                and d.GetShape() in (pcbnew.SHAPE_T_CIRCLE, pcbnew.SHAPE_T_RECT)]

    def courtyards(self, own=None):
        """every part's courtyard; for `own` its body (the Fab outline) instead: where a mark of that part would be hidden.
        A courtyard is taken in its real shape (thin strips), so a tilted part or an empty corner does not claim its whole
        bounding box.  An LED's courtyard covers its routed window; what hides silk there is only its body and pads (pads are
        checked on their own), so its body outline stands for it."""
        g = Grid()
        for f in self.b.GetFootprints():
            body = [d for d in f.GraphicalItems() if d.GetLayer() == pcbnew.B_Fab and d.GetClass() == "PCB_SHAPE"]
            if own is not None and f.GetReference() == own and body:
                r = [rect(d.GetBoundingBox()) for d in body]
                g.add((min(q[0] for q in r), min(q[1] for q in r), max(q[2] for q in r), max(q[3] for q in r)))
                continue
            if f.GetReference().startswith("LED") and body:
                corners = body[0].GetRectCorners()
                for strip in strips([(p.x / M, p.y / M) for p in corners]):
                    g.add(strip)
                continue
            c = f.GetCourtyard(pcbnew.B_CrtYd)
            for i in range(c.OutlineCount()):
                o = c.COutline(i)
                for strip in strips([(o.CPoint(k).x / M, o.CPoint(k).y / M) for k in range(o.PointCount())]):
                    g.add(strip)
        return g

    def bodies(self):
        """[(ref, box)] of what each soldered part covers: its Fab outline, else its courtyard (switch bodies are on top)"""
        out = []
        for f in self.b.GetFootprints():
            name = str(f.GetFPID().GetLibItemName())
            if name.startswith(("SW_PLACEHOLDER", "Standoff", "TestPoint", "PadPair")) or f.GetReference().startswith("H"):
                continue
            body = [rect(d.GetBoundingBox()) for d in f.GraphicalItems() if d.GetLayer() == pcbnew.B_Fab and d.GetClass() == "PCB_SHAPE"]
            if not body:
                c = f.GetCourtyard(pcbnew.B_CrtYd)
                body = [rect(c.BBox(), -0.2)] if c.OutlineCount() else [rect(p.GetBoundingBox()) for p in f.Pads()]
            if body:
                out.append((f.GetReference(), (min(q[0] for q in body), min(q[1] for q in body),
                                               max(q[2] for q in body), max(q[3] for q in body))))
        return out

    def label_grid(self, grid):
        """`grid` plus every part's courtyard: the board label must stay readable with all parts soldered"""
        g, parts = grid.copy(), self.courtyards()
        for k, v in parts.g.items():
            g.g[k].extend(v)
        for f in self.b.GetFootprints():             # the body outline too: a switch body can reach beyond its courtyard (SW700)
            for d in f.GraphicalItems():
                if d.GetLayer() == self.b.GetLayerID("B.Fab") and d.GetClass() == "PCB_SHAPE":
                    g.add(rect(d.GetBoundingBox(), 0.1))
        return g

    def all_pads(self):
        return [(f.GetReference(), p.GetNumber(), p.GetPosition().x / M, p.GetPosition().y / M)
                for f in self.b.GetFootprints() for p in f.Pads() if p.GetNumber() and p.IsOnLayer(pcbnew.B_Cu)]

    @staticmethod
    def oriented(pads):
        """the pads a pin-1 mark could be read as belonging to: not those of resistors, capacitors, fuses, beads and test pads,
        which have no first pin"""
        return [q for q in pads if not re.match(r"(C|R|TP|FB|F)\d", q[0])]

    def mark_spot(self, ref, size, taken, pads):
        """centre nearest to ref's pad 1, within 5 mm, for a mark of size(x, y): off pads and other silk, nearest to pad 1, and outside
        every courtyard; where its own courtyard leaves no room (LQFP, QFN corners), at least outside its own body"""
        one = next(q for q in pads if q[0] == ref and q[1] == "1")
        near = [q for q in self.oriented(pads) if math.hypot(q[2] - one[2], q[3] - one[3]) < 12]
        cand = sorted((math.hypot(i, j), one[2] + i * 0.1, one[3] + j * 0.1) for i in range(-50, 51) for j in range(-50, 51))
        free = self.fixed()
        for court in (self.courtyards(), self.courtyards(own=ref)):
            for _, x, y in cand:
                r = (x - size[0] / 2, y - size[1] / 2, x + size[0] / 2, y + size[1] / 2)
                if court.hit(r) or free.hit(r) or taken.hit(r) or not self.inner.Contains(V(mm(x), mm(y))):
                    continue
                mine = math.hypot(x - one[2], y - one[3])
                if all(q is one or math.hypot(x - q[2], y - q[3]) > mine + 0.04 for q in near):
                    taken.add(r)
                    return x, y
        return None

    def place_marks(self, grid, taken, report):
        """taken: boxes of the silk already laid out (not pads); each mark goes into it and into grid"""
        b = self.b
        pads = self.all_pads()
        t_ = self.s["t"]
        for ref in PIN1 + CATHODE:
            f = b.FindFootprintByReference(ref)
            if f is None:
                continue
            sh = pcbnew.PCB_SHAPE(b)
            sh.SetLayer(self.BS)
            sh.SetFilled(True)
            if ref in CATHODE:
                other = next(q for q in pads if q[0] == ref and q[1] == "2")
                one = next(q for q in pads if q[0] == ref and q[1] == "1")
                size = BAR if abs(other[2] - one[2]) >= abs(other[3] - one[3]) else BAR[::-1]
            else:
                size = (DOT, DOT)
            at = self.mark_spot(ref, size, taken, pads)
            dia = DOT
            if at is None and ref not in CATHODE:
                dia, size = DOT_TIGHT, (DOT_TIGHT, DOT_TIGHT)
                at = self.mark_spot(ref, size, taken, pads)
            if at is None:
                report["hidden"].append("pin-1 mark " + ref)
                continue
            x, y = at
            grid.add((x - size[0] / 2, y - size[1] / 2, x + size[0] / 2, y + size[1] / 2))
            if ref in CATHODE:
                sh.SetShape(pcbnew.SHAPE_T_RECT)
                sh.SetStart(V(mm(x - (size[0] - t_) / 2), mm(y - (size[1] - t_) / 2)))
                sh.SetEnd(V(mm(x + (size[0] - t_) / 2), mm(y + (size[1] - t_) / 2)))
            else:
                sh.SetShape(pcbnew.SHAPE_T_CIRCLE)
                sh.SetCenter(V(mm(x), mm(y)))
                sh.SetEnd(V(mm(x + (dia - t_) / 2), mm(y)))
            sh.SetWidth(mm(t_))
            b.Add(sh)
            report["marks"] += 1
            if ref in CATHODE:
                k = pcbnew.PCB_TEXT(b)
                k.SetText("K")
                k.SetLayer(self.BS)
                k.SetMirrored(True)
                self.style(k)
                court, free = self.courtyards(own=ref), self.fixed()
                cand = sorted((math.hypot(i, j), x + i * 0.1, y + j * 0.1) for i in range(-60, 61) for j in range(-60, 61))
                for _, u, v in cand:
                    k.SetPosition(V(mm(u), mm(v)))
                    bb = k.GetBoundingBox()
                    r = rect(bb)
                    q = self.points_at(pads, u, v)
                    if not (court.hit(r) or free.hit(r) or taken.hit(r)) and self.inside(bb) and (q[0], q[1]) == (ref, "1"):
                        grid.add(r)
                        taken.add(r)
                        b.Add(k)
                        break
                else:
                    report["hidden"].append("K of " + ref)

    def check_marks(self, texts):
        b, bad = self.b, []
        pads = self.all_pads()
        have = collections.Counter()
        for d in self.marks():
            bb = d.GetBoundingBox()
            r = rect(bb, -0.02)
            x, y = (r[0] + r[2]) / 2, (r[1] + r[3]) / 2
            # (a cathode bar still has to be nearest its diode among all pads)
            q = self.points_at(pads if d.GetShape() == pcbnew.SHAPE_T_RECT else self.oriented(pads), x, y)
            name = "pin-1 mark at (%.2f, %.2f)" % (x, y)
            have[(q[0], q[1], d.GetShape() == pcbnew.SHAPE_T_RECT)] += 1
            if not d.IsSolidFill() or min(bb.GetWidth(), bb.GetHeight()) / M < (BAR[0] if d.GetShape() == pcbnew.SHAPE_T_RECT else 0.8) - 0.01:
                bad.append(name + ": not a filled mark of the minimum size")
            if self.fixed().hit(r):
                bad.append(name + ": over a pad, hole or part outline")
            if self.courtyards(own=q[0]).hit(r):
                bad.append(name + ": under its part's body or inside another part's courtyard (hidden once the part is on)")
            for t in texts:
                tb = t.GetBoundingBox()
                o = rect(tb, -0.02)
                if o[0] < r[2] and r[0] < o[2] and o[1] < r[3] and r[1] < o[3]:
                    bad.append("%s: under the label '%s'" % (name, t.GetText()))
        for ref in PIN1 + CATHODE:
            if b.FindFootprintByReference(ref) is not None and have[(ref, "1", ref in CATHODE)] != 1:
                bad.append("%s: %s whose nearest pad is %s.1" % (ref, "no single cathode bar" if ref in CATHODE else "no single pin-1 dot", ref))
            if ref in CATHODE and b.FindFootprintByReference(ref) is not None and not any(
                    t.GetText() == "K" and self.points_at(pads, t.GetPosition().x / M, t.GetPosition().y / M)[:2] == (ref, "1") for t in texts):
                bad.append("%s: no 'K' beside its cathode" % ref)
        return bad

    def north_marks(self):
        return [d for d in self.b.GetDrawings() if d.GetClass() == "PCB_SHAPE" and d.GetLayer() == self.FS
                and d.GetShape() == pcbnew.SHAPE_T_SEGMENT and abs(d.GetWidth() / M - NORTH_H) < 0.01]

    def key_frames(self):
        """(key id, switch centre, unit vector north in the key's own tilted frame)"""
        for f in self.b.GetFootprints():
            if str(f.GetFPID().GetLibItemName()) != "SW_PLACEHOLDER_GateronLP_Magnetic":
                continue
            c = f.GetPosition()
            p1, p2 = [p.GetPosition() for p in f.Pads()][:2]            # the two pegs: the key's x axis
            dx, dy = p2.x - p1.x, p2.y - p1.y
            n = math.hypot(dx, dy)
            ux, uy = dx / n, dy / n
            if ux < 0:
                ux, uy = -ux, -uy
            yield f.GetValue().replace("PLACEHOLDER_", ""), (c.x / M, c.y / M), (uy, -ux)

    def place_north_marks(self):
        for d in self.north_marks():
            self.b.Remove(d)
        n_ = 0
        holes = [p for f in self.b.GetFootprints() for p in f.Pads() if p.HasHole()]
        for key, (cx, cy), (nx, ny) in self.key_frames():
            s = pcbnew.PCB_SHAPE(self.b)
            s.SetShape(pcbnew.SHAPE_T_SEGMENT)
            s.SetLayer(self.FS)
            s.SetWidth(mm(NORTH_H))
            for off in (0.0, -0.1, -0.2, 0.1, 0.2):              # a hair along the key's axis where a standoff hole is in the way
                x, y = cx + nx * (NORTH_DY + off), cy + ny * (NORTH_DY + off)
                ax, ay = -ny * (NORTH_W - NORTH_H) / 2, nx * (NORTH_W - NORTH_H) / 2
                s.SetStart(V(mm(x - ax), mm(y - ay)))
                s.SetEnd(V(mm(x + ax), mm(y + ay)))
                if not any(h.GetEffectiveHoleShape().Collide(s.GetEffectiveShape(), mm(0.15)) for h in holes):
                    break
            self.b.Add(s)
            n_ += 1
        return n_

    def check_north_marks(self):
        bad, marks = [], self.north_marks()
        holes = [p for f in self.b.GetFootprints() for p in f.Pads() if p.HasHole()]
        for key, (cx, cy), (nx, ny) in self.key_frames():
            want = (cx + nx * NORTH_DY, cy + ny * NORTH_DY)
            mine = [d for d in marks if math.hypot((d.GetStart().x + d.GetEnd().x) / 2 / M - want[0], (d.GetStart().y + d.GetEnd().y) / 2 / M - want[1]) < 0.3]
            if len(mine) != 1:
                bad.append("key %s: %d north marks on the top silk (want 1)" % (key, len(mine)))
            elif any(h.GetEffectiveHoleShape().Collide(mine[0].GetEffectiveShape(), mm(0.15)) for h in holes):
                bad.append("key %s: north mark over a hole" % key)
        return bad

    def check_led_marks(self):
        """each LED: SMD footprint with paste and mask on its pads, and one silk dot nearer pad 1 than any other pad"""
        bad = []
        all_ = [p for f in self.b.GetFootprints() for p in f.Pads()]
        for f in self.b.GetFootprints():
            ref = f.GetReference()
            if not ref.startswith("LED"):
                continue
            if not f.GetAttributes() & pcbnew.FP_SMD:
                bad.append(ref + ": footprint not marked SMD")
            pads = {p.GetNumber(): p for p in f.Pads()}
            if len(pads) != 4 or not all(p.IsOnLayer(pcbnew.B_Paste) and p.IsOnLayer(pcbnew.B_Mask) for p in pads.values()):
                bad.append(ref + ": a pad without paste or mask")
            dots = [g for g in f.GraphicalItems() if g.GetLayer() == self.BS and g.GetClass() == "PCB_SHAPE" and g.GetShape() == pcbnew.SHAPE_T_CIRCLE]
            if len(dots) != 1:
                bad.append(ref + ": %d pin-1 dots" % len(dots))
                continue
            c = dots[0].GetCenter()
            near = min(pads, key=lambda k: math.hypot(pads[k].GetPosition().x - c.x, pads[k].GetPosition().y - c.y))
            if near != "1":
                bad.append(ref + ": its dot is nearest pad " + near)
            reach = int((dots[0].GetRadius() + dots[0].GetWidth() / 2) + mm(0.15) - mm(0.002))     # true shapes: tilted pads
            if any(p.GetEffectiveShape(pcbnew.B_Cu).Collide(c, reach) for p in all_ if p.IsOnLayer(pcbnew.B_Cu)):
                bad.append(ref + ": pin-1 dot over a pad or hole")
        return bad

    def leaders_and_marks(self):
        return self.leaders() + self.marks()

    @staticmethod
    def along(a, c, half):
        """small boxes covering the segment a - c (mm)"""
        n = max(1, int(math.hypot(c[0] - a[0], c[1] - a[1]) / 0.1))
        for i in range(n + 1):
            x, y = a[0] + (c[0] - a[0]) * i / n, a[1] + (c[1] - a[1]) * i / n
            yield (x - half, y - half, x + half, y + half)

    def fan_out(self, row, grid):
        """J2: 1.0 mm names cannot stand side by side at 1.27 mm pitch, so they stand FAN_PITCH apart on one side of the row, each
        with a leader that ends square to its own pad.  The row may run along x or along y: it is laid out in (u along the row,
        v across it) and mapped back.  Returns [(pad, (text x, text y, leader from, leader to))] or None."""
        across = abs(row[-1][2] - row[0][2]) < abs(row[-1][3] - row[0][3])          # a vertical header
        row = sorted(row, key=lambda q: q[3] if across else q[2])
        xy = (lambda u, v: (v, u)) if across else (lambda u, v: (u, v))
        probe = pcbnew.PCB_TEXT(self.b)
        probe.SetLayer(self.BS)
        probe.SetMirrored(True)
        self.style(probe)
        probe.SetTextAngleDegrees(0 if across else 90)
        sizes = []                                                                  # (along the row, across it)
        for q in row:
            probe.SetText(q[4])
            probe.SetPosition(V(0, 0))
            bb = probe.GetBoundingBox()
            sizes.append(xy(bb.GetWidth() / M, bb.GetHeight() / M))
        uv = [xy(q[2], q[3]) for q in row]
        mid, half, gap = (uv[0][0] + uv[-1][0]) / 2, self.s["t"] / 2, self.s["gap"]
        shifts = sorted((0.1 * i for i in range(-60, 61)), key=abs)
        for dist in (0.1 * i for i in range(28, 80)):
            for shift in shifts:
                for side in (-1, 1):
                    out, boxes, lines = [], [], []
                    for i, (q, (u0, v0), (w, h)) in enumerate(zip(row, uv, sizes)):
                        u, v = mid + shift + (i - (len(row) - 1) / 2) * FAN_PITCH, v0 + side * dist
                        (x, y), (dx, dy) = xy(u, v), xy(w / 2 + gap, h / 2 + gap)
                        r = (x - dx, y - dy, x + dx, y + dy)
                        a, c = (u, v - side * (h / 2 + 0.05)), (u0, v0 + side * LEADER_END)
                        a_, c_ = xy(*a), xy(*c)
                        segs = list(self.along(a_, c_, half))
                        if abs(a[0] - c[0]) > (a[1] - c[1]) * side * LEADER_SLOPE or grid.hit(r) or any(grid.hit(k) for k in segs) or not all(
                                self.inner.Contains(V(mm(p), mm(t))) for p, t in ((r[0], r[1]), (r[2], r[3]), (r[0], r[3]), (r[2], r[1]))):
                            break
                        boxes.append(r)
                        lines += segs
                        out.append((q, (x, y, a_, c_)))
                    else:
                        for r in boxes + lines:
                            grid.add(r)
                        return out
        return None

    def anchor(self, text):
        """where a label points: the far end of the leader that starts at it, else its own centre"""
        bb = text.GetBoundingBox()
        r = rect(bb, 0.1)
        for d in self.leaders():
            ends = [(p.x / M, p.y / M) for p in (d.GetStart(), d.GetEnd())]
            for i in (0, 1):
                if r[0] <= ends[i][0] <= r[2] and r[1] <= ends[i][1] <= r[3]:
                    return ends[1 - i]
        return text.GetPosition().x / M, text.GetPosition().y / M

    def place_pad_names(self, grid, report):
        """re-make every pad name so that its nearest named pad is its own; J2's pin names sit square to their pad,
        alternating sides of the row (1.0 mm text does not fit side by side at 1.27 mm pitch)"""
        b = self.b
        pads = self.pad_names()
        vocab = {q[4] for q in pads} | {q[5] for q in pads} | {J2_LEGEND}
        drop = []                                # removed last: pcbnew's python objects go bad after a Remove
        old, spare = collections.defaultdict(list), collections.defaultdict(list)
        for d in list(b.GetDrawings()):          # the old text objects are reused (same ids), the left-overs removed at the end
            if d.GetClass() == "PCB_TEXT" and d.GetLayer() == self.BS and d.GetText() in vocab:
                old[d.GetText()].append((d.GetPosition().x / M, d.GetPosition().y / M, d.GetTextAngleDegrees() % 180))
                spare[d.GetText()].append(d)

        def new(text):
            if spare[text]:
                t, fresh = spare[text].pop(), False
            else:
                t, fresh = pcbnew.PCB_TEXT(b), True
                t.SetText(text)
                t.SetLayer(self.BS)
                t.SetMirrored(True)
            self.style(t)
            if fresh:
                b.Add(t)
            return t

        def put(t, x, y, ang):
            t.SetTextAngleDegrees(ang)
            t.SetPosition(V(mm(x), mm(y)))
            bb = t.GetBoundingBox()
            r = rect(bb, self.s["gap"])
            if grid.hit(r) or not self.inside(bb):
                return False
            grid.add(r)
            report["labels"] += 1
            return True

        # J2 pin names first: they have the least freedom
        drop += self.leaders_and_marks() + [d for d in b.GetDrawings() if d.GetClass() == "PCB_TEXT" and d.GetLayer() == self.BS and d.GetText() == "K"]
        fan = self.fan_out(sorted((q for q in pads if q[0] == "J2"), key=lambda q: q[2]), grid)
        if fan is not None:
            for q, (x, y, a, c) in fan:
                t = new(q[4])
                t.SetTextAngleDegrees(0 if abs(a[1] - c[1]) < abs(a[0] - c[0]) else 90)
                t.SetPosition(V(mm(x), mm(y)))
                report["labels"] += 1
                line = pcbnew.PCB_SHAPE(b)
                line.SetShape(pcbnew.SHAPE_T_SEGMENT)
                line.SetLayer(self.BS)
                line.SetStart(V(mm(a[0]), mm(a[1])))
                line.SetEnd(V(mm(c[0]), mm(c[1])))
                line.SetWidth(mm(self.s["t"]))
                b.Add(line)
        taken = Grid()
        for d in self.b.GetDrawings():          # the J2 names and leaders just laid out
            if d.GetClass() == "PCB_TEXT" and d.GetLayer() == self.BS and fan and d.GetText() in [q[4] for q, _ in fan] and any(
                    abs(d.GetPosition().x / M - at[0]) < 0.01 for _, at in fan):
                bb = d.GetBoundingBox()
                taken.add(rect(bb, self.s["gap"]))
        for _, at in fan or []:
            for r in self.along(at[2], at[3], self.s["t"] / 2):
                taken.add(r)
        self.place_marks(grid, taken, report)
        # then one name per test pad and per pad pair / row: keep a good old spot, else the nearest free one
        wanted = [(q[0], q[4], [q]) for q in pads if q[0].startswith("TP")]
        wanted += [(ref, name, [q for q in pads if q[0] == ref]) for ref, name in GROUP_LABEL.items() if any(q[0] == ref for q in pads)]
        for ref, name, own in sorted(wanted):
            t = new(name)
            keep = [(x, y, a) for x, y, a in old[name] if self.points_at(pads, x, y)[0] == ref]
            if any(put(t, x, y, a) for x, y, a in keep):
                continue
            cand = []
            for q in own:
                for i in range(-16, 17):
                    for j in range(-16, 17):
                        x, y = q[2] + 0.25 * i, q[3] + 0.25 * j
                        if self.points_at(pads, x, y)[0] == ref:
                            cand.append((math.hypot(x - q[2], y - q[3]), x, y))
            cand.sort()
            if not any(put(t, x, y, a) for _, x, y in cand for a in (0, 90)):
                report["hidden"].append("label %s %s" % (ref, name))
                drop.append(t)
        j2 = [q for q in pads if q[0] == "J2"]
        if fan is None and j2:                        # no room to name each pin: one line beside the header, after the marks
            t = new(J2_LEGEND)
            if self.place(t, sum(q[2] for q in j2) / len(j2), sum(q[3] for q in j2) / len(j2), 13.5, grid, angles=(0, 90)):
                report["labels"] += 1
            else:
                drop.append(t)
                report["hidden"].append("label J2 legend")
        return vocab, drop + [d for ds in spare.values() for d in ds]

    def check_pad_names(self, texts):
        pads = self.pad_names()
        vocab = {q[4] for q in pads} | {q[5] for q in pads}
        bad, have = [], set()
        for d in texts:
            name = d.GetText()
            if name == J2_LEGEND:
                x, y = self.anchor(d)
                if min(math.hypot(x - q[2], y - q[3]) for q in pads if q[0] == "J2") > 14.0:
                    bad.append("'%s': too far from J2" % name)
                have.update((q[0], q[1]) for q in pads if q[0] == "J2")
                want = [q[4] for q in sorted((q for q in pads if q[0] == "J2"), key=lambda q: int(q[1]))]
                if name.split(":", 1)[1].split() != want:                  # the one line is only right if it lists the pins in order
                    bad.append("%r: J2 pins 1.. carry %s" % (name, " ".join(want)))
                continue
            if name not in vocab:
                continue
            x, y = self.anchor(d)
            q = self.points_at(pads, x, y)
            if name == q[5]:
                have.add((q[0], None))
            elif name == q[4]:
                if q[0] == "J2" and abs((x, y)[self.row_axis(pads, "J2")] - (q[2], q[3])[self.row_axis(pads, "J2")]) > PIN_ALIGN:
                    bad.append("'%s': not square to J2 pad %s (more than %.1f mm off along the row)" % (name, q[1], PIN_ALIGN))
                have.add((q[0], q[1]))
            else:
                bad.append("'%s': nearest named pad is %s.%s, which is not what it names" % (name, q[0], q[1]))
        for q in pads:
            if q[4] and (q[0], q[1]) not in have:
                bad.append("pad %s.%s has no '%s' label nearest to it" % (q[0], q[1], q[4]))
        for ref in GROUP_LABEL:
            if any(q[0] == ref for q in pads) and (ref, None) not in have:
                bad.append("%s has no '%s' label nearest to it" % (ref, GROUP_LABEL[ref]))
        return bad

    # ---- the layout ----------------------------------------------------------------------------------------------
    def layout(self):
        b, s = self.b, self.s
        grid = self.fixed()
        report = {"hidden": [], "keys": 0, "moved": 0, "labels": 0, "marks": 0}
        # top silk is under the plate and the switches: nothing is printed there
        for f in b.GetFootprints():
            if f.Reference().GetLayer() == self.FS:
                f.Reference().SetVisible(False)
            f.Value().SetVisible(False)
        # key labels are re-made every time
        old = [d for d in b.GetDrawings() if d.GetClass() == "PCB_TEXT" and d.GetLayer() == self.BS and KEY_ID.match(d.GetText())]
        for d in old:
            b.Remove(d)
        vocab, drop = self.place_pad_names(grid, report)
        # the other board labels (board name): keep where they are if the spot is free, else move close by
        labels = [d for d in b.GetDrawings() if d.GetClass() == "PCB_TEXT" and d.GetLayer() == self.BS and d.GetText() not in vocab and d.GetText() != "K"]
        for d in sorted(labels, key=lambda d: -len(d.GetText())):
            self.style(d, s["h"] if len(d.GetText()) < 12 else 1.2)
            p = d.GetPosition()
            angles = (d.GetTextAngleDegrees() % 180, 90 if d.GetTextAngleDegrees() % 180 == 0 else 0)
            # the board label has no place it must be: search the whole neighbourhood before giving it up
            if d.GetText().startswith("lykboard rev"):       # never under a part
                at = s["board_label_at"] or (p.x / M, p.y / M)
                ok = self.place(d, at[0], at[1], 80.0, self.label_grid(grid), (0,))
                if ok:
                    grid.add(rect(d.GetBoundingBox(), s["gap"]))
            else:
                ok = self.place(d, p.x / M, p.y / M, 3.5, grid, angles)
            if not ok:
                report["hidden"].append("label " + d.GetText())
                b.Remove(d)
            else:
                report["labels"] += 1
        # reference designators: bigger parts first, then the crowded passives
        refs, before_pos = [], {}
        for f in b.GetFootprints():
            before_pos[f.GetReference()] = (f.Reference().GetPosition().x, f.Reference().GetPosition().y)
            r = f.Reference()
            if r.GetLayer() == self.BS and (r.IsVisible() or f.GetFPID().GetLibItemName() not in ("SW_PLACEHOLDER_GateronLP_Magnetic", "TestPoint_Pad_D1.0mm", "Standoff_M2", "PadPair_P2.54mm")):
                refs.append(f)
        for f in refs:
            if cell_part(f.GetReference()):
                f.Reference().SetVisible(False)
        refs = [f for f in refs if not cell_part(f.GetReference())]
        refs.sort(key=lambda f: (-len(list(f.Pads())), f.GetReference()))
        for f in refs:
            self.style(f.Reference())
            f.Reference().SetVisible(True)
        # references fixed by hand (fab_spec.json silkscreen.ref_at: where the search finds only an ambiguous or no spot): taken first
        pinned = [f for f in refs if f.GetReference() in s["ref_at"]]
        for f in pinned:
            r = f.Reference()
            x, y, ang = s["ref_at"][f.GetReference()]
            r.SetTextAngleDegrees(ang)
            r.SetPosition(V(mm(x), mm(y)))
            grid.add(rect(r.GetBoundingBox(), s["gap"]))
            report["moved"] += 1
        refs = [f for f in refs if f.GetReference() not in s["ref_at"]]

        bodies = self.bodies()
        under = Grid()
        for _, box in bodies:
            under.add(box)
        own = dict(bodies)

        def gap(a, c):
            return math.hypot(max(a[0] - c[2], c[0] - a[2], 0), max(a[1] - c[3], c[1] - a[3], 0))

        def spot(f, g):
            r, c, ref = f.Reference(), f.GetPosition(), f.GetReference()
            far = 9.0 if not ref.startswith(("C", "R")) else s["ref_radius"] + 2.0   # chips and diodes are searched further than passives
            mine = own.get(ref)
            near = [b for n, b in bodies if n != ref and mine and gap(mine, b) < 14]

            def unambiguous(box):            # the label is at least as near to its own part as to any other
                return mine is None or all(gap(box, mine) <= gap(box, other) + 0.05 for other in near)

            def hugs(box):                   # within 1.2 mm of its own part: nobody can read it as another part's
                return mine is None or gap(box, mine) <= 1.2

            # best: outside every body and next to its own part; then closer rules give way one by one
            for kw in ({"under": under, "accept": unambiguous}, {"accept": unambiguous}, {"under": under, "accept": hugs},
                       {"accept": hugs}, {"under": under}, {}):
                for radius in ((s["ref_radius"], far, 8.0) if kw.get("accept") is unambiguous else (s["ref_radius"], far)):
                    if self.place(r, c.x / M, c.y / M, radius, g, step=REF_STEP, **kw):
                        return True
            return False

        # placing is greedy, so the order decides who finds room: try again with the ones left out going first, keep the best
        order, best = refs, None
        for _ in range(REF_ROUNDS):
            trial = grid.copy()
            left = [f for f in order if not spot(f, trial)]
            if best is None or len(left) < best[0]:
                best = (len(left), order)
            if not left:
                break
            names = {f.GetReference() for f in left}
            order = left + [f for f in order if f.GetReference() not in names]
        for f in best[1]:
            r = f.Reference()
            before = before_pos[f.GetReference()]
            if spot(f, grid):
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
            trial = grid.copy()
            if self.place(t, c.x / M, c.y / M, s["key_radius"], trial) or self.place(t, c.x / M, c.y / M, s["key_radius"] + 3.0, trial):
                # one rule for every cell: nudge the name towards the switch's centre peg (down and left as seen from the back
                # = +y and +x in sheet mm) by up to KEY_NUDGE, as far as the spot stays clear (left is mostly blocked by the square box of the
                # 5.2 mm centre hole, so most names move down only)
                p0 = t.GetPosition()
                for fx, fy in ((1.0, 1.0), (0.0, 1.0), (0.67, 0.67), (0.0, 0.67), (0.0, 0.5)):    # down and left, else down only
                    dx, dy = KEY_NUDGE * fx, KEY_NUDGE * fy
                    t.SetPosition(V(p0.x + mm(dx), p0.y + mm(dy)))
                    if not grid.hit(self.core(t, s["gap"])) and self.inside(t.GetBoundingBox()):
                        break
                else:
                    t.SetPosition(p0)
                grid.add(self.core(t, s["gap"]))
                b.Add(t)
                report["keys"] += 1
            else:
                report["hidden"].append("key " + key)
        for d in drop:
            b.Remove(d)
        report["north"] = self.place_north_marks()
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
        for d in b.GetDrawings():
            if d.GetClass() == "PCB_TEXT" and d.GetLayer() == self.BS:
                texts.append(("'%s'" % d.GetText(), d))
                if KEY_ID.match(d.GetText()):
                    keys[d.GetText()] += 1
        placed = Grid()
        courts = self.courtyards()
        for name, t in texts:
            if name.startswith("'lykboard rev") and courts.hit(rect(t.GetBoundingBox(), -0.02)):
                bad.append("%s: under a part (inside its courtyard), unreadable once it is soldered" % name)
            if t.GetTextHeight() / M < s["min_h"] - 1e-6:
                bad.append("%s: text %.2f mm high (fab minimum %.2f)" % (name, t.GetTextHeight() / M, s["min_h"]))
            if t.GetTextThickness() / M < s["min_t"] - 1e-6:
                bad.append("%s: stroke %.3f mm (fab minimum %.2f)" % (name, t.GetTextThickness() / M, s["min_t"]))
            bb = t.GetBoundingBox()
            if grid.hit(self.core(t, -0.02) if KEY_ID.match(t.GetText()) else rect(bb, -0.02)):
                bad.append("%s: over a pad, hole, cut-out or part outline" % name)
            if not self.inside(bb):
                bad.append("%s: too near the board edge" % name)
            if placed.hit(rect(bb, -0.02)):
                bad.append("%s: overlaps another label" % name)
            placed.add(rect(bb))
        if sum(name.startswith("'lykboard rev") for name, _ in texts) != 1:
            bad.append("the board label 'lykboard rev ...' is not on the silk exactly once")
        wanted = {f.GetValue().replace("PLACEHOLDER_", "") for f in b.GetFootprints()
                  if str(f.GetFPID().GetLibItemName()) == "SW_PLACEHOLDER_GateronLP_Magnetic"}
        for k in sorted(wanted):
            if keys[k] != 1:
                bad.append("key %s has %d labels (want 1)" % (k, keys[k]))
        for d in self.leaders():
            a, c = ((p.x / M, p.y / M) for p in (d.GetStart(), d.GetEnd()))
            if any(grid.hit(k) for k in self.along(a, c, d.GetWidth() / M / 2 - 0.02)):
                bad.append("leader line at (%.2f, %.2f): over a pad, hole or part outline" % a)
        bad += self.check_marks([t for _, t in texts])
        bad += self.line_art()
        bad += self.check_north_marks() + self.check_led_marks()
        bad += self.check_pad_names([d for d in b.GetDrawings() if d.GetClass() == "PCB_TEXT" and d.GetLayer() == self.BS])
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
