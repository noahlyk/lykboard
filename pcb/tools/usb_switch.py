#!/usr/bin/env python3
"""Put the USB switch U304 (onsemi FSUSB42MUX, MSOP-10) into the HS pair of a routed board: first flash over the USB-C.

    python3 tools/usb_switch.py [--pcb kicad/steno.kicad_pcb]      then router/route.sh --nets USB_FS_DP,USB_FS_DM,BOOT0,+3V3

The STM32F723's ROM USB loader only listens on PA11 / PA12 (full speed); the connector is wired to the HS PHY on PB14 /
PB15.  U304 sits inline in the pair behind the ESD part: SEL = BOOT0 low (R331, normal use) -> HS pins; PP1 bridged
(BOOT0 high) -> PA11 / PA12 (and their test pads TP13 / TP14).  What this script does: cuts the F.Cu pair north and south
of the part, renames the connector side to USB_DP_J / USB_DM_J, places U304 and its 100 nF (C331), draws the pair through
it on B.Cu over a new In2 GND island, gives the other pins short stubs and vias.  The long runs (FS pair, SEL, +3V3) are
left to the router.  generate.py holds the same parts and nets (schematic, BOM); route_all.sh does not know the switch.
Datasheet FSUSB42/D rev 3: the two channels are alike, so D+ / D- are crossed over to channel "-" / "+" to avoid vias.
"""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbq  # noqa: E402
from pcbq import pcbnew, M  # noqa: E402
from audit_fix import _ends, _path, _pt, _via  # noqa: E402

X, Y = 179.7, 58.0                       # U304 centre (sheet mm): on the vertical F.Cu run of the pair, clear of H2 and the keys
CAP = (176.4, 55.9)                      # C331, 100 nF at VCC
# pad -> net.  Pins 1-5 face north (1 west), 6-10 face south (10 west).
NETS = {"1": "+3V3", "2": "BOOT0", "3": "USB_DM_J", "4": "USB_DP_J", "5": "GND", "6": "USB_DP", "7": "USB_DM",
        "8": "USB_FS_DP", "9": "USB_FS_DM", "10": "GND"}
CUT_N, CUT_S = 52.0, 63.5                # the F.Cu pair is removed between these and redrawn
ISLAND = (177.9, 52.4, 182.1, 64.4)      # In2 GND under the B.Cu part of the pair (In2 is the +3V3A plane)
W = 0.27


def net(b, name):
    n = b.FindNet(name)
    if n is None:
        n = pcbnew.NETINFO_ITEM(b, name)
        b.Add(n)
    return n


def footprint(b, lib, name, ref, value, x, y, nets, rot_pad1):
    """library footprint on the bottom at (x, y), turned so that pad "1" ends up at rot_pad1 (dx, dy) from the centre"""
    f = pcbnew.FootprintLoad("/usr/share/kicad/footprints/%s.pretty" % lib, name)
    b.Add(f)
    f.SetFPID(pcbnew.LIB_ID(lib, name))
    f.SetPosition(_pt(x, y))
    f.Flip(_pt(x, y), pcbnew.FLIP_DIRECTION_LEFT_RIGHT)
    for rot in (0, 90, 180, 270):
        f.SetOrientationDegrees(rot)
        p = f.FindPadByNumber("1").GetPosition()
        if abs(p.x / M - x - rot_pad1[0]) < 0.01 and abs(p.y / M - y - rot_pad1[1]) < 0.01:
            break
    else:
        raise SystemExit("%s: no orientation puts pad 1 at %s" % (ref, rot_pad1))
    f.SetReference(ref)
    f.SetValue(value)
    f.Reference().SetVisible(False)
    f.Value().SetVisible(False)
    for p in f.Pads():
        if p.GetNumber() in nets:
            p.SetNet(net(b, nets[p.GetNumber()]))
    return f


