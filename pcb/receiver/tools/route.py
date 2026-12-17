#!/usr/bin/env python3
"""Route proposer for the receiver: a small grid A* (0.05 mm, 0 / 45 / 90 degrees, 2 layers, vias) that reads the unrouted board
built by generate.py and prints the ROUTES / VIAS tables. The result is pasted into generate.py (the tables there are the
source of truth; this tool only proposes them), so nothing at build time depends on it.

    python3 pcb/receiver/tools/route.py --apply    # rewrites the ROUTES / VIAS block between the markers in generate.py
    python3 pcb/receiver/tools/route.py            # dry run: prints the lengths and writes nothing

Rules it keeps: 0.15 clearance to every foreign pad / track / via, via ring >= 0.15 from every SMD pad (mask dam), 0.35 from the
board edge, no 135 / 180 degree turns, hand-written pre-routes in generate.PRE are kept."""
import heapq
import math
import os
import sys

import numpy as np
import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import generate as g  # noqa: E402

G = 0.05
X0, Y0 = -6.5, -1.0
NX, NY = int(13.0 / G) + 1, int((g.L + 2.0) / G) + 1
CLR = 0.15
BODY_PEN = float(os.environ.get("BODY_PEN", "2.0"))      # extra cost per mm of top-layer track under the module
VIA_R = 0.25
EDGE = 0.2


def ix(x):
    return int(round((x - X0) / G))


def iy(y):
    return int(round((y - Y0) / G))


XS = X0 + np.arange(NX) * G
YS = Y0 + np.arange(NY) * G
GX, GY = np.meshgrid(XS, YS, indexing="ij")


class Item:
    def __init__(self, kind, net, layers, geom, ref=""):
        self.kind, self.net, self.layers, self.geom, self.ref = kind, net, layers, geom, ref


def dist_rect(cx, cy, hw, hh):
    dx = np.maximum(np.abs(GX - cx) - hw, 0)
    dy = np.maximum(np.abs(GY - cy) - hh, 0)
    return np.hypot(dx, dy)


def dist_circle(cx, cy, r):
    return np.maximum(np.hypot(GX - cx, GY - cy) - r, 0)


def dist_seg(a, b, hw):
    ax, ay = a
    bx, by = b
    dx, dy = bx - ax, by - ay
    l2 = dx * dx + dy * dy
    t = np.clip(((GX - ax) * dx + (GY - ay) * dy) / l2, 0, 1) if l2 else np.zeros_like(GX)
    return np.maximum(np.hypot(GX - (ax + t * dx), GY - (ay + t * dy)) - hw, 0)


def item_dist(it):
    k, g_ = it.kind, it.geom
    if k == "rect":
        return dist_rect(*g_)
    if k == "circle":
        return dist_circle(*g_)
    if k == "seg":
        return dist_seg(*g_)
    raise ValueError(k)


def load_board():
    g.ROUTES, g.VIAS = [], []
    g.OUT = os.path.join(os.path.expanduser("~/.cache/tmp/rt"), "route-base.kicad_pcb")
    g.build()
    b = pcbnew.LoadBoard(g.OUT)
    items, pads = [], {}
    for f in b.GetFootprints():
        for p in f.Pads():
            bb = p.GetBoundingBox()
            cx, cy = pcbnew.ToMM(p.GetPosition().x) - g.OX, pcbnew.ToMM(p.GetPosition().y) - g.OY
            hw, hh = pcbnew.ToMM(bb.GetWidth()) / 2, pcbnew.ToMM(bb.GetHeight()) / 2
            layers = []
            if p.IsOnLayer(pcbnew.F_Cu):
                layers.append(0)
            if p.IsOnLayer(pcbnew.B_Cu):
                layers.append(1)
            circ = p.GetShape() == pcbnew.PAD_SHAPE_CIRCLE
            it = Item("circle" if circ else "rect", p.GetNetname(), layers,
                      (cx, cy, hw) if circ else (cx, cy, hw, hh), f.GetReference() + "." + p.GetNumber())
            it.center = (cx, cy)
            it.size = (hw, hh)
            it.is_smd = True
            items.append(it)
            pads[it.ref] = it
    return b, items, pads


