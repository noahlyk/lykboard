#!/usr/bin/env python3
"""Check the standoff / support holes of the PCB and the plate against everything else.

    python3 tools/check_standoffs.py [--suggest]      # exit 1 on a violation

For every hole in generate.py's STANDOFFS (key-area mm, read with `ast`, generate.py is not run):
  - web to the nearest plate opening (14 mm square key cut-outs, rotated like the keys) >= MIN_WEB
  - clear of every footprint courtyard on the PCB (sensors, passives, muxes, MCU, connector ...)
    by at least PART_MARGIN, except the switch footprints (their placeholder courtyards
    overlap the webs by design) and the other standoffs; so also clear of switch pegs
  - clear of the board edge by at least EDGE_MARGIN
  - spacing: nearest-neighbour distance <= MAX_SPACING, and every key centre within MAX_KEY_REACH
With --suggest it prints candidate positions on the webs between key openings that pass the
first three checks (what the placement search used).
Reads kicad/steno.kicad_pcb with pcbnew (delete the *.lck file afterwards).
"""
import ast, json, math, os, sys
import pcbnew
from pcbnew import FromMM as mm, VECTOR2I

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
PCB = os.environ.get("STENO_PCB", os.path.join(ROOT, "kicad", "steno.kicad_pcb"))
MIN_WEB = 1.3            # mm of plate left between a hole and a key opening (plate.py HOLE_WEB)
PART_MARGIN = 0.5        # mm between the hole edge and any part courtyard
EDGE_MARGIN = 1.5        # mm between the hole edge and the board edge
MAX_SPACING = 50.0       # mm nearest-neighbour spacing
MAX_KEY_REACH = 36.0     # mm from any key centre to the nearest hole


def generate_params(names):
    tree = ast.parse(open(os.path.join(HERE, "generate.py")).read())
    out = {}

    def lit(v):
        if isinstance(v, ast.Call) and isinstance(v.func, ast.Name) and v.func.id == "dict" and not v.args:
            return {kw.arg: ast.literal_eval(kw.value) for kw in v.keywords}
        return ast.literal_eval(v)
    for node in tree.body:
        if not isinstance(node, ast.Assign):
            continue
        for tgt in node.targets:
            if isinstance(tgt, ast.Name) and tgt.id in names:
                out[tgt.id] = lit(node.value)
            elif isinstance(tgt, ast.Tuple) and isinstance(node.value, ast.Tuple):
                for t, v in zip(tgt.elts, node.value.elts):
                    if isinstance(t, ast.Name) and t.id in names:
                        out[t.id] = lit(v)
    assert not (set(names) - set(out)), set(names) - set(out)
    return out


G = generate_params(["RIM", "BACK_DEPTH", "SWITCH", "STANDOFFS", "STANDOFF_DRILL", "BX0", "BY0"])
layout = json.load(open(os.path.join(ROOT, "layout.json")))
KEYS = layout["keys"]
KA_W, KA_H = layout["keyArea"]["width"], layout["keyArea"]["height"]
OPEN = G["SWITCH"]["plate_opening"] / 2


def web(x, y, r):
    """distance from the hole edge to the nearest plate opening"""
    best = 1e9
    for k in KEYS:
        a = math.radians(k["rot"])
        dx, dy = x - k["x"], y - k["y"]
        lx, ly = dx * math.cos(a) + dy * math.sin(a), -dx * math.sin(a) + dy * math.cos(a)
        d = math.hypot(max(abs(lx) - OPEN, 0), max(abs(ly) - OPEN, 0)) if (abs(lx) > OPEN or abs(ly) > OPEN) else 0.0
        best = min(best, d)
    return best - r


board = pcbnew.LoadBoard(PCB)
KX0 = pcbnew.ToMM(board.GetBoardEdgesBoundingBox().GetLeft()) + G["RIM"]
KY0 = pcbnew.ToMM(board.GetBoardEdgesBoundingBox().GetTop()) + G["BACK_DEPTH"]
_ol = pcbnew.SHAPE_POLY_SET()                    # the outline (lines and arcs; arcs flattened by pcbnew)
assert board.GetBoardPolygonOutlines(_ol, True) and _ol.OutlineCount() == 1, "board outline is not one closed polygon"
_ch = _ol.Outline(0)
_pts = [(pcbnew.ToMM(_ch.CPoint(i).x) - KX0, pcbnew.ToMM(_ch.CPoint(i).y) - KY0) for i in range(_ch.PointCount())]
EDGES = list(zip(_pts, _pts[1:] + _pts[:1]))


