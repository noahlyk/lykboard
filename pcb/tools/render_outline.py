#!/usr/bin/env python3
"""Top-down drawing of the board outline with the key positions: kicad/renders/outline.png.

    python3 tools/render_outline.py [--pcb kicad/steno.kicad_pcb] [--out kicad/renders/outline.png]

Reads the Edge.Cuts segments from the PCB (text, no pcbnew) and the keys from layout.json; draws the
keycaps (layout.json `keycap`, tilted thumbs), the outline with its corner coordinates (key-area mm: x right from the left
key edge, y down from the top key edge; negative y = the back strip), the standoff holes and the size.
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
segs = [tuple(map(float, m.groups())) for m in re.finditer(
    r'\(gr_line\s*\(start ([-\d.]+) ([-\d.]+)\)\s*\(end ([-\d.]+) ([-\d.]+)\).*?\(layer "Edge\.Cuts"\)', txt, re.S)]
assert segs, "no Edge.Cuts lines"
x0 = min(min(s[0], s[2]) for s in segs)
y0 = min(min(s[1], s[3]) for s in segs)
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
for sx, sy, ex, ey in segs:
    ax.plot([sx - kx0, ex - kx0], [sy - ky0, ey - ky0], color="#c0392b", lw=1.6)
    pts.add((round(sx - kx0, 2), round(sy - ky0, 2)))
for px, py in sorted(pts):
    ax.plot(px, py, "o", color="#c0392b", ms=3)
    ax.annotate("(%.1f, %.1f)" % (px, py), (px, py), fontsize=6, color="#c0392b",
                xytext=(4, 6 if py < 50 else -10), textcoords="offset points")
for hx, hy in holes:
    ax.add_patch(plt.Circle((hx, hy), 1.1, fill=False, color="#2c3e50", lw=0.8))
W = max(max(s[0], s[2]) for s in segs) - x0
H = max(max(s[1], s[3]) for s in segs) - y0
ax.axhline(0, color="#999", lw=0.5, ls="--")
ax.text(-1, -0.8, "key-area top line (y 0); back strip above", fontsize=6, color="#777")
ax.set_title("Board outline %.1f x %.1f mm (red), keycaps %g mm at %g mm pitch (grey), M2 standoffs (circles); "
             "key-area mm" % (W, H, layout["keycap"], layout["pitch"]), fontsize=9)
ax.set_aspect("equal"); ax.invert_yaxis()
ax.set_xlim(x0 - kx0 - 5, x0 - kx0 + W + 5); ax.set_ylim(y0 - ky0 + H + 5, y0 - ky0 - 5)
ax.tick_params(labelsize=6); ax.grid(True, lw=0.2)
os.makedirs(os.path.dirname(a.out), exist_ok=True)
fig.tight_layout(); fig.savefig(a.out)
print("wrote", a.out, "outline %.1f x %.1f mm, %d edges, %d holes" % (W, H, len(segs), len(holes)))
