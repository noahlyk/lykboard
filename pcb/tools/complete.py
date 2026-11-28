#!/usr/bin/env python3
"""Finish the connections Freerouting left open: a grid maze router (A*, two layers + vias) for the leftover nets.

    python3 tools/complete.py --in kicad/steno.kicad_pcb --out ~/.cache/x/done.kicad_pcb [--nets MUX_S0,...]

 * every net with more than one copper island (pads / tracks / vias joined by contact; GND and +3V3A are planes and
   skipped) is connected island to island, nearest pair first, until one island is left;
 * routing grid 0.1 mm on F.Cu and B.Cu (the inner layers are planes), 45 / 90 degree moves, via cost 1.0 mm;
 * obstacles: every other net's pads, tracks and vias grown by clearance + half track width + grid slack, drilled holes,
   the board edge band; own-net copper is passable; a via needs a free disc on both layers;
 * the new tracks / vias are drawn unlocked (route.py's clean-up and DRC treat them like Freerouting's).
"""
import argparse, heapq, math, os, sys
import numpy as np
import pcbnew
from pcbnew import FromMM as mm, ToMM

ap = argparse.ArgumentParser()
ap.add_argument("--in", dest="src", required=True)
ap.add_argument("--out", required=True)
ap.add_argument("--nets", default="", help="comma list; default: every net with more than one island")
ap.add_argument("--width", type=float, default=0.2)
ap.add_argument("--clr", type=float, default=0.16)
ap.add_argument("--via-cost", type=float, default=12.0, help="in cells")
a = ap.parse_args()

CELL = 0.1
W, CLR = a.width, a.clr
VIA_D, VIA_DRILL = 0.6, 0.3
HALO = CLR + W / 2 + 0.07                  # obstacle growth for a track centre line
board = pcbnew.LoadBoard(a.src)
FCU, BCU = pcbnew.F_Cu, pcbnew.B_Cu
LAYERS = (FCU, BCU)
bb = board.GetBoardEdgesBoundingBox()
X0, Y0 = ToMM(bb.GetLeft()) - 1.0, ToMM(bb.GetTop()) - 1.0
NX, NY = int((ToMM(bb.GetRight()) - X0 + 1.0) / CELL), int((ToMM(bb.GetBottom()) - Y0 + 1.0) / CELL)
print("grid %d x %d x 2" % (NX, NY), flush=True)
SKIP = {"GND", "+3V3A", ""}


def cx(x):
    return int(round((x - X0) / CELL))


def cy(y):
    return int(round((y - Y0) / CELL))


def pos(v):
    return ToMM(v.x), ToMM(v.y)


# ---------------------------------------------------------------- rasterising
def win(xmin, ymin, xmax, ymax):
    return (max(cy(ymin), 0), min(cy(ymax) + 1, NY), max(cx(xmin), 0), min(cx(xmax) + 1, NX))


def grid_xy(i0, i1, j0, j1):
    ys = Y0 + np.arange(i0, i1) * CELL
    xs = X0 + np.arange(j0, j1) * CELL
    return np.meshgrid(xs, ys)


def mask_circle(x, y, r):
    i0, i1, j0, j1 = win(x - r, y - r, x + r, y + r)
    if i1 <= i0 or j1 <= j0:
        return None
    gx, gy = grid_xy(i0, i1, j0, j1)
    return (i0, i1, j0, j1), (gx - x) ** 2 + (gy - y) ** 2 <= r * r


def mask_seg(x1, y1, x2, y2, r):
    i0, i1, j0, j1 = win(min(x1, x2) - r, min(y1, y2) - r, max(x1, x2) + r, max(y1, y2) + r)
    if i1 <= i0 or j1 <= j0:
        return None
    gx, gy = grid_xy(i0, i1, j0, j1)
    dx, dy = x2 - x1, y2 - y1
    L2 = dx * dx + dy * dy
    t = np.clip(((gx - x1) * dx + (gy - y1) * dy) / L2, 0, 1) if L2 > 0 else 0
    return (i0, i1, j0, j1), (gx - x1 - t * dx) ** 2 + (gy - y1 - t * dy) ** 2 <= r * r


def mask_rect(xmin, ymin, xmax, ymax, g):
    i0, i1, j0, j1 = win(xmin - g, ymin - g, xmax + g, ymax + g)
    if i1 <= i0 or j1 <= j0:
        return None
    gx, gy = grid_xy(i0, i1, j0, j1)
    ddx = np.maximum(np.maximum(xmin - gx, gx - xmax), 0)
    ddy = np.maximum(np.maximum(ymin - gy, gy - ymax), 0)
    return (i0, i1, j0, j1), ddx * ddx + ddy * ddy <= g * g


