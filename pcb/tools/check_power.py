#!/usr/bin/env python3
"""Power-integrity audit: copper width vs current (IPC-2221), resistive drop to the sensors, decoupling placement.

    python3 tools/check_power.py [--pcb kicad/steno.kicad_pcb] [--strict]

Model (all numbers are assumptions with their source; none is measured on a built board):
 * Currents (pcb/README.md 5.4 "Power"): 76 sensors 1.4 mA each (2 x the 0.7 mA typical; the datasheet gives no
   maximum, UNVERIFIED), 10 muxes 0.1 mA each, VDDA + VREF+ 5.9 mA (DS11853 Table 67), MCU + HS PHY 220 mA spread over its
   +3V3 pins (170 mA all peripherals on + 50.2 mA PHY).  The +3V3A rail is fed through R333 / FB1 from +3V3, and the gated sensor / mux rail
   +3V3S through the switch Q703 from +3V3A.  VBUS carries
   the whole 333 mA planning load; the port may supply 500 mA, which is what the VBUS tracks are checked for.
 * Copper: rho 1.72e-8 ohm m (20 C), thickness from the board stackup (outer 35 um = 0.49 mohm/sq, inner 15.2 um =
   1.13 mohm/sq), vias 0.3 mm drill with 25 um plating.  Zones are meshed on 1 mm cells; every track, via and pad of the net
   is a resistor / node and the network is solved (Kirchhoff, conjugate gradient).  Passive parts (R333, FB1, the LDO)
   are the source boundaries, not copper.
 * IPC-2221: I = k dT^0.44 A^0.725 (A in mil^2; k 0.048 external, 0.024 internal; dT 10 C): the width a track needs for
   the current the solver puts through it.
Checks (limits in the LIMITS block below):
 1. every track segment of VBUS_RAW / VBUS is at least the IPC width for 0.5 A; every +3V3 / +3V3S segment at least the
    IPC width for its solved current;
 2. copper drop from the +3V3S entry (Q703 output) to the farthest sensor <= 10 mV (ratiometric sensors: the 2-layer board,
    pcb/HISTORY.md 3, accepted 9 mV, about 4 LSB, static, removed by calibration), and from the +3V3 source to the farthest MCU VDD pin <= 33 mV
    (1 % of 3.3 V);
 3. every MCU VDD / VDDA / VCAP / VDD12OTGHS pin has a capacitor of its own net within 5 mm (pad centre to pad centre;
    ~1 nH/mm of trace puts 5 mm at ~7 ohm at the 216 MHz core clock, against 0.3 ohm for the capacitor itself);
 4. every sensor has its parts as the schematic intends: 100 nF between its +3V3S and GND within 5 mm, 2.2 k from its
    output (RAW) to SENSE, 22 nF from SENSE to GND, sensor pad 3 on GND.
Pins listed in pcb/audit_known.json do not fail the run unless --strict.  Exit 1 on any other finding; one summary line."""
import argparse
import math
import os
import re
import sys

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbq  # noqa: E402
from pcbq import pcbnew, M  # noqa: E402

RHO = 1.72e-8                       # ohm m, copper at 20 C
VIA_PLATING = 25e-6                 # m
LIMITS = {"vbus_a": 0.5, "dT": 10.0, "sensor_drop_v": 0.010, "mcu_drop_v": 0.033, "cap_mm": 5.0, "sensor_cap_mm": 5.0}
LOADS = {"sensor_a": 1.4e-3, "mux_a": 0.1e-3, "vdda_a": 5.9e-3, "mcu_a": 0.220}
CELL = 1.0                          # mm, zone mesh


# ------------------------------------------------------------------ IPC-2221
def ipc_width_mm(i_a, thick_mm, dT=10.0, internal=False):
    """track width (mm) that carries i_a for a dT temperature rise: I = k dT^0.44 A^0.725, A mil^2"""
    k = 0.024 if internal else 0.048
    area_mil2 = (i_a / (k * dT ** 0.44)) ** (1 / 0.725)
    return area_mil2 / (thick_mm / 0.0254 * 1000.0) * 0.0254 if False else area_mil2 / (thick_mm * 1000 / 25.4) * 25.4 / 1000.0


def ipc_current_a(width_mm, thick_mm, dT=10.0, internal=False):
    k = 0.024 if internal else 0.048
    a_mil2 = (width_mm * 1000 / 25.4) * (thick_mm * 1000 / 25.4)
    return k * dT ** 0.44 * a_mil2 ** 0.725


