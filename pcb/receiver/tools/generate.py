#!/usr/bin/env python3
"""Build the 2.4 GHz receiver board (receiver.kicad_pcb + .kicad_pro) from the tables below: parts, hand-written 0/45/90
routes, vias, antenna keep-out, GND pours. Run: python3 pcb/receiver/tools/generate.py (needs KiCad 10's pcbnew).

Board frame: x across (0 = centre line), y from the plug edge (0) to the antenna end."""
import os
import sys

import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
LIB = "/usr/share/kicad/footprints"
OUT = os.path.join(ROOT, "receiver.kicad_pcb")

W, L = 14.6, 30.6          # board
CORNER = 0.5
ZONE_INSET = 0.4          # GND pour stays this far inside the outline: clear of the corner arcs (fab minimum ~0.2-0.3 mm)
YM = L - 18.0              # module's inner end
YC = YM + 9.0              # module centre
KEEPOUT_Y = YM + 14.5      # antenna keep-out: from here to the end, all layers
THICK = 0.8
OX, OY = 100.0, 60.0       # where board (0, 0) sits on the KiCad sheet

# ref: (library, footprint, value, x, y, rotation, {pad: net}, LCSC)
PARTS = {
    "U1": ("rx", "E73-2G4M08S1C", "E73-2G4M08S1C", 0, YC, 0,
           {"5": "GND", "10": "BTN", "15": "LED", "19": "+3V3", "21": "GND", "23": "+3V3", "26": "RESET", "27": "VBUSF",
            "29": "DM", "31": "DP", "37": "SWDIO", "39": "SWCLK"}, "C356849"),
    "J1": ("rx", "USB_C_Plug_HRO_TYPE-C-31-G-03", "TYPE-C-31-G-03", 0, 1.25, 0,
           {"A1": "GND", "A12": "GND", "B12": "GND", "S1": "GND", "A4": "VBUS", "B9": "VBUS", "A5": "CC",
            "A6": "USB_DP", "A7": "USB_DM"}, "C840338"),
    "U2": ("Package_TO_SOT_SMD", "SOT-23-5", "AP2112K-3.3", -4.55, 6.0, 270,
           {"1": "VBUSF", "2": "GND", "3": "VBUSF", "5": "+3V3"}, "C51118"),
    "U3": ("Package_TO_SOT_SMD", "SOT-23-6", "USBLC6-2SC6", 2.0, 4.9, 270,
           {"1": "USB_DM", "2": "GND", "3": "USB_DP", "4": "ESD_DP", "5": "VBUS", "6": "ESD_DM"}, "C7519"),
    "C1": ("Capacitor_SMD", "C_0603_1608Metric", "1uF", -1.95, 4.7, 270, {"1": "VBUS", "2": "GND"}, "C15849"),
    "C2": ("Capacitor_SMD", "C_0603_1608Metric", "1uF", -3.8, 9.55, 270, {"1": "+3V3", "2": "GND"}, "C15849"),
    "C3": ("Capacitor_SMD", "C_0603_1608Metric", "4.7uF", -2.15, 10.3, 90, {"1": "+3V3", "2": "GND"}, "C19666"),
    "C4": ("Capacitor_SMD", "C_0603_1608Metric", "100nF", -0.64, 10.3, 90, {"1": "+3V3", "2": "GND"}, "C1591"),
    "C5": ("Capacitor_SMD", "C_0603_1608Metric", "4.7uF", -5.9, 9.55, 270, {"1": "VBUSF", "2": "GND"}, "C19666"),
    "R1": ("Resistor_SMD", "R_0603_1608Metric", "5.1k", -0.45, 4.5, 270, {"1": "CC", "2": "GND"}, "C23186"),
    "R2": ("Resistor_SMD", "R_0603_1608Metric", "22", 1.05, 8.45, 270, {"1": "ESD_DP", "2": "R_DP"}, "C23345"),
    "R3": ("Resistor_SMD", "R_0603_1608Metric", "22", 2.95, 8.45, 270, {"1": "ESD_DM", "2": "R_DM"}, "C23345"),
    "R4": ("Resistor_SMD", "R_0603_1608Metric", "1k", 1.6, 11.0, 0, {"1": "LED", "2": "LED_A"}, "C21190"),
    "D1": ("LED_SMD", "LED_0603_1608Metric", "red", 4.6, 11.0, 180, {"1": "GND", "2": "LED_A"}, "C2286"),
    # VBUS pi filter and ESD clamp: plug -> C1 + D2 (raw VBUS) -> FB1 -> C5 + LDO + module (VBUSF)
    "FB1": ("Inductor_SMD", "L_0402_1005Metric", "BLM15PX221SN1D", -1.235, 6.75, 0, {"1": "VBUSF", "2": "VBUS"}, "C160973"),
    "D2": ("Diode_SMD", "D_SOD-523", "ESD5Z5.0T1G", -1.45, 8.0, 180, {"1": "VBUS", "2": "GND"}, "C82044"),
    "SW1": ("Button_Switch_SMD", "SW_SPST_TS-1088-xR020", "TS-1088", 5.45, 7.0, 90, {"1": "BTN", "2": "GND"}, "C720477"),
}
# R_DP/R_DM and DP/DM are one electrical node each (resistor to module pin)
ALIAS = {"R_DP": "DP", "R_DM": "DM"}

