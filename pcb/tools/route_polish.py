#!/usr/bin/env python3
"""Tidy routed copper without changing what is connected (no new vias, nothing ripped up):

    python3 tools/route_polish.py --in IN.kicad_pcb --out OUT.kicad_pcb [--comfort 0.2]

In this order (each step is verified against the house clearance of `pcb/fab_spec.json`; a change that would make any
copper too close is not made):
  1. zero-length segments are deleted and collinear segments of one net that meet in a plain joint are merged;
  2. a segment at an odd angle (not 0 / 45 / 90 degrees) becomes a straight run plus a 45 degree run with the same end
     points (the end points stay, so connectivity cannot change);
  3. a sharp bend (two segments of one net meeting at 45 degrees) is opened into two blunt bends;
  4. copper closer than the comfort distance (default 0.2 mm) is nudged apart when there is room (spec_fix's mover).
Then run `finalize.py` (zone refill) and the checks.  pcbnew rewrites the project file next to the board it saves: run it on a
scratch copy and restore the project file."""
import argparse
import collections
import math
import os
import sys

import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import check_spec  # noqa: E402
import spec_fix  # noqa: E402
from spec_fix import CU, M, P, uid, v2  # noqa: E402

TOL = 0.5          # degrees: within this of 0 / 45 / 90 counts as straight


def tracks(board):
    return [t for t in board.GetTracks() if t.GetClass() != "PCB_VIA" and t.GetLayer() in CU]


def angle(t):
    dx, dy = (t.GetEnd().x - t.GetStart().x) / M, (t.GetEnd().y - t.GetStart().y) / M
    return abs(math.degrees(math.atan2(dy, dx))) % 90


def is_octi(a):
    return a < TOL or a > 90 - TOL or abs(a - 45) < TOL


def new_track(board, like, p, q):
    t = pcbnew.PCB_TRACK(board)
    t.SetLayer(like.GetLayer())
    t.SetNet(like.GetNet())
    t.SetWidth(like.GetWidth())
    t.SetStart(P(*p))
    t.SetEnd(P(*q))
    return t


