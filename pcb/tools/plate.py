#!/usr/bin/env python3
"""Generate the top (switch) plate as its own KiCad board: kicad/plate.kicad_pcb + plate.kicad_pro.

Run with the system python (KiCad 10 `pcbnew`):   nice -n 10 python3 tools/plate.py

Sources (nothing retyped by hand):
  - switch positions and rotations: layout.json (rotation clockwise-positive on screen, y down)
  - key-area origin and outline size: BX0/BY0/RIM/BACK_DEPTH read from tools/generate.py with `ast`
    (not imported, so generate.py does not run); board = key area + RIM front/sides + back strip
  - board outline (Edge.Cuts) and standoff holes (Standoff_M2 footprints, position + drill):
    read from kicad/steno.kicad_pcb as text (no pcbnew.LoadBoard: no lock files on the main board)
  Cross-checks: outline vs generate.py's BOARD_W/BOARD_H, holes vs generate.py's STANDOFFS, and
  every plate cut-out centre/rotation vs the switch footprints in steno.kicad_pcb.  Any mismatch
  aborts, so the plate cannot silently drift from the PCB.

How it is ordered (black FR4 plate, 1.2 mm, "PCB with no copper"):
  - 2-layer board (KiCad's minimum), F.Cu and B.Cu stay EMPTY: the copper gerbers are blank, so
    the fab etches all copper away and the plate is bare FR4 under mask.  Order as 2-layer,
    1.2 mm, FR4, black solder mask, white silk (none used), any finish (no exposed copper).
  - No mask openings: black mask covers both sides completely.
  - Switch cut-outs and the outline are on Edge.Cuts (routed/milled); standoff holes are NPTH
    pads, so they go to the drill file.  Note to the fab: "switch plate, no copper, no
    electrical test needed".
  - Mill radius: internal corners of milled cut-outs get the router bit radius anyway (often
    0.5 mm at budget fabs, UNVERIFIED per fab), so CUTOUT_CORNER_R should be >= that.
"""
import ast
import json
import math
import os
import re

import pcbnew
from pcbnew import VECTOR2I

pcbnew.KIID.SeedGenerator(0x57E40)    # fixed seed: every item gets the same UUID on every run, so the file is byte-identical

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
OUT = os.environ.get("STENO_OUT", os.path.join(ROOT, "kicad"))
MAIN_PCB = os.path.join(ROOT, "kicad", "steno.kicad_pcb")

# ================================================================ PARAMETERS
# PLACEHOLDER: 14.0 mm square switch opening is a secondary source (research notes); the Gateron LP
# Magnetic Jade drawing is not available yet.  Change it here only.
CUTOUT = 14.0                     # mm, square switch opening
CUTOUT_CORNER_R = 0.5             # mm, corner relief radius of each opening (>= fab mill radius)
PLATE_THICKNESS = 1.2             # mm FR4
MIN_WEB = 1.0                     # mm, abort if two openings (or an opening and the edge) get closer
HOLE_WEB = 1.3                    # mm, plate left between a standoff hole and an opening (pitch - 14 mm web, 2.2 mm hole)
EDGE_WIDTH = 0.1                  # Edge.Cuts line width (drawing only)
COPPER_FINISH = "None"            # no exposed copper


def mm(v):
    return pcbnew.FromMM(v)


# ================================================================ INPUTS
def generate_params(names):
    """Literal top-level assignments from generate.py, without running it."""
    tree = ast.parse(open(os.path.join(HERE, "generate.py")).read())
    found = {}

    def lit(v):
        if isinstance(v, ast.Call) and isinstance(v.func, ast.Name) and v.func.id == "dict" and not v.args:
            return {kw.arg: ast.literal_eval(kw.value) for kw in v.keywords}
        return ast.literal_eval(v)

    for node in tree.body:
        if not isinstance(node, ast.Assign):
            continue
        for tgt in node.targets:
            if isinstance(tgt, ast.Name) and tgt.id in names:
                found[tgt.id] = lit(node.value)
            elif isinstance(tgt, ast.Tuple) and isinstance(node.value, ast.Tuple):
                for t, v in zip(tgt.elts, node.value.elts):
                    if isinstance(t, ast.Name) and t.id in names:
                        found[t.id] = lit(v)
    missing = set(names) - set(found)
    assert not missing, "generate.py parameters not found: %s" % sorted(missing)
    return found


