#!/usr/bin/env python3
"""One comparable score report for any routed board (docs/leds.md section 6.5).

    python3 tools/score_layout.py [--drc] [--json OUT] BOARD.kicad_pcb [BOARD2.kicad_pcb ...]

Several boards give one table side by side (the first is the baseline).  Numbers, all from the copper as routed:

  analog      the sensor chain of every key (RAW_<key> from the Hall sensor to its 2.2 k, SENSE_<key> to the mux input) and the mux outputs
              (MUX<n>_OUT to the ADC pins): total, mean and worst trace length per key (mm), the share on F.Cu (referenced to the solid
              In1 GND) and on B.Cu (referenced to the In2 +3V3A plane and its GND islands), vias on those nets;
  split       analog trace length that lies over a GND island of the In2 plane, and the number of times an analog trace on B.Cu crosses
              the edge of an In2 zone (a return path that has to detour);
  led_near    LED nets (LED_5V, LED_DIN0, LED_LINK*, LED_DATA*) against analog nets on the same layer: the length of LED trace that
              runs closer than 1.0 mm (resp. 0.5 mm) to an analog trace (sampled every 0.2 mm), and the minimum spacing found;
  led_chain   total length of the data chain (LED_DIN0 + LED_LINK*) and its longest hop;
  decoupling  distance (mm) from each mux's VCC pin to its 100 nF, from each LED's VDD pad to its 100 nF (worst and mean), and for the
              MCU cluster the worst pin-to-cap distance of the supply caps (C310 .. C316 to their pins);
  violations  with --drc: kicad-cli DRC violations and unconnected items (the documented USB-C notes and silk-edge rows excluded as in check_drc.py).

Read-only; the board is not changed.  Needs pcbnew."""
import argparse
import json
import math
import os
import re
import subprocess
import sys
import tempfile
from collections import defaultdict

import pcbnew

M = 1e6
ANALOG = re.compile(r"^(RAW_|SENSE_|MUX\d_OUT$)")
LEDNET = re.compile(r"^(LED_5V$|LED_DIN0$|LED_LINK\d+$|LED_DATA)")
SENSE = re.compile(r"^(RAW_|SENSE_)(.+)$")


def seglen(t):
    a, b = t.GetStart(), t.GetEnd()
    return math.hypot(a.x - b.x, a.y - b.y) / M


def seg_pts(t, step):
    a, b = t.GetStart(), t.GetEnd()
    L = math.hypot(a.x - b.x, a.y - b.y) / M
    n = max(1, int(L / step))
    return [((a.x + (b.x - a.x) * i / n) / M, (a.y + (b.y - a.y) * i / n) / M) for i in range(n + 1)], L / n


def pt_seg(p, a, b):
    ax, ay, bx, by = a[0], a[1], b[0], b[1]
    dx, dy = bx - ax, by - ay
    l2 = dx * dx + dy * dy
    t = 0 if l2 == 0 else max(0, min(1, ((p[0] - ax) * dx + (p[1] - ay) * dy) / l2))
    return math.hypot(p[0] - ax - t * dx, p[1] - ay - t * dy)


