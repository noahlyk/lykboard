#!/usr/bin/env python3
"""Top-down drawing of the board outline with the key positions: kicad/renders/outline.png.

    python3 tools/render_outline.py [--pcb kicad/steno.kicad_pcb] [--out kicad/renders/outline.png]

Reads the Edge.Cuts lines and arcs from the PCB (text, no pcbnew) and the keys from layout.json; draws the
keycaps (layout.json `keycap`, tilted thumbs), the outline (key-area mm: x right from the left key edge, y down from the
top key edge; negative y = the back strip) with the end points of its straight edges and the radius of each arc, the
standoff holes and the size.
"""
import argparse, json, math, os, re
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
ap = argparse.ArgumentParser()
ap.add_argument("--pcb", default=os.path.join(ROOT, "kicad", "steno.kicad_pcb"))
ap.add_argument("--out", default=os.path.join(ROOT, "kicad", "renders", "outline.png"))
a = ap.parse_args()
txt = open(a.pcb).read()
layout = json.load(open(os.path.join(ROOT, "layout.json")))
edges = []                                     # (kind, start, mid or None, end), sheet mm
for m in re.finditer(r'\(gr_(line|arc)\s+\(start ([-\d.]+) ([-\d.]+)\)\s+(?:\(mid ([-\d.]+) ([-\d.]+)\)\s+)?'
                     r'\(end ([-\d.]+) ([-\d.]+)\)((?:(?!\(gr_).)*?)\(layer "Edge\.Cuts"\)', txt, re.S):
    if "(gr_" in m.group(8):
        continue
    f = lambda i: float(m.group(i))
    edges.append((m.group(1), (f(2), f(3)), (f(4), f(5)) if m.group(1) == "arc" else None, (f(6), f(7))))
assert edges, "no Edge.Cuts lines/arcs"


def flat(e, step=0.1):
    """polyline of an edge; arcs through their 3 points.  Returns (points, centre, radius)"""
    kind, a, mid, b = e
    if kind == "line":
        return [a, b], None, None
    (ax, ay), (bx, by), (cx, cy) = a, mid, b
    d = 2 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by))
    ux = ((ax * ax + ay * ay) * (by - cy) + (bx * bx + by * by) * (cy - ay) + (cx * cx + cy * cy) * (ay - by)) / d
    uy = ((ax * ax + ay * ay) * (cx - bx) + (bx * bx + by * by) * (ax - cx) + (cx * cx + cy * cy) * (bx - ax)) / d
    r = math.hypot(ax - ux, ay - uy)
    a0, am = math.atan2(ay - uy, ax - ux), math.atan2(by - uy, bx - ux)
    sw = 2 * ((am - a0 + math.pi) % (2 * math.pi) - math.pi)
    n = max(2, int(abs(sw) * r / step))
    return [(ux + r * math.cos(a0 + sw * i / n), uy + r * math.sin(a0 + sw * i / n)) for i in range(n + 1)], (ux, uy), r


FLAT = [flat(e) for e in edges]
x0 = min(p[0] for f in FLAT for p in f[0])
y0 = min(p[1] for f in FLAT for p in f[0])
# key-area origin: the U1 sensor footprint sits on key 1's centre
k1 = sorted(layout["keys"], key=lambda k: (k["row"], k["x"], k["y"]))[0]
i = txt.index('(property "Reference" "U1"')
m = re.search(r'\(at ([-\d.]+) ([-\d.]+)', txt[txt.rindex("(footprint", 0, i):i])
kx0, ky0 = float(m.group(1)) - k1["x"], float(m.group(2)) - k1["y"]
holes = [(float(h.group(1)) - kx0, float(h.group(2)) - ky0) for h in re.finditer(
    r'\(footprint "steno_fp:Standoff_M2".*?\(at ([-\d.]+) ([-\d.]+)', txt, re.S)]

fig, ax = plt.subplots(figsize=(13, 8.2), dpi=150)
for k in layout["keys"]:
    r, h = math.radians(k["rot"]), layout["keycap"] / 2
    pts = [(k["x"] + sx * h * math.cos(r) - sy * h * math.sin(r), k["y"] + sx * h * math.sin(r) + sy * h * math.cos(r))
           for sx, sy in ((-1, -1), (1, -1), (1, 1), (-1, 1), (-1, -1))]
    ax.fill(*zip(*pts), color="#d9d9d9", ec="#7a7a7a", lw=0.5)
    ax.text(k["x"], k["y"], k["id"], ha="center", va="center", fontsize=5, color="#555")
pts = set()
for e, (poly, c, r) in zip(edges, FLAT):
    ax.plot([p[0] - kx0 for p in poly], [p[1] - ky0 for p in poly], color="#c0392b", lw=1.6)
    if e[0] == "line":
        for p in poly:
            pts.add((round(p[0] - kx0, 2), round(p[1] - ky0, 2)))
    else:
        m = poly[len(poly) // 2]
        ax.annotate("R%g" % round(r, 2), (m[0] - kx0, m[1] - ky0), fontsize=5, color="#8e44ad",
                    xytext=(2, 3), textcoords="offset points")
for px, py in sorted(pts):
    ax.plot(px, py, "o", color="#c0392b", ms=2.5)
    ax.annotate("(%.1f, %.1f)" % (px, py), (px, py), fontsize=5, color="#c0392b",
                xytext=(4, 6 if py < 50 else -10), textcoords="offset points")
for hx, hy in holes:
    ax.add_patch(plt.Circle((hx, hy), 1.1, fill=False, color="#2c3e50", lw=0.8))
W = max(p[0] for f in FLAT for p in f[0]) - x0
H = max(p[1] for f in FLAT for p in f[0]) - y0
ax.axhline(0, color="#999", lw=0.5, ls="--")
ax.text(-1, -0.8, "key-area top line (y 0); back strip above", fontsize=6, color="#777")
ax.set_title("Board outline %.1f x %.1f mm (red; arcs with their radius), keycaps %g mm at %g mm pitch (grey), "
             "M2 standoffs (circles); key-area mm" % (W, H, layout["keycap"], layout["pitch"]), fontsize=9)
ax.set_aspect("equal"); ax.invert_yaxis()
ax.set_xlim(x0 - kx0 - 5, x0 - kx0 + W + 5); ax.set_ylim(y0 - ky0 + H + 5, y0 - ky0 - 5)
ax.tick_params(labelsize=6); ax.grid(True, lw=0.2)
os.makedirs(os.path.dirname(a.out), exist_ok=True)
fig.tight_layout(); fig.savefig(a.out, metadata={"Software": None})   # no matplotlib version/date in the PNG: reproducible bytes
print("wrote", a.out, "outline %.1f x %.1f mm, %d edges (%d arcs), %d holes"
      % (W, H, len(edges), sum(e[0] == "arc" for e in edges), len(holes)))