def main_board():
    """Edge.Cuts lines/arcs, standoff holes and switch placements from steno.kicad_pcb (text)."""
    txt = open(MAIN_PCB).read()
    edges = []
    for m in re.finditer(r'\(gr_(line|arc)\s+\(start ([-\d.]+) ([-\d.]+)\)\s+(?:\(mid ([-\d.]+) ([-\d.]+)\)\s+)?'
                         r'\(end ([-\d.]+) ([-\d.]+)\)((?:(?!\(gr_).)*?)\(layer "Edge\.Cuts"\)', txt, re.S):
        kind = m.group(1)
        if "(gr_" in m.group(8):       # matched across into another item: not an Edge.Cuts shape
            continue
        f = lambda i: float(m.group(i))
        edges.append((kind, (f(2), f(3)), (f(4), f(5)) if kind == "arc" else None, (f(6), f(7))))
    assert not re.search(r'\(gr_(rect|circle|poly|curve)[^()]*(\([^()]*\)[^()]*)*\(layer "Edge\.Cuts"\)', txt), \
        "steno.kicad_pcb has Edge.Cuts shapes other than lines/arcs: extend plate.py"
    holes, switches = [], []
    for m in re.finditer(r'\(footprint "steno_fp:(Standoff_M2|SW_PLACEHOLDER_GateronLP_Magnetic)"'
                         r'.*?\(at ([-\d.]+) ([-\d.]+)(?: ([-\d.]+))?\)', txt, re.S):
        x, y, a = float(m.group(2)), float(m.group(3)), float(m.group(4) or 0)
        if m.group(1).startswith("Standoff"):
            body = txt[m.end():txt.find('(footprint "', m.end())]
            d = re.search(r'\(drill ([-\d.]+)\)', body)
            holes.append((x, y, float(d.group(1))))
        else:
            switches.append((x, y, a))
    return edges, sorted(holes), switches


G = generate_params(["BX0", "BY0", "RIM", "BACK_DEPTH", "STANDOFFS", "STANDOFF_DRILL", "SWITCH"])
layout = json.load(open(os.path.join(ROOT, "layout.json")))
G["BOARD_W"] = layout["keyArea"]["width"] + 2 * G["RIM"]          # sides are straight; the front follows the keys
KEYS = layout["keys"]
assert len(KEYS) == layout["count"]
KX0 = G["BX0"] + G["RIM"]
KY0 = G["BY0"] + G["BACK_DEPTH"]
EDGES, HOLES, SWITCHES = main_board()                 # the PCB outline (cross-checks only)
_po = json.load(open(os.path.join(ROOT, "kicad", "plate-outline.json")))      # the plate's own outline = case outer outline
PLATE_EDGES = [(e[0], (KX0 + e[1][0], KY0 + e[1][1]), (KX0 + e[2][0], KY0 + e[2][1]) if e[0] == "arc" else None,
                (KX0 + e[-1][0], KY0 + e[-1][1])) for e in _po["edges"]]
# arcs are stored as [kind, start, mid, end]; lines as [kind, start, end]
PLATE_EDGES = [(e[0], (KX0 + e[1][0], KY0 + e[1][1]), (KX0 + e[2][0], KY0 + e[2][1]) if e[0] == "arc" else None,
                (KX0 + e[3 if e[0] == "arc" else 2][0], KY0 + e[3 if e[0] == "arc" else 2][1])) for e in _po["edges"]]

# ---- cross-checks against generate.py and the main PCB
xs = [p[0] for e in EDGES for p in (e[1], e[3])]
ys = [p[1] for e in EDGES for p in (e[1], e[3])]
assert EDGES, "no Edge.Cuts outline found in steno.kicad_pcb"
assert all(abs(a - b) < 1e-3 for a, b in zip((min(xs), min(ys), max(xs)),
                                             (G["BX0"], G["BY0"], G["BX0"] + G["BOARD_W"]))), "outline != generate.py"
want = sorted((round(KX0 + x, 3), round(KY0 + y, 3), G["STANDOFF_DRILL"]) for x, y in G["STANDOFFS"])
assert [tuple(round(v, 3) for v in h) for h in HOLES] == want, ("standoffs != generate.py", HOLES, want)
if abs(G["SWITCH"]["plate_opening"] - CUTOUT) > 1e-9:
    print("NOTE: CUTOUT %.2f differs from generate.py SWITCH plate_opening %.2f"
          % (CUTOUT, G["SWITCH"]["plate_opening"]))


