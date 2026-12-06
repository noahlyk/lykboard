#!/usr/bin/env python3
"""Fan the signal pins of a fine-pitch QFN out to a pitch the maze router can work with (B.Cu / the part's layer stubs).

    python3 tools/qfn_fanout.py IN.kicad_pcb OUT.kicad_pcb [REF[:NETPREFIX,...] ...]     (default U400, the ESP32-S3)

REF:BRAIN_,HOST_IRQ fans out only the pins whose net starts with one of the prefixes (U300's new brain-link pins);
REF+via:... also puts a house via (0.6 / 0.3) at each comb end, every other end 0.9 mm further out (staggered).

At 0.4 mm pitch the Rust router's halo (clearance 0.16 + half width + 0.07) closes the cells between two pads, so it
cannot leave a pad.  Each run of neighbouring used pins on a side is fanned like a comb: a 0.15 mm stub leaves each pad
straight, turns 45 degrees away from the middle of the run at a depth chosen so that neighbouring diagonals stay 0.4 mm
apart (centre to centre, 0.25 mm gap: the house spec is 0.15), and ends straight at 0.8 mm pitch, 0.3 mm beyond the
deepest bend.  If a run's comb would hit copper already there (rev B: the decoupling caps tools/brain_decap.py wired
next to the supply pins), the end pin beside it stays straight and the run spreads away from it.  Pins of GND (the exposed pad and its vias carry it), NC pins and pins that already have copper are skipped.  A stub that would come
within 0.15 mm of other-net copper is left out (reported).  Stubs are locked (the router's rip-up keeps them).
"""
import sys

import pcbnew

M = 1e6
W, CLR, PITCH, OUT = 0.15, 0.15, 0.8, 0.3
LEAD = 0.2          # straight out this far past the pad end first: a bend right at the pad end passes the next pad's corner at 0.13
src, dst = sys.argv[1], sys.argv[2]
refs = sys.argv[3:] or ["U400"]
b = pcbnew.LoadBoard(src)


def P(x, y):
    return pcbnew.VECTOR2I(int(round(x * M)), int(round(y * M)))


def blocked(seg, layer, code):
    for t in b.GetTracks():
        if t.GetNetCode() == code:
            continue
        if t.Type() == pcbnew.PCB_VIA_T or t.GetLayer() == layer:
            if t.GetEffectiveShape().Collide(seg, int(CLR * M)):
                return True
    for f in b.GetFootprints():
        for p in f.Pads():
            if p.GetNetCode() == code and p.GetNetCode() != 0:
                continue
            if (p.IsOnLayer(layer) and p.GetEffectiveShape(layer).Collide(seg, int(CLR * M))) or \
                    (p.HasHole() and p.GetEffectiveHoleShape().Collide(seg, int(0.25 * M))):
                return True
    return False