owner = {l: np.zeros((NY, NX), np.int32) for l in LAYERS}      # 0 free, -1 blocked, k > 0 net code k (copper or its halo)
copper = {l: np.zeros((NY, NX), np.int32) for l in LAYERS}     # net code of actual copper (0 none)


def put(layer, m, code, actual):
    if m is None:
        return
    (i0, i1, j0, j1), mk = m
    o = owner[layer][i0:i1, j0:j1]
    if actual:
        copper[layer][i0:i1, j0:j1][mk] = code
        o[mk] = code                                           # actual copper is always reachable by its own net
        return
    free = mk & (o == 0)
    o[free] = code
    conflict = mk & (o != 0) & (o != code) & ~free
    o[conflict & (copper[layer][i0:i1, j0:j1] == 0)] = -1


def add_item_pad(p, grow):
    code = p.GetNetCode()
    bbx = p.GetBoundingBox()
    r = (ToMM(bbx.GetLeft()), ToMM(bbx.GetTop()), ToMM(bbx.GetRight()), ToMM(bbx.GetBottom()))
    if p.HasHole():
        d = max(ToMM(p.GetDrillSize().x), ToMM(p.GetDrillSize().y))
        for l in LAYERS:
            m = mask_circle(*pos(p.GetPosition()), d / 2 + 0.3)
            if m is not None:
                (i0, i1, j0, j1), mk = m
                owner[l][i0:i1, j0:j1][mk & (copper[l][i0:i1, j0:j1] != code) | (mk & (code == 0))] = -1
    for l in LAYERS:
        if not p.IsOnLayer(l):
            continue
        put(l, mask_rect(*r, HALO if grow else 0.0), code if code else -1, not grow)


def add_item_track(t, grow):
    code = t.GetNetCode()
    if t.Type() == pcbnew.PCB_VIA_T:
        x, y = pos(t.GetPosition())
        for l in LAYERS:
            put(l, mask_circle(x, y, ToMM(t.GetWidth(pcbnew.F_Cu)) / 2 + (HALO if grow else 0.0)), code, not grow)
        return
    (x1, y1), (x2, y2) = pos(t.GetStart()), pos(t.GetEnd())
    put(t.GetLayer(), mask_seg(x1, y1, x2, y2, ToMM(t.GetWidth()) / 2 + (HALO if grow else 0.0)), code, not grow)


def build_raster():
    for l in LAYERS:
        owner[l][:] = 0
        copper[l][:] = 0
    items = [(p, True) for f in board.GetFootprints() for p in f.Pads()]
    for grow in (True, False):                     # halos first, actual copper last (copper always wins)
        for f in board.GetFootprints():
            for p in f.Pads():
                add_item_pad(p, grow)
        for t in board.GetTracks():
            add_item_track(t, grow)
    # outside the board / the edge band
    ol = pcbnew.SHAPE_POLY_SET()
    board.GetBoardPolygonOutlines(ol, True)
    ch = ol.Outline(0)
    pts = np.array([[ToMM(ch.CPoint(i).x), ToMM(ch.CPoint(i).y)] for i in range(ch.PointCount())])
    import matplotlib.path as mp
    gx, gy = grid_xy(0, NY, 0, NX)
    inside = mp.Path(pts).contains_points(np.c_[gx.ravel(), gy.ravel()]).reshape(NY, NX)
    e = int(round(0.8 / CELL))
    inner = inside.copy()
    for s in range(1, e + 1):                      # erode by e cells (square structuring element, conservative)
        for dy, dx in ((s, 0), (-s, 0), (0, s), (0, -s), (s, s), (s, -s), (-s, s), (-s, -s)):
            sh = np.zeros_like(inside)
            ys0, ys1 = max(0, dy), min(NY, NY + dy)
            xs0, xs1 = max(0, dx), min(NX, NX + dx)
            sh[ys0:ys1, xs0:xs1] = ~inside[ys0 - dy:ys1 - dy, xs0 - dx:xs1 - dx]
            inner &= ~sh
    for l in LAYERS:
        owner[l][~inner] = -1
    return inner


print("rasterising ...", flush=True)
INNER = build_raster()

# ---------------------------------------------------------------- islands
def net_items(code):
    its = [p for f in board.GetFootprints() for p in f.Pads() if p.GetNetCode() == code]
    its += [t for t in board.GetTracks() if t.GetNetCode() == code]
    return its