def key_centre(k):
    return KX0 + k["x"], KY0 + k["y"]


placed = {(round(x, 3), round(y, 3), round(a, 3) % 360) for x, y, a in SWITCHES}
for k in KEYS:
    cx, cy = key_centre(k)
    tag = (round(cx, 3), round(cy, 3), round(-k["rot"], 3) % 360)   # pcbnew CCW = -layout CW
    assert tag in placed, ("key not on the main PCB", k["id"], tag)
assert len(SWITCHES) == len(KEYS), (len(SWITCHES), len(KEYS))


# ================================================================ GEOMETRY
def cutout_outline(k):
    """Rounded square around the key centre, rotated by the layout's clockwise angle (y down:
    the usual rotation matrix with +rot turns clockwise on screen, same as footprint angle -rot).
    Returns [(kind, pts)] with kind 'line' (start, end) or 'arc' (start, mid, end)."""
    cx, cy = key_centre(k)
    a = math.radians(k["rot"])
    ca, sa = math.cos(a), math.sin(a)

    def T(lx, ly):
        return (cx + lx * ca - ly * sa, cy + lx * sa + ly * ca)

    h, r = CUTOUT / 2, CUTOUT_CORNER_R
    assert 0 <= r < h
    # corners clockwise on screen from top right; for each: (arc start, arc end) in local coords
    # (arc start lies on the edge coming in, arc end on the edge going out)
    corner_list = [((1, -1), (h - r, -h), (h, -h + r)),
                   ((1, 1), (h, h - r), (h - r, h)),
                   ((-1, 1), (-h + r, h), (-h, h - r)),
                   ((-1, -1), (-h, -h + r), (-h + r, -h))]
    out = []
    for i, ((sx, sy), p0, p1) in enumerate(corner_list):
        if r > 0:
            mid = (sx * (h - r + r / math.sqrt(2)), sy * (h - r + r / math.sqrt(2)))
            out.append(("arc", (T(*p0), T(*mid), T(*p1))))
        nxt = corner_list[(i + 1) % 4][1]                  # next corner's arc start
        out.append(("line", (T(*p1), T(*nxt))))
    return out


def corners(k):
    """Sharp-corner square polygon (for spacing checks; rounding only adds clearance)."""
    cx, cy = key_centre(k)
    a = math.radians(k["rot"])
    h = CUTOUT / 2
    return [(cx + lx * math.cos(a) - ly * math.sin(a), cy + lx * math.sin(a) + ly * math.cos(a))
            for lx, ly in ((-h, -h), (h, -h), (h, h), (-h, h))]


def seg_dist(p, a, b):
    ax, ay, bx, by = a[0], a[1], b[0], b[1]
    dx, dy = bx - ax, by - ay
    t = max(0.0, min(1.0, ((p[0] - ax) * dx + (p[1] - ay) * dy) / (dx * dx + dy * dy)))
    return math.hypot(p[0] - ax - t * dx, p[1] - ay - t * dy)


def poly_dist(P, Q):
    """Distance between two non-overlapping convex polygons (overlap is caught separately by
    the centre-in-polygon test below)."""
    d = float("inf")
    for A, B in ((P, Q), (Q, P)):
        for p in A:
            for i in range(len(B)):
                d = min(d, seg_dist(p, B[i], B[(i + 1) % len(B)]))
    return d


def inside(p, poly):
    s = [((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])) for a, b in
         zip(poly, poly[1:] + poly[:1])]
    return all(v >= 0 for v in s) or all(v <= 0 for v in s)


polys = [corners(k) for k in KEYS]
web = float("inf")
for i in range(len(polys)):
    for j in range(i + 1, len(polys)):
        assert not any(inside(p, polys[j]) for p in polys[i]) and \
            not any(inside(p, polys[i]) for p in polys[j]), ("openings overlap", KEYS[i]["id"], KEYS[j]["id"])
        web = min(web, poly_dist(polys[i], polys[j]))
hole_gap = min(poly_dist(P, [(hx + hd / 2 * math.cos(t * math.pi / 18), hy + hd / 2 * math.sin(t * math.pi / 18))
                             for t in range(36)]) for P in polys for hx, hy, hd in HOLES)