n_ok = n_skip = 0
for spec in refs:
    ref, _, pre = spec.partition(":")
    with_via = ref.endswith("+via")              # REF+via: a via at each comb end, every other one 0.9 mm further out
    ref = ref[:-4] if with_via else ref
    pre = tuple(pre.split(",")) if pre else None
    fp = b.FindFootprintByReference(ref)
    layer = fp.GetLayer()
    c = fp.GetPosition()
    cx, cy = c.x / M, c.y / M
    sides = {}
    for p in fp.Pads():
        if p.GetAttribute() != pcbnew.PAD_ATTRIB_SMD or not p.GetNetname() or p.GetNetname() == "GND":
            continue
        if pre and not p.GetNetname().startswith(pre):
            continue
        if any(t.Type() == pcbnew.PCB_TRACE_T and t.GetNetCode() == p.GetNetCode() and p.IsOnLayer(t.GetLayer()) and
               (p.HitTest(t.GetStart()) or p.HitTest(t.GetEnd())) for t in b.GetTracks()):
            continue                                   # already has copper (a rerun after clean-up)
        x, y = p.GetPosition().x / M, p.GetPosition().y / M
        if abs(x - cx) < 2.5 and abs(y - cy) < 2.5:
            continue                                   # the exposed pad
        d = (1 if x > cx else -1, 0) if abs(x - cx) > abs(y - cy) else (0, 1 if y > cy else -1)
        half = (p.GetBoundingBox().GetWidth() if d[0] else p.GetBoundingBox().GetHeight()) / M / 2
        lat = y if d[0] else x
        sides.setdefault(d, []).append((lat, p, x, y, half))
    sig = [q for q in fp.Pads() if q.GetAttribute() == pcbnew.PAD_ATTRIB_SMD and q.GetNumber()
           and max(q.GetSize().x, q.GetSize().y) < 2 * M]          # the pin pads (not the exposed pad, not paste-only pads)
    pitch = min(abs(a.GetPosition().x - b_.GetPosition().x) + abs(a.GetPosition().y - b_.GetPosition().y)
                for a in sig for b_ in sig if a.GetNumber() != b_.GetNumber()) / M
    f = PITCH / pitch - 1.0                            # ends spread from the pin pitch to PITCH
    for d, lst in sides.items():
        lst.sort(key=lambda t: t[0])
        runs, cur = [], [lst[0]]
        for t in lst[1:]:
            if t[0] - cur[-1][0] < 0.85:   # 0.4 mm QFN: one unused pin between is still one comb (the ends never cross);
                cur.append(t)               # 0.5 mm LQFP: neighbours only
            else:
                runs.append(cur); cur = [t]
        runs.append(cur)
        for run in runs:
            def combs(c):
                """per pin of the run: (pad, comb points) with the ends spread about lateral position c"""
                smax = max(abs(t[0] - c) for t in run) * f
                out = []
                for k, (lat, p, x, y, half) in enumerate(run):
                    s = (lat - c) * f                      # lateral shift of this pin's end
                    a = smax - abs(s) + LEAD               # depth (beyond the pad end) where the 45-degree part starts
                    end_depth = smax + LEAD + OUT
                    ex, ey = x + d[0] * half, y + d[1] * half              # outer end of the pad
                    ux, uy = d                                             # outward
                    vx, vy = (0, 1) if d[0] else (1, 0)                    # lateral axis
                    pts = [(x, y), (ex + ux * a, ey + uy * a),
                           (ex + ux * (a + abs(s)) + vx * s, ey + uy * (a + abs(s)) + vy * s),
                           (ex + ux * end_depth + vx * s, ey + uy * end_depth + vy * s)]
                    if with_via and k % 2:
                        pts.append((ex + ux * (end_depth + 0.9) + vx * s, ey + uy * (end_depth + 0.9) + vy * s))
                    pts = [q for i, q in enumerate(pts) if i == 0 or abs(q[0] - pts[i - 1][0]) + abs(q[1] - pts[i - 1][1]) > 1e-6]
                    out.append((p, x, y, ex, ey, ux, uy, pts))
                return out

            def clear(pts, code):
                return not any(blocked(pcbnew.SHAPE_SEGMENT(P(*q0), P(*q1), int(W * M)), layer, code)
                               for q0, q1 in zip(pts, pts[1:]))
            # spread about the middle of the run; if that hits copper already there (rev B: the decoupling caps wired by
            # tools/brain_decap.py next to the supply pins), keep the end pin next to it straight and spread away from it
            plan = None
            for c in ((run[0][0] + run[-1][0]) / 2, run[-1][0], run[0][0]):
                cand = combs(c)
                if all(clear(q[-1], q[0].GetNetCode()) for q in cand):
                    plan = cand
                    break
            if plan is None:
                plan = combs((run[0][0] + run[-1][0]) / 2)
            elif len(run) > 1 and c != (run[0][0] + run[-1][0]) / 2:
                print("  %s pins %s: comb anchored at pin %s" % (ref, "-".join(t[1].GetNumber() for t in (run[0], run[-1])),
                                                                 (run[-1] if c == run[-1][0] else run[0])[1].GetNumber()))
            for p, x, y, ex, ey, ux, uy, pts in plan:
                ok = False
                for cand in (pts, [(x, y), (ex + ux * OUT, ey + uy * OUT)]):   # the comb, else a short straight stub
                    segs = []
                    for q0, q1 in zip(cand, cand[1:]):
                        sh = pcbnew.SHAPE_SEGMENT(P(*q0), P(*q1), int(W * M))
                        if blocked(sh, layer, p.GetNetCode()):
                            break
                        segs.append((q0, q1))
                    else:
                        ok = True
                        if cand is not pts:
                            print("  %s pin %s (%s): comb blocked, short straight stub" % (ref, p.GetNumber(), p.GetNetname()))
                        break
                if not ok:
                    n_skip += 1
                    print("  %s pin %s (%s): stub blocked, left to the router" % (ref, p.GetNumber(), p.GetNetname()))
                    continue
                for q0, q1 in segs:
                    t = pcbnew.PCB_TRACK(b)
                    t.SetStart(P(*q0)); t.SetEnd(P(*q1)); t.SetWidth(int(W * M)); t.SetLayer(layer)
                    t.SetNetCode(p.GetNetCode()); t.SetLocked(True)
                    b.Add(t)
                if with_via and cand is pts:
                    vp = P(*segs[-1][1])
                    circ = pcbnew.SHAPE_CIRCLE(vp, int(0.3 * M))
                    if not any(blocked(circ, L, p.GetNetCode()) for L in (pcbnew.F_Cu, pcbnew.B_Cu)):
                        v = pcbnew.PCB_VIA(b)
                        v.SetPosition(vp); v.SetWidth(int(0.6 * M)); v.SetDrill(int(0.3 * M))
                        v.SetNetCode(p.GetNetCode()); v.SetLocked(True)
                        b.Add(v)
                n_ok += 1
b.Save(dst)
print("QFN fan-out: %d pins, %d left to the router" % (n_ok, n_skip))
