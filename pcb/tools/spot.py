#!/usr/bin/env python3
"""Draw the board with a few parts highlighted, for finding them while soldering or probing.

    pcb/tools/spot.py R333="lift one end" C304 C305 3V3A GND [--side back|front] [--out file.png] [--open]

Each argument is a reference (R333, U300.48 for a pad) or a debug-pad silkscreen label (3V3A, L5V, RESET), with an
optional ="note" shown under its label. The left panel is the whole board with a numbered box per zoom panel;
on the right, targets that sit close together (within about 12 mm) share a zoom panel, up to four panels. Inside a
panel every pad is drawn at its real shape and size; a part holding a target has all its pads numbered (pin 1
spelled out), a target pad is filled in its colour at exactly its size, a whole-part target gets its outline
coloured. Key switch footprints are drawn faint with their names for orientation. The back side is drawn
mirrored, as you see it when you turn the board over (the F723 and its parts are on the back).
"""
import argparse
import math
import os
import re
import subprocess
import textwrap
import sys
from pathlib import Path

import pcbnew

ROOT = Path(__file__).resolve().parent.parent
PCB = ROOT / "kicad" / "steno.kicad_pcb"
NM = 1e6
PALETTE = ["#e6194b", "#3cb44b", "#4363d8", "#f58231", "#911eb4", "#00a3a3", "#d6299e", "#9a6324", "#808000", "#000075"]


def mm(v):
    return v / NM


def box_of(item):
    b = item.GetBoundingBox()
    return [mm(b.GetLeft()), mm(b.GetTop()), mm(b.GetRight()), mm(b.GetBottom())]


def pads_box(fp):
    bs = [box_of(p) for p in fp.Pads()]
    if not bs:
        return box_of(fp)
    return [min(b[0] for b in bs), min(b[1] for b in bs), max(b[2] for b in bs), max(b[3] for b in bs)]


def silk_labels(board, side_layer):
    """(text, x, y) of every silkscreen text on that side (board-level texts: the debug-pad labels)."""
    out = []
    for d in board.GetDrawings():
        if isinstance(d, pcbnew.PCB_TEXT) and d.GetLayer() == side_layer:
            p = d.GetPosition()
            out.append((d.GetText(), mm(p.x), mm(p.y)))
    return out


def shape_paths(d):
    """A PCB_SHAPE as a list of polylines in mm."""
    st = d.GetShape()
    s, e = d.GetStart(), d.GetEnd()
    if st == pcbnew.SHAPE_T_SEGMENT:
        return [[(mm(s.x), mm(s.y)), (mm(e.x), mm(e.y))]]
    if st == pcbnew.SHAPE_T_ARC:
        m = d.GetArcMid()
        return [arc_points((mm(s.x), mm(s.y)), (mm(m.x), mm(m.y)), (mm(e.x), mm(e.y)))]
    if st == pcbnew.SHAPE_T_CIRCLE:
        c, r = (mm(s.x), mm(s.y)), math.dist((mm(s.x), mm(s.y)), (mm(e.x), mm(e.y)))
        return [[(c[0] + r * math.cos(t / 24 * math.tau), c[1] + r * math.sin(t / 24 * math.tau)) for t in range(25)]]
    if st == pcbnew.SHAPE_T_RECT:
        x0, y0, x1, y1 = mm(s.x), mm(s.y), mm(e.x), mm(e.y)
        return [[(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)]]
    if st == pcbnew.SHAPE_T_POLY:
        return [pts + [pts[0]] for pts in polyset_paths(d.GetPolyShape()) if pts]
    return []


def polyset_paths(ps):
    out = []
    for oi in range(ps.OutlineCount()):
        o = ps.Outline(oi)
        out.append([(mm(o.CPoint(i).x), mm(o.CPoint(i).y)) for i in range(o.PointCount())])
    return out


def edge_paths(board):
    """Board outline as a list of polylines in mm."""
    paths = []
    for d in board.GetDrawings():
        if d.GetLayer() == pcbnew.Edge_Cuts and isinstance(d, pcbnew.PCB_SHAPE):
            paths += shape_paths(d)
    return paths


