#!/usr/bin/env python3
"""Signal-integrity audit of the routed board: coupling of analog nets to noisy nets, the crystal keep-out, ground reference.

    python3 tools/check_si.py [--pcb kicad/steno.kicad_pcb] [--strict]

Rules (limits in LIMITS; the USB pair's own length match and reference plane are `check_usb.py`):
 1. parallel run: an analog victim (SENSE_*, RAW_*, MUXn_OUT) may run beside an aggressor (USB_DP / USB_DM, HSE_IN /
    HSE_OUT, SWCLK, MUX_S0-2 select lines, SCAN_STROBE, and the LED data chain LED_DATA* / LED_DIN0 / LED_LINKn: 800 kHz, 5 V edges) on the same layer, edge to edge closer than 3 x the house clearance
    (3 x 0.15 = 0.45 mm), within 10 degrees of parallel, for at most `max_parallel_mm` in total per victim net.  Why: the
    crosstalk of two coupled lines saturates after about half the rise-time length (USB high speed 0.5 ns on FR4: ~4 cm; 1 ns
    GPIO edges: ~8 cm) at roughly Kb = 1 / 4 / (1 + (s/h)^2) of the aggressor swing (s gap, h = 0.21 mm to the reference
    plane): 0.45 mm gives 4.5 %, i.e. 150 mV of a 3.3 V edge, 180 LSB at the ADC if it reached a high-impedance node.  5 mm of
    run is the length where the coupling is still below a tenth of its saturated value (L / (L_sat) with L_sat 4 cm = 12 %).
    F.Cu and B.Cu are not adjacent layers (In1 GND and In2 are between them), so only same-layer neighbours count.
 2. crystal keep-out: no signal copper (track, via, pad) of a foreign net on the crystal's own layer within
    `xtal_margin_mm` (0.5 mm) of the Y1 body.  Own nets HSE_IN / HSE_OUT and the DC copper GND, +3V3, +3V3A and NRST may be
    there; a toggling line next to a 25 MHz oscillator pulls its phase and injects jitter.
 3. analog ground reference: every analog track segment (the victims above) has filled GND (or +3V3S) copper on the adjacent inner
    layer under all but at most `ref_gap_mm` (1 mm) of its length (samples every 0.25 mm on the centre line, skipping 0.8 mm
    round the net's own vias and pads, where the plane has to be open).  A plane gap under a track returns its current around the gap.  F.Cu -> In1.Cu (GND); B.Cu -> In2.Cu
    (+3V3S plane: its GND islands and the sensor / mux decoupling vias count only where the fill is GND).
Victims listed in pcb/audit_known.json do not fail the run unless --strict.  Exit 1 on any other finding; one summary line."""
import argparse
import math
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbq  # noqa: E402
from pcbq import pcbnew, M  # noqa: E402

LIMITS = {"gap_mult": 3.0, "clearance_mm": 0.15, "angle_deg": 10.0, "max_parallel_mm": 5.0, "xtal_margin_mm": 0.5,
          "ref_gap_mm": 1.0, "via_skip_mm": 0.8}
AGGRESSORS = ("USB_DP", "USB_DM", "HSE_IN", "HSE_OUT", "SWCLK", "MUX_S0", "MUX_S1", "MUX_S2", "SCAN_STROBE")


LED_DATA = ("LED_DATA", "LED_DIN", "LED_LINK")     # the SK6812 chain, from the MCU pin to the last LED


def is_aggressor(net):
    return net in AGGRESSORS or net.startswith(LED_DATA)


def is_victim(net):
    return net.startswith(("SENSE_", "RAW_")) or (net.startswith("MUX") and net.endswith("_OUT"))


def _seg_dist(px, py, ax, ay, bx, by):
    dx, dy = bx - ax, by - ay
    L2 = dx * dx + dy * dy
    u = 0.0 if L2 == 0 else max(0.0, min(1.0, ((px - ax) * dx + (py - ay) * dy) / L2))
    return math.hypot(px - ax - u * dx, py - ay - u * dy)


