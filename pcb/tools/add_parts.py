#!/usr/bin/env python3
"""Apply a placement delta to the routed board: copy the parts a freshly generated board has and the routed board lacks,
and give existing pads the nets the generator now assigns (rev B: the ESP32-S3 brain block and the F723 pins wired to it).

    python3 tools/add_parts.py --routed kicad/steno.kicad_pcb --gen GEN/steno.kicad_pcb --out OUT.kicad_pcb

Why: Freerouting is not deterministic and the committed board carries post-route work (trespass hops, width pass, J1
move), so a change that only adds parts in free board area is applied to the routed board instead of re-routing it
(pcb/README.md 3).  Every rev A part must sit where the generator puts it (J1's 0.75 mm move of 07b4c24 is in generate.py
since rev B's decoupling rework); a part that moved is an error.  The new nets are then routed with the Rust
router (router/route.sh --nets ...).  Prints the new nets, comma separated, on its last line.
"""
import argparse
import math
import os
import sys
import tempfile

import pcbnew

ap = argparse.ArgumentParser()
ap.add_argument("--routed", required=True)
ap.add_argument("--gen", required=True)
ap.add_argument("--out", required=True)
ap.add_argument("--moved-ok", default="", help="refs allowed to differ in position (comma separated)")
ap.add_argument("--apply-moves", action="store_true", help="move / replace the parts that differ (rip their old copper first); writes OUT.moved (refs, nets that lost copper)")
ap.add_argument("--keep", default="", help="refs that stay where the routed board has them, whatever the generator says (hand repairs)")
ap.add_argument("--renet", action="store_true", help="a pad may change from one net to another (rev C: +3V3A -> +3V3S, VBUS -> SYS); the copper joined to it follows when its pads agree, else it is listed in OUT.mixed")
ap.add_argument("--min-move", type=float, default=1.0, help="with --apply-moves: a part that moves less than this (mm) and is not turned stays where the routed board has it")
a = ap.parse_args()

R = pcbnew.LoadBoard(a.routed)
G = pcbnew.LoadBoard(a.gen)
fr = {f.GetReference(): f for f in R.GetFootprints()}
fg = {f.GetReference(): f for f in G.GetFootprints()}
gone = sorted(set(fr) - set(fg))
assert not gone, "parts on the routed board that the generator no longer makes: %s" % gone
ok_moved = set(filter(None, a.moved_ok.split(",")))
moved, replaced = [], []
for ref in sorted(set(fr) & set(fg)):
    p, q = fr[ref].GetPosition(), fg[ref].GetPosition()
    if ref in a.keep.split(","):
        continue
    same_fp = str(fr[ref].GetFPID().GetLibItemName()) == str(fg[ref].GetFPID().GetLibItemName())
    diff = (abs(p.x - q.x) > 1000 or abs(p.y - q.y) > 1000 or
            abs(fr[ref].GetOrientationDegrees() - fg[ref].GetOrientationDegrees()) % 360 > 0.01)
    if not same_fp:
        replaced.append(ref)
    elif diff:
        turned = abs(fr[ref].GetOrientationDegrees() - fg[ref].GetOrientationDegrees()) % 360 > 0.01
        if a.apply_moves and not turned and math.hypot(p.x - q.x, p.y - q.y) / 1e6 < a.min_move:
            print("%s moves %.2f mm: left where it is" % (ref, math.hypot(p.x - q.x, p.y - q.y) / 1e6))
            continue
        moved.append(ref)
if (moved or replaced) and not a.apply_moves:
    bad = [r for r in moved + replaced if r not in ok_moved]
    if bad:
        sys.exit("part %s moved between the routed and the generated board: not a pure addition (--apply-moves)" % bad[0])
for r in replaced:                                  # another footprint: the old one goes, the generator's comes as a new part
    del fr[r]


PLANES = {"GND", "+3V3A", ""}
M_ = 1e6
SENSE_TRIM = float(os.environ.get("SENSE_TRIM", "1e9"))    # mm: the same for the sensor lines (default: the whole old route goes and is routed again)
TRIM = float(os.environ.get("MOVE_TRIM", "1e9"))   # mm     # mm: a stub left loose by a removed piece is trimmed back only this far from the old pad (the rest of the old route stays)
_KEEP = []     # removed items stay referenced: pcbnew frees them with the Python object and the track list breaks


