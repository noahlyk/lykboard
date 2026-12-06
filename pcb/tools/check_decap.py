#!/usr/bin/env python3
"""Rev B brain: each decoupling / crystal load cap close to its pin, with a GND via at its GND pad.

    python3 tools/check_decap.py [--pcb kicad/steno.kicad_pcb] [--list]

What is measured (table: placement.json brain.decap, the same table generate.py places from and tools/brain_decap.py wires):
 * distance = centre of the cap's pad 1 (supply or clock net) to the centre of its pin's pad ("pin"), and to every other pin
   it serves ("to"), straight line; fails above the entry's "max";
 * a GND via whose centre is within 1.0 mm of the centre of the cap's pad 2 (GND);
 * every capacitor on +3V3B, BRAIN_VSPI, BRAIN_XN or BRAIN_XP is in the table, except C421 (U402's output cap, at the LDO).

Why these limits (pad centre to pad centre):
 * The floor: an 0402's courtyard must stay outside the QFN's (pads + 0.25 mm), so the nearest legal cap pad is about
   1.3 mm from a QFN pin pad centre; the first cap at each pin lands at 1.3-1.6 mm.
 * 2.0 mm for each 0.1 uF, the flash VCC cap (owner: within about 2 mm of U401 pin 8) and the 22 pF load caps: the first cap
   at a pin, 0.4-0.7 mm of slack for re-placement.  A 0.2 mm track over In1 (0.21 mm prepreg, about 50 ohm, eps_eff about 3.3)
   is about 0.3 nH/mm (L = Z0 sqrt(eps_eff) / c, estimate), so 2 mm adds about 0.6 nH, the same as the 0402's own ESL
   (about 0.4-0.5 nH, typical); the old placement (5.6-13 mm) added 4 to 8 times that.  Espressif's HW guide asks for
   "close to the pins" without a number.
 * 3.0 mm for the bulk 1 uF and 10 uF: second cap in the stack behind the 0.1 uF (one 0402 courtyard, about 1.05 mm, further
   out); they work at lower frequency, where a few nH do not matter.
Exit 1 on any failure; the last line is the summary.
"""
import argparse
import json
import math
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbq  # noqa: E402,F401  (sets up pcbnew quietly)
from pcbq import pcbnew  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
VIA_REACH = 1.0
NETS = ("+3V3B", "BRAIN_VSPI", "BRAIN_XN", "BRAIN_XP")
NOT_DECAP = {"C421"}

ap = argparse.ArgumentParser()
ap.add_argument("--pcb", default=os.path.join(HERE, "..", "kicad", "steno.kicad_pcb"))
ap.add_argument("--list", action="store_true")
a = ap.parse_args()
b = pcbnew.LoadBoard(a.pcb)
table = json.load(open(os.path.join(HERE, "placement.json")))["brain"]["decap"]


def pad(ref, num):
    f = b.FindFootprintByReference(ref)
    assert f is not None, ref
    q = [p for p in f.Pads() if p.GetNumber() == num and p.GetAttribute() == pcbnew.PAD_ATTRIB_SMD]
    assert len(q) == 1, (ref, num)
    return q[0]


def d(p, q):
    return math.hypot(p.GetPosition().x - q.GetPosition().x, p.GetPosition().y - q.GetPosition().y) / 1e6


gnd_vias = [v for v in b.GetTracks() if v.Type() == pcbnew.PCB_VIA_T and v.GetNetname() == "GND"]
fails, worst = [], {}
for e in table:
    s, g = pad(e["ref"], "1"), pad(e["ref"], "2")
    pins = [e["pin"]] + [t for t in e["to"] if ":" in t and t != e["pin"]]
    for t in pins:
        p = pad(*t.split(":"))
        if p.GetNetname() != s.GetNetname():
            fails.append("%s pad 1 is %s, %s is %s" % (e["ref"], s.GetNetname(), t, p.GetNetname()))
        dist = d(s, p)
        worst[e["ref"]] = max(worst.get(e["ref"], 0), dist)
        line = "%-5s %-5s %-11s -> %-8s %.2f mm (max %.1f)" % (e["ref"], e["value"], s.GetNetname(), t, dist, e["max"])
        if a.list:
            print(line)
        if dist > e["max"] + 1e-6:
            fails.append(line)
    gv = min((math.hypot(v.GetPosition().x - g.GetPosition().x, v.GetPosition().y - g.GetPosition().y) / 1e6 for v in gnd_vias),
             default=99)
    if a.list:
        print("%-5s GND via %.2f mm from pad 2" % (e["ref"], gv))
    if gv > VIA_REACH:
        fails.append("%s: nearest GND via %.2f mm from its GND pad (max %.1f)" % (e["ref"], gv, VIA_REACH))
known = {e["ref"] for e in table}
for f in b.GetFootprints():
    r = f.GetReference()
    if r.startswith("C") and r not in known and r not in NOT_DECAP and any(p.GetNetname() in NETS for p in f.Pads()):
        fails.append("%s on %s is not in placement.json brain.decap (unchecked)" %
                     (r, ",".join(sorted({p.GetNetname() for p in f.Pads()} & set(NETS)))))
for x in fails:
    print("FAIL", x)
w = max(worst, key=worst.get)
if fails:
    print("%d brain decoupling problems (farthest %s %.2f mm from its pin)" % (len(fails), w, worst[w]))
else:
    print("%d brain caps within limits (farthest %s %.2f mm from its pin), GND via at each" % (len(table), w, worst[w]))
sys.exit(1 if fails else 0)