# bottom pads for the first flash (3V3 DIO CLK RST GND, the keyboard's J2 order), bare copper, nothing fitted
SWD = [("TP1", "+3V3", -5.0, "3V3"), ("TP2", "SWDIO", -2.5, "DIO"), ("TP3", "SWCLK", 0.0, "CLK"),
       ("TP4", "RESET", 2.5, "RST"), ("TP5", "GND", 5.0, "GND")]
SWD_Y = 24.0

F, B = pcbnew.F_Cu, pcbnew.B_Cu
Y27, Y29, Y31 = YM + 3.87, YM + 5.14, YM + 6.41
Y26, Y37, Y39 = YM + 2.6, YM + 10.22, YM + 11.49

# (net, layer, width, [points]); only 0 / 45 / 90 degree segments
ROUTES = [
    # plug
    ("VBUS", F, 0.3, [(-1.25, 1.7), (-1.25, 0.7), (-1.1, 0.55), (0.6, 0.55), (0.75, 0.7), (0.75, 1.7)]),
    ("VBUS", F, 0.3, [(-1.25, 1.7), (-1.25, 2.45), (-1.95, 3.15), (-1.95, 3.925)]),
    ("GND", F, 0.3, [(-2.75, 1.7), (-2.75, 1.1), (-3.05, 0.8), (-3.575, 0.8)]),
    ("GND", F, 0.3, [(2.75, 1.7), (2.75, 1.1), (3.05, 0.8), (3.575, 0.8)]),
    ("GND", F, 0.3, [(-0.75, 1.7), (-0.75, 2.75)]),
    ("CC", F, 0.2, [(1.25, 1.7), (1.25, 2.22), (-0.205, 3.675), (-0.45, 3.675)]),
    ("USB_DP", F, 0.2, [(1.75, 1.7), (1.75, 2.45), (1.05, 3.15), (1.05, 3.76)]),
    ("USB_DM", F, 0.2, [(2.25, 1.7), (2.25, 2.45), (2.95, 3.15), (2.95, 3.76)]),
    ("ESD_DP", F, 0.2, [(1.05, 6.04), (1.05, 7.625)]),
    ("ESD_DM", F, 0.2, [(2.95, 6.04), (2.95, 7.625)]),
    ("VBUS", F, 0.3, [(2.0, 6.04), (2.0, 7.15)]),
    # LDO input: C1 -> VIN, EN tied to VIN over the top
    ("VBUS", F, 0.4, [(-1.95, 3.925), (-2.85, 3.925)]),
    ("VBUSF", F, 0.3, [(-5.5, 4.86), (-5.5, 3.9), (-5.05, 3.45), (-4.05, 3.45), (-3.6, 3.9), (-3.6, 4.86)]),
    ("GND", F, 0.4, [(-4.55, 4.86), (-4.55, 6.0)]),
    ("GND", F, 0.4, [(2.0, 3.76), (2.0, 4.85)]),
    ("GND", F, 0.3, [(-1.91, 12.85), (-1.91, 13.84), (-1.75, 14.0)]),
    ("GND", F, 0.3, [(6.25, 21.55), (4.6, 21.55)]),
    ("VBUS", B, 0.4, [(-2.85, 3.925), (-2.375, 3.45), (-1.7, 3.45), (2.0, 7.15)]),
    ("VBUS", F, 0.3, [(-0.75, 6.75), (-0.75, 8.0)]),
    ("VBUS", F, 0.3, [(-0.75, 7.15), (0.1, 7.15)]),
    ("VBUS", B, 0.4, [(0.1, 7.15), (2.0, 7.15)]),
    ("VBUSF", F, 0.3, [(-1.72, 6.75), (-2.75, 6.75)]),
    ("VBUSF", B, 0.4, [(-2.75, 6.75), (-3.7, 7.7), (-6.3, 7.7)]),
    ("VBUSF", B, 0.4, [(-4.4, 3.45), (-4.5, 3.45), (-6.3, 5.25), (-6.3, 7.7)]),
    ("VBUSF", F, 0.4, [(-6.3, 7.7), (-6.3, 8.375), (-5.9, 8.775)]),
    ("VBUSF", B, 0.4, [(-6.3, 7.7), (-6.3, 9.0), (-2.4, 12.9), (-2.4, 15.5), (-3.37, Y27)]),
    ("VBUSF", F, 0.3, [(-3.37, Y27), (-6.25, Y27)]),
    # 3V3
    ("+3V3", F, 0.3, [(-3.6, 7.14), (-3.6, 8.525), (-3.8, 8.725)]),
    ("+3V3", F, 0.3, [(-3.8, 8.725), (-2.95, 9.575), (-2.95, 10.275), (-2.95, 11.4), (-3.18, 11.63), (-3.18, 12.85)]),
    ("+3V3", F, 0.3, [(-2.95, 10.275), (-2.15, 11.075)]),
    ("+3V3", F, 0.3, [(-2.15, 11.075), (-0.64, 11.075)]),
    ("+3V3", F, 0.3, [(-0.64, 11.075), (-0.64, 12.85)]),
    ("+3V3", F, 0.3, [(-3.18, 12.85), (-3.18, 14.0)]),
    ("+3V3", B, 0.3, [(-3.18, 14.0), (-4.3, 15.12), (-4.3, 23.3), (-5.0, SWD_Y)]),
    # button, LED
    ("BTN", F, 0.2, [(5.45, 9.225), (5.45, 9.9), (6.25, 10.7), (6.25, Y26)]),
    ("LED", F, 0.2, [(0.775, 11.0), (1.91, 12.135), (1.91, 12.85)]),
    ("LED_A", F, 0.2, [(2.425, 11.0), (3.8125, 11.0)]),
    # USB data, resistor -> module: under the module on the bottom, up beside pins 29 / 31
    ("R_DP", F, 0.2, [(1.05, 9.275), (1.05, 10.1)]),
    ("R_DM", F, 0.2, [(2.95, 9.275), (2.95, 10.1)]),
    ("DP", B, 0.2, [(1.05, 10.1), (1.05, 10.4), (-1.0, 12.45), (-1.0, Y31)]),
    ("DM", B, 0.2, [(2.95, 10.1), (2.95, 13.6), (-0.5, 17.05), (-0.5, Y29)]),
    ("DM", F, 0.2, [(-0.5, Y29), (-6.25, Y29)]),
    ("DP", F, 0.2, [(-1.0, Y31), (-6.25, Y31)]),
    # SWD
    ("RESET", F, 0.2, [(-6.25, Y26), (1.4, Y26), (1.9, Y26 + 0.5)]),
    ("RESET", B, 0.2, [(1.9, Y26 + 0.5), (1.9, 23.4), (2.5, SWD_Y)]),
    ("SWDIO", F, 0.2, [(-6.25, Y37), (-3.0, Y37)]),
    ("SWDIO", B, 0.2, [(-3.0, Y37), (-3.0, 23.5), (-2.5, SWD_Y)]),
    ("SWCLK", F, 0.2, [(-6.25, Y39), (-1.29, Y39), (-1.2, SWD_Y)]),
    ("SWCLK", B, 0.2, [(-1.2, SWD_Y), (0.0, SWD_Y)]),
]
# layer-change vias
VIAS = [("VBUSF", -4.4, 3.45), ("VBUS", 2.0, 7.15), ("VBUSF", -6.3, 7.7), ("VBUSF", -3.37, Y27),
        ("VBUS", -2.85, 3.925), ("VBUS", 0.1, 7.15), ("VBUSF", -2.75, 6.75), ("+3V3", -3.18, 14.0),
        ("DP", 1.05, 10.1), ("DM", 2.95, 10.1), ("DP", -1.0, Y31), ("DM", -0.5, Y29),
        ("RESET", 1.9, Y26 + 0.5), ("SWDIO", -3.0, Y37), ("SWCLK", -1.2, SWD_Y)]
