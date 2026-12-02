#!/usr/bin/env python3
"""Re-route the copper that trespasses on a part (see tools/check_trespass.py) with the Rust router, and nothing else.

    python3 reroute_trespass.py BOARD.kicad_pcb OUT.kicad_pcb [--lead 0.6] [--nets A,B] [--rip-up] [--second-pass]

1. finds every foreign track segment / via that breaks a part keep-out (tools/check_trespass.py `scan`);
2. cuts out of each offending segment only the stretch inside the keep-out plus `--lead` mm on both sides (a segment that
   is entirely inside goes whole), removes the offending vias; the rest of the net, and every other net, is untouched;
3. runs the router chain on a scratch copy, restricted to the cut nets: export (keep-outs included) -> `steno-router` ->
   import -> `tools/finalize.py` (dangling clean-up, zone refill).  The router joins the pieces again around the part: the
   keep-outs are hard obstacles, so the new stretch is a jog beside the part, not through it.
Env as `route.sh`: ROUTER_BIN, ROUTER_HOLE_MARGIN, ROUTER_WORK.  Prints the nets it cut and the findings before / after."""
import argparse
import json
import math
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "tools"))
import check_connectivity  # noqa: E402,F401
import check_trespass as ct  # noqa: E402
import pcbq  # noqa: E402
from pcbq import pcbnew, M  # noqa: E402


def intrusion(t, ko, margin, step=0.01):
    """arc-length interval [s0, s1] (mm) of segment t inside the keep-out of ko (copper edge closer than margin), or None"""
    a, c = (t.GetStart().x / M, t.GetStart().y / M), (t.GetEnd().x / M, t.GetEnd().y / M)
    L = math.hypot(c[0] - a[0], c[1] - a[1])
    hw = t.GetWidth() / M / 2
    n = max(1, int(L / step))
    hit = []
    for i in range(n + 1):
        p = (a[0] + (c[0] - a[0]) * i / n, a[1] + (c[1] - a[1]) * i / n)
        if ct.seg_hull_dist(p, p, ko["hull"]) - hw < margin - 1e-6:
            hit.append(i)
    if not hit:
        return None
    return hit[0] * L / n, hit[-1] * L / n


def cut_one(b, job, lead):
    """cut every stretch of the finding's net that breaks the finding's keep-out out of the in-memory board (all its
    segments there, or the router could not rejoin the ends: they would lie inside the keep-out): a track loses the part
    inside the keep-out plus `lead` mm on each side, a via is removed; returns the net name"""
    ko, first, _ = job
    net = first.GetNetname()
    margin = ct.house()["part_keepout_margin"]
    todo = [(item, kind) for k2, item, kind, zone, gap, xy in ct.scan(b, None, [ko]) if item.GetNetname() == net]
    for item, kind in todo:
        if kind == "track":
            iv = intrusion(item, ko, margin)
            L = item.GetLength() / M
            lo, hi = max(0.0, iv[0] - lead), min(L, iv[1] + lead)
            a, c = item.GetStart(), item.GetEnd()

            def at(s, a=a, c=c, L=L):
                u = s / L if L else 0
                return pcbnew.VECTOR2I(int(round(a.x + (c.x - a.x) * u)), int(round(a.y + (c.y - a.y) * u)))
            for p0, p1 in ((0.0, lo), (hi, L)):
                if p1 - p0 > 0.02:
                    n = pcbnew.PCB_TRACK(b)
                    n.SetLayer(item.GetLayer())
                    n.SetWidth(item.GetWidth())
                    n.SetNet(item.GetNet())
                    n.SetStart(a if p0 == 0.0 else at(p0))
                    n.SetEnd(c if p1 == L else at(p1))
                    b.Add(n)
    for item, kind in todo:
        b.Remove(item)
    return net


