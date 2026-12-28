#!/usr/bin/env python3
"""Where can the dongle pocket go on the BACK wall?  Systematic search along the wall, printed as a table.

    ~/.cache/steno-cad-venv/bin/python cad/src/rx_search.py          (after build.py: reads cad/out/board.json)

The pocket is a slot that starts in the back wall (mouth in the outer face, +Y) and runs inward (-Y) over the floor, under the PCB.
Its footprint in plan is the slot plus its side walls (RX_SLOT_W + 2 RX_SLOT_WALL wide) and the end stop, RX_SLOT_DEPTH + RX_SLOT_WALL deep.
Its height band is the floor recess to the slot top (floor_top - RX_SLOT_RECESS + RX_SLOT_H).  For every candidate centre x (0.1 mm steps)
the clearance to each obstacle that reaches into that band is computed, and the free intervals are printed with the object that
limits each end.  `choose()` returns the centre of the widest interval where the worst clearance is largest, rounded to 0.5 mm.

Obstacles: lower standoffs (hex corner circle, or the floor countersink if larger), underside parts whose underside is lower than
the slot top (SW700, J700, the USB-C receptacle, ...), the USB-C cable relief and the button dish in the wall face (a wall of
CASE_WALL must remain between them and the mouth), the button boss, the cell bay ribs and lead, the antenna keep-out (the dongle
has a metal plug and a PCB), the case outline (the mouth needs the straight part of the back wall), the lap joint of the split
(chosen by the build afterwards, it follows the pocket)."""
import math
import os
import sys

SRC = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, SRC)
import model as M            # noqa: E402
import wireless as W         # noqa: E402

CLEAR = 0.5                  # mm, pocket outline (with its walls) to a standoff / part / rib
WALL = 1.2                   # mm of case wall between the mouth and the relief / dish


def rect_dist(a, b):
    dx = max(a[0] - b[1], b[0] - a[1], 0.0)
    dy = max(a[2] - b[3], b[2] - a[3], 0.0)
    return math.hypot(dx, dy)


def obstacles(m):
    """(name, kind, data) in CAD plan; kind rect (x0, x1, y0, y1) or circle (x, y, r)"""
    L = m.L
    out = []
    top = L["floor_top"] - M.RX_SLOT_RECESS + M.RX_SLOT_H
    r_so = max(M.STANDOFF_AF / math.sqrt(3), M.CSK_SINK_D / 2)
    for h in m.holes:
        out.append(("standoff %s" % h["ref"], "circle", (h["X"], h["Y"], r_so)))
    for p in m.data["board"]["parts"]:
        if p["side"] != "B" or p["dnp"] or p["ref"] in W.REV_C_REFS + M.DROPPED_REFS:
            continue
        h = M.part_height(p["fp"]) or 2.0
        if L["pcb_bot"] - h >= top:
            continue
        for poly in p["courtyard"]:
            pts = [m.xy(*q) for q in poly]
            out.append((p["ref"] + " " + p["fp"][:18], "rect", (min(q[0] for q in pts), max(q[0] for q in pts), min(q[1] for q in pts), max(q[1] for q in pts))))
    g = W.switch_geom(M, m)
    bw, bd, bh = M.PWR_SW_BODY
    out.append(("SW700 switch", "rect", (g["X"] - bw / 2, g["X"] + bw / 2, g["front"] - bd, g["yf"])))
    x, y = W.part_at(M, m, "J700")
    w, d, hh = M.BATT_CONN_BODY
    out.append(("J700", "rect", (x - w / 2, x + w / 2, y - d / 2, y + d / 2)))
    x, y = W.part_at(M, m, "U800")
    w, d, hh = M.RADIO_BODY
    out.append(("U800 module", "rect", (x - w / 2, x + w / 2, y - d / 2, y + d / 2)))
    u = m.usb
    out.append(("USB-C body", "rect", (u["X"] - u["W"] / 2, u["X"] + u["W"] / 2, u["Y_in"], m.case_box[3])))
    b = W.batt_geom(M, m)
    pa, pb = W.key_xy(m, (b["ox0"], b["oy0"])), W.key_xy(m, (b["ox1"], b["oy1"]))
    out.append(("cell bay", "rect", (min(pa[0], pb[0]), max(pa[0], pb[0]), min(pa[1], pb[1]), max(pa[1], pb[1]))))
    for i, (px, py) in enumerate(W.wire_path(M, m)[::3]):
        out.append(("cell lead", "circle", (px, py, M.BATT_WIRE_D / 2 + 1.5)))
    ant = W.antenna_box(M, m).bounding_box()
    out.append(("antenna keep-out", "rect", (ant.min.X - M.RADIO_ANT_CLEAR, ant.max.X + M.RADIO_ANT_CLEAR, ant.min.Y - M.RADIO_ANT_CLEAR, ant.max.Y + M.RADIO_ANT_CLEAR)))
    return out