class Polisher(spec_fix.Fixer):
    def __init__(self, board, spec):
        super().__init__(board, spec)
        ol = pcbnew.SHAPE_POLY_SET()
        board.GetBoardPolygonOutlines(ol, True)
        self.inner = pcbnew.SHAPE_POLY_SET(ol)
        self.inner.Inflate(-int((spec["house"]["edge_clearance"] + 0.3) * M), pcbnew.CORNER_STRATEGY_ROUND_ALL_CORNERS, int(0.05 * M))

    def inside(self, *pts):
        return all(self.inner.Contains(P(*p)) for p in pts)

    def clean(self, t):
        return not self.conflicts(t)

    # 1 ---------------------------------------------------------------------------------------------------------------
    def cleanup(self):
        """delete zero-length segments, merge collinear plain joints; returns (deleted, merged)"""
        dead = []
        seen = set()
        for t in tracks(self.b):
            a, c = (t.GetStart().x, t.GetStart().y), (t.GetEnd().x, t.GetEnd().y)
            key = (t.GetNetCode(), t.GetLayer(), min(a, c), max(a, c))
            if math.hypot(a[0] - c[0], a[1] - c[1]) < 0.01 * M or key in seen:      # a stub under 10 um or an exact duplicate
                dead.append(t)
            seen.add(key)
        gone = {uid(t) for t in dead}
        merged = 0
        for t in tracks(self.b):
            if uid(t) in gone:
                continue
            kind, mates = self.joint(t, "E")
            if kind != "free" or len(mates) != 2:
                continue
            o, e = mates[1]
            if uid(o) in gone or o.GetWidth() != t.GetWidth() or o.GetStart() == o.GetEnd():
                continue
            far = o.GetEnd() if e == "S" else o.GetStart()
            a, b, c = v2(t.GetStart()), v2(t.GetEnd()), v2(far)
            cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0])
            dot = (b[0] - a[0]) * (c[0] - b[0]) + (b[1] - a[1]) * (c[1] - b[1])
            if abs(cross) < 1e-6 and dot > 0:
                t.SetEnd(far)
                gone.add(uid(o))
                dead.append(o)
                merged += 1
        for o in dead:
            self.b.Remove(o)
        return len(dead) - merged, merged

    def overlaps(self):
        """two segments of one net that leave a joint in the same direction overlap: the longer one is cut back to the far end of the shorter"""
        n = 0
        for t in tracks(self.b):
            for end in ("S", "E"):
                kind, mates = self.joint(t, end)
                if kind != "free" or len(mates) != 2:
                    continue
                o, e = mates[1]
                a = v2(t.GetEnd() if end == "S" else t.GetStart())
                j = v2(t.GetStart() if end == "S" else t.GetEnd())
                c = v2(o.GetEnd() if e == "S" else o.GetStart())
                u, w = (a[0] - j[0], a[1] - j[1]), (c[0] - j[0], c[1] - j[1])
                nu, nw = math.hypot(*u), math.hypot(*w)
                if nu < 1e-6 or nw < 1e-6 or (u[0] * w[0] + u[1] * w[1]) / (nu * nw) < 0.99999 or max(nu, nw) > 3.0:
                    continue
                short, long_, F = (t, o, a) if nu < nw else (o, t, c)
                lend = e if long_ is o else end                  # the end of the long segment that sits at the joint
                if uid(short) == uid(long_):
                    continue
                (long_.SetStart if lend == "S" else long_.SetEnd)(P(*F))
                n += 1
        return n

    def collapse(self, limit=0.05):
        """a jog shorter than `limit` between two plain joints is removed: the neighbour on one side is pulled onto the other end"""
        n, dead = 0, []
        for t in tracks(self.b):
            if t.GetLength() / M >= limit or t.GetLength() == 0:
                continue
            ks, ms = self.joint(t, "S")
            ke, me = self.joint(t, "E")
            if ks != "free" or ke != "free" or len(ms) != 2 or len(me) != 2:
                continue
            (a, ea), (c, ec) = ms[1], me[1]
            if uid(a) == uid(c) or uid(a) in {uid(x) for x in dead} or uid(c) in {uid(x) for x in dead}:
                continue
            old_a = a.GetStart() if ea == "S" else a.GetEnd()
            (a.SetStart if ea == "S" else a.SetEnd)(t.GetEnd())               # a now meets c at t's far end
            if self.clean(a):
                dead.append(t)
                n += 1
                continue
            (a.SetStart if ea == "S" else a.SetEnd)(old_a)
            old_c = c.GetStart() if ec == "S" else c.GetEnd()
            (c.SetStart if ec == "S" else c.SetEnd)(t.GetStart())             # or c onto t's near end
            if self.clean(c):
                dead.append(t)
                n += 1
            else:
                (c.SetStart if ec == "S" else c.SetEnd)(old_c)
        for t in dead:
            t.SetEnd(t.GetStart())                                            # zero length: the cleanup phase deletes it
        return n

    def vias_out_of_pads(self):
        """a via whose centre lies inside an SMD pad (solder wicks down the barrel) moves out to the nearest clear spot; the
        track ends on it follow (a stub from the pad is added when nothing but the pad was on it)"""
        n = 0
        smd = [(f, p) for f in self.b.GetFootprints() for p in f.Pads() if p.GetAttribute() in (pcbnew.PAD_ATTRIB_SMD, pcbnew.PAD_ATTRIB_CONN)]
        for v in [t for t in self.b.GetTracks() if t.GetClass() == "PCB_VIA"]:
            pos = v.GetPosition()
            own = [p for f, p in smd if p.HitTest(pos)]
            if not own:
                continue
            pad = own[0]
            attached = [t for t in tracks(self.b) if t.GetNetCode() == v.GetNetCode() and (t.GetStart() == pos or t.GetEnd() == pos)]
            done = False
            for r in [0.1 * k for k in range(4, 14)]:
                for a in range(0, 360, 15):
                    q = P(pos.x / M + r * math.cos(math.radians(a)), pos.y / M + r * math.sin(math.radians(a)))
                    if any(p.HitTest(q) for f, p in smd) or not self.inside(v2(q)):
                        continue
                    if not self.via_clean(v, q):
                        continue
                    saved = [(t, t.GetStart(), t.GetEnd()) for t in attached]
                    v.SetPosition(q)
                    for t in attached:
                        (t.SetStart if t.GetStart() == pos else t.SetEnd)(q)
                    added = None
                    if not attached:
                        added = new_track(self.b, v, v2(pad.GetPosition()), v2(q))
                        added.SetLayer(pad.GetLayer() if pad.GetLayer() in CU else pcbnew.F_Cu)
                        added.SetWidth(int(0.2 * M))
                    ok = all(self.clean(t) for t in attached) and (added is None or self.clean(added))
                    if ok:
                        if added is not None:
                            self.b.Add(added)
                            self.idx.add(("track", added), None, 0.0)
                        n += 1
                        done = True
                        break
                    v.SetPosition(pos)
                    for t, a0, b0 in saved:
                        t.SetStart(a0)
                        t.SetEnd(b0)
                if done:
                    break
        return n

    def via_clean(self, v, q):
        """no other-net copper within the house clearance of via v placed at q, on either outer layer"""
        old = v.GetPosition()
        v.SetPosition(q)
        bad = False
        for layer in CU:
            sh = v.GetEffectiveShape(layer)
            for it in self.idx.near(v.GetBoundingBox(), self.clr + 0.5):
                kind, o = it
                if uid(o) == uid(v) or o.GetNetCode() == v.GetNetCode():
                    continue
                s2 = spec_fix.shape_of(it, layer)
                if s2 is not None and sh.Collide(s2, int(self.clr * M)):
                    bad = True
        v.SetPosition(old)
        return not bad

    # 2 ---------------------------------------------------------------------------------------------------------------
    def straighten(self):
        n = 0
        for t in tracks(self.b):
            if is_octi(angle(t)) or t.GetLength() / M < 0.05:
                continue
            p, q = v2(t.GetStart()), v2(t.GetEnd())
            dx, dy = q[0] - p[0], q[1] - p[1]
            sx, sy = (1 if dx >= 0 else -1), (1 if dy >= 0 else -1)
            ax, ay = abs(dx), abs(dy)
            if ax >= ay:
                cands = [(p[0] + sx * ay, p[1] + sy * ay), (p[0] + sx * (ax - ay), p[1])]       # 45 first / straight first
            else:
                cands = [(p[0] + sx * ax, p[1] + sy * ax), (p[0], p[1] + sy * (ay - ax))]
            for c in cands:
                if not self.inside(p, c, q):
                    continue
                a = new_track(self.b, t, p, c)
                b = new_track(self.b, t, c, q)
                if self.clean(a) and self.clean(b):
                    t.SetEnd(P(*c))                    # t becomes the first leg, b the second
                    if self.clean(t):
                        self.b.Add(b)
                        self.idx.add(("track", b), None, 0.0)
                        n += 1
                        break
                    t.SetEnd(P(*q))
        return n

    # 3 ---------------------------------------------------------------------------------------------------------------
    def blunt(self, d=0.3):
        """a 45 degree bend between two octilinear segments becomes a 90 and a 135 degree bend"""
        n = 0
        for t in tracks(self.b):
            for end in ("S", "E"):
                kind, mates = self.joint(t, end)
                if kind != "free" or len(mates) != 2:
                    continue
                o, e = mates[1]
                if o.GetWidth() != t.GetWidth() or not is_octi(angle(t)) or not is_octi(angle(o)):
                    continue
                J = v2(t.GetStart() if end == "S" else t.GetEnd())
                ta = v2(t.GetEnd() if end == "S" else t.GetStart())
                ob = v2(o.GetEnd() if e == "S" else o.GetStart())
                u = (ta[0] - J[0], ta[1] - J[1])
                w = (ob[0] - J[0], ob[1] - J[1])
                nu, nw = math.hypot(*u), math.hypot(*w)
                if nu < 1e-6 or nw < 1e-6:
                    continue
                cs = (u[0] * w[0] + u[1] * w[1]) / (nu * nw)
                if abs(cs - math.cos(math.radians(45))) > 0.01:
                    continue
                if min(nu, nw) < d + 0.15:
                    continue
                uh, wh = (u[0] / nu, u[1] / nu), (w[0] / nw, w[1] / nw)
                A = (J[0] + uh[0] * d, J[1] + uh[1] * d)                     # on t
                # middle leg: travel direction -uh turned 90 degrees toward wh; land on o's line
                m = (-uh[1], uh[0]) if (-uh[1] * wh[0] + uh[0] * wh[1]) > 0 else (uh[1], -uh[0])
                # solve A + m*l = J + wh*b
                det = m[0] * (-wh[1]) - m[1] * (-wh[0])
                if abs(det) < 1e-9:
                    continue
                rx, ry = J[0] - A[0], J[1] - A[1]
                l = (rx * (-wh[1]) - ry * (-wh[0])) / det
                bb = (m[0] * ry - m[1] * rx) / det
                if l < 0.1 or bb < 0.1 or bb > nw - 0.15 or l > 3 * d:
                    continue
                B = (J[0] + wh[0] * bb, J[1] + wh[1] * bb)
                if not self.inside(A, B):
                    continue
                mid = new_track(self.b, t, A, B)
                old_t_end, old_o = (t.GetStart() if end == "S" else t.GetEnd()), (o.GetStart() if e == "S" else o.GetEnd())
                (t.SetStart if end == "S" else t.SetEnd)(P(*A))
                (o.SetStart if e == "S" else o.SetEnd)(P(*B))
                if self.clean(mid) and self.clean(t) and self.clean(o):
                    self.b.Add(mid)
                    self.idx.add(("track", mid), None, 0.0)
                    n += 1
                else:
                    (t.SetStart if end == "S" else t.SetEnd)(old_t_end)
                    (o.SetStart if e == "S" else o.SetEnd)(old_o)
        return n


