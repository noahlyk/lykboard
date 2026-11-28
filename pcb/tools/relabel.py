#!/usr/bin/env python3
"""Refresh the board label `steno-board rev <BOARD_REV> g<hash>` on the routed kicad/steno.kicad_pcb in place,
without regenerating or re-routing (Freerouting is not deterministic).  The hash is HEAD, `.dirty` if tools/ has
uncommitted changes, exactly as generate.py writes it.  Use: commit tools/ and the board, run this, run
tools/check_all.sh, commit the board again.
Usage: python3 tools/relabel.py [--pcb kicad/steno.kicad_pcb]
"""
import argparse
import ast
import os
import subprocess

import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
ap = argparse.ArgumentParser()
ap.add_argument("--pcb", default=os.path.join(ROOT, "kicad", "steno.kicad_pcb"))
a = ap.parse_args()

rev = next(n.value.value for n in ast.parse(open(os.path.join(HERE, "generate.py")).read()).body
           if isinstance(n, ast.Assign) and getattr(n.targets[0], "id", "") == "BOARD_REV")
h = subprocess.run(["git", "-C", ROOT, "rev-parse", "--short=7", "HEAD"], capture_output=True, text=True,
                   check=True).stdout.strip()
dirty = subprocess.run(["git", "-C", ROOT, "status", "--porcelain", "--untracked-files=no", "--", "tools"],
                       capture_output=True, text=True).stdout.strip()
text = "steno-board rev %s g%s%s" % (rev, h, ".dirty" if dirty else "")
b = pcbnew.LoadBoard(a.pcb)
labels = [d for d in b.GetDrawings() if d.Type() == pcbnew.PCB_TEXT_T and d.GetText().startswith("steno-board rev")]
assert len(labels) == 1, "expected one board label, found %d" % len(labels)
old = labels[0].GetText()
labels[0].SetText(text)
b.Save(a.pcb)
print("label: %r -> %r" % (old, text))
if dirty:
    print("WARNING: tools/ has uncommitted changes, the label says .dirty: commit first, then run this again")