def copper_thickness(pcb_path):
    txt = open(pcb_path).read()
    return {n: float(t) for n, t in re.findall(r'\(layer "([^"]+\.Cu)"\s*\(type "copper"\)\s*\(thickness ([\d.]+)\)', txt)}


# ------------------------------------------------------------------ network
class Net:
    """resistor network of one net: nodes keyed by hashable ids, ideal merges by union-find, resistors (u, v, ohm, tag)"""

    def __init__(self):
        self.par = {}
        self.res = []

    def find(self, a):
        self.par.setdefault(a, a)
        while self.par[a] != a:
            self.par[a] = self.par[self.par[a]]
            a = self.par[a]
        return a

    def union(self, a, b):
        self.par[self.find(a)] = self.find(b)

    def r(self, a, b, ohm, tag=None):
        self.res.append((a, b, max(ohm, 1e-9), tag))


def build(b, net_name, thick, snap=2000):
    """resistor network of one net's tracks, vias, pads and zones.  Returns (Net, pad_node {(ref, pad): key},
    seg_tag {tag: (track, layer name)})"""
    n = Net()
    segs, vias = pcbq.tracks(b)
    segs = [t for t in segs if t.GetNetname() == net_name and t.GetLength() > 0]
    vias = [v for v in vias if v.GetNetname() == net_name]
    pads = [(f.GetReference(), p) for f in b.GetFootprints() for p in f.Pads() if p.GetNetname() == net_name]
    key = lambda layer, p: ("t", layer, round(p.x / snap), round(p.y / snap))  # noqa: E731
    pad_node = {}
    for ref, p in pads:
        pad_node[(ref, p.GetNumber(), id(p))] = ("p", ref, p.GetNumber(), id(p))
    # vias join the layers at one node each
    vnode = {}
    for i, v in enumerate(vias):
        vnode[i] = ("v", i)
    layers = [l for l in pcbq.cu_layers(b)]

    def join_point(layer, p, node):
        """merge `node` with whatever else of the net sits at p on layer: a pad, a via"""
        for (ref, q) in pads:
            if q.IsOnLayer(layer) and q.GetEffectiveShape(layer).Collide(p, 1):
                n.union(node, ("p", ref, q.GetNumber(), id(q)))
        for i, v in enumerate(vias):
            if v.GetEffectiveShape(layer).Collide(p, 1):
                n.union(node, vnode[i])

    seg_tag = {}
    taps = {}
    for idx, t in enumerate(segs):
        taps[idx] = [(0.0, t.GetStart()), (1.0, t.GetEnd())]
    # an end (or a via centre) that lands on the side of another segment splits that segment there
    for idx, t in enumerate(segs):
        for p in (t.GetStart(), t.GetEnd()):
            for j, c in enumerate(segs):
                if j == idx or c.GetLayer() != t.GetLayer():
                    continue
                if c.GetEffectiveShape().Collide(p, 1):
                    cs, ce = c.GetStart(), c.GetEnd()
                    dx, dy = ce.x - cs.x, ce.y - cs.y
                    u = ((p.x - cs.x) * dx + (p.y - cs.y) * dy) / float(dx * dx + dy * dy)
                    if 0.001 < u < 0.999:
                        taps[j].append((u, p))
    for i, v in enumerate(vias):
        p = v.GetPosition()
        for j, c in enumerate(segs):
            if c.GetEffectiveShape().Collide(p, 1):
                cs, ce = c.GetStart(), c.GetEnd()
                dx, dy = ce.x - cs.x, ce.y - cs.y
                u = ((p.x - cs.x) * dx + (p.y - cs.y) * dy) / float(dx * dx + dy * dy)
                if 0.001 < u < 0.999:
                    taps[j].append((u, p))
    for idx, t in enumerate(segs):
        layer = t.GetLayer()
        th = thick[b.GetLayerName(layer)] * 1e-3
        pts = sorted(taps[idx], key=lambda x: x[0])
        for (u0, p0), (u1, p1) in zip(pts, pts[1:]):
            L = math.hypot(p1.x - p0.x, p1.y - p0.y) / M * 1e-3
            a, c = key(layer, p0), key(layer, p1)
            tag = len(seg_tag)
            seg_tag[tag] = (t, b.GetLayerName(layer))
            n.r(a, c, RHO * L / (t.GetWidth() / M * 1e-3 * th) if L > 0 else 1e-9, tag)
        for (u, p) in pts:
            join_point(layer, p, key(layer, p))
    for i, v in enumerate(vias):
        p = v.GetPosition()
        d = v.GetDrillValue() / M * 1e-3
        h = 1.2e-3                                           # board thickness
        r_via = RHO * h / (math.pi * d * VIA_PLATING)
        for layer in layers:
            node = key(layer, p)
            if node in n.par or any(r_[0] == node or r_[1] == node for r_ in n.res):
                n.r(vnode[i], node, r_via / 2, None)
        n.find(vnode[i])
    for ref, p in pads:
        n.find(("p", ref, p.GetNumber(), id(p)))
    return n, pad_node, seg_tag, vias, pads


