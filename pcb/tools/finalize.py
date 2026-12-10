#!/usr/bin/env python3
"""Last clean-up of a routed board: remove vias and tracks that connect nothing (DRC via_dangling / track_dangling).

    python3 tools/finalize.py --in routed.kicad_pcb --out final.kicad_pcb

Runs KiCad's DRC, deletes every item it reports as dangling (also locked fan-out vias nobody used and their stubs),
repeats until none is left (at most 6 rounds), refills the zones and saves.  Every board edit runs in its own process
(pcbnew's Python layer returns untyped objects after a Remove in the same process and crashes when filling zones).
"""
import argparse, json, os, shutil, subprocess, sys, tempfile

ap = argparse.ArgumentParser()
ap.add_argument("--in", dest="src")
ap.add_argument("--out")
ap.add_argument("--remove", help="internal: board file to edit in place")
ap.add_argument("--uuids", help="internal: json list of uuids to remove")
ap.add_argument("--fill", help="internal: board file to refill in place")
a = ap.parse_args()

if a.remove:
    import pcbnew
    kill = set(json.load(open(a.uuids)))
    b = pcbnew.LoadBoard(a.remove)
    n = 0
    for t in list(b.GetTracks()):
        if t.m_Uuid.AsString() in kill:
            b.Remove(t); n += 1
    b.Save(a.remove)
    print(n, flush=True)
    sys.exit(0)
if a.fill:
    import pcbnew
    b = pcbnew.LoadBoard(a.fill)
    for z in b.Zones():
        z.SetIslandRemovalMode(pcbnew.ISLAND_REMOVAL_MODE_ALWAYS)
    pcbnew.ZONE_FILLER(b).Fill(b.Zones())
    b.Save(a.fill)
    sys.exit(0)

shutil.copy(a.src, a.out)
pro = os.path.splitext(a.src)[0] + ".kicad_pro"
if os.path.exists(pro):
    shutil.copy(pro, os.path.splitext(a.out)[0] + ".kicad_pro")
dru = os.path.splitext(a.src)[0] + ".kicad_dru"             # custom DRC rules (the MCU exception of pcb/fab_spec.json) travel with the board
if os.path.exists(dru):
    shutil.copy(dru, os.path.splitext(a.out)[0] + ".kicad_dru")
total = 0
for rnd in range(6):
    with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as t:
        out = os.path.join(t, "drc.json")
        subprocess.run(["kicad-cli", "pcb", "drc", "--severity-all", "--refill-zones", "--format", "json", "-o", out, a.out],
                       check=True, capture_output=True)
        r = json.load(open(out))
        kill = {i["uuid"] for v in r["violations"] if v["type"] in ("via_dangling", "track_dangling") for i in v["items"]}
        # a zero-length track carries nothing and confuses KiCad's crossing check: remove it, whatever the rule that reports it
        kill |= {i["uuid"] for v in r["violations"] if v["type"] == "tracks_crossing" for i in v["items"]
                 if "length 0.0000 mm" in i["description"]}
        kill = sorted(kill)
        if not kill:
            break
        uf = os.path.join(t, "uuids.json")
        json.dump(kill, open(uf, "w"))
        res = subprocess.run([sys.executable, __file__, "--remove", a.out, "--uuids", uf], capture_output=True, text=True)
        if res.returncode:
            sys.exit("finalize: removing dangling items failed (rc %d): %s" % (res.returncode, res.stderr[-1500:]))
        n = len(kill)                 # (the child's own count can be lost in SWIG's leak warnings on a large removal)
        total += n
        print("round %d: removed %d dangling items" % (rnd + 1, n), flush=True)
subprocess.run([sys.executable, __file__, "--fill", a.out], check=False, capture_output=True)
print("finalize: %d items removed in total -> %s" % (total, a.out))