def rip_old_copper(refs):
    """tracks and vias that touch the OLD pads of `refs` are removed, then every track left with a loose end on those nets (a stub that no longer leads anywhere), repeatedly;
    returns the nets that lost copper (planes excluded)"""
    nets = set()
    pads = [p for r in refs for p in R.FindFootprintByReference(r).Pads()]
    for p in pads:
        nets.add(p.GetNetname())
    gone = []
    for t in list(R.GetTracks()):
        sh = t.GetEffectiveShape()
        for p in pads:
            if t.GetNetname() == p.GetNetname() and sh.Collide(p.GetEffectiveShape(pcbnew.B_Cu), 50000):
                gone.append(t); break
    for t in gone:
        R.Remove(t); _KEEP.append(t)
    live = {n for n in nets if n not in PLANES}
    old_pos = [p.GetPosition() for p in pads]
    while True:
        items = [t for t in R.GetTracks() if t.GetNetname() in live]
        pad_all = [p for f in R.GetFootprints() for p in f.Pads() if p.GetNetname() in live]
        drop = []
        for t in items:
            if t.Type() == pcbnew.PCB_VIA_T:
                continue
            for pt in (t.GetStart(), t.GetEnd()):
                if min(math.hypot(pt.x - q.x, pt.y - q.y) for q in old_pos) > (SENSE_TRIM if t.GetNetname().startswith(("SENSE_", "RAW_")) else TRIM) * M_:
                    continue                                    # a loose end far from the old pad stays: the router joins the new pad to it
                ok = any(p.GetNetname() == t.GetNetname() and p.HitTest(pt, 20000) for p in pad_all)
                if not ok:
                    ok = any(o is not t and o.GetNetname() == t.GetNetname() and o.HitTest(pt, 20000) and
                             (o.Type() == pcbnew.PCB_VIA_T or o.GetLayer() == t.GetLayer()) for o in items)
                if not ok:
                    drop.append(t); break
        if not drop:
            break
        for t in drop:
            R.Remove(t); _KEEP.append(t)
    # vias nothing is attached to any more
    for t in list(R.GetTracks()):
        if t.Type() == pcbnew.PCB_VIA_T and t.GetNetname() in live:
            if not any(o is not t and o.Type() != pcbnew.PCB_VIA_T and o.GetNetname() == t.GetNetname() and o.HitTest(t.GetPosition(), 20000) for o in R.GetTracks()) and \
               not any(p.GetNetname() == t.GetNetname() and p.HitTest(t.GetPosition(), 20000) for p in pad_all):
                R.Remove(t); _KEEP.append(t)
    return live


moved_nets = set()
if a.apply_moves and (moved or replaced):
    moved_nets = rip_old_copper(moved + replaced)
    for r in replaced:
        _old = R.FindFootprintByReference(r)
        R.Remove(_old); _KEEP.append(_old)
    for r in moved:
        f = R.FindFootprintByReference(r)
        f.SetOrientation(fg[r].GetOrientation())
        f.SetPosition(fg[r].GetPosition())
    print("moved %d parts, replaced %d: %s | %s" % (len(moved), len(replaced), " ".join(moved), " ".join(replaced)))


def net(name):
    n = R.FindNet(name)
    if n is None:
        n = pcbnew.NETINFO_ITEM(R, name)
        R.Add(n)
    return n


old_nets = {R.GetNetInfo().GetNetItem(i).GetNetname() for i in range(R.GetNetCount())}
changed = []
renet = {}                                          # (ref, pad, x, y) -> (old net, new net)
for ref in sorted(set(fr) & set(fg)):               # pads whose net the generator changed (U300 pins wired to the brain)
    gp = {(p.GetNumber(), p.GetPosition().x - fg[ref].GetPosition().x, p.GetPosition().y - fg[ref].GetPosition().y):
          p.GetNetname() for p in fg[ref].Pads()}
    for p in fr[ref].Pads():
        k = (p.GetNumber(), p.GetPosition().x - fr[ref].GetPosition().x, p.GetPosition().y - fr[ref].GetPosition().y)
        if k in gp and gp[k] != p.GetNetname():
            if a.renet and p.GetNetname():
                renet[(ref, p.GetNumber(), p.GetPosition().x, p.GetPosition().y)] = (p.GetNetname(), gp[k])
                continue
            assert p.GetNetname() == "", ("pad %s.%s changes net %s -> %s: only unconnected pads may get a net"
                                          % (ref, p.GetNumber(), p.GetNetname(), gp[k]))
            p.SetNet(net(gp[k]))
            changed.append("%s.%s=%s" % (ref, p.GetNumber(), gp[k]))

