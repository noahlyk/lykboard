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
# the MCU's pin fan-out (stub from a U300 pad and the via at its end) stays locked: ripped up, the router cannot get back into
# a 0.5 mm pin
pads = list(b.FindFootprintByReference("U300").Pads())
keep, ends = set(), set()
for t in b.GetTracks():
    if t.IsLocked() and t.Type() == pcbnew.PCB_TRACE_T:
        for q, other in ((t.GetStart(), t.GetEnd()), (t.GetEnd(), t.GetStart())):
            if any(p.GetNetCode() == t.GetNetCode() and p.HitTest(q) for p in pads):
                keep.add(t.m_Uuid.AsString())
                ends.add((t.GetNetCode(), other.x, other.y))
for t in b.GetTracks():
    p = t.GetPosition()
    if t.IsLocked() and t.Type() == pcbnew.PCB_VIA_T and (t.GetNetCode(), p.x, p.y) in ends:
        keep.add(t.m_Uuid.AsString())

n = 0
for t in b.GetTracks():
    if mode == "lock" and t.GetNetname() in nets and not t.IsLocked():
        t.SetLocked(True)
        n += 1
    elif mode == "unlock" and t.IsLocked() and not t.GetNetname().startswith(KEEP) and t.m_Uuid.AsString() not in keep:
        t.SetLocked(False)
        n += 1
b.Save(dst)
print(mode, n)