def add_zones(n, b, net_name, thick, vias, pads):
    """mesh the filled zones of the net on 1 mm cells; link vias and pads to the cell under them"""
    nodes_by_layer = {}
    for z in pcbq.zones(b):
        if z.GetNetname() != net_name:
            continue
        for layer in pcbq.cu_layers(b):
            if not z.IsOnLayer(layer) or not z.HasFilledPolysForLayer(layer):
                continue
            ps = z.GetFilledPolysList(layer)
            bb = ps.BBox()
            rs = RHO / (thick[b.GetLayerName(layer)] * 1e-3)         # ohm per square
            x0, y0 = bb.GetX(), bb.GetY()
            nx, ny = int(bb.GetWidth() / M / CELL) + 1, int(bb.GetHeight() / M / CELL) + 1
            step = int(CELL * M)
            inside = np.zeros((nx, ny), bool)
            for i in range(nx):
                for j in range(ny):
                    inside[i, j] = ps.Collide(pcbnew.VECTOR2I(x0 + i * step + step // 2, y0 + j * step + step // 2), 0)
            cell = lambda i, j, L=layer, z_=id(z): ("z", z_, L, i, j)  # noqa: E731
            for i in range(nx):
                for j in range(ny):
                    if not inside[i, j]:
                        continue
                    if i + 1 < nx and inside[i + 1, j]:
                        n.r(cell(i, j), cell(i + 1, j), rs)
                    if j + 1 < ny and inside[i, j + 1]:
                        n.r(cell(i, j), cell(i, j + 1), rs)
            nodes_by_layer.setdefault(layer, []).append((inside, x0, y0, nx, ny, step, cell))
    # links: via at every layer it touches, pad on its own layer
    def link(node, layer, p):
        for (inside, x0, y0, nx, ny, step, cell) in nodes_by_layer.get(layer, ()):
            ci, cj = (p.x - x0) // step, (p.y - y0) // step
            best = None
            for di in range(-2, 3):
                for dj in range(-2, 3):
                    i, j = ci + di, cj + dj
                    if 0 <= i < nx and 0 <= j < ny and inside[i, j]:
                        d = abs(di) + abs(dj)
                        if best is None or d < best[0]:
                            best = (d, i, j)
            if best:
                n.r(node, cell(best[1], best[2]), 1e-6 + best[0] * 1e-4)
                return
    for i, v in enumerate(vias):
        for layer in nodes_by_layer:
            link(("v", i), layer, v.GetPosition())
    for ref, p in pads:
        for layer in nodes_by_layer:
            if p.IsOnLayer(layer):
                link(("p", ref, p.GetNumber(), id(p)), layer, p.GetPosition())


def solve(n, sources, loads):
    """potentials (volts below the source) of every node: sources = [node], loads = {node: amps}.
    Returns (drop {root: v}, current of every resistor [(tag, amps)], unreachable load nodes)"""
    roots = {}
    ids = []
    for a, c, r, tag in n.res:
        for x in (a, c):
            rx = n.find(x)
            if rx not in roots:
                roots[rx] = len(roots)
                ids.append(rx)
    src = {n.find(s) for s in sources}
    # component of the source
    adj = {}
    for a, c, r, tag in n.res:
        ra, rc = n.find(a), n.find(c)
        if ra != rc:
            adj.setdefault(ra, []).append(rc)
            adj.setdefault(rc, []).append(ra)
    seen = set(src)
    stack = list(src)
    while stack:
        u = stack.pop()
        for w in adj.get(u, ()):
            if w not in seen:
                seen.add(w)
                stack.append(w)
    unreachable = [k for k in loads if n.find(k) not in seen]
    idx = {r: i for i, r in enumerate(x for x in ids if x in seen and x not in src)}
    N = len(idx)
    ea, eb, g, tg = [], [], [], []
    for a, c, r, tag in n.res:
        ra, rc = n.find(a), n.find(c)
        if ra == rc or ra not in seen:
            continue
        ea.append(idx.get(ra, -1))
        eb.append(idx.get(rc, -1))
        g.append(1.0 / r)
        tg.append(tag)
    ea, eb, g = np.array(ea), np.array(eb), np.array(g)
    cur = np.zeros(N)
    for k, i_a in loads.items():
        rk = n.find(k)
        if rk in idx:
            cur[idx[rk]] += i_a
    diag = np.zeros(N)
    for arr in (ea, eb):
        m = arr >= 0
        np.add.at(diag, arr[m], g[m])

    def matvec(x):
        y = diag * x
        m = (ea >= 0) & (eb >= 0)
        np.add.at(y, ea[m], -g[m] * x[eb[m]])
        np.add.at(y, eb[m], -g[m] * x[ea[m]])
        return y
    x = np.zeros(N)
    r_ = cur - matvec(x)
    z = r_ / diag
    p_ = z.copy()
    rz = r_ @ z
    for it in range(20000):
        Ap = matvec(p_)
        al = rz / (p_ @ Ap)
        x += al * p_
        r_ -= al * Ap
        if np.abs(r_).max() < 1e-12:
            break
        z = r_ / diag
        rz2 = r_ @ z
        p_ = z + (rz2 / rz) * p_
        rz = rz2
    drop = {r: x[i] for r, i in idx.items()}
    for s in src:
        drop[s] = 0.0
    currents = []
    for k in range(len(g)):
        va = drop.get(n.find_root_hint, 0) if False else None
    cur_list = []
    inv = {i: r for r, i in idx.items()}
    for k in range(len(g)):
        va = x[ea[k]] if ea[k] >= 0 else 0.0
        vb = x[eb[k]] if eb[k] >= 0 else 0.0
        cur_list.append((tg[k], abs(va - vb) * g[k]))
    return drop, cur_list, unreachable, it


# ------------------------------------------------------------------ the checks
def sensors(b):
    """{key id: footprint} of the Hall sensors (SC4702, one per key)"""
    return {f.GetReference(): f for f in b.GetFootprints() if f.GetValue().startswith("SC4702") or f.GetValue().startswith("AH49")}


def rail_solution(b, thick, net_name, source_pads, load_fn):
    n, pad_node, seg_tag, vias, pads = build(b, net_name, thick)
    add_zones(n, b, net_name, thick, vias, pads)
    src = [("p", ref, q.GetNumber(), id(q)) for ref, q in pads if (ref, q.GetNumber()) in source_pads]
    loads = {}
    for ref, q in pads:
        i = load_fn(ref, q)
        if i:
            loads[("p", ref, q.GetNumber(), id(q))] = loads.get(("p", ref, q.GetNumber(), id(q)), 0) + i
    if not src:
        raise RuntimeError("no source pad %s on net %s" % (sorted(source_pads), net_name))
    drop, cur, unreach, its = solve(n, src, loads)
    return n, drop, cur, seg_tag, loads, unreach


def check_widths(b, thick, cur, seg_tag, dT=10.0):
    """[(net, layer, x, y, width, need, amps)] segments narrower than IPC-2221 needs for the solved current"""
    out = []
    worst = {}
    for tag, a in cur:
        if tag is None:
            continue
        t, ln = seg_tag[tag]
        worst[id(t)] = (max(a, worst.get(id(t), (0, 0))[0]), t, ln)
    for _, (a, t, ln) in worst.items():
        need = ipc_width_mm(a, thick[ln], dT, internal=ln.startswith("In"))
        if t.GetWidth() / M < need - 1e-6:
            out.append((t.GetNetname(), ln, t.GetStart().x / M, t.GetStart().y / M, t.GetWidth() / M, need, a))
    return out


def check_vbus(b, thick, amps=None, dT=10.0):
    amps = LIMITS["vbus_a"] if amps is None else amps
    out = []
    segs, _ = pcbq.tracks(b)
    for t in segs:
        if t.GetNetname() in ("VBUS", "VBUS_RAW"):
            ln = b.GetLayerName(t.GetLayer())
            need = ipc_width_mm(amps, thick[ln], dT, internal=ln.startswith("In"))
            if t.GetWidth() / M < need - 1e-6:
                out.append((t.GetNetname(), ln, t.GetStart().x / M, t.GetStart().y / M, t.GetWidth() / M, need, amps))
    return out


def mcu_supply_caps(b, limit=None, mcu="U300"):
    """[(pin, net, nearest cap ref, mm)] supply pins of the MCU whose nearest capacitor of the same net is farther than limit"""
    limit = limit or LIMITS["cap_mm"]
    u = b.FindFootprintByReference(mcu)
    out, ok = [], 0
    for p in u.Pads():
        n = p.GetNetname()
        if not (n in ("+3V3", "+3V3A", "+3V3S") or n.startswith(("VCAP", "VDD"))) or n == "VDDA":
            continue
        if n in ("+3V3A",) and p.GetNumber() not in ("20", "21"):
            continue
        best = (1e9, "-")
        for f in b.GetFootprints():
            if f.GetReference().startswith("C") and len(f.Pads()) == 2:
                for q in f.Pads():
                    if q.GetNetname() == n and any(o.GetNetname() == "GND" for o in f.Pads() if o.GetNumber() != q.GetNumber()):
                        d = math.hypot((p.GetPosition().x - q.GetPosition().x) / M, (p.GetPosition().y - q.GetPosition().y) / M)
                        best = min(best, (d, f.GetReference()))
        if best[0] > limit:
            out.append((p.GetNumber(), n, best[1], best[0]))
        else:
            ok += 1
    return out, ok


def check_sensor_parts(b, limit=None):
    """[problem] per sensor: 100 nF +3V3S-GND near it, 2.2 k RAW-SENSE, 22 nF SENSE-GND, pad 3 GND"""
    limit = limit or LIMITS["sensor_cap_mm"]
    prob = []
    pads_by_net = {}
    for f in b.GetFootprints():
        for p in f.Pads():
            pads_by_net.setdefault(p.GetNetname(), []).append((f, p))
    n_ok = 0
    for ref, s in sorted(sensors(b).items()):
        pn = {p.GetNumber(): p for p in s.Pads()}
        raw = pn["2"].GetNetname()
        if pn["1"].GetNetname() != "+3V3S" or pn["3"].GetNetname() != "GND" or not raw.startswith("RAW_"):
            prob.append("%s pads are %s / %s / %s, not +3V3S / RAW / GND" % (ref, pn["1"].GetNetname(), raw, pn["3"].GetNetname()))
            continue
        sense = "SENSE_" + raw[4:]

        def two_pin(value, a, c):
            for f, p in pads_by_net.get(a, ()):
                if f.GetValue() == value and len(f.Pads()) == 2:
                    o = [x for x in f.Pads() if x.GetNumber() != p.GetNumber()][0]
                    if o.GetNetname() == c:
                        yield f, p
        r = list(two_pin("2.2k", raw, sense))
        c22 = list(two_pin("22n", sense, "GND"))
        c100 = [(f, p) for f, p in two_pin("100n", "+3V3S", "GND")
                if math.hypot((p.GetPosition().x - pn["1"].GetPosition().x) / M, (p.GetPosition().y - pn["1"].GetPosition().y) / M) <= limit]
        if len(r) != 1:
            prob.append("%s: %d 2.2k resistors between %s and %s" % (ref, len(r), raw, sense))
        if len(c22) != 1:
            prob.append("%s: %d 22n capacitors between %s and GND" % (ref, len(c22), sense))
        if len(c100) < 1:
            prob.append("%s: no 100n between +3V3S and GND within %.1f mm of its supply pad" % (ref, limit))
        if len(r) == 1 and len(c22) == 1 and len(c100) >= 1:
            n_ok += 1
    return prob, n_ok


def analyse(b, pcb_path, strict=False):
    thick = copper_thickness(pcb_path)
    res = {"problems": [], "info": {}}
    pr = res["problems"]
    for w in check_vbus(b, thick):
        pr.append("VBUS segment %s %s (%.2f, %.2f) %.3f mm < IPC %.3f mm for %.2f A" % w)
    # +3V3: from the regulator output to the MCU supply pins and the +3V3A feed
    def load33(ref, q):
        if ref == "U300":
            return LOADS["mcu_a"] / 7
        if ref in ("R333", "FB1") and q.GetNumber() == "1":
            return None
        return 0
    n_sense = len(sensors(b))
    i_3v3a = n_sense * LOADS["sensor_a"] + 10 * LOADS["mux_a"] + LOADS["vdda_a"]

    def load33b(ref, q):
        if ref == "U300":
            return LOADS["mcu_a"] / 7
        if ref == "R333" and q.GetNumber() == "1":
            return i_3v3a
        return 0
    n33, drop, cur, seg_tag, loads, unreach = rail_solution(b, thick, "+3V3", {("U301", "2")}, load33b)
    for u in unreach:
        pr.append("+3V3 load %s is not connected to the regulator output" % (u[1:3],))
    mcu_drop = max([drop.get(n33.find(k), 0) for k in loads if k[1] == "U300"] or [0])
    res["info"]["mcu_drop_mv"] = mcu_drop * 1e3
    if mcu_drop > LIMITS["mcu_drop_v"]:
        pr.append("+3V3 copper drop to the farthest MCU VDD pin %.1f mV > %.0f mV" % (mcu_drop * 1e3, LIMITS["mcu_drop_v"] * 1e3))
    for w in check_widths(b, thick, cur, seg_tag):
        pr.append("+3V3 segment %s %s (%.2f, %.2f) %.3f mm < IPC %.3f mm for %.3f A" % w)
    # +3V3S: from the sensor-rail switch Q703 to every sensor
    def load33a(ref, q):
        if ref in sensors(b) and q.GetNumber() == "1":
            return LOADS["sensor_a"]
        if ref.startswith("U2") and len(ref) == 4 and q.GetNetname() == "+3V3S" and q.GetNumber() == "16":
            return LOADS["mux_a"]
        if ref == "U300" and q.GetNumber() in ("20", "21"):
            return LOADS["vdda_a"] / 2
        return 0
    na, drop, cur, seg_tag, loads, unreach = rail_solution(b, thick, "+3V3S", {("Q703", "3")}, load33a)
    for u in unreach:
        pr.append("+3V3S load %s is not connected to the sensor-rail switch Q703" % (u[1:3],))
    sd = [(drop.get(na.find(k), 0), k[1]) for k in loads if k[1] in sensors(b)]
    vd = [drop.get(na.find(k), 0) for k in loads if k[1] == "U300"]
    worst = max(sd) if sd else (0, "-")
    res["info"].update(sensor_drop_mv=worst[0] * 1e3, sensor_worst=worst[1], vdda_drop_mv=(max(vd) if vd else 0) * 1e3)
    if worst[0] > LIMITS["sensor_drop_v"]:
        pr.append("+3V3S copper drop to sensor %s %.2f mV > %.0f mV" % (worst[1], worst[0] * 1e3, LIMITS["sensor_drop_v"] * 1e3))
    for w in check_widths(b, thick, cur, seg_tag):
        pr.append("+3V3S segment %s %s (%.2f, %.2f) %.3f mm < IPC %.3f mm for %.3f A" % w)
    bad, ok = mcu_supply_caps(b)
    res["info"]["mcu_pins_ok"] = ok
    known_far = set() if strict else set(pcbq.known("power", "mcu_supply_pins_far_from_cap", []))
    for pin, net, cap, d in [x for x in bad if x[0] not in known_far]:
        pr.append("MCU pin %s (%s): nearest %s capacitor %s is %.1f mm away (> %.0f mm)" % (pin, net, "own-net", cap, d, LIMITS["cap_mm"]))
    sp, ok = check_sensor_parts(b)
    res["info"]["sensors_ok"] = ok
    pr += sp
    return res


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=pcbq.DEFAULT_PCB)
    ap.add_argument("--strict", action="store_true", help="ignore the known-open baseline pcb/audit_known.json")
    a = ap.parse_args()
    b = pcbq.load(a.pcb)
    r = analyse(b, a.pcb, a.strict)
    i = r["info"]
    pcbq.finish("power", r["problems"], "+3V3 drop to MCU %.1f mV (<= %.0f), +3V3S drop to sensor %s %.2f mV (<= %.0f), %d MCU supply pins and %d sensors ok" % (
        i["mcu_drop_mv"], LIMITS["mcu_drop_v"] * 1e3, i["sensor_worst"], i["sensor_drop_mv"], LIMITS["sensor_drop_v"] * 1e3, i["mcu_pins_ok"], i["sensors_ok"]))


if __name__ == "__main__":
    main()