def parallel_runs(b, limits=LIMITS, victims=is_victim, aggressors=is_aggressor):
    """{(victim net, aggressor net): parallel length mm} (same layer, edge gap < gap_mult x clearance, < angle_deg off parallel)"""
    segs, _ = pcbq.tracks(b)
    agg = [t for t in segs if aggressors(t.GetNetname())]
    vic = [t for t in segs if victims(t.GetNetname())]
    gap = limits["gap_mult"] * limits["clearance_mm"]
    out = {}
    step = 0.1
    for v in vic:
        va, vb = (v.GetStart().x / M, v.GetStart().y / M), (v.GetEnd().x / M, v.GetEnd().y / M)
        L = math.hypot(vb[0] - va[0], vb[1] - va[1])
        if L == 0:
            continue
        vd = (vb[0] - va[0], vb[1] - va[1])
        for a in agg:
            if a.GetLayer() != v.GetLayer():
                continue
            aa, ab = (a.GetStart().x / M, a.GetStart().y / M), (a.GetEnd().x / M, a.GetEnd().y / M)
            ad = (ab[0] - aa[0], ab[1] - aa[1])
            ang = pcbq.ang_between(vd, ad)
            if min(ang, 180 - ang) > limits["angle_deg"]:
                continue
            half = (v.GetWidth() + a.GetWidth()) / 2 / M
            n = max(1, int(L / step))
            hit = 0
            for i in range(n):
                u = (i + 0.5) / n
                px, py = va[0] + u * vd[0], va[1] + u * vd[1]
                if _seg_dist(px, py, aa[0], aa[1], ab[0], ab[1]) - half < gap:
                    hit += 1
            if hit:
                k = (v.GetNetname(), a.GetNetname())
                out[k] = out.get(k, 0.0) + hit * L / n
    return out


def long_parallels(b, limits=LIMITS):
    """[(victim, total mm, worst aggressor)] victims whose total parallel run beside aggressors exceeds max_parallel_mm"""
    tot = {}
    for (v, a), l in parallel_runs(b, limits).items():
        d = tot.setdefault(v, {})
        d[a] = d.get(a, 0) + l
    out = []
    for v, d in tot.items():
        s = sum(d.values())
        if s > limits["max_parallel_mm"]:
            out.append((v, s, max(d.items(), key=lambda kv: kv[1])[0]))
    return sorted(out, key=lambda x: -x[1])


QUIET = ("GND", "+3V3", "+3V3A", "+3V3S", "NRST", "")   # DC copper that may sit next to the crystal (NRST is a static input once running)


def crystal_intruders(b, xtal="Y1", limits=LIMITS):
    """[(net, layer, x, y)] signal copper (tracks, vias, pads) of a foreign net on the crystal's own layer inside its body
    rectangle plus xtal_margin_mm.  Own nets: the crystal's pad nets; DC rails and GND may pass (they do not radiate)."""
    f = b.FindFootprintByReference(xtal)
    own = {p.GetNetname() for p in f.Pads()}
    layer = f.GetLayer()
    bb = f.GetBoundingBox(False)
    area = pcbnew.BOX2I(bb.GetOrigin(), bb.GetSize())
    area.Inflate(int(limits["xtal_margin_mm"] * M))
    out = []
    for t in b.GetTracks():
        n = t.GetNetname()
        if n in own or n in QUIET:
            continue
        on = t.IsOnLayer(layer)
        if on and area.Intersects(t.GetBoundingBox()):
            pos = t.GetPosition() if t.Type() == pcbnew.PCB_VIA_T else t.GetStart()
            out.append((n, b.GetLayerName(t.GetLayer()), pos.x / M, pos.y / M))
    for g in b.GetFootprints():
        if g.GetReference() == xtal:
            continue
        for p in g.Pads():
            n = p.GetNetname()
            if n in own or n in QUIET or not p.IsOnLayer(layer):
                continue
            if area.Intersects(p.GetBoundingBox()):
                out.append((n, g.GetReference() + "." + p.GetNumber(), p.GetPosition().x / M, p.GetPosition().y / M))
    return out


