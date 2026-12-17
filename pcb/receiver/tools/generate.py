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

MOD_CX = -1.9              # module pad-grid centre x: body 0.26 from the left edge, antenna block 0.44 left of the centre line
MOD_CY = 14.0              # module pad-grid centre y (module turned 180 deg: antenna toward +y)
STEP_Y = MOD_CY + 4.02     # where the module's antenna block starts (its body ends)
HANG = 5.5                 # Fanstel: antenna block 5.5 mm beyond the host PCB edge (datasheet p. 15)
W = 11.4                   # plug ears are 10.10 wide
L = STEP_Y + 4.85 - HANG   # board end: 5.5 mm of antenna block overhang (4.85 long block + 0.65 of module body)
CORNER = 0.5
ZONE_INSET = 0.2          # GND pour stays this far inside the outline: clear of the corner arcs (fab minimum ~0.2-0.3 mm)
THICK = 0.8
OX, OY = 100.0, 60.0       # where board (0, 0) sits on the KiCad sheet
KEEPOUT_Y = MOD_CY + 2.8 + 0.17   # no copper of any kind from here to the board end, on both layers. The module's pad row 0 ends at
                                  # MOD_CY + 2.95; the antenna block starts 1.2 mm beyond it in the Fanstel Eagle library and the
                                  # drawing, but only 0.15 mm beyond it in the STEP model / the datasheet's 6.3 mm label: this keeps
                                  # the strip clear under either reading (Fanstel: no ground plane below the antenna)

# ref: (library, footprint, value, x, y, rotation, {pad: net}, LCSC)
PARTS = {
    "U1": ("rx", "BC840M", "BC840M", MOD_CX, MOD_CY, 180,
           {"G0": "GND", "G4": "GND", "G5": "GND", "G6": "GND", "H4": "GND", "H5": "GND", "H6": "GND", "H7": "GND",
            "G1": "BTN", "G7": "LED", "F5": "+3V3", "A7": "+3V3", "B4": "RESET", "B5": "VBUSF",
            "A5": "DM", "A4": "DP", "B1": "SWDIO", "C1": "SWCLK"}, "C5447804"),
    "J1": ("rx", "USB_C_Plug_HRO_TYPE-C-31-G-03", "TYPE-C-31-G-03", 0, 1.25, 0,
           {"A1": "GND", "A12": "GND", "B12": "GND", "S1": "GND", "A4": "VBUS", "B9": "VBUS", "A5": "CC",
            "A6": "USB_DP", "A7": "USB_DM"}, "C840338"),
    "U2": ("Package_TO_SOT_SMD", "SOT-23-5", "AP2112K-3.3", -3.7, 6.4, 270,
           {"1": "VBUSF", "2": "GND", "3": "VBUSF", "5": "+3V3"}, "C51118"),
    "U3": ("Package_TO_SOT_SMD", "SOT-23-6", "USBLC6-2SC6", 3.7, 6.4, 270,
           {"1": "USB_DM", "2": "GND", "3": "USB_DP", "4": "ESD_DP", "5": "VBUS", "6": "ESD_DM"}, "C7519"),
    "C1": ("Capacitor_SMD", "C_0402_1005Metric", "1uF", -3.3, 3.6, 0, {"1": "VBUS", "2": "GND"}, "C52923"),
    "C2": ("Capacitor_SMD", "C_0402_1005Metric", "1uF", -2.4, 10.0, 0, {"1": "+3V3", "2": "GND"}, "C52923"),
    "C3": ("Capacitor_SMD", "C_0402_1005Metric", "4.7uF", -4.3, 10.0, 0, {"1": "+3V3", "2": "GND"}, "C23733"),
    "C4": ("Capacitor_SMD", "C_0402_1005Metric", "100nF", -0.5, 10.0, 0, {"1": "+3V3", "2": "GND"}, "C1525"),
    "C5": ("Capacitor_SMD", "C_0402_1005Metric", "4.7uF", 0.0, 6.3, 0, {"1": "VBUSF", "2": "GND"}, "C23733"),
    "R1": ("Resistor_SMD", "R_0402_1005Metric", "5.1k", 1.45, 3.6, 0, {"1": "CC", "2": "GND"}, "C25905"),
    "R2": ("Resistor_SMD", "R_0402_1005Metric", "22", 3.0, 9.9, 90, {"1": "R_DP", "2": "ESD_DP"}, "C25092"),
    "R3": ("Resistor_SMD", "R_0402_1005Metric", "22", 4.2, 9.9, 90, {"1": "R_DM", "2": "ESD_DM"}, "C25092"),
    "R4": ("Resistor_SMD", "R_0402_1005Metric", "1k", 0.0, 7.3, 0, {"1": "LED", "2": "LED_A"}, "C11702"),
    "D1": ("LED_SMD", "LED_0603_1608Metric", "red", 0.0, 8.7, 0, {"1": "GND", "2": "LED_A"}, "C2286"),
    # VBUS pi filter and ESD clamp: plug -> C1 + D2 (raw VBUS) -> FB1 -> C5 + LDO + module (VBUSF)
    "FB1": ("Inductor_SMD", "L_0402_1005Metric", "BLM15PX221SN1D", 0.0, 5.0, 0, {"1": "VBUSF", "2": "VBUS"}, "C160973"),
    "D2": ("Diode_SMD", "D_SOD-523", "ESD5Z5.0T1G", -0.9, 3.6, 180, {"1": "VBUS", "2": "GND"}, "C82044"),
    "SW1": ("Button_Switch_SMD", "SW_SPST_TS-1088-xR020", "TS-1088", 3.7, 14.0, 90, {"1": "BTN", "2": "GND"}, "C720477"),
}
# R_DP/R_DM and DP/DM are one electrical node each (resistor to module pad)
ALIAS = {"R_DP": "DP", "R_DM": "DM"}

