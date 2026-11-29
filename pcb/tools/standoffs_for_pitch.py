#!/usr/bin/env python3
"""Rewrite the literal STANDOFFS list in tools/generate.py for the pitch in layout.json.

    python3 tools/standoffs_for_pitch.py        # then regenerate and run tools/check_standoffs.py

STANDOFFS stays a literal (plate.py and check_standoffs.py read it with `ast`), so this script computes it from the
key columns / rows and the thumb keys with the same rules the 18 mm set was made by:
  - back strip: H1 between mux 2's 100 nF and the column-4 +3V3A trunk, H2 10 mm east of mux 8 (generate.py MUX_X),
    at y -3.6 (between the F.Cu COM lines and the +3V3A rail, route.py)
  - webs between key rows: 2 mm left of a column centre (clear of the sense lanes left of the column and the +3V3A
    trunk right of it) on a row boundary k * PITCH
  - beside the outer thumbs (in the rim next to T1 / T4): fixed offsets from T1 / T4, scaled with the pitch
Coverage limits (nearest neighbour <= 50 mm, every key <= 36 mm from a hole) are checked by check_standoffs.py.
"""
import json, os, re

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
L = json.load(open(os.path.join(ROOT, "layout.json")))
P = L["pitch"]
cols = sorted({k["x"] for k in L["keys"] if not k["rot"]})
c = lambda i: cols[i - 1]
t = {k["id"]: k for k in L["keys"] if k["rot"]}
s = P / 18.0
r = lambda v: round(v, 3)
strip = [(r(((c(3) + 2.0) + 5.8 + c(4) + 3.0) / 2), -3.6), (r(c(11) + 19.0), -3.6)]
grid = [(c(2) - 2, P), (c(7) - 2, P), (c(8) - 2, 3 * P), (c(10) - 2, P),
        (c(3) - 2, 3 * P), (c(5) - 2, 2 * P), (c(10) - 4, 3 * P), (c(13) - 2, 3 * P),
        (c(2) - 2, 4 * P), (c(6) - 5.5, 5 * P + 1), (c(7) - 2, 5 * P), (c(12) - 2, 5 * P)]
# beside the outer thumbs, in the rim at T1's lower west corner and east of T4 (phase 4g: the pockets beside the
# thumb pairs are cut out of the outline, the holes that sat there moved here; found with check_standoffs.py --suggest
# and the routed copper; T1's hole is >= 3.2 mm from any part so the case boss needs no neck)
pockets = [(t["T1"]["x"] - 10.97447 * s, t["T1"]["y"] + 5.42612 * s), (t["T4"]["x"] + 10.52659 * s, t["T4"]["y"] + 1.69362 * s)]
grid = [(r(x), r(y)) for x, y in grid]
pockets = [(r(x), r(y)) for x, y in pockets]
txt = ("STANDOFFS = [%s, %s,   # back strip: mux 2 cap .. column-4 trunk; mux 8 + 10 (between the F.Cu COM lines\n"
       "                                                     # and the +3V3A rail, route.py)\n" % tuple(map(repr, strip)))
for i in range(0, 12, 4):
    txt += "             %s,\n" % ", ".join(map(repr, grid[i:i + 4]))
txt += "             %s, %s]   # beside the outer thumbs T1 / T4\n" % tuple(map(repr, pockets))
p = os.path.join(HERE, "generate.py")
src = open(p).read()
src, n = re.subn(r"STANDOFFS = \[.*?\]\s*#[^\n]*\n(?=\n)", txt, src, count=1, flags=re.S)
assert n == 1, "STANDOFFS block not found"
open(p, "w").write(src)
print("pitch %g: %d standoffs written" % (P, len(strip + grid + pockets)))
