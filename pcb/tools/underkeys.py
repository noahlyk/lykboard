"""Free-space model of the board underside (key-area mm) used to place the electronics under the keys.

Obstacles (bottom side): per key the sensor, the passive row and the two switch holes (key-local rectangles,
rotated with the key), the M2 standoff holes.  free(rect, margin) answers whether an axis-aligned rectangle fits.
"""
import json, math, os
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
layout = json.load(open(os.path.join(ROOT, "layout.json")))
PITCH, KEYCAP = layout["pitch"], layout["keycap"]
KEYS = sorted(layout["keys"], key=lambda k: (k["row"], k["x"], k["y"]))
KA_W, KA_H = layout["keyArea"]["width"], layout["keyArea"]["height"]
RES = 0.25
X0, Y0 = -6.0, -6.0                    # raster origin (key-area mm)
NX, NY = int((KA_W + 12) / RES), int((KA_H + 12) / RES)

# Switch orientation: the Gateron Jade's Hall-sensor window is 4.3 mm from the switch centre on ONE side (the logo side).
# The pattern (two 1.7 mm pegs 10.15 mm apart + a 5.2 mm centre hole) is symmetric, so the switch can be mounted turned by
# 180 degrees.  All 76 keys are turned (sensor toward the BACK of the key, the thumbs along their 20 degree tilt), so every
# switch goes into the plate the same way round.  generate.py imports these two names.
SENSOR_TURN = 180.0
SENSOR_TURN_EXCEPT = {}          # none: every switch goes in the same way round (owner: installation must be foolproof)


def sensor_rot(key):
    """rotation (degrees clockwise) of the key's bottom-side parts (sensor + passives): the key rotation + the turn"""
    return key["rot"] + SENSOR_TURN_EXCEPT.get(key["id"], SENSOR_TURN)


# key-local bottom-side keepouts measured on the generated board: (x0, y0, x1, y1)
LOCAL_RECTS = [(-9.25, 2.5, 5.75, 6.1)]       # sensor (SOT-23, centre (0, 4.3)) and Cflt, Rflt, Cdec in one row at its level
# R1C6: the USB-C (centred between columns 6 and 7 since the 76-LED layout) reaches its row, so the row is mirrored (generate.py KEY_PASSIVE)
KEY_RECTS = {"R1C6": [(-5.2, 2.5, 9.25, 6.1)], "R1C7": [(-11.2, 2.5, 2.0, 6.1)],   # R1C7: the other side of the USB-C
             "T1": [(-5.75, 2.5, 9.25, 6.1)], "T3": [(-5.75, 2.5, 9.25, 6.1)]}  # mirrored away from the standoffs H20 / H21
LOCAL_HOLES = [(-5.075, 0.0, 0.85), (5.075, 0.0, 0.85), (0.0, 0.0, 2.6)]   # switch NPTH: two pegs 1.7 mm, centre post hole 5.2 mm (Gateron drawing)


def _loc(k, lx, ly):
    a = math.radians(k["rot"])
    return (k["x"] + lx * math.cos(a) - ly * math.sin(a), k["y"] + lx * math.sin(a) + ly * math.cos(a))


def _fill(occ, poly, m):
    xs = [p[0] for p in poly]; ys = [p[1] for p in poly]
    i0, i1 = int((min(ys) - m - Y0) / RES), int((max(ys) + m - Y0) / RES) + 1
    j0, j1 = int((min(xs) - m - X0) / RES), int((max(xs) + m - X0) / RES) + 1
    for i in range(max(i0, 0), min(i1, NY)):
        y = Y0 + (i + 0.5) * RES
        for j in range(max(j0, 0), min(j1, NX)):
            x = X0 + (j + 0.5) * RES
            # distance to convex polygon (inside -> 0)
            d = _dist_convex(poly, x, y)
            if d <= m:
                occ[i, j] = True


def _dist_convex(poly, x, y):
    n = len(poly)
    inside = True
    best = 1e9
    for i in range(n):
        ax, ay = poly[i]; bx, by = poly[(i + 1) % n]
        ex, ey = bx - ax, by - ay
        t = max(0.0, min(1.0, ((x - ax) * ex + (y - ay) * ey) / (ex * ex + ey * ey)))
        best = min(best, math.hypot(x - ax - t * ex, y - ay - t * ey))
        if ex * (y - ay) - ey * (x - ax) < 0:
            inside = False
    return 0.0 if inside else best