# ground vias: part returns and stitching
VIAS += [("GND", x, y) for x, y in [
    (-4.55, 6.0), (2.0, 4.85), (-0.75, 2.75), (-4.7, 2.85), (4.7, 2.85), (6.55, 2.85), (-2.85, 5.9), (-2.85, 8.0),
    (-5.9, 11.5), (5.4, 12.15), (3.9, 5.0),
    (4.6, 17.2), (4.6, 21.55), (4.6, 25.45), (0.0, 20.0), (1.0, 25.9), (-2.8, 25.9), (3.2, 26.3), (-3.0, 26.6), (-1.75, 14.0),
    (0.0, 14.0), (0.9, 22.0), (-6.6, 1.0 + 12.0)]]


def V(x, y):
    return pcbnew.VECTOR2I(pcbnew.FromMM(OX + x), pcbnew.FromMM(OY + y))


def mm(v):
    return pcbnew.FromMM(v)


def netname(n):
    return ALIAS.get(n, n)


def build():
    board = pcbnew.NewBoard(OUT)
    nets = {}

    def net(name):
        name = netname(name)
        if name not in nets:
            n = pcbnew.NETINFO_ITEM(board, name)
            board.Add(n)
            nets[name] = n
        return nets[name]

    ds = board.GetDesignSettings()
    ds.SetBoardThickness(mm(THICK))
    ds.m_MinClearance = mm(0.15)
    ds.m_TrackMinWidth = mm(0.15)
    ds.m_ViasMinSize = mm(0.5)
    ds.m_MinThroughDrill = mm(0.3)
    ds.m_CopperEdgeClearance = mm(0.2)       # the plug's anchor pads sit 0.2 from the edge (maker's layout)
    ds.m_HoleToHoleMin = mm(0.25)
    ds.m_HoleClearance = mm(0.25)
    ds.m_SolderMaskExpansion = 0
    nc = ds.m_NetSettings.GetDefaultNetclass()
    nc.SetClearance(mm(0.15))
    nc.SetTrackWidth(mm(0.2))
    nc.SetViaDiameter(mm(0.5))
    nc.SetViaDrill(mm(0.3))

    # outline with rounded corners
    hw, r = W / 2, CORNER

    def edge_line(a, b):
        s = pcbnew.PCB_SHAPE(board, pcbnew.SHAPE_T_SEGMENT)
        s.SetStart(V(*a)); s.SetEnd(V(*b)); s.SetLayer(pcbnew.Edge_Cuts); s.SetWidth(mm(0.1))
        board.Add(s)

    def edge_arc(start, mid, end):
        s = pcbnew.PCB_SHAPE(board, pcbnew.SHAPE_T_ARC)
        s.SetArcGeometry(V(*start), V(*mid), V(*end)); s.SetLayer(pcbnew.Edge_Cuts); s.SetWidth(mm(0.1))
        board.Add(s)

    k = r * (1 - 0.70710678)
    edge_line((-hw + r, 0), (hw - r, 0))
    edge_arc((hw - r, 0), (hw - k, k), (hw, r))
    edge_line((hw, r), (hw, L - r))
    edge_arc((hw, L - r), (hw - k, L - k), (hw - r, L))
    edge_line((hw - r, L), (-hw + r, L))
    edge_arc((-hw + r, L), (-hw + k, L - k), (-hw, L - r))
    edge_line((-hw, L - r), (-hw, r))
    edge_arc((-hw, r), (-hw + k, k), (-hw + r, 0))

    for ref, (lib, name, value, x, y, rot, padnets, lcsc) in PARTS.items():
        path = os.path.join(ROOT, "rx.pretty") if lib == "rx" else os.path.join(LIB, lib + ".pretty")
        fp = pcbnew.FootprintLoad(path, name)
        if fp is None:
            sys.exit(f"missing footprint {lib}:{name}")
        fp.SetFPID(pcbnew.LIB_ID(lib if lib == "rx" else lib, name))
        fp.SetReference(ref)
        fp.SetValue(value)
        fp.Reference().SetVisible(False)
        fp.Value().SetVisible(False)
        fp.SetPosition(V(x, y))
        fp.SetOrientationDegrees(rot)
        field = pcbnew.PCB_FIELD(fp, pcbnew.FIELD_T_USER, "LCSC")
        field.SetText(lcsc)
        field.SetVisible(False)
        field.SetLayer(pcbnew.F_Fab)
        fp.Add(field)
        seen = set()
        for p in fp.Pads():
            num = p.GetNumber()
            if num in padnets:
                p.SetNet(net(padnets[num]))
                seen.add(num)
        if seen != set(padnets):
            sys.exit(f"{ref}: pads {set(padnets) - seen} not in footprint")
        board.Add(fp)

    for ref, netn, x, label in SWD:
        fp = pcbnew.FootprintLoad(os.path.join(LIB, "TestPoint.pretty"), "TestPoint_Pad_D1.5mm")
        fp.SetReference(ref); fp.SetValue(label)
        fp.Reference().SetVisible(False); fp.Value().SetVisible(False)
        fp.SetPosition(V(x, SWD_Y))
        board.Add(fp)
        fp.Flip(V(x, SWD_Y), pcbnew.FLIP_DIRECTION_LEFT_RIGHT)
        fp.Pads()[0].SetNet(net(netn))
        fp.SetExcludedFromBOM(True); fp.SetExcludedFromPosFiles(True)
        for g in list(fp.GraphicalItems()):
            if g.GetLayer() in (pcbnew.B_SilkS, pcbnew.F_SilkS):
                fp.Remove(g)

    for netn, layer, width, pts in ROUTES:
        for a, b in zip(pts, pts[1:]):
            if a == b:
                continue
            t = pcbnew.PCB_TRACK(board)
            t.SetStart(V(*a)); t.SetEnd(V(*b)); t.SetWidth(mm(width)); t.SetLayer(layer); t.SetNet(net(netn))
            board.Add(t)
    for netn, x, y in VIAS:
        v = pcbnew.PCB_VIA(board)
        v.SetPosition(V(x, y)); v.SetDrill(mm(0.3)); v.SetWidth(mm(0.5)); v.SetNet(net(netn))
        v.SetFrontTentingMode(pcbnew.TENTING_MODE_TENTED); v.SetBackTentingMode(pcbnew.TENTING_MODE_TENTED)
        board.Add(v)

    def area(pts, layers, name, **no):
        z = pcbnew.ZONE(board)
        z.SetIsRuleArea(True)
        z.SetZoneName(name)
        ls = pcbnew.LSET()
        for la in layers:
            ls.AddLayer(la)
        z.SetLayerSet(ls)
        z.SetDoNotAllowZoneFills(no.get("pour", False))
        z.SetDoNotAllowTracks(no.get("tracks", False))
        z.SetDoNotAllowVias(no.get("vias", False))
        z.SetDoNotAllowPads(no.get("pads", False))
        z.SetDoNotAllowFootprints(False)
        o = z.Outline()
        o.NewOutline()
        for p in pts:
            o.Append(V(*p))
        board.Add(z)

    area([(-hw, KEEPOUT_Y), (hw, KEEPOUT_Y), (hw, L), (-hw, L)], [F, B], "antenna", pour=True, tracks=True, vias=True,
         pads=True)
    # no vias and no ground pour under the module's unused inner pads (only mask would separate them)
    inner = [(-3.81 + 1.27 * i, YM + 2.1) for i in range(7)]
    inner += [(-4.4, YM + 4.505 + 1.27 * i) for i in range(8)]
    for i, (x, y) in enumerate(inner):
        area([(x - 0.4, y - 0.4), (x + 0.4, y - 0.4), (x + 0.4, y + 0.4), (x - 0.4, y + 0.4)], [F], f"inner{i}", vias=True, pour=True)

    for layer in (F, B):
        z = pcbnew.ZONE(board)
        z.SetLayer(layer)
        z.SetNet(net("GND"))
        z.SetZoneName("GND")
        z.SetLocalClearance(mm(0.2))
        z.SetMinThickness(mm(0.2))
        z.SetPadConnection(pcbnew.ZONE_CONNECTION_THERMAL)      # hand soldering
        z.SetThermalReliefGap(mm(0.25))
        z.SetThermalReliefSpokeWidth(mm(0.35))
        z.SetIslandRemovalMode(pcbnew.ISLAND_REMOVAL_MODE_ALWAYS)
        o = z.Outline()
        o.NewOutline()
        for p in [(-hw + ZONE_INSET, ZONE_INSET), (hw - ZONE_INSET, ZONE_INSET), (hw - ZONE_INSET, L - ZONE_INSET),
                  (-hw + ZONE_INSET, L - ZONE_INSET)]:
            o.Append(V(*p))
        board.Add(z)

    def text(s, x, y, layer, size=1.0, mirror=False, rot=0):
        t = pcbnew.PCB_TEXT(board)
        t.SetText(s); t.SetPosition(V(x, y)); t.SetLayer(layer)
        t.SetTextSize(pcbnew.VECTOR2I(mm(size), mm(size))); t.SetTextThickness(mm(0.16))
        t.SetMirrored(mirror)
        t.SetTextAngle(pcbnew.EDA_ANGLE(rot, pcbnew.DEGREES_T))
        board.Add(t)

    for ref, netn, x, label in SWD:
        text(label, x, SWD_Y - 2.3, pcbnew.B_SilkS, mirror=True, rot=90)
    text("lykrx r2", 0.0, 6.5, pcbnew.B_SilkS, mirror=True)

    pcbnew.ZONE_FILLER(board).Fill(board.Zones())
    board.BuildConnectivity()
    pcbnew.SaveBoard(OUT, board)
    print("wrote", OUT)


if __name__ == "__main__":
    build()