def trim_round(b):
    """one round of tail trimming on the in-memory board: a track end that touches nothing of its net is cut back to the
    nearest point where other copper of the net meets the track's body (the router joins a path onto the side of an old
    stub, leaving a tail beyond the joint), or the whole track goes when nothing meets it (a true stub).  Returns how many
    tracks it changed.  Deleting the whole track, as finalize.py does for every DRC "dangling" item, would cut the joint's
    other half off."""
    import check_connectivity as cc
    ends = cc.dangling_ends(b)
    if not ends:
        return 0
    segs, vias = pcbq.tracks(b)
    by_net = pcbq.by_net(segs)
    vby = pcbq.by_net(vias)
    kill, add = {}, []
    for net, lname, x, y in ends:
        layer = b.GetLayerID(lname)
        for t in by_net.get(net, ()):
            if t.GetLayer() != layer or t.m_Uuid.AsString() in kill:
                continue
            a, c = (t.GetStart().x / M, t.GetStart().y / M), (t.GetEnd().x / M, t.GetEnd().y / M)
            if min(math.hypot(a[0] - x, a[1] - y), math.hypot(c[0] - x, c[1] - y)) > 0.002:
                continue
            at_start = math.hypot(a[0] - x, a[1] - y) <= 0.002
            far, near = (c, a) if at_start else (a, c)
            L = math.hypot(c[0] - a[0], c[1] - a[1])
            hw = t.GetWidth() / M / 2
            cands = []
            for o in by_net.get(net, ()):
                if o is t or o.GetLayer() != layer:
                    continue
                for which, e in (("S", o.GetStart()), ("E", o.GetEnd())):
                    q = (e.x / M, e.y / M)
                    d = ct._pt_seg(q, a, c)
                    u = ((q[0] - a[0]) * (c[0] - a[0]) + (q[1] - a[1]) * (c[1] - a[1])) / (L * L) if L else 0
                    if d <= hw and 0.0 < u < 1.0:
                        cands.append((u, (a[0] + (c[0] - a[0]) * u, a[1] + (c[1] - a[1]) * u), o, which))
            for v in vby.get(net, ()):
                q = (v.GetPosition().x / M, v.GetPosition().y / M)
                d = ct._pt_seg(q, a, c)
                u = ((q[0] - a[0]) * (c[0] - a[0]) + (q[1] - a[1]) * (c[1] - a[1])) / (L * L) if L else 0
                if d <= v.GetWidth(layer) / M / 2 - hw and 0.0 < u < 1.0:
                    cands.append((u, (a[0] + (c[0] - a[0]) * u, a[1] + (c[1] - a[1]) * u), None, None))
            kill[t.m_Uuid.AsString()] = t
            if cands:
                u, q, o, which = min(cands, key=lambda k: k[0]) if at_start else max(cands, key=lambda k: k[0])
                # keep the part from the joint towards the far end; the joining end moves onto the joint exactly
                add.append((t, q, far))
                if o is not None:
                    pt = pcbnew.VECTOR2I(int(round(q[0] * M)), int(round(q[1] * M)))
                    (o.SetStart if which == "S" else o.SetEnd)(pt)
            break
    for t, q, far in add:
        n = pcbnew.PCB_TRACK(b)
        n.SetLayer(t.GetLayer())
        n.SetWidth(t.GetWidth())
        n.SetNet(t.GetNet())
        n.SetStart(pcbnew.VECTOR2I(int(round(q[0] * M)), int(round(q[1] * M))))
        n.SetEnd(pcbnew.VECTOR2I(int(round(far[0] * M)), int(round(far[1] * M))))
        b.Add(n)
    for t in kill.values():
        b.Remove(t)
    return len(kill)


_KEEP = []        # pcbnew crashes (untyped board object) when a loaded board is freed and another one is loaded


def trim_file(path):
    for _ in range(8):
        b = pcbq.load(path)
        n = trim_round(b)
        if not n:
            return
        b.Save(path)
        _KEEP.append(b)


def next_job(b, skip_keys, only_nets, skip_nets, skip_refs):
    """the first finding that is not skipped (worst first: core before ring) as (keepout, item, kind) or None"""
    kos = ct.keepouts(b)
    found = [(0 if zone == "core" else 1, ko["ref"], item.GetNetname(), (ko, item, kind))
             for ko, item, kind, zone, gap, xy in ct.scan(b, None, kos)]
    found.sort(key=lambda f: f[:3])
    for _, ref, net, job in found:
        if (only_nets and net not in only_nets) or net in skip_nets or ref in skip_refs or (ref, net) in skip_keys:
            continue
        return job
    return None


