#!/usr/bin/env python3
"""Join stray copper of the plane nets (GND, +3V3A): where DRC reports a track and another track (or a pad) of such a net as
unconnected to each other, add a short track between their nearest ends.

    python3 tools/planefix.py --in board.kicad_pcb --out fixed.kicad_pcb
"""
import argparse, json, os, shutil, subprocess, sys, tempfile

ap = argparse.ArgumentParser()
ap.add_argument("--in", dest="src")
ap.add_argument("--out")
ap.add_argument("--uuids", help="internal: json list of track uuids to put a via on")
ap.add_argument("--board", help="internal: board to edit")
a = ap.parse_args()

if a.board:
    import pcbnew, math
    from pcbnew import FromMM as mm
    pairs = json.load(open(a.uuids))                 # [[item, item], ...] item = {"kind": "Track"|"Pad", "uuid", "x", "y"} (sheet mm)
    b = pcbnew.LoadBoard(a.board)
    tr = {t.m_Uuid.AsString(): t for t in b.GetTracks() if t.Type() == pcbnew.PCB_TRACE_T}
    n = 0

    def pts(it):
        if it["kind"] == "Track":
            t = tr.get(it["uuid"])
            return [t.GetStart(), t.GetEnd()] if t else []
        return [pcbnew.VECTOR2I(mm(it["x"]), mm(it["y"]))]
    for it1, it2 in pairs:
        p1, p2 = pts(it1), pts(it2)
        if not p1 or not p2:
            continue
        best = min(((p, q) for p in p1 for q in p2), key=lambda pq: math.hypot(pq[0].x - pq[1].x, pq[0].y - pq[1].y))
        ref = tr.get(it1["uuid"]) or tr.get(it2["uuid"])
        k = pcbnew.PCB_TRACK(b)
        k.SetStart(best[0]); k.SetEnd(best[1])
        k.SetLayer(ref.GetLayer() if ref else pcbnew.B_Cu)
        k.SetWidth(min(t.GetWidth() for t in (tr.get(it1["uuid"]), tr.get(it2["uuid"])) if t) if ref else mm(0.25))
        k.SetNet(ref.GetNet() if ref else b.FindNet("+3V3A"))
        b.Add(k); n += 1
    b.Save(a.board)
    print(n)
    sys.exit(0)

shutil.copy(a.src, a.out)
pro = os.path.splitext(a.src)[0] + ".kicad_pro"
if os.path.exists(pro):
    shutil.copy(pro, os.path.splitext(a.out)[0] + ".kicad_pro")
dru = os.path.splitext(a.src)[0] + ".kicad_dru"
if os.path.exists(dru):
    shutil.copy(dru, os.path.splitext(a.out)[0] + ".kicad_dru")
added = 0
for rnd in range(3):
    with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as t:
        out = os.path.join(t, "d.json")
        subprocess.run(["kicad-cli", "pcb", "drc", "--severity-all", "--refill-zones", "--format", "json", "-o", out, a.out],
                       check=True, capture_output=True)
        r = json.load(open(out))
        pairs = []
        for u in r["unconnected_items"]:
            its = [{"kind": i["description"].split(" ")[0], "uuid": i["uuid"], "x": i["pos"]["x"], "y": i["pos"]["y"]}
                   for i in u["items"] if i["description"].startswith(("Track [+3V3A]", "Track [GND]", "Pad ")) and
                   ("[+3V3A]" in i["description"] or "[GND]" in i["description"])]
            if len(its) == 2 and any(i["kind"] == "Track" for i in its):
                pairs.append(its)
        if not pairs:
            break
        uf = os.path.join(t, "u.json"); json.dump(pairs, open(uf, "w"))
        subprocess.run([sys.executable, __file__, "--board", a.out, "--uuids", uf], capture_output=True, text=True)
        added += len(pairs)
print("planefix: %d bridge(s) added between stray plane-net tracks" % added)
subprocess.run([sys.executable, os.path.join(os.path.dirname(os.path.abspath(__file__)), "finalize.py"), "--fill", a.out], capture_output=True)
