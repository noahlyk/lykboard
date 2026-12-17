#!/usr/bin/env python3
"""Export the receiver's fab pack into fab/: Gerbers + drills zipped (what a board house takes), assembly drawing, schematic-free
netlist. Runs tools/check.py first and stops if it fails. Nothing is uploaded.

    python3 pcb/receiver/tools/fab.py"""
import os
import shutil
import subprocess
import sys
import tempfile
import zipfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import generate as g  # noqa: E402

FAB = os.path.join(g.ROOT, "fab")
LAYERS = "F.Cu,B.Cu,F.Mask,B.Mask,F.Silkscreen,B.Silkscreen,F.Paste,Edge.Cuts"


def cli(*args):
    subprocess.run(["kicad-cli", *args], check=True, capture_output=True)


subprocess.run([sys.executable, os.path.join(HERE, "check.py")], check=True)
shutil.rmtree(FAB, ignore_errors=True)
os.makedirs(FAB)
with tempfile.TemporaryDirectory() as tmp:
    cli("pcb", "export", "gerbers", "--layers", LAYERS, "--subtract-soldermask", "-o", tmp + "/", g.OUT)
    cli("pcb", "export", "drill", "--format", "excellon", "--excellon-separate-th", "-o", tmp + "/", g.OUT)
    with zipfile.ZipFile(os.path.join(FAB, "receiver-gerbers.zip"), "w", zipfile.ZIP_DEFLATED) as z:
        for name in sorted(os.listdir(tmp)):
            info = zipfile.ZipInfo(name, (1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, open(os.path.join(tmp, name), "rb").read())
cli("pcb", "export", "pdf", "--mode-single", "--layers", "F.Fab,Edge.Cuts", "--scale", "5",
    "--exclude-value", "-o", os.path.join(FAB, "assembly-top.pdf"), g.OUT)

with open(os.path.join(FAB, "netlist.md"), "w") as f:
    f.write("# Receiver nets (from tools/generate.py; there is no schematic)\n\n| net | pads |\n|---|---|\n")
    nets = {}
    for ref, row in g.PARTS.items():
        for num, net in row[6].items():
            nets.setdefault(g.netname(net), []).append(f"{ref}.{num}")
    for ref, net, *_ in g.SWD:
        nets.setdefault(net, []).append(ref)
    for net in sorted(nets):
        f.write(f"| {net} | {', '.join(nets[net])} |\n")
with open(os.path.join(FAB, "order.txt"), "w") as f:
    f.write(f"""Receiver v3 PCB order settings (nothing is ordered; owner's yes first)
2 layers, {g.W} x {g.L:.2f} mm, THICKNESS {g.THICK} mm (the shell is built for it), 1 oz, FR-4, ENIG recommended
(0.5 mm pitch plug pads, 0.3 mm LGA pads), vias 0.5 / 0.3 tented, min track / space 0.2 / 0.15 mm, mask dam >= 0.1 mm.
Gerbers: receiver-gerbers.zip. Assembly drawing: assembly-top.pdf. Nets: netlist.md. Parts: ../parts.csv.

Module U1 = Fanstel BC840M (7.0 x 12.02 body, 64 LGA pads 0.8 mm pitch; hot air + paste). Pad orientation checked against Fanstel's
own Eagle package and the EV-BC840 Gerber (not mirrored). The antenna block hangs 5.5 mm past the board end; no copper in the
strip y >= {g.KEEPOUT_Y:.2f} on either layer. Not done: a physical module on a first board (the datasheet's drawing, STEP and Eagle
package disagree on the block's height, see docs/wireless.md section 7).
Solder order: module U1 (paste + hot air), SOT parts, 0402/0603, plug J1 (flux + drag, check A4/A5 and D+/D- for bridges), button last.

First flash (the module's pre-loaded test firmware must be erased): SWD pads on the underside, left to right seen from the
UNDERSIDE (board flipped over): 3V3, SWDIO, SWCLK, RESET, GND (the keyboard J2 order). Probe (e.g. Pico) + probe-rs; erase all
(APPROTECT on -p modules). RESET (P0.18) only resets the chip after UICR.PSELRESET[0] and [1] are written with 18 at the first
flash; until then use a power cycle.
No 32.768 kHz crystal (use the LFRC). P0.09 / P0.10 (NFC pins) unused, DCCH open (VDD = VDDH = 3.3 V, REG0 off).
VBUS: plug -> C1 + D2 (ESD5Z5.0T1G, cathode on VBUS) -> FB1 (220 ohm bead) -> C5 + LDO + module VBUS (pad B5); net VBUSF is
the filtered side. Mind the polarity of D2: cathode (marked end) to VBUS.
LED P0.05 (pad G7), active high via 1k. Button P0.30 (pad G1) to GND, internal pull-up. USB D+/D- (pads A4 / A5) have 22 ohm in
series; D- crosses D+ once through two vias at the module (skew 0.03 mm, check.py).
""")
# LCSC upload list: only the 5 lines that stay at LCSC (UPS charges 10 USD per customs line past five); the rest is owned or goes to Mouser
LCSC_LINES = {"C840338", "C720477", "C2286", "C25905", "C25092"}
import csv  # noqa: E402
with open(os.path.join(os.path.dirname(FAB), "parts.csv")) as src, open(os.path.join(FAB, "lcsc-receiver.csv"), "w", newline="") as dst:
    w = csv.writer(dst, lineterminator="\n")
    w.writerow(["LCSC Part Number", "Quantity", "Comment"])
    for r in csv.DictReader(src):
        if r["lcsc"] in LCSC_LINES:
            w.writerow([r["lcsc"], r["buy for 5"], r["refs"]])
print("wrote", FAB, sorted(os.listdir(FAB)))