def arc_points(a, m, b, n=16):
    ax, ay = a
    bx, by = m
    cx, cy = b
    d = 2 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by))
    if abs(d) < 1e-9:
        return [a, b]
    ux = ((ax * ax + ay * ay) * (by - cy) + (bx * bx + by * by) * (cy - ay) + (cx * cx + cy * cy) * (ay - by)) / d
    uy = ((ax * ax + ay * ay) * (cx - bx) + (bx * bx + by * by) * (ax - cx) + (cx * cx + cy * cy) * (bx - ax)) / d
    r = math.dist((ux, uy), a)
    t0, tm, t1 = (math.atan2(p[1] - uy, p[0] - ux) for p in (a, m, b))

    def between(t, s, e):
        return (t - s) % math.tau <= (e - s) % math.tau

    if not between(tm, t0, t1):
        t0, t1 = t1, t0
    span = (t1 - t0) % math.tau
    return [(ux + r * math.cos(t0 + span * i / n), uy + r * math.sin(t0 + span * i / n)) for i in range(n + 1)]


def parse_targets(args):
    out = []
    for a in args:
        ref, _, note = a.partition("=")
        out.append((ref.strip(), note.strip()))
    return out


def box_gap(a, b):
    """Gap in mm between two boxes (0 when they touch or overlap)."""
    dx = max(0.0, max(a[0], b[0]) - min(a[2], b[2]))
    dy = max(0.0, max(a[1], b[1]) - min(a[3], b[3]))
    return math.hypot(dx, dy)


def union(*bs):
    return [min(b[0] for b in bs), min(b[1] for b in bs), max(b[2] for b in bs), max(b[3] for b in bs)]


def cluster(boxes, threshold=12.0, most=4):
    """Single-linkage groups of box indices: boxes closer than threshold mm share a group; at most `most` groups."""
    groups = [[i] for i in range(len(boxes))]

    def gap(g, h):
        return min(box_gap(boxes[i], boxes[j]) for i in g for j in h)

    while len(groups) > 1:
        d, gi, hi = min((gap(g, h), i, j) for i, g in enumerate(groups) for j, h in enumerate(groups) if i < j)
        if d >= threshold and len(groups) <= most:
            break
        groups[gi] += groups.pop(hi)
    return [sorted(g) for g in sorted(groups, key=min)]


def darken(col, f=0.55):
    r, g, b = (int(col[i:i + 2], 16) for i in (1, 3, 5))
    return f"#{int(r * f):02x}{int(g * f):02x}{int(b * f):02x}"


def attrs(**kw):
    return " ".join(f'{k.replace("_", "-")}="{v}"' for k, v in kw.items())


class View:
    """Board mm -> canvas px for one panel. `win` is in view space (x already mirrored for the back side)."""

    def __init__(self, win, rect, mirror_sum, top=False):
        x0, y0, x1, y1 = win
        px, py, pw, ph = rect
        self.win = win
        self.s = min(pw / (x1 - x0), ph / (y1 - y0))
        self.ox = px + (pw - self.s * (x1 - x0)) / 2 - x0 * self.s
        self.oy = py + (0 if top else (ph - self.s * (y1 - y0)) / 2) - y0 * self.s
        self.m = mirror_sum

    def vx(self, x):
        return self.m - x if self.m is not None else x

    def vpt(self, x, y):  # view-space point
        return self.ox + x * self.s, self.oy + y * self.s

    def pt(self, x, y):  # board point
        return self.vpt(self.vx(x), y)

    def path(self, pts, close=False, **kw):
        d = " L".join(f"{p[0]:.1f},{p[1]:.1f}" for p in (self.pt(x, y) for x, y in pts))
        return f'<path d="M{d}{" Z" if close else ""}" {attrs(**kw)}/>'

    def box(self, b, **kw):  # board box
        x0, y0 = self.pt(b[0], b[1])
        x1, y1 = self.pt(b[2], b[3])
        return f'<rect x="{min(x0, x1):.1f}" y="{min(y0, y1):.1f}" width="{abs(x1 - x0):.1f}" height="{abs(y1 - y0):.1f}" {attrs(**kw)}/>'

    def sbox(self, b):  # board box -> canvas box (x0, y0, x1, y1)
        x0, y0 = self.pt(b[0], b[1])
        x1, y1 = self.pt(b[2], b[3])
        return min(x0, x1), min(y0, y1), max(x0, x1), max(y0, y1)

    def vbox(self, w, **kw):  # view-space box
        x0, y0 = self.vpt(w[0], w[1])
        x1, y1 = self.vpt(w[2], w[3])
        return f'<rect x="{x0:.1f}" y="{y0:.1f}" width="{x1 - x0:.1f}" height="{y1 - y0:.1f}" {attrs(**kw)}/>'