def flat(kind, a, mid, b, step=0.2):
    """an Edge.Cuts line / arc as a polyline (arcs: 3-point circle, `step` mm chords)"""
    if kind == "line":
        return [a, b]
    (ax, ay), (bx, by), (cx, cy) = a, mid, b
    d = 2 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by))
    ux = ((ax * ax + ay * ay) * (by - cy) + (bx * bx + by * by) * (cy - ay) + (cx * cx + cy * cy) * (ay - by)) / d
    uy = ((ax * ax + ay * ay) * (cx - bx) + (bx * bx + by * by) * (ax - cx) + (cx * cx + cy * cy) * (bx - ax)) / d
    r = math.hypot(ax - ux, ay - uy)
    a0, am = math.atan2(ay - uy, ax - ux), math.atan2(by - uy, bx - ux)
    sw = 2 * ((am - a0 + math.pi) % (2 * math.pi) - math.pi)
    n = max(2, int(abs(sw) * r / step))
    return [(ux + r * math.cos(a0 + sw * i / n), uy + r * math.sin(a0 + sw * i / n)) for i in range(n + 1)]


OUTLINE_SEGS = [(p, q) for e in PLATE_EDGES for f in [flat(*e)] for p, q in zip(f, f[1:])]
# opening to the real outline (lines and arcs): the minimum between two polylines lies at a vertex of one of them
edge_gap = min(min(seg_dist(p, a, b) for P in polys for p in P for a, b in OUTLINE_SEGS),
               min(seg_dist(a, P[i], P[(i + 1) % 4]) for P in polys for a, _ in OUTLINE_SEGS for i in range(4)))
assert min(web, edge_gap) >= MIN_WEB and hole_gap >= HOLE_WEB, ("plate web too thin", web, hole_gap, edge_gap)

# ================================================================ BOARD
board = pcbnew.BOARD()
board.SetCopperLayerCount(2)


def shape(kind, pts):
    s = pcbnew.PCB_SHAPE(board)
    if kind == "line":
        s.SetShape(pcbnew.SHAPE_T_SEGMENT)
        s.SetStart(VECTOR2I(mm(pts[0][0]), mm(pts[0][1])))
        s.SetEnd(VECTOR2I(mm(pts[1][0]), mm(pts[1][1])))
    else:
        s.SetShape(pcbnew.SHAPE_T_ARC)
        s.SetArcGeometry(*(VECTOR2I(mm(x), mm(y)) for x, y in pts))
    s.SetLayer(pcbnew.Edge_Cuts)
    s.SetWidth(mm(EDGE_WIDTH))
    board.Add(s)


for kind, a, mid, b in PLATE_EDGES:                   # the plate outline: PCB outline grown by the case gap + wall
    shape("line", (a, b)) if kind == "line" else shape("arc", (a, mid, b))
for k in KEYS:
    for kind, pts in cutout_outline(k):
        shape(kind, pts)

# ---- case-wall guide on the UNDERSIDE (B.SilkS, white): the plate lies on the 2.0 mm case wall.  The line is the wall's INNER face
# (plate outline shrunk by the wall thickness); the wall is outside it.  Aim a glue bead just inside the line (on the plate, next
# to the wall's inner face, not on the seam).  Mirrored text because the layer is seen from below.
WALL = _po["case_wall"]
_pts = []
for kind_, a_, mid_, b_ in PLATE_EDGES:
    f_ = flat(kind_, a_, mid_, b_)
    _pts += f_[:-1]
_ps = pcbnew.SHAPE_POLY_SET()
_ps.NewOutline()
for x_, y_ in _pts:
    _ps.Append(mm(x_), mm(y_))
_ps.Inflate(-mm(WALL), pcbnew.CORNER_STRATEGY_ROUND_ALL_CORNERS, mm(0.02))
_ol = _ps.Outline(0)
for i_ in range(_ol.PointCount()):
    p_, q_ = _ol.CPoint(i_), _ol.CPoint((i_ + 1) % _ol.PointCount())
    g_ = pcbnew.PCB_SHAPE(board)
    g_.SetShape(pcbnew.SHAPE_T_SEGMENT)
    g_.SetStart(p_); g_.SetEnd(q_)
    g_.SetLayer(pcbnew.B_SilkS); g_.SetWidth(mm(0.2))
    board.Add(g_)
