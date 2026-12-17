#!/usr/bin/env python3
"""Push-push eject for the dongle pocket: numbers (spring, stroke, depth), the free stretches of the back wall at the deeper slot, and the
carrier test print (carrier with its heart cam groove, plus a short slot piece).

    ~/.cache/steno-cad-venv/bin/python cad/src/pushpush.py [--print]

CALCULATED ONLY: nothing here is tested on a print.  Cam friction, spring set and print tolerance are the open points (see docs/wireless.md)."""
import math
import os
import sys

SRC = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, SRC)

# ---- stroke (mm, measured along the slot from the latched position) ----
PROUD = 6.0           # ejected: the tail stands this far out of the wall face (a 13.6 wide, 5 thick tail is gripped with two fingertips at 5 to 6)
PUSH = 3.0            # pushed-in: how much further than latched the cam needs to release (classic heart: 2.5 to 3.5)
STROKE = PROUD + PUSH
CARRIER_L = 14.0      # carrier: 12 mm of heart groove (stroke 9 + 3 for the notch and the lead-in) + 2 mm of nose plate
# ---- spring: generic music-wire compression spring, closed and ground ends ----
D_WIRE, OD, FREE, NA = 0.5, 5.0, 22.0, 18        # wire, outer diameter, free length, active coils
G = 79300.0                                      # N/mm2, music wire
DM = OD - D_WIRE
RATE = G * D_WIRE ** 4 / (8 * DM ** 3 * NA)      # N/mm
SOLID = (NA + 2) * D_WIRE
PRELOAD = 2.0                                    # compression at the ejected position (the spring never relaxes fully)


def spring():
    rows = []
    for name, comp in (("ejected", PRELOAD), ("latched", PRELOAD + PROUD), ("pushed in", PRELOAD + STROKE)):
        L = FREE - comp
        F = RATE * comp
        tau = 8 * F * DM / (math.pi * D_WIRE ** 3) * (4 * DM / D_WIRE - 1) / (4 * DM / D_WIRE - 4) + 0.615 / (DM / D_WIRE) * 0  # Wahl factor below
        c = DM / D_WIRE
        kw = (4 * c - 1) / (4 * c - 4) + 0.615 / c
        tau = 8 * F * DM / (math.pi * D_WIRE ** 3) * kw
        rows.append((name, L, comp, F, tau, L - SOLID))
    return rows


def depth_behind_latched_nose():
    """slot length behind the dongle's nose when it is latched: the push distance, the carrier, the spring at its shortest, one end wall"""
    return PUSH + CARRIER_L + (FREE - (PRELOAD + STROKE))


def report():
    print("push-push eject, calculated")
    print("  stroke %.1f = %.1f proud + %.1f push; carrier %.1f; spring OD %.1f x wire %.2f x free %.0f, %d active coils, rate %.2f N/mm, solid %.1f"
          % (STROKE, PROUD, PUSH, CARRIER_L, OD, D_WIRE, FREE, NA, RATE, SOLID))
    print("  %-10s %7s %9s %7s %9s %12s" % ("state", "length", "compress", "force N", "stress", "to solid"))
    for n, L, comp, F, tau, gap in spring():
        print("  %-10s %7.1f %9.1f %7.2f %7.0f MPa %9.1f mm" % (n, L, comp, F, tau, gap))
    print("  music wire 0.5 mm: tensile about 2000 MPa, so the latched stress is %.0f %% of it (set is a problem above about 45 %%: margin %.1fx)"
          % (100 * spring()[1][4] / 2000, 0.45 * 2000 / spring()[1][4]))
    print("  holding: spring %.1f N at latched vs a 3 g dongle (0.03 N) and a 10 g knock (0.3 N) and the rib friction (0.15 mm crush, about 0.5 N): the cam notch "
          "holds it, the force on the pin is %.1f N" % (spring()[1][3], spring()[1][3]))
    print("  ejecting: at release the spring pushes with %.1f N against rib friction about 0.5 N and cam friction (mu 0.3 on a 30 deg ramp: %.1f N): net %.1f N"
          % (spring()[2][3], spring()[2][3] * 0.3 * math.cos(math.radians(30)), spring()[2][3] - 0.5 - spring()[2][3] * 0.3 * math.cos(math.radians(30))))
    print("  extra slot behind the latched nose: %.1f push + %.1f carrier + %.1f spring at its shortest = %.1f (+1.2 end wall); total pocket depth %.1f from the wall face"
          % (PUSH, CARRIER_L, FREE - PRELOAD - STROKE, depth_behind_latched_nose(), 37.65 + depth_behind_latched_nose() + 1.2))


if __name__ == "__main__":
    report()