def pad_layer(pad, side_layer):
    if pad.IsOnLayer(side_layer):
        return side_layer
    return pcbnew.B_Cu if pad.IsOnLayer(pcbnew.B_Cu) else pcbnew.F_Cu


def pad_paths(pad, layer):
    return polyset_paths(pad.GetEffectivePolygon(layer, pcbnew.ERROR_INSIDE))


def body_paths(fp):
    """Faint body outline: the fab drawing on the part's side, else its courtyard."""
    fab = pcbnew.B_Fab if fp.GetLayer() == pcbnew.B_Cu else pcbnew.F_Fab
    out = []
    for g in fp.GraphicalItems():
        if isinstance(g, pcbnew.PCB_SHAPE) and g.GetLayer() == fab:
            out += shape_paths(g)
    return out or courtyard_paths(fp)


def courtyard_paths(fp):
    crt = pcbnew.B_CrtYd if fp.GetLayer() == pcbnew.B_Cu else pcbnew.F_CrtYd
    fp.BuildCourtyardCaches()
    return [p + p[:1] for p in polyset_paths(fp.GetCourtyard(crt)) if p]


def crosses(p, q, b, grow=6):
    """Does the segment p-q pass through canvas box b (grown by a few px)?"""
    x0, y0, x1, y1 = b[0] - grow, b[1] - grow, b[2] + grow, b[3] + grow
    for i in range(41):
        x, y = p[0] + (q[0] - p[0]) * i / 40, p[1] + (q[1] - p[1]) * i / 40
        if x0 <= x <= x1 and y0 <= y <= y1:
            return True
    return False