def score(path, drc=False):
    b = pcbnew.LoadBoard(path)
    tr = [t for t in b.GetTracks() if t.Type() != pcbnew.PCB_VIA_T]
    vias = [t for t in b.GetTracks() if t.Type() == pcbnew.PCB_VIA_T]
    lname = lambda t: b.GetLayerName(t.GetLayer())    # noqa: E731
    out = {}
    # ---- analog lengths
    per_key = defaultdict(float)
    layer_len = defaultdict(float)
    for t in tr:
        n = t.GetNetname()
        m = SENSE.match(n)
        if m:
            per_key[m.group(2)] += seglen(t)
        if ANALOG.match(n):
            layer_len[lname(t)] += seglen(t)
    vcount = sum(1 for v in vias if ANALOG.match(v.GetNetname()))
    tot = sum(per_key.values())
    out["analog_total_mm"] = round(tot, 1)
    out["analog_mean_per_key_mm"] = round(tot / max(1, len(per_key)), 2)
    worst = max(per_key.items(), key=lambda kv: kv[1]) if per_key else ("", 0)
    out["analog_worst_key"] = "%s %.1f" % (worst[0], worst[1])
    out["analog_mux_out_mm"] = round(sum(seglen(t) for t in tr if re.match(r"^MUX\d_OUT$", t.GetNetname())), 1)
    allv = sum(layer_len.values()) or 1
    out["analog_on_Fcu_pct"] = round(100 * layer_len.get("F.Cu", 0) / allv, 1)
    out["analog_on_Bcu_pct"] = round(100 * layer_len.get("B.Cu", 0) / allv, 1)
    out["analog_vias"] = vcount
    # ---- plane splits: In2 zones (+3V3A and its GND islands)
    in2 = pcbnew.In2_Cu
    zones = [z for z in b.Zones() if z.IsOnLayer(in2)]
    polys = []
    for z in zones:
        fill = z.GetFilledPolysList(in2)
        for i in range(fill.OutlineCount()):
            ps = pcbnew.SHAPE_POLY_SET()
            ps.AddOutline(fill.Outline(i))
            polys.append((z.GetNetname(), ps))

    def zone_at(x, y):
        v = pcbnew.VECTOR2I(int(x * M), int(y * M))
        for nm, ps in polys:
            if ps.Contains(v):
                return nm
        return ""
    over_gnd, cross = 0.0, 0
    for t in tr:
        if lname(t) != "B.Cu" or not ANALOG.match(t.GetNetname()):
            continue
        pts, step = seg_pts(t, 0.5)
        prev = None
        for p in pts:
            z = zone_at(*p)
            if z == "GND":
                over_gnd += step
            if prev is not None and z != prev:
                cross += 1
            prev = z
    out["analog_Bcu_over_In2_GND_mm"] = round(over_gnd, 1)
    out["analog_Bcu_zone_edge_crossings"] = cross
    # ---- LED nets near analog nets (same layer)
    led = [t for t in tr if LEDNET.match(t.GetNetname())]
    ana = defaultdict(list)
    for t in tr:
        if ANALOG.match(t.GetNetname()):
            a_, b_ = t.GetStart(), t.GetEnd()
            ana[lname(t)].append(((a_.x / M, a_.y / M), (b_.x / M, b_.y / M), t.GetWidth() / M))
    G = 2.0
    grid = defaultdict(list)
    for ly, segs in ana.items():
        for s_ in segs:
            x0, x1 = sorted((s_[0][0], s_[1][0])); y0, y1 = sorted((s_[0][1], s_[1][1]))
            for gx in range(int(x0 // G) - 1, int(x1 // G) + 2):
                for gy in range(int(y0 // G) - 1, int(y1 // G) + 2):
                    grid[(ly, gx, gy)].append(s_)
    near1 = near05 = 0.0
    mind = 99.0
    for t in led:
        ly = lname(t)
        wl = t.GetWidth() / M
        pts, step = seg_pts(t, 0.2)
        for p in pts:
            best = 99.0
            for s_ in grid.get((ly, int(p[0] // G), int(p[1] // G)), ()):
                d = pt_seg(p, s_[0], s_[1]) - wl / 2 - s_[2] / 2
                if d < best:
                    best = d
            if best < 1.0:
                near1 += step
            if best < 0.5:
                near05 += step
            mind = min(mind, best)
    out["led_within_1mm_of_analog_mm"] = round(near1, 1)
    out["led_within_0.5mm_of_analog_mm"] = round(near05, 1)
    out["led_min_gap_to_analog_mm"] = round(mind, 2) if mind < 99 else None
    # ---- LED chain
    chain = defaultdict(float)
    for t in tr:
        n = t.GetNetname()
        if n == "LED_DIN0" or n.startswith("LED_LINK"):
            chain[n] += seglen(t)
    out["led_chain_total_mm"] = round(sum(chain.values()), 1)
    out["led_chain_longest_hop_mm"] = round(max(chain.values()), 1) if chain else 0
    out["led_5v_total_mm"] = round(sum(seglen(t) for t in tr if t.GetNetname() == "LED_5V"), 1)
    out["led_5v_on_Fcu_pct"] = round(100 * sum(seglen(t) for t in tr if t.GetNetname() == "LED_5V" and lname(t) == "F.Cu") /
                                     max(1e-9, sum(seglen(t) for t in tr if t.GetNetname() == "LED_5V")), 1)
    out["led_5v_vias"] = sum(1 for v in vias if v.GetNetname() == "LED_5V")
    # ---- decoupling distances (pad centre to pad centre)
    fp = {f.GetReference(): f for f in b.GetFootprints()}

    def pd(r1, n1, r2, n2):
        a_ = fp[r1].FindPadByNumber(n1).GetPosition(); c_ = fp[r2].FindPadByNumber(n2).GetPosition()
        return math.hypot(a_.x - c_.x, a_.y - c_.y) / M
    mux = [pd("U%d" % (201 + i), "16", "C%d" % (201 + i), "1") for i in range(10) if "U%d" % (201 + i) in fp and "C%d" % (201 + i) in fp]
    led_c = [pd(r, "3", "C%d" % (600 + int(r[3:])), "1") for r in fp if re.match(r"^LED\d+$", r) and "C%d" % (600 + int(r[3:])) in fp]
    out["mux_vcc_to_cap_mm_max"] = round(max(mux), 2) if mux else None
    out["mux_vcc_to_cap_mm_mean"] = round(sum(mux) / len(mux), 2) if mux else None
    out["led_vdd_to_cap_mm_max"] = round(max(led_c), 2) if led_c else None
    out["led_vdd_to_cap_mm_mean"] = round(sum(led_c) / len(led_c), 2) if led_c else None
    out["led_count"] = len(led_c)
    # MCU supply caps: each cap's pad 1 to the nearest U300 pad of the same net
    mc = []
    if "U300" in fp:
        for r in ("C310", "C311", "C312", "C313", "C315", "C316", "C319", "C320", "C321"):
            if r not in fp:
                continue
            p1 = fp[r].FindPadByNumber("1")
            best = 99.0
            for p in fp["U300"].Pads():
                if p.GetNetname() == p1.GetNetname():
                    d = math.hypot(p.GetPosition().x - p1.GetPosition().x, p.GetPosition().y - p1.GetPosition().y) / M
                    best = min(best, d)
            if best < 99:
                mc.append(best)
    out["mcu_cap_to_pin_mm_max"] = round(max(mc), 2) if mc else None
    out["parts"] = len(fp)
    # ---- DRC
    if drc:
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as td:
            o = os.path.join(td, "d.json")
            subprocess.run(["kicad-cli", "pcb", "drc", "--severity-all", "--refill-zones", "--format", "json", "-o", o, path],
                           check=True, capture_output=True)
            r = json.load(open(o))
        bad = 0
        for v in r.get("violations", []):
            desc = " | ".join(i["description"] for i in v.get("items", []))
            if v["type"] in ("silk_edge_clearance", "lib_footprint_issues", "lib_footprint_mismatch"):
                continue
            if v["type"] in ("pth_inside_courtyard", "npth_inside_courtyard") and " of J1" in desc and "Footprint SW" in desc:
                continue
            bad += 1
        out["drc_violations"] = bad
        out["drc_unconnected"] = len(r.get("unconnected_items", []))
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("boards", nargs="+")
    ap.add_argument("--drc", action="store_true", help="also run kicad-cli DRC (about 45 s per board)")
    ap.add_argument("--json", help="write the numbers here")
    a = ap.parse_args()
    res = [score(p, a.drc) for p in a.boards]
    keys = list(res[0])
    w = max(len(k) for k in keys) + 2
    print("%-*s" % (w, "") + "".join("%-22s" % os.path.basename(os.path.dirname(os.path.abspath(p))) [:21] + " " for p in a.boards) if len(a.boards) > 1 else "")
    for k in keys:
        print("%-*s" % (w, k) + "".join("%-22s" % (r.get(k),) for r in res))
    if a.json:
        json.dump(dict(zip(a.boards, res)), open(a.json, "w"), indent=1)


if __name__ == "__main__":
    main()