def run(cmd, **kw):
    r = subprocess.run(cmd, capture_output=True, text=True, **kw)
    if r.returncode:
        raise RuntimeError("%s failed:\n%s%s" % (cmd[:3], r.stdout[-800:], r.stderr[-800:]))
    return r.stdout + r.stderr


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("src", nargs="?")
    ap.add_argument("dst", nargs="?")
    ap.add_argument("--lead", type=float, default=0.6, help="mm of track cut beyond the keep-out on each side")
    ap.add_argument("--nets", default="", help="only these nets (comma separated); default every trespasser")
    ap.add_argument("--skip", default="", help="nets that are left alone (comma separated)")
    ap.add_argument("--skip-refs", default="", help="parts whose findings are left alone (comma separated)")
    ap.add_argument("--via-cost", default="60", help="router via cost in cells (default 60: a jog on the same layer beats a hop over the part)")
    ap.add_argument("--rip-up", action="store_true")
    ap.add_argument("--second-pass", action="store_true")
    ap.add_argument("--keep-work", action="store_true")
    ap.add_argument("--step", action="store_true", help=argparse.SUPPRESS)
    ap.add_argument("--trim", default="", help="internal: trim the tails of one board file")
    ap.add_argument("--work", default="", help="work folder; a cur.kicad_pcb in it is resumed (pcbnew can drop a board object, rerun with the same --work)")
    a = ap.parse_args()
    if a.trim:
        return trim_file(a.trim)
    os.makedirs(os.path.expanduser("~/.cache/tmp"), exist_ok=True)
    work = a.work or tempfile.mkdtemp(dir=os.path.expanduser("~/.cache/tmp"), prefix="steno-trespass.")
    os.makedirs(work, exist_ok=True)
    split = lambda t: set(filter(None, t.split(",")))
    only, skip_nets, skip_refs = split(a.nets), split(a.skip), split(a.skip_refs)
    cmd0 = [os.environ["ROUTER_BIN"]] if os.environ.get("ROUTER_BIN") else [
        "cargo", "run", "--release", "--locked", "--quiet", "--manifest-path", os.path.join(HERE, "Cargo.toml"), "--"]
    cur = os.path.join(work, "cur.kicad_pcb")
    if not os.path.exists(cur):
        subprocess.run(["cp", a.src, cur], check=True)
        for ext in (".kicad_pro", ".kicad_dru"):
            base = os.path.splitext(a.src)[0] + ext
            if os.path.exists(base):
                subprocess.run(["cp", base, os.path.splitext(cur)[0] + ext], check=True)
    if a.step:
        skip_json = os.path.join(work, "skip.json")
        skip_keys = set(map(tuple, json.load(open(skip_json)))) if os.path.exists(skip_json) else set()
        b = pcbq.load(cur)
        job = next_job(b, skip_keys, only, skip_nets, skip_refs)
        if job is None:
            sys.exit(10)
        ko, item, kind = job
        key = (ko["ref"], item.GetNetname())
        where = "%s %s at (%.2f, %.2f)" % (item.GetNetname(), ko["ref"], item.GetPosition().x / M, item.GetPosition().y / M)
        net = cut_one(b, job, a.lead)
        cutp, bj, rj, outp = (os.path.join(work, n) for n in ("cut.kicad_pcb", "board.json", "result.json", "next.kicad_pcb"))
        b.Save(cutp)
        skip_keys.add(key)
        json.dump(sorted(skip_keys), open(skip_json, "w"))
        run([sys.executable, os.path.join(HERE, "export_board.py"), cutp, bj])
        cmd = cmd0 + ["route", "--in", bj, "--out", rj, "--nets", net, "--quiet", "--via-cost", a.via_cost,
                      "--hole-margin", os.environ.get("ROUTER_HOLE_MARGIN", "0.35")]
        cmd += (["--rip-up"] if a.rip_up else []) + (["--second-pass"] if a.second_pass else [])
        run(cmd)
        res = json.load(open(rj))
        if res["failed"] or net in res["failed"]:
            print("FAILED   %s (router could not close the net around the part)" % where, flush=True)
            sys.exit(11)
        run([sys.executable, os.path.join(HERE, "import_tracks.py"), cutp, rj, outp])
        os.replace(outp, cur)
        print("rerouted %s: %d tracks, %d vias" % (where, len(res["tracks"]), len(res["vias"])), flush=True)
        sys.exit(0)
    # every step runs in its own process: pcbnew's Python layer crashes when a loaded board is freed and another one loaded
    me = [sys.executable, "-I", os.path.abspath(__file__)]
    passthru = ["--lead", str(a.lead), "--nets", a.nets, "--skip", a.skip, "--skip-refs", a.skip_refs, "--via-cost", a.via_cost,
                "--work", work] + (["--rip-up"] if a.rip_up else []) + (["--second-pass"] if a.second_pass else [])
    done = failed = 0
    for it in range(300):
        r = subprocess.run(me + ["--step", a.src, a.dst] + passthru, text=True)
        if r.returncode == 10:
            break
        if r.returncode not in (0, 11):
            sys.exit("step crashed (exit %d)" % r.returncode)
        done += r.returncode == 0
        failed += r.returncode == 11
        subprocess.run(me + ["--trim", cur], check=True)
    subprocess.run([sys.executable, os.path.join(HERE, "..", "tools", "finalize.py"), "--in", cur, "--out", a.dst], check=True)
    print("rerouted %d, failed %d" % (done, failed))
    print("after:")
    subprocess.run([sys.executable, "-I", os.path.join(HERE, "..", "tools", "check_trespass.py"), "--pcb", a.dst, "--strict", "--list"])
    if not a.keep_work:
        import shutil
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    main()