def shapes(it):
    out = {}
    if it.Type() == pcbnew.PCB_PAD_T:
        for l in LAYERS:
            if it.IsOnLayer(l):
                out[l] = it.GetEffectiveShape(l)
    elif it.Type() == pcbnew.PCB_VIA_T:
        for l in LAYERS:
            out[l] = it.GetEffectiveShape(l)
    else:
        out[it.GetLayer()] = it.GetEffectiveShape(it.GetLayer())
    return out


def islands(code):
    its = net_items(code)
    sh = [shapes(i) for i in its]
    parent = list(range(len(its)))

    def find(i):
        while parent[i] != i:
            parent[i] = parent[parent[i]]
            i = parent[i]
        return i
    for i in range(len(its)):
        for j in range(i):
            if find(i) == find(j):
                continue
            if any(l in sh[j] and sh[i][l].Collide(sh[j][l], 1) for l in sh[i]):
                parent[find(i)] = find(j)
    groups = {}
    for i in range(len(its)):
        groups.setdefault(find(i), []).append(its[i])
    return list(groups.values())


def island_cells(group, code):
    """boolean raster (per layer) of the island's actual copper"""
    masks = {l: np.zeros((NY, NX), bool) for l in LAYERS}
    for it in group:
        for l, shp in shapes(it).items():
            b = shp.BBox()
            i0, i1, j0, j1 = win(ToMM(b.GetLeft()), ToMM(b.GetTop()), ToMM(b.GetRight()), ToMM(b.GetBottom()))
            if i1 <= i0 or j1 <= j0:
                continue
            sub = copper[l][i0:i1, j0:j1] == code
            masks[l][i0:i1, j0:j1] |= sub
    return [masks[FCU], masks[BCU]]