if renet:
    # the connected pieces of every renamed net (pads, tracks, vias; planes not counted) take their pads' new net
    olds = {o for o, _ in renet.values()}
    mixed = []
    for old in sorted(olds):
        items = [t for t in R.GetTracks() if t.GetNetname() == old]
        pads = [(f.GetReference(), p) for f in R.GetFootprints() for p in f.Pads() if p.GetNetname() == old]
        par = list(range(len(items) + len(pads)))

        def root(i):
            while par[i] != i:
                par[i] = par[par[i]]
                i = par[i]
            return i

        def on(t, l):
            return t.Type() == pcbnew.PCB_VIA_T or t.GetLayer() == l

        for i, t in enumerate(items):
            for j in range(i + 1, len(items)):
                u = items[j]
                if (t.Type() == pcbnew.PCB_VIA_T or u.Type() == pcbnew.PCB_VIA_T or t.GetLayer() == u.GetLayer()) and \
                        t.GetEffectiveShape().Collide(u.GetEffectiveShape(), 0):
                    par[root(i)] = root(j)
            for j, (_, p) in enumerate(pads):
                if any(p.IsOnLayer(l) and on(t, l) and t.GetEffectiveShape().Collide(p.GetEffectiveShape(l), 0)
                       for l in (pcbnew.F_Cu, pcbnew.B_Cu)):
                    par[root(i)] = root(len(items) + j)
        groups = {}
        for i in range(len(par)):
            groups.setdefault(root(i), []).append(i)
        for g in groups.values():
            want = set()
            for i in g:
                if i >= len(items):
                    ref, p = pads[i - len(items)]
                    k = (ref, p.GetNumber(), p.GetPosition().x, p.GetPosition().y)
                    want.add(renet[k][1] if k in renet else old)
            if len(want) > 1:
                mixed.append((old, sorted("%s.%s=%s" % (pads[i - len(items)][0], pads[i - len(items)][1].GetNumber(),
                              renet.get((pads[i - len(items)][0], pads[i - len(items)][1].GetNumber(),
                                         pads[i - len(items)][1].GetPosition().x, pads[i - len(items)][1].GetPosition().y),
                                        (0, old))[1]) for i in g if i >= len(items))))
                continue
            new = want.pop() if want else None
            for i in g:
                if i < len(items) and new and new != old:
                    items[i].SetNet(net(new))
        for ref, p in pads:                          # the pads themselves, mixed pieces included
            k = (ref, p.GetNumber(), p.GetPosition().x, p.GetPosition().y)
            if k in renet:
                p.SetNet(net(renet[k][1]))
    with open(a.out + ".mixed", "w") as fh:
        for m in mixed:
            fh.write("%s: %s\n" % (m[0], " ".join(m[1])))
    print("re-netted %d pads, %d mixed pieces" % (len(renet), len(mixed)))

lib = tempfile.mkdtemp(dir=os.path.expanduser("~/.cache/tmp"), suffix=".pretty")
io = pcbnew.PCB_IO_MGR.FindPlugin(pcbnew.PCB_IO_MGR.KICAD_SEXP)
added = []
for ref in sorted(set(fg) - set(fr)):
    g = fg[ref]
    name = "copy_" + ref
    fpid = pcbnew.LIB_ID(str(g.GetFPID().GetLibNickname()), str(g.GetFPID().GetLibItemName()))   # a copy: GetFPID() is live
    g.SetFPID(pcbnew.LIB_ID("tmp", name))
    io.FootprintSave(lib, g)
    g.SetFPID(fpid)
    f = io.FootprintLoad(lib, name)
    f.SetFPID(fpid)
    R.Add(f)
    f.SetPosition(g.GetPosition())
    if f.GetLayer() != g.GetLayer():            # the library copy is stored front side up
        f.Flip(g.GetPosition(), pcbnew.FLIP_DIRECTION_LEFT_RIGHT)
    f.SetOrientation(g.GetOrientation())
    assert f.GetLayer() == g.GetLayer() and f.GetPosition() == g.GetPosition(), ref
    f.SetDNP(g.IsDNP())
    gpads = list(g.Pads())
    for p in f.Pads():                          # match by number and position (1 um)
        q = [q for q in gpads if q.GetNumber() == p.GetNumber() and q.GetAttribute() == p.GetAttribute() and abs(q.GetPosition().x - p.GetPosition().x) < 1000
             and abs(q.GetPosition().y - p.GetPosition().y) < 1000]
        assert len(q) == 1, (ref, p.GetNumber(), len(q))
        if q[0].GetNetname():
            p.SetNet(net(q[0].GetNetname()))
    added.append(ref)
for fn in os.listdir(lib):
    os.remove(os.path.join(lib, fn))
os.rmdir(lib)
# the generator's bottom-silk labels of the new parts (test pad names): every text within 4 mm of an added part
have = {d.GetText() for d in R.GetDrawings() if d.GetClass() == "PCB_TEXT"}
new_fp = [R.FindFootprintByReference(r) for r in added]
for d in G.GetDrawings():
    if d.GetClass() != "PCB_TEXT" or d.GetLayer() != pcbnew.B_SilkS or d.GetText() in have:
        continue
    p = d.GetPosition()
    if any((f.GetPosition() - p).EuclideanNorm() < 4e6 for f in new_fp):
        t = pcbnew.PCB_TEXT(R)
        t.SetText(d.GetText()); t.SetLayer(pcbnew.B_SilkS); t.SetMirrored(True)
        t.SetTextSize(d.GetTextSize()); t.SetTextThickness(d.GetTextThickness()); t.SetTextAngle(d.GetTextAngle())
        t.SetHorizJustify(d.GetHorizJustify()); t.SetVertJustify(d.GetVertJustify()); t.SetPosition(p)
        R.Add(t)
        print("label %s copied" % d.GetText())
pcbnew.ZONE_FILLER(R).Fill(R.Zones())          # the old fill knows nothing of the new pads
R.Save(a.out)
new_nets = sorted({R.GetNetInfo().GetNetItem(i).GetNetname() for i in range(R.GetNetCount())} - old_nets)
open(a.out + ".moved", "w").write(" ".join(moved + replaced) + "\n" + ",".join(sorted(moved_nets)) + "\n")
print("added %d parts: %s" % (len(added), " ".join(added)))
print("pads given a net: %s" % (" ".join(changed) or "none"))
print(",".join(n for n in new_nets if n))