_xmin = min(x_ for x_, _ in _pts); _xmax = max(x_ for x_, _ in _pts); _ymin = min(y_ for _, y_ in _pts)
for tx_, label_ in ((_xmin + 0.5 * (_xmax - _xmin), "CASE WALL OUTSIDE LINE - GLUE INSIDE"),):
    t_ = pcbnew.PCB_TEXT(board)
    t_.SetText(label_)
    t_.SetLayer(pcbnew.B_SilkS)
    t_.SetMirrored(True)
    t_.SetHorizJustify(pcbnew.GR_TEXT_H_ALIGN_CENTER)
    t_.SetTextSize(VECTOR2I(mm(1.0), mm(1.0))); t_.SetTextThickness(mm(0.15))
    t_.SetPosition(VECTOR2I(mm(tx_), mm(_ymin + WALL / 2)))
    board.Add(t_)


def standoff(ref, d):
    fp = pcbnew.FOOTPRINT(board)
    fp.SetFPID(pcbnew.LIB_ID("", "Standoff_Hole"))   # no library: board-local footprint
    fp.SetReference(ref); fp.SetValue("standoff hole %.2f mm" % d)
    fp.Reference().SetVisible(False); fp.Value().SetVisible(False)
    pad = pcbnew.PAD(fp)
    pad.SetAttribute(pcbnew.PAD_ATTRIB_NPTH); pad.SetShape(pcbnew.PAD_SHAPE_CIRCLE)
    pad.SetSize(VECTOR2I(mm(d), mm(d))); pad.SetDrillSize(VECTOR2I(mm(d), mm(d)))
    fp.Add(pad)
    return fp


for i, (hx, hy, hd) in enumerate(HOLES):
    fp = standoff("H%d" % (i + 1), hd)
    board.Add(fp)
    fp.SetPosition(VECTOR2I(mm(hx), mm(hy)))

ds = board.GetDesignSettings()
ds.SetBoardThickness(mm(PLATE_THICKNESS))
os.makedirs(OUT, exist_ok=True)
pcb_path = os.path.join(OUT, "plate.kicad_pcb")
board.Save(pcb_path)

# Stackup with black mask both sides (python cannot edit the stackup list; patched as text, as
# generate.py does).  Copper layers are listed because KiCad needs them; they carry nothing.
CU = 0.035
MASK = 0.01524
core = PLATE_THICKNESS - 2 * CU - 2 * MASK
stackup = ('(stackup'
           ' (layer "F.SilkS" (type "Top Silk Screen") (color "White"))'
           ' (layer "F.Paste" (type "Top Solder Paste"))'
           ' (layer "F.Mask" (type "Top Solder Mask") (color "Black") (thickness %g))'
           ' (layer "F.Cu" (type "copper") (thickness %g))'
           ' (layer "dielectric 1" (type "core") (thickness %g) (material "FR4") (epsilon_r 4.5) (loss_tangent 0.02))'
           ' (layer "B.Cu" (type "copper") (thickness %g))'
           ' (layer "B.Mask" (type "Bottom Solder Mask") (color "Black") (thickness %g))'
           ' (layer "B.Paste" (type "Bottom Solder Paste"))'
           ' (layer "B.SilkS" (type "Bottom Silk Screen") (color "White"))'
           ' (copper_finish "%s") (dielectric_constraints no))'
           % (MASK, CU, core, CU, MASK, COPPER_FINISH))
txt = open(pcb_path).read()
if "(stackup" in txt:
    txt = re.sub(r"\(stackup.*?\n\t\t\)\n", stackup + "\n", txt, count=1, flags=re.S)
else:
    txt = txt.replace("(setup", "(setup\n\t\t" + stackup, 1)
open(pcb_path, "w").write(txt)

pro = {"board": {"design_settings": {"defaults": {}, "rules": {}}},
       "meta": {"filename": "plate.kicad_pro", "version": 3},
       "net_settings": {"classes": [{"name": "Default"}], "meta": {"version": 4}},
       "text_variables": {"PLATE_NOTE": "black FR4 1.2 mm, no copper, black mask both sides"}}
json.dump(pro, open(os.path.join(OUT, "plate.kicad_pro"), "w"), indent=2)

print("wrote %s: %d openings %.2f mm (r %.2f), %d standoff holes, outline %d edges, "
      "min web %.2f mm, opening-hole %.2f mm, opening-edge %.2f mm"
      % (pcb_path, len(KEYS), CUTOUT, CUTOUT_CORNER_R, len(HOLES), len(EDGES), web, hole_gap, edge_gap))
