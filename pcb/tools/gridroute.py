"""Small two-layer grid maze router for tools/route.py (numpy + pcbnew, no other deps).

The board is rasterised onto a square grid (key-area mm).  For every outer layer two maps
hold, per cell, which net may put copper there:
  own[l]  : a track centre (width <= TRACK_W) may sit on the cell
  vown[l] : a via centre may sit on the cell
value 0 = free, n > 0 = only net n (the cell is inside net n's clearance halo), -1 = nobody.
Halos are drawn from the real copper shapes (KiCad polygons) inflated by the clearance plus
half the probing width, with a small margin so the straight run between two legal cell
centres is legal too.  Moves are orthogonal; a via switches layers.  A* with per-layer,
per-direction step costs, a turn cost, an optional per-cell penalty map and a via cost.
Routed copper is added to the board (locked) and burnt into the maps at once, so nets are
routed one after the other without overlaps.
"""
import heapq
import numpy as np
import pcbnew
from pcbnew import FromMM as mm, ToMM
from matplotlib.path import Path as MPath

F, B = 0, 1
LAYER_IDS = (pcbnew.F_Cu, pcbnew.B_Cu)


class Grid:
    def __init__(self, board, P, kxy, x0, y0, x1, y1, pitch=0.25, clearance=0.15,
                 track_w=0.2, via_d=0.6, via_drill=0.3, edge_clear=0.5, hole_clear=0.25):
        self.board, self.P, self.kxy = board, P, kxy
        self.g = pitch
        self.x0, self.y0 = x0, y0
        self.nx = int(round((x1 - x0) / pitch)) + 1
        self.ny = int(round((y1 - y0) / pitch)) + 1
        self.n2 = self.nx * self.ny
        self.clr, self.tw, self.vd, self.vdrill = clearance, track_w, via_d, via_drill
        self.hole_clear = hole_clear
        self.xs = x0 + np.arange(self.nx) * pitch
        self.ys = y0 + np.arange(self.ny) * pitch
        self.own = np.zeros((2, self.ny, self.nx), np.int32)
        self.vown = np.zeros((2, self.ny, self.nx), np.int32)
        # halo sizes beyond a copper edge
        self.h_track = clearance + track_w / 2 + 0.03
        self.h_via = clearance + via_d / 2 + 0.01
        self.edge_clear = edge_clear

    # ------------------------------------------------------------ rasterising
    def set_edge(self, ex0, ey0, ex1, ey1):
        for arr, d in ((self.own, self.edge_clear + self.tw / 2 + 0.03),
                       (self.vown, self.edge_clear + self.vd / 2 + 0.01)):
            m = ((self.xs[None, :] < ex0 + d) | (self.xs[None, :] > ex1 - d) |
                 (self.ys[:, None] < ey0 + d) | (self.ys[:, None] > ey1 - d))
            arr[:, m] = -1

    def cells_in(self, pts):
        """grid cells (jj, ii) whose centre lies inside polygon pts (key mm, Nx2)"""
        xmin, ymin = pts.min(0); xmax, ymax = pts.max(0)
        i0 = max(0, int(np.ceil((xmin - self.x0) / self.g))); i1 = min(self.nx - 1, int(np.floor((xmax - self.x0) / self.g)))
        j0 = max(0, int(np.ceil((ymin - self.y0) / self.g))); j1 = min(self.ny - 1, int(np.floor((ymax - self.y0) / self.g)))
        if i1 < i0 or j1 < j0:
            return np.zeros(0, int), np.zeros(0, int)
        II, JJ = np.meshgrid(np.arange(i0, i1 + 1), np.arange(j0, j1 + 1))
        X = self.x0 + II * self.g; Y = self.y0 + JJ * self.g
        inside = MPath(pts).contains_points(np.column_stack([X.ravel(), Y.ravel()]), radius=1e-9)
        return JJ.ravel()[inside], II.ravel()[inside]

    def polys(self, item, layer_id, infl, hole=False):
        ps = pcbnew.SHAPE_POLY_SET()
        if hole:
            item.TransformHoleToPolygon(ps, mm(infl), mm(0.005), pcbnew.ERROR_OUTSIDE)
        else:
            item.TransformShapeToPolygon(ps, layer_id, mm(infl) if infl > 0 else 0, mm(0.005), pcbnew.ERROR_OUTSIDE)
        out = []
        for k in range(ps.OutlineCount()):
            ch = ps.COutline(k)
            pts = np.array([self.kxy(ch.CPoint(n)) for n in range(ch.PointCount())])
            if len(pts) >= 3:
                out.append(pts)
        return out

    def _mark(self, arr, l, jj, ii, net):
        if len(jj) == 0:
            return
        sub = arr[l, jj, ii]
        if net <= 0:
            arr[l, jj, ii] = -1
        else:
            arr[l, jj, ii] = np.where((sub == 0) | (sub == net), net, -1)

    def burn(self, item, net=None):
        """mark an item's clearance halos (track and via maps) on F/B"""
        if net is None:
            net = item.GetNetCode()
        is_pad = isinstance(item, pcbnew.PAD)
        if is_pad and item.GetAttribute() == pcbnew.PAD_ATTRIB_NPTH:
            for l in (F, B):
                for pts in self.polys(item, None, self.hole_clear + self.tw / 2 + 0.03, hole=True):
                    self._mark(self.own, l, *self.cells_in(pts), -1)
                for pts in self.polys(item, None, max(self.hole_clear + self.vd / 2, 0.25 + self.vdrill / 2) + 0.01, hole=True):
                    self._mark(self.vown, l, *self.cells_in(pts), -1)
            return
        for l, lid in enumerate(LAYER_IDS):
            if not item.IsOnLayer(lid):
                continue
            for pts in self.polys(item, lid, self.h_track):
                self._mark(self.own, l, *self.cells_in(pts), net)
            for pts in self.polys(item, lid, self.h_via):
                self._mark(self.vown, l, *self.cells_in(pts), net)
        if is_pad and item.HasHole():         # plated hole: hole-to-hole for vias
            for l in (F, B):
                for pts in self.polys(item, None, 0.25 + self.vdrill / 2 + 0.01, hole=True):
                    self._mark(self.vown, l, *self.cells_in(pts), net)

    def burn_board(self):
        for fp in self.board.GetFootprints():
            for p in fp.Pads():
                self.burn(p)
        for t in self.board.GetTracks():
            self.burn(t)

    def mask(self, items):
        """cells (per layer) whose centre is inside the copper of the given items"""
        m = np.zeros((2, self.ny, self.nx), bool)
        for it in items:
            for l, lid in enumerate(LAYER_IDS):
                if it.IsOnLayer(lid):
                    for pts in self.polys(it, lid, 0):
                        # shrink: only cells comfortably inside
                        jj, ii = self.cells_in(pts)
                        m[l, jj, ii] = True
        return m

    def penalise(self, arr, netname, layers, dist, cost):
        """add `cost` to arr (2, ny, nx) within `dist` of a net's copper on the given layers"""
        net = self.board.FindNet(netname).GetNetCode()
        items = [p for fp in self.board.GetFootprints() for p in fp.Pads() if p.GetNetCode() == net]
        items += [t for t in self.board.GetTracks() if t.GetNetCode() == net]
        for it in items:
            for l in layers:
                if it.IsOnLayer(LAYER_IDS[l]):
                    for pts in self.polys(it, LAYER_IDS[l], dist):
                        jj, ii = self.cells_in(pts)
                        arr[l, jj, ii] += cost

    # ------------------------------------------------------------ search
    def route(self, netname, starts, goal, cost, layers=(F, B), wide=False, via_ok=True,
              weight=1.4, limit=6_000_000, via_region=None, pen=None):
        """A* from start cells to goal cells.
        starts / goal: bool arrays (2, ny, nx).  cost: dict fh fv bh bv via turn.
        Returns a list of (layer, cell) or None."""
        net = self.board.FindNet(netname).GetNetCode()
        nx, ny, n2 = self.nx, self.ny, self.n2
        ok = (self.own == 0) | (self.own == net)
        if wide:   # wide track: the 4 neighbours must be legal as well
            o = ok.copy()
            o[:, 1:, :] &= ok[:, :-1, :]; o[:, :-1, :] &= ok[:, 1:, :]
            o[:, :, 1:] &= ok[:, :, :-1]; o[:, :, :-1] &= ok[:, :, 1:]
            ok = o
        for l in (F, B):
            if l not in layers:
                ok[l] = False
        vok = ((self.vown[0] == 0) | (self.vown[0] == net)) & ((self.vown[1] == 0) | (self.vown[1] == net)) & ok[0] & ok[1]
        if not via_ok:
            vok[:] = False
        if via_region is not None:
            vok &= via_region
        pas = ok.ravel().tobytes()
        vpas = vok.ravel().tobytes()
        gl = goal & ok
        gbytes = gl.ravel().tobytes()
        if not gl.any():
            return None
        js, is_ = np.nonzero(gl.any(0))
        gx0, gx1, gy0, gy1 = is_.min(), is_.max(), js.min(), js.max()
        pen = pen.ravel().tolist() if pen is not None and pen.any() else None
        cfh, cfv, cbh, cbv = cost["fh"], cost["fv"], cost["bh"], cost["bv"]
        step = ((cfh, cfv), (cbh, cbv))
        cvia, cturn = cost["via"], cost["turn"]
        mh = min(cfh, cbh) if F in layers else cbh
        mv = min(cfv, cbv) if F in layers else cbv
        if B not in layers:
            mh, mv = cfh, cfv

        def h(c):
            j, i = divmod(c, nx)
            dx = gx0 - i if i < gx0 else (i - gx1 if i > gx1 else 0)
            dy = gy0 - j if j < gy0 else (j - gy1 if j > gy1 else 0)
            return weight * (dx * mh + dy * mv)

        best = {}
        parent = {}
        heap = []
        st = starts & ok
        for l, j, i in zip(*np.nonzero(st)):
            c = int(j) * nx + int(i)
            for a in (0, 1):
                s = ((int(l) * 2 + a) * n2) + c
                best[s] = 0.0
                parent[s] = -1
                heapq.heappush(heap, (h(c), 0.0, s))
        closed = bytearray(4 * n2)
        expanded = 0
        push, pop = heapq.heappush, heapq.heappop
        while heap:
            f, g, s = pop(heap)
            if closed[s]:
                continue
            closed[s] = 1
            expanded += 1
            if expanded > limit:
                return None
            la, c = divmod(s, n2)
            l, a = la >> 1, la & 1
            if gbytes[l * n2 + c] and g > 0:
                path = []
                while s != -1:
                    la, c = divmod(s, n2)
                    path.append((la >> 1, c))
                    s = parent[s]
                path.reverse()
                out = [path[0]]
                for p in path[1:]:
                    if p != out[-1]:
                        out.append(p)
                return out
            j, i = divmod(c, nx)
            base = l * n2
            for c2, ax, valid in ((c - 1, 0, i > 0), (c + 1, 0, i < nx - 1), (c - nx, 1, j > 0), (c + nx, 1, j < ny - 1)):
                if not valid or not pas[base + c2]:
                    continue
                g2 = g + step[l][ax] + (cturn if ax != a else 0.0)
                if pen is not None:
                    g2 += pen[base + c2]
                s2 = ((l * 2 + ax) * n2) + c2
                if g2 < best.get(s2, 1e30):
                    best[s2] = g2
                    parent[s2] = s
                    push(heap, (g2 + h(c2), g2, s2))
            if vpas[c]:
                l2 = 1 - l
                g2 = g + cvia
                s2 = ((l2 * 2 + a) * n2) + c
                if g2 < best.get(s2, 1e30):
                    best[s2] = g2
                    parent[s2] = s
                    push(heap, (g2 + h(c), g2, s2))
        return None

    # ------------------------------------------------------------ committing
    def cxy(self, c):
        j, i = divmod(c, self.nx)
        return self.x0 + i * self.g, self.y0 + j * self.g

    def commit(self, netname, path, width, add_track, add_via):
        """turn a cell path into tracks/vias on the board; burn them into the maps"""
        items = []
        run = [path[0]]
        segs = []          # (layer, [cells])
        vias = []
        for p in path[1:]:
            if p[0] != run[-1][0]:
                segs.append(run)
                vias.append(p[1])
                run = [p]
            else:
                run.append(p)
        segs.append(run)
        for run in segs:
            if len(run) < 2:
                continue
            l = run[0][0]
            pts = [self.cxy(run[0][1])]
            prev_dir = None
            for a, b in zip(run, run[1:]):
                d = b[1] - a[1]
                if prev_dir is not None and d != prev_dir:
                    pts.append(self.cxy(a[1]))
                prev_dir = d
            pts.append(self.cxy(run[-1][1]))
            items += add_track(netname, LAYER_IDS[l], pts, width)
        for c in vias:
            items += add_via(netname, *self.cxy(c))
        for it in items:
            self.burn(it)
        return items
