#!/usr/bin/env python3
"""Lock or unlock routed copper between router stages (tools/route_all.sh).

    python3 tools/lock_nets.py lock IN OUT NET,NET,...    lock every track and via of these nets
    python3 tools/lock_nets.py unlock IN OUT              unlock everything the negotiated pass may move: all but the USB pair,
                                                          the plane fan-out (GND, +3V3A), the LED 5 V rails and the two crystals
"""
import sys

import pcbnew

KEEP = ("USB_D", "GND", "+3V3A", "LED_5V", "HSE", "BRAIN_X", "VCAP", "VDD12", "USB_REXT")
mode, src, dst = sys.argv[1:4]
b = pcbnew.LoadBoard(src)
nets = set(sys.argv[4].split(",")) if mode == "lock" else set()
n = 0
for t in b.GetTracks():
    if mode == "lock" and t.GetNetname() in nets and not t.IsLocked():
        t.SetLocked(True)
        n += 1
    elif mode == "unlock" and t.IsLocked() and not t.GetNetname().startswith(KEEP):
        t.SetLocked(False)
        n += 1
b.Save(dst)
print(mode, n)