def build(standoffs=(), margin=0.6, extra=()):
    occ = np.zeros((NY, NX), bool)
    for k0 in KEYS:
        k = dict(k0, rot=sensor_rot(k0))                  # the bottom parts and the holes turn with the switch
        for (x0, y0, x1, y1) in KEY_RECTS.get(k["id"], LOCAL_RECTS):
            _fill(occ, [_loc(k, x0, y0), _loc(k, x1, y0), _loc(k, x1, y1), _loc(k, x0, y1)], margin)
        for hx, hy, r in LOCAL_HOLES:
            cx, cy = _loc(k, hx, hy)
            _fill(occ, [(cx - r, cy - r), (cx + r, cy - r), (cx + r, cy + r), (cx - r, cy + r)], margin + 0.3)
    for sx, sy in standoffs:
        _fill(occ, [(sx - 1.6, sy - 1.6), (sx + 1.6, sy - 1.6), (sx + 1.6, sy + 1.6), (sx - 1.6, sy + 1.6)], margin)
    for poly in extra:
        _fill(occ, poly, margin)
    return occ


class Free:
    def __init__(self, occ):
        self.occ = occ
        self.ii = np.pad(np.cumsum(np.cumsum(occ.astype(np.int32), 0), 1), ((1, 0), (1, 0)))

    def fits(self, x0, y0, x1, y1):
        j0, j1 = int(round((x0 - X0) / RES)), int(round((x1 - X0) / RES))
        i0, i1 = int(round((y0 - Y0) / RES)), int(round((y1 - Y0) / RES))
        if j0 < 0 or i0 < 0 or j1 > NX or i1 > NY:
            return False
        s = self.ii
        return s[i1, j1] - s[i0, j1] - s[i1, j0] + s[i0, j0] == 0


def board_mask(rim=2.0, erode=1.8):
    """True where a point is on the board and at least `erode` mm inside its edge.  Board = key caps (cells less the
    half gap) grown by rim + half gap, voids enclosed by the keys filled; the pockets beside the thumbs are
    NOT filled here (conservative)."""
    gap = (PITCH - KEYCAP) / 2
    caps = np.zeros((NY, NX), bool)
    for k in KEYS:
        h = KEYCAP / 2
        _fill(caps, [_loc(k, -h, -h), _loc(k, h, -h), _loc(k, h, h), _loc(k, -h, h)], 0.0)
    r = int(round((rim + gap) / RES))
    # grow by a disc of radius r (separable box approximation is fine: use a distance transform by brute force)
    grown = caps.copy()
    ys, xs = np.nonzero(caps)
    rr = np.arange(-r, r + 1)
    for dy in rr:
        for dx in rr:
            if dx * dx + dy * dy <= r * r and (dx or dy):
                sh = np.zeros_like(caps)
                y0, y1 = max(0, dy), min(NY, NY + dy)
                x0, x1 = max(0, dx), min(NX, NX + dx)
                sh[y0:y1, x0:x1] = caps[y0 - dy:y1 - dy, x0 - dx:x1 - dx]
                grown |= sh
    # fill enclosed voids (flood fill from the raster border)
    out = np.zeros_like(grown)
    stack = [(0, 0)]
    while stack:
        i, j = stack.pop()
        if i < 0 or j < 0 or i >= NY or j >= NX or out[i, j] or grown[i, j]:
            continue
        out[i, j] = True
        stack += [(i + 1, j), (i - 1, j), (i, j + 1), (i, j - 1)]
    board = ~out
    e = int(round(erode / RES))
    inner = board.copy()
    inv = ~board
    for dy in range(-e, e + 1):
        for dx in range(-e, e + 1):
            if dx * dx + dy * dy <= e * e:
                sh = np.zeros_like(inv)
                y0, y1 = max(0, dy), min(NY, NY + dy)
                x0, x1 = max(0, dx), min(NX, NX + dx)
                sh[y0:y1, x0:x1] = inv[y0 - dy:y1 - dy, x0 - dx:x1 - dx]
                inner &= ~sh
    return board, inner




def hungarian(cost):
    """min-cost assignment of every row of `cost` (n x m, n <= m) to a distinct column (list of column indices)"""
    n, m = cost.shape
    INF = 1e18
    u_, v_ = np.zeros(n + 1), np.zeros(m + 1)
    p, way = np.zeros(m + 1, int), np.zeros(m + 1, int)
    for i in range(1, n + 1):
        p[0] = i
        j0 = 0
        minv = np.full(m + 1, INF)
        used = np.zeros(m + 1, bool)
        while True:
            used[j0] = True
            i0, delta, j1 = p[j0], INF, 0
            for j in range(1, m + 1):
                if not used[j]:
                    cur_ = cost[i0 - 1, j - 1] - u_[i0] - v_[j]
                    if cur_ < minv[j]:
                        minv[j], way[j] = cur_, j0
                    if minv[j] < delta:
                        delta, j1 = minv[j], j
            for j in range(m + 1):
                if used[j]:
                    u_[p[j]] += delta; v_[j] -= delta
                else:
                    minv[j] -= delta
            j0 = j1
            if p[j0] == 0:
                break
        while j0:
            j1 = way[j0]; p[j0] = p[j1]; j0 = j1
    ans = [0] * n
    for j in range(1, m + 1):
        if p[j]:
            ans[p[j] - 1] = j - 1
    return ans
