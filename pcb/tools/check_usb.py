#!/usr/bin/env python3
"""Check the routed USB High-Speed pair on the board (not the script that drew it).

    python3 tools/check_usb.py            # geometry checks, ~2 s
    python3 tools/check_usb.py --solve    # plus a field solve of the measured width/gap (~1 min)

Reads kicad/steno.kicad_pcb and reports, for USB_DP / USB_DM:
 - every segment's width (must be the 90 ohm width from tools/diffpair.py: the USB_HS net class),
 - the routed length from the MCU pin to the USB-C A-row pin (through vias, counted with the
   stackup height between the layers they join) and the D+/D- mismatch,
 - the coupled sections: edge-to-edge gap of parallel D+/D- segments on the same layer,
 - stubs: copper of the net that is not on the MCU -> connector path (only the A -> B row
   jumpers every USB-C receptacle needs are expected),
 - the reference plane under every segment (filled GND zone on the adjacent inner layer),
 - with --solve: Zdiff of the measured width/gap for the board's stackup (tools/diffpair.py).
Exit status 1 if a check fails.
"""
import argparse, heapq, math, os, re, sys
import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
PCB = os.path.join(os.path.dirname(HERE), "kicad", "steno.kicad_pcb")
def _pair():
    """width / gap of the USB_HS net class written by generate.py (steno.kicad_pro)"""
    import json
    pro = json.load(open(os.path.join(os.path.dirname(PCB), "steno.kicad_pro")))
    for c in pro["net_settings"]["classes"]:
        if c["name"] == "USB_HS":
            return c["diff_pair_width"], c["diff_pair_gap"]
    return 0.27, 0.15


WANT_W, WANT_GAP = _pair()
MAX_MISMATCH = 0.15          # mm (about 1 ps); USB 2.0 HS allows far more intra-pair skew
ap = argparse.ArgumentParser()
ap.add_argument("--solve", action="store_true")
args = ap.parse_args()

board = pcbnew.LoadBoard(PCB)
txt = open(PCB).read()
mm = pcbnew.ToMM


def stackup():
    """outer prepreg height / er, copper and mask thickness from the saved stackup"""
    m = re.search(r'\(layer "dielectric 1".*?\(thickness ([\d.]+)\).*?\(epsilon_r ([\d.]+)\)', txt, re.S)
    t = re.search(r'\(layer "F.Cu"\s*\(type "copper"\)\s*\(thickness ([\d.]+)\)', txt)
    mk = re.search(r'\(layer "F.Mask".*?\(thickness ([\d.]+)\)', txt, re.S)
    layers = re.findall(r'\(layer "([^"]+)"\s*\(type "[^"]+"\)\s*\(thickness ([\d.]+)\)', txt)
    return float(m.group(1)), float(m.group(2)), float(t.group(1)), float(mk.group(1)) if mk else 0.0, layers


H, ER, T, MASK, LAYERS = stackup()
ORDER = [n for n, _ in LAYERS]
THICK = dict((n, float(v)) for n, v in LAYERS)


def via_len(l1, l2):
    """signal path through a via between two copper layers: dielectrics + inner copper between"""
    a, b = sorted((ORDER.index(l1), ORDER.index(l2)))
    return sum(THICK[n] for n in ORDER[a + 1:b])


fails = []


def check(ok, msg):
    print(("ok    " if ok else "FAIL  ") + msg)
    if not ok:
        fails.append(msg)


def key(v):
    return (round(mm(v.x), 4), round(mm(v.y), 4))


res = {}
for netname, conn_pad in (("USB_DP", "A6"), ("USB_DM", "A7")):
    tracks = [t for t in board.GetTracks() if t.GetNetname() == netname]
    segs = [t for t in tracks if t.Type() == pcbnew.PCB_TRACE_T]
    vias = [t for t in tracks if t.Type() == pcbnew.PCB_VIA_T]
    widths = sorted({round(mm(t.GetWidth()), 4) for t in segs})
    check(widths == [WANT_W], "%s widths %s mm (want %.2f)" % (netname, widths, WANT_W))
    # graph: nodes (layer, x, y); segment edges; via edges between layers
    g = {}

    def edge(a, b, w, item):
        g.setdefault(a, []).append((b, w, item)); g.setdefault(b, []).append((a, w, item))

    for s in segs:
        ln = board.GetLayerName(s.GetLayer())
        edge((ln,) + key(s.GetStart()), (ln,) + key(s.GetEnd()), mm(s.GetLength()), s)
    for v in vias:
        p = key(v.GetPosition())
        edge(("F.Cu",) + p, ("B.Cu",) + p, via_len("F.Cu", "B.Cu"), v)
    # pads: MCU pin (start) and connector A pin (end); a node lies on a pad if inside its shape
    mcu = [p for p in board.FindFootprintByReference("U300").Pads() if p.GetNetname() == netname][0]
    jpad = board.FindFootprintByReference("J1").FindPadByNumber(conn_pad)

    def on(p, node):
        ln, x, y = node
        return p.IsOnLayer(board.GetLayerID(ln)) and p.HitTest(pcbnew.VECTOR2I(pcbnew.FromMM(x), pcbnew.FromMM(y)))

    starts = [n for n in g if on(mcu, n)]
    ends = set(n for n in g if on(jpad, n))
    # Dijkstra; the start node is snapped to the pad centre's distance (pad-centre start)
    best = {}
    heap = []
    for n in starts:
        d0 = math.hypot(n[1] - mm(mcu.GetPosition().x), n[2] - mm(mcu.GetPosition().y))
        heapq.heappush(heap, (d0, n, None))
    prev = {}
    end = None
    while heap:
        d, n, pr = heapq.heappop(heap)
        if n in best:
            continue
        best[n] = d; prev[n] = pr
        if n in ends:
            end = n
            break
        for m, w, item in g.get(n, []):
            if m not in best:
                heapq.heappush(heap, (d + w, m, (n, item)))
    check(end is not None, "%s continuous from U300 pad %s to J1 %s" % (netname, mcu.GetNumber(), conn_pad))
    if end is None:
        continue
    used = set()
    n = end
    while prev[n] is not None:
        n, item = prev[n]
        used.add(id(item))
    d_end = math.hypot(end[1] - mm(jpad.GetPosition().x), end[2] - mm(jpad.GetPosition().y))
    length = best[end] + d_end
    off = [t for t in segs + vias if id(t) not in used]
    stub_len = sum(mm(t.GetLength()) for t in off if t.Type() == pcbnew.PCB_TRACE_T)
    jp = board.FindFootprintByReference("J1")
    bpad = {"A6": "B6", "A7": "B7"}[conn_pad]
    jumper = all(jp.FindPadByNumber(bpad).HitTest(t.GetStart()) or jp.FindPadByNumber(bpad).HitTest(t.GetEnd())
                 for t in off if t.Type() == pcbnew.PCB_TRACE_T)
    check(not [t for t in off if t.Type() == pcbnew.PCB_VIA_T] and jumper,
          "%s stubs: only the %s->%s receptacle jumper (%.2f mm)" % (netname, conn_pad, bpad, stub_len))
    res[netname] = dict(length=length, segs=[t for t in segs if id(t) in used], vias=len(vias))
    print("      %s path %.3f mm, %d via(s), %d segments" % (netname, length, len(vias), len(res[netname]["segs"])))

