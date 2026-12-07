#!/usr/bin/env python3
"""Check that the board edge keeps the same margin to the keycaps everywhere (front, sides, thumb edges).

    python3 tools/check_outline.py [--pcb kicad/steno.kicad_pcb] [--step 0.05]      # exit 1 on a failure

Reads the Edge.Cuts lines and arcs from the PCB (text, no pcbnew) and the caps from layout.json (`keycap` squares,
thumbs rotated), samples the edge every --step mm and measures each sample's distance to the nearest cap.  The back
strip (key-area y < (pitch - keycap) / 2, i.e. behind the first cap row: the back edge and the sides beside the strip)
is excluded.  Concave fillets (arcs whose centre lies outside the board, generate.py EDGE_FILLET) are reported apart:
a fillet of radius f in a corner of opening angle a adds up to f (1 - sin(a / 2)) to the margin there, which no
router bit avoids.  Pass: max - min <= TOL on everything but the fillets, fillets never closer to a cap than that
minimum, fillet radius >= EDGE_FILLET.
"""
import argparse, ast, json, math, os, re, sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
TOL = 0.25                                   # mm, allowed spread of the margin outside the fillets
ap = argparse.ArgumentParser()
ap.add_argument("--pcb", default=os.path.join(ROOT, "kicad", "steno.kicad_pcb"))
ap.add_argument("--step", type=float, default=0.05)
a = ap.parse_args()

G = {}
for n in ast.parse(open(os.path.join(HERE, "generate.py")).read()).body:
    if isinstance(n, ast.Assign) and isinstance(n.targets[0], ast.Name) and n.targets[0].id in ("RIM", "BACK_DEPTH", "EDGE_FILLET"):
        G[n.targets[0].id] = ast.literal_eval(n.value)
L = json.load(open(os.path.join(ROOT, "layout.json")))
H = L["keycap"] / 2
GAP = (L["pitch"] - L["keycap"]) / 2

txt = open(a.pcb).read()
edges = []
for m in re.finditer(r'\(gr_(line|arc)\s+\(start ([-\d.]+) ([-\d.]+)\)\s+(?:\(mid ([-\d.]+) ([-\d.]+)\)\s+)?'
                     r'\(end ([-\d.]+) ([-\d.]+)\)((?:(?!\(gr_).)*?)\(layer "Edge\.Cuts"\)', txt, re.S):
    if "(gr_" in m.group(8):
        continue
    f = lambda i: float(m.group(i))
    edges.append((m.group(1), (f(2), f(3)), (f(4), f(5)) if m.group(1) == "arc" else None, (f(6), f(7))))
assert edges, "no Edge.Cuts lines/arcs"
assert not re.search(r'\(gr_(rect|circle|poly|curve)[^()]*(\([^()]*\)[^()]*)*\(layer "Edge\.Cuts"\)', txt), \
    "other Edge.Cuts shapes: extend check_outline.py"


def circle(p, q, r):
    ax, ay = p; bx, by = q; cx, cy = r
    d = 2 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by))
    ux = ((ax * ax + ay * ay) * (by - cy) + (bx * bx + by * by) * (cy - ay) + (cx * cx + cy * cy) * (ay - by)) / d
    uy = ((ax * ax + ay * ay) * (cx - bx) + (bx * bx + by * by) * (ax - cx) + (cx * cx + cy * cy) * (bx - ax)) / d
    return (ux, uy), math.dist((ux, uy), p)


def samples(e, step):
    kind, s, m, t = e
    if kind == "line":
        n = max(1, int(math.dist(s, t) / step))
        return [(s[0] + (t[0] - s[0]) * i / n, s[1] + (t[1] - s[1]) * i / n) for i in range(n + 1)]
    c, r = circle(s, m, t)
    a0, am, a1 = (math.atan2(p[1] - c[1], p[0] - c[0]) for p in (s, m, t))
    h = (am - a0 + math.pi) % (2 * math.pi) - math.pi
    sw = 2 * h if abs(2 * h) > 1e-9 else 2 * math.pi
    n = max(2, int(abs(sw) * r / step))
    return [(c[0] + r * math.cos(a0 + sw * i / n), c[1] + r * math.sin(a0 + sw * i / n)) for i in range(n + 1)]


# polygon for inside tests (arcs flattened finely)
poly = []
chain = list(edges)
cur = chain.pop(0)
poly += samples(cur, 0.2)
end = cur[3]
while chain:
    j = min(range(len(chain)), key=lambda i: min(math.dist(end, chain[i][1]), math.dist(end, chain[i][3])))
    e = chain.pop(j)
    if math.dist(end, e[3]) < math.dist(end, e[1]):
        e = (e[0], e[3], e[2], e[1])
    assert math.dist(end, e[1]) < 1e-3, "outline not closed at %r" % (end,)
    poly += samples(e, 0.2)[1:]
    end = e[3]
assert math.dist(end, poly[0]) < 1e-3, "outline not closed"


def inside(p):
    c = False
    for (x1, y1), (x2, y2) in zip(poly, poly[1:] + poly[:1]):
        if (y1 > p[1]) != (y2 > p[1]) and p[0] < x1 + (p[1] - y1) * (x2 - x1) / (y2 - y1):
            c = not c
    return c


x0 = min(p[0] for p in poly)
y0 = min(p[1] for p in poly)
KX0, KY0 = x0 + G["RIM"], y0 + G["BACK_DEPTH"]
CAPS = [(k["x"] + KX0, k["y"] + KY0, math.radians(k["rot"])) for k in L["keys"]]


