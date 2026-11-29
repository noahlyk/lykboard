#!/usr/bin/env python3
"""Remove every via whose disc overlaps the copper of an SMD pad (solder wicks down an open via barrel and starves a
hand-soldered joint), plus the track pieces that become dangling because of it.  The nets stay open for the router.

    python3 tools/strip_pad_vias.py IN.kicad_pcb OUT.kicad_pcb [--list] [--locked] [--keep-nets GND,+3V3A]

Locked vias (generate.py's plane fan-out vias next to the hall sensors, MCU fan-out) are kept and reported unless
--locked is given.  Vias of the plane nets (--keep-nets, default GND,+3V3A) are always kept, locked or not: the router never routes
planes and cannot put them back, so those are fixed in generate.py.
Skipped (reported): through-hole pads (the barrel is the pad's own) and test points (reference TP*).
The input is never modified.  Steps (each board edit runs in its own process, see tools/finalize.py):
  1. find the vias (pcbnew, read only) -> 2. remove them in a copy -> 3. tools/finalize.py (dangling clean-up,
  zone refill) -> OUT.  Then run `router/route.sh OUT.kicad_pcb ...` to re-route the open nets.
"""
import argparse, json, os, shutil, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))


def find(path):
    """Vias in SMD pads (and the skipped TH / TP overlaps), as dicts; the board is only read."""
    import pcbnew
    b = pcbnew.LoadBoard(path)
    hit, skipped = {}, []
    smd = []
    for fp in b.GetFootprints():
        ref = fp.GetReference()
        for p in fp.Pads():
            for l in (pcbnew.F_Cu, pcbnew.B_Cu):
                if not p.IsOnLayer(l):
                    continue
                ps = p.GetEffectivePolygon(l)
                if ps.OutlineCount() == 0:
                    continue
                smd.append((ref, p.GetNumber(), p.HasHole(), ps, l))
    for t in b.GetTracks():
        if t.Type() != pcbnew.PCB_VIA_T:
            continue
        pos, rad = t.GetPosition(), t.GetWidth(pcbnew.F_Cu) // 2
        for ref, num, hole, ps, l in smd:
            if not ps.Collide(pos, rad):
                continue
            row = {"uuid": t.m_Uuid.AsString(), "net": t.GetNetname(), "x": round(pcbnew.ToMM(pos.x), 3),
                   "y": round(pcbnew.ToMM(pos.y), 3), "pad": "%s.%s" % (ref, num), "locked": bool(t.IsLocked())}
            if hole or ref.startswith("TP"):
                skipped.append(row)
            else:
                hit[row["uuid"]] = row
    return list(hit.values()), skipped, b


def cascade(b, vias):
    """uuids of the tracks that become dangling when the vias `vias` (uuids) are removed: a track end that touched
    only removed copper is left hanging, so the track goes too, and so on along the chain (finalize.py would peel
    one piece per DRC round, 10 s each; this does the whole chain in one go).  Ends that were already loose are left
    for finalize.py."""
    import pcbnew
    mm = pcbnew.ToMM
    tracks, viaobj = [], []
    for t in b.GetTracks():
        if t.Type() == pcbnew.PCB_VIA_T:
            viaobj.append((t.m_Uuid.AsString(), t.GetNetCode(), (mm(t.GetPosition().x), mm(t.GetPosition().y)),
                           mm(t.GetWidth(pcbnew.F_Cu)) / 2))
        else:
            tracks.append((t.m_Uuid.AsString(), t.GetNetCode(), t.GetLayer(), (mm(t.GetStart().x), mm(t.GetStart().y)),
                           (mm(t.GetEnd().x), mm(t.GetEnd().y)), mm(t.GetWidth()) / 2))
    pads = {}
    for fp in b.GetFootprints():
        for p in fp.Pads():
            for l in (pcbnew.F_Cu, pcbnew.B_Cu):
                if p.IsOnLayer(l):
                    ps = p.GetEffectivePolygon(l)
                    if ps.OutlineCount():
                        pads.setdefault(p.GetNetCode(), []).append((l, ps))

    zone_nets = {z.GetNetCode() for z in b.Zones()}

    def touches(end, net, layer, skip, gone):
        for u, n, l, a, c, r in tracks:
            # KiCad joins tracks end to end (an end resting on another track's side is not a connection)
            if u != skip and n == net and l == layer and u not in gone and (
                    abs(end[0] - a[0]) + abs(end[1] - a[1]) < 2e-3 or abs(end[0] - c[0]) + abs(end[1] - c[1]) < 2e-3):
                return True
        for u, n, pos, r in viaobj:
            if u != skip and n == net and u not in gone and ((end[0] - pos[0]) ** 2 + (end[1] - pos[1]) ** 2) ** 0.5 <= r + 1e-4:
                return True
        v = pcbnew.VECTOR2I(pcbnew.FromMM(end[0]), pcbnew.FromMM(end[1]))
        return any(l == layer and ps.Collide(v, 1000) for l, ps in pads.get(net, []))

    gone, out = set(vias), []
    changed = True
    while changed:
        changed = False
        for u, n, l, a, c, r in tracks:
            if u in gone:
                continue
            for end in (a, c):
                if touches(end, n, l, u, set()) and not touches(end, n, l, u, gone):
                    gone.add(u)
                    out.append(u)
                    changed = True
                    break
        for u, n, pos, r in viaobj:
            # a via of a net without a zone that touches copper on only one outer layer (or none) is dangling
            if u in gone or n in zone_nets:
                continue
            for layer in (pcbnew.F_Cu, pcbnew.B_Cu):
                if touches(pos, n, layer, u, set()) and not touches(pos, n, layer, u, gone):
                    gone.add(u)
                    out.append(u)
                    changed = True
                    break
    return out


