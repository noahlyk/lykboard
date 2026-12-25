#!/usr/bin/env python3
"""Draw the board with a few parts highlighted, for finding them while soldering or probing.

    pcb/tools/spot.py R333="lift one end" C304 C305 3V3A GND [--side back|front] [--out file.png] [--open]

Each argument is a reference (R333, U300.48 for a pad) or a debug-pad silkscreen label (3V3A, L5V, RESET), with an
optional ="note" shown under its label. The left panel is the whole board with a box around the zoomed area; the
right panel zooms in on the highlighted parts. Every other part on that side is a grey outline; key switch
footprints are drawn faint with their names for orientation. The back side is drawn mirrored, as you see it when
you turn the board over (the F723 and its parts are on the back).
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


def edge_paths(board):
    """Board outline as a list of polylines in mm."""
    paths = []
    for d in board.GetDrawings():
        if d.GetLayer() != pcbnew.Edge_Cuts or not isinstance(d, pcbnew.PCB_SHAPE):
            continue
        st = d.GetShape()
        s, e = d.GetStart(), d.GetEnd()
        if st == pcbnew.SHAPE_T_SEGMENT:
            paths.append([(mm(s.x), mm(s.y)), (mm(e.x), mm(e.y))])
        elif st == pcbnew.SHAPE_T_ARC:
            m = d.GetArcMid()
            pts = arc_points((mm(s.x), mm(s.y)), (mm(m.x), mm(m.y)), (mm(e.x), mm(e.y)))
            paths.append(pts)
        elif st == pcbnew.SHAPE_T_CIRCLE:
            c, r = (mm(s.x), mm(s.y)), math.dist((mm(s.x), mm(s.y)), (mm(e.x), mm(e.y)))
            paths.append([(c[0] + r * math.cos(t / 24 * math.tau), c[1] + r * math.sin(t / 24 * math.tau)) for t in range(25)])
        elif st == pcbnew.SHAPE_T_RECT:
            x0, y0, x1, y1 = mm(s.x), mm(s.y), mm(e.x), mm(e.y)
            paths.append([(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)])
        elif st == pcbnew.SHAPE_T_POLY:
            ps = d.GetPolyShape()
            for oi in range(ps.OutlineCount()):
                o = ps.Outline(oi)
                pts = [(mm(o.CPoint(i).x), mm(o.CPoint(i).y)) for i in range(o.PointCount())]
                if pts:
                    paths.append(pts + [pts[0]])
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

    items = []  # (display label, note, box, centre, layer)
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
            if pad_no:
                pads = [p for p in fp.Pads() if p.GetNumber() == pad_no]
                if not pads:
                    sys.exit(f"spot: {r} has no pad {pad_no}")
                b = box_of(pads[0])
                name = f"{r}.{pad_no}"
            else:
                b = pads_box(fp)
            items.append((name, note, b, ((b[0] + b[2]) / 2, (b[1] + b[3]) / 2), fp.GetLayer()))

    side = a.side
    if side == "auto":
        side = "back" if sum(1 for i in items if i[4] == pcbnew.B_Cu) >= len(items) / 2 else "front"
    side_layer = pcbnew.B_Cu if side == "back" else pcbnew.F_Cu
    mirror = side == "back"

    edges = edge_paths(board)
    allx = [p[0] for path in edges for p in path]
    ally = [p[1] for path in edges for p in path]
    bx0, by0, bx1, by1 = min(allx), min(ally), max(allx), max(ally)

    def mx(x):
        return (bx0 + bx1 - x) if mirror else x

    # zoom window around the highlighted parts
    zx = [mx(i[2][0]) for i in items] + [mx(i[2][2]) for i in items]
    zy = [i[2][1] for i in items] + [i[2][3] for i in items]
    cx, cy = (min(zx) + max(zx)) / 2, (min(zy) + max(zy)) / 2
    half = max(max(zx) - min(zx), max(zy) - min(zy)) / 2 + 9
    half = max(half, 14)
    zx0, zx1, zy0, zy1 = cx - half * 1.25, cx + half * 1.25, cy - half, cy + half
    # keep the zoom on the board: slide the window back inside the outline (keeping its size where it fits)
    for lo, hi, blo, bhi in ((0, 1, bx0 - 2, bx1 + 2), (2, 3, by0 - 2, by1 + 2)):
        w = [zx0, zx1, zy0, zy1]
        if w[hi] - w[lo] >= bhi - blo:
            w[lo], w[hi] = blo, bhi
        elif w[lo] < blo:
            w[lo], w[hi] = blo, blo + (w[hi] - w[lo])
        elif w[hi] > bhi:
            w[lo], w[hi] = bhi - (w[hi] - w[lo]), bhi
        zx0, zx1, zy0, zy1 = w

    W, H = 2600, 1300
    lw = 1000  # left panel width
    pad = 40

    def fit(x0, y0, x1, y1, px0, py0, pw, ph):
        s = min(pw / (x1 - x0), ph / (y1 - y0))
        ox = px0 + (pw - s * (x1 - x0)) / 2
        oy = py0 + (ph - s * (y1 - y0)) / 2
        return lambda x, y: (ox + (x - x0) * s, oy + (y - y0) * s), s

    lt, ls = fit(bx0 - 3, by0 - 3, bx1 + 3, by1 + 3, pad, 110, lw - 2 * pad, H - 150)
    rt, rs = fit(zx0, zy0, zx1, zy1, lw + 380, 90, W - lw - 760, H - 120)

    svg = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}">',
           '<rect width="100%" height="100%" fill="#ffffff"/>',
           '<style>text{font-family:DejaVu Sans,Arial,sans-serif}</style>']
    title = a.title or f"{'BACK' if mirror else 'FRONT'} of the board, seen as you hold it" + (" (mirrored from KiCad's top view)" if mirror else "")
    svg.append(f'<text x="{pad}" y="55" font-size="34" font-weight="bold" fill="#222">{title}</text>')

    def poly(t, pts, **kw):
        d = " ".join(f"{t(mx(x), y)[0]:.1f},{t(mx(x), y)[1]:.1f}" for x, y in pts)
        attrs = " ".join(f'{k.replace("_", "-")}="{v}"' for k, v in kw.items())
        return f'<polyline points="{d}" fill="none" {attrs}/>'

    def rect(t, b, **kw):
        x0, y0 = t(mx(b[0]), b[1])
        x1, y1 = t(mx(b[2]), b[3])
        attrs = " ".join(f'{k.replace("_", "-")}="{v}"' for k, v in kw.items())
        return f'<rect x="{min(x0, x1):.1f}" y="{min(y0, y1):.1f}" width="{abs(x1 - x0):.1f}" height="{abs(y1 - y0):.1f}" {attrs}/>'

    # clip for the zoom panel
    zpx0, zpy0 = rt(zx0, zy0)
    zpx1, zpy1 = rt(zx1, zy1)
    svg.append(f'<clipPath id="zc"><rect x="{zpx0}" y="{zpy0}" width="{zpx1 - zpx0}" height="{zpy1 - zpy0}"/></clipPath>')

    for panel, t, sc in (("L", lt, ls), ("R", rt, rs)):
        g = ['<g clip-path="url(#zc)">'] if panel == "R" else ["<g>"]
        for path in edges:
            g.append(poly(t, path, stroke="#333", stroke_width=3 if panel == "L" else 4))
        for ref, fp in fps.items():
            is_key = re.match(r"(SW\d+)$", ref) and fp.GetLayer() == pcbnew.F_Cu
            on_side = fp.GetLayer() == side_layer
            if not on_side and not is_key:
                continue
            b = pads_box(fp)
            if panel == "R":
                lo, hi = sorted((mx(b[0]), mx(b[2])))
                if hi < zx0 - 5 or lo > zx1 + 5 or b[3] < zy0 - 5 or b[1] > zy1 + 5:
                    continue
            if is_key:
                g.append(rect(t, b, fill="none", stroke="#d8d8d8", stroke_width=1.5, stroke_dasharray="6,4"))
                if panel == "R" or sc > 2.5:
                    kx, ky = t(mx((b[0] + b[2]) / 2), (b[1] + b[3]) / 2)
                    name = key_name(board, fp) or ref
                    g.append(f'<text x="{kx:.0f}" y="{ky:.0f}" font-size="{26 if panel == "R" else 11}" fill="#c4c4c4" text-anchor="middle">{name}</text>')
                continue
            g.append(rect(t, b, fill="#f2f2f2", stroke="#9a9a9a", stroke_width=1.2 if panel == "R" else 0.6))
            if panel == "R" and sc > 9:
                for p in fp.Pads():
                    g.append(rect(t, box_of(p), fill="#dcdcdc", stroke="none"))
                rx, ry = t(mx((b[0] + b[2]) / 2), (b[1] + b[3]) / 2)
                fs = max(9, min(16, (abs(b[2] - b[0]) * sc) / max(3, len(ref)) * 1.3))
                lab = tp_label.get(ref, ref)
                g.append(f'<text x="{rx:.0f}" y="{ry + fs / 3:.0f}" font-size="{fs:.0f}" fill="#8a8a8a" text-anchor="middle">{lab}</text>')
        g.append("</g>")
        svg += g

    # zoom box on the left panel
    svg.append(rect(lt, [mx(zx0), zy0, mx(zx1), zy1], fill="none", stroke="#111", stroke_width=3, stroke_dasharray="10,6"))
    zl = lt(min(zx0, zx1), zy0)
    svg.append(f'<text x="{zl[0]:.0f}" y="{zl[1] - 8:.0f}" font-size="22" fill="#111">zoomed area →</text>')
    svg.append(f'<rect x="{zpx0}" y="{zpy0}" width="{zpx1 - zpx0}" height="{zpy1 - zpy0}" fill="none" stroke="#111" stroke-width="3"/>')

    # highlights and labels
    left_col, right_col = [], []
    for k, (name, note, b, c, layer) in enumerate(items):
        col = PALETTE[k % len(PALETTE)]
        svg.append(rect(lt, b, fill=col, stroke=col, stroke_width=4))
        dot = lt(mx(c[0]), c[1])
        svg.append(f'<circle cx="{dot[0]:.1f}" cy="{dot[1]:.1f}" r="7" fill="{col}" stroke="#fff" stroke-width="2"/>')
        svg.append(rect(rt, b, fill=col, fill_opacity="0.55", stroke=col, stroke_width=5))
        px, py = rt(mx(c[0]), c[1])
        (left_col if px < (zpx0 + zpx1) / 2 else right_col).append((py, px, name, note, col))

    def place(col_items, x_text, anchor, room):
        # notes wrap to the room beside the zoom panel (26 px DejaVu Sans: about 14 px a character)
        width = max(12, int(room / 14.5))
        col_items.sort()
        y = 120
        for py, px, name, note, colr in col_items:
            lines = textwrap.wrap(note, width) if note else []
            y = max(y, py - 20)
            ty = y
            y = ty + 62 + 30 * len(lines)
            edge_x = x_text + (12 if anchor == "start" else -12)
            svg.append(f'<line x1="{edge_x:.0f}" y1="{ty - 12:.0f}" x2="{px:.0f}" y2="{py:.0f}" stroke="{colr}" stroke-width="4"/>')
            svg.append(f'<circle cx="{px:.0f}" cy="{py:.0f}" r="8" fill="{colr}" stroke="#fff" stroke-width="2"/>')
            svg.append(f'<text x="{x_text:.0f}" y="{ty:.0f}" font-size="44" font-weight="bold" fill="{colr}" text-anchor="{anchor}">{esc(name)}</text>')
            for n, line in enumerate(lines):
                svg.append(f'<text x="{x_text:.0f}" y="{ty + 34 + 30 * n:.0f}" font-size="26" fill="#222" text-anchor="{anchor}">{esc(line)}</text>')

    place(left_col, zpx0 - 20, "end", zpx0 - 20 - lw)
    place(right_col, zpx1 + 20, "start", W - pad - (zpx1 + 20))
    svg.append("</svg>")

    out = Path(a.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    svg_path = out.with_suffix(".svg")
    svg_path.write_text("\n".join(svg))
    subprocess.run(["rsvg-convert", "-o", str(out), str(svg_path)], check=True)
    print(out)
    if a.open:
        subprocess.Popen(["xdg-open", str(out)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def esc(s):
    return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


_KEY_CACHE = {}


def key_name(board, fp):
    """The key's position name (R1C1, T3) from the nearest silkscreen text, if one sits on the switch."""
    if not _KEY_CACHE:
        _KEY_CACHE["t"] = [(d.GetText(), mm(d.GetPosition().x), mm(d.GetPosition().y)) for d in board.GetDrawings()
                           if isinstance(d, pcbnew.PCB_TEXT) and re.match(r"R\dC\d+$|T\d$", d.GetText())]
    p = fp.GetPosition()
    x, y = mm(p.x), mm(p.y)
    best = min(_KEY_CACHE["t"], key=lambda t: math.dist((t[1], t[2]), (x, y)), default=None)
    if best and math.dist((best[1], best[2]), (x, y)) < 12:
        return best[0]
    return None


if __name__ == "__main__":
    main()
