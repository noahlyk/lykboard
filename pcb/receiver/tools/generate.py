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
KEEPOUT_Y = L              # nothing beyond the board end; the antenna block is off the board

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
    "C1": ("Capacitor_SMD", "C_0402_1005Metric", "1uF", -2.4, 3.6, 0, {"1": "VBUS", "2": "GND"}, "C52923"),
    "C2": ("Capacitor_SMD", "C_0402_1005Metric", "1uF", -2.4, 10.0, 0, {"1": "+3V3", "2": "GND"}, "C52923"),
    "C3": ("Capacitor_SMD", "C_0402_1005Metric", "4.7uF", -4.3, 10.0, 0, {"1": "+3V3", "2": "GND"}, "C23733"),
    "C4": ("Capacitor_SMD", "C_0402_1005Metric", "100nF", -0.5, 10.0, 0, {"1": "+3V3", "2": "GND"}, "C1525"),
    "C5": ("Capacitor_SMD", "C_0402_1005Metric", "4.7uF", 0.0, 6.3, 0, {"1": "VBUSF", "2": "GND"}, "C23733"),
    "R1": ("Resistor_SMD", "R_0402_1005Metric", "5.1k", 2.3, 3.6, 0, {"1": "CC", "2": "GND"}, "C25905"),
    "R2": ("Resistor_SMD", "R_0402_1005Metric", "22", 3.0, 9.9, 90, {"1": "ESD_DP", "2": "R_DP"}, "C25092"),
    "R3": ("Resistor_SMD", "R_0402_1005Metric", "22", 4.2, 9.9, 90, {"1": "ESD_DM", "2": "R_DM"}, "C25092"),
    "R4": ("Resistor_SMD", "R_0402_1005Metric", "1k", 0.0, 7.3, 0, {"1": "LED", "2": "LED_A"}, "C11702"),
    "D1": ("LED_SMD", "LED_0603_1608Metric", "red", 0.0, 8.7, 0, {"1": "GND", "2": "LED_A"}, "C2286"),
    # VBUS pi filter and ESD clamp: plug -> C1 + D2 (raw VBUS) -> FB1 -> C5 + LDO + module (VBUSF)
    "FB1": ("Inductor_SMD", "L_0402_1005Metric", "BLM15PX221SN1D", 0.0, 5.0, 0, {"1": "VBUSF", "2": "VBUS"}, "C160973"),
    "D2": ("Diode_SMD", "D_SOD-523", "ESD5Z5.0T1G", 0.0, 3.6, 180, {"1": "VBUS", "2": "GND"}, "C82044"),
    "SW1": ("Button_Switch_SMD", "SW_SPST_TS-1088-xR020", "TS-1088", 3.7, 14.0, 90, {"1": "BTN", "2": "GND"}, "C720477"),
}
# R_DP/R_DM and DP/DM are one electrical node each (resistor to module pad)
ALIAS = {"R_DP": "DP", "R_DM": "DM"}

# bottom pads for the first flash (3V3 DIO CLK RST GND, the keyboard's J2 order), bare copper, nothing fitted
SWD = [("TP1", "+3V3", -4.0, "3V3"), ("TP2", "SWDIO", -2.0, "DIO"), ("TP3", "SWCLK", 0.0, "CLK"),
       ("TP4", "RESET", 2.0, "RST"), ("TP5", "GND", 4.0, "GND")]
SWD_Y = 6.0

F, B = pcbnew.F_Cu, pcbnew.B_Cu

# PLACEMENT REVIEW: nothing is routed yet (the owner approves the layout first); GND is poured, every other net is a ratsnest.
ROUTES = []
VIAS = []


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
