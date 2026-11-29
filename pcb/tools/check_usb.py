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
 - the reference plane under every segment (filled GND zone on the adjacent inner layer; 2 layers: on the
   other outer layer) and, on 2 layers, the coplanar GND pour beside the pair (CPW gap from the net class),
 - with --solve: Zdiff of the measured width/gap for the board's stackup (tools/diffpair.py).
Exit status 1 if a check fails.
"""
import argparse, heapq, math, os, re, sys
import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
PCB = os.path.join(os.path.dirname(HERE), "kicad", "steno.kicad_pcb")
def _pair(PCB=PCB):
    """width / gap of the USB_HS net class written by generate.py (steno.kicad_pro)"""
    import json
    pro = json.load(open(os.path.join(os.path.dirname(PCB), "steno.kicad_pro")))
    for c in pro["net_settings"]["classes"]:
        if c["name"] == "USB_HS":
            return c["diff_pair_width"], c["diff_pair_gap"]
    return 0.27, 0.15


import sys as _s
_pcb = _s.argv[_s.argv.index("--pcb") + 1] if "--pcb" in _s.argv else PCB
WANT_W, WANT_GAP = _pair(_pcb)
NECK_W, NECK_LEN = 0.25, 2.0   # 0.25 mm allowed for the A->B jumpers and within NECK_LEN of the 0.5 mm MCU pins
MAX_MISMATCH = 0.15          # mm (about 1 ps); USB 2.0 HS allows far more intra-pair skew
ap = argparse.ArgumentParser()
ap.add_argument("--solve", action="store_true")
ap.add_argument("--pcb", default=PCB)
args = ap.parse_args()
PCB = args.pcb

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
    mpad = [p for p in board.FindFootprintByReference("U300").Pads() if p.GetNetname() == netname][0]
    bpad_ = board.FindFootprintByReference("J1").FindPadByNumber({"USB_DP": "B6", "USB_DM": "B7"}[netname])
    def _neck(t):
        jc = [board.FindFootprintByReference("J1").FindPadByNumber(n_).GetPosition() for n_ in ("A6", "A7", "B6", "B7")]
        if any(max(math.hypot(mm(q.x - c_.x), mm(q.y - c_.y)) for q in (t.GetStart(), t.GetEnd())) <= 3.0 for c_ in jc):
            return True                                   # contact-row break-out of the receptacle (0.5 mm pad pitch: 0.2 / 0.25 mm)
        c = mpad.GetPosition()
        return max(math.hypot(mm(q.x - c.x), mm(q.y - c.y)) for q in (t.GetStart(), t.GetEnd())) <= NECK_LEN
    odd = [t for t in segs if round(mm(t.GetWidth()), 4) != WANT_W]
    widths = sorted({round(mm(t.GetWidth()), 4) for t in segs})
    check(all(round(mm(t.GetWidth()), 4) in (NECK_W, 0.2) and _neck(t) for t in odd),
          "%s widths %s mm (want %.2f; %.2f only as the A->B jumper or within %.1f mm of the MCU pin: %.2f mm)"
          % (netname, widths, WANT_W, NECK_W, NECK_LEN, sum(mm(t.GetLength()) for t in odd)))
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
    jc = [jp.FindPadByNumber(n_).GetPosition() for n_ in ("A6", "A7", "B6", "B7")]
    near = lambda q: any(math.hypot(mm(q.x - c_.x), mm(q.y - c_.y)) <= 3.5 for c_ in jc)
    tie = all(near(t.GetStart()) and near(t.GetEnd()) if t.Type() == pcbnew.PCB_TRACE_T else near(t.GetPosition()) for t in off)
    check(tie and stub_len < 8.0,
          "%s off-path copper: only the receptacle contact tie-in (%s <-> %s, %.2f mm, %d via)" % (netname, conn_pad, bpad, stub_len, sum(1 for t in off if t.Type() == pcbnew.PCB_VIA_T)))
    res[netname] = dict(length=length, segs=[t for t in segs if id(t) in used], vias=len(vias))
    print("      %s path %.3f mm, %d via(s), %d segments" % (netname, length, len(vias), len(res[netname]["segs"])))

if len(res) == 2:
    mis = abs(res["USB_DP"]["length"] - res["USB_DM"]["length"])
    check(mis <= MAX_MISMATCH, "length mismatch %.3f mm (limit %.2f mm, ~%.1f ps)" % (mis, MAX_MISMATCH, mis * 6.6))
    # coupled sections: parallel same-layer segments of D+ and D- whose projections overlap
    coupled, gaps, bumps = 0.0, [], []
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
            if round(mm(a.GetWidth()), 4) != WANT_W or round(mm(b.GetWidth()), 4) != WANT_W:
                continue                                   # necks / jumpers: not the coupled run
            dist = abs((cx - ax) * ua[1] - (cy - ay) * ua[0])
            gap = dist - WANT_W
            if gap < WANT_GAP + 0.3:
                coupled += ov
                gaps.append(round(gap, 3))
            elif gap < 1.0:
                bumps.append((round(ov, 2), round(gap, 2)))     # length-matching bump: uncoupled on purpose
    check(bool(gaps) and min(gaps) >= WANT_GAP - 0.005 and max(gaps) <= WANT_GAP + 0.005,
          "coupled sections: %.2f mm with gaps %s mm (want %.2f)" % (coupled, sorted(set(gaps)), WANT_GAP))
    if bumps:
        print("      length-matching bump(s), uncoupled: %s (length mm, gap mm)" % bumps)
    # reference planes under every segment: filled GND on the adjacent inner layer
    bad = 0
    nseg = 0
    two = board.GetCopperLayerCount() == 2
    # breakout: the USB-C pins and the ESD part (2 layers: D+ / D- swap order there on both layers, and the ESD's
    # VBUS pin needs an F.Cu hop) are reported separately; the run from the ESD to the MCU must be fully referenced
    j1 = board.FindFootprintByReference("J1")
    esd = board.FindFootprintByReference("U303").GetPosition()
    anchors = [j1.FindPadByNumber(n).GetPosition() for n in ("A6", "A7")]
    def breakout(t):
        return all(min(min(mm((q - a).EuclideanNorm()) for a in anchors) - 2.0, mm((q - esd).EuclideanNorm()) - 2.6) <= 0
                   for q in (t.GetStart(), t.GetEnd()))
    bo_bad = bo_n = 0
    # transitions: a plane has an unavoidable clearance void around the pair's own vias and the connector / ESD / MCU pads
    # (pin holes, antipads).  Sample points within TRANS mm of one are reported as info, not as a failure.
    TRANS = 1.4
    trans_pts = [v.GetPosition() for v in board.GetTracks() if v.Type() == pcbnew.PCB_VIA_T and v.GetNetname() in ("USB_DP", "USB_DM")]
    for ref_ in ("J1", "U303", "U300"):
        trans_pts += [pd.GetPosition() for pd in board.FindFootprintByReference(ref_).Pads()
                      if pd.GetNetname() in ("USB_DP", "USB_DM", "VBUS_RAW", "CC1", "CC2", "GND", "SHIELD")]
    near_n = 0
    for n in ("USB_DP", "USB_DM"):
        for s in res[n]["segs"]:
            if two:
                ref = pcbnew.F_Cu if s.GetLayer() == pcbnew.B_Cu else pcbnew.B_Cu
            else:
                ref = pcbnew.In2_Cu if s.GetLayer() == pcbnew.B_Cu else pcbnew.In1_Cu
            zones = [z for z in board.Zones() if z.IsOnLayer(ref) and z.GetNetname() == "GND"]
            for f in (0.0, 0.25, 0.5, 0.75, 1.0):
                p = pcbnew.VECTOR2I(int(s.GetStart().x + f * (s.GetEnd().x - s.GetStart().x)),
                                    int(s.GetStart().y + f * (s.GetEnd().y - s.GetStart().y)))
                hit = any(z.HitTestFilledArea(ref, p) for z in zones)
                if not hit and not two and any(mm((p - q).EuclideanNorm()) <= TRANS for q in trans_pts):
                    near_n += 1
                    continue
                if two and breakout(s):
                    bo_n += 1; bo_bad += not hit
                    continue
                nseg += 1
                if not hit:
                    bad += 1
    check(bad == 0, "reference plane: %d of %d sample points over filled GND on the %s"
          % (nseg - bad, nseg, "other outer layer" if two else "adjacent inner layer"))
    if near_n:
        print("      (%d more sample points lie within %.1f mm of a via or pad of the pair: plane voids there, info only)" % (near_n, TRANS))
    if two:
        print("      breakout (USB-C pins + ESD, info): %d of %d sample points referenced" % (bo_n - bo_bad, bo_n))
    if two:
        # coplanar ground: on the same layer, GND pour (or the partner line) next to each full-width segment
        # within CPW gap + 0.1 mm of its edge on both sides
        import json as _j
        cpw = 0.2
        side_bad = side_n = 0
        for n in ("USB_DP", "USB_DM"):
            other = [t for t in res["USB_DM" if n == "USB_DP" else "USB_DP"]["segs"]]
            for s_ in res[n]["segs"]:
                if round(mm(s_.GetWidth()), 4) != WANT_W or mm(s_.GetLength()) < 0.5:
                    continue
                L = s_.GetLayer()
                zones = [z for z in board.Zones() if z.IsOnLayer(L) and z.GetNetname() == "GND"]
                ax, ay, bx, by = s_.GetStart().x, s_.GetStart().y, s_.GetEnd().x, s_.GetEnd().y
                ln = math.hypot(bx - ax, by - ay)
                nx, ny = -(by - ay) / ln, (bx - ax) / ln
                d = pcbnew.FromMM(WANT_W / 2 + cpw + 0.1)
                for f in (0.25, 0.5, 0.75):
                    cx, cy = ax + f * (bx - ax), ay + f * (by - ay)
                    for sg in (1, -1):
                        q = pcbnew.VECTOR2I(int(cx + sg * nx * d), int(cy + sg * ny * d))
                        side_n += 1
                        if any(z.HitTestFilledArea(L, q) for z in zones):
                            continue
                        if any(o.GetLayer() == L and o.HitTest(q, pcbnew.FromMM(WANT_GAP + 0.05)) for o in other):
                            continue
                        side_bad += 1
        print("      coplanar GND beside the pair: %d of %d side points (info: necks, the ESD and the probe pads"
              " interrupt it)" % (side_n - side_bad, side_n))
    print("      stackup: outer prepreg h %.4f mm er %.2f, copper %.3f mm, mask %.4f mm" % (H, ER, T, MASK))
    if args.solve:
        sys.path.insert(0, HERE)
        import diffpair
        gap = min(gaps)
        cpw = None
        if board.GetCopperLayerCount() == 2:      # coplanar: the B.Cu GND pour's clearance is the CPW gap
            cpw = min(mm(z.GetLocalClearance()) for z in board.Zones()
                      if z.IsOnLayer(pcbnew.B_Cu) and z.GetNetname() == "GND" and not z.GetIsRuleArea())
        z, ee = diffpair.z_diff(WANT_W, gap, H, T, ER, MASK, cell=0.01 if cpw else 0.005, iters=4000, cpw=cpw)
        check(85 <= z <= 95, "Zdiff of w %.2f / s %.2f on this stackup%s: %.1f ohm (%s field solve; USB 90 ohm +-10 %%)"
              % (WANT_W, gap, ", coplanar GND %.2f mm" % cpw if cpw else "", z, "10 um" if cpw else "5 um"))
print("FAILED: %d" % len(fails) if fails else "all USB pair checks passed")
sys.exit(1 if fails else 0)