def dcap(p):
    best = 1e9
    for cx, cy, r in CAPS:
        dx, dy = p[0] - cx, p[1] - cy
        if abs(dx) > 40 or abs(dy) > 40:
            continue
        lx, ly = dx * math.cos(r) + dy * math.sin(r), -dx * math.sin(r) + dy * math.cos(r)
        best = min(best, math.hypot(max(abs(lx) - H, 0), max(abs(ly) - H, 0)))
    return best


def _hull(pts):
    pts = sorted(set(pts))
    def half(seq):
        h = []
        for q in seq:
            while len(h) >= 2 and (h[-1][0] - h[-2][0]) * (q[1] - h[-2][1]) - (h[-1][1] - h[-2][1]) * (q[0] - h[-2][0]) <= 0:
                h.pop()
            h.append(q)
        return h[:-1]
    return half(pts) + half(pts[::-1])


def _pocket_polys():
    ks = {k["id"]: k for k in L["keys"]}
    y5 = max(k["y"] for k in L["keys"] if k["row"] == 5) + H
    out = []
    for rid, tid, side in (("R6C3", "T1", -1), ("R6C10", "T4", +1)):
        r, t = ks[rid], ks[tid]
        a_ = math.radians(t["rot"])
        cs = [(t["x"] + sx * H * math.cos(a_) - sy * H * math.sin(a_), t["y"] + sx * H * math.sin(a_) + sy * H * math.cos(a_))
              for sx, sy in ((-1, -1), (1, -1), (1, 1), (-1, 1))]
        (cx, cy), (dx, dy) = sorted(cs, key=lambda c: -c[0] if side > 0 else c[0])[:2]
        xa = r["x"] - side * H
        out.append(_hull([(xa, r["y"] + H), (xa, y5), (cx, y5), (cx, cy), (dx, dy), (dx, y5)]))
    ks2 = {k["id"]: k for k in L["keys"]}
    pts = []
    for kid in ("T2", "T3"):                  # the V between the middle thumbs: hull of the two caps
        t = ks2[kid]; a_ = math.radians(t["rot"])
        pts += [(t["x"] + sx * H * math.cos(a_) - sy * H * math.sin(a_), t["y"] + sx * H * math.sin(a_) + sy * H * math.cos(a_))
                for sx, sy in ((-1, -1), (1, -1), (1, 1), (-1, 1))]
    out.append(_hull(pts))
    return out


POCKETS = _pocket_polys()


def _seg_d(p, a_, b_):
    L2 = (b_[0] - a_[0]) ** 2 + (b_[1] - a_[1]) ** 2
    t = max(0.0, min(1.0, ((p[0] - a_[0]) * (b_[0] - a_[0]) + (p[1] - a_[1]) * (b_[1] - a_[1])) / L2))
    return math.hypot(p[0] - a_[0] - t * (b_[0] - a_[0]), p[1] - a_[1] - t * (b_[1] - a_[1]))


def in_pocket(p):
    """True on the edge chords that close a pocket: the point is at (RIM + gap) from a pocket hull's chord edge"""
    q = (p[0] - KX0, p[1] - KY0)
    for poly_ in POCKETS:
        for a_, b_ in zip(poly_, poly_[1:] + poly_[:1]):
            if abs(a_[1] - b_[1]) < 1e-9 and abs(a_[0] - b_[0]) < 1e-9:
                continue
            if _seg_d(q, a_, b_) < G["RIM"] + GAP + 0.3 and dcap(p) > G["RIM"] + GAP + 0.25:
                return True
    return False


main, fil, fil_r, pocket = [], [], [], []
for e in edges:
    concave = False
    if e[0] == "arc":
        c, r = circle(e[1], e[2], e[3])
        concave = not inside(c)
        if concave:
            fil_r.append(r)
    for p in samples(e, a.step):
        d = dcap(p)
        if in_pocket(p):                         # the pockets beside the thumb pairs are filled (chords), by design
            pocket.append((d, p))
            continue
        (fil if concave else main).append((d, p))
lo, hi = min(main), max(main)
k = lambda p: "(%.2f, %.2f)" % (p[0] - KX0, p[1] - KY0)
print("outline: %d lines, %d arcs (%d concave fillets); %d samples every %.2f mm (key-area mm below)"
      % (sum(e[0] == "line" for e in edges), sum(e[0] == "arc" for e in edges), len(fil_r), len(main) + len(fil), a.step))
print("margin to the nearest cap, front / sides / thumbs: min %.3f at %s, max %.3f at %s, spread %.3f (limit %.2f)"
      % (lo[0], k(lo[1]), hi[0], k(hi[1]), hi[0] - lo[0], TOL))
if pocket:
    print("filled pockets: %d samples, margin %.2f .. %.2f mm (straight chords, by design)" % (len(pocket), min(pocket)[0], max(pocket)[0]))
bad = []
if hi[0] - lo[0] > TOL:
    bad.append("spread %.3f > %.2f" % (hi[0] - lo[0], TOL))
if fil:
    flo, fhi = min(fil), max(fil)
    print("concave fillets: radius %s mm, margin %.3f .. %.3f (max at %s)"
          % ("/".join(sorted({"%.2f" % r for r in fil_r})), flo[0], fhi[0], k(fhi[1])))
    if flo[0] < lo[0] - 1e-3:
        bad.append("a fillet is closer to a cap (%.3f) than the edge (%.3f)" % (flo[0], lo[0]))
    if min(fil_r) < G.get("EDGE_FILLET", 0) - 1e-3:
        bad.append("fillet radius %.3f < EDGE_FILLET %.2f" % (min(fil_r), G["EDGE_FILLET"]))
print("FAIL: " + "; ".join(bad) if bad else "outline margin ok: %.2f-%.2f mm" % (lo[0], hi[0]))
sys.exit(1 if bad else 0)
