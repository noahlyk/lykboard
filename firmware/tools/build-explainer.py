#!/usr/bin/env python3
"""Builds docs/steno-depth-explainer.html from tools/explainer/{template.html,engine.js}, the golden traces and the
simulator report (firmware/docs/depth-strokes-sim.txt). Run from anywhere: python3 firmware/tools/build-explainer.py
Then check it: node firmware/tools/check-explainer.js"""
import html
import json
import pathlib
import re

root = pathlib.Path(__file__).resolve().parents[2]
fw = root / "firmware"
template = (fw / "tools/explainer/template.html").read_text()
engine = (fw / "tools/explainer/engine.js").read_text()
golden = json.loads((fw / "hands/tests/golden/depthstroke.json").read_text())
report = (fw / "docs/depth-strokes-sim.txt").read_text()

# The page needs the traces and the key names, not the Rust edges
data = {
    "step_us": golden["step_us"],
    "key_ids": golden["key_ids"],
    "scenarios": [{k: v for k, v in s.items() if k != "edges"} for s in golden["scenarios"]],
}

sections = re.split(r"(?m)^(?=== )", report)
tables = ""
for sec in sections:
    if not sec.strip():
        continue
    title, _, body = sec.partition("\n")
    tables += f"<details><summary>{html.escape(title.lstrip('= '))}</summary><pre>{html.escape(body.rstrip())}</pre></details>\n"

page = template.replace("/*DATA*/", json.dumps(data, separators=(",", ":")))
page = page.replace("/*ENGINE*/", engine)
page = page.replace("<!--SIMTABLES-->", tables)
out = root / "docs/steno-depth-explainer.html"
out.write_text(page)
print(f"{out} ({len(page) // 1024} KB)")