class Router:
    def __init__(self):
        self.board, self.items, self.pads = load_board()
        self.tracks = []        # (net, layer, width, [pts])
        self.vias = []          # (net, x, y)
        self.dist_cache = {}

    # --- obstacles
    def foreign_dist(self, net, layer):
        """distance field from every foreign copper object on this layer (edge to cell centre)"""
        d = np.full((NX, NY), 9.0)
        for it in self.items:
            if it.net == net and net:
                continue
            if layer not in it.layers:
                continue
            d = np.minimum(d, self.cached(it))
        for (n, l, w, pts) in self.tracks:
            if l != layer or (n == net):
                continue
            for a, b in zip(pts, pts[1:]):
                d = np.minimum(d, dist_seg(a, b, w / 2))
        for (n, x, y) in self.vias:
            if n == net:
                continue
            d = np.minimum(d, dist_circle(x, y, VIA_R))
        return d

    def cached(self, it):
        k = id(it)
        if k not in self.dist_cache:
            self.dist_cache[k] = item_dist(it)
        return self.dist_cache[k]

    def maps(self, net, width):
        hw = width / 2
        track_ok, via_ok = [], None
        fd = [self.foreign_dist(net, 0), self.foreign_dist(net, 1)]
        for l in (0, 1):
            ok = fd[l] >= CLR + hw - 1e-9
            # board edge
            ok &= (GX >= -g.W / 2 + EDGE + hw + 0.1) & (GX <= g.W / 2 - EDGE - hw - 0.1) & (GY >= EDGE + hw + 0.1) & (GY <= g.L - EDGE - hw - 0.1)
            track_ok.append(ok)
        vok = (fd[0] >= CLR + VIA_R - 1e-9) & (fd[1] >= CLR + VIA_R - 1e-9)
        # via ring keeps 0.15 from every SMD pad, own net or not
        pad_d = np.full((NX, NY), 9.0)
        for it in self.items:
            pad_d = np.minimum(pad_d, self.cached(it))
        vok &= pad_d >= CLR + VIA_R - 1e-9
        for (n, x, y) in self.vias:
            vok &= np.hypot(GX - x, GY - y) >= 0.65 - 1e-9
        vok &= (GX >= -g.W / 2 + EDGE + VIA_R + 0.05) & (GX <= g.W / 2 - EDGE - VIA_R - 0.05) & (GY >= EDGE + VIA_R + 0.05) & (GY <= g.L - EDGE - VIA_R - 0.05)
        return track_ok, vok

    # --- search
    DIRS = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)]

    def search(self, sources, goals, track_ok, via_ok, via_cost=1.2, bend45=0.04, bend90=0.25, layer_pref=None):
        """sources: set of (layer, i, j); goals: set of (layer, i, j). returns list of (layer, i, j) or None"""
        if layer_pref is None:
            layer_pref = (0.0, 0.01)
        gl = list(goals)
        gset = set(goals)
        pen = np.zeros((NX, NY))                       # top-layer copper under the module body costs extra (datasheet: keep signal lines off the area below the module)
        pen[(GX >= -5.5) & (GX <= 1.6) & (GY >= 10.85)] = BODY_PEN * G
        gxy = np.array([(i, j) for (_, i, j) in gl])

        def h(i, j):
            if len(gxy) > 40:
                return 0.0
            dx = np.abs(gxy[:, 0] - i)
            dy = np.abs(gxy[:, 1] - j)
            return float(np.min((np.maximum(dx, dy) + 0.4142 * np.minimum(dx, dy)))) * G

        pq, best, prev = [], {}, {}
        for s in sources:
            st = (s[0], s[1], s[2], -1)
            best[st] = 0.0
            heapq.heappush(pq, (h(s[1], s[2]), 0.0, st))
        while pq:
            f, gc, st = heapq.heappop(pq)
            if best.get(st, 1e9) < gc - 1e-12:
                continue
            l, i, j, d = st
            if (l, i, j) in gset:
                path = [(l, i, j)]
                while st in prev:
                    st = prev[st]
                    path.append((st[0], st[1], st[2]))
                return path[::-1]
            # via
            if d != -2 and via_ok[i, j] and track_ok[1 - l][i, j]:
                ns = (1 - l, i, j, -2)
                ng = gc + via_cost
                if ng < best.get(ns, 1e9):
                    best[ns] = ng
                    prev[ns] = st
                    heapq.heappush(pq, (ng + h(i, j), ng, ns))
            for k, (di, dj) in enumerate(self.DIRS):
                ni, nj = i + di, j + dj
                if not (0 <= ni < NX and 0 <= nj < NY) or not track_ok[l][ni, nj]:
                    continue
                if di and dj and not (track_ok[l][i + di, j] and track_ok[l][i, j + dj]):
                    continue
                step = G * (1.41421356 if (di and dj) else 1.0) + layer_pref[l] * G + (pen[ni, nj] if l == 0 else 0.0)
                turn = 0.0
                if d >= 0:
                    t = min((k - d) % 8, (d - k) % 8)
                    if t >= 2:                       # only 0 / 45 degree bends (no 90 corners, no staircases)
                        continue
                    turn = bend45 if t == 1 else (bend90 if t == 2 else 0.0)
                ns = (l, ni, nj, k)
                ng = gc + step + turn
                if ng < best.get(ns, 1e9):
                    best[ns] = ng
                    prev[ns] = st
                    heapq.heappush(pq, (ng + h(ni, nj), ng, ns))
        return None

    # --- nets
    def pad_cells(self, it, layer, hw, track_ok=None):
        cx, cy = it.center
        if it.kind == "circle":
            pw, ph = it.size[0], it.size[0]
        else:
            pw, ph = it.size
        i0, i1 = ix(cx - pw + hw), ix(cx + pw - hw)
        j0, j1 = iy(cy - ph + hw), iy(cy + ph - hw)
        cells = []
        for i in range(min(i0, i1), max(i0, i1) + 1):
            for j in range(min(j0, j1), max(j0, j1) + 1):
                cells.append((layer, i, j))
        if not cells:
            cells = [(layer, ix(cx), iy(cy))]
        return cells

    def route_net(self, net, refs, width, order=None, via_cost=1.2, widths=None):
        pads = [self.pads[r] for r in refs]
        tree = set()
        done = set()
        # existing copper of this net is a source
        for (n, l, w, pts) in self.tracks:
            if n == net:
                for a, b in zip(pts, pts[1:]):
                    for c in self.line_cells(l, a, b):
                        tree.add(c)
        for (n, x, y) in self.vias:
            if n == net:
                tree.add((0, ix(x), iy(y)))
                tree.add((1, ix(x), iy(y)))
        first = pads[0]
        for l in first.layers:
            hw = min(first.size[0], first.size[1] if first.kind != "circle" else first.size[0])
            tree.update(self.pad_cells(first, l, min(width / 2, hw)))
        done.add(first.ref)
        remaining = [p for p in pads[1:]]
        results = []
        while remaining:
            best = None
            for w in (widths or [width]):
                track_ok, via_ok = self.maps(net, w)
                # sources: tree cells; goals: cells of each remaining pad
                goals = {}
                for p in remaining:
                    for l in p.layers:
                        for c in self.pad_cells(p, l, min(w / 2, p.size[0]), track_ok):
                            goals[c] = p
                src = {c for c in tree if track_ok[c[0]][c[1], c[2]] or True}
                path = self.search(src, set(goals), track_ok, via_ok, via_cost=via_cost)
                if path:
                    best = (w, path, goals[path[-1]])
                    break
            if not best:
                return False, [p.ref for p in remaining]
            w, path, pad = best
            self.commit(net, w, path)
            for c in path:
                tree.add(c)
            for l in pad.layers:
                tree.update(self.pad_cells(pad, l, w / 2))
            remaining.remove(pad)
        return True, []

    def line_cells(self, l, a, b):
        n = max(int(round(max(abs(b[0] - a[0]), abs(b[1] - a[1])) / G)), 1)
        return [(l, ix(a[0] + (b[0] - a[0]) * k / n), iy(a[1] + (b[1] - a[1]) * k / n)) for k in range(n + 1)]

    def commit(self, net, width, path):
        seg, cur = [], []
        last = None
        for (l, i, j) in path:
            if last and last[0] != l:       # via
                x, y = X0 + i * G, Y0 + j * G
                self.vias.append((net, round(x, 3), round(y, 3)))
                if len(cur) > 1:
                    self.tracks.append((net, last[0], width, simplify(cur)))
                cur = []
            cur.append((round(X0 + i * G, 3), round(Y0 + j * G, 3)))
            last = (l, i, j)
        if len(cur) > 1:
            self.tracks.append((net, last[0], width, simplify(cur)))


