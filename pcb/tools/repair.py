#!/usr/bin/env python3
"""Repair loop for a routed board: remove the (unlocked) copper DRC flags and let the Rust router redo it.

    python3 tools/repair.py --in routed.kicad_pcb --out repaired.kicad_pcb [--rounds 3]

Each round: KiCad DRC -> uuids of unlocked tracks / vias in clearance, hole_clearance and shorting violations -> delete
them -> pcb/router/route.sh (re-routes the opened nets, finalize clean-up) -> DRC.  Stops when DRC has no violations
(except the known library / courtyard / silk notes) and no open connection, or after --rounds.
"""
import argparse, json, os, shutil, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
ap = argparse.ArgumentParser()
ap.add_argument("--in", dest="src", required=True)
ap.add_argument("--out", required=True)
ap.add_argument("--rounds", type=int, default=3)
a = ap.parse_args()
IGNORE = {"lib_footprint_issues", "lib_footprint_mismatch", "pth_inside_courtyard", "silk_edge_clearance", "silk_over_copper",
          "solder_mask_bridge"}
BAD = {"clearance", "hole_clearance", "shorting_items", "copper_edge_clearance"}
env = dict(os.environ, ROUTER_BIN=os.path.join(ROOT, "router", "target", "release", "steno-router"))


def drc(path):
    with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as t:
        out = os.path.join(t, "d.json")
        subprocess.run(["kicad-cli", "pcb", "drc", "--severity-all", "--refill-zones", "--format", "json", "-o", out, path],
                       check=True, capture_output=True)
        return json.load(open(out))


def copy(src, dst):
    shutil.copy(src, dst)
    pro = os.path.splitext(src)[0] + ".kicad_pro"
    if os.path.exists(pro):
        shutil.copy(pro, os.path.splitext(dst)[0] + ".kicad_pro")
    dru = os.path.splitext(src)[0] + ".kicad_dru"
    if os.path.exists(dru):
        shutil.copy(dru, os.path.splitext(dst)[0] + ".kicad_dru")


copy(a.src, a.out)
for rnd in range(1, a.rounds + 1):
    r = drc(a.out)
    bad = [v for v in r["violations"] if v["type"] in BAD]
    openc = len(r["unconnected_items"])
    print("round %d: %d clearance-type violations, %d open connections" % (rnd, len(bad), openc), flush=True)
    if not bad and not openc:
        break
    kill = sorted({i["uuid"] for v in bad for i in v["items"] if i["description"].startswith(("Track", "Via"))})
    if kill:
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as t:
            uf = os.path.join(t, "u.json")
            json.dump(kill, open(uf, "w"))
            subprocess.run([sys.executable, os.path.join(HERE, "finalize.py"), "--remove", a.out, "--uuids", uf],
                           capture_output=True)
    tmp = a.out + ".tmp.kicad_pcb"
    copy(a.out, tmp)
    res = subprocess.run([os.path.join(ROOT, "router", "route.sh"), tmp, a.out], env=env, capture_output=True, text=True)
    copy(tmp, a.out) if res.returncode else None
    os.remove(tmp)
    pro = os.path.splitext(tmp)[0] + ".kicad_pro"
    if os.path.exists(pro):
        os.remove(pro)
    if os.path.exists(os.path.splitext(tmp)[0] + ".kicad_dru"):
        os.remove(os.path.splitext(tmp)[0] + ".kicad_dru")
    print(res.stdout.strip().splitlines()[-1][:200] if res.stdout.strip() else res.stderr[-200:], flush=True)
r = drc(a.out)
print("repair done: %d clearance-type violations, %d open connections" %
      (len([v for v in r["violations"] if v["type"] in BAD]), len(r["unconnected_items"])))