# ---------------------------------------------------------------- A*
def route(code, src, dst, margin_mm=20.0):
    """src, dst: per-layer boolean rasters.  returns [(layer index, iy, ix)] or None"""
    # window: the two islands' bounding box plus a margin (grown on a retry); everything outside is closed
    allm = src[0] | src[1] | dst[0] | dst[1]
    wy, wx = np.nonzero(allm)
    mg = int(round(margin_mm / CELL))
    wy0, wy1, wx0, wx1 = max(wy.min() - mg, 0), min(wy.max() + mg, NY), max(wx.min() - mg, 0), min(wx.max() + mg, NX)
    ok = []
    for l in LAYERS:
        o = np.zeros((NY, NX), bool)
        o[wy0:wy1, wx0:wx1] = ((owner[l] == code) | (owner[l] == 0))[wy0:wy1, wx0:wx1]
        ok.append(o)
    tgt = [dst[0], dst[1]]
    tys, txs = np.nonzero(tgt[0] | tgt[1])
    if len(tys) == 0:
        return None
    step = max(1, len(tys) // 40)
    samples = list(zip(tys[::step], txs[::step]))

    def h(iy, ix):
        return min(max(abs(iy - sy), abs(ix - sx)) + 0.414 * min(abs(iy - sy), abs(ix - sx)) for sy, sx in samples)
    rv = int(round(0.2 / CELL)) + 1               # via disc radius check (cells) on top of the halo
    disc = [(dy, dx) for dy in range(-rv, rv + 1) for dx in range(-rv, rv + 1) if dy * dy + dx * dx <= rv * rv]

    def via_ok(iy, ix):
        for lk in range(2):
            for dy, dx in disc:
                yy, xx = iy + dy, ix + dx
                if not (0 <= yy < NY and 0 <= xx < NX) or not ok[lk][yy, xx]:
                    return False
        return True
    heap, best, prev = [], {}, {}
    for lk in range(2):
        ys, xs = np.nonzero(src[lk])
        for iy, ix in zip(ys, xs):
            best[(lk, iy, ix)] = 0.0
            heapq.heappush(heap, (h(iy, ix), 0.0, lk, iy, ix))
    nb = ((0, 1, 1.0), (0, -1, 1.0), (1, 0, 1.0), (-1, 0, 1.0), (1, 1, 1.414), (1, -1, 1.414), (-1, 1, 1.414), (-1, -1, 1.414))
    n = 0
    while heap:
        f, g, lk, iy, ix = heapq.heappop(heap)
        if best.get((lk, iy, ix), 1e18) < g - 1e-9:
            continue
        if tgt[lk][iy, ix]:
            path = [(lk, iy, ix)]
            while path[-1] in prev:
                path.append(prev[path[-1]])
            return path[::-1]
        n += 1
        if n > 1_500_000:
            return None
        for dy, dx, c in nb:
            yy, xx = iy + dy, ix + dx
            if not (0 <= yy < NY and 0 <= xx < NX) or not ok[lk][yy, xx]:
                continue
            if dy and dx and not (ok[lk][iy, xx] and ok[lk][yy, ix]):
                continue                           # no diagonal squeeze between two blocked cells
            ng = g + c
            k = (lk, yy, xx)
            if ng < best.get(k, 1e18):
                best[k] = ng; prev[k] = (lk, iy, ix)
                heapq.heappush(heap, (ng + h(yy, xx), ng, lk, yy, xx))
        o = 1 - lk
        if ok[o][iy, ix]:
            ng = g + a.via_cost
            k = (o, iy, ix)
            if ng < best.get(k, 1e18) and via_ok(iy, ix):
                best[k] = ng; prev[k] = (lk, iy, ix)
                heapq.heappush(heap, (ng + h(iy, ix), ng, o, iy, ix))
    return None


def draw(code, path):
    segs, vias = [], []
    cur = [path[0]]
    for p in path[1:]:
        if p[0] != cur[-1][0]:
            segs.append(cur); vias.append(p[1:]); cur = [p]
        else:
            cur.append(p)
    segs.append(cur)
    net = board.FindNet(code) if False else None
    for seg in segs:
        pts = [seg[0]]
        for i in range(1, len(seg) - 1):
            d1 = (seg[i][1] - seg[i - 1][1], seg[i][2] - seg[i - 1][2])
            d2 = (seg[i + 1][1] - seg[i][1], seg[i + 1][2] - seg[i][2])
            if d1 != d2:
                pts.append(seg[i])
        pts.append(seg[-1])
        for p, q in zip(pts, pts[1:]):
            if p[1:] == q[1:]:
                continue
            t = pcbnew.PCB_TRACK(board)
            t.SetStart(pcbnew.VECTOR2I(mm(float(X0 + p[2] * CELL)), mm(float(Y0 + p[1] * CELL))))
            t.SetEnd(pcbnew.VECTOR2I(mm(float(X0 + q[2] * CELL)), mm(float(Y0 + q[1] * CELL))))
            t.SetWidth(mm(W)); t.SetLayer(LAYERS[p[0]]); t.SetNetCode(code)
            board.Add(t)
            add_item_track(t, True); add_item_track(t, False)
    for iy, ix in vias:
        v = pcbnew.PCB_VIA(board)
        board.Add(v)
        v.SetViaType(pcbnew.VIATYPE_THROUGH); v.SetLayerPair(FCU, BCU)
        v.SetPosition(pcbnew.VECTOR2I(mm(float(X0 + ix * CELL)), mm(float(Y0 + iy * CELL))))
        v.SetWidth(mm(VIA_D)); v.SetDrill(mm(VIA_DRILL)); v.SetNetCode(code)
        add_item_track(v, True); add_item_track(v, False)


# ---------------------------------------------------------------- main
conn = board.GetConnectivity()
conn.RecalculateRatsnest()
want = [n for n in a.nets.split(",") if n] or None
codes = {}
for name, ni in board.GetNetInfo().NetsByName().items():
    n_ = str(name)
    if n_ in SKIP or ni.GetNetCode() <= 0:
        continue
    if want and n_ not in want:
        continue
    codes[n_] = ni.GetNetCode()
todo = []
for n_, code in codes.items():
    gs = islands(code)
    if len(gs) > 1:
        todo.append((n_, code, len(gs)))
print("nets with more than one island:", [(n, k) for n, _, k in todo], flush=True)
failed = []
for n_, code, _ in sorted(todo, key=lambda t: t[2]):
    while True:
        gs = islands(code)
        if len(gs) <= 1:
            break
        cells = [island_cells(g, code) for g in gs]
        # nearest pair of islands (by sampled centres)
        def centre(c):
            ys, xs = np.nonzero(c[0] | c[1])
            return (ys.mean(), xs.mean()) if len(ys) else (0, 0)
        cs = [centre(c) for c in cells]
        pairs = sorted(((math.dist(cs[i], cs[j]), i, j) for i in range(len(gs)) for j in range(i)))
        done = False
        for _, i, j in pairs[:6]:
            path = route(code, cells[i], cells[j]) or route(code, cells[i], cells[j], 70.0)
            if path:
                draw(code, path)
                print("  %-12s connected islands (%d cells)" % (n_, len(path)), flush=True)
                done = True
                break
        if not done:
            print("  %-12s FAILED: %d islands left" % (n_, len(gs)), flush=True)
            failed.append(n_)
            break
board.Save(a.out)
print("saved", a.out, "| failed nets:", failed or "none")
