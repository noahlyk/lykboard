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
    f.write(f"""Receiver PCB order settings (nothing is ordered; owner's yes first)
2 layers, {g.W} x {g.L} mm, THICKNESS {g.THICK} mm (the shell is built for it), 1 oz, FR-4, ENIG recommended
(0.5 mm pitch plug pads, castellated module), vias 0.5 / 0.3 tented, min track / space 0.2 / 0.15 mm.
Solder order: module U1 (iron, castellations), SOT parts, 0603s, plug J1 (flux + drag, check A4/A5 and D+/D- for
bridges), button last. Parts and prices: ../parts.csv. LCSC upload: lcsc-receiver.csv (the E73 module is bought at Ebyte).

First flash (module ships blank): SWD pads on the underside, left to right seen from the top: 3V3, SWDIO, SWCLK,
RESET, GND. Probe (e.g. Pico) + probe-rs; erase all if APPROTECT is on. The RST pad (P0.18) only resets the chip after
UICR.PSELRESET[0] and [1] are written with 18 at the first flash; until then use a power cycle or the probe's own reset.
No 32.768 kHz crystal (always-on ESB on USB power needs none): use the LFRC. P0.09 / P0.10 (NFC pins) are unused.
VBUS: plug -> C1 + D2 (ESD5Z5.0T1G, cathode on VBUS) -> FB1 (220 ohm bead) -> C5 + LDO + module VBUS; net VBUSF is
the filtered side. Mind the polarity of D2: cathode (marked end) to VBUS (the pad toward the button).
VDD = VDDH = 3.3 V (REG0 unused). LED P0.05 (module pin 15), active high. Button P0.30 (pin 10) to GND,
internal pull-up. USB D+/D- have 22 ohm in series on this board.
""")
# LCSC upload list: every part with an LCSC number in ../parts.csv (the E73 module is bought at Ebyte, not LCSC)
import csv  # noqa: E402
with open(os.path.join(os.path.dirname(FAB), "parts.csv")) as src, open(os.path.join(FAB, "lcsc-receiver.csv"), "w", newline="") as dst:
    w = csv.writer(dst, lineterminator="\n")
    w.writerow(["LCSC Part Number", "Quantity", "Comment"])
    for r in csv.DictReader(src):
        if r["lcsc"]:
            w.writerow([r["lcsc"], r["buy for 5"], r["refs"]])
print("wrote", FAB, sorted(os.listdir(FAB)))
