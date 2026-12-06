#!/usr/bin/env python3
"""Apply a placement delta to the routed board: copy the parts a freshly generated board has and the routed board lacks,
and give existing pads the nets the generator now assigns (rev B: the ESP32-S3 brain block and the F723 pins wired to it).

    python3 tools/add_parts.py --routed kicad/steno.kicad_pcb --gen GEN/steno.kicad_pcb --out OUT.kicad_pcb

Why: Freerouting is not deterministic and the committed board carries post-route work (trespass hops, width pass, J1
move), so a change that only adds parts in free board area is applied to the routed board instead of re-routing it
(pcb/README.md 3).  Every rev A part must sit where the generator puts it (J1 is the one documented exception: moved 0.75 mm
on the board in 07b4c24, not in generate.py); a part that moved is an error.  The new nets are then routed with the Rust
router (router/route.sh --nets ...).  Prints the new nets, comma separated, on its last line.
"""
import argparse
import os
import sys
import tempfile

import pcbnew

ap = argparse.ArgumentParser()
ap.add_argument("--routed", required=True)
ap.add_argument("--gen", required=True)
ap.add_argument("--out", required=True)
ap.add_argument("--moved-ok", default="J1", help="refs allowed to differ in position (comma separated)")
a = ap.parse_args()

R = pcbnew.LoadBoard(a.routed)
G = pcbnew.LoadBoard(a.gen)
fr = {f.GetReference(): f for f in R.GetFootprints()}
fg = {f.GetReference(): f for f in G.GetFootprints()}
gone = sorted(set(fr) - set(fg))
assert not gone, "parts on the routed board that the generator no longer makes: %s" % gone
ok_moved = set(a.moved_ok.split(","))
for ref in sorted(set(fr) & set(fg)):
    p, q = fr[ref].GetPosition(), fg[ref].GetPosition()
    if ref not in ok_moved and (abs(p.x - q.x) > 1000 or abs(p.y - q.y) > 1000 or
                                abs(fr[ref].GetOrientationDegrees() - fg[ref].GetOrientationDegrees()) % 360 > 0.01):
        sys.exit("part %s moved between the routed and the generated board: not a pure addition" % ref)


def net(name):
    n = R.FindNet(name)
    if n is None:
        n = pcbnew.NETINFO_ITEM(R, name)
        R.Add(n)
    return n


old_nets = {R.GetNetInfo().GetNetItem(i).GetNetname() for i in range(R.GetNetCount())}
changed = []
for ref in sorted(set(fr) & set(fg)):               # pads whose net the generator changed (U300 pins wired to the brain)
    gp = {(p.GetNumber(), p.GetPosition().x - fg[ref].GetPosition().x, p.GetPosition().y - fg[ref].GetPosition().y):
          p.GetNetname() for p in fg[ref].Pads()}
    for p in fr[ref].Pads():
        k = (p.GetNumber(), p.GetPosition().x - fr[ref].GetPosition().x, p.GetPosition().y - fr[ref].GetPosition().y)
        if k in gp and gp[k] != p.GetNetname():
            assert p.GetNetname() == "", ("pad %s.%s changes net %s -> %s: only unconnected pads may get a net"
                                          % (ref, p.GetNumber(), p.GetNetname(), gp[k]))
            p.SetNet(net(gp[k]))
            changed.append("%s.%s=%s" % (ref, p.GetNumber(), gp[k]))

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
print("added %d parts: %s" % (len(added), " ".join(added)))
print("pads given a net: %s" % (" ".join(changed) or "none"))
print(",".join(n for n in new_nets if n))
