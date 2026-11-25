#!/usr/bin/env python3
"""Regenerate the KiCad project (kicad/steno.kicad_pcb + steno.kicad_pro + netlist.md)
from layout.json.  Run with the system python (needs the KiCad `pcbnew` module):

    python3 tools/generate.py

Deterministic: same layout.json + same parameters => same board.
Everything marked PLACEHOLDER / UNVERIFIED below is a guess to be replaced
when the real datasheet/drawing is known.  No schematic is generated (see
kicad/netlist.md, written by this script, for the documented netlist).
"""
import json, math, os, sys
import pcbnew
from pcbnew import FromMM as mm, VECTOR2I

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
OUT = os.path.join(ROOT, "kicad")
FPLIB = "/usr/share/kicad/footprints"

# ---------------------------------------------------------------- PARAMETERS
# --- PLACEHOLDER: switch footprint. TODO: the real Gateron LP Magnetic Jade
# --- drawing is NOT known (research.md section 1). Replace in this one place.
SWITCH = dict(
    plate_opening=14.0,          # mm square plate cut-out (research.md, secondary source)
    mount_positions=[(-5.0, 0.0), (5.0, 0.0)],  # PLACEHOLDER peg/hole centres, key-local (x, y)
    mount_drill=1.6,             # PLACEHOLDER NPTH drill
    courtyard=17.0,              # mm square keep-out (F.CrtYd)
)
# --- PLACEHOLDER: sensor offset from the switch centre, key-local (x right, y down,
# --- rotates with the key). TODO: real value from the magnet position.
SENSOR_OFFSET = (0.0, 0.0)
SENSOR_SIDE = "B"                # sensor + passives on the bottom; switch on top
# per-key passives, key-local offsets from the sensor (bottom side), PLACEHOLDER spacing
PASSIVE_ROW_DY = 4.2
PASSIVE_DX = {"Cdec": -3.2, "Rflt": 0.0, "Cflt": 3.2}
# Sensor pin map PLACEHOLDER (DRV5056 style 1=VCC 2=GND 3=OUT). TMR2617S-AAC SOT23-3
# pinout is UNVERIFIED (datasheet not read).
SENSOR_PINS = {"1": "+3V3A", "2": "GND", "3": "OUT"}

# --- Phase 1b: simple per-key LEDs (one white 0603, all identical, all driven together).
LED_POPULATED = True             # False => every LED + LED resistor is marked DNP / excluded from BOM
# PLACEHOLDER: LED centre, key-local (x right, y down, rotates with the key), north of the
# switch centre. TODO: the real Gateron switch LED window position is NOT known.
LED_OFFSET = (0.0, -6.0)
LED_SLOT_HALF_W = 1.7            # courtyard notch half-width around the LED (mm)
LED_SLOT_BELOW = 0.9             # notch extends this far below the LED centre
LED_R_VALUE = "2.2k"             # from LED_5V; white LED Vf ~3.0 V (UNVERIFIED) -> ~0.9 mA
LED_R_DX = 6.4                   # LED resistor, bottom side, key-local dx from sensor (far from sensor cluster)
# LED pin map for KiCad LED_0603: pad 1 = cathode, pad 2 = anode (checked against stock footprint below)

PITCH = 18.0
BOARD_W, BOARD_H = 240.0, 125.0
BX0, BY0 = 40.0, 40.0            # board top-left in KiCad sheet coordinates
STANDOFF_DRILL = 2.7             # M2.5 clearance (PLACEHOLDER size)
# standoff holes, key-area coordinates (free of key courtyards; see BUILD-REPORT)
STANDOFFS = [(63.0, 99.0), (153.0, 99.0), (95.0, 92.0), (121.0, 92.0)]

# MCU: STM32F723ZET6 (LQFP144) does not fit on the board without overlapping
# per-key bottom parts (see BUILD-REPORT). Default is the LQFP100 VET6 variant.
MCU_PACKAGE = os.environ.get("MCU_PACKAGE", "LQFP100")   # or LQFP144 (fails DRC)
MCU_POS = (18.0, 113.2)

# Mux pinout CD74HC4067 SOIC-24W: recalled, UNVERIFIED (datasheet not read).
MUX_PINS = {"1": "Z", "10": "S0", "11": "S1", "12": "GND", "13": "S3", "14": "S2",
            "15": "E", "24": "VCC"}
for i in range(8):
    MUX_PINS[str(9 - i)] = "Y%d" % i            # pins 2..9 -> Y7..Y0
    MUX_PINS[str(16 + i)] = "Y%d" % (15 - i)    # pins 16..23 -> Y15..Y8