ap = argparse.ArgumentParser()
ap.add_argument("src", nargs="?")
ap.add_argument("out", nargs="?")
ap.add_argument("--list", action="store_true", help="only report, write nothing")
ap.add_argument("--locked", action="store_true", help="also remove locked vias")
ap.add_argument("--keep-nets", default="GND,+3V3A", help="nets whose vias are never removed (planes)")
ap.add_argument("--find", help="internal: board to scan, prints json")
a = ap.parse_args()

KEEP = set(a.keep_nets.split(","))


def wanted(v):
    return v["net"] not in KEEP and (a.locked or not v["locked"])


if a.find:
    h, s, brd = find(a.find)
    kill = [v["uuid"] for v in h if wanted(v)]
    print(json.dumps({"hit": h, "skipped": s, "cascade": cascade(brd, kill)}))
    sys.exit(0)
if not (a.src and (a.out or a.list)):
    sys.exit(__doc__)


def scan(path):
    r = subprocess.run([sys.executable, __file__, "--find", path] + (["--locked"] if a.locked else []),
                       capture_output=True, text=True, check=True)
    d = json.loads(r.stdout.strip().splitlines()[-1])
    return d["hit"], d["skipped"], d["cascade"]


hit, skipped, casc = scan(a.src)
kept = [v for v in hit if not wanted(v)]
hit = [v for v in hit if wanted(v)]
by_net = {}
for v in hit:
    by_net[v["net"]] = by_net.get(v["net"], 0) + 1
print("vias in SMD pads to remove: %d on %d nets" % (len(hit), len(by_net)))
for v in sorted(hit, key=lambda v: v["pad"]):
    print("  %-10s %-14s (%.3f, %.3f)%s" % (v["pad"], v["net"], v["x"], v["y"], " locked" if v["locked"] else ""))
if kept:
    kn = {}
    for v in kept:
        kn[v["net"]] = kn.get(v["net"], 0) + 1
    print("kept (locked, or a --keep-nets plane; --locked removes the locked signal vias): %d  %s" % (len(kept), ", ".join("%s %d" % kv for kv in sorted(kn.items()))))
if skipped:
    print("skipped (through-hole pad or test point): %d" % len(skipped))
    for v in skipped:
        print("  %-10s %-14s (%.3f, %.3f)" % (v["pad"], v["net"], v["x"], v["y"]))
if a.list:
    sys.exit(0)

with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR") or os.path.expanduser("~/.cache")) as t:
    mid = os.path.join(t, "stripped.kicad_pcb")
    shutil.copy(a.src, mid)
    pro = os.path.splitext(a.src)[0] + ".kicad_pro"
    if os.path.exists(pro):
        shutil.copy(pro, os.path.join(t, "stripped.kicad_pro"))
    uf = os.path.join(t, "uuids.json")
    json.dump([v["uuid"] for v in hit] + casc, open(uf, "w"))
    r = subprocess.run([sys.executable, os.path.join(HERE, "finalize.py"), "--remove", mid, "--uuids", uf],
                       capture_output=True, text=True)
    if r.returncode:
        sys.exit("removal failed: " + (r.stderr or r.stdout)[-500:])
    print("removed %d vias + %d track pieces that hung on them" % (len(hit), len(casc)))
    # finalize.py: what the cascade did not catch (a via left with one layer, ...), then the zone refill
    src = mid
    for k in range(4):
        dst = os.path.join(t, "pass%d.kicad_pcb" % k)
        res = subprocess.run([sys.executable, os.path.join(HERE, "finalize.py"), "--in", src, "--out", dst],
                             check=True, capture_output=True, text=True)
        print(res.stdout.strip().replace("\n", "\n  "))
        src = dst
        if "finalize: 0 items" in res.stdout:
            break
    shutil.copy(src, a.out)
    shutil.copy(os.path.splitext(src)[0] + ".kicad_pro", os.path.splitext(a.out)[0] + ".kicad_pro") if os.path.exists(os.path.splitext(src)[0] + ".kicad_pro") else None