def wall_features(m):
    """things in the back wall face that the mouth must keep a wall of WALL from: (name, [(x, z)] outline samples, z0, z1)"""
    L = m.L
    out = []
    r = m.usb_recess
    if r:
        out.append(("USB-C relief", "xz", (r["X"] - r["W"] / 2, r["X"] + r["W"] / 2, r["z0"], r["z1"])))
    g = W.switch_geom(M, m)
    a, b = M.PWR_DISH[0] / 2, M.PWR_DISH[1] / 2
    pts = [(g["X"] + a * math.cos(t), g["zc"] + b * math.sin(t)) for t in [i * math.pi / 90 for i in range(180)]]
    out.append(("button dish", "poly", pts))
    out.append(("button boss", "xz", (g["X"] - M.PWR_BOSS_HALF, g["X"] + M.PWR_BOSS_HALF, L["floor_top"], M.PWR_BOSS_TOP)))
    return out


def evaluate(m, xc, obs, feats):
    """per obstacle: clearance of the pocket footprint at centre xc; returns [(clearance, name)] sorted"""
    L = m.L
    half = M.RX_SLOT_W / 2 + M.RX_SLOT_WALL
    yb = m.case_box[3]
    extra = M.PP_WALL_EXTRA if M.RX_LATCH == "pushpush" else 0.0          # the push-push variant thickens the CAD -X wall
    wide = (M.PP_WIDE_NEG + M.RX_SLOT_WALL - half) if M.RX_LATCH == "pushpush" else 0.0   # the push-push pocket is wider on the arm side (CAD +X)
    foot = (xc - half - extra, xc + half + wide, yb - M.RX_SLOT_DEPTH - M.RX_SLOT_WALL, yb)
    res = []
    for n, kind, d in obs:
        if kind == "rect":
            res.append((rect_dist(foot, d) - CLEAR, n))
        else:
            res.append((rect_dist(foot, (d[0], d[0], d[1], d[1])) - d[2] - CLEAR, n))
    mouth = (xc - M.RX_SLOT_W / 2, xc + M.RX_SLOT_W / 2, L["floor_top"] - M.RX_SLOT_RECESS, L["floor_top"] - M.RX_SLOT_RECESS + M.RX_SLOT_H)
    for n, kind, d in feats:
        if kind == "xz":
            dx = max(d[0] - mouth[1], mouth[0] - d[1], 0.0)
            dz = max(min(d[2], d[3]) - mouth[3], mouth[2] - max(d[2], d[3]), 0.0)
            res.append((math.hypot(dx, dz) - WALL, n))
        else:
            dm = min(math.hypot(max(mouth[0] - px, px - mouth[1], 0.0), max(mouth[2] - pz, pz - mouth[3], 0.0)) for px, pz in d)
            inside = any(mouth[0] <= px <= mouth[1] and mouth[2] <= pz <= mouth[3] for px, pz in d)
            res.append((-dm - WALL if inside else dm - WALL, n))
    # the outline: the mouth and its walls need the straight part of the back wall
    cx0, cy0, cx1, cy1 = m.case_box
    bx = M.CASE_WALL + 4.0                                     # outline corner radius allowance
    res.append((min(xc - half - cx0 - 3.0, cx1 - 3.0 - (xc + half)) - bx + 3.0, "outline corner (R + wall)"))
    return sorted(res)