def apply(b):
    if b.FindFootprintByReference("U304") is not None:
        return "U304: already there"
    for n in ("USB_DP_J", "USB_DM_J"):
        net(b, n)
    gone = []
    # connector side: everything of the pair north of the cut gets the _J names; the run crossing the cut is split
    pads = [p for r in ("J1", "U303") for p in b.FindFootprintByReference(r).Pads()]
    for old, new in (("USB_DP", "USB_DP_J"), ("USB_DM", "USB_DM_J")):
        cross = [t for t in b.GetTracks() if t.GetNetname() == old and t.GetClass() == "PCB_TRACK" and t.GetLayerName() == "F.Cu"
                 and min(p[1] for p in _ends(t)) < CUT_N and max(p[1] for p in _ends(t)) > CUT_S]
        assert len(cross) == 1, (old, [_ends(t) for t in cross])
        for t in b.GetTracks():
            if t.GetNetname() == old and max(p[1] for p in _ends(t)) < CUT_N:
                t.SetNet(b.FindNet(new))
        for p in pads:
            if p.GetNetname() == old:
                p.SetNet(b.FindNet(new))
        t = cross[0]
        north, south = sorted(_ends(t), key=lambda p: p[1])
        x = north[0]
        assert abs(south[0] - x) < 0.001
        gone.append(t)
        via_x, jog = (180.3, 0.39) if old == "USB_DP" else (179.2, 0.29)
        via_s, jog_s = (181.04, 1.13) if old == "USB_DP" else (179.2, 0.29)       # D+ swings wide here: length match
        _path(b, new, [north, (x, 53.2 - jog), (via_x, 53.2)], W, "F.Cu")
        _path(b, old, [(via_s, 63.0), (x, 63.0 + jog_s), south], W, "F.Cu")
        _via(b, new, via_x, 53.2)
        _via(b, old, via_s, 63.0)
    footprint(b, "Package_SO", "MSOP-10_3x3mm_P0.5mm", "U304", "FSUSB42MUX", X, Y, NETS, (-1.0, -2.1))
    footprint(b, "Capacitor_SMD", "C_0603_1608Metric", "C331", "100n", CAP[0], CAP[1], {"1": "+3V3", "2": "GND"}, (0.775, 0.0))
    # the pair through the switch (B.Cu); lengths matched by where the diagonals sit
    _path(b, "USB_DM_J", [(179.2, 53.2), (179.2, 53.9), (179.7, 54.4), (179.7, 55.9)], W)
    _path(b, "USB_DP_J", [(180.3, 53.2), (180.3, 54.2), (180.2, 54.3), (180.2, 55.9)], W)
    _path(b, "USB_DM", [(180.2, 60.1), (180.2, 61.7), (179.2, 62.7), (179.2, 63.0)], W)
    _path(b, "USB_DP", [(180.7, 60.1), (180.7, 62.3), (181.04, 62.64), (181.04, 63.0)], W)
    # the other pins: a stub and a via (the router or the planes take it from there)
    _path(b, "+3V3", [(177.175, 55.9), (178.7, 55.9)], 0.3)
    _path(b, "+3V3", [(177.175, 55.9), (177.175, 54.6)], 0.3)
    _via(b, "+3V3", 177.175, 54.6)
    _path(b, "BOOT0", [(179.2, 55.9), (179.2, 54.9), (178.35, 54.05)], 0.2)
    _via(b, "BOOT0", 178.35, 54.05)
    _path(b, "GND", [(180.7, 55.9), (180.7, 54.9), (181.35, 54.25)], 0.2)
    _via(b, "GND", 181.35, 54.25)
    _path(b, "GND", [(178.7, 60.1), (177.45, 60.1)], 0.2)
    _via(b, "GND", 177.45, 60.1)
    _path(b, "GND", [(175.625, 55.9), (175.625, 57.1)], 0.3)
    _via(b, "GND", 175.625, 57.1)
    # the FS pins leave inward, under the body (no room between the HS tracks below the part)
    _path(b, "USB_FS_DP", [(179.7, 60.1), (179.7, 58.0)], 0.2)
    _via(b, "USB_FS_DP", 179.7, 58.0)
    _path(b, "USB_FS_DM", [(179.2, 60.1), (179.2, 58.9), (178.85, 58.55)], 0.2)
    _via(b, "USB_FS_DM", 178.85, 58.55)
    z = pcbnew.ZONE(b)
    z.SetLayer(pcbnew.In2_Cu)
    z.SetNet(b.FindNet("GND"))
    z.SetAssignedPriority(6)
    z.SetLocalClearance(int(0.3 * M))
    z.SetMinThickness(int(0.2 * M))
    z.SetPadConnection(pcbnew.ZONE_CONNECTION_FULL)
    z.SetIslandRemovalMode(pcbnew.ISLAND_REMOVAL_MODE_NEVER)
    ol = z.Outline()
    ol.NewOutline()
    x0, y0, x1, y1 = ISLAND
    for x, y in ((x0, y0), (x1, y0), (x1, y1), (x0, y1)):
        ol.Append(int(round(x * M)), int(round(y * M)))
    b.Add(z)
    _via(b, "GND", 181.7, 62.0)                      # ties the island to the In1 ground at its far end
    for t in gone:
        b.Remove(t)
    return "U304 + C331 placed, pair redrawn through the switch"


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=pcbq.DEFAULT_PCB)
    a = ap.parse_args()
    b = pcbq.load(a.pcb)
    print(apply(b))
    b.Save(a.pcb)


if __name__ == "__main__":
    main()