# bottom pads for the first flash (3V3 DIO CLK RST GND, the keyboard's J2 order), bare copper, nothing fitted
SWD = [("TP1", "+3V3", -4.0, "3V3"), ("TP2", "SWDIO", -2.0, "DIO"), ("TP3", "SWCLK", 0.0, "CLK"),
       ("TP4", "RESET", 2.0, "RST"), ("TP5", "GND", 4.0, "GND")]
SWD_Y = 6.0

F, B = pcbnew.F_Cu, pcbnew.B_Cu

# ROUTES BEGIN  (proposed by tools/route.py --apply: grid A*, 0 / 45 / 90 degrees; this table is the source of truth, nothing at build time calls the router)
ROUTES = [
    ('VBUS', F, 0.3, [(-1.25, 1.7), (-1.25, 0.7), (-1.1, 0.55), (0.6, 0.55), (0.75, 0.7), (0.75, 1.7)]),
    ('GND', F, 0.3, [(-2.75, 1.7), (-2.75, 1.1), (-3.05, 0.8), (-3.575, 0.8)]),
    ('GND', F, 0.3, [(2.75, 1.7), (2.75, 1.1), (3.05, 0.8), (3.575, 0.8)]),
    ('USB_DP', F, 0.2, [(1.75, 1.7), (1.75, 2.37), (2.75, 3.37), (2.75, 4.9)]),
    ('USB_DM', F, 0.2, [(2.25, 1.7), (2.25, 2.3), (4.55, 4.6), (4.55, 5.0)]),
    ('ESD_DP', F, 0.2, [(2.9, 7.9), (2.9, 8.0), (1.7999999999999998, 9.1), (1.7999999999999998, 9.2), (1.9, 9.299999999999999), (2.9, 9.299999999999999)]),
    ('ESD_DM', F, 0.2, [(4.4, 7.9), (4.4, 9.4)]),
    ('DP', F, 0.2, [(3.0, 10.41), (2.5, 10.41), (2.1, 10.81), (2.1, 13.2), (1.7, 13.6), (0.9, 13.6)]),
    ('DM', F, 0.2, [(4.2, 10.41), (4.2, 10.69), (3.9, 10.99), (2.75, 10.99), (2.45, 11.29), (2.45, 12.4), (2.6, 12.55), (2.6, 12.8)]),
    ('DM', B, 0.2, [(2.6, 12.8), (1.45, 12.8)]),
    ('DM', F, 0.2, [(1.45, 12.8), (0.9, 12.8)]),
    ('CC', F, 0.2, [(1.2, 2.1), (1.2, 3.3), (1.1, 3.4)]),
    ('VBUS', F, 0.3, [(0.75, 2.05), (0.75, 2.6), (-0.05, 3.4)]),
    ('VBUS', F, 0.3, [(-0.05, 3.8), (0.35, 4.2), (0.35, 4.85)]),
    ('VBUS', F, 0.3, [(-1.25, 2.05), (-1.25, 2.35), (-1.85, 2.95), (-3.25, 2.95), (-3.65, 3.35), (-3.65, 3.45)]),
    ('VBUS', F, 0.3, [(0.65, 5.15), (2.05, 6.55), (3.2, 6.55), (3.55, 6.9), (3.55, 7.0)]),
    ('VBUSF', F, 0.3, [(0.1, 12.8), (-0.3, 12.4)]),
    ('VBUSF', B, 0.3, [(-0.3, 12.4), (-1.15, 11.55), (-1.15, 6.8)]),
    ('VBUSF', F, 0.3, [(-1.15, 6.8), (-0.8, 6.45), (-0.6, 6.45)]),
    ('VBUSF', F, 0.3, [(-0.6, 6.15), (-0.6, 5.15)]),
    ('VBUSF', F, 0.3, [(-1.15, 6.8), (-1.6, 6.8), (-2.6, 5.8)]),
    ('VBUSF', F, 0.3, [(-2.9, 5.8), (-2.9, 5.9), (-3.25, 6.25), (-4.15, 6.25), (-4.5, 5.9), (-4.5, 5.8)]),
    ('+3V3', F, 0.3, [(-3.1, 12.8), (-3.5, 12.4)]),
    ('+3V3', B, 0.3, [(-3.5, 12.4), (-3.65, 12.25), (-3.65, 6.35)]),
    ('+3V3', F, 0.3, [(-3.65, 7.0), (-2.9, 7.0)]),
    ('+3V3', F, 0.3, [(-2.9, 8.05), (-2.9, 9.85)]),
    ('+3V3', F, 0.3, [(-2.9, 9.35), (-4.25, 9.35), (-4.65, 9.75), (-4.65, 9.85)]),
    ('+3V3', F, 0.3, [(-2.75, 10.15), (-2.75, 10.25), (-2.35, 10.65), (-1.5, 10.65), (-1.1, 10.25), (-1.1, 10.15)]),
    ('+3V3', F, 0.3, [(-0.85, 10.15), (-0.85, 10.25), (-0.35, 10.75), (0.45, 10.75), (0.9, 11.2)]),
    ('GND', F, 0.2, [(-0.75, 2.1), (-0.75, 2.6)]),
    ('GND', F, 0.2, [(-3.85, 4.7), (-4.35, 4.2)]),
    ('GND', F, 0.2, [(3.5, 4.7), (3.5, 4.3), (3.4, 4.2)]),
    ('GND', F, 0.2, [(-2.65, 3.8), (-2.25, 4.2)]),
    ('GND', F, 0.2, [(-2.1, 9.8), (-2.1, 9.25)]),
    ('GND', F, 0.2, [(-4.0, 10.2), (-4.0, 10.5), (-4.2, 10.7)]),
    ('GND', F, 0.2, [(0.15, 9.8), (0.7, 9.8)]),
    ('GND', F, 0.2, [(0.65, 6.5), (1.2, 6.5)]),
    ('GND', F, 0.2, [(1.8, 3.8), (1.8, 4.35)]),
    ('GND', F, 0.2, [(-1.1, 8.35), (-1.7, 8.35)]),
    ('GND', F, 0.2, [(-1.6, 3.85), (-1.6, 4.35)]),
    ('GND', F, 0.2, [(3.25, 12.2), (3.25, 12.7)]),
    ('GND', F, 0.2, [(4.4, 6.35), (4.85, 6.35)]),
    ('LED_A', F, 0.2, [(0.45, 7.5), (0.45, 8.35)]),
    ('LED', F, 0.2, [(-3.85, 11.25), (-3.5, 11.6), (-2.7, 11.6)]),
    ('LED', B, 0.2, [(-2.7, 11.6), (-2.7, 8.5), (-1.7, 7.5)]),
    ('LED', F, 0.2, [(-1.7, 7.5), (-0.7, 7.5)]),
    ('BTN', F, 0.2, [(-3.85, 16.05), (-3.5, 16.4)]),
    ('BTN', B, 0.2, [(-3.5, 16.4), (1.6, 16.4)]),
    ('BTN', F, 0.2, [(1.6, 16.4), (2.8, 16.4)]),
    ('RESET', F, 0.2, [(0.15, 13.55), (0.5, 13.2)]),
    ('RESET', B, 0.2, [(0.5, 13.2), (0.5, 10.8), (1.7, 9.6), (1.7, 6.4)]),
    ('SWDIO', F, 0.2, [(0.05, 15.95), (-0.3, 15.6)]),
    ('SWDIO', B, 0.2, [(-0.3, 15.6), (-0.3, 14.8), (-3.2, 11.9), (-3.2, 7.3), (-2.4, 6.5), (-2.4, 6.4)]),
    ('SWCLK', F, 0.2, [(-0.75, 15.95), (-1.1, 15.6)]),
    ('SWCLK', B, 0.2, [(-1.1, 15.6), (-4.75, 11.95), (-4.75, 5.6), (-4.4, 5.25), (-0.75, 5.25), (-0.4, 5.6)]),
    ('GND', F, 0.2, [(-3.95, 16.75), (-4.3, 16.4)]),
    ('GND', F, 0.2, [(-3.95, 13.55), (-4.3, 13.2)]),
    ('GND', F, 0.2, [(-3.95, 12.75), (-4.75, 12.75), (-5.1, 12.4)]),
    ('GND', F, 0.2, [(-3.95, 12.05), (-5.1, 13.2)]),
    ('GND', F, 0.2, [(-4.75, 13.65), (-5.1, 14.0)]),
    ('GND', F, 0.2, [(-4.65, 12.85), (-4.65, 13.65), (-4.3, 14.0)]),
    ('GND', F, 0.2, [(-4.65, 12.05), (-4.65, 12.85), (-3.5, 14.0)]),
    ('GND', F, 0.2, [(-4.65, 11.25), (-4.65, 12.05), (-3.5, 13.2), (-2.7, 13.2)]),
]
VIAS = [
    ('DM', 2.6, 12.8),
    ('DM', 1.45, 12.8),
    ('VBUSF', -0.3, 12.4),
    ('VBUSF', -1.15, 6.8),
    ('+3V3', -3.5, 12.4),
    ('+3V3', -3.65, 7.0),
    ('GND', -0.75, 2.6),
    ('GND', -4.35, 4.2),
    ('GND', 3.4, 4.2),
    ('GND', -2.25, 4.2),
    ('GND', -2.1, 9.25),
    ('GND', -4.2, 10.7),
    ('GND', 0.7, 9.8),
    ('GND', 1.2, 6.5),
    ('GND', 1.8, 4.35),
    ('GND', -1.7, 8.35),
    ('GND', -1.6, 4.35),
    ('GND', 3.25, 12.7),
    ('GND', 4.85, 6.35),
    ('LED', -2.7, 11.6),
    ('LED', -1.7, 7.5),
    ('BTN', -3.5, 16.4),
    ('BTN', 1.6, 16.4),
    ('RESET', 0.5, 13.2),
    ('SWDIO', -0.3, 15.6),
    ('SWCLK', -1.1, 15.6),
    ('GND', -4.3, 16.4),
    ('GND', -4.3, 13.2),
    ('GND', -5.1, 12.4),
    ('GND', -5.1, 13.2),
    ('GND', -5.1, 14.0),
    ('GND', -4.3, 14.0),
    ('GND', -3.5, 14.0),
    ('GND', -2.7, 13.2),
]
# ROUTES END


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
    ds.m_SolderMaskMinWidth = mm(0.1)           # every mask dam between pads of different nets is >= 0.1 mm (the board house's minimum)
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
    # plug end square (the plug's anchor pads sit 0.2 from the corners), antenna end rounded
    edge_line((-hw, 0), (hw, 0))
    edge_line((hw, 0), (hw, L - r))
    edge_arc((hw, L - r), (hw - k, L - k), (hw - r, L))
    edge_line((hw - r, L), (-hw + r, L))
    edge_arc((-hw + r, L), (-hw + k, L - k), (-hw, L - r))
    edge_line((-hw, L - r), (-hw, 0))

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
            if (ref, num) in (("U2", "2"), ("C3", "2")):
                p.SetLocalZoneConnection(pcbnew.ZONE_CONNECTION_NONE)     # boxed in by tracks: grounded through its own stub and via, a relief would starve
            if ref == "J1" and num == "S1":
                p.SetLocalZoneConnection(pcbnew.ZONE_CONNECTION_FULL)     # shield ears: solid to the pour (a thermal relief starves at the board edge)
            if num in padnets:
                p.SetNet(net(padnets[num]))
                seen.add(num)
        if seen != set(padnets):
            sys.exit(f"{ref}: pads {set(padnets) - seen} not in footprint")
        board.Add(fp)

    for ref, netn, x, label in SWD:
        fp = pcbnew.FootprintLoad(os.path.join(LIB, "TestPoint.pretty"), "TestPoint_Pad_D1.0mm")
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

    area([(-hw - 1.0, KEEPOUT_Y), (hw + 1.0, KEEPOUT_Y), (hw + 1.0, L + 7.0), (-hw - 1.0, L + 7.0)], (F, B), "ANTENNA KEEP-OUT",
         pour=True, tracks=True, vias=True, pads=True)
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
    text("lykrx r3", 0.0, 8.6, pcbnew.B_SilkS, mirror=True)

    pcbnew.ZONE_FILLER(board).Fill(board.Zones())
    board.BuildConnectivity()
    pcbnew.SaveBoard(OUT, board)
    print("wrote", OUT)


if __name__ == "__main__":
    build()