MUX_POS = [(38.0, 113.2), (56.0, 113.2), (168.0, 113.2), (186.0, 113.2), (204.0, 113.2)]
# MCU provisional pin map (recalled STM32F4/F7 LQFP100 numbers, UNVERIFIED):
MCU_PINS_LQFP100 = {"34": "MUX0_OUT", "35": "MUX1_OUT", "36": "MUX2_OUT",   # PA0-PA2 ADC
                    "37": "MUX3_OUT", "40": "MUX4_OUT",                      # PA3, PA4
                    "97": "MUX_S0", "98": "MUX_S1", "1": "MUX_S2", "2": "MUX_S3"}  # PE0-PE3
MCU_PINS_LQFP144 = {}   # not assigned: no placement possible, pin numbers unknown

# ---------------------------------------------------------------- HELPERS
layout = json.load(open(os.path.join(ROOT, "layout.json")))
KEYS = sorted(layout["keys"], key=lambda k: (k["row"], k["x"], k["y"]))
assert len(KEYS) == 76
KX0 = BX0 + (BOARD_W - layout["keyArea"]["width"]) / 2
KY0 = BY0 + (BOARD_H - layout["keyArea"]["height"]) / 2


def P(x, y):
    """key-area mm -> KiCad nm vector"""
    return VECTOR2I(mm(KX0 + x), mm(KY0 + y))


def local(key, lx, ly):
    a = math.radians(key["rot"])      # clockwise positive on screen (y down)
    return (key["x"] + lx * math.cos(a) - ly * math.sin(a),
            key["y"] + lx * math.sin(a) + ly * math.cos(a))


board = pcbnew.BOARD()
board.SetCopperLayerCount(4)
nets = {}


def net(name):
    if name not in nets:
        n = pcbnew.NETINFO_ITEM(board, name)
        board.Add(n)
        nets[name] = n
    return nets[name]


def load(lib, name):
    return pcbnew.FootprintLoad(os.path.join(FPLIB, lib + ".pretty"), name)


def place(fp, x, y, rot_cw=0.0, side="F", ref=None, value=None, hide_text=False):
    board.Add(fp)
    fp.SetPosition(P(x, y))
    if side == "B":
        fp.Flip(P(x, y), pcbnew.FLIP_DIRECTION_LEFT_RIGHT)
    fp.SetOrientationDegrees(-rot_cw)       # pcbnew is CCW positive
    if ref:
        fp.SetReference(ref)
    if value is not None:
        fp.SetValue(value)
    if hide_text:
        fp.Reference().SetVisible(False)
        fp.Value().SetVisible(False)
    return fp


def setnet(fp, pad, netname):
    p = fp.FindPadByNumber(pad)
    assert p is not None, (fp.GetReference(), pad)
    p.SetNet(net(netname))


netlist = {}   # net -> list of "REF.pad" (documented in netlist.md)


def conn(fp, pad, netname):
    setnet(fp, pad, netname)
    netlist.setdefault(netname, []).append("%s.%s" % (fp.GetReference(), pad))