def leader_end(p0, c, sb, gap=5):
    """Where the line from p0 towards c (inside canvas box sb) meets the box grown by gap px."""
    x0, y0, x1, y1 = sb[0] - gap, sb[1] - gap, sb[2] + gap, sb[3] + gap
    t = 0.0
    for p, q, lo, hi in ((p0[0], c[0], x0, x1), (p0[1], c[1], y0, y1)):
        if abs(q - p) < 1e-9:
            continue
        if p < lo:
            t = max(t, (lo - p) / (q - p))
        elif p > hi:
            t = max(t, (hi - p) / (q - p))
    t = min(t, 1.0)
    return p0[0] + (c[0] - p0[0]) * t, p0[1] + (c[1] - p0[1]) * t


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("targets", nargs="+")
    ap.add_argument("--side", choices=["back", "front", "auto"], default="auto")
    ap.add_argument("--out", default=os.path.expanduser("~/.cache/tmp/spot.png"))
    ap.add_argument("--open", action="store_true", help="open the image with xdg-open")
    ap.add_argument("--title", default="")
    a = ap.parse_args()

    board = pcbnew.LoadBoard(str(PCB))
    fps = {fp.GetReference(): fp for fp in board.GetFootprints()}
    targets = parse_targets(a.targets)

    # debug pads by silkscreen label
    back_silk = silk_labels(board, pcbnew.B_SilkS)
    front_silk = silk_labels(board, pcbnew.F_SilkS)
    tp_label = {}
    for ref, fp in fps.items():
        if re.match(r"(TP|PP)\d+$", ref):
            p = fp.GetPosition()
            x, y = mm(p.x), mm(p.y)
            texts = back_silk if fp.GetLayer() == pcbnew.B_Cu else front_silk
            texts = [t for t in texts if not re.match(r"R\dC\d+$|T\d$", t[0])]  # key-position labels are not pad labels
            best = min(texts, key=lambda t: math.dist((t[1], t[2]), (x, y)), default=None)
            if best and math.dist((best[1], best[2]), (x, y)) < 5.5:
                tp_label[ref] = best[0]
    label_tp = {}
    for ref, lab in tp_label.items():
        label_tp.setdefault(lab, []).append(ref)

    items = []  # dicts: name, note, box (what is highlighted), ctx (what the zoom must show), ref, pad, layer
    for ref, note in targets:
        pad_no = None
        if "." in ref and ref.split(".")[0] in fps:
            ref, pad_no = ref.split(".", 1)
        refs = [ref] if ref in fps else label_tp.get(ref, [])
        if not refs:
            sys.exit(f"spot: no part or pad label '{ref}'")
        for r in refs:
            fp = fps[r]
            name = tp_label.get(r, r) if re.match(r"(TP|PP)\d+$", r) else r
            whole = pads_box(fp)
            pad = None
            if pad_no:
                pads = [p for p in fp.Pads() if p.GetNumber() == pad_no]
                if not pads:
                    sys.exit(f"spot: {r} has no pad {pad_no}")
                pad = pads[0]
                b = box_of(pad)
                name = f"{r}.{pad_no}"
                # a small part (an IC, a passive) is shown whole around its pad; a big one only near the pad
                ctx = union(b, whole) if max(whole[2] - whole[0], whole[3] - whole[1]) <= 9 else b
            else:
                b = ctx = whole
            items.append(dict(name=name, note=note, box=b, ctx=ctx, ref=r, pad=pad, layer=fp.GetLayer(),
                              c=((b[0] + b[2]) / 2, (b[1] + b[3]) / 2), col=PALETTE[len(items) % len(PALETTE)]))

    side = a.side
    if side == "auto":
        side = "back" if sum(1 for i in items if i["layer"] == pcbnew.B_Cu) >= len(items) / 2 else "front"
    side_layer = pcbnew.B_Cu if side == "back" else pcbnew.F_Cu
    mirror = side == "back"

    edges = edge_paths(board)
    allx = [p[0] for path in edges for p in path]
    ally = [p[1] for path in edges for p in path]
    bx0, by0, bx1, by1 = min(allx), min(ally), max(allx), max(ally)
    msum = (bx0 + bx1) if mirror else None

    def mx(x):
        return (bx0 + bx1 - x) if mirror else x

    def vbox_of(b):  # board box -> view-space box
        return [min(mx(b[0]), mx(b[2])), b[1], max(mx(b[0]), mx(b[2])), b[3]]

    # one zoom panel per cluster of nearby targets
    groups = cluster([i["ctx"] for i in items])
    n = len(groups)
    W, H = 2600, (1300 if n == 1 else 1600)
    lw, pad = 900, 40  # overview width, outer margin
    rows, cols = (n, 1) if n <= 3 else (2, 2)
    top = 80
    cell_w, cell_h = (W - pad - lw) / cols, (H - top - 20) / rows
    # label columns: both sides of a panel in a single column of panels; in a 2x2 grid only the outer side
    lab = cell_w * (0.22 if cols == 1 else 0.32)
    cap = 44  # caption height above each panel

    panels = []
    for k, g in enumerate(groups):
        r_, c_ = (k, 0) if cols == 1 else divmod(k, 2)
        cx0, cy0 = lw + c_ * cell_w, top + r_ * cell_h
        sides = "LR" if cols == 1 else ("L" if c_ == 0 else "R")
        prect = (cx0 + (lab if "L" in sides else 10), cy0 + cap, cell_w - lab * len(sides) - (10 if len(sides) == 1 else 0), cell_h - cap - 16)
        aspect = prect[2] / prect[3]
        vb = union(*(vbox_of(items[i]["ctx"]) for i in g))
        ext = max(vb[2] - vb[0], vb[3] - vb[1])
        m = max(1.5, 0.15 * ext)
        w, h = max(vb[2] - vb[0] + 2 * m, 6.0), max(vb[3] - vb[1] + 2 * m, 6.0)
        if w / h < aspect:
            w = h * aspect
        else:
            h = w / aspect
        cx, cy = (vb[0] + vb[2]) / 2, (vb[1] + vb[3]) / 2
        win = [cx - w / 2, cy - h / 2, cx + w / 2, cy + h / 2]
        # keep the zoom on the board: slide the window back inside the outline (keeping its size where it fits)
        for lo, hi, blo, bhi in ((0, 2, bx0 - 2, bx1 + 2), (1, 3, by0 - 2, by1 + 2)):
            if win[hi] - win[lo] < bhi - blo:
                if win[lo] < blo:
                    win[lo], win[hi] = blo, blo + (win[hi] - win[lo])
                elif win[hi] > bhi:
                    win[lo], win[hi] = bhi - (win[hi] - win[lo]), bhi
        # caption: the cluster's first target and the nearest key position
        ccx, ccy = mx((vb[0] + vb[2]) / 2), (vb[1] + vb[3]) / 2
        key = nearest_key(board, ccx, ccy, 15)
        caption = f"{k + 1}   {items[g[0]]['name']}" + (f"  ·  near {key}" if key else "")
        panels.append(dict(items=g, view=View(win, prect, msum), rect=prect, cell=(cx0, cy0, cell_w, cell_h), caption=caption, sides=sides))

    ov = View((bx0 - 3, by0 - 3, bx1 + 3, by1 + 3), (pad, 110, lw - 2 * pad, H - 150), msum, top=True)

    svg = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}">',
           '<rect width="100%" height="100%" fill="#ffffff"/>',
           '<style>text{font-family:DejaVu Sans,Arial,sans-serif}</style>']
    title = a.title or f"{'BACK' if mirror else 'FRONT'} of the board, seen as you hold it" + (" (mirrored from KiCad's top view)" if mirror else "")
    svg.append(f'<text x="{pad}" y="55" font-size="34" font-weight="bold" fill="#222">{esc(title)}</text>')

    def is_key(ref, fp):
        return re.match(r"SW\d+$", ref) and fp.GetLayer() == pcbnew.F_Cu

    # ---- overview: parts as grey boxes, targets as small dots
    svg.append("<g>")
    for path in edges:
        svg.append(ov.path(path, fill="none", stroke="#333", stroke_width=3))
    for ref, fp in fps.items():
        key = is_key(ref, fp)
        if fp.GetLayer() != side_layer and not key:
            continue
        b = pads_box(fp)
        if key:
            svg.append(ov.box(b, fill="none", stroke="#d8d8d8", stroke_width=1.5, stroke_dasharray="6,4"))
            if ov.s > 2.5:
                kx, ky = ov.pt((b[0] + b[2]) / 2, (b[1] + b[3]) / 2)
                svg.append(f'<text x="{kx:.0f}" y="{ky:.0f}" font-size="11" fill="#c4c4c4" text-anchor="middle">{key_name(board, fp) or ref}</text>')
            continue
        svg.append(ov.box(b, fill="#f2f2f2", stroke="#9a9a9a", stroke_width=0.6))
    svg.append("</g>")
    for it in items:
        svg.append(ov.box(it["box"], fill=it["col"], stroke=it["col"], stroke_width=4))
        dx, dy = ov.pt(*it["c"])
        svg.append(f'<circle cx="{dx:.1f}" cy="{dy:.1f}" r="7" fill="{it["col"]}" stroke="#fff" stroke-width="2"/>')
    for k, p in enumerate(panels):
        svg.append(ov.vbox(p["view"].win, fill="none", stroke="#111", stroke_width=3, stroke_dasharray="10,6"))
        x0, y0 = ov.vpt(p["view"].win[0], p["view"].win[1])
        svg.append(f'<text x="{x0:.0f}" y="{y0 - 8:.0f}" font-size="30" font-weight="bold" fill="#111">{k + 1}</text>')

    # ---- zoom panels
    leaders, highlights, numbers, labels = [], [], [], []
    for k, p in enumerate(panels):
        v, (px0, py0, pw, ph) = p["view"], p["rect"]
        wx0, wy0, wx1, wy1 = v.win
        svg.append(f'<clipPath id="zc{k}"><rect x="{px0:.1f}" y="{py0:.1f}" width="{pw:.1f}" height="{ph:.1f}"/></clipPath>')
        g = [f'<g clip-path="url(#zc{k})">']
        for path in edges:
            g.append(v.path(path, fill="none", stroke="#333", stroke_width=4))
        targets_here = [items[i] for i in p["items"]]
        target_refs = {it["ref"] for it in targets_here}
        numbered = []  # footprints whose pads get numbers
        for ref, fp in fps.items():
            vb = vbox_of(pads_box(fp))
            if vb[2] < wx0 - 1 or vb[0] > wx1 + 1 or vb[3] < wy0 - 1 or vb[1] > wy1 + 1:
                continue
            key = is_key(ref, fp)
            on_side = fp.GetLayer() == side_layer
            if not on_side:
                # parts on the other side only show their through-hole pads (what you can solder from here)
                for pd in fp.Pads():
                    if pd.GetAttribute() in (pcbnew.PAD_ATTRIB_PTH, pcbnew.PAD_ATTRIB_NPTH):
                        for pts in pad_paths(pd, pad_layer(pd, side_layer)):
                            g.append(v.path(pts, close=True, fill="#ececec", stroke="#c4c4c4", stroke_width=1))
                if key:
                    b = pads_box(fp)
                    g.append(v.box(b, fill="none", stroke="#d8d8d8", stroke_width=1.5, stroke_dasharray="6,4"))
                    kx, ky = v.pt((b[0] + b[2]) / 2, (b[1] + b[3]) / 2)
                    g.append(f'<text x="{kx:.0f}" y="{ky:.0f}" font-size="26" fill="#c4c4c4" text-anchor="middle">{key_name(board, fp) or ref}</text>')
                continue
            for pts in body_paths(fp):
                g.append(v.path(pts, fill="none", stroke="#c8c8c8", stroke_width=1.2))
            for pd in fp.Pads():
                for pts in pad_paths(pd, pad_layer(pd, side_layer)):
                    g.append(v.path(pts, close=True, fill="#dcdcdc", stroke="#8c8c8c", stroke_width=1))
            if ref in target_refs and len(fp.Pads()) > 1:
                numbered.append(fp)
            if ref not in target_refs:
                b = pads_box(fp)
                rx, ry = v.pt((b[0] + b[2]) / 2, (b[1] + b[3]) / 2)
                fs = max(12, min(22, (abs(b[2] - b[0]) * v.s) / max(3, len(ref)) * 1.3))
                g.append(f'<text x="{rx:.0f}" y="{ry + fs / 3:.0f}" font-size="{fs:.0f}" fill="#a0a0a0" text-anchor="middle">{esc(tp_label.get(ref, ref))}</text>')
        g.append("</g>")
        svg += g
        # highlights at true size: a pad is filled in its colour, a whole part gets its outline and pads tinted
        # (drawn over the leader lines, so a leader passing a coloured pad never hides it)
        g = [f'<g clip-path="url(#zc{k})">']
        for it in targets_here:
            fp = fps[it["ref"]]
            col, dark = it["col"], darken(it["col"])
            if it["pad"] is None:
                for pts in courtyard_paths(fp) or [[(x, y) for x, y in ((it["box"][0], it["box"][1]), (it["box"][2], it["box"][1]), (it["box"][2], it["box"][3]), (it["box"][0], it["box"][3]), (it["box"][0], it["box"][1]))]]:
                    g.append(v.path(pts, fill=col, fill_opacity="0.07", stroke=col, stroke_width=3))
                for pd in fp.Pads():
                    for pts in pad_paths(pd, pad_layer(pd, side_layer)):
                        g.append(v.path(pts, close=True, fill=col, fill_opacity="0.45" if len(fp.Pads()) > 1 else "0.85", stroke=dark, stroke_width=1.5))
            else:
                for pts in pad_paths(it["pad"], pad_layer(it["pad"], side_layer)):
                    g.append(v.path(pts, close=True, fill=col, fill_opacity="0.85", stroke=dark, stroke_width=1.5))
        g.append("</g>")
        highlights += g

        # pad numbers on every pad of a footprint that holds a target; pin 1 spelled out
        ng = [f'<g clip-path="url(#zc{k})">']
        for fp in numbered:
            fb = v.sbox(pads_box(fp))
            fcx, fcy = (fb[0] + fb[2]) / 2, (fb[1] + fb[3]) / 2
            small = len(fp.Pads()) <= 3
            # on a fine pitch at this zoom, number every 5th pad (plus pin 1 and the targets) so numbers never overlap
            cs = [((b[0] + b[2]) / 2, (b[1] + b[3]) / 2) for b in (v.sbox(box_of(q)) for q in fp.Pads())]
            pitch = min((math.dist(cs[i], cs[j]) for i in range(len(cs)) for j in range(i + 1, len(cs))), default=999)
            sparse = pitch < 26
            target_pads = {it["pad"].GetNumber() for it in targets_here if it["ref"] == fp.GetReference() and it["pad"] is not None}
            for pd in fp.Pads():
                num = pd.GetNumber()
                if not num:
                    continue
                sb = v.sbox(box_of(pd))
                pcx, pcy = (sb[0] + sb[2]) / 2, (sb[1] + sb[3]) / 2
                if not (px0 <= pcx <= px0 + pw and py0 <= pcy <= py0 + ph):
                    continue
                first = num in ("1", "A1")
                if sparse and not first and num not in target_pads and not (num.isdigit() and int(num) % 5 == 0):
                    continue
                text = f"pin {num}" if first else num
                fs = 22 if first else 20
                tw = len(text) * fs * 0.62
                sw_, sh_ = sb[2] - sb[0], sb[3] - sb[1]
                dx, dy = pcx - fcx, pcy - fcy
                if (sw_ >= tw + 6 and sh_ >= fs + 4) or math.hypot(dx, dy) < 2:
                    tx, ty, anchor = pcx, pcy + fs * 0.36, "middle"
                elif small:  # a passive: number above or below its pad, clear of the neighbours in the row
                    tx, anchor = pcx, "middle"
                    ty = sb[1] - 6 if (fb[2] - fb[0]) >= (fb[3] - fb[1]) else pcy + fs * 0.36
                    if (fb[2] - fb[0]) < (fb[3] - fb[1]):  # pads stacked vertically: beside them instead
                        tx, anchor = sb[2] + 5, "start"
                elif abs(dx) * (fb[3] - fb[1]) >= abs(dy) * (fb[2] - fb[0]):  # pad on a left/right edge
                    tx, ty, anchor = (sb[2] + 5, pcy + fs * 0.36, "start") if dx > 0 else (sb[0] - 5, pcy + fs * 0.36, "end")
                else:  # top/bottom edge
                    tx, anchor = pcx, "middle"
                    ty = sb[3] + fs + 2 if dy > 0 else sb[1] - 6
                weight = ' font-weight="bold"' if first else ""
                ng.append(f'<text x="{tx:.0f}" y="{ty:.0f}" font-size="{fs}"{weight} fill="{"#000" if first else "#333"}" text-anchor="{anchor}" '
                          f'stroke="#fff" stroke-width="4" paint-order="stroke">{esc(text)}</text>')
            # the part's own name, darker than the neighbours'
            ref = fp.GetReference()
            fs = max(16, min(28, (fb[2] - fb[0]) / max(3, len(ref)) * 1.2))
            ny = fb[3] + fs + 4 if small else fcy + fs / 3  # a passive's name goes under it, not between its pads
            ng.append(f'<text x="{fcx:.0f}" y="{ny:.0f}" font-size="{fs:.0f}" font-weight="bold" fill="#555" text-anchor="middle" '
                      f'stroke="#fff" stroke-width="4" paint-order="stroke">{esc(tp_label.get(ref, ref))}</text>')
        ng.append("</g>")
        numbers += ng

        svg.append(f'<rect x="{px0:.1f}" y="{py0:.1f}" width="{pw:.1f}" height="{ph:.1f}" fill="none" stroke="#111" stroke-width="3"/>')
        svg.append(f'<text x="{px0:.0f}" y="{py0 - 12:.0f}" font-size="30" font-weight="bold" fill="#111">{esc(p["caption"])}</text>')

        # labels beside the panel, leaders ending at the pad edge
        cx0, cy0, cw, chh = p["cell"]
        left, right = [], []
        boxes = [v.sbox(it["box"]) for it in targets_here]
        for n_, it in enumerate(targets_here):
            sb = boxes[n_]
            c = ((sb[0] + sb[2]) / 2, (sb[1] + sb[3]) / 2)
            others = [b for m_, b in enumerate(boxes) if m_ != n_]
            # the side whose straight leader crosses fewer other targets, else the nearer side
            cost_l = sum(crosses((px0, c[1]), c, b) for b in others) * 10000 + (c[0] - px0)
            cost_r = sum(crosses((px0 + pw, c[1]), c, b) for b in others) * 10000 + (px0 + pw - c[0])
            go_left = cost_l <= cost_r if p["sides"] == "LR" else p["sides"] == "L"
            (left if go_left else right).append((c[1], c, sb, it))
        right_room = cx0 + cw - (px0 + pw + 20)
        place(left, px0 - 20, "end", px0 - 20 - cx0, (cy0 + cap, cy0 + chh), leaders, labels)
        place(right, px0 + pw + 20, "start", right_room, (cy0 + cap, cy0 + chh), leaders, labels)

    svg += leaders + highlights + numbers + labels
    svg.append("</svg>")

    out = Path(a.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    svg_path = out.with_suffix(".svg")
    svg_path.write_text("\n".join(svg))
    subprocess.run(["rsvg-convert", "-o", str(out), str(svg_path)], check=True)
    print(out)
    if a.open:
        subprocess.Popen(["xdg-open", str(out)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def place(col_items, x_text, anchor, room, span, leaders, labels):
    """Stack labels (name + wrapped note) in a column beside a panel, each near its target's height."""
    # notes wrap to the room beside the zoom panel (26 px DejaVu Sans: about 14.5 px a character)
    width = max(12, int(room / 14.5))
    col_items.sort(key=lambda t: t[0])
    laid = []
    y = span[0] + 40
    for py, c, sb, it in col_items:
        lines = textwrap.wrap(it["note"], width) if it["note"] else []
        y = max(y, py - 20)
        laid.append([y, lines, c, sb, it])
        y += 62 + 30 * len(lines)
    over = y - 62 - span[1] + 40 if laid else 0  # the column ran past the bottom of its cell: shift it up
    if over > 0:
        shift = min(over, laid[0][0] - (span[0] + 40))
        for row in laid:
            row[0] -= shift
    for ty, lines, c, sb, it in laid:
        colr = it["col"]
        edge = (x_text + (12 if anchor == "start" else -12), ty - 12)
        ex, ey = leader_end(edge, c, sb)
        leaders.append(f'<line x1="{edge[0]:.0f}" y1="{edge[1]:.0f}" x2="{ex:.1f}" y2="{ey:.1f}" stroke="{colr}" stroke-width="3"/>')
        leaders.append(f'<circle cx="{ex:.1f}" cy="{ey:.1f}" r="3.5" fill="{colr}"/>')
        labels.append(f'<text x="{x_text:.0f}" y="{ty:.0f}" font-size="44" font-weight="bold" fill="{colr}" text-anchor="{anchor}">{esc(it["name"])}</text>')
        for n, line in enumerate(lines):
            labels.append(f'<text x="{x_text:.0f}" y="{ty + 34 + 30 * n:.0f}" font-size="26" fill="#222" text-anchor="{anchor}">{esc(line)}</text>')


def esc(s):
    return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


_KEY_CACHE = {}


def key_texts(board):
    if not _KEY_CACHE:
        _KEY_CACHE["t"] = [(d.GetText(), mm(d.GetPosition().x), mm(d.GetPosition().y)) for d in board.GetDrawings()
                           if isinstance(d, pcbnew.PCB_TEXT) and re.match(r"R\dC\d+$|T\d$", d.GetText())]
    return _KEY_CACHE["t"]


def nearest_key(board, x, y, limit):
    best = min(key_texts(board), key=lambda t: math.dist((t[1], t[2]), (x, y)), default=None)
    if best and math.dist((best[1], best[2]), (x, y)) < limit:
        return best[0]
    return None


def key_name(board, fp):
    """The key's position name (R1C1, T3) from the nearest silkscreen text, if one sits on the switch."""
    p = fp.GetPosition()
    return nearest_key(board, mm(p.x), mm(p.y), 12)


if __name__ == "__main__":
    main()