def reference_gaps(b, limits=LIMITS, victims=is_victim, ref_nets=("GND", "+3V3S")):
    """[(net, layer, uncovered mm, x, y)] victim tracks with a run of more than `ref_gap_mm` without filled GND / +3V3S
    copper on the adjacent inner layer.  Samples within `via_skip_mm` of one of the net's own vias or pads are skipped (the
    plane has to be open there: the via passes through it)."""
    segs, vias = pcbq.tracks(b)
    inner = {pcbnew.F_Cu: pcbnew.In1_Cu, pcbnew.B_Cu: pcbnew.In2_Cu}
    zs = [z for z in pcbq.zones(b) if z.GetNetname() in ref_nets]
    holes = pcbq.by_net(vias)
    pads = pcbq.by_net(pcbq.all_pads(b))
    skip = int(limits["via_skip_mm"] * M)
    out = {}
    step = 0.25
    for t in segs:
        if not victims(t.GetNetname()) or t.GetLayer() not in inner:
            continue
        L = t.GetLength() / M
        if not L:
            continue
        lay = inner[t.GetLayer()]
        polys = [z.GetFilledPolysList(lay) for z in zs if z.IsOnLayer(lay) and z.HasFilledPolysForLayer(lay)]
        near = [v.GetPosition() for v in holes.get(t.GetNetname(), ())] + [q.GetPosition() for q in pads.get(t.GetNetname(), ())]
        a, c = t.GetStart(), t.GetEnd()
        n = max(2, int(L / step) + 1)
        bad = 0
        for i in range(n):
            u = i / (n - 1)
            p = pcbnew.VECTOR2I(int(a.x + u * (c.x - a.x)), int(a.y + u * (c.y - a.y)))
            if any(abs(q.x - p.x) < skip and abs(q.y - p.y) < skip and math.hypot(q.x - p.x, q.y - p.y) < skip for q in near):
                continue
            if not any(ps.Collide(p, 0) for ps in polys):
                bad += 1
        gap = bad * L / n
        if gap > limits["ref_gap_mm"]:
            k = (t.GetNetname(), b.GetLayerName(t.GetLayer()))
            o = out.setdefault(k, [0.0, a.x / M, a.y / M])
            o[0] += gap
    return [(n, l, g, x, y) for (n, l), (g, x, y) in sorted(out.items(), key=lambda kv: -kv[1][0])]


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=pcbq.DEFAULT_PCB)
    ap.add_argument("--strict", action="store_true", help="ignore the known-open baseline pcb/audit_known.json")
    a = ap.parse_args()
    b = pcbq.load(a.pcb)
    prob = []
    lp = long_parallels(b)
    ok_v = set() if a.strict else set(pcbq.known("si", "long_parallel_victims", []))
    lp = [x for x in lp if x[0] not in ok_v]
    prob += ["%s runs %.1f mm beside noisy nets (worst %s), limit %.0f mm" % (v, s, ag, LIMITS["max_parallel_mm"]) for v, s, ag in lp]
    xi = crystal_intruders(b)
    prob += ["foreign copper %s %s (%.2f, %.2f) within %.1f mm of the crystal" % (n, l, x, y, LIMITS["xtal_margin_mm"]) for n, l, x, y in xi]
    rg = reference_gaps(b)
    prob += ["%s %s from (%.2f, %.2f): %.1f mm of track over no GND / +3V3S fill on the adjacent plane" % (n, l, x, y, g) for n, l, g, x, y in rg]
    pcbq.finish("si", prob, "%d victims too long beside noisy nets, %d crystal intruders, %d analog segments without GND reference" % (len(lp), len(xi), len(rg)))


if __name__ == "__main__":
    main()