def comfort(board, spec, want, rounds=4):
    s = {**spec, "house": {**spec["house"], "clearance": want}}
    fx = spec_fix.Fixer(board, s)
    before = len(fx.violations())
    for _ in range(rounds):
        if not fx.round(margin=0.01, max_shift=0.06):
            break
    return before, len(fx.violations())


PHASES = ("viaout", "overlap", "cleanup", "cleanup", "collapse", "cleanup", "straighten", "cleanup", "blunt", "cleanup")


def run_phase(phase, src, out, want):
    spec = check_spec.load_spec()
    board = pcbnew.LoadBoard(src)
    if phase == "cleanup":
        d, m = Polisher(board, spec).cleanup()
        print("deleted %d zero-length segments, merged %d collinear joints" % (d, m))
    elif phase == "overlap":
        print("cut back %d overlapping segments" % Polisher(board, spec).overlaps())
    elif phase == "viaout":
        print("moved %d vias out of SMD pads" % Polisher(board, spec).vias_out_of_pads())
    elif phase == "collapse":
        print("collapsed %d tiny jogs" % Polisher(board, spec).collapse())
    elif phase == "straighten":
        print("straightened %d odd-angle segments" % Polisher(board, spec).straighten())
    elif phase == "blunt":
        print("opened %d sharp bends" % Polisher(board, spec).blunt())
    else:
        b0, b1 = comfort(board, spec, want)
        print("copper closer than %.2f mm: %d -> %d" % (want, b0, b1))
    board.Save(out)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--in", dest="src", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--comfort", type=float, default=0.2)
    ap.add_argument("--phase", choices=sorted(set(PHASES)))
    a = ap.parse_args()
    if a.phase:                                     # one phase in this process
        run_phase(a.phase, a.src, a.out, a.comfort)
        return
    import shutil
    import subprocess
    import tempfile
    with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as t:       # pcbnew crashes when items are removed and the board is iterated again: one process per phase
        cur = os.path.join(t, "p0.kicad_pcb")
        shutil.copy(a.src, cur)
        for i, ph in enumerate(PHASES):
            nxt = os.path.join(t, "p%d.kicad_pcb" % (i + 1))
            r = subprocess.run([sys.executable, "-I", os.path.abspath(__file__), "--in", cur, "--out", nxt, "--phase", ph,
                                "--comfort", str(a.comfort)], capture_output=True, text=True)
            sys.stdout.write("".join(l + "\n" for l in r.stdout.splitlines() if "Debug" not in l))
            if r.returncode:
                sys.exit(r.stderr)
            cur = nxt
        shutil.copy(cur, a.out)


if __name__ == "__main__":
    main()