def simplify(pts):
    out = [pts[0]]
    for p in pts[1:]:
        if len(out) >= 2:
            a, b = out[-2], out[-1]
            d1 = (round(b[0] - a[0], 3), round(b[1] - a[1], 3))
            d2 = (round(p[0] - b[0], 3), round(p[1] - b[1], 3))
            if d1[0] * d2[1] - d1[1] * d2[0] == 0 and d1[0] * d2[0] + d1[1] * d2[1] > 0:
                out[-1] = p
                continue
        out.append(p)
    return out


F, B = pcbnew.F_Cu, pcbnew.B_Cu
# hand-written pre-routes (kept as they are): plug VBUS tie over the top, shield ties
ESD_W = float(os.environ.get("ESD_W", "1.1"))      # west excursion of the D+ clamp-to-resistor leg: sets the length match
ESD_DP_PTS = [(2.9, 7.9), (2.9, 8.0), (2.9 - ESD_W, 8.0 + ESD_W), (2.9 - ESD_W, 8.1 + ESD_W), (3.0 - ESD_W, 8.2 + ESD_W), (2.9, 8.2 + ESD_W)]
PRE = [
    ("VBUS", 0, 0.3, [(-1.25, 1.7), (-1.25, 0.7), (-1.1, 0.55), (0.6, 0.55), (0.75, 0.7), (0.75, 1.7)]),
    ("GND", 0, 0.3, [(-2.75, 1.7), (-2.75, 1.1), (-3.05, 0.8), (-3.575, 0.8)]),
    ("GND", 0, 0.3, [(2.75, 1.7), (2.75, 1.1), (3.05, 0.8), (3.575, 0.8)]),
    # USB pair (hand-written): plug -> ESD clamp as a parallel 45 degree fan-out 0.4 mm apart; clamp -> 22 ohm -> module.
    # D- crosses D+ once (the module has D+ below D-, the plug has D+ left of D-): a short hop on the bottom layer at the module.
    ("USB_DP", 0, 0.2, [(1.75, 1.7), (1.75, 2.37), (2.75, 3.37), (2.75, 4.9)]),
    ("USB_DM", 0, 0.2, [(2.25, 1.7), (2.25, 2.3), (4.55, 4.6), (4.55, 5.0)]),
    ("ESD_DP", 0, 0.2, ESD_DP_PTS),
    ("ESD_DM", 0, 0.2, [(4.4, 7.9), (4.4, 9.4)]),
    ("DP", 0, 0.2, [(3.0, 10.41), (2.5, 10.41), (2.1, 10.81), (2.1, 13.2), (1.7, 13.6), (0.9, 13.6)]),
    ("DM", 0, 0.2, [(4.2, 10.41), (4.2, 10.69), (3.9, 10.99), (2.75, 10.99), (2.45, 11.29), (2.45, 12.4), (2.6, 12.55), (2.6, 12.8)]),
    ("DM", 1, 0.2, [(2.6, 12.8), (1.45, 12.8)]),
    ("DM", 0, 0.2, [(1.45, 12.8), (0.9, 12.8)]),
]
PREVIAS = [("DM", 2.6, 12.8), ("DM", 1.45, 12.8)]
FIRST = {"VBUS": "J1.A4"}          # pad the pre-routed copper already touches
NETS = [  # net, widths to try, via cost
    ("CC", [0.2], 6.0),
    ("VBUS", [0.3, 0.2], 8.0), ("VBUSF", [0.3, 0.2], 6.0), ("+3V3", [0.3, 0.2], 6.0),
    ("LED_A", [0.2], 4.0), ("LED", [0.2], 3.0), ("BTN", [0.2], 3.0),
    ("RESET", [0.2], 2.0), ("SWDIO", [0.2], 2.0), ("SWCLK", [0.2], 2.0),
]