if len(res) == 2:
    mis = abs(res["USB_DP"]["length"] - res["USB_DM"]["length"])
    check(mis <= MAX_MISMATCH, "length mismatch %.3f mm (limit %.2f mm, ~%.1f ps)" % (mis, MAX_MISMATCH, mis * 6.6))
    # coupled sections: parallel same-layer segments of D+ and D- whose projections overlap
    coupled, gaps = 0.0, []
    for a in res["USB_DP"]["segs"]:
        for b in res["USB_DM"]["segs"]:
            if a.GetLayer() != b.GetLayer():
                continue
            ax, ay = mm(a.GetStart().x), mm(a.GetStart().y); bx, by = mm(a.GetEnd().x), mm(a.GetEnd().y)
            cx, cy = mm(b.GetStart().x), mm(b.GetStart().y); dx, dy = mm(b.GetEnd().x), mm(b.GetEnd().y)
            ua = (bx - ax, by - ay); la = math.hypot(*ua)
            ub = (dx - cx, dy - cy); lb = math.hypot(*ub)
            if la < 1e-6 or lb < 1e-6:
                continue
            ua = (ua[0] / la, ua[1] / la)
            if abs(ua[0] * ub[1] / lb - ua[1] * ub[0] / lb) > 0.01:
                continue                                   # not parallel
            t1 = ((cx - ax) * ua[0] + (cy - ay) * ua[1]); t2 = ((dx - ax) * ua[0] + (dy - ay) * ua[1])
            ov = min(la, max(t1, t2)) - max(0.0, min(t1, t2))
            if ov <= 0.2:
                continue
            dist = abs((cx - ax) * ua[1] - (cy - ay) * ua[0])
            gap = dist - WANT_W
            if gap < 1.0:
                coupled += ov
                gaps.append(round(gap, 3))
    check(bool(gaps) and min(gaps) >= WANT_GAP - 0.005 and max(gaps) <= WANT_GAP + 0.005,
          "coupled sections: %.2f mm with gaps %s mm (want %.2f)" % (coupled, sorted(set(gaps)), WANT_GAP))
    # reference planes under every segment: filled GND on the adjacent inner layer
    bad = 0
    nseg = 0
    for n in ("USB_DP", "USB_DM"):
        for s in res[n]["segs"]:
            ref = pcbnew.In2_Cu if s.GetLayer() == pcbnew.B_Cu else pcbnew.In1_Cu
            zones = [z for z in board.Zones() if z.IsOnLayer(ref) and z.GetNetname() == "GND"]
            for f in (0.0, 0.25, 0.5, 0.75, 1.0):
                p = pcbnew.VECTOR2I(int(s.GetStart().x + f * (s.GetEnd().x - s.GetStart().x)),
                                    int(s.GetStart().y + f * (s.GetEnd().y - s.GetStart().y)))
                nseg += 1
                if not any(z.HitTestFilledArea(ref, p) for z in zones):
                    bad += 1
    check(bad == 0, "reference plane: %d of %d sample points over filled GND on the adjacent inner layer"
          % (nseg - bad, nseg))
    print("      stackup: outer prepreg h %.4f mm er %.2f, copper %.3f mm, mask %.4f mm" % (H, ER, T, MASK))
    if args.solve:
        sys.path.insert(0, HERE)
        import diffpair
        gap = min(gaps)
        z, ee = diffpair.z_diff(WANT_W, gap, H, T, ER, MASK, cell=0.005, iters=4000)
        check(85 <= z <= 95, "Zdiff of w %.2f / s %.2f on this stackup: %.1f ohm (5 um field solve; USB 90 ohm +-10 %%)"
              % (WANT_W, gap, z))
print("FAILED: %d" % len(fails) if fails else "all USB pair checks passed")
sys.exit(1 if fails else 0)