def scan(m, step=0.1):
    obs, feats = obstacles(m), wall_features(m)
    cx0, cy0, cx1, cy1 = m.case_box
    xs = [cx0 + i * step for i in range(int((cx1 - cx0) / step) + 1)]
    rows = []
    for xc in xs:
        r = evaluate(m, xc, obs, feats)
        rows.append((xc, r[0][0], r[0][1], r))
    return rows


def report(m):
    rows = scan(m)
    xs = [r[0] for r in rows]
    iv = []
    start = None
    for i, (xc, c, n, r) in enumerate(rows):
        if c >= 0 and start is None:
            start = i
        if (c < 0 or i == len(rows) - 1) and start is not None:
            end = i - 1 if c < 0 else i
            lo = rows[start - 1][2] if start > 0 else "case edge"
            hi = n if c < 0 else "case edge"
            best = max(rows[start:end + 1], key=lambda r: r[1])
            iv.append((rows[start][0], rows[end][0], lo, hi, best[1], best[0]))
            start = None
    cx0, cy0, cx1, cy1 = m.case_box
    print("back wall outer face Y %.2f, case X %.2f .. %.2f; pocket footprint %.1f wide (slot %.1f + 2 x %.1f wall), %.2f deep, band Z %+.2f .. %+.2f"
          % (cy1, cx0, cx1, M.RX_SLOT_W + 2 * M.RX_SLOT_WALL, M.RX_SLOT_W, M.RX_SLOT_WALL, M.RX_SLOT_DEPTH + M.RX_SLOT_WALL,
             m.L["floor_top"] - M.RX_SLOT_RECESS, m.L["floor_top"] - M.RX_SLOT_RECESS + M.RX_SLOT_H))
    print("clearance wanted: %.1f mm to standoffs, parts, ribs; %.1f mm of wall between the mouth and the relief / dish\n" % (CLEAR, WALL))
    print("%-16s %-7s %-26s %-26s %-18s" % ("centre x (mm)", "width", "left limit", "right limit", "best (x, clearance)"))
    for a, b, lo, hi, bc, bx in iv:
        print("%6.1f .. %-6.1f %5.1f   %-26s %-26s x %.1f: %.2f" % (a, b, b - a, lo, hi, bx, bc))
    # what blocks each stretch in between: first limiting object per 10 mm
    print("\nblocked stretches (limiting object = the nearest violation):")
    prev, a = None, None
    for xc, c, n, r in rows + [(None, 1, None, None)]:
        key = n if c < 0 else None
        if key != prev:
            if prev is not None:
                print("  x %6.1f .. %-6.1f  %s" % (a, last, prev))
            a = xc
        prev, last = key, xc
    return rows, iv


def stretch(m, xc, rows=None):
    """(first, last) centre x of the free stretch that contains xc"""
    rows = rows or scan(m)
    i = min(range(len(rows)), key=lambda k: abs(rows[k][0] - xc))
    a = b = i
    while a > 0 and rows[a - 1][1] >= 0:
        a -= 1
    while b < len(rows) - 1 and rows[b + 1][1] >= 0:
        b += 1
    return rows[a][0], rows[b][0]


def choose(m, rows=None):
    """centre of the widest free stretch, on a 0.5 mm grid"""
    rows = rows or scan(m)
    best, i = None, 0
    while i < len(rows):
        if rows[i][1] >= 0:
            j = i
            while j + 1 < len(rows) and rows[j + 1][1] >= 0:
                j += 1
            if best is None or rows[j][0] - rows[i][0] > best[1] - best[0]:
                best = (rows[i][0], rows[j][0])
            i = j + 1
        else:
            i += 1
    return round((best[0] + best[1]) / 2 * 2) / 2


if __name__ == "__main__":
    mm = M.Model().build()
    rows, iv = report(mm)
    print()
    c = choose(mm, rows)
    print("widest stretch -> centre x %.1f (model RX_SLOT_X = %.1f); nearest obstacles there: %s"
          % (c, M.RX_SLOT_X, ", ".join("%s %.1f" % (n, d) for d, n in evaluate(mm, c, obstacles(mm), wall_features(mm))[:3])))