def net_pads():
    nets = {}
    for ref, row in g.PARTS.items():
        for num, net in row[6].items():
            nets.setdefault(g.netname(net), []).append(f"{ref}.{num}")
    for ref, net, *_ in g.SWD:
        nets.setdefault(net, []).append(f"{ref}.1")
    return nets


def route_all(r, nets, order, passes=2):
    store = {}
    for p in range(passes):
        for net, widths, vc in order:
            if net in store:                         # rip up this net, keep the rest
                tr, vi = store[net]
                r.tracks = [t for t in r.tracks if t not in tr]
                r.vias = [v for v in r.vias if v not in vi]
            refs = list(nets[net])
            if net in FIRST:
                refs.remove(FIRST[net])
                refs = [FIRST[net]] + refs
            t0, v0 = len(r.tracks), len(r.vias)
            ok, left = r.route_net(net, refs, widths[0], via_cost=vc, widths=widths)
            store[net] = (r.tracks[t0:], r.vias[v0:])
            if p == passes - 1:
                print(("ok   " if ok else "FAIL ") + net, left if not ok else "", f"{len(store[net][1])} vias", flush=True)
    return store


def gnd_stubs(r, nets, only=None):
    """every GND pad gets a short track and a via to the poured plane (the pour is not an obstacle here)"""
    for ref in nets["GND"]:
        if only and not only(ref):
            continue
        pad = r.pads[ref]
        if ref in ("J1.A1", "J1.A12") or ref.startswith("J1.S1"):
            continue
        track_ok, via_ok = r.maps("GND", 0.2)
        track_ok[1][:] = False                      # stubs stay on the top layer
        near = np.hypot(GX - pad.center[0], GY - pad.center[1]) < 3.0
        goals = {(0, i, j) for i, j in zip(*np.nonzero(via_ok & near & track_ok[0]))}
        src = set(r.pad_cells(pad, 0, 0.1))
        if not goals:
            print('FAIL gnd stub (no via spot)', ref)
            continue
        path = r.search(src, goals, track_ok, via_ok, via_cost=0.0)
        if not path:
            print("FAIL gnd stub", ref)
            continue
        l, i, j = path[-1]
        pts = simplify([(round(X0 + a * G, 3), round(Y0 + b * G, 3)) for (_, a, b) in path])
        if len(pts) > 1:
            r.tracks.append(("GND", 0, 0.2, pts))
        r.vias.append(("GND", round(X0 + i * G, 3), round(Y0 + j * G, 3)))


