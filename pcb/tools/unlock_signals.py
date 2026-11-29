#!/usr/bin/env python3
"""Unlock the signal copper that the early passes locked, so the Rust router's rip-up can move it.

    python3 tools/unlock_signals.py IN.kicad_pcb OUT.kicad_pcb

Everything stays locked that must not move: the USB pair (scripted, length-matched), GND / +3V3A (plane fan-out vias: the
router never routes plane nets, ripping one would leave a pad open) and the pre-route of nothing else.  Run before the last
completion passes of route_all.sh."""
import sys
import pcbnew

KEEP = {"GND", "+3V3A", "USB_DP", "USB_DM", "VBUS_RAW", "VBUS"}
b = pcbnew.LoadBoard(sys.argv[1])
n = 0
for t in b.GetTracks():
    if t.IsLocked() and t.GetNetname() not in KEEP:
        t.SetLocked(False); n += 1
pcbnew.SaveBoard(sys.argv[2], b)
print("unlocked %d tracks / vias" % n)