# ---------------------------------------------------------------- SWITCH PLACEHOLDER
def switch_placeholder(ref, key_id):
    """PLACEHOLDER Gateron LP magnetic switch: 14 mm plate opening outline,
    two NPTH mounting positions, 17x17 courtyard. TODO real drawing."""
    fp = pcbnew.FOOTPRINT(board)
    fp.SetFPID(pcbnew.LIB_ID("steno_placeholder", "SW_PLACEHOLDER_GateronLP_Magnetic"))
    fp.SetReference(ref)
    fp.SetValue("PLACEHOLDER_" + key_id)
    fp.Reference().SetVisible(False)
    fp.Value().SetVisible(False)
    for i, (px, py) in enumerate(SWITCH["mount_positions"]):
        pad = pcbnew.PAD(fp)
        pad.SetAttribute(pcbnew.PAD_ATTRIB_NPTH)
        pad.SetShape(pcbnew.PAD_SHAPE_CIRCLE)
        d = mm(SWITCH["mount_drill"])
        pad.SetSize(VECTOR2I(d, d))
        pad.SetDrillSize(VECTOR2I(d, d))
        pad.SetPosition(VECTOR2I(mm(px), mm(py)))
        fp.Add(pad)

    def rect(layer, half, width):
        r = pcbnew.PCB_SHAPE(fp)
        r.SetShape(pcbnew.SHAPE_T_RECT)
        r.SetStart(VECTOR2I(mm(-half), mm(-half)))
        r.SetEnd(VECTOR2I(mm(half), mm(half)))
        r.SetLayer(layer)
        r.SetWidth(mm(width))
        fp.Add(r)

    # courtyard: 17x17 square with a notch (open to the north edge) that holds the LED
    h = SWITCH["courtyard"] / 2
    lx0, ly1 = LED_OFFSET[0], LED_OFFSET[1] + LED_SLOT_BELOW
    assert ly1 < h and abs(lx0) + LED_SLOT_HALF_W < h and LED_OFFSET[1] < 0
    pts = [(-h, -h), (lx0 - LED_SLOT_HALF_W, -h), (lx0 - LED_SLOT_HALF_W, ly1),
           (lx0 + LED_SLOT_HALF_W, ly1), (lx0 + LED_SLOT_HALF_W, -h), (h, -h), (h, h), (-h, h)]
    cy = pcbnew.PCB_SHAPE(fp)
    cy.SetShape(pcbnew.SHAPE_T_POLY)
    cy.SetPolyPoints([VECTOR2I(mm(px), mm(py)) for px, py in pts])
    cy.SetLayer(pcbnew.F_CrtYd); cy.SetWidth(mm(0.05)); cy.SetFilled(False)
    fp.Add(cy)
    rect(pcbnew.Dwgs_User, SWITCH["plate_opening"] / 2, 0.1)   # plate opening, drawing only
    return fp


# ---------------------------------------------------------------- BOARD OUTLINE
def edge_line(x1, y1, x2, y2):
    s = pcbnew.PCB_SHAPE(board)
    s.SetShape(pcbnew.SHAPE_T_SEGMENT)
    s.SetStart(VECTOR2I(mm(x1), mm(y1)))
    s.SetEnd(VECTOR2I(mm(x2), mm(y2)))
    s.SetLayer(pcbnew.Edge_Cuts)
    s.SetWidth(mm(0.1))
    board.Add(s)


x0, y0, x1, y1 = BX0, BY0, BX0 + BOARD_W, BY0 + BOARD_H
edge_line(x0, y0, x1, y0); edge_line(x1, y0, x1, y1)
edge_line(x1, y1, x0, y1); edge_line(x0, y1, x0, y0)

# ---------------------------------------------------------------- PER-KEY
mux_of = {}
for i, key in enumerate(KEYS):
    kid = key["id"]
    n = i + 1
    mux, ch = divmod(i, 16)
    mux_of[kid] = (mux, ch)
    rot = key["rot"]
    sw = switch_placeholder("SW%d" % n, kid)
    place(sw, key["x"], key["y"], rot, "F")
    # sensor
    sx, sy = local(key, *SENSOR_OFFSET)
    u = load("Package_TO_SOT_SMD", "SOT-23")
    place(u, sx, sy, rot, SENSOR_SIDE, "U%d" % n, "TMR2617S-AAC(%s)" % kid, True)
    for pad, f in SENSOR_PINS.items():
        conn(u, pad, {"OUT": "RAW_%s" % kid}.get(f, f))
    # passives: decoupling, series R, filter C
    for name, dx in PASSIVE_DX.items():
        px, py = local(key, SENSOR_OFFSET[0] + dx, SENSOR_OFFSET[1] + PASSIVE_ROW_DY)
        if name == "Rflt":
            fp = load("Resistor_SMD", "R_0402_1005Metric")
            place(fp, px, py, rot + 90, SENSOR_SIDE, "R%d" % n, "2.2k", True)
            conn(fp, "1", "RAW_%s" % kid); conn(fp, "2", "SENSE_%s" % kid)
        else:
            fp = load("Capacitor_SMD", "C_0402_1005Metric")
            if name == "Cdec":
                place(fp, px, py, rot + 90, SENSOR_SIDE, "C%d" % n, "100n", True)
                conn(fp, "1", "+3V3A"); conn(fp, "2", "GND")
            else:
                place(fp, px, py, rot + 90, SENSOR_SIDE, "C%d" % (100 + n), "4.7n", True)
                conn(fp, "1", "SENSE_%s" % kid); conn(fp, "2", "GND")

    # LED (top, rotates with key) + series resistor (bottom, far end of the passive row)
    lxw, lyw = local(key, *LED_OFFSET)
    led = load("LED_SMD", "LED_0603_1608Metric")
    place(led, lxw, lyw, rot, "F", "D%d" % n, "white 0603", True)
    conn(led, "2", "LEDA_%s" % kid); conn(led, "1", "GND")
    rx, ry = local(key, SENSOR_OFFSET[0] + LED_R_DX, SENSOR_OFFSET[1] + PASSIVE_ROW_DY)
    rl = load("Resistor_SMD", "R_0402_1005Metric")
    place(rl, rx, ry, rot + 90, "B", "R%d" % (100 + n), LED_R_VALUE, True)
    conn(rl, "1", "LED_5V"); conn(rl, "2", "LEDA_%s" % kid)
    if not LED_POPULATED:
        for f_ in (led, rl):
            f_.SetDNP(True); f_.SetExcludedFromBOM(True)