def main():
    r = Router()
    for t in PRE:
        r.tracks.append(t)
    r.vias += PREVIAS
    nets = net_pads()
    power = [n for n in NETS if n[0] in ("CC", "VBUS", "VBUSF", "+3V3")]
    rest = [n for n in NETS if n not in power]
    route_all(r, nets, power, passes=int(os.environ.get("PASSES", "2")))
    gnd_stubs(r, nets, only=lambda ref: not ref.startswith("U1."))
    route_all(r, nets, rest, passes=int(os.environ.get("PASSES", "2")))
    gnd_stubs(r, nets, only=lambda ref: ref.startswith("U1."))
    if "--apply" in sys.argv:
        text = "ROUTES = [\n"
        for (n, l, w, pts) in r.tracks:
            text += f"    ({n!r}, {'F' if l == 0 else 'B'}, {w}, {pts}),\n"
        text += "]\nVIAS = [\n"
        for (n, x, y) in r.vias:
            text += f"    ({n!r}, {x}, {y}),\n"
        text += "]\n"
        gp = os.path.join(HERE, "generate.py")
        src = open(gp).read()
        a_ = src.index("# ROUTES BEGIN")
        a_ = src.index("\n", a_) + 1
        b_ = src.index("# ROUTES END")
        open(gp, "w").write(src[:a_] + text + src[b_:])
        print("rewrote the ROUTES / VIAS block in", gp)
    ln = {}
    for (n, l, w, pts) in r.tracks:
        ln[n] = ln.get(n, 0) + sum(math.hypot(b[0] - a[0], b[1] - a[1]) for a, b in zip(pts, pts[1:]))
    dp, dm = ln["USB_DP"] + ln["ESD_DP"] + ln["DP"], ln["USB_DM"] + ln["ESD_DM"] + ln["DM"]
    print(f"USB track length D+ {dp:.2f} mm, D- {dm:.2f} mm, skew {dm - dp:+.2f} mm (pad to pad through the clamp and the 22 ohm parts not counted)")


if __name__ == "__main__":
    main()