def edge(x, y, r):
    """distance from the hole edge to the board outline; negative if the hole centre is outside the board"""
    best, inside = 1e9, False
    for (x1, y1), (x2, y2) in EDGES:
        L2 = (x2 - x1) ** 2 + (y2 - y1) ** 2
        t = 0.0 if L2 == 0 else max(0.0, min(1.0, ((x - x1) * (x2 - x1) + (y - y1) * (y2 - y1)) / L2))
        best = min(best, math.hypot(x - x1 - t * (x2 - x1), y - y1 - t * (y2 - y1)))
        if (y1 > y) != (y2 > y) and x < x1 + (y - y1) * (x2 - x1) / (y2 - y1):
            inside = not inside
    return (best if inside else -best) - r
COURTYARDS = []
for f in board.GetFootprints():
    ref = f.GetReference()
    nick = str(f.GetFPID().GetLibItemName())
    if nick.startswith("SW_PLACEHOLDER") or nick.startswith("Standoff"):
        continue
    for layer in (pcbnew.F_CrtYd, pcbnew.B_CrtYd):
        c = f.GetCourtyard(layer)
        if c.OutlineCount():
            COURTYARDS.append((ref, c))
PEGS = []                                       # switch mounting holes (key-area coords, radius)
for f in board.GetFootprints():
    if str(f.GetFPID().GetLibItemName()).startswith("SW_PLACEHOLDER"):
        for p in f.Pads():
            if p.HasHole():
                pos = p.GetPosition()
                PEGS.append((pcbnew.ToMM(pos.x) - KX0, pcbnew.ToMM(pos.y) - KY0, pcbnew.ToMM(p.GetDrillSize().x) / 2))


def part_clear(x, y, r):
    """name of the first part whose courtyard is closer than PART_MARGIN to the hole edge, else None"""
    pt = VECTOR2I(mm(KX0 + x), mm(KY0 + y))
    for ref, c in COURTYARDS:
        if c.Collide(pt, mm(r + PART_MARGIN)):
            return ref
    for px, py, pr in PEGS:
        if math.hypot(px - x, py - y) < pr + r + 0.5:
            return "peg"
    return None


def ok(x, y, r):
    return web(x, y, r) >= MIN_WEB and edge(x, y, r) >= EDGE_MARGIN and part_clear(x, y, r) is None


if __name__ == "__main__":
    r = G["STANDOFF_DRILL"] / 2
    if "--suggest" in sys.argv:
        cands = []
        for xi in range(0, int((KA_W + 2 * G["RIM"]) / 0.5) + 1):
            for yi in range(0, int((KA_H + G["BACK_DEPTH"] + 20) / 0.5) + 1):
                x, y = xi * 0.5 - 1.0, yi * 0.5 - G["BACK_DEPTH"]
                if ok(x, y, r):
                    cands.append((x, y))
        json.dump(cands, open(os.path.join(os.makedirs(os.path.expanduser("~/.cache/steno-scratch"), exist_ok=True) or os.path.expanduser("~/.cache/steno-scratch"), "standoff-cands.json"), "w"))
        print(len(cands), "candidate points")
        sys.exit(0)
    H = G["STANDOFFS"]
    bad = 0
    print("%d holes, drill %.2f mm" % (len(H), G["STANDOFF_DRILL"]))
    for x, y in H:
        w, e, p = web(x, y, r), edge(x, y, r), part_clear(x, y, r)
        flag = []
        if w < MIN_WEB:
            flag.append("web %.2f < %.2f" % (w, MIN_WEB))
        if e < EDGE_MARGIN:
            flag.append("edge %.2f" % e)
        if p:
            flag.append("part " + p)
        print("  (%.2f, %.2f) web %.2f edge %.2f %s" % (x, y, w, e, "; ".join(flag) or "ok"))
        bad += bool(flag)
    nn = [min(math.hypot(a[0] - b[0], a[1] - b[1]) for b in H if b is not a) for a in H]
    reach = max(min(math.hypot(k["x"] - h[0], k["y"] - h[1]) for h in H) for k in KEYS)
    print("nearest-neighbour spacing: min %.1f max %.1f mm (limit %.0f); farthest key centre to a hole %.1f mm (limit %.0f)"
          % (min(nn), max(nn), MAX_SPACING, reach, MAX_KEY_REACH))
    bad += (max(nn) > MAX_SPACING) + (reach > MAX_KEY_REACH)
    print("violations:", bad)
    sys.exit(1 if bad else 0)