# ---------------------------------------------------------------- MUXES
for m, (mx, my) in enumerate(MUX_POS):
    fp = load("Package_SO", "SOIC-24W_7.5x15.4mm_P1.27mm")
    place(fp, mx, my, 90, "B", "U%d" % (201 + m), "CD74HC4067M")
    for pad, f in MUX_PINS.items():
        if f.startswith("Y"):
            ch = int(f[1:])
            idx = m * 16 + ch
            if idx < 76:
                conn(fp, pad, "SENSE_%s" % KEYS[idx]["id"])
        elif f == "Z":
            conn(fp, pad, "MUX%d_OUT" % m)
        elif f in ("S0", "S1", "S2", "S3"):
            conn(fp, pad, "MUX_" + f)
        elif f == "E":
            conn(fp, pad, "GND")           # EN tied low
        elif f == "GND":
            conn(fp, pad, "GND")
        elif f == "VCC":
            conn(fp, pad, "+3V3A")
    c = load("Capacitor_SMD", "C_0402_1005Metric")
    place(c, mx, my + 6.6, 0, "B", "C%d" % (201 + m), "100n")
    conn(c, "1", "+3V3A"); conn(c, "2", "GND")

# ---------------------------------------------------------------- MCU
if MCU_PACKAGE == "LQFP144":
    fp = load("Package_QFP", "LQFP-144_20x20mm_P0.5mm"); pins = MCU_PINS_LQFP144
    val = "STM32F723ZET6"
else:
    fp = load("Package_QFP", "LQFP-100_14x14mm_P0.5mm"); pins = MCU_PINS_LQFP100
    val = "STM32F723VET6"
place(fp, MCU_POS[0], MCU_POS[1], 0, "B", "U300", val, True)
for pad, nname in pins.items():
    conn(fp, pad, nname)
# crystal for the HS PHY: frequency/pins UNVERIFIED; nets not connected to MCU pads.
xt = load("Crystal", "Crystal_SMD_3225-4Pin_3.2x2.5mm")
place(xt, 5.0, 119.0 if False else 113.2, 90, "B", "Y1", "HSE (freq UNVERIFIED)")
conn(xt, "1", "HSE_IN"); conn(xt, "3", "HSE_OUT"); conn(xt, "2", "GND"); conn(xt, "4", "GND")

# ---------------------------------------------------------------- POWER (middle free zone)
ldo_d = load("Package_TO_SOT_SMD", "SOT-23-5")
place(ldo_d, 102.0, 88.0, 0, "B", "U301", "LDO 3V3 digital (part TBD)", True)
for pad, f in {"1": "VBUS", "2": "GND", "3": "VBUS", "5": "+3V3"}.items():
    conn(ldo_d, pad, f)
ldo_a = load("Package_TO_SOT_SMD", "SOT-23-5")
place(ldo_a, 114.0, 88.0, 0, "B", "U302", "LDO 3V3 analog low-noise (part TBD)", True)
for pad, f in {"1": "VBUS", "2": "GND", "3": "VBUS", "5": "+3V3A"}.items():
    conn(ldo_a, pad, f)
fb = load("Inductor_SMD", "L_0603_1608Metric")
place(fb, 108.0, 95.0, 0, "B", "FB1", "ferrite (TBD)")
conn(fb, "1", "+3V3"); conn(fb, "2", "+3V3A")
for k, (cx, cy, a, b) in enumerate([(102.0, 92.0, "VBUS", "GND"), (114.0, 92.0, "VBUS", "GND"),
                                    (98.0, 88.0, "+3V3", "GND"), (118.0, 88.0, "+3V3A", "GND")]):
    c = load("Capacitor_SMD", "C_0805_2012Metric")
    place(c, cx, cy, 0, "B", "C%d" % (301 + k), "10u")
    conn(c, "1", a); conn(c, "2", b)

