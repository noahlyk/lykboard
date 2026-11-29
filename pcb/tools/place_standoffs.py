#!/usr/bin/env python3
"""Choose the M2 standoff holes for the generated board and rewrite the STANDOFFS literal in generate.py.

    python3 tools/place_standoffs.py [--pcb kicad/steno.kicad_pcb] [--max 16] [--reach 28] [--write]

Candidates come from `check_standoffs.py --suggest` (on the webs between key openings, clear of every part, peg and
the edge).  Greedy cover: repeatedly take the key centre farthest from any chosen hole and add the candidate nearest
to it, until every key centre is within --reach of a hole; then holes are added where the nearest-neighbour spacing is
above 45 mm.  Exits 1 if the limits of check_standoffs.py (36 mm reach, 50 mm spacing) cannot be met.
"""
import argparse, json, math, os, re, subprocess, sys
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
ap = argparse.ArgumentParser()
ap.add_argument("--pcb", default=os.path.join(ROOT, "kicad", "steno.kicad_pcb"))
ap.add_argument("--max", type=int, default=16)
ap.add_argument("--reach", type=float, default=28.0)
ap.add_argument("--write", action="store_true")
a = ap.parse_args()
env = dict(os.environ, STENO_PCB=a.pcb)
subprocess.run([sys.executable, os.path.join(HERE, "check_standoffs.py"), "--suggest"], env=env, check=True)
cands = json.load(open(os.path.expanduser("~/.cache/steno-scratch/standoff-cands.json")))
KEYS = json.load(open(os.path.join(ROOT, "layout.json")))["keys"]
chosen = []


def far_key():
    return max(KEYS, key=lambda k: min([math.dist((k["x"], k["y"]), h) for h in chosen] + [1e9]))


while len(chosen) < a.max:
    k = far_key()
    d = min([math.dist((k["x"], k["y"]), h) for h in chosen] + [1e9])
    if d <= a.reach:
        break
    near = min(cands, key=lambda c: math.dist(c, (k["x"], k["y"])) + 0.0)
    chosen.append(tuple(near))
# spacing: add where the nearest neighbour is too far
changed = True
while changed and len(chosen) < a.max + 4:
    changed = False
    for h in list(chosen):
        nn = min([math.dist(h, g) for g in chosen if g is not h] + [1e9])
        if nn > 45.0:
            far = min((g for g in chosen if g is not h), key=lambda g: math.dist(h, g))
            mid = ((h[0] + far[0]) / 2, (h[1] + far[1]) / 2)
            chosen.append(tuple(min(cands, key=lambda c: math.dist(c, mid))))
            changed = True
            break
reach = max(min(math.dist((k["x"], k["y"]), h) for h in chosen) for k in KEYS)
nn = [min(math.dist(h, g) for g in chosen if g is not h) for h in chosen]
print("%d holes, reach %.1f mm, nearest-neighbour max %.1f mm" % (len(chosen), reach, max(nn)))
chosen = sorted(set((round(x, 3), round(y, 3)) for x, y in chosen), key=lambda c: (round(c[1] / 10), c[0]))
text = "STANDOFFS = [" + ",\n             ".join(", ".join("(%.3f, %.3f)" % c for c in chosen[i:i + 4]) for i in range(0, len(chosen), 4)) + "]   # beside the outer thumbs T1 / T4: placed by tools/place_standoffs.py\n"
if a.write:
    p = os.path.join(HERE, "generate.py")
    s = open(p).read()
    s2 = re.sub(r"STANDOFFS = \[.*?\]\s*# beside the outer thumbs[^\n]*\n", lambda m: text, s, count=1, flags=re.S)
    assert s2 != s
    open(p, "w").write(s2)
    print("generate.py STANDOFFS rewritten")
else:
    print(text)
sys.exit(1 if reach > 36 or max(nn) > 50 else 0)