# LED supply: one high-side P-MOSFET (SOT-23, part TBD; pin map G=1 S=2 D=3 is generic, UNVERIFIED).
# Gate pulled up to VBUS (LEDs off by default); firmware PWMs it with an OPEN-DRAIN GPIO pulling low
# (a 3.3 V push-pull GPIO could not turn a 5 V-source P-FET fully off). MCU pad not assigned.
q = load("Package_TO_SOT_SMD", "SOT-23")
place(q, 108.0, 87.0, 0, "B", "Q1", "P-MOSFET LED switch (part TBD)", True)
conn(q, "1", "LED_GATE"); conn(q, "2", "VBUS"); conn(q, "3", "LED_5V")
rg = load("Resistor_SMD", "R_0402_1005Metric")
place(rg, 108.0, 90.5, 0, "B", "R400", "100k gate pull-up", True)
rg_ = rg; conn(rg_, "1", "VBUS"); conn(rg_, "2", "LED_GATE")
cl = load("Capacitor_SMD", "C_0805_2012Metric")
place(cl, 108.0, 83.5, 0, "B", "C400", "4.7u LED_5V bulk (TBD)", True)
conn(cl, "1", "LED_5V"); conn(cl, "2", "GND")
if not LED_POPULATED:
    for f_ in (q, rg, cl):
        f_.SetDNP(True); f_.SetExcludedFromBOM(True)

# ---------------------------------------------------------------- USB-C (right edge, bottom side)
usb = load("Connector_USB", "USB_C_Receptacle_HRO_TYPE-C-31-M-12")
UX, UY = 230.0, 113.0
place(usb, UX, UY, 90, "B", "J1", "TYPE-C-31-M-12")
for pad in ("A4", "A9", "B4", "B9"):
    conn(usb, pad, "VBUS")
for pad in ("A1", "A12", "B1", "B12", "SH"):
    conn(usb, pad, "GND")
for pad in ("A6", "B6"):
    conn(usb, pad, "USB_DP")
for pad in ("A7", "B7"):
    conn(usb, pad, "USB_DM")
conn(usb, "A5", "CC1"); conn(usb, "B5", "CC2")
esd = load("Package_TO_SOT_SMD", "SOT-23-6")
place(esd, 216.0, 118.0, 0, "B", "U303", "USBLC6-2SC6", True)
for pad, f in {"1": "USB_DP", "6": "USB_DP", "3": "USB_DM", "4": "USB_DM",
               "2": "GND", "5": "VBUS"}.items():
    conn(esd, pad, f)
for k, cc in enumerate(("CC1", "CC2")):
    r = load("Resistor_SMD", "R_0402_1005Metric")
    place(r, 221.0 + 3.0 * k, 120.3, 0, "B", "R%d" % (301 + k), "5.1k", True)
    conn(r, "1", cc); conn(r, "2", "GND")

# ---------------------------------------------------------------- STANDOFF HOLES
for i, (hx, hy) in enumerate(STANDOFFS):
    fp = pcbnew.FOOTPRINT(board)
    fp.SetFPID(pcbnew.LIB_ID("steno_placeholder", "Standoff_M2.5"))
    fp.SetReference("H%d" % (i + 1)); fp.SetValue("standoff M2.5 (size TBD)")
    fp.Reference().SetVisible(False); fp.Value().SetVisible(False)
    pad = pcbnew.PAD(fp)
    pad.SetAttribute(pcbnew.PAD_ATTRIB_NPTH); pad.SetShape(pcbnew.PAD_SHAPE_CIRCLE)
    d = mm(STANDOFF_DRILL)
    pad.SetSize(VECTOR2I(d, d)); pad.SetDrillSize(VECTOR2I(d, d))
    fp.Add(pad)
    for layer in (pcbnew.F_CrtYd, pcbnew.B_CrtYd):
        c = pcbnew.PCB_SHAPE(fp)
        c.SetShape(pcbnew.SHAPE_T_CIRCLE)
        c.SetCenter(VECTOR2I(0, 0)); c.SetEnd(VECTOR2I(mm(2.0), 0))
        c.SetLayer(layer); c.SetWidth(mm(0.05))
        fp.Add(c)
    place(fp, hx, hy, 0, "F")

# ---------------------------------------------------------------- BOARD SETTINGS / SAVE
os.makedirs(os.path.join(OUT, "renders"), exist_ok=True)
ds = board.GetDesignSettings()
ds.SetBoardThickness(mm(1.6))
pcb_path = os.path.join(OUT, "steno.kicad_pcb")
board.Save(pcb_path)

# Black solder mask is a stackup property: patch the saved file (text) so it survives.
txt = open(pcb_path).read()
if '(color "Black")' not in txt:
    # KiCad writes stackup only if set; add a minimal one
    stackup = ('(stackup (layer "F.SilkS" (type "Top Silk Screen") (color "White"))'
               ' (layer "F.Paste" (type "Top Solder Paste"))'
               ' (layer "F.Mask" (type "Top Solder Mask") (color "Black") (thickness 0.01))'
               ' (layer "F.Cu" (type "copper") (thickness 0.035))'
               ' (layer "dielectric 1" (type "prepreg") (thickness 0.1) (material "FR4") (epsilon_r 4.4) (loss_tangent 0.02))'
               ' (layer "In1.Cu" (type "copper") (thickness 0.0175))'
               ' (layer "dielectric 2" (type "core") (thickness 1.24) (material "FR4") (epsilon_r 4.6) (loss_tangent 0.02))'
               ' (layer "In2.Cu" (type "copper") (thickness 0.0175))'
               ' (layer "dielectric 3" (type "prepreg") (thickness 0.1) (material "FR4") (epsilon_r 4.4) (loss_tangent 0.02))'
               ' (layer "B.Cu" (type "copper") (thickness 0.035))'
               ' (layer "B.Mask" (type "Bottom Solder Mask") (color "Black") (thickness 0.01))'
               ' (layer "B.Paste" (type "Bottom Solder Paste"))'
               ' (layer "B.SilkS" (type "Bottom Silk Screen") (color "White"))'
               ' (copper_finish "ENIG") (dielectric_constraints no))')
    import re
    if "(stackup" in txt:
        txt = re.sub(r"\(stackup.*?\n\t\t\)\n", stackup + "\n", txt, count=1, flags=re.S)
    else:
        txt = txt.replace("(setup", "(setup\n\t\t" + stackup, 1)
    open(pcb_path, "w").write(txt)

pro = {
    "meta": {"filename": "steno.kicad_pro", "version": 3},
    "net_settings": {
        "classes": [
            {"name": "Default", "clearance": 0.127, "track_width": 0.127, "via_diameter": 0.5,
             "via_drill": 0.25, "diff_pair_width": 0.2, "diff_pair_gap": 0.15},
            {"name": "USB_HS", "clearance": 0.15, "track_width": 0.2, "via_diameter": 0.5,
             "via_drill": 0.25, "diff_pair_width": 0.2, "diff_pair_gap": 0.15,
             "_note": "width/gap PLACEHOLDER: set from the JLC impedance tool for 90 ohm"},
        ],
        "meta": {"version": 3},
        "netclass_patterns": [{"netclass": "USB_HS", "pattern": "USB_D*"}],
    },
}
json.dump(pro, open(os.path.join(OUT, "steno.kicad_pro"), "w"), indent=2)

with open(os.path.join(OUT, "netlist.md"), "w") as f:
    f.write("# Netlist (generated by tools/generate.py)\n\n"
            "No schematic was generated. This file documents connectivity so a schematic can be drawn "
            "later. Pin functions marked in generate.py as UNVERIFIED (sensor, mux, MCU) are from "
            "memory, not datasheets.\n\n")
    f.write("Per-key sensor nets: `RAW_<id>` (sensor OUT) -> series R -> `SENSE_<id>` (filter C to GND) -> mux input.\n\n")
    f.write("LEDs: `LED_5V` (VBUS -> P-FET Q1 source/drain, gate `LED_GATE` pulled up to VBUS by R400, MCU pad not assigned) "
            "-> 0402 R per key -> `LEDA_<id>` -> LED anode (D<n> pad 2), cathode (pad 1) to GND. LED_POPULATED=%s.\n\n" % LED_POPULATED)
    f.write("Mux map (key index in sorted layout order -> mux/channel): mux = i // 16, channel = i % 16.\n\n")
    f.write("| net | pins |\n|---|---|\n")
    for n_, pins_ in sorted(netlist.items()):
        if n_.startswith(("RAW_", "SENSE_")) and len(netlist) > 0 and n_.startswith("RAW_"):
            continue
        f.write("| %s | %s |\n" % (n_, ", ".join(pins_)))
print("wrote", pcb_path, "keys", len(KEYS), "nets", len(nets))
