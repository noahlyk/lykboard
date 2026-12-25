#!/usr/bin/env python3
"""Regenerate the KiCad project from layout.json.  Run with the system python
(needs the KiCad `pcbnew` module):

    python3 tools/generate.py

Writes into kicad/: steno.kicad_pcb (placed, planes filled, not routed), steno.kicad_pro,
steno.kicad_dru, steno.kicad_sch + steno.kicad_sym (via tools/schematic.py), the project
footprint library steno_fp.pretty with fp-lib-table / sym-lib-table, netlist.md, bom.csv
(hand-assembly BOM) and libhmk-analog.json (the mux table for the firmware, libhmk layout + ADC channels).
Env overrides for experiments only: COPPER_LAYERS=2, STENO_OUT=<dir>, STENO_SENSOR=<preset>,
STENO_THICKNESS=<1.2|1.6>.

Deterministic: same layout.json + same parameters => same placement and nets
(KiCad assigns fresh UUIDs on save, so file bytes differ run to run).
Everything marked PLACEHOLDER / UNVERIFIED is a guess to be replaced when the
real datasheet or drawing is known.  Sources for VERIFIED facts are in the comments
and in pcb/README.md section 5.
"""
import json, math, os, re, sys
import pcbnew
from pcbnew import FromMM as mm, VECTOR2I

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
OUT = os.environ.get("STENO_OUT", os.path.join(ROOT, "kicad"))   # override only for experiments
FPLIB = "/usr/share/kicad/footprints"
sys.path.insert(0, HERE)
import schematic  # noqa: E402
import underkeys as UK  # noqa: E402            (switch orientation: UK.sensor_rot(key))
from footprints import WSON_FP, WSON_FP_NAME, drop_pin1_triangle, wson_hand_solder  # noqa: E402
import led_chain as LC  # noqa: E402             (LED chain order and the keys without an LED)
import led_sites as LS  # noqa: E402             (LED site geometry)

# ================================================================ LAYOUT (pitch, keycap, key area)
# Everything in the key area and every strip position tied to a key column derives from layout.json (pitch and
# keycap; 18.0 / 17 mm until 3bd5aba): col(i) is the x of key column i (1..13).  A pitch change is a regenerate plus
# `python3 tools/standoffs_for_pitch.py` (rewrites the literal STANDOFFS below) and a re-route.
layout = json.load(open(os.path.join(ROOT, "layout.json")))
PITCH, KEYCAP = layout["pitch"], layout["keycap"]
KA_W, KA_H = layout["keyArea"]["width"], layout["keyArea"]["height"]
COL_X = sorted({k["x"] for k in layout["keys"] if not k["rot"]})
assert len(COL_X) == 13 and all(abs(b - a - PITCH) < 1e-6 for a, b in zip(COL_X, COL_X[1:])), COL_X


def col(i):
    """x of key column i (1-based)"""
    return COL_X[i - 1]


# ================================================================ PARAMETERS
# --- BOARD SHAPE (each value lives here and nowhere else; plate.py reads RIM too) ---
# The outline is a true offset of the key silhouette on every side (board_outline()): every point of the edge is
# RIM + (PITCH - KEYCAP) / 2 from the nearest keycap (the caps with the 1 mm gaps between neighbours filled, thumbs
# tilted with their keys; convex corners are arcs of that radius round the cap corners), concave corners filleted
# with EDGE_FILLET.  The pockets beside the thumb pairs are filled (hull of the neighbouring caps, phase 4h: the
# user does not want cut-outs there); the V between the two middle thumbs stays.  The back edge is straight and the
# back corners square, RIM behind the row-1 caps like the other sides.  All electronics are on the underside, between
# the key sensors (tools/place_electronics.py); only the USB-C sits on the back edge.
CASE_GAP = 0.3                   # mm between the PCB edge and the inner wall of the case
CASE_WALL = 2.0                  # mm case wall (user: as thin as is still sensible); the plate's outer edge is the case's
                                 # outer edge: PCB outline grown by CASE_GAP + CASE_WALL
EDGE_FILLET = 1.0                # mm radius of the concave (inside) corners of the outline, for the router bit
RIM = 2.0                        # mm of board beyond the key cells on every side, the back too (user: "as thin as
                                 # possible and uniform all around"; the minimum is the 0.8 mm GND ring + 0.5 mm
                                 # copper-to-edge + a 0.7 mm gap to the outermost bottom part)
BACK_DEPTH = 2.0                 # back board edge: RIM behind the key-area top line (y 0); a literal (check_standoffs.py reads it); == RIM, asserted
assert BACK_DEPTH == RIM
USB_X = 115.74                    # key-area x of the USB-C centre on the back edge: in line with the middle gap of the thumb keys ((T2.x + T3.x) / 2, half a key pitch left of the board centre)
BX0, BY0 = 40.0, 40.0            # board top-left in KiCad sheet coordinates (any value)

# --- STACKUP (single parameters) ---
BOARD_THICKNESS = float(os.environ.get("STENO_THICKNESS", "1.2"))   # 1.2 default, 1.6 allowed
SURFACE_FINISH = "ENIG"          # "ENIG" default, "HASL" allowed (text in the stackup / fab notes)
MASK_COLOUR = "Black"            # solder mask colour written to the stackup (and the renders)

# --- PLACEHOLDER: switch footprint. TODO: the real Gateron LP Magnetic Jade
# --- drawing is NOT known (the research notes, section 1). Replace in this one place.
SWITCH = dict(
    plate_opening=14.0,          # mm square plate cut-out (research notes, secondary source)
    mount_positions=[(-5.075, 0.0), (5.075, 0.0)],  # REAL (Gateron spec sheet KS-33CF10B030NW-D272 v2, 2024-08-08, "Layout of PCB"):
                                 # two 1.70 +-0.05 mm holes 10.15 mm apart
    mount_drill=1.7,             # REAL NPTH drill (1.70 +-0.05)
    centre_drill=5.2,            # REAL: the 5.20 mm hole for the stem post at the switch centre (NPTH)
    courtyard=14.8,              # mm square keep-out (F.CrtYd), PLACEHOLDER body size; the PITCH - 14 mm webs between
                                 # key openings (M2 standoff holes) must stay clear of it
)
# --- PLACEHOLDER: sensor offset from the switch centre, key-local (x right, y down,
# --- rotates with the key). TODO: real value from the magnet position.
SENSOR_OFFSET = (0.0, 4.3)       # REAL (Gateron drawing): the Hall sensor window is 4.30 mm from the switch centre, toward the
                                 # logo side (key-local +y with the switch in its normal orientation), keep-out ~3.7 x 2.1 mm
SENSOR_SIDE = "B"                # sensor + passives on the bottom; switch on top
# per-key passives, key-local offsets from the sensor (bottom side), PLACEHOLDER spacing.
# Order (left to right) Cflt, Rflt, Cdec: chosen for routing (tools/route.py) so the local nets
# need no crossings: the sensor's VCC pin (bottom-left) runs straight to Cdec under it, VOUT
# (top-left) goes round the west side to Rflt, and the filtered SENSE node (Rflt and Cflt bottom
# pads) sits at the bottom-left edge of the row, next to the column gap the sense line leaves by.
PASSIVE_ROW_DY = 0.0              # the passives sit in ONE horizontal row with the sensor (phase 4h; a block beside it ate the
                                 # band between the key rows that the muxes need)
PASSIVE_DX = {"Cdec": 4.0, "Rflt": -4.0, "Cflt": -7.5}
CFLT_VALUE = "22n"               # per-key filter cap, X7R 0805 (pcb/README.md 5.2 / HISTORY.md 3: C0G 0805 is not
                                 # stocked at LCSC; X7R is fine behind 2.2 k, charge sharing ~0.2 %)
RFLT_VALUE = "2.2k"

# --- SENSOR: one selectable preset.  All presets are SOT-23-3 with pin 1 supply, 2 OUT, 3 GND
# (the same footprint and pad numbering), so only value, supplier number, BOM text and the
# schematic pin names change.  Datasheet facts and their pages are in pcb/README.md 5.3.
SENSOR_PRESETS = {
    "SC4702SO": dict(
        value="SC4702SO-N-TR", lcsc="C52993621", supply_pin="VDD",
        note="Semiment linear Hall, 2.0 mV/G at 3.3 V, +-725 G; pins p.3 Fig.2 (1 VDD, 2 OUT, 3 GND)",
        icc_typ_mA=0.7, icc_max_mA=None,                 # datasheet gives no maximum
    ),
    "AH49HSC": dict(
        value="AH49HSC", lcsc="C510723", supply_pin="VCC",
        note="PJSEMI linear Hall, 0.33 mV/G, +-3000 G (fallback: never clips, low resolution); "
             "pins p.2 (1 VCC, 2 OUT, 3 GND)",
        icc_typ_mA=2.0, icc_max_mA=3.2,
    ),
}
SENSOR = os.environ.get("STENO_SENSOR", "SC4702SO")      # <- the single sensor parameter
assert SENSOR in SENSOR_PRESETS, SENSOR
SENSOR_PART = SENSOR_PRESETS[SENSOR]
SENSOR_PINS = {"1": "+3V3S", "2": "OUT", "3": "GND"}     # pad -> net (all presets)

# --- Board stackup.  COPPER_LAYERS = 2 is the default (cost): top = switches plus a solid GND pour,
# everything else on the bottom.  4 still works (selectable): In1 and In2 solid GND, F.Cu +3V3A pour
# in the key area, USB pair as a microstrip over In2.
#   2 layers: FR4 core (JLC 2-layer dielectric constant 4.5, jlcpcb.com/capabilities/pcb-capabilities),
#             1 oz copper both sides; core = thickness - 2 x 35 um.
#   4 layers: JLCPCB impedance stackups, 1 oz outer / 0.5 oz inner, from JLC's impedance-template API
#             as mirrored by github.com/gsuberland/jlcpcb_autogenerated_stackups (normalised_json,
#             third party, "not manually tested"; confirm on JLC's order page):
#       1.2 mm = JLC04121H-7628: 7628 prepreg 0.2104 (er 4.4), core 0.6 (er 4.36)
#       1.6 mm = JLC04161H-7628: 7628 prepreg 0.2104 (er 4.4), core 1.065 (er 4.43)
# The sensors sit on the bottom, so the PCB is part of the magnet-to-sensor gap (pcb/README.md 5.5).
COPPER_LAYERS = int(os.environ.get("COPPER_LAYERS", "4"))       # <- default 4 (electronics under the keys), 2 not routable
CORE = {1.2: (0.6, 4.36), 1.6: (1.065, 4.43)}                    # 4-layer cores
assert BOARD_THICKNESS in CORE, "BOARD_THICKNESS must be 1.2 or 1.6"
assert SURFACE_FINISH in ("ENIG", "HASL"), SURFACE_FINISH
assert COPPER_LAYERS in (2, 4)
if COPPER_LAYERS == 4:
    STACKUP = [  # (name, type, thickness mm, material, epsilon_r)
        ("F.Cu", "copper", 0.035, None, None),
        ("dielectric 1", "prepreg", 0.2104, "7628", 4.4),
        ("In1.Cu", "copper", 0.0152, None, None),
        ("dielectric 2", "core", CORE[BOARD_THICKNESS][0], "FR4 core", CORE[BOARD_THICKNESS][1]),
        ("In2.Cu", "copper", 0.0152, None, None),
        ("dielectric 3", "prepreg", 0.2104, "7628", 4.4),
        ("B.Cu", "copper", 0.035, None, None),
    ]
else:
    STACKUP = [("F.Cu", "copper", 0.035, None, None),
               ("dielectric 1", "core", round(BOARD_THICKNESS - 0.07, 4), "FR4", 4.5),
               ("B.Cu", "copper", 0.035, None, None)]
MASK_THICKNESS, MASK_ER = 0.01524, 3.8
# USB HS pair, width/gap for 90 ohm differential from tools/diffpair.py (2D field solve) for THIS
# stackup; cached in tools/usb_pair.json, re-solved on a cache miss (minutes).
#   4 layers: edge-coupled microstrip on B.Cu over In2 (7628 prepreg).  1.2 and 1.6 mm share the
#             same outer prepreg, so they give the same width.
#   2 layers: coplanar waveguide with ground on the same layer (B.Cu GND pour USB_CPW_GAP away on
#             both sides of the pair) and the F.Cu GND pour underneath through the full core, which
#             depends on the board thickness, so 1.2 and 1.6 mm differ.
# JLC offers impedance control only on 4+ layers, so on 2 layers the value is a calculation, not a
# fab-guaranteed one (pcb/README.md 5.5, pcb/HISTORY.md 3).
USB_PAIR_GAP = 0.15 if COPPER_LAYERS == 4 else 0.20
USB_CPW_GAP = None if COPPER_LAYERS == 4 else 0.20
import diffpair  # noqa: E402
USB_PAIR_WIDTH, USB_PAIR_ZDIFF = diffpair.pair_for(
    "%d-layer %.1f mm" % (COPPER_LAYERS, BOARD_THICKNESS), USB_PAIR_GAP, STACKUP[1][2], STACKUP[0][2],
    STACKUP[1][4], MASK_THICKNESS, cpw=USB_CPW_GAP)

STANDOFF_DRILL = 2.2             # M2 clearance hole.  The web between key openings is PITCH - 14 mm (was 4 at
                                 # 18 mm pitch); an M2.5 (2.7 mm) hole would leave (PITCH - 16.7) / 2 of plate each side.
# Standoff / support holes (16, M2), key-area mm, in the free webs between the key openings (or in
# the free band between the key area and the back strip, or in the rim): clear of sensors, passives,
# switch holes, strip parts and the plate cut-outs.  Literal numbers (plate.py and check_standoffs.py read them
# with `ast`), re-derived for the current pitch from the 18 mm set by
# tools/standoffs_for_pitch.py: grid holes at (column x - 2, row boundary
# k * PITCH), pocket / thumb holes checked against tools/check_standoffs.py --suggest; check_standoffs.py
# re-verifies the list (web, parts, edge, nearest-neighbour spacing <= 50 mm, key reach <= 36 mm) on the
# generated board and plate.py cross-checks it against the plate.
STANDOFFS = [(77.000, 9.500), (135.000, 9.500), (154.500, 9.500), (231.500, 9.500),
             (9.500, 19.500), (183.500, 19.500), (38.500, 48.000), (77.000, 48.000),
             (96.500, 48.000), (135.000, 48.000), (231.500, 48.000), (9.500, 77.000),
             (183.500, 77.000), (77.000, 87.000), (135.000, 87.000), (9.500, 96.500),
             (48.000, 96.500), (241.000, 96.500), (212.000, 106.000), (96.000, 108.000), (135.500, 108.000),
             (115.500, 9.500)]   # H22 beside the USB-C (mirrors H2: the connector sits between two holes ~13 mm either side); thumb area: one hole in the gap T1/T2 and one in T3/T4, hidden under the caps like the rest (hand-set; the others come from tools/place_standoffs.py)

# --- MCU: ST STM32F723VET6 (LQFP100 14 x 14 mm, 0.5 mm), chosen for Rust firmware (embassy-stm32
# supports the F723 and its on-chip USB HS PHY; ../firmware/rust-feasibility.md).  The OTG_HS core
# runs on the internal UTMI HS PHY on PB14/PB15: ULPI is NOT used.
# Pin numbers VERIFIED against ST DS11853 Rev 7 (Nov 2020): Figure 17 "STM32F723xx LQFP100 pinout"
# (p.52) and Table 10 "pin and ball definition", STM32F723xx LQFP100 column (pp.62-82); both agree
# on all 100 pins (checked by script, pcb/README.md 5.1).  ADC channel numbers: Table 10
# "Additional functions" (pp.65-69).  HS PHY: section 3.14 (p.30), Figure 29 (p.103), Tables 48-51
# (pp.142-143).
MCU_PART = "STM32F723VET6"
MCU_FOOTPRINT = ("Package_QFP", "LQFP-100_14x14mm_P0.5mm")
HEXT_FREQ = "25 MHz"             # HS PHY PLL1 input must be 12, 12.5, 16, 24 or 25 MHz (DS Table 48, p.142);
                                 # HSE crystal range 4-26 MHz (Table 40, p.133).  25 MHz -> PLLM 25, N 432,
                                 # P 2 = 216 MHz, Q 9 = 48 MHz.
# pad -> (pin name, net).  10 mux outputs on ADC pins spread over the 3 ADCs (4 / 3 / 3, so one select
# state converts 4 channels in parallel, pcb/README.md 5.2).  ADC3 only reaches PA0-PA3 / PC0-PC3
# on this package.  The 6 left muxes enter the MCU's south side (pins 30-35, order fixed by the F.Cu bus in
# tools/route.py: mux 0 -> the easternmost pin), the 4 right muxes its east side (PA0-PA3, pins 22-25).
MUX_INPUT_PINS = [("22", "PA0-WKUP"), ("23", "PA1"), ("24", "PA2"), ("25", "PA3"),
                  ("30", "PA6"), ("31", "PA7"), ("32", "PC4"), ("33", "PC5"), ("34", "PB0"), ("35", "PB1")]
# (phase 4h: PA0-PA3 on the MCU's west side, the other six on its north side; PC0-PC3 are NOT used: the VDDA / VREF+
# decoupling caps sit right in front of them)
MUX_INPUT_ADC = ["ADC1_IN0", "ADC3_IN1", "ADC3_IN2", "ADC3_IN3", "ADC1_IN6", "ADC1_IN7", "ADC2_IN14", "ADC2_IN15",
                 "ADC1_IN8", "ADC2_IN9"]      # ADC1 4 (PA0, PA6, PA7, PB0), ADC2 3 (PC4, PC5, PB1), ADC3 3 (PA1-PA3): 4 / 3 / 3
MUX_SELECT_PINS = [("37", "PE7"), ("38", "PE8"), ("39", "PE9")]     # A, B, C (S0 = LSB): one port, one BSRR write
MCU_PINS = {
    "11": ("VDD", "+3V3"), "27": ("VDD", "+3V3"), "50": ("VDD", "+3V3"), "75": ("VDD", "+3V3"),
    "100": ("VDD", "+3V3"),
    "10": ("VSS", "GND"), "26": ("VSS", "GND"), "49": ("VSS", "GND"), "74": ("VSS", "GND"), "99": ("VSS", "GND"),
    "6": ("VBAT", "+3V3"),                       # no battery: VBAT to VDD (DS 3.19, p.37)
    "21": ("VDDA", "+3V3A"), "20": ("VREF+", "+3V3A"), "19": ("VSSA", "GND"),   # ADC ref = sensor supply
    "48": ("VCAP_1", "VCAP1"), "73": ("VCAP_2", "VCAP2"),   # 2 x 2.2 uF, ESR < 2 ohm (DS 3.16, p.32)
    "12": ("PH0-OSC_IN", "HSE_IN"), "13": ("PH1-OSC_OUT", "HSE_OUT"),
    "14": ("NRST", "NRST"), "94": ("BOOT0", "BOOT0"),
    # USB HS on the internal PHY: PB14 = OTG_HS_DM, PB15 = OTG_HS_DP (Table 10 p.73, "Additional
    # functions" on the F723 LQFP100 rows); REXT 3.0 k 1 % to GND (Table 51 p.143: "required if using
    # USB HS PHY"); VDD12OTGHS = PHY regulator output, 2.2 uF (3.14 p.30, Table 50: 1.1-3.3 uF);
    # VDDPHYHS (LQFP100 only) supplies the PHY and PB14/PB15, 3.0-3.6 V when used (Table 16 p.105).
    "53": ("OTG_HS_REXT", "USB_REXT"), "54": ("VDDPHYHS", "+3V3"), "55": ("VDD12OTGHS", "VDD12OTGHS"),
    "56": ("PB14/OTG_HS_DM", "USB_DM"), "57": ("PB15/OTG_HS_DP", "USB_DP"),
    "72": ("PA13/SWDIO", "SWDIO"), "76": ("PA14/SWCLK", "SWCLK"),
    "68": ("PA9", "UART_TX"), "69": ("PA10", "UART_RX"),     # USART1 TX / RX: console + ROM UART recovery
    "70": ("PA11/OTG_FS_DM", "USB_FS_DM"), "71": ("PA12/OTG_FS_DP", "USB_FS_DP"),   # full speed: the chip's ROM USB DFU loader listens ONLY here (first flash with a USB cable on the pads)
    "40": ("PE10", "SCAN_STROBE"),  # spare GPIO to a test pad: scope the scan rate
    # Rev B: link to the ESP32-S3 brain (pcb/brain-pins.md): SPI and UART on the MCU's south edge (pins 77-80, 86-87),
    # IRQs / EN / BOOT on its east edge (59-62); both face the brain.  SPI3 (AF6, APB1 54 MHz -> 27 MHz SCK) because its DMA is on DMA1 (RX stream 0 ch 0,
    # TX stream 7 ch 0), clear of the ADCs' DMA2 streams 0 / 2 / 4; SPI1's RX can only use DMA2 streams 0 or 2 (both ADC).
    # USART2 PD5 / PD6 (AF7, DMA1 streams 6 / 5 ch 4) to the brain's UART0 for the ROM-loader recovery.
    # (stm32-metapac 21 STM32F723VE data: AF numbers and DMA request mapping.)
    "77": ("PA15", "BRAIN_CS"), "78": ("PC10", "BRAIN_SCK"), "79": ("PC11", "BRAIN_MISO"), "80": ("PC12", "BRAIN_MOSI"),
    "59": ("PD12", "BRAIN_IRQ"),    # brain -> F723 "data ready", EXTI12 (EXTI15_10 vector); east side, facing the brain
    "60": ("PD13", "HOST_IRQ"),     # F723 -> brain
    "61": ("PD14", "BRAIN_EN"),     # brain CHIP_PU (R400 100 k pull-down holds the brain in reset)
    "62": ("PD15", "BRAIN_BOOT"),   # brain GPIO0 strap (10 k pull-up; low at EN release = ROM download mode)
    # LED supply control (docs/leds.md): PB5 = SPI1_MOSI (AF5; SPI1 TX DMA = DMA2 stream 3 or 5, the ADCs use 0 / 2 / 4) drives the LED chain through
    # a 74AHCT1G125 level shifter; PB8 (pin 95, the old LED gate; firmware agent's choice) enables the LED supply (100 k pull-down: off at reset and in suspend); PE13 (north edge, facing the switch; PB7 before rev C) reads the load switch's FAULT
    # (open drain, active low: enable the internal pull-up).  Pins 89-95 are the south edge, facing the free strip under the thumb keys.
    "91": ("PB5", "LED_DATA3V3"), "95": ("PB8", "LED_EN"), "43": ("PE13", "LED_FAULT"),
    # Rev C wireless (docs/wireless.md section 9).  Radio module: UART8 on PE0 / PE1 (AF8), SWD bit-banged on PD4 / PD3.
    # The south edge faces the module and has room to leave the chip (PE2-PE6, the first choice, are boxed in by C321 and
    # the +3V3 run).
    "97": ("PE0", "RADIO_TXD"), "98": ("PE1", "RADIO_RXD"),   # UART8 RX / TX (names are the module's side)
    "96": ("PB9", "RADIO_IRQ"), "92": ("PB6", "RADIO_WAKE"), "88": ("PD7", "RADIO_RST"),
    "85": ("PD4", "RADIO_SWDIO"), "84": ("PD3", "RADIO_SWCLK"),
    # power: switch sense, charger status, cell voltage, sensor-rail gate (the charger input is fixed at 500 mA by
    # its EN pins, no CC sensing); pins picked by what routes
    "7": ("PC13", "PWR_SENSE"), "29": ("PA5", "VBAT_SENSE"),
    "47": ("PB11", "SENS_OFF"),
    "44": ("PE14", "PGOOD_N"), "17": ("PC2", "CHG_N"),
    "86": ("PD5", "BRAIN_RXD"),     # USART2 TX -> brain U0RXD
    "87": ("PD6", "BRAIN_TXD"),     # USART2 RX <- brain U0TXD
}
for m, (pad, name) in enumerate(MUX_INPUT_PINS):
    MCU_PINS[pad] = (name, "MUX%d_OUT" % m)
for s, (pad, name) in enumerate(MUX_SELECT_PINS):
    MCU_PINS[pad] = (name, "MUX_S%d" % s)
# All 100 pin names (DS11853 Figure 17 = Table 10), for the schematic symbol and no-connect flags.
MCU_PIN_NAMES = dict(enumerate((
    "PE2 PE3 PE4 PE5 PE6 VBAT PC13 PC14-OSC32_IN PC15-OSC32_OUT VSS VDD PH0-OSC_IN PH1-OSC_OUT NRST "
    "PC0 PC1 PC2 PC3 VSSA VREF+ VDDA PA0-WKUP PA1 PA2 PA3 "
    "VSS VDD PA4 PA5 PA6 PA7 PC4 PC5 PB0 PB1 PB2 PE7 PE8 PE9 PE10 PE11 PE12 PE13 PE14 PE15 PB10 PB11 "
    "VCAP_1 VSS VDD "
    "PB12 PB13 OTG_HS_REXT VDDPHYHS VDD12OTGHS PB14/OTG_HS_DM PB15/OTG_HS_DP PD11 PD12 PD13 PD14 PD15 "
    "PC6 PC7 PC8 PC9 PA8 PA9 PA10 PA11/OTG_FS_DM PA12/OTG_FS_DP PA13/SWDIO VCAP_2 VSS VDD "
    "PA14/SWCLK PA15 PC10 PC11 PC12 PD0 PD1 PD2 PD3 PD4 PD5 PD6 PD7 PB3 PB4 PB5 PB6 PB7 BOOT0 PB8 PB9 "
    "PE0 PE1 VSS VDD").split(), start=1))
assert len(MCU_PIN_NAMES) == 100
for _pad, (_name, _) in MCU_PINS.items():              # the net table and the pin list must agree
    assert MCU_PIN_NAMES[int(_pad)] == _name, (_pad, _name, MCU_PIN_NAMES[int(_pad)])

# --- Muxes: 10 x SN74LV4051A (8:1) in SOIC-16 (SN74LV4051ADR, LCSC C128414), 3 shared select
# lines, as an open-source reference design does (TSSOP).  8 select steps instead of 16 keeps a full scan under
# 125 us (pcb/README.md 5.2).  SOIC for hand soldering; same pinout in all packages.
# Pinout VERIFIED: TI SN74LV4051A datasheet SCLS428K (Sep 2024), Figure 4-1 / Table 4-1.
MUX_PART = "SN74LV4051APWR"
MUX_FOOTPRINT = ("Package_SO", "TSSOP-16_4.4x5mm_P0.65mm")
MUX_PINS = {"13": "Y0", "14": "Y1", "15": "Y2", "12": "Y3", "1": "Y4", "5": "Y5", "2": "Y6",
            "4": "Y7", "3": "COM", "6": "INH", "7": "GND", "8": "GND", "11": "A", "10": "B",
            "9": "C", "16": "VCC"}
N_MUX, MUX_CH = 10, 8
# Mux sites, the MCU cluster position and the key -> mux assignment come from tools/place_electronics.py
# (placement.json): the muxes lie horizontally in the free bands between the key rows, every key on one of the 8
# channels of a mux within about 30 mm; mux index = ADC pin index (MUX_INPUT_PINS), R1C1 (bootloader key) on mux 0.
PLACEMENT = json.load(open(os.path.join(HERE, "placement.json")))
MUX_POS = [(m["x"], m["y"]) for m in PLACEMENT["mux"]]
KEY_MUX = PLACEMENT["key_mux"]                  # key id -> mux number
assert len(MUX_POS) == N_MUX and sorted(KEY_MUX.values()).count(0) <= MUX_CH
MUX_ROT = 0                                     # TSSOP long axis vertical: fits the 5.7 mm band between a key's LED cut-out and the next row's sensors (docs/leds.md 2.4)
MUX_CAP_DX, MUX_CAP_DY, MUX_CAP_ROT = 7.4, 0.0, 90   # 100 nF east of the mux, horizontal 0805

# --- Hand soldering: passives 0805 where there is room, 0603 around the MCU / USB connector.
C0603 = ("Capacitor_SMD", "C_0603_1608Metric")
R0603 = ("Resistor_SMD", "R_0603_1608Metric")
C0805 = ("Capacitor_SMD", "C_0805_2012Metric")
C0402 = ("Capacitor_SMD", "C_0402_1005Metric")       # rev B brain decoupling (placement.json brain.decap)
R0805 = ("Resistor_SMD", "R_0805_2012Metric")
MCU_TOE_EXTRA = 0.3              # LQFP pads lengthened outward by this much (mm) for drag soldering (0.3 is enough
                                 # for an iron tip; 0.5 cost 0.4 mm of strip depth)

# --- Placement (bottom side).  Coordinates are key-area mm; BY is the back board edge.
# The USB-C sits on the back edge at USB_X; the MCU cluster in the empty centre of row 6 (placement.json), turned
# 180 degrees (CLU_K = 2) from the original drawing: the USB HS pins face east, the ADC / select pins north.
BY = -BACK_DEPTH
MCU_POS = (PLACEMENT["mcu"]["x"], PLACEMENT["mcu"]["y"])
CLU_K = PLACEMENT["mcu"]["k"]
assert CLU_K in (0, 2)
CLU_S = 1 if CLU_K == 0 else -1                 # the cluster's offsets and part rotations turn with it
MCU_ROT = (180 + 180 * (CLU_K // 2)) % 360      # bottom side (flipped); the pin sides are asserted below
MCU_HALF = 9.07                         # LQFP-100 hand-solder courtyard half size incl. line (asserted after loading)
MCU_BODY_HALF, MCU_LEAD_HALF = 7.25, 6.4     # body 14 x 14 + 0.25; lead row half length 6.15 + 0.25
MCU_DX = MCU_POS[0] - USB_X
PLACEMENT_CLUSTER_REFS = {"U300", "Y1", "C327", "C328"}   # plus MCU_SUPPORT refs (added below)


def clu(dx, dy):
    """cluster offset (drawn for CLU_K = 0) -> key-area offset"""
    return CLU_S * dx, CLU_S * dy


def clu_rot(r):
    return (r + 180 * (CLU_K // 2)) % 360
# Parts around the MCU: (ref, value, footprint, nets, dx, dy, rot) with dx, dy relative to the
# MCU centre (key-area x right, y down).  MCU on the bottom at MCU_ROT: pins 1-25 east (y -6 .. +6: VBAT 6,
# VDD 11, crystal 12/13, NRST 14, VREF+/VDDA 20/21, PA0-PA3 22-25), 26-50 south (x +6 .. -6: VDD 27,
# ADC 28-35, selects 37-39, VCAP_1 48, VDD 50), 51-75 west (y +6 .. -6: REXT 53, VDDPHYHS 54,
# VDD12OTGHS 55, D- 56 / D+ 57, UART/FS 68-71, SWDIO 72, VCAP_2 73, VDD 75), 76-100 north (SWCLK 76,
# BOOT0 94, VDD 100).  The courtyard touches the strip front and sits 0.6 mm from the back edge, so
# nothing goes north or south of it: the parts sit in columns east (E1-E3) and west (W1-W2) of it.
# Values: DS11853 Figure 29 (p.103: 100 nF per VDD + one 4.7 uF on a VDD pin; VDDA 100 nF + 1 uF; VREF+
# 100 nF + 1 uF; VCAP_1/2 2.2 uF each; VDD12OTGHS 2.2 uF; REXT 3 kohm 1 %; VDDPHYHS treated like VDDUSB:
# 100 nF + 1 uF), Figure 47 (p.154: 100 nF on NRST close to the pin).
# (ref, value, footprint, nets, MCU pin it belongs to, distance outward from that pin): placed in this order by the free-spot
# search at the nearest free spot to that point, so the earlier ones sit closest (VCAP, VDD12, REXT, supply 100 nF first, the
# bulk and 1 uF parts after).  Fixed offsets until the 76-LED layout: the MCU now sits between four LED sites.
MCU_SUPPORT = [
    ("C316", "2.2u", C0603, [("1", "VCAP1"), ("2", "GND")], "48", 1.6),
    ("C315", "2.2u", C0603, [("1", "VCAP2"), ("2", "GND")], "73", 1.6),
    ("C314", "2.2u", C0603, [("1", "VDD12OTGHS"), ("2", "GND")], "55", (11.0, -5.6)),    # above the USB pair
    ("R330", "3k 0.1%", R0603, [("1", "USB_REXT"), ("2", "GND")], "53", (10.8, -7.4)),  # above C314: pins 53 and 55 do not cross
    ("C324", "100n", C0603, [("1", "+3V3A"), ("2", "GND")], "20", 1.6),
    ("C325", "100n", C0603, [("1", "+3V3A"), ("2", "GND")], "21", 1.6),
    ("C326", "100n", C0603, [("1", "NRST"), ("2", "GND")], "14", 1.6),
    ("C321", "100n", C0603, [("1", "+3V3"), ("2", "GND")], "8", 1.2),                  # between VBAT 6 and VDD 11
    ("C310", "100n", C0603, [("1", "+3V3"), ("2", "GND")], "75", 1.6),
    ("C313", "100n", C0603, [("1", "+3V3"), ("2", "GND")], "54", 1.6),
    ("C311", "100n", C0603, [("1", "+3V3"), ("2", "GND")], "50", 1.6),
    ("C322", "100n", C0603, [("1", "+3V3"), ("2", "GND")], "27", (-7.6, -8.6)),    # in the empty corner beside pins 26 / 27
    ("C320", "100n", C0603, [("1", "+3V3"), ("2", "GND")], "100", 1.6),
    ("C318", "1u", C0603, [("1", "+3V3A"), ("2", "GND")], "20", 3.0),
    ("C317", "1u", C0603, [("1", "+3V3A"), ("2", "GND")], "21", 3.0),
    ("C312", "1u", C0603, [("1", "+3V3"), ("2", "GND")], "54", 3.0),
    ("C319", "4.7u", C0603, [("1", "+3V3"), ("2", "GND")], "75", 3.0),
]
# 25 MHz crystal, 4-pad 3225: Yajingxin TAXM25M4RDBCCT2T (LCSC C403946; CL 10 pF, +-10 ppm, ESR 40 ohm on the listing
# (its datasheet says 30 max: the larger one is used), C0 3 pF max, 100 uW max; pads 1/3 = crystal, 2/4 = lid).
# Oscillator margin: crystal gm_crit = 4 ESR (2 pi f)^2 (C0 + CL)^2 = 4 x 40 x (2 pi 25 MHz)^2 x (13 pF)^2
# = 0.67 mA/V against Gm_crit_max 1 mA/V (DS11853 Table 40 p.133): 1.5x.  (The YL 3S25000068, C516567, ESR 30 ohm,
# 0.50 mA/V, had 0 stock on 2026-12-07.)
# Placement (review S3): right at PH0/PH1 (pins 12/13), north of the NRST cap: pin 12 climbs 2 mm into pad 1 (NW),
# pin 13 runs east under the crystal (between its pads and the NRST cap) into pad 3 (SE); each load cap sits
# against its crystal pad (C328 north of pad 1, C327 east of pad 3).  (Turned 90 degrees on the bottom side, pads
# 1/3 land on the other diagonal and the lines would cross.)  The
# pads are the datasheet land (1.4 x 1.2) lengthened 0.35 mm outward on both ends (XTAL_PAD_EXT) so an iron
# reaches them; KiCad's full _HandSoldering variant (2.1 x 1.8 pads) does not fit between pins 12-14 (NRST cap
# at pin 14) and the VDDA caps below.
XTAL_PAD_EXT = 0.35
XTAL_FP_NAME = "Crystal_SMD_3225-4Pin_3.2x2.5mm_ExtPads"
XTAL_REL = (11.92, -1.67, 0)           # centre (dx, dy) and rotation; pad 1 must end up north-west, pad 3 south-east
XTAL_CAP_REL = [(15.85, -0.82, 0), (11.42, -4.145, 0)]   # HSE_OUT (east of pad 3), HSE_IN (north of pad 1)
XTAL_CAP = "12p"   # CL 10 pF = 12 pF / 2 + ~4 pF pins + board (estimate; DS p.134 suggests 10 pF as a rough
                   # figure, which would leave nothing for the caps): tune 8-15 pF on the first board
# --- Power chain, bottom side, west of the USB-C: VBUS -> PTC -> TVS -> 1 uF -> LDO -> +3V3 -> ferrite
# (+0.47 ohm damping) -> +3V3A.  Positions are (dx from USB_X, dy from the back edge).
# LDO: Diodes AP2114H-3.3TRG1 (SOT-223, LCSC C150716), 1 A, 30 uVrms, stable with >= 4.7 uF ceramic.
# Pins VERIFIED in the AP2114 datasheet (BCD/Diodes, Rev 2.2 Jan 2013, "Pin Descriptions" p.3): SOT-223 (H)
# 1 GND, 2 VOUT (= tab), 3 VIN; no EN pin on SOT-223.  Abs max VIN 6.5 V; dropout 450 mV typ at 1 A (3.3 V).
# Heat (datasheet Rev 2.2 p.7: theta_JA 128 C/W "no heatsink", p.8: theta_JC 50.9 C/W; TJ 150 C, OTSD 160 C): at the
# planning load 333 mA, (5.25 - 3.3) x 0.333 = 0.65 W.  The tab sits on +3V3 copper (LDO_HEAT_B on B.Cu, 1.6 cm2 filled,
# under the solid F.Cu GND, which is the real heat sink through 1.1 mm of FR4; LDO_HEAT_F + 8 vias add < 0.5 C).
# tools/ldo_thermal.py (FD model, pcb/README.md 5.4, phase 4f in pcb/HISTORY.md): +46 C at 0.65 W (h 10), +51 C in a closed case (h 6),
# +27 C at the typical 0.39 W; +69-75 C if theta_JC 50.9 is junction-to-tab.  Not measured.
LDO_PART = "AP2114H-3.3TRG1"
LDO_FP = ("Package_TO_SOT_SMD", "SOT-223-3_TabPin2")
# +3V3 copper for the tab heat (review S4), relative to the tab pad centre, key-area mm.  B.Cu (polygon): from 1 mm
# in front of pins 1-3 to the sense-line band, east to mux 3's lanes, west to the column-4 +3V3A trunk (x None = trunk
# edge + zone clearance, computed in the zone code), plus a tongue in front of the band between that trunk and
# column 5's lanes (x <= -3.73, y <= 11.4; B.Cu there is free: the key area has no B.Cu pour).  1.6 cm2 filled (was
# 0.82).  F.Cu: an island over the body and tab between the F.Cu select lines and the COM lines, tied to B.Cu by the
# thermal vias route.py draws around the tab (~0.27 cm2; it displaces GND, so a bigger one would not help).
LDO_HEAT = (-4.0, 4.0, -5.0, 5.0)     # +3V3 copper box (dx0, dx1, dy0, dy1) round the tab on B.Cu: zone clearances
                                      # carve it out of the neighbouring nets, islands are removed (4 layers: In1 under
                                      # it is solid GND, the heat leaves through the tab copper and its vias)
FUSE_FP = ("Fuse", "Fuse_1206_3216Metric_Pad1.42x1.75mm_HandSolder")   # 1206 PTC (was 1812): fits the 2.3 mm power row
TVS_FP = ("Diode_SMD", "D_SOD-123F")
PWR_DY = 2.0                     # the VBUS parts sit in a row this far from the back edge
LDO_AT = (USB_X - 34.0, BY + 5.0)    # anchors for the satellite search (back band, west of the connector)
POWER_PARTS = [  # (ref, value, footprint, anchor (key-area mm), rotations to try, [(pad, net)]) in placement order:
    # VBUS_RAW -> F1 -> VBUS (TVS, 2 caps) -> LDO -> +3V3 (2 caps) -> FB1 -> FB_MID -> R333 -> +3V3A (2 caps)
    ("F1", "MF-NSMF075-2", FUSE_FP, (USB_X - 14.5, BY + PWR_DY), (0, 180), [("1", "VBUS_RAW"), ("2", "VBUS")]),
    ("D300", "SMF5.0A", TVS_FP, (USB_X - 20.7, BY + PWR_DY), (0, 180), [("1", "VBUS"), ("2", "GND")]),
    ("C330", "1u", C0805, (USB_X - 26.0, BY + PWR_DY), (0, 90), [("1", "VBUS"), ("2", "GND")]),
    ("C301", "4.7u", C0805, (USB_X - 30.8, BY + PWR_DY), (0, 90), [("1", "SYS"), ("2", "GND")]),    # LDO input (charger OUT)
    ("U301", LDO_PART, LDO_FP, LDO_AT, (0, 90, 180, 270), [("1", "GND"), ("2", "+3V3"), ("3", "SYS")]),
    ("C323", "4.7u", C0805, (LDO_AT[0] - 9.0, LDO_AT[1]), (0, 90), [("1", "+3V3"), ("2", "GND")]),   # +3V3 bulk
    ("C303", "10u", C0805, (LDO_AT[0] - 13.0, LDO_AT[1]), (0, 90), [("1", "+3V3"), ("2", "GND")]),
    ("FB1", "600R@100MHz", ("Inductor_SMD", "L_0805_2012Metric"), (LDO_AT[0] - 17.0, LDO_AT[1]), (0, 90),
     [("1", "+3V3"), ("2", "FB_MID")]),
    ("R333", "0.47R", R0805, (LDO_AT[0] - 21.0, LDO_AT[1]), (0, 90), [("1", "FB_MID"), ("2", "+3V3A")]),  # damps FB1 + 10 uF
    ("C304", "10u", C0805, (LDO_AT[0] - 25.0, LDO_AT[1]), (0, 90), [("1", "+3V3A"), ("2", "GND")]),
    ("C305", "100n", C0805, (LDO_AT[0] - 29.0, LDO_AT[1]), (0, 90), [("1", "+3V3A"), ("2", "GND")]),
]

# --- Rev B brain: ESP32-S3R8 (QFN-56 7 x 7, 8 MB octal PSRAM in the package, 3.3 V VDD_SPI) + 128 MB QSPI flash, all in
# the free patch east of the MCU between R5C9, T4 and R6C10 (no copper of rev A there; placement.json "brain").
# Sources: ESP32-S3 Series Datasheet v2.2 (Table 2-1 pins, 2-14 flash pins, 3-3 boot, 3-4 VDD_SPI, 5-2 / 5-3, Fig. 7-1
# package), Espressif ESP32-S3 Hardware Design Guidelines "Schematic Checklist" (read 2026-12-05).  pcb/brain-pins.md.
# Power (pcb/README.md 5.4): the F723 stays on U301 with its VDDA (DS11853 Rev 10 Table 17 note 6: VDD and VDDA from the
# same source, at most 300 mV apart during ramps, so a separate buck for the F723 digital rail is out); the brain gets
# its own AP2114H (U402, +3V3B) beside it: about 100 mA typ / 140 mA planning, 0.27 W at 5.25 V, no switching node next
# to the Hall sensors.
BRAIN = PLACEMENT["brain"]             # {"x", "y"}: ESP32-S3 centre, key-area mm; "region": free rectangles for the parts
ESP_PART, FLASH_PART = "ESP32-S3R8", "W25Q01JVZEIQ"
ESP_FP_NAME = "QFN-56-1EP_7x7mm_P0.4mm_EP4x4mm_HandSolder_Vias"
ESP_TOE_EXTRA = 0.3                    # QFN pads lengthened outward (drag soldering), like the MCU
ESP_EP_VIAS = 1.3                      # 3 x 3 thermal / ground vias in the 4 x 4 exposed pad, this pitch, 0.3 / 0.6 mm (house
                                       # via); the EP is the ESP32-S3's only GND pin (pin 57)
XTAL40_CAP = "22p"                     # XL2EL89CPI-111YLC-40M CL 15 pF: 22 / 2 + ~4 pF stray (estimate; tune on board 1)
# pad -> (pin name, net); pins not listed are NC (LNA_IN 1: radio unused, "the RF pin can be left floating" (HW guide,
# RF note); SPICS1 28 and GPIO33-37 38-42: the in-package octal PSRAM; the rest spare)
ESP_PIN_NAMES = dict(enumerate((
    "LNA_IN VDD3P3 VDD3P3 CHIP_PU GPIO0 GPIO1 GPIO2 GPIO3 GPIO4 GPIO5 GPIO6 GPIO7 GPIO8 GPIO9 GPIO10 GPIO11 GPIO12 "
    "GPIO13 GPIO14 VDD3P3_RTC XTAL_32K_P XTAL_32K_N GPIO17 GPIO18 GPIO19 GPIO20 GPIO21 SPICS1 VDD_SPI SPIHD SPIWP "
    "SPICS0 SPICLK SPIQ SPID SPICLK_N SPICLK_P GPIO33 GPIO34 GPIO35 GPIO36 GPIO37 GPIO38 MTCK MTDO VDD3P3_CPU MTDI "
    "MTMS U0TXD U0RXD GPIO45 GPIO46 XTAL_N XTAL_P VDDA VDDA GND").split(), start=1))
assert len(ESP_PIN_NAMES) == 57
ESP_PINS = {
    "2": "+3V3B", "3": "+3V3B", "20": "+3V3B", "46": "+3V3B", "55": "+3V3B", "56": "+3V3B", "57": "GND",
    "29": "+3V3B",                     # VDD_SPI tied to +3V3B, which feeds the flash (and the in-package PSRAM): the internal
                                       # 14 ohm switch (3.3 V -> 2.2 V at 80 mA) cannot.  DS v2.2 Table 5-2 "VDD_SPI (as input)",
                                       # HW design guidelines p.7 "VDD_SPI can also be driven by an external power supply";
                                       # GPIO45 stays low (3.3 V): the switch then only parallels this copper (TRM 1.8 p.574)
    "4": "BRAIN_EN",                   # CHIP_PU: driven by the F723 (PD14), R400 100 k to GND
    "5": "BRAIN_BOOT",                 # GPIO0 strap, 10 k pull-up
    "14": "BRAIN_IRQ",                 # GPIO9 out
    "15": "BRAIN_CS", "16": "BRAIN_MOSI", "17": "BRAIN_SCK", "18": "BRAIN_MISO",   # GPIO10-13 = FSPICS0 / FSPID /
                                       # FSPICLK / FSPIQ on the IO MUX (GP-SPI2 slave without the GPIO matrix)
    "19": "HOST_IRQ",                  # GPIO14 in
    "25": "BRAIN_USB_DM", "26": "BRAIN_USB_DP",   # GPIO19 / 20 USB Serial/JTAG: test pads only
    "49": "BRAIN_TXD", "50": "BRAIN_RXD",         # UART0 (ROM loader)
    "51": "BRAIN_GPIO45",              # strap: 10 k to GND -> VDD_SPI 3.3 V (Table 3-4); 1.8 V would starve flash and PSRAM
    "53": "BRAIN_XN", "54": "BRAIN_XP",
    "30": "QSPI_IO3", "31": "QSPI_IO2", "32": "QSPI_CS", "33": "QSPI_CLK", "34": "QSPI_IO1", "35": "QSPI_IO0",
}
for _p in ESP_PINS:
    assert _p in {str(k) for k in ESP_PIN_NAMES}, _p
# Winbond W25Q01JV, 128 MB (the images need over 32 MB: lexicon 37.7 MB + dictionary 8.0 MB + A/B app images do not fit 32 MB), WSON-8 8 x 6, same
# pinout as SOIC-8 and the W25Q256JV: 1 /CS, 2 DO (IO1), 3 /WP (IO2), 4 GND, 5 DI (IO0), 6 CLK,
# 7 /HOLD (IO3), 8 VCC; the -IQ part ships with QE = 1 (quad); exposed pad 9 tied to GND
FLASH_PINS = {"1": ("/CS", "QSPI_CS"), "2": ("DO/IO1", "QSPI_IO1"), "3": ("/WP/IO2", "QSPI_IO2"), "4": ("GND", "GND"),
              "5": ("DI/IO0", "QSPI_IO0"), "6": ("CLK", "QSPI_CLK"), "7": ("/HOLD/IO3", "QSPI_IO3"),
              "8": ("VCC", "+3V3B"), "9": ("EP", "GND")}

# --- USB-C on the BACK edge, centred on USB_X, bottom side, mouth pointing straight out of the
# board: GCT USB4105-GF-A-060, USB 2.0, 16 SMT contacts in ONE row on the bottom side (0.5 mm pitch for the
# CC / data pads) + 4 through-hole shell stakes that end inside the 1.2 mm board, so nothing sticks out of the
# top side under the column-7 switch (the old all-through-hole USB4085 did).  KiCad footprint
# USB_C_Receptacle_GCT_USB4105-xx-A_16P_TopMnt_Horizontal.
USB_FOOTPRINT = ("Connector_USB", "USB_C_Receptacle_GCT_USB4105-xx-A_16P_TopMnt_Horizontal")
USB_EDGE_FROM_A_ROW = 6.03       # A contact row to the back edge.  KiCad footprint: contact row at y -3.68, "PCB Edge" mark
                                 # at y +3.1 = 6.78; J1 sits 0.75 mm further out (07b4c24, 2026-12-02: the port flush with the
                                 # case wall; cad/ depends on it), shell pads 0.375 mm from the edge.  GCT drawing: 2.60 mm
                                 # stakes to edge vs the footprint's 2.025 (UNVERIFIED, docs/STATUS.md 2.1)
USB_SUPPORT = [  # (ref, value, footprint, anchor dx from USB_X, dy from the back edge, rotations, nets): satellite search
    ("R301", "5.1k", R0603, -7.5, 5.0, (0, 90), [("1", "CC1"), ("2", "GND")]),
    ("R302", "5.1k", R0603, -9.5, 3.0, (0, 90), [("1", "CC2"), ("2", "GND")]),
]

# --- Flashing and debug hardware (all bottom side, in the back strip, NO buttons).
# SWD: 1x5 1.27 mm through-hole pad row, NOT populated (solder a header or press pogo pins): pin 1
# +3V3, 2 SWDIO, 3 SWCLK, 4 NRST, 5 GND (own order, 5 signals).
SWD_PINS = {"1": "+3V3", "2": "SWDIO", "3": "SWCLK", "4": "NRST", "5": "GND"}

# --- Supplier part numbers for the hand-assembly BOM (kicad/bom.csv); LCSC unless noted.
# Checked in the JLC/LCSC parts search on 2026-11-25 (stock and price in pcb/README.md 5 and pcb/HISTORY.md 3).
LCSC = {
    ("100n", "C_0805_2012Metric"): "C49678", ("22n", "C_0805_2012Metric"): "C107147",
    ("2.2k", "R_0805_2012Metric"): "C17520", ("10u", "C_0805_2012Metric"): "C15850",
    ("1u", "C_0805_2012Metric"): "C91186", ("0.47R", "R_0805_2012Metric"): "C25040",
    ("4.7u", "C_0805_2012Metric"): "C1779",
    ("100n", "C_0603_1608Metric"): "C14663", ("1u", "C_0603_1608Metric"): "C15849",
    ("12p", "C_0603_1608Metric"): "C1642",
    ("2.2u", "C_0603_1608Metric"): "C23630", ("4.7u", "C_0603_1608Metric"): "C1705",
    ("470R", "R_0603_1608Metric"): "C23179", ("100k", "R_0603_1608Metric"): "C25803",
    ("3k 0.1%", "R_0603_1608Metric"): "C136963", ("5.1k", "R_0603_1608Metric"): "C23186",
    ("600R@100MHz", "L_0805_2012Metric"): "C85837",
    ("MF-NSMF075-2", "Fuse_1206_3216Metric_Pad1.42x1.75mm_HandSolder"): "C89653",
    ("SMF5.0A", "D_SOD-123F"): "C151296",
    ("STM32F723VET6", "LQFP-100_14x14mm_P0.5mm_HandSolder"): "C5270022 (see note)",
    ("SN74LV4051APWR", "TSSOP-16_4.4x5mm_P0.65mm"): "C7793", (LDO_PART, "SOT-223-3_TabPin2"): "C150716",
    ("25 MHz", XTAL_FP_NAME): "C403946", ("USBLC6-2SC6", "SOT-23-6"): "C7519",
    ("USB4105-GF-A-060", "USB_C_Receptacle_GCT_USB4105-xx-A_16P_TopMnt_Horizontal"): "C3025063",   # LCSC; -060 = 0.6 mm shell stakes (distributor listing, GCT drawing not read: UNVERIFIED)
    ("SWD pads 1x5 (SWDIO SWCLK NRST 3V3 GND)", "PinHeader_1x05_P1.27mm_Vertical"): "(any 1x5 1.27 mm header; not fitted)",
    (SENSOR_PART["value"], "SOT-23"): SENSOR_PART["lcsc"],
    # rev B brain (JLC parts API 2026-12-05: stock and unit price in the BOM notes)
    (ESP_PART, ESP_FP_NAME): "C2913194", (FLASH_PART, WSON_FP_NAME): "(not LCSC: Mouser W25Q01JVZEIQ)",
    ("FSUSB42MUX", "MSOP-10_3x3mm_P0.5mm"): "(not LCSC: Mouser 512-FSUSB42MUX)",
    ("40 MHz", XTAL_FP_NAME): "C5444549", ("10k", "R_0603_1608Metric"): "C98220",
    # brain decoupling, 0402 (JLC parts API 2026-12-05, all JLC basic parts): Samsung CL05B104KO5NNNC 100 nF X7R 16 V
    # (34.9M pcs), CL05A105KA5NQNC 1 uF X5R 25 V (9.3M), CL05A106MQ5NUNC 10 uF X5R 6.3 V (8.4M), FH 0402CG220J500NT 22 pF C0G (2.3M)
    ("100n", "C_0402_1005Metric"): "C1525", ("1u", "C_0402_1005Metric"): "C52923",
    ("10u", "C_0402_1005Metric"): "C15525", ("22p", "C_0402_1005Metric"): "C1555",
    ("brain link pads (not fitted)", "PadRow_1x10_P1.20mm"): "(pads only; not fitted)",
    ("radio SWD pads 1x5", "PadRow_1x05_P1.27mm"): "(pads only; not fitted)",
    # per-key RGB LEDs (docs/leds.md; JLC parts API / LCSC 2026-12-09)
    (LS.LED_NAME, LS.LED_FP_NAME): LS.LED_LCSC, ("TPS2553DBVR", "SOT-23-6"): "C55266",
    ("SN74LV1T34DBVR", "SOT-23-5"): "C100024", ("75k", "R_0603_1608Metric"): "C23242",
    ("330R", "R_0603_1608Metric"): "C105881", ("47u", "C_1206_3216Metric"): "C96123",
    # rev C wireless (JLC parts API 2026-12-10)
    ("BQ24075RGTR", "VQFN-16-1EP_3x3mm_P0.5mm_EP1.68x1.68mm_HandSolder"): "C15464",
    ("E73-2G4M08S1C", "E73-2G4M08S1C_EdgePads"): "C356849", ("XKB5858-Z-F", "SW_XKB5858-Z-F"): "C780036",
    ("LiPo 3.7 V protected (JST PH)", "JST_PH_S2B-PH-SM4-TB_1x02-1MP_P2.00mm_Horizontal"): "C47647",
    ("32.768 kHz", "Crystal_SMD_3215-2Pin_3.2x1.5mm"): "C99010",
    ("AO3401A", "SOT-23"): "C15127", ("2N7002", "SOT-23"): "C8545", ("1M", "R_0603_1608Metric"): "C22935",
    ("68k", "R_0603_1608Metric"): "C23231", ("4.7n", "C_0603_1608Metric"): "C1621",
    ("2.2k", "R_0603_1608Metric"): "C4190",
}
# Extra BOM text per (value, footprint)
BOM_NOTES = {
    ("22n", "C_0805_2012Metric"): "X7R 10 %, 50 V (Yageo CC0805KRX7R9BB223; LCSC 356k pcs 2026-11-27). Behind the 2.2 k, "
        "so the sensor output sees no capacitance (SC470X COUT max 470 pF applies at its pin). C0G 0805 is not stocked at LCSC",
    (SENSOR_PART["value"], "SOT-23"): SENSOR_PART["note"],
    ("STM32F723VET6", "LQFP-100_14x14mm_P0.5mm_HandSolder"): "JLC/LCSC 2026-11-25: C5270022 0 in stock ($23.06 list); "
        "C6103859 'STM32F723VE' 0 in stock: source from ST distributors (stock not checked)",
    ("25 MHz", XTAL_FP_NAME): "Yajingxin TAXM25M4RDBCCT2T, 25 MHz, CL 10 pF, +-10 ppm, ESR 40 ohm on the listing (datasheet 30), 3225 "
        "4-pad (LCSC C403946; replaces the YL 3S25000068, C516567, 0 stock on 2026-12-07): gm_crit 0.67 mA/V vs Gm_crit_max 1 mA/V. "
        "Pads 1/3 = crystal. HS PHY PLL1 needs 12/12.5/16/24/25 MHz (DS11853 Table 48)",
    ("600R@100MHz", "L_0805_2012Metric"): "Murata BLM21AG601SN1D, 600 ohm at 100 MHz, DCR 0.21 ohm, 700 mA (LCSC C85837; replaces the "
        "delisted Sunlord GZ2012D601TF, C1017)",
    ("10k", "R_0603_1608Metric"): "Yageo RC0603FR-0710KL, 1 % (LCSC C98220; C25804 was in a supply crunch on 2026-12-07)",
    ("12p", "C_0603_1608Metric"): "C0G; HSE load caps, tune 8-15 pF on the first board",
    ("MF-NSMF075-2", "Fuse_1206_3216Metric_Pad1.42x1.75mm_HandSolder"): "Bourns 1206 PTC, 0.75 A hold / 1.5 A trip, 6 V (USB 5.25 V max), "
        "LCSC C89653. Replaced the 0.5 A MF-NSMF050-2 (C75464): that one derates to 0.35 A at 60 C against a ~250 mA load. "
        "6 V rated: do not use above 6 V. 1206 like the old part (the 1812 MF-MSMF075-2 is too tall for the 2.3 mm power row)",
    ("3k 0.1%", "R_0603_1608Metric"): "OTG_HS_REXT, 2.97-3.03 kohm required (DS11853 Table 51): 0.1 % 25 ppm thin film "
        "(Yageo RT0603BRD073KL)",
    (ESP_PART, ESP_FP_NAME): "Espressif ESP32-S3R8, 8 MB octal PSRAM in package, VDD_SPI 3.3 V (datasheet v2.2 Table 1-1); "
        "LCSC 16.8k pcs, $3.08 (2026-12-05). QFN-56 0.4 mm: hot air or stencil; pads lengthened 0.3 mm for drag soldering, "
        "exposed pad = GND through 9 vias (solder from the top through them if no hot air)",
    (FLASH_PART, WSON_FP_NAME): "Winbond 128 MB (1 Gbit) quad SPI NOR, 3.3 V, WSON-8 8x6; up to 100 mA reading, so VCC comes from +3V3B, "
        "not through the ESP32-S3 VDD_SPI switch. Fallback W25Q512JVEIQ (64 MB), same land (its EP is larger: check)",
    ("FSUSB42MUX", "MSOP-10_3x3mm_P0.5mm"): "onsemi USB 2.0 HS 2:1 switch, MSOP-10 (solders with an iron). BOOT0 low: USB-C to the HS PHY; "
        "PP1 bridged: to PA11 / PA12 for the ROM DFU. LCSC had no stock of the onsemi part on 2026-12-07 (clones: not used)",
    ("40 MHz", XTAL_FP_NAME): "XL2EL89CPI-111YLC-40M, 40 MHz +-10 ppm, CL 15 pF, ESR 40 ohm, 3225 (LCSC C5444549; same specs as the "
        "YXC X322540MPB4SI, C9010, of which LCSC had 55 left on 2026-12-07); the ESP32-S3 firmware supports only 40 MHz, +-10 ppm "
        "(HW guide). Pads 1/3 = crystal",
    (LS.LED_NAME, LS.LED_FP_NAME): "OPSCO SK6812MINI-E-012, 3.2 x 2.8 x 1.78 mm, 12 mA per colour, VIH 0.65 VDD (needs the 5 V shifter), 800 kbit/s, "
        "pack 5. Reverse mounted on the underside: lens up through a 3.6 x 3.2 mm routed window (corner reliefs, regular +-0.2 mm routing) in the board, leads on the pads "
        "(docs/leds.md). LCSC 274k pcs, $0.0805 (2026-12-09)",
    ("TPS2553DBVR", "SOT-23-6"): "TI TPS2553 high-side load switch for the LED supply: 85 mohm, adjustable current limit "
        "(R500 75 k = 314 / 352 / 397 mA min / nom / max), soft start, active-high EN, open-drain FAULT. SLVS841E",
    ("SN74AHCT1G125DBVR", "SOT-23-5"): "TI 3.3 V to 5 V level shifter for the LED data (VIH 2 V, VCC from the switched LED rail; /OE to GND)",
    ("75k", "R_0603_1608Metric"): "R500: TPS2553 current-limit resistor, 1 %",
    ("330R", "R_0603_1608Metric"): "R504: series resistor into the LED chain (after the shifter)",
    ("47u", "C_1206_3216Metric"): "Samsung CL31A476MPHNNNE 47 uF X5R 10 V: LED supply reservoir (about 25-30 uF left at 5 V DC bias, typical, not checked "
        "against the Samsung curve)",
    ("22p", "C_0402_1005Metric"): "C0G 5 %; 40 MHz load caps (CL 15 pF = 22 / 2 + ~4 pF stray, estimate): tune on board 1",
    ("10u", "C_0402_1005Metric"): "X5R 6.3 V, 20 %: at the ESP32-S3's VDD3P3 (HW guide: 10 uF there); an 0402 X5R keeps roughly "
        "half its capacitance at 3.3 V (DC bias, typical, not checked against the Samsung curve); C421 10 uF 0805 sits at U402",
}

# ================================================================ HELPERS
KEYS = sorted(layout["keys"], key=lambda k: (k["row"], k["x"], k["y"]))
assert len(KEYS) == 76
BOARD_W = KA_W + 2 * RIM                       # tight rectangle: key area + RIM front and sides
BOARD_H = None                                 # set from the outline (board_outline)
KX0 = BX0 + RIM                                # key-area origin in sheet coordinates
KY0 = BY0 + BACK_DEPTH


def P(x, y):
    """key-area mm -> KiCad nm vector"""
    return VECTOR2I(mm(KX0 + x), mm(KY0 + y))


def local(key, lx, ly):
    a = math.radians(key["rot"])      # clockwise positive on screen (y down)
    return (key["x"] + lx * math.cos(a) - ly * math.sin(a),
            key["y"] + lx * math.sin(a) + ly * math.cos(a))


board = pcbnew.BOARD()
board.SetCopperLayerCount(COPPER_LAYERS)
nets = {}
netlist = {}       # net -> ["REF.pad", ...]          (netlist.md)
parts = {}         # ref -> dict(value, footprint, pins={pad: (name, type, net)})  (schematic)


def net(name):
    if name not in nets:
        n = pcbnew.NETINFO_ITEM(board, name)
        board.Add(n)
        nets[name] = n
    return nets[name]


def load(lib, name):
    fp = pcbnew.FootprintLoad(os.path.join(FPLIB, lib + ".pretty"), name)
    fp.SetFPID(pcbnew.LIB_ID(lib, name))     # keep the library nickname (lib tables resolve it)
    return fp


def place(fp, x, y, rot_cw=0.0, side="F", ref=None, value=None, hide_text=False):
    board.Add(fp)                          # add first: Flip on a detached footprint segfaults
    fp.SetPosition(P(x, y))
    if side == "B":
        fp.Flip(P(x, y), pcbnew.FLIP_DIRECTION_LEFT_RIGHT)
    fp.SetOrientationDegrees(-rot_cw)      # pcbnew is CCW positive
    if ref:
        fp.SetReference(ref)
    if value is not None:
        fp.SetValue(value)
    if hide_text:
        fp.Reference().SetVisible(False)
        fp.Value().SetVisible(False)
    return fp


def register(fp, symbol=None):
    """Record a footprint for the schematic. symbol: pad -> (pin name, electrical type)."""
    ref = fp.GetReference()
    fpid = fp.GetFPID()
    pads = sorted({p.GetNumber() for p in fp.Pads() if p.GetNumber()}, key=schematic.natural)
    pins = {}
    for pad in pads:
        name, etype = (symbol or {}).get(pad, (pad, "passive"))
        pins[pad] = [name, etype, None]
    parts[ref] = dict(value=fp.GetValue(), footprint="%s:%s" % (fpid.GetLibNickname(),
                      fpid.GetLibItemName()), pins=pins)


def conn(fp, pad, netname):
    p = fp.FindPadByNumber(pad)
    assert p is not None, (fp.GetReference(), pad)
    for q in fp.Pads():                    # same-numbered pads (e.g. button legs) share the net
        if q.GetNumber() == pad:
            q.SetNet(net(netname))
    netlist.setdefault(netname, []).append("%s.%s" % (fp.GetReference(), pad))
    ref = fp.GetReference()
    if ref in parts:
        parts[ref]["pins"][pad][2] = netname


def add(lib_fp, ref, value, x, y, rot, side, pads_nets, symbol=None, hide=True):
    fp = load(*lib_fp)
    place(fp, x, y, rot, side, ref, value, hide)
    register(fp, symbol)
    for pad, n_ in pads_nets:
        conn(fp, pad, n_)
    return fp


def pad_xy(fp, pad):
    """key-area mm position of a pad"""
    p = fp.FindPadByNumber(pad).GetPosition()
    return pcbnew.ToMM(p.x) - KX0, pcbnew.ToMM(p.y) - KY0


# ================================================================ SWITCH PLACEHOLDER
def switch_placeholder(ref, key_id):
    """PLACEHOLDER Gateron LP magnetic switch: 14 mm plate opening outline,
    two NPTH mounting positions, SWITCH["courtyard"] square top courtyard. TODO real drawing."""
    fp = pcbnew.FOOTPRINT(board)
    fp.SetFPID(pcbnew.LIB_ID("steno_fp", "SW_PLACEHOLDER_GateronLP_Magnetic"))
    fp.SetReference(ref)
    fp.SetValue("PLACEHOLDER_" + key_id)
    fp.Reference().SetVisible(False)
    fp.Value().SetVisible(False)
    for px, py in SWITCH["mount_positions"]:
        pad = pcbnew.PAD(fp)
        pad.SetAttribute(pcbnew.PAD_ATTRIB_NPTH)
        pad.SetShape(pcbnew.PAD_SHAPE_CIRCLE)
        d = mm(SWITCH["mount_drill"])
        pad.SetSize(VECTOR2I(d, d))
        pad.SetDrillSize(VECTOR2I(d, d))
        pad.SetPosition(VECTOR2I(mm(px), mm(py)))
        fp.Add(pad)
    pad = pcbnew.PAD(fp)                          # the 5.2 mm centre hole (stem post)
    pad.SetAttribute(pcbnew.PAD_ATTRIB_NPTH)
    pad.SetShape(pcbnew.PAD_SHAPE_CIRCLE)
    dc = mm(SWITCH["centre_drill"])
    pad.SetSize(VECTOR2I(dc, dc)); pad.SetDrillSize(VECTOR2I(dc, dc))
    pad.SetPosition(VECTOR2I(0, 0))
    fp.Add(pad)
    h = SWITCH["courtyard"] / 2
    cy = pcbnew.PCB_SHAPE(fp)
    cy.SetShape(pcbnew.SHAPE_T_RECT)
    cy.SetStart(VECTOR2I(mm(-h), mm(-h))); cy.SetEnd(VECTOR2I(mm(h), mm(h)))
    cy.SetLayer(pcbnew.F_CrtYd); cy.SetWidth(mm(0.05))
    fp.Add(cy)
    fp.SetAllowSolderMaskBridges(True)
    r = pcbnew.PCB_SHAPE(fp)                      # plate opening, drawing only
    r.SetShape(pcbnew.SHAPE_T_RECT)
    o = SWITCH["plate_opening"] / 2
    r.SetStart(VECTOR2I(mm(-o), mm(-o))); r.SetEnd(VECTOR2I(mm(o), mm(o)))
    r.SetLayer(pcbnew.Dwgs_User); r.SetWidth(mm(0.1))
    fp.Add(r)
    return fp


# ================================================================ BOARD OUTLINE
def edge_line(x1, y1, x2, y2):   # sheet mm
    s = pcbnew.PCB_SHAPE(board)
    s.SetShape(pcbnew.SHAPE_T_SEGMENT)
    s.SetStart(VECTOR2I(mm(x1), mm(y1)))
    s.SetEnd(VECTOR2I(mm(x2), mm(y2)))
    s.SetLayer(pcbnew.Edge_Cuts)
    s.SetWidth(mm(0.1))
    board.Add(s)


def edge_arc(s_, m_, e_):        # sheet mm (start, mid, end)
    s = pcbnew.PCB_SHAPE(board)
    s.SetShape(pcbnew.SHAPE_T_ARC)
    s.SetArcGeometry(*(VECTOR2I(mm(x), mm(y)) for x, y in (s_, m_, e_)))
    s.SetLayer(pcbnew.Edge_Cuts)
    s.SetWidth(mm(0.1))
    board.Add(s)


def _poly(pts):
    sp = pcbnew.SHAPE_POLY_SET()
    sp.NewOutline()
    for x, y in pts:
        v = P(x, y)
        sp.Append(v.x, v.y)
    return sp


def _cell(key, half):
    return [local(key, sx * half, sy * half) for sx, sy in ((-1, -1), (1, -1), (1, 1), (-1, 1))]


HULL_FILLS = [("T2", "T3")]                            # keys whose caps' convex hull closes the V between the thumbs
POCKETS = [("R6C3", "T1", -1), ("R6C10", "T4", +1)]   # (row-6 key beside the pocket, outer thumb, side of the pocket)


def _pocket_fill(rid, tid, side):
    """The pocket between the last row-6 key and the outer thumb (open at the bottom) closed by a straight chord from
    the row-6 cap's bottom corner to the thumb cap's outer bottom corner; its top follows the row-5 caps' bottom edge."""
    r = next(k for k in KEYS if k["id"] == rid)
    t = next(k for k in KEYS if k["id"] == tid)
    h = KEYCAP / 2
    y5 = max(k["y"] for k in KEYS if k["row"] == 5) + h                     # bottom edge of the row-5 caps
    x_a = r["x"] - side * h                                                  # the row-6 cap's edge facing the pocket
    corners = sorted(_cell(t, h), key=lambda c: -c[0] if side > 0 else c[0])[:2]   # thumb corners facing the pocket
    (cx, cy), (dx, dy) = corners
    return _hull([(x_a, r["y"] + h), (x_a, y5), (cx, y5), (cx, cy), (dx, dy), (dx, y5)])


def _hull(pts):
    """convex hull (monotone chain) of (x, y) points"""
    pts = sorted(set(pts))
    def half(seq):
        h = []
        for p_ in seq:
            while len(h) >= 2 and (h[-1][0] - h[-2][0]) * (p_[1] - h[-2][1]) - (h[-1][1] - h[-2][1]) * (p_[0] - h[-2][0]) <= 0:
                h.pop()
            h.append(p_)
        return h[:-1]
    return half(pts) + half(pts[::-1])


def _grow(sp, d):
    """offset a polygon set by d mm (negative shrinks), straight mitred corners"""
    sp = pcbnew.SHAPE_POLY_SET(sp)
    sp.Inflate(mm(d), pcbnew.CORNER_STRATEGY_CHAMFER_ACUTE_CORNERS, mm(0.005))
    sp.Simplify()
    return sp


def _kpts(o):
    """key-area mm points of a SHAPE_LINE_CHAIN"""
    return [(pcbnew.ToMM(o.CPoint(j).x) - KX0, pcbnew.ToMM(o.CPoint(j).y) - KY0) for j in range(o.PointCount())]


def _u(v):
    n = math.hypot(*v)
    return v[0] / n, v[1] / n


def _along(p, d, t):
    return p[0] + t * d[0], p[1] + t * d[1]


def _cross(a, b):
    return a[0] * b[1] - a[1] * b[0]


def _dot(a, b):
    return a[0] * b[0] + a[1] * b[1]


def _ll(p, d, q, e):             # intersection of the lines p + t d and q + s e
    return _along(p, d, _cross((q[0] - p[0], q[1] - p[1]), e) / _cross(d, e))


def board_outline(rim=RIM):
    """True offset of the key silhouette, straight back edge.  Returns (SHAPE_POLY_SET of the board in sheet nm,
    dense to 0.2 um; list of edge primitives in key-area mm: ("line", start, end) | ("arc", start, mid, end, centre, r)).

    S0 = the keycap silhouette: the PITCH cells (thumbs tilted), each grown 0.01 mm so touching cells merge, united,
    shrunk by (PITCH - KEYCAP) / 2 + 0.01 with sharp corners: the caps plus the 1 mm gaps between neighbours.  Board =
    S0 grown by R = RIM + (PITCH - KEYCAP) / 2 with round corners (Minkowski offset: 3.5 mm from the nearest cap
    everywhere), concave corners rounded with EDGE_FILLET (a closing: grow by R + f, shrink by f), plus the back strip
    rectangle; only the outer boundary (the gap enclosed by row 5 and the thumb tops is board).  The polygon comes from
    Clipper; the primitives are rebuilt exactly from S0's edges and corners (each dense edge is classified by its
    nearest S0 feature: an S0 edge -> offset line, an S0 corner -> arc of radius R about it, farther than R -> fillet)."""
    gap, R, f, eps = (PITCH - KEYCAP) / 2, rim + (PITCH - KEYCAP) / 2, EDGE_FILLET, 0.01
    err = mm(0.0002)
    cells = pcbnew.SHAPE_POLY_SET()
    for k in KEYS:
        cells.BooleanAdd(_poly(_cell(k, PITCH / 2 + eps)))
    cells.Simplify()
    s0 = pcbnew.SHAPE_POLY_SET(cells)
    s0.Inflate(mm(-gap - eps), pcbnew.CORNER_STRATEGY_ALLOW_ACUTE_CORNERS, err)
    s0.Simplify()
    for rid, tid, side in POCKETS:             # fill the pockets beside the thumb pairs (see POCKETS)
        s0.BooleanAdd(_poly(_pocket_fill(rid, tid, side)))
    for ids in HULL_FILLS:                     # and the V between the two middle thumbs (hull of their caps)
        pts = []
        for kid in ids:
            pts += _cell(next(q for q in KEYS if q["id"] == kid), KEYCAP / 2)
        s0.BooleanAdd(_poly(_hull(pts)))
    s0.Simplify()
    sp = pcbnew.SHAPE_POLY_SET(s0)
    sp.Inflate(mm(R + f), pcbnew.CORNER_STRATEGY_ROUND_ALL_CORNERS, err)
    sp.Simplify()
    sp.Inflate(mm(-f), pcbnew.CORNER_STRATEGY_ROUND_ALL_CORNERS, err)
    sp.Simplify()
    xl, xr = -rim, KA_W + rim
    board_sp = pcbnew.SHAPE_POLY_SET()         # gaps enclosed by keys (row 5 vs the thumb tops) are board, not holes
    board_sp.AddOutline(sp.Outline(0))
    assert sp.OutlineCount() == 1, "board outline is not one polygon"
    dense = _kpts(board_sp.Outline(0))
    feats = []                                 # S0 corners, duplicates (< 1 um) merged
    for i in range(s0.OutlineCount()):
        q = _kpts(s0.Outline(i))
        q = [p for j, p in enumerate(q) if math.dist(p, q[j - 1]) > 1e-3]
        q = [p for j, p in enumerate(q)            # drop collinear vertices (the pocket hulls leave some on straight edges)
             if abs(_cross((p[0] - q[j - 1][0], p[1] - q[j - 1][1]), (q[(j + 1) % len(q)][0] - p[0], q[(j + 1) % len(q)][1] - p[1]))) > 1e-4]
        feats.append(q)

    def nearest(p):
        best = (1e9, None)
        for q in feats:
            for i in range(len(q)):
                a, b = q[i], q[(i + 1) % len(q)]
                d = (b[0] - a[0], b[1] - a[1])
                t = _dot((p[0] - a[0], p[1] - a[1]), d) / _dot(d, d)
                if t <= 0 or t >= 1:
                    v = a if t <= 0 else b
                    cand = (math.dist(p, v), ("V", v))
                else:
                    cand = (abs(_cross((p[0] - a[0], p[1] - a[1]), d)) / math.hypot(*d), ("E", a, b))
                if cand[0] < best[0] - 1e-9:
                    best = cand
        return best
    n = len(dense)
    runs = []                                  # (feature, dense points of the run incl. its end point)
    for i in range(n):
        a, b = dense[i], dense[(i + 1) % n]
        m = ((a[0] + b[0]) / 2, (a[1] + b[1]) / 2)
        if abs(a[1] - (-rim)) < 1e-5 and abs(b[1] - (-rim)) < 1e-5:
            ft = ("S", (0.0, (-rim)), (1.0, 0.0))                         # back edge
        elif abs(m[0] - xl) < 1e-5 or abs(m[0] - xr) < 1e-5:
            ft = ("S", (m[0], 0.0), (0.0, 1.0))                       # straight sides
        else:
            d, ft = nearest(m)
            if abs(d - R) > 2e-3:
                assert d > R, ("outline closer than R to a cap", m, d)
                ft = ("F",)
        if runs and runs[-1][0] == ft:
            runs[-1][1].append(b)
        else:
            runs.append([ft, [a, b]])
    if len(runs) > 1 and runs[0][0] == runs[-1][0]:
        runs[0][1] = runs[-1][1][:-1] + runs[0][1]
        runs.pop()
    prims = []                                 # ("L", point, unit dir, (S0 point, outward normal) | None) | ("A", ...)
    for ft, pts in runs:
        if ft[0] in "ES":
            d = _u((pts[-1][0] - pts[0][0], pts[-1][1] - pts[0][1]))
            if ft[0] == "E":
                a, b = ft[1], ft[2]
                e = _u((b[0] - a[0], b[1] - a[1]))
                nrm = (-e[1], e[0])
                if _dot((pts[len(pts) // 2][0] - a[0], pts[len(pts) // 2][1] - a[1]), nrm) < 0:
                    nrm = (-nrm[0], -nrm[1])
                d = e if _dot(d, e) > 0 else (-e[0], -e[1])
                p0, base = _along(a, nrm, R), (a, nrm)
            else:
                p0, d, base = ft[1], ft[2] if _dot(d, ft[2]) > 0 else (-ft[2][0], -ft[2][1]), None
            if prims and prims[-1][0] == "L" and abs(_cross(prims[-1][2], d)) < 1e-6:
                prims[-1][3] = prims[-1][3] or base     # parallel neighbours (a side and the column-1 edge): one line
                continue
            prims.append(["L", p0, d, base])
        elif ft[0] == "V":
            prims.append(["A", ft[1], R, True, pts])
        else:
            prims.append(["A", None, f, False, pts])
    if prims[0][0] == "L" and prims[-1][0] == "L" and abs(_cross(prims[0][2], prims[-1][2])) < 1e-6:
        prims[0][3] = prims[0][3] or prims[-1][3]
        prims.pop()
    for i, p in enumerate(prims):              # fillet centres: R + f from both neighbours' S0 features
        if p[0] != "A" or p[3]:
            continue
        pts = p[4]
        (ax, ay), (bx, by), (cx, cy) = pts[0], pts[len(pts) // 2], pts[-1]
        dd = 2 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by))   # circumcentre of the run = rough centre
        if abs(dd) < 1e-9:
            print('DEGENERATE F RUN', pts[0], pts[len(pts)//2], pts[-1], len(pts))
            print([[ (round(q[(j+k)%len(q)][0],4),round(q[(j+k)%len(q)][1],4)) for k in (-1,0,1)] for q in feats for j,(a,b) in enumerate(q) if 185<a<200 and 105<b<120])
        guess = (((ax * ax + ay * ay) * (by - cy) + (bx * bx + by * by) * (cy - ay) + (cx * cx + cy * cy) * (ay - by)) / dd,
                 ((ax * ax + ay * ay) * (cx - bx) + (bx * bx + by * by) * (ax - cx) + (cx * cx + cy * cy) * (bx - ax)) / dd)
        D = R + f
        cands = []
        nb = [prims[i - 1], prims[(i + 1) % len(prims)]]
        lines = [(_along(q[3][0], q[3][1], D), (-q[3][1][1], q[3][1][0])) for q in nb if q[0] == "L"]
        circles = [q[1] for q in nb if q[0] == "A"]
        assert len(lines) + len(circles) == 2 and all(q[0] == "A" or q[3] for q in nb), "fillet next to " + repr(nb)
        if len(lines) == 2:
            cands = [_ll(lines[0][0], lines[0][1], lines[1][0], lines[1][1])]
        elif len(circles) == 2:
            (px, py), (qx, qy) = circles
            dist = math.dist(*circles)
            h = math.sqrt(max(D * D - dist * dist / 4, 0.0))
            e = _u((qx - px, qy - py))
            cands = [((px + qx) / 2 - s * h * e[1], (py + qy) / 2 + s * h * e[0]) for s in (1, -1)]
        else:
            (lp, ld), c = lines[0], circles[0]
            w = (lp[0] - c[0], lp[1] - c[1])
            b_, c_ = _dot(w, ld), _dot(w, w) - D * D
            cands = [_along(lp, ld, -b_ + s * math.sqrt(max(b_ * b_ - c_, 0.0))) for s in (1, -1)]
        p[1] = min(cands, key=lambda q: math.dist(q, guess))
        assert math.dist(p[1], guess) < 0.01, ("fillet centre", p[1], guess)

    def junction(a, b):
        if a[0] == "L" and b[0] == "L":
            return _ll(a[1], a[2], b[1], b[2])
        if a[0] == "L" or b[0] == "L":
            ln, c = (a, b[1]) if a[0] == "L" else (b, a[1])
            return _along(ln[1], ln[2], _dot((c[0] - ln[1][0], c[1] - ln[1][1]), ln[2]))
        cv, cf = (a[1], b[1]) if a[3] else (b[1], a[1])         # convex arc (about an S0 corner) meets a fillet
        return _along(cv, _u((cf[0] - cv[0], cf[1] - cv[1])), R)
    J = [junction(prims[i], prims[(i + 1) % len(prims)]) for i in range(len(prims))]
    out = []
    for i, p in enumerate(prims):
        s, e = J[i - 1], J[i]
        if p[0] == "L":
            if out and out[-1][0] == "line" and abs(_cross(_u((e[0] - out[-1][1][0], e[1] - out[-1][1][1])),
                                                           _u((s[0] - out[-1][1][0], s[1] - out[-1][1][1])))) < 1e-4:
                out[-1] = ("line", out[-1][1], e)       # (nearly) collinear neighbours, e.g. T1/T2: one line
            else:
                out.append(("line", s, e))
            continue
        c, r = p[1], p[2]
        a0, a1 = math.atan2(s[1] - c[1], s[0] - c[0]), math.atan2(e[1] - c[1], e[0] - c[0])
        ref = p[4][len(p[4]) // 2]
        aref = math.atan2(ref[1] - c[1], ref[0] - c[0])
        sw = (a1 - a0 + math.pi) % (2 * math.pi) - math.pi
        if ((aref - a0) % (2 * math.pi) if sw > 0 else (a0 - aref) % (2 * math.pi)) > abs(sw) + 1e-6:
            sw -= math.copysign(2 * math.pi, sw)                # the run goes the long way round
        am = a0 + sw / 2
        out.append(("arc", s, (c[0] + r * math.cos(am), c[1] + r * math.sin(am)), e, c, r))
    if out[0][0] == "line" and out[-1][0] == "line" and \
            abs(_cross(_u((out[0][2][0] - out[0][1][0], out[0][2][1] - out[0][1][1])),
                       _u((out[-1][2][0] - out[-1][1][0], out[-1][2][1] - out[-1][1][1])))) < 1e-4:
        out[0] = ("line", out[-1][1], out[0][2]); out.pop()
    for i, o in enumerate(out):                # closed chain (tools/check_outline.py compares it with the caps)
        assert math.dist(o[-1] if o[0] == "line" else o[3], out[(i + 1) % len(out)][1]) < 1e-9
    return board_sp, out


OUTLINE, OUTLINE_EDGES = board_outline()
PLATE_OUTLINE_EDGES = board_outline(RIM + CASE_GAP + CASE_WALL)[1]     # plate = case outer outline
_bb = OUTLINE.BBox()
assert abs(pcbnew.ToMM(_bb.GetWidth()) - BOARD_W) < 0.01 and abs(pcbnew.ToMM(_bb.GetTop()) - KY0 - BY) < 0.01
BOARD_H = round(pcbnew.ToMM(_bb.GetHeight()), 3)
OUTLINE_PTS = _kpts(OUTLINE.Outline(0))        # dense polygon (key-area mm), arcs to 0.2 um
for _e in OUTLINE_EDGES:
    if _e[0] == "line":
        edge_line(KX0 + _e[1][0], KY0 + _e[1][1], KX0 + _e[2][0], KY0 + _e[2][1])
    else:
        edge_arc(*((KX0 + x, KY0 + y) for x, y in _e[1:4]))

# ================================================================ KEY -> MUX CHANNEL
# Which mux a key is on comes from placement.json (KEY_MUX); the channel (Y0..Y7) is dealt in the MUXES section from
# the real pad positions: every mux's 8 inputs sit on its two pad rows, one facing up, one down, and the key goes to
# the pad nearest its SENSE node (an exact assignment).  The firmware table (libhmk-analog.json) is generated from this.
mux_slot = {}                                    # key index -> (mux, channel); filled in the MUXES section
MUX_SPARE_PADS = {}                              # mux -> input pads left over (tied to GND)

# ================================================================ PER-KEY
SENSOR_SYMBOL = {"1": (SENSOR_PART["supply_pin"], "power_in"), "2": ("OUT", "output"), "3": ("GND", "power_in")}
for i, key in enumerate(KEYS):
    kid = key["id"]
    n = i + 1
    place(switch_placeholder("SW%d" % n, kid), key["x"], key["y"], key["rot"], "F")
    rot = UK.sensor_rot(key)                       # the sensor + passives turn with the switch (see underkeys.py)
    skey = dict(key, rot=rot)
    sx, sy = local(skey, *SENSOR_OFFSET)
    u = add(("Package_TO_SOT_SMD", "SOT-23"), "U%d" % n, SENSOR_PART["value"], sx, sy, rot,
            SENSOR_SIDE, [], SENSOR_SYMBOL)
    for pad, f in SENSOR_PINS.items():
        conn(u, pad, {"OUT": "RAW_%s" % kid}.get(f, f))
    row = {}
    for name in PASSIVE_DX:
        row[name] = local(skey, SENSOR_OFFSET[0] + PASSIVE_DX[name], SENSOR_OFFSET[1] + PASSIVE_ROW_DY)
    # HARD RULE (owner): every switch goes in the same way round.  In the key's own frame (thumbs: with their tilt) the Hall
    # sensor is SOUTH of the centre (toward the typist) and the LED window NORTH (toward the USB-C).  Also in check_leds.py.
    _lx, _ly = pad_xy(u, "3")                # any pad: only the side matters here
    _a = math.radians(key["rot"])
    assert rot == key["rot"] and -(sx - key["x"]) * math.sin(_a) + (sy - key["y"]) * math.cos(_a) > 4.0, ("sensor not south", kid)
    add(C0805, "C%d" % n, "100n", *row["Cdec"], rot, SENSOR_SIDE, [("1", "+3V3S"), ("2", "GND")])
    add(R0805, "R%d" % n, RFLT_VALUE, *row["Rflt"], rot, SENSOR_SIDE,
        [("1", "RAW_%s" % kid), ("2", "SENSE_%s" % kid)])
    add(C0805, "C%d" % (100 + n), CFLT_VALUE, *row["Cflt"], rot, SENSOR_SIDE,   # SENSE on the
        [("1", "GND"), ("2", "SENSE_%s" % kid)])                                     # bottom pad

# ================================================================ MUXES
MUX_SYMBOL = {pad: (f, {"VCC": "power_in", "GND": "power_in", "A": "input", "B": "input",
                        "C": "input", "INH": "input"}.get(f, "passive"))
              for pad, f in MUX_PINS.items()}
import numpy as np  # noqa: E402
OCC = UK.build(margin=0.4)                      # bottom-side obstacles in the key area (key parts, switch holes)
_bx = UK.X0 + (np.arange(UK.NX) + 0.5) * UK.RES
_by = UK.Y0 + (np.arange(UK.NY) + 0.5) * UK.RES
_in_ol = _grow(OUTLINE, -2.0)        # 2.0: courtyards stay clear of the rim ring and its stitching vias
INNER = np.zeros((UK.NY, UK.NX), bool)     # inside the real outline (thumb pockets included), 2 mm in
for _i in range(UK.NY):
    for _j in range(UK.NX):
        INNER[_i, _j] = _in_ol.Contains(P(float(_bx[_j]), float(_by[_i])))


def mark_fp(fp, m=0.35):
    """mark a placed footprint's courtyard (or bounding box) as occupied in OCC"""
    layer = pcbnew.B_CrtYd if fp.GetLayer() == pcbnew.B_Cu else pcbnew.F_CrtYd
    c = fp.GetCourtyard(layer)
    bb = c.BBox() if c.OutlineCount() else fp.GetBoundingBox(False, False)
    x0, x1 = pcbnew.ToMM(bb.GetLeft()) - KX0, pcbnew.ToMM(bb.GetRight()) - KX0
    y0, y1 = pcbnew.ToMM(bb.GetTop()) - KY0, pcbnew.ToMM(bb.GetBottom()) - KY0
    UK._fill(OCC, [(x0, y0), (x1, y0), (x1, y1), (x0, y1)], m)


def fp_rect(fp):
    layer = pcbnew.B_CrtYd if fp.GetLayer() == pcbnew.B_Cu else pcbnew.F_CrtYd
    c = fp.GetCourtyard(layer)
    bb = c.BBox() if c.OutlineCount() else fp.GetBoundingBox(False, False)
    return (pcbnew.ToMM(bb.GetLeft()) - KX0, pcbnew.ToMM(bb.GetTop()) - KY0,
            pcbnew.ToMM(bb.GetRight()) - KX0, pcbnew.ToMM(bb.GetBottom()) - KY0)


_OFFS = sorted(((dx * 0.5, dy * 0.5) for dx in range(-90, 91) for dy in range(-90, 91)), key=lambda o: o[0] ** 2 + o[1] ** 2)


def sat(spec, ref, value, anchor, nets, rots=(0, 90), symbol=None, hide=True, margin=0.45, side="B", reach=45.0, occ=None,
        inner=None):
    """Place a part at the free spot nearest `anchor` (key-area mm) on the bottom side, trying every rotation in `rots`
    (clockwise degrees); mark it occupied.  spec = (lib, footprint name) or a ready FOOTPRINT."""
    fp = spec if not isinstance(spec, tuple) else load(*spec)
    place(fp, anchor[0], anchor[1], rots[0], side, ref, value, hide)
    free = UK.Free((OCC if occ is None else occ) | ~(INNER if inner is None else inner))
    best = None
    for r in rots:
        fp.SetOrientationDegrees(-r)
        x0, y0, x1, y1 = fp_rect(fp)
        cx, cy = (x0 + x1) / 2 - anchor[0], (y0 + y1) / 2 - anchor[1]      # courtyard centre vs the part origin
        w, h = x1 - x0 + 2 * margin, y1 - y0 + 2 * margin
        for dx, dy in _OFFS:
            if dx * dx + dy * dy > reach * reach:
                break
            px, py = anchor[0] + dx, anchor[1] + dy
            if free.fits(px + cx - w / 2, py + cy - h / 2, px + cx + w / 2, py + cy + h / 2):
                d = dx * dx + dy * dy
                if best is None or d < best[0]:
                    best = (d, r, px, py)
                break
    assert best, ("no free spot for", ref, anchor)
    _, r, px, py = best
    fp.SetOrientationDegrees(-r)
    fp.SetPosition(P(px, py))
    register(fp, symbol)
    for pad, n_ in nets:
        conn(fp, pad, n_)
    mark_fp(fp, 0.0)
    return fp


def dist(a, b):
    return math.hypot(a[0] - b[0], a[1] - b[1])


for m, (mx, my) in enumerate(MUX_POS):
    fp = add(MUX_FOOTPRINT, "U%d" % (201 + m), MUX_PART, mx, my, MUX_ROT, "B", [], MUX_SYMBOL)
    in_pads = [pad for pad, f in MUX_PINS.items() if f.startswith("Y")]
    keys_m = [i for i, k in enumerate(KEYS) if KEY_MUX[k["id"]] == m]
    assert len(keys_m) <= MUX_CH
    cost = np.array([[dist(pad_xy(board.FindFootprintByReference("R%d" % (i + 1)), "2"), pad_xy(fp, pad)) for pad in in_pads] for i in keys_m])
    if m == 0:                                  # R1C1: the bootloader key, on Y0 (pad 13) of mux 0
        ib = [KEYS[i]["id"] for i in keys_m].index("R1C1")
        cost[ib, :] += 1e6
        cost[ib, in_pads.index("13")] -= 1e6
    got = UK.hungarian(cost)
    # the channel of every key is part of the firmware's key map (libhmk matrix): it stays what the routed rev A / B board has, wherever the mux sits
    _kn = {k["id"]: n + 1 for n, k in enumerate(layout["keys"])}
    _fixed = [PLACEMENT["mux_matrix"][m].index(_kn[KEYS[i]["id"]]) for i in keys_m]
    got = [in_pads.index(next(pad for pad in in_pads if MUX_PINS[pad] == "Y%d" % ch)) for ch in _fixed]
    taken = {}
    for i, j in zip(keys_m, got):
        mux_slot[i] = (m, int(MUX_PINS[in_pads[j]][1:]))
        taken[in_pads[j]] = i
    MUX_SPARE_PADS[m] = [p_ for p_ in in_pads if p_ not in taken]
    for pad, f in MUX_PINS.items():
        if f.startswith("Y"):
            conn(fp, pad, "SENSE_%s" % KEYS[taken[pad]]["id"] if pad in taken else "GND")      # spares to GND
        elif f == "COM":
            conn(fp, pad, "MUX%d_OUT" % m)
        elif f in ("A", "B", "C"):
            conn(fp, pad, "MUX_S%d" % "ABC".index(f))
        elif f in ("INH", "GND"):
            conn(fp, pad, "GND")
        elif f == "VCC":
            conn(fp, pad, "+3V3S")
    mark_fp(fp, 0.3)
assert len(mux_slot) == len(KEYS) == 76
_KEYNUM = {k["id"]: n + 1 for n, k in enumerate(layout["keys"])}    # key number = position in layout.json (what firmware/common/keygen.rs reads), NOT the sorted KEYS order
matrix = [[0] * MUX_CH for _ in range(N_MUX)]      # libhmk keyboard.json: [input][select]
for i, (m, ch) in mux_slot.items():
    matrix[m][ch] = _KEYNUM[KEYS[i]["id"]]
# ================================================================ MCU
MCU_SYMBOL = {}
for pad, name in MCU_PIN_NAMES.items():
    pad = str(pad)
    if name in ("VDD", "VSS", "VDDA", "VSSA", "VREF+", "VBAT", "VDDPHYHS"):
        t = "power_in"
    elif name in ("VCAP_1", "VCAP_2", "VDD12OTGHS"):
        t = "power_out"                  # internal regulator outputs (only a capacitor on them)
    elif name in ("OTG_HS_REXT",):
        t = "passive"
    elif name in ("BOOT0",):
        t = "input"
    else:
        t = "bidirectional"
    MCU_SYMBOL[pad] = (name, t)


def extend_toes(fp, extra, skip=()):
    """Lengthen every QFP pad outward by `extra` mm (hand soldering) and redraw the courtyard.
    Works in footprint-local coordinates, before placement."""
    for pad in fp.Pads():
        if pad.GetNumber() in skip:
            continue
        pos, size = pad.GetPosition(), pad.GetSize()
        if size.x > size.y:      # left/right rows: long in x
            pad.SetSize(VECTOR2I(size.x + mm(extra), size.y))
            pad.SetPosition(VECTOR2I(pos.x + int(math.copysign(mm(extra) / 2, pos.x)), pos.y))
        else:
            pad.SetSize(VECTOR2I(size.x, size.y + mm(extra)))
            pad.SetPosition(VECTOR2I(pos.x, pos.y + int(math.copysign(mm(extra) / 2, pos.y))))
    for g in list(fp.GraphicalItems()):
        if g.GetLayer() == pcbnew.F_CrtYd:
            fp.Remove(g)
    reach = max(max(abs(p.GetPosition().x) + p.GetSize().x / 2, abs(p.GetPosition().y) + p.GetSize().y / 2)
                for p in fp.Pads()) + mm(0.25)
    cy = pcbnew.PCB_SHAPE(fp)
    cy.SetShape(pcbnew.SHAPE_T_RECT)
    cy.SetStart(VECTOR2I(-int(reach), -int(reach))); cy.SetEnd(VECTOR2I(int(reach), int(reach)))
    cy.SetLayer(pcbnew.F_CrtYd); cy.SetWidth(mm(0.05))
    fp.Add(cy)


def xtal_footprint():
    """Datasheet 3225 land (KiCad Crystal_SMD_3225-4Pin_3.2x2.5mm: 1.4 x 1.2 pads) with every pad lengthened
    XTAL_PAD_EXT mm outward along the long side, courtyard = pads + 0.25 mm."""
    fp = load("Crystal", "Crystal_SMD_3225-4Pin_3.2x2.5mm")
    e = mm(XTAL_PAD_EXT)
    for pad in fp.Pads():
        pos, size = pad.GetPosition(), pad.GetSize()
        pad.SetSize(VECTOR2I(size.x + e, size.y))
        pad.SetPosition(VECTOR2I(pos.x + int(math.copysign(e / 2, pos.x)), pos.y))
    for g in list(fp.GraphicalItems()):
        if g.GetLayer() in (pcbnew.F_CrtYd, pcbnew.F_SilkS):
            fp.Remove(g)                       # silk redrawn below (the old lines touch the longer pads)
    rx = max(abs(p.GetPosition().x) + p.GetSize().x / 2 for p in fp.Pads()) + mm(0.25)
    ry = max(abs(p.GetPosition().y) + p.GetSize().y / 2 for p in fp.Pads()) + mm(0.25)
    cy = pcbnew.PCB_SHAPE(fp)
    cy.SetShape(pcbnew.SHAPE_T_RECT)
    cy.SetStart(VECTOR2I(-int(rx), -int(ry))); cy.SetEnd(VECTOR2I(int(rx), int(ry)))
    cy.SetLayer(pcbnew.F_CrtYd); cy.SetWidth(mm(0.05))
    fp.Add(cy)
    dot = pcbnew.PCB_SHAPE(fp)                 # pin-1 mark outside pad 1's corner
    p1 = fp.FindPadByNumber("1")
    dot.SetShape(pcbnew.SHAPE_T_CIRCLE)
    c = VECTOR2I(int(p1.GetPosition().x + math.copysign(p1.GetSize().x / 2 - mm(0.2), p1.GetPosition().x)),
                 int(p1.GetPosition().y + math.copysign(p1.GetSize().y / 2 + mm(0.35), p1.GetPosition().y)))
    dot.SetCenter(c); dot.SetEnd(VECTOR2I(c.x + mm(0.1), c.y))
    dot.SetLayer(pcbnew.F_SilkS); dot.SetWidth(mm(0.2)); dot.SetFilled(True)
    fp.Add(dot)
    fp.SetFPID(pcbnew.LIB_ID("steno_fp", XTAL_FP_NAME))
    return fp


def mcu_courtyard(fp):
    """replace the square courtyard by the part's own outline plus 0.25 mm: the 14 x 14 body (+ 0.25) and the four lead rows;
    the 2.5 x 2.5 corners of the square hold nothing (an LED and its pads may sit there)"""
    for g in list(fp.GraphicalItems()):
        if g.GetLayer() == pcbnew.F_CrtYd:
            fp.Remove(g)
    a, b, c = MCU_HALF - 0.02, MCU_BODY_HALF, MCU_LEAD_HALF
    pts = [(c, -a), (c, -b), (b, -b), (b, -c), (a, -c), (a, c), (b, c), (b, b), (c, b), (c, a),
           (-c, a), (-c, b), (-b, b), (-b, c), (-a, c), (-a, -c), (-b, -c), (-b, -b), (-c, -b), (-c, -a)]
    for p, q in zip(pts, pts[1:] + pts[:1]):
        s_ = pcbnew.PCB_SHAPE(fp)
        s_.SetShape(pcbnew.SHAPE_T_SEGMENT)
        s_.SetStart(VECTOR2I(mm(p[0]), mm(p[1]))); s_.SetEnd(VECTOR2I(mm(q[0]), mm(q[1])))
        s_.SetLayer(pcbnew.F_CrtYd); s_.SetWidth(mm(0.05))
        fp.Add(s_)


def mcu_footprint():
    fp = load(*MCU_FOOTPRINT)
    extend_toes(fp, MCU_TOE_EXTRA)
    mcu_courtyard(fp)
    fp.SetFPID(pcbnew.LIB_ID("steno_fp", MCU_FOOTPRINT[1] + "_HandSolder"))
    return fp


mcu = mcu_footprint()
place(mcu, *MCU_POS, MCU_ROT, "B", "U300", MCU_PART, True)
register(mcu, MCU_SYMBOL)
# The cluster (drawn for CLU_K = 0: USB HS pins 51-75 west, crystal / PA0-PA3 east, ADC / selects south, BOOT0 north)
# is turned by CLU_K * 90 degrees: USB east, crystal / PA0-PA3 west, ADC / selects north, BOOT0 south
assert (pad_xy(mcu, "56")[0] - MCU_POS[0]) * CLU_S < -5 and (pad_xy(mcu, "12")[0] - MCU_POS[0]) * CLU_S > 5
assert (pad_xy(mcu, "31")[1] - MCU_POS[1]) * CLU_S > 5 and (pad_xy(mcu, "94")[1] - MCU_POS[1]) * CLU_S < -5
_cb = mcu.GetCourtyard(pcbnew.B_CrtYd).BBox()
assert abs(pcbnew.ToMM(_cb.GetWidth()) / 2 - MCU_HALF) < 0.04, pcbnew.ToMM(_cb.GetWidth())
if os.environ.get("MCU_DEBUG"):
    _co = mcu.GetCourtyard(pcbnew.B_CrtYd).Outline(0)
    print([(round(pcbnew.ToMM(_co.CPoint(i).x) - KX0 - MCU_POS[0], 2), round(pcbnew.ToMM(_co.CPoint(i).y) - KY0 - MCU_POS[1], 2)) for i in range(_co.PointCount())])
for pad, (_, n_) in sorted(MCU_PINS.items(), key=lambda kv: int(kv[0])):
    conn(mcu, pad, n_)
for _a, _b in ((MCU_HALF, MCU_LEAD_HALF), (MCU_LEAD_HALF, MCU_HALF), (MCU_BODY_HALF, MCU_BODY_HALF)):      # the cross is an obstacle
    UK._fill(OCC, [(MCU_POS[0] + sx * _a, MCU_POS[1] + sy * _b) for sx, sy in ((-1, -1), (1, -1), (1, 1), (-1, 1))], 0.1)



# ================================================================ USB-C (back edge, bottom side)
J1_SYMBOL = {p: (n_, "passive") for p, n_ in (
    ("A1", "GND"), ("A12", "GND"), ("B1", "GND"), ("B12", "GND"), ("SH", "SHIELD"),
    ("A4", "VBUS"), ("A9", "VBUS"), ("B4", "VBUS"), ("B9", "VBUS"), ("A5", "CC1"), ("B5", "CC2"),
    ("A6", "D+"), ("B6", "D+"), ("A7", "D-"), ("B7", "D-"), ("A8", "SBU1"), ("B8", "SBU2"))}
# orientation: the receptacle body runs toward +y in the footprint; turn it so the mouth faces the
# back edge (-y), centre it on USB_X, then slide it so the footprint's "PCB Edge" fab line (6.1 mm in
# front of the A pin row) sits on the back board edge: the shell overhangs the edge by about 2.5 mm.
usb = add(USB_FOOTPRINT, "J1", "USB4105-GF-A-060", USB_X, BY + 10.0, 0, "B", [], J1_SYMBOL)
for rot in (0, 90, 180, 270):
    usb.SetOrientationDegrees(-rot)
    bb = usb.GetCourtyard(pcbnew.B_CrtYd).BBox()
    a0, a12 = usb.FindPadByNumber("A1").GetPosition(), usb.FindPadByNumber("A12").GetPosition()
    if abs(a0.y - a12.y) < mm(0.01) and a0.y - bb.GetTop() > bb.GetBottom() - a0.y:
        break                      # pin rows horizontal, body toward -y (the back edge)
a0, a12 = usb.FindPadByNumber("A1").GetPosition(), usb.FindPadByNumber("A12").GetPosition()
assert abs(a0.y - a12.y) < mm(0.01), "USB-C orientation search failed"
usb.Move(VECTOR2I(mm(KX0 + USB_X) - (a0.x + a12.x) // 2,
                  mm(KY0 + BY + USB_EDGE_FROM_A_ROW) - a0.y))
conn(usb, "A4", "VBUS_RAW"); conn(usb, "A9", "VBUS_RAW"); conn(usb, "B4", "VBUS_RAW"); conn(usb, "B9", "VBUS_RAW")
for pad in ("A1", "A12", "B1", "B12", "SH"):
    conn(usb, pad, "GND")
# the four wide GND contacts sit 0.175 mm from the footprint's own locating holes (0.2 mm rule): trim 0.06 mm off the hole side
_npth = [q for q in usb.Pads() if q.GetNumber() == ""]
for q in usb.Pads():
    if q.GetNumber() in ("A1", "A12", "B1", "B12"):
        n_ = min(_npth, key=lambda h: (h.GetPosition().x - q.GetPosition().x) ** 2 + (h.GetPosition().y - q.GetPosition().y) ** 2)
        sy = 1 if q.GetPosition().y > n_.GetPosition().y else -1
        q.SetSize(VECTOR2I(q.GetSize().x, q.GetSize().y - mm(0.06)))
        q.SetPosition(VECTOR2I(q.GetPosition().x, q.GetPosition().y + sy * mm(0.03)))
for p_ in usb.Pads():                     # contacts solid to the pours; the shield stakes too (a thermal relief starves there)
    if p_.GetNumber() in ("A1", "A12", "B1", "B12"):
        p_.SetLocalZoneConnection(pcbnew.ZONE_CONNECTION_FULL)
    elif p_.GetNumber() == "SH":                  # thermal relief here is "starved" (no room for two spokes): stays solid
        p_.SetLocalZoneConnection(pcbnew.ZONE_CONNECTION_FULL)
for pad in ("A6", "B6"):                 # _J: connector side of the USB switch U304; USB_DP / DM go on to the MCU
    conn(usb, pad, "USB_DP_J")
for pad in ("A7", "B7"):
    conn(usb, pad, "USB_DM_J")
conn(usb, "A5", "CC1"); conn(usb, "B5", "CC2")
mark_fp(usb, 0.4)
U304_AT = (117.6, 19.8)                 # key-area mm
# ================================================================ USB SWITCH (first flash over the USB-C)
# The F723's ROM USB loader only listens on PA11 / PA12; the connector goes to the HS PHY (PB14 / PB15).  U304 onsemi
# FSUSB42MUX (MSOP-10; datasheet FSUSB42/D rev 3: -3 dB 720 MHz, CON 3.7 pF, RON 3.9 ohm typ, USB pins 5.25 V tolerant
# with VCC off, VIH 1.3 V / VIL 0.5 V, SEL <= VCC and never floating) sits inline behind the ESD part.  SEL = BOOT0
# (10 k R331 holds it low: HS pins; PP1 bridged: 3.15 V, FS pins and TP13 / TP14); /OE to GND.  AN2606 rev 71 section 44:
# the ROM DFU needs PA11 / PA12 and an HSE of 4-26 MHz (25 MHz here), no VBUS sensing and no external pull-up.
# The two channels are alike: D- uses channel "+" and D+ channel "-", so the pair passes without a crossing.
# Fixed place on the pair's vertical run in the gap between key columns 6 and 7 (tools/route_usb.py draws the copper).
_sw = load("Package_SO", "MSOP-10_3x3mm_P0.5mm")
place(_sw, *U304_AT, 90, "B", "U304", "FSUSB42MUX", True)
register(_sw, {"1": ("VCC", "power_in"), "2": ("SEL", "input"), "3": ("D+", "passive"), "4": ("D-", "passive"),
               "5": ("GND", "power_in"), "6": ("HSD1-", "passive"), "7": ("HSD1+", "passive"), "8": ("HSD2-", "passive"),
               "9": ("HSD2+", "passive"), "10": ("~{OE}", "input")})
for _p, _n in (("1", "+3V3"), ("2", "BOOT0"), ("3", "USB_DM_J"), ("4", "USB_DP_J"), ("5", "GND"), ("6", "USB_DP"),
               ("7", "USB_DM"), ("8", "USB_FS_DP"), ("9", "USB_FS_DM"), ("10", "GND")):
    conn(_sw, _p, _n)
mark_fp(_sw, 0.4)

mark_fp(add(C0603, "C331", "100n", 115.0, 19.5, 90, "B", [("1", "+3V3"), ("2", "GND")]), 0.1)

# ================================================================ STANDOFF HOLES
def standoff(ref):
    """M2 standoff hole: NPTH + bottom courtyard (radius = hole + 0.5 mm)"""
    fp = pcbnew.FOOTPRINT(board)
    fp.SetFPID(pcbnew.LIB_ID("steno_fp", "Standoff_M2"))
    fp.SetReference(ref); fp.SetValue("standoff M2")
    fp.Reference().SetVisible(False); fp.Value().SetVisible(False)
    pad = pcbnew.PAD(fp)
    pad.SetAttribute(pcbnew.PAD_ATTRIB_NPTH); pad.SetShape(pcbnew.PAD_SHAPE_CIRCLE)
    d = mm(STANDOFF_DRILL)
    pad.SetSize(VECTOR2I(d, d)); pad.SetDrillSize(VECTOR2I(d, d))
    fp.Add(pad)
    # courtyard on the bottom only: the holes sit in the webs between key openings, where the
    # top-side switch placeholders' 17 mm courtyards (1 mm apart) would always overlap a top circle
    c = pcbnew.PCB_SHAPE(fp)
    c.SetShape(pcbnew.SHAPE_T_CIRCLE)
    c.SetCenter(VECTOR2I(0, 0)); c.SetEnd(VECTOR2I(mm(STANDOFF_DRILL / 2 + 0.5), 0))
    c.SetLayer(pcbnew.B_CrtYd); c.SetWidth(mm(0.05))
    fp.Add(c)
    return fp


for i, (hx, hy) in enumerate(STANDOFFS):
    place(standoff("H%d" % (i + 1)), hx, hy, 0, "F")

for _x, _y in STANDOFFS:
    UK._fill(OCC, [(_x + sx * 1.6, _y + sy * 1.6) for sx, sy in ((-1, -1), (1, -1), (1, 1), (-1, 1))], 0.0)


# the USB pair's B.Cu copper (tools/route_usb.py): connector -> ESD, ESD -> switch, switch -> vias, vias -> MCU pins 56 / 57
USB_ROOM = [(110.6, 4.6, 115.0, 7.4), (112.3, 7.0, 113.5, 11.4), (112.4, 15.2, 118.6, 17.0), (117.2, 22.2, 119.9, 25.4), (124.4, 98.4, 128.4, 101.6)]
for _x0, _y0, _x1, _y1 in USB_ROOM:
    UK._fill(OCC, [(_x0, _y0), (_x1, _y0), (_x1, _y1), (_x0, _y1)], 0.0)
ESD_AT = (113.95, 13.2)          # key-area mm: below H22, between the sensor rows of R1C6 and R1C7
for _r in (90, 270):                                       # D- (pin 1) must be the top left pad
    _esd = add(("Package_TO_SOT_SMD", "SOT-23-6"), "U303", "USBLC6-2SC6", *ESD_AT, _r, "B", [])
    _p1, _p3 = pad_xy(_esd, "1"), pad_xy(_esd, "3")
    if _p1[0] < ESD_AT[0] and _p1[1] < ESD_AT[1]:
        break
    board.Remove(_esd)
else:
    raise AssertionError("ESD orientation search failed")
register(_esd)
for _p, _n in (("1", "USB_DM_J"), ("6", "USB_DM_J"), ("3", "USB_DP_J"), ("4", "USB_DP_J"), ("2", "GND"), ("5", "VBUS_RAW")):
    conn(_esd, _p, _n)
mark_fp(_esd, 0.2)
# ================================================================ PER-KEY RGB LEDS (experimental branch leds-pcb; docs/leds.md)
# One SK6812MINI-E per key that has room (pcb/led-chain.json, tools/led_chain.py), reverse mounted on the UNDERSIDE with its lens
# looking up through a routed cut-out under the switch's RGB window (tools/led_sites.py has the geometry and the evidence).  Daisy chain
# in the order of led_chain.py, 5 V from VBUS through a TPS2553 load switch (current limit, soft start, off at reset), 3.3 V -> 5 V
# data shifter on PB5 (SPI1_MOSI).  Placed last: nothing placed before moves (tools/add_parts.py applies this as a delta to the routed board).
LED_STRIP = PLACEMENT["leds"]["strip"]          # ref -> [x, y, rotation]: free spots measured on the routed board (placement.json "leds")
_KEYBY = {k["id"]: k for k in KEYS}
_NOF = {k["id"]: i + 1 for i, k in enumerate(KEYS)}


def led_footprint(ref):
    """SK6812MINI-E reverse mounted: the pads of KiCad's official footprint (led_sites.LIB_FP), our routed window
    (led_sites.py says why not the library's), this board's courtyard, body outline and pin-1 dot"""
    lib = load(*LS.LIB_FP)
    fp = pcbnew.FOOTPRINT(board)
    fp.SetFPID(pcbnew.LIB_ID("steno_fp", LS.LED_FP_NAME))
    fp.SetReference(ref)
    fp.SetValue(LS.LED_NAME)
    fp.Reference().SetVisible(False)
    fp.Value().SetVisible(False)
    fp.SetAttributes(pcbnew.FP_SMD)
    for src in lib.Pads():
        num = src.GetNumber()
        assert abs(pcbnew.ToMM(src.GetPosition().x) - LS.PADS[num][0]) < 0.001 and abs(pcbnew.ToMM(src.GetPosition().y) - LS.PADS[num][1]) < 0.001, num
        pad = pcbnew.PAD(fp)
        pad.SetAttribute(pcbnew.PAD_ATTRIB_SMD)
        pad.SetShape(src.GetShape(pcbnew.F_Cu))
        if src.GetShape(pcbnew.F_Cu) == pcbnew.PAD_SHAPE_ROUNDRECT:
            pad.SetRoundRectRadiusRatio(pcbnew.F_Cu, src.GetRoundRectRadiusRatio(pcbnew.F_Cu))
        pad.SetSize(src.GetSize(pcbnew.F_Cu))
        pad.SetLayerSet(pcbnew.PAD.SMDMask())
        pad.SetPosition(src.GetPosition())
        pad.SetNumber(num)
        fp.Add(pad)
    hw, hh, r, ey = LS.CUT_W / 2, LS.CUT_H / 2, LS.CUT_R, LS.EAR_Y
    ex = hw - r                                           # corner relief centres (+-ex, +-ey)
    jx = ex - math.sqrt(r * r - (hh - ey) ** 2)           # where a relief meets the flat north / south edge
    def seg(a, b):
        s = pcbnew.PCB_SHAPE(fp)
        s.SetShape(pcbnew.SHAPE_T_SEGMENT)
        s.SetStart(VECTOR2I(mm(a[0]), mm(a[1])))
        s.SetEnd(VECTOR2I(mm(b[0]), mm(b[1])))
        s.SetLayer(pcbnew.Edge_Cuts)
        s.SetWidth(mm(0.1))
        fp.Add(s)

    def arc(a, m, b):
        s = pcbnew.PCB_SHAPE(fp)
        s.SetShape(pcbnew.SHAPE_T_ARC)
        s.SetArcGeometry(*(VECTOR2I(mm(x), mm(y)) for x, y in (a, m, b)))
        s.SetLayer(pcbnew.Edge_Cuts)
        s.SetWidth(mm(0.1))
        fp.Add(s)
    mid = math.atan2(hh - ey, jx - ex) / 2
    for sx in (-1, 1):
        for sy in (-1, 1):                                # one arc per corner, from the side edge round to the flat edge
            arc((sx * hw, sy * ey), (sx * (ex + r * math.cos(mid)), sy * (ey + r * math.sin(mid))), (sx * jx, sy * hh))
        seg((sx * hw, -ey), (sx * hw, ey))
        seg((-jx, sx * hh), (jx, sx * hh))
    cy = pcbnew.PCB_SHAPE(fp)
    cy.SetShape(pcbnew.SHAPE_T_RECT)
    cy.SetStart(VECTOR2I(mm(-LS.COURT_W / 2), mm(-LS.COURT_H / 2))); cy.SetEnd(VECTOR2I(mm(LS.COURT_W / 2), mm(LS.COURT_H / 2)))
    cy.SetLayer(pcbnew.F_CrtYd); cy.SetWidth(mm(0.05))
    fp.Add(cy)
    body = pcbnew.PCB_SHAPE(fp)                  # drawing only: the 3.2 x 2.8 body above the leads
    body.SetShape(pcbnew.SHAPE_T_RECT)
    body.SetStart(VECTOR2I(mm(-1.6), mm(-1.4))); body.SetEnd(VECTOR2I(mm(1.6), mm(1.4)))
    body.SetLayer(pcbnew.F_Fab); body.SetWidth(mm(0.1))
    fp.Add(body)
    dot = pcbnew.PCB_SHAPE(fp)                   # pin-1 (GND) dot, outside the pad by the silk gap
    dot.SetShape(pcbnew.SHAPE_T_CIRCLE)
    dot.SetCenter(VECTOR2I(mm(-LS.PAD_X), mm(LS.PAD_Y + LS.PAD_H / 2 + 0.3 + 0.3)))
    dot.SetEnd(VECTOR2I(mm(-LS.PAD_X + 0.3), mm(LS.PAD_Y + LS.PAD_H / 2 + 0.3 + 0.3)))
    dot.SetLayer(pcbnew.F_SilkS); dot.SetWidth(mm(0.15)); dot.SetFilled(True)
    fp.Add(dot)
    return fp


LED_SYMBOL = {"1": ("GND", "power_in"), "2": ("DIN", "input"), "3": ("VDD", "power_in"), "4": ("DOUT", "output")}


def _site_poly(skey, cy, hw, hh):
    """rectangle (key-area mm) in the key's sensor frame: centre (0, cy), half sizes hw, hh"""
    pts = [local(skey, sx * hw, cy + sy * hh) for sx, sy in ((-1, -1), (1, -1), (1, 1), (-1, 1))]
    ps = pcbnew.SHAPE_POLY_SET()
    ps.NewOutline()
    for x, y in pts:
        v = P(x, y)
        ps.Append(v.x, v.y)
    return ps


def _hits(region, own=()):
    """refs of the placed parts (bottom courtyards, any pad box, drilled holes) that touch the polygon `region`"""
    out = set()
    for f in board.GetFootprints():
        ref = f.GetReference()
        if ref in own:
            continue
        shapes = []
        if f.GetLayer() == pcbnew.B_Cu:
            c = f.GetCourtyard(pcbnew.B_CrtYd)
            if c.OutlineCount():
                shapes.append(c)
        for p in f.Pads():
            if p.GetAttribute() == pcbnew.PAD_ATTRIB_NPTH:      # a round hole: its circle, not its box (the thumbs are turned)
                c_, r_ = p.GetPosition(), p.GetDrillSize().x / 2
                ps = pcbnew.SHAPE_POLY_SET()
                ps.NewOutline()
                for k_ in range(32):
                    ps.Append(int(c_.x + r_ * math.cos(k_ * math.pi / 16)), int(c_.y + r_ * math.sin(k_ * math.pi / 16)))
                shapes.append(ps)
            elif f.GetLayer() == pcbnew.B_Cu or p.HasHole():
                bb = p.GetBoundingBox()
                ps = pcbnew.SHAPE_POLY_SET()
                ps.NewOutline()
                for x, y in ((bb.GetLeft(), bb.GetTop()), (bb.GetRight(), bb.GetTop()), (bb.GetRight(), bb.GetBottom()), (bb.GetLeft(), bb.GetBottom())):
                    ps.Append(x, y)
                shapes.append(ps)
        for sh in shapes:
            tmp = pcbnew.SHAPE_POLY_SET(region)
            tmp.BooleanIntersection(sh)
            if tmp.OutlineCount():
                out.add(ref)
                break
    return out


# 1. every key has an LED: nothing fixed (sensor parts, switch holes, MCU, muxes, J1, U304, standoffs) may sit in a window
_dark = {}
for _k in KEYS:
    _sk = dict(_k, rot=UK.sensor_rot(_k))
    _site = _site_poly(_sk, -LS.LED_DY, 3.7, 1.9)
    _h = _hits(_site)
    _out = pcbnew.SHAPE_POLY_SET(_site)
    _out.BooleanSubtract(OUTLINE)
    if _out.OutlineCount():
        _h.add("outline")
    if _h:
        _dark[_k["id"]] = sorted(_h)
print("DARK", _dark, flush=True)
assert not _dark or os.environ.get("STENO_ANYDARK"), ("a fixed part sits in an LED window", _dark)

# 3. the LEDs, in chain order, each with its 100 nF
LED_CHAIN = LC.chain(layout)
# LEDs whose 100 nF goes beyond the VDD pad in y (not beside it in x): its row would cut the MCU's MUX5..8_OUT escape (docs/leds.md 4)
LED_CAP_ABOVE = set()
LED_TURNED = {"LED58"}      # LEDs turned the other way from what the shortest data links give (see docs/leds.md 4)
assert [o["ref"] for o in LED_CHAIN] == ["LED%d" % _NOF[o["key"]] for o in LED_CHAIN]
_centre = {}
for _o in LED_CHAIN:
    _k = _KEYBY[_o["key"]]
    _centre[_o["key"]] = local(dict(_k, rot=UK.sensor_rot(_k)), 0.0, -LS.LED_DY)
LED_SITES = []                                   # (chain item, LED footprint, cap footprint)
for _i, _o in enumerate(LED_CHAIN):
    _k = _KEYBY[_o["key"]]
    _sk = dict(_k, rot=UK.sensor_rot(_k))
    _cx, _cy = _centre[_o["key"]]
    _prev = _centre[LED_CHAIN[_i - 1]["key"]] if _i else tuple(PLACEMENT["leds"]["shifter_at"])
    _next = _centre[LED_CHAIN[_i + 1]["key"]] if _i + 1 < len(LED_CHAIN) else None
    # the two ways round, shortest data links first; the first one with room for its 100 nF wins
    _opts = []
    for _rot in (_sk["rot"], _sk["rot"] + 180):
        _fp = led_footprint(_o["ref"])
        place(_fp, _cx, _cy, _rot, "B", _o["ref"], LS.LED_NAME, True)
        _score = math.dist(pad_xy(_fp, "2"), _prev) + (math.dist(pad_xy(_fp, "4"), _next) if _next else 0.0)
        board.Remove(_fp)
        _opts.append((-_score if _o["ref"] in LED_TURNED else _score, _rot))
    _cap, _why = None, []
    for _score, _rot in sorted(_opts):
        _led = led_footprint(_o["ref"])
        place(_led, _cx, _cy, _rot, "B", _o["ref"], LS.LED_NAME, True)
        _fr = LS.Frame(lambda n: pad_xy(_led, n))
        # the 100 nF: beside the VDD pad on its own row (outward in x) or, when that is taken, beyond it in y
        for _cand in (("y", "x") if _o["ref"] in LED_CAP_ABOVE else ("x", "y")):
            if _cand == "x":
                _lx, _ly, _axis = LS.CAP_CX, -LS.PAD_Y, _fr.ex
                _reg = [(3.4, -LS.PAD_Y - 0.9), (7.1, -LS.PAD_Y - 0.9), (7.1, -LS.PAD_Y + 0.9), (3.4, -LS.PAD_Y + 0.9)]
            else:
                _lx, _ly, _axis = LS.PAD_X, -LS.PAD_Y - 2.685, (-_fr.ey[0], -_fr.ey[1])
                _reg = [(LS.PAD_X - 0.9, -LS.PAD_Y - 1.2), (LS.PAD_X + 0.9, -LS.PAD_Y - 1.2), (LS.PAD_X + 0.9, -LS.PAD_Y - 4.8), (LS.PAD_X - 0.9, -LS.PAD_Y - 4.8)]
            _reg_ps = pcbnew.SHAPE_POLY_SET()
            _reg_ps.NewOutline()
            for _a, _b in _reg:
                _v = P(*_fr.at(_a, _b))
                _reg_ps.Append(_v.x, _v.y)
            _blk = _hits(_reg_ps, own=(_o["ref"],))
            _out = pcbnew.SHAPE_POLY_SET(_reg_ps)
            _out.BooleanSubtract(OUTLINE)
            if _blk or _out.OutlineCount():
                _why.append((_rot, _cand, sorted(_blk) or ["edge"]))
                continue
            _cc = _fr.at(_lx, _ly)
            for _r in range(4):
                _c = load(*C0603)
                place(_c, _cc[0], _cc[1], _rot + 90 * _r, "B", "C%d" % (600 + _NOF[_o["key"]]), "100n", True)
                _d = (pad_xy(_c, "2")[0] - pad_xy(_c, "1")[0], pad_xy(_c, "2")[1] - pad_xy(_c, "1")[1])
                if _d[0] * _axis[0] + _d[1] * _axis[1] > 1.5:
                    _cap = _c
                    break
                board.Remove(_c)
            assert _cap, ("cap orientation", _o["ref"])
            break
        if _cap is not None:
            break
        board.Remove(_led)
    assert _cap is not None, ("no room for the 100 nF of", _o["ref"], _why)
    register(_led, LED_SYMBOL)
    conn(_led, "1", "GND")
    conn(_led, "2", "LED_DIN0" if _i == 0 else "LED_LINK%d" % (_i - 1))
    conn(_led, "3", "LED_5V")
    if _next is not None:
        conn(_led, "4", "LED_LINK%d" % _i)
    register(_cap)
    conn(_cap, "1", "LED_5V")
    conn(_cap, "2", "GND")
    LED_SITES.append((_o, _led, _cap, _cand))

for _o, _l, _c, _ in LED_SITES:
    mark_fp(_l, 0.1)
    mark_fp(_c, 0.05)
for m in range(N_MUX):                            # 100 nF at the VCC pin (pin 16), next to it
    fp = board.FindFootprintByReference("U%d" % (201 + m))
    sat(C0805, "C%d" % (201 + m), "100n", pad_xy(fp, "16"), [("1", "+3V3S"), ("2", "GND")], rots=(0, 90, 180, 270))


def _pin_out(pin, d):
    """key-area point d mm outward of MCU pad `pin` (away from the body, perpendicular to its side)"""
    x, y = pad_xy(mcu, str(pin))
    dx, dy = x - MCU_POS[0], y - MCU_POS[1]
    if abs(dx) > abs(dy):
        return (x + math.copysign(d + 0.8, dx), y)
    return (x, y + math.copysign(d + 0.8, dy))


def _sat_to(spec, ref, value, anchor, nets, rots=(0, 90, 180, 270), margin=0.15, near=None, hide=True):
    """sat(), then of the rotations at that spot keep the one whose pads of `near` = [(pad, (x, y))] are closest to their pins"""
    fp = sat(spec, ref, value, anchor, nets, rots=rots, margin=margin, hide=hide)
    if near:
        c0 = fp_rect(fp)
        best = (sum(dist(pad_xy(fp, p_), q_) for p_, q_ in near), fp.GetOrientationDegrees())
        o0 = fp.GetOrientationDegrees()
        o1 = (o0 + 180) % 360
        fp.SetOrientationDegrees(o1)
        c1 = fp_rect(fp)
        s_ = sum(dist(pad_xy(fp, p_), q_) for p_, q_ in near)
        if s_ < best[0] and max(abs(a_ - b_) for a_, b_ in zip(c0, c1)) < 0.3:
            best = (s_, o1)
        fp.SetOrientationDegrees(best[1])
    return fp


# 25 MHz crystal at PH0 / PH1 (pins 12 / 13), its load caps at its pads
_p12, _p13 = pad_xy(mcu, "12"), pad_xy(mcu, "13")
_side = math.copysign(1, _p12[0] - MCU_POS[0])
xtal = _sat_to(xtal_footprint(), "Y1", HEXT_FREQ, (_p12[0] + _side * 3.6, (_p12[1] + _p13[1]) / 2), [("1", "HSE_IN"), ("3", "HSE_OUT"), ("2", "GND"), ("4", "GND")],
               near=[("1", _p12), ("3", _p13)])
for _ref, _n, _xpad in (("C327", "HSE_OUT", "3"), ("C328", "HSE_IN", "1")):
    _q = pad_xy(xtal, _xpad)
    _sat_to(C0603, _ref, XTAL_CAP, (_q[0] + _side * 1.5, _q[1] + (1.8 if _q[1] > (_p12[1] + _p13[1]) / 2 else -1.8)), [("1", _n), ("2", "GND")], near=[("1", _q)])
for ref, val, lib_fp, pn, pin, d in MCU_SUPPORT:
    _sat_to(lib_fp, ref, val, (MCU_POS[0] + d[0], MCU_POS[1] + d[1]) if isinstance(d, tuple) else _pin_out(pin, d), pn, near=[("1", pad_xy(mcu, pin))])
# Bootloader entry without a button: the select pull-downs hold every mux on Y0 from reset, so the
# bootloader reads MUX0_OUT once (no select writes) and stays in DFU if that key is pressed.
BOOT_KEY = [KEYS[i]["id"] for i, s in mux_slot.items() if s == (0, 0)][0]
assert BOOT_KEY == "R1C1", BOOT_KEY

for ref, val, lib_fp, dx, dy, rots, pn in USB_SUPPORT:
    sat(lib_fp, ref, val, (USB_X + dx, BY + dy), pn, rots=rots)

# ================================================================ POWER (bottom side, back band west of the USB-C)
LDO_SYMBOL = {"1": ("GND", "power_in"), "2": ("VOUT", "power_out"), "3": ("VIN", "power_in")}
for ref, val, lib_fp, anchor, rots, pn in POWER_PARTS:
    sat(lib_fp, ref, val, anchor, pn, rots=rots, symbol=LDO_SYMBOL if ref == "U301" else None, hide=True,
        margin=0.6 if ref == "U301" else 0.45)

# ================================================================ MCU satellites: BOOT0 parts, select pull-downs
def _near_pin(pin, away, d):
    """anchor `d` mm from MCU pad `pin`, away from the body in cluster direction `away` (unit, cluster frame)"""
    x, y = pad_xy(mcu, pin)
    cdx, cdy = clu(*away)
    return (x + cdx * d, y + cdy * d)


# keep the corridors outside the MCU's pin rows free (3.4 mm: the fan-out stubs and vias, tools/route.py mcu_fanout)
_px = [pad_xy(mcu, str(n)) for n in range(1, 101)]
_x0, _x1 = min(p_[0] for p_ in _px), max(p_[0] for p_ in _px)
_y0, _y1 = min(p_[1] for p_ in _px), max(p_[1] for p_ in _px)
_CORR = 3.4
for _r in ((_x0 - 1.0 - _CORR, _y0 + 1.5, _x0 - 0.9, _y1 - 1.5), (_x1 + 0.9, _y0 + 1.5, _x1 + 1.0 + _CORR, _y1 - 1.5),
           (_x0 + 1.5, _y0 - 1.0 - _CORR, _x1 - 1.5, _y0 - 0.9), (_x0 + 1.5, _y1 + 0.9, _x1 - 1.5, _y1 + 1.0 + _CORR)):
    UK._fill(OCC, [(_r[0], _r[1]), (_r[2], _r[1]), (_r[2], _r[3]), (_r[0], _r[3])], 0.0)
sat(R0603, "R331", "5.1k", _near_pin("94", (0, -1), 3.0), [("1", "BOOT0"), ("2", "GND")], rots=(0, 90))
sat(R0603, "R332", "470R", _near_pin("94", (0, -1), 5.0), [("1", "BOOT0"), ("2", "BOOT0_PAD")], rots=(0, 90))
for _ref, _n, _pin in (("R340", "MUX_S0", "37"), ("R341", "MUX_S1", "38"), ("R342", "MUX_S2", "39")):
    # 100 k pull-downs: the selects float in reset / the ROM bootloader; with them every mux sits on Y0 at power-up
    # (the bootloader-entry key R1C1 is on Y0 of mux 0)
    sat(R0603, _ref, "100k", _near_pin(_pin, (0, 1), 3.0), [("1", _n), ("2", "GND")], rots=(0, 90))
# Bootloader entry without a button: the select pull-downs hold every mux on Y0 from reset, so the
# bootloader reads MUX0_OUT once (no select writes) and stays in DFU if that key is pressed.
BOOT_KEY = [KEYS[i]["id"] for i, s_ in mux_slot.items() if s_ == (0, 0)][0]
assert BOOT_KEY == "R1C1", BOOT_KEY

# ================================================================ FLASHING / DEBUG / TEST PADS
# No buttons.  (1) SWD pad row, unpopulated; (2) BOOT0 and NRST two-pad bridges; (3) test pads.  All beside the MCU
# cluster, on the underside (accessible with the case open); found by the satellite search.
_swd_fp = load("Connector_PinHeader_1.27mm", "PinHeader_1x05_P1.27mm_Vertical")
_occ_sw = OCC.copy()                                  # through-hole pads must not sit under a switch: block the cells
for _k in KEYS:
    _h = SWITCH["courtyard"] / 2 + 0.6
    UK._fill(_occ_sw, [local(_k, -_h, -_h), local(_k, _h, -_h), local(_k, _h, _h), local(_k, -_h, _h)], 0.0)
swd = sat(_swd_fp, "J2", "SWD pads 1x5 (SWDIO SWCLK NRST 3V3 GND)", _near_pin("76", (0, -1), 7.0), list(SWD_PINS.items()),
          rots=(0, 90), margin=0.5, occ=_occ_sw)
swd.SetDNP(True)                                  # pads only: nothing is soldered in by default


def pad_pair(ref):
    """Two round SMD pads 2.54 mm apart (bridge them with tweezers or a jumper)."""
    fp = pcbnew.FOOTPRINT(board)
    fp.SetFPID(pcbnew.LIB_ID("steno_fp", "PadPair_P2.54mm"))
    fp.SetReference(ref)
    for num, sx in (("1", -1), ("2", 1)):
        pad = pcbnew.PAD(fp)
        pad.SetAttribute(pcbnew.PAD_ATTRIB_SMD)
        pad.SetShape(pcbnew.PAD_SHAPE_CIRCLE)
        pad.SetSize(VECTOR2I(mm(1.8), mm(1.8)))
        pad.SetLayerSet(pcbnew.PAD.SMDMask())
        pad.SetPosition(VECTOR2I(mm(sx * 1.27), 0))
        pad.SetNumber(num)
        fp.Add(pad)
    cy = pcbnew.PCB_SHAPE(fp)
    cy.SetShape(pcbnew.SHAPE_T_RECT)
    cy.SetStart(VECTOR2I(mm(-2.4), mm(-1.2))); cy.SetEnd(VECTOR2I(mm(2.4), mm(1.2)))
    cy.SetLayer(pcbnew.F_CrtYd); cy.SetWidth(mm(0.05))
    fp.Add(cy)
    return fp


for ref, val, pin, n1, n2 in (("PP1", "BOOT0 - 3V3", "94", "BOOT0_PAD", "+3V3"), ("PP2", "NRST - GND", "14", "NRST", "GND")):
    fp = pad_pair(ref)
    away = (0, -1) if pin == "94" else (1, 0)
    fp = sat(fp, ref, val, _near_pin(pin, away, 9.0), [("1", n1), ("2", n2)], rots=(0, 90), hide=False, margin=0.5)
    fp.Reference().SetVisible(False)
    fp.Value().SetPosition(fp.GetPosition())


def test_pad(ref, n_, anchor):
    sat(("TestPoint", "TestPoint_Pad_D1.0mm"), ref, n_, anchor, [("1", n_)], rots=(0,), margin=0.5)


_com = lambda m: pad_xy(board.FindFootprintByReference("U%d" % (201 + m)), "3")      # noqa: E731
_ldo = pad_xy(board.FindFootprintByReference("U301"), "2")
_pads = [("VBUS", (_ldo[0] + 4.5, _ldo[1] - 3.0)), ("+3V3", (_ldo[0] + 4.5, _ldo[1] + 1.0)),
         ("+3V3A", (USB_X - 66.0, BY + 5.0)), ("GND", (USB_X - 10.0, BY + 5.0)), ("GND", (USB_X + 14.0, BY + 5.0)),
         ("MUX_S0", _near_pin("37", (0, 1), 6.0)), ("MUX_S1", _near_pin("38", (0, 1), 7.0)),
         ("MUX_S2", _near_pin("39", (0, 1), 8.0)),
         ("MUX0_OUT", _com(0)), ("MUX9_OUT", _com(9)),
         ("SCAN_STROBE", _near_pin("40", (0, 1), 4.0)), ("GND", _near_pin("49", (0, -1), 4.0))]
tp_n = 0
for n_, anchor in _pads:
    tp_n += 1
    test_pad("TP%d" % tp_n, n_, anchor)
for n_, pin in (("USB_FS_DP", "71"), ("USB_FS_DM", "70"), ("UART_RX", "69"), ("UART_TX", "68")):    # FS pads: first flash over USB (ROM DFU); RX / TX: ROM UART loader
    tp_n += 1
    test_pad("TP%d" % tp_n, n_, _near_pin(pin, (1, 0), 3.5))

# ================================================================ REV B: ESP32-S3 BRAIN (bottom side, east of the MCU)
# Placed last so every rev A part keeps its position (the routed board gets the brain as a delta: tools/add_brain.py).
# The parts stay inside BRAIN["region"] (rectangles free of rev A copper, measured on the routed board).
_inreg = np.zeros((UK.NY, UK.NX), bool)
for _x0, _y0, _x1, _y1 in BRAIN["region"]:
    _inreg |= (_by[:, None] >= _y0) & (_by[:, None] <= _y1) & (_bx[None, :] >= _x0) & (_bx[None, :] <= _x1)
OCC_BRAIN = OCC | ~_inreg            # (OCC already holds every rev A part placed above)
# INNER treats the pocket between T4 and R6C10 as outside (underkeys.board_mask), but the outline fills it (POCKETS):
# inside the brain region the real outline, 1.2 mm in, decides
INNER_BRAIN = INNER


def esp_footprint():
    """KiCad QFN-56 7 x 7 / EP 4 x 4 (= Espressif Fig. 7-1 land: e 0.4, b 0.2, D2 = E2 4.0) with the 56 pads lengthened
    ESP_TOE_EXTRA outward and a 3 x 3 grid of house vias (0.3 / 0.6 mm, PTH pads numbered 57) in the exposed pad."""
    fp = load("Package_DFN_QFN", "QFN-56-1EP_7x7mm_P0.4mm_EP4x4mm")
    e = mm(ESP_TOE_EXTRA)
    for pad in fp.Pads():
        if pad.GetNumber() in ("", "57"):
            continue
        pos, size = pad.GetPosition(), pad.GetSize()
        if size.x > size.y:
            pad.SetSize(VECTOR2I(size.x + e, size.y))
            pad.SetPosition(VECTOR2I(pos.x + int(math.copysign(e / 2, pos.x)), pos.y))
        else:
            pad.SetSize(VECTOR2I(size.x, size.y + e))
            pad.SetPosition(VECTOR2I(pos.x, pos.y + int(math.copysign(e / 2, pos.y))))
    for i in (-1, 0, 1):
        for j in (-1, 0, 1):
            v = pcbnew.PAD(fp)
            v.SetAttribute(pcbnew.PAD_ATTRIB_PTH)
            v.SetShape(pcbnew.PAD_SHAPE_CIRCLE)
            v.SetSize(VECTOR2I(mm(0.6), mm(0.6)))
            v.SetDrillSize(VECTOR2I(mm(0.3), mm(0.3)))
            v.SetLayerSet(pcbnew.PAD.PTHMask())
            v.SetPosition(VECTOR2I(mm(i * ESP_EP_VIAS), mm(j * ESP_EP_VIAS)))
            v.SetNumber("57")
            fp.Add(v)
    for g in list(fp.GraphicalItems()):
        if g.GetLayer() == pcbnew.F_CrtYd:
            fp.Remove(g)
    reach = max(max(abs(p.GetPosition().x) + p.GetSize().x / 2, abs(p.GetPosition().y) + p.GetSize().y / 2)
                for p in fp.Pads()) + mm(0.25)
    cy = pcbnew.PCB_SHAPE(fp)
    cy.SetShape(pcbnew.SHAPE_T_RECT)
    cy.SetStart(VECTOR2I(-int(reach), -int(reach))); cy.SetEnd(VECTOR2I(int(reach), int(reach)))
    cy.SetLayer(pcbnew.F_CrtYd); cy.SetWidth(mm(0.05))
    fp.Add(cy)
    drop_pin1_triangle(fp)             # tools/silk.py draws a 0.9 mm dot there instead
    fp.SetFPID(pcbnew.LIB_ID("steno_fp", ESP_FP_NAME))
    return fp


ESP_SYMBOL = {str(k): (n_, "power_in" if n_.startswith(("VDD", "GND")) else
                       "passive" if n_ in ("LNA_IN", "XTAL_N", "XTAL_P") else
                       "input" if n_ == "CHIP_PU" else "bidirectional") for k, n_ in ESP_PIN_NAMES.items()}
ESP_SYMBOL["29"] = ("VDD_SPI", "power_in")      # fed from +3V3B, see ESP_PINS
esp = None
for _r in (0, 90, 180, 270):          # sides: CHIP_PU / GPIO0 west (to the MCU), SPI slave north, flash east, crystal south
    esp = esp_footprint()
    place(esp, BRAIN["x"], BRAIN["y"], _r, "B", "U400", ESP_PART, True)
    _c = (BRAIN["x"], BRAIN["y"])
    if pad_xy(esp, "4")[0] < _c[0] - 3 and pad_xy(esp, "17")[1] < _c[1] - 3 and pad_xy(esp, "33")[0] > _c[0] + 3 \
            and pad_xy(esp, "53")[1] > _c[1] + 3:
        break
    board.Remove(esp)
else:
    raise AssertionError("ESP32-S3 orientation search failed")
register(esp, ESP_SYMBOL)
for _p, _n in ESP_PINS.items():
    conn(esp, _p, _n)
mark_fp(esp, 2.5)                     # a 2.5 mm ring stays free for the pin fan-out (tools/qfn_fanout.py: up to 2.3 mm)
OCC_BRAIN |= OCC


def _brain_sat(spec, ref, value, anchor, nets, rots=(0, 90), margin=0.3, symbol=None, reach=20.0):
    global OCC_BRAIN
    if os.environ.get("BRAIN_DEBUG"):
        np.save(os.path.expanduser("~/.cache/tmp/occ_brain.npy"), OCC_BRAIN | ~INNER_BRAIN)
    fp = sat(spec, ref, value, anchor, nets, rots=rots, margin=margin, symbol=symbol, reach=reach, occ=OCC_BRAIN,
             inner=INNER_BRAIN)
    OCC_BRAIN = OCC_BRAIN | OCC
    return fp


def _out(pin, d, fp=None):
    """anchor d mm outward (away from the part centre) from pad `pin` of fp (default the ESP32-S3)"""
    fp = fp or esp
    x, y = pad_xy(fp, pin)
    c = (pcbnew.ToMM(fp.GetPosition().x) - KX0, pcbnew.ToMM(fp.GetPosition().y) - KY0)
    dx, dy = x - c[0], y - c[1]
    if abs(dx) > abs(dy):
        return (x + math.copysign(d, dx), y)
    return (x, y + math.copysign(d, dy))


# flash south-east of the ESP (the 8.7 x 6.5 mm courtyard fits the band above the board edge there), the orientation
# with the shorter QSPI lines
def flash_footprint():
    fp = load(*WSON_FP)
    wson_hand_solder(fp)               # toes 0.5 mm past the body: solderable with an iron (tools/footprints.py)
    return fp


flash = None
_best = None
for _r in (0, 180):
    _f = flash_footprint()
    place(_f, *BRAIN["flash"], _r, "B", "U401", FLASH_PART, True)
    _L = sum(dist(pad_xy(_f, fp_), pad_xy(esp, ep_)) for fp_, ep_ in (("1", "32"), ("2", "34"), ("3", "31"), ("5", "35"),
                                                                      ("6", "33"), ("7", "30"), ("8", "29")))
    board.Remove(_f)
    if _best is None or _L < _best[0] - 1e-6:
        _best = (_L, _r)
flash = flash_footprint()
place(flash, *BRAIN["flash"], _best[1], "B", "U401", FLASH_PART, True)
register(flash, {p: (n_, "power_in" if n_ in ("VCC", "GND", "EP") else "bidirectional") for p, (n_, _) in FLASH_PINS.items()})
for _p, (_, _n) in FLASH_PINS.items():
    conn(flash, _p, _n)
mark_fp(flash, 0.3)
OCC_BRAIN |= OCC
# 40 MHz crystal south of the ESP at XTAL_N / XTAL_P (pins 53 / 54), its load caps beside it
_xa = ((pad_xy(esp, "53")[0] + pad_xy(esp, "54")[0]) / 2, pad_xy(esp, "53")[1] + 5.4)   # beyond the fan-out ring
xtal40 = None
for _r in (0, 180, 90, 270):
    xtal40 = xtal_footprint()
    place(xtal40, *_xa, _r, "B", "Y400", "40 MHz", True)
    if dist(pad_xy(xtal40, "1"), pad_xy(esp, "53")) + dist(pad_xy(xtal40, "3"), pad_xy(esp, "54")) < \
            dist(pad_xy(xtal40, "3"), pad_xy(esp, "53")) + dist(pad_xy(xtal40, "1"), pad_xy(esp, "54")):
        break
    board.Remove(xtal40)
register(xtal40)
for _p, _n in (("1", "BRAIN_XN"), ("3", "BRAIN_XP"), ("2", "GND"), ("4", "GND")):
    conn(xtal40, _p, _n)
mark_fp(xtal40, 0.25)
OCC_BRAIN |= OCC
# Decoupling and crystal load caps, 0402, at fixed spots next to their pins (placement.json brain.decap; Espressif ESP32-S3
# HW design guidelines: 0.1 uF close to each digital supply pin, 0.1 + 1 uF close to VDD_SPI, 10 uF on VDD3P3 (pins 2 / 3),
# a GND via close to each cap's GND pad, load caps on the two sides of the crystal; radio off, so the LC filter on VDD3P3
# is left out).  They sit just outside the ESP's courtyard, inside the fan-out ring: tools/brain_decap.py wires each one
# (pin straight out, then 45 degrees; GND via beside the GND pad) before tools/qfn_fanout.py combs the signal pins around
# them; tools/check_decap.py holds the distances.  Placed before the other brain parts so those keep out of the way.
def _decap(d):
    global OCC_BRAIN
    ic, pin = d["pin"].split(":")
    px, py = pad_xy(board.FindFootprintByReference(ic), pin)
    x, y = px + d["at"][0], py + d["at"][1]
    for r in ((0, 180) if d["axis"] == "x" else (90, 270)):     # pad 1 (the supply / clock net) toward the pin
        t = load(*C0402)
        place(t, x, y, r, "B")
        near = dist(pad_xy(t, "1"), (px, py)) < dist(pad_xy(t, "2"), (px, py))
        board.Remove(t)
        if near:
            break
    fp = add(C0402, d["ref"], d["value"], x, y, r, "B", [("1", d["net"]), ("2", "GND")])
    assert d["net"] == board.FindFootprintByReference(ic).FindPadByNumber(pin).GetNetname(), d
    assert dist(pad_xy(fp, "1"), (px, py)) <= d["max"], (d["ref"], dist(pad_xy(fp, "1"), (px, py)))
    mark_fp(fp, 0.0)
    OCC_BRAIN |= OCC


for _d in BRAIN["decap"]:
    _decap(_d)
# brain LDO U402 (same part as U301) east of the ESP: VBUS -> +3V3B, 1 uF in (the USB limit of
# 10 uF on VBUS: 1 + 4.7 + 1 = 6.7 uF), 10 uF out
_brain_sat(LDO_FP, "U402", LDO_PART, tuple(BRAIN["ldo"]), [("1", "GND"), ("2", "+3V3B"), ("3", "SYS")],
           rots=(0, 90, 180, 270), margin=0.1, symbol=LDO_SYMBOL, reach=6.0)
_u402 = board.FindFootprintByReference("U402")
_brain_sat(C0805, "C420", "1u", _out("3", 1.8, _u402), [("1", "SYS"), ("2", "GND")], rots=(0, 90, 180, 270))
_brain_sat(C0805, "C421", "10u", _out("2", 2.0, _u402), [("1", "+3V3B"), ("2", "GND")], rots=(0, 90, 180, 270))
# Link pad row J400 (not fitted, pads only): the ten link nets pass through it in a column between the LDO and the ESP, so
# every pad is in line (the F723 reaches its west end, the ESP its east end); an ESP32-S3 dev board can be wired here
# instead of U400 (de-risk path).  Order north to south: the ESP's north pins east to west, its west pins, UART.
BRAIN_LINK = ["HOST_IRQ", "BRAIN_MISO", "BRAIN_SCK", "BRAIN_MOSI", "BRAIN_CS", "BRAIN_IRQ", "BRAIN_BOOT", "BRAIN_EN",
              "BRAIN_RXD", "BRAIN_TXD"]       # top pads go to the ESP's eastmost north pins (no crossings)
LINK_PITCH = 1.2


def pad_row(ref, n, pitch=LINK_PITCH):
    """n SMD oval pads 1.6 x 0.8 mm in a column, `pitch` apart (0.4 mm gaps), pad 1 north"""
    fp = pcbnew.FOOTPRINT(board)
    fp.SetFPID(pcbnew.LIB_ID("steno_fp", "PadRow_1x%02d_P%.2fmm" % (n, pitch)))
    fp.SetReference(ref)
    for k in range(n):
        pad = pcbnew.PAD(fp)
        pad.SetAttribute(pcbnew.PAD_ATTRIB_SMD)
        pad.SetShape(pcbnew.PAD_SHAPE_OVAL)
        pad.SetSize(VECTOR2I(mm(1.6), mm(0.8)))
        pad.SetLayerSet(pcbnew.PAD.SMDMask())
        pad.SetPosition(VECTOR2I(0, mm((k - (n - 1) / 2) * pitch)))
        pad.SetNumber(str(k + 1))
        fp.Add(pad)
    h = (n - 1) / 2 * pitch + 0.4 + 0.1
    cy = pcbnew.PCB_SHAPE(fp)
    cy.SetShape(pcbnew.SHAPE_T_RECT)
    cy.SetStart(VECTOR2I(mm(-1.05), mm(-h))); cy.SetEnd(VECTOR2I(mm(1.05), mm(h)))
    cy.SetLayer(pcbnew.F_CrtYd); cy.SetWidth(mm(0.05))
    fp.Add(cy)
    return fp


_jl = sat(pad_row("J400", len(BRAIN_LINK)), "J400", "brain link pads (not fitted)", tuple(BRAIN["link"]),
          [(str(k + 1), n_) for k, n_ in enumerate(BRAIN_LINK)], rots=(0, 90), margin=0.05, reach=12.0, occ=OCC_BRAIN,
          inner=INNER_BRAIN)
_jl.SetDNP(True)
OCC_BRAIN |= OCC
# test pads for the brain's USB (GPIO19 / 20) south-east of the ESP.  +3V3B: probe C421.
for _k, _n in enumerate(["BRAIN_USB_DM", "BRAIN_USB_DP"]):
    tp_n += 1
    sat(("TestPoint", "TestPoint_Pad_D1.0mm"), "TP%d" % tp_n, _n, (BRAIN["usb_tp"][0] + 2.54 * _k, BRAIN["usb_tp"][1]),
        [("1", _n)], rots=(0,), margin=0.0, reach=4.0, occ=OCC_BRAIN, inner=INNER_BRAIN)
    OCC_BRAIN |= OCC
# CHIP_PU: held low by R400 until the F723 drives BRAIN_EN high (no auto-start before USB enumeration; the F723 sets the
# power-up and reset timing, so the HW guide's RC delay is not needed: CHIP_PU is never floating).  GPIO0 pull-up,
# GPIO45 pull-down.  R400 / R402 sit at the ESP's south-west corner, out of the link's way.
_brain_sat(R0603, "R400", "100k", tuple(BRAIN["pulls"][0]), [("1", "BRAIN_EN"), ("2", "GND")], rots=(0, 90, 180, 270))
_brain_sat(R0603, "R402", "10k", tuple(BRAIN["pulls"][1]), [("1", "BRAIN_BOOT"), ("2", "+3V3B")], rots=(0, 90, 180, 270))
_brain_sat(R0603, "R403", "10k", _out("51", 2.0), [("1", "BRAIN_GPIO45"), ("2", "GND")], rots=(0, 90, 180, 270), reach=30.0)

# 2. the supply and data parts (free spots measured on the routed board: placement.json "leds")
_FPP = {"SOT-23-6": ("Package_TO_SOT_SMD", "SOT-23-6"), "SOT-23-5": ("Package_TO_SOT_SMD", "SOT-23-5"),
        "C0603": C0603, "R0603": R0603, "C1206": ("Capacitor_SMD", "C_1206_3216Metric")}
for _ref, _val, _fpk, _pins, _sym in (
        ("U500", "TPS2553DBVR", "SOT-23-6", [("1", "SYS"), ("2", "GND"), ("3", "LED_EN"), ("4", "LED_FAULT"), ("5", "LED_ILIM"), ("6", "LED_5V")],
         {"1": ("IN", "power_in"), "2": ("GND", "power_in"), "3": ("EN", "input"), "4": ("FAULT", "open_collector"),
          "5": ("ILIM", "passive"), "6": ("OUT", "power_out")}),
        ("C500", "100n", "C0603", [("1", "SYS"), ("2", "GND")], None),
        ("R500", "75k", "R0603", [("1", "LED_ILIM"), ("2", "GND")], None),
        ("R501", "100k", "R0603", [("1", "LED_EN"), ("2", "GND")], None),
        ("C501", "47u", "C1206", [("1", "LED_5V"), ("2", "GND")], None),
        ("U501", "SN74LV1T34DBVR", "SOT-23-5", [("1", "GND"), ("2", "LED_DATA3V3"), ("3", "GND"), ("4", "LED_DATA5V"), ("5", "LED_5V")],
         {"1": ("NC", "passive"), "2": ("A", "input"), "3": ("GND", "power_in"), "4": ("Y", "output"), "5": ("VCC", "power_in")}),
        ("C502", "100n", "C0603", [("1", "LED_5V"), ("2", "GND")], None),
        ("R503", "100k", "R0603", [("1", "LED_DATA3V3"), ("2", "GND")], None),
        ("R504", "330R", "R0603", [("1", "LED_DATA5V"), ("2", "LED_DIN0")], None)):
    _x, _y, _r = LED_STRIP[_ref]
    sat(_FPP[_fpk], _ref, _val, (_x, _y), _pins, rots=(0, 90, 180, 270), margin=0.2, symbol=_sym)
for _ref, _net in (("TP19", "LED_5V"), ("TP20", "LED_DATA5V")):
    _x, _y, _r = LED_STRIP[_ref]
    sat(("TestPoint", "TestPoint_Pad_D1.0mm"), _ref, _net, (_x, _y), [("1", _net)], rots=(0,), margin=0.3)

# ================================================================ REV C: WIRELESS (bottom side; docs/wireless.md section 9)
# Charger with power path (BQ24075), cell connector and reverse FET, latching power switch, gated sensor rail, nRF52840
# radio module.  Pin facts: module = Ebyte E73-2G4M08S1C user manual v1.9 section 3; BQ24075 = TI SLUS810N table 7-1;
# switch = XKB drawing X-XKB5858-Z-F rev A1; AO3401A / 2N7002 SOT-23: 1 G, 2 S, 3 D.
def _bare(name, ref):
    fp = pcbnew.FOOTPRINT(board)
    fp.SetFPID(pcbnew.LIB_ID("steno_fp", name))
    fp.SetReference(ref)
    fp.SetAttributes(pcbnew.FP_SMD)          # "unspecified" footprints are left out of 3D renders and position files
    return fp


def _smd(fp, num, x, y, w, h):
    pad = pcbnew.PAD(fp)
    pad.SetAttribute(pcbnew.PAD_ATTRIB_SMD)
    pad.SetShape(pcbnew.PAD_SHAPE_RECTANGLE)
    pad.SetSize(VECTOR2I(mm(w), mm(h)))
    pad.SetLayerSet(pcbnew.PAD.SMDMask())
    pad.SetPosition(VECTOR2I(mm(x), mm(y)))
    pad.SetNumber(num)
    fp.Add(pad)


def _box_shape(fp, layer, x0, y0, x1, y1, width=0.05):
    r = pcbnew.PCB_SHAPE(fp)
    r.SetShape(pcbnew.SHAPE_T_RECT)
    r.SetStart(VECTOR2I(mm(x0), mm(y0))); r.SetEnd(VECTOR2I(mm(x1), mm(y1)))
    r.SetLayer(layer); r.SetWidth(mm(width))
    fp.Add(r)


# E73: 13 x 18 mm, castellated edge pads at 1.27 mm.  Only the edge pads are drawn (iron-solderable); the module's second,
# inner row (even pins 12-24, 28-42) is left unsoldered over solder mask.  Antenna = the +y end (y > 5.9), no copper there.
E73_NAMES = {1: "P1.11", 2: "P1.10", 3: "P0.03", 4: "P0.28", 5: "GND", 6: "P1.13", 7: "P0.02", 8: "P0.29", 9: "P0.31",
             10: "P0.30", 11: "P0.00/XL1", 13: "P0.01/XL2", 15: "P0.05", 17: "P1.09", 19: "VDD", 21: "GND",
             23: "VDDH", 25: "DCCH", 26: "P0.18/RESET", 27: "VBUS", 29: "D-", 31: "D+", 33: "P0.13", 35: "P0.24",
             37: "SWDIO", 39: "SWDCLK", 41: "P0.09/NFC1", 43: "P0.10/NFC2"}


def _model(fp, name):
    m = pcbnew.FP_3DMODEL()
    m.m_Filename = "${KIPRJMOD}/3d/" + name
    fp.Add3DModel(m)


def _set_model(fp, path):
    """replace the library footprint's 3D models by one that is installed or shipped in kicad/3d/"""
    fp.Models().clear()
    m = pcbnew.FP_3DMODEL()
    m.m_Filename = path
    fp.Add3DModel(m)


def e73_footprint():
    fp = _bare("E73-2G4M08S1C_EdgePads", "U800")
    for k in range(10):                      # pad centres 2.60 + k * 1.27 from the top edge; 0.8 mm beyond the body
        y = -9.0 + 2.60 + k * 1.27
        _smd(fp, str(10 - k), 6.4, y, 1.8, 0.8)
        _smd(fp, str((26, 27, 29, 31, 33, 35, 37, 39, 41, 43)[k]), -6.4, y, 1.8, 0.8)
    for k, n in enumerate((25, 23, 21, 19, 17, 15, 13, 11)):
        _smd(fp, str(n), -6.5 + 2.06 + k * 1.27, -8.9, 0.8, 1.8)
    _box_shape(fp, pcbnew.F_Fab, -6.5, -9.0, 6.5, 9.0, 0.1)
    _box_shape(fp, pcbnew.F_Fab, -6.5, 5.9, 6.5, 9.0, 0.1)       # antenna
    _box_shape(fp, pcbnew.F_CrtYd, -7.55, -10.05, 7.55, 9.25)
    _model(fp, "e73-2g4m08s1c.step")
    return fp


# Power switch.  SWITCH_PART picks the preset (footprint builder, battery-side pads, sensed pads): another switch is a new
# preset here, new coordinates in placement.json "wireless" and a re-routed SW700.  Latched = pad sets connected.
def xkb5858_footprint():
    """XKB5858-Z-F, right angle SMD gull wing, plunger toward -y (front face of the 5.8 x 5.1 body at y = -2.55).
    The two NC leads (5, 6, behind the body) get no pads: they would sit on standoff H2, clip them before soldering."""
    fp = _bare("SW_XKB5858-Z-F", "SW700")
    for num, x, y in (("1", -4.0, -0.35), ("2", -4.0, 1.65), ("3", 4.0, -0.35), ("4", 4.0, 1.65)):
        _smd(fp, num, x, y, 2.0, 1.0)
    _box_shape(fp, pcbnew.F_Fab, -2.9, -2.55, 2.9, 2.55, 0.1)
    _box_shape(fp, pcbnew.F_Fab, -1.8, -7.65, 1.8, -2.55, 0.1)   # plunger (past the board edge)
    _box_shape(fp, pcbnew.F_CrtYd, -5.25, -2.8, 5.25, 2.8)
    _model(fp, "xkb5858-z-f.step")
    return fp


SWITCH_PRESETS = {                       # name: (footprint, battery pads, sensed pads, LCSC)
    # drawing's circuit diagram: 4 = 6 and 2 = 5 inside the switch, latched joins 4-2.  Only 2 and 4 are used.
    "XKB5858-Z-F": (xkb5858_footprint, ("2",), ("4",), "C780036"),
}
SWITCH_PART = "XKB5858-Z-F"
_sw_fp, _sw_bat, _sw_on, _sw_lcsc = SWITCH_PRESETS[SWITCH_PART]

def bq_footprint():
    fp = load("Package_DFN_QFN", "VQFN-16-1EP_3x3mm_P0.5mm_EP1.68x1.68mm")
    extend_toes(fp, MCU_TOE_EXTRA, ("17", ""))   # hand soldering; not the thermal pad (it would reach the pins)
    fp.SetFPID(pcbnew.LIB_ID("steno_fp", "VQFN-16-1EP_3x3mm_P0.5mm_EP1.68x1.68mm_HandSolder"))
    # KiCad has no VQFN model of this size; its WQFN twin has the same body
    _set_model(fp, "${KICAD10_3DMODEL_DIR}/Package_DFN_QFN.3dshapes/WQFN-16-1EP_3x3mm_P0.5mm_EP1.68x1.68mm.step")
    return fp


_BQ_SYMBOL = {"1": ("TS", "passive"), "2": ("BAT", "passive"), "3": ("BAT", "passive"), "4": ("~{CE}", "input"),
              "5": ("EN2", "input"), "6": ("EN1", "input"), "7": ("~{PGOOD}", "open_collector"), "8": ("VSS", "power_in"),
              "9": ("~{CHG}", "open_collector"), "10": ("OUT", "power_out"), "11": ("OUT", "passive"),
              "12": ("ILIM", "passive"), "13": ("IN", "power_in"), "14": ("TMR", "passive"), "15": ("SYSOFF", "input"),
              "16": ("ISET", "passive"), "17": ("EP", "passive")}
_FET_N = {"1": ("G", "input"), "2": ("S", "passive"), "3": ("D", "passive")}
_FPW = {"R": R0603, "C": C0603, "C8": C0805, "Q": ("Package_TO_SOT_SMD", "SOT-23")}
_JST = ("Connector_JST", "JST_PH_S2B-PH-SM4-TB_1x02-1MP_P2.00mm_Horizontal")
_X32 = ("Crystal", "Crystal_SMD_3215-2Pin_3.2x1.5mm")

# (ref, value, footprint, [(pad, net)], symbol).  Positions: placement.json "wireless" {ref: [x, y, rot]} (key-area mm).
WIRELESS = [
    ("U700", "BQ24075RGTR", bq_footprint(), [("1", "BQ_TS"), ("2", "VBAT"), ("3", "VBAT"), ("4", "GND"), ("5", "GND"),
        ("6", "CHG_EN1"), ("7", "PGOOD_N"), ("8", "GND"), ("9", "CHG_N"), ("10", "SYS"), ("11", "SYS"), ("12", "BQ_ILIM"),
        ("13", "VBUS"), ("15", "SYSOFF"), ("16", "BQ_ISET"), ("17", "GND")], _BQ_SYMBOL),
    ("C700", "1u", "C8", [("1", "VBUS"), ("2", "GND")], None),          # IN
    ("C701", "10u", "C8", [("1", "SYS"), ("2", "GND")], None),          # OUT
    ("C702", "10u", "C8", [("1", "VBAT"), ("2", "GND")], None),         # BAT
    ("R700", "2.2k", "R", [("1", "BQ_ISET"), ("2", "GND")], None),      # 890 / 2.2 k = 400 mA charge
    ("R701", "2.2k", "R", [("1", "BQ_ILIM"), ("2", "GND")], None),      # 1550 / 2.2 k = 700 mA input (ILIM mode)
    # TS: no thermistor (the 2-pin cell has none).  A fixed 10 k to VSS is TI's "TS function not used" (SLUS810N): 75 uA make
    # 0.75 V, inside the charging window, so there is no temperature protection: charge at room temperature only.
    ("R702", "10k", "R", [("1", "BQ_TS"), ("2", "GND")], None),
    ("R703", "100k", "R", [("1", "CHG_EN1"), ("2", "VBUS")], None),     # EN2 (to GND) EN1 (to VBUS) = 01: fixed 500 mA input
    # VBUS bleed: keeps Q701 off on battery. Was 100k: on the first board (2026-12-23) about 20 uA leaks into VBUS on
    # battery (source not found, likely U700's IN), 100k made it about 2 V, over the 2N7002's 1.0 V minimum threshold,
    # and Q701 then held SYSOFF low against R706 (1M) plus the BQ24075's internal ~5M: the switch could not turn the
    # board off. 10k keeps VBUS near 0.2 V; with USB in it costs 0.5 mA.
    ("R705", "10k", "R", [("1", "VBUS"), ("2", "GND")], None),
    ("R706", "1M", "R", [("1", "SYSOFF"), ("2", "VBAT")], None),        # SYSOFF high = cell disconnected, no charging
    ("Q701", "2N7002", "Q", [("1", "VBUS"), ("2", "GND"), ("3", "SYSOFF")], _FET_N),     # USB present: charge, switch or not
    ("Q702", "2N7002", "Q", [("1", "PWR_ON"), ("2", "GND"), ("3", "SYSOFF")], _FET_N),   # switch in: cell connected
    ("R707", "68k", "R", [("1", "PWR_ON"), ("2", "GND")], None),        # about 60 uA through the contacts, only while on
    ("R708", "100k", "R", [("1", "PWR_ON"), ("2", "PWR_SENSE")], None),
    ("SW700", SWITCH_PART, _sw_fp(), [(p, "VBAT") for p in _sw_bat] + [(p, "PWR_ON") for p in _sw_on], None),
    ("J700", "LiPo 3.7 V protected (JST PH)", _JST, [("1", "VBAT_CELL"), ("2", "GND")], None),
    ("Q700", "AO3401A", "Q", [("1", "GND"), ("2", "VBAT"), ("3", "VBAT_CELL")], _FET_N),  # reversed cell: stays off
    ("R709", "1M", "R", [("1", "VBAT"), ("2", "VBAT_SENSE")], None),
    ("R710", "1M", "R", [("1", "VBAT_SENSE"), ("2", "GND")], None),
    ("C703", "100n", "C", [("1", "VBAT_SENSE"), ("2", "GND")], None),
    # gated sensor / mux rail: P-FET, on unless SENS_OFF is high; 10 k + 4.7 nF slow the edge to about 70 us
    ("Q703", "AO3401A", "Q", [("1", "SENS_GATE"), ("2", "+3V3A"), ("3", "+3V3S")], _FET_N),
    ("R713", "10k", "R", [("1", "SENS_OFF"), ("2", "SENS_GATE")], None),
    ("R714", "1M", "R", [("1", "SENS_OFF"), ("2", "GND")], None),
    ("C704", "4.7n", "C", [("1", "SENS_GATE"), ("2", "+3V3S")], None),
    # radio
    ("U800", "E73-2G4M08S1C", e73_footprint(), [("5", "GND"), ("21", "GND"), ("19", "+3V3"), ("23", "+3V3"),
        ("11", "XL1"), ("13", "XL2"), ("15", "RADIO_IRQ"), ("17", "RADIO_WAKE"), ("26", "RADIO_RST"),
        ("33", "RADIO_RXD"), ("35", "RADIO_TXD"), ("37", "RADIO_SWDIO"), ("39", "RADIO_SWCLK")],
        {str(k): (v, "power_in" if v in ("VDD", "VDDH", "GND") else "bidirectional") for k, v in E73_NAMES.items()}),
    ("C800", "10u", "C8", [("1", "+3V3"), ("2", "GND")], None),
    ("C801", "100n", "C", [("1", "+3V3"), ("2", "GND")], None),
    ("Y800", "32.768 kHz", _X32, [("1", "XL1"), ("2", "XL2")], None),   # 9 pF crystal: 2 x 12 pF + stray
    ("C802", "12p", "C", [("1", "XL1"), ("2", "GND")], None),
    ("C803", "12p", "C", [("1", "XL2"), ("2", "GND")], None),
]
for _ref, _val, _fpk, _pins, _sym in WIRELESS:
    _x, _y, _r = PLACEMENT["wireless"][_ref]
    if isinstance(_fpk, str):
        _fpk = _FPW[_fpk]
    _f = load(*_fpk) if isinstance(_fpk, tuple) else _fpk
    if _ref == "J700":
        _set_model(_f, "${KIPRJMOD}/3d/ph-s2b-sm.step")
    place(_f, _x, _y, _r, "B", _ref, _val, True)
    register(_f, _sym)
    for _pad, _n in _pins:
        conn(_f, _pad, _n)
    mark_fp(_f, 0.0)
# earlier parts that rev C moves (placement.json "moved" {ref: [x, y] or [x, y, rot]}): TP5 and C607 make room for the power
# switch and its wall boss; C301 (U301's input capacitor, on SYS now) sits beside U301's input run and TP1 (VBUS) beside C330
for _ref, _at in PLACEMENT["moved"].items():
    _f = board.FindFootprintByReference(_ref)
    _f.SetPosition(P(_at[0], _at[1]))
    if len(_at) > 2:
        _f.SetOrientationDegrees(-_at[2])
# J800: SMD pads, not a through-hole header: its holes would come through under the column-3 thumb switch
_j3 = pad_row("J800", 5, 1.27)
_x, _y, _r = PLACEMENT["wireless"]["J800"]
place(_j3, _x, _y, _r, "B", "J800", "radio SWD pads 1x5", True)
register(_j3)
for _pad, _n in (("1", "+3V3"), ("2", "RADIO_SWDIO"), ("3", "RADIO_SWCLK"), ("4", "RADIO_RST"), ("5", "GND")):
    conn(_j3, _pad, _n)
_j3.SetDNP(True)
for _ref, _n in (("TP21", "SYS"), ("TP22", "VBAT"), ("TP23", "+3V3S")):
    _x, _y, _r = PLACEMENT["wireless"][_ref]
    add(("TestPoint", "TestPoint_Pad_D1.0mm"), _ref, _n, _x, _y, _r, "B", [("1", _n)])

# ================================================================ PLANES, RIM
# 2 layers: F.Cu = solid GND pour (the top carries only the switches), B.Cu = everything else plus a GND
#   pour in the back strip (coplanar ground around the USB pair).  Ground reaches the bottom parts
#   through vias into the top pour.
# 4 layers: In1.Cu and In2.Cu solid GND over the whole board, so every outer-layer trace has an
#   unbroken GND plane right under it; F.Cu = GND in the strip and a +3V3A pour over the key area.
# Ground rim: a 1.5 mm GND ring on the outer copper at the board edge (not around the USB-C mouth on
# the bottom), stitched to the other GND layers every 5 mm.
# Before routing nothing reaches the pours, so island removal is off in the generator; tools/route.py
# switches it on after routing.
PLANE_INSET = 0.5                        # plane copper stops this far from the board edge
RIM_INSET, RIM_W, RIM_VIA_PITCH = 0.5, 0.8, 5.0
USB_NOTCH = 7.0                          # no bottom rim within this distance of USB_X on the back edge


def zone(layer, netname, shape, priority=0, clearance=0.3, full=False):
    """shape: SHAPE_POLY_SET (sheet nm) or a list of key-area (x, y) points"""
    z = pcbnew.ZONE(board)
    z.SetLayer(layer)
    z.SetNet(net(netname))
    z.SetAssignedPriority(priority)
    z.SetLocalClearance(mm(clearance))
    z.SetMinThickness(mm(0.2))
    z.SetPadConnection(pcbnew.ZONE_CONNECTION_FULL if full else pcbnew.ZONE_CONNECTION_THERMAL)
    z.SetThermalReliefGap(mm(0.25)); z.SetThermalReliefSpokeWidth(mm(0.3))     # fits spokes between close parts
    z.SetIslandRemovalMode(pcbnew.ISLAND_REMOVAL_MODE_NEVER)
    sp = shape if isinstance(shape, pcbnew.SHAPE_POLY_SET) else _poly(shape)
    ol = z.Outline()
    for i in range(sp.OutlineCount()):
        ol.NewOutline()
        o = sp.Outline(i)
        for j in range(o.PointCount()):
            ol.Append(o.CPoint(j).x, o.CPoint(j).y)
        for h in range(sp.HoleCount(i)):
            ol.NewHole(i)
            hh = sp.Hole(i, h)
            for j in range(hh.PointCount()):
                ol.Append(hh.CPoint(j).x, hh.CPoint(j).y, i, h)
    board.Add(z)
    return z


def _box(x0, y0, x1, y1):
    return _poly([(x0, y0), (x1, y0), (x1, y1), (x0, y1)])


def _and(a, b):
    r = pcbnew.SHAPE_POLY_SET(a); r.BooleanIntersection(b); r.Simplify(); return r


def _sub(a, b):
    r = pcbnew.SHAPE_POLY_SET(a); r.BooleanSubtract(b); r.Simplify(); return r


FULL = _grow(OUTLINE, -PLANE_INSET)                     # plane copper, 0.5 mm inside the edge
RING_IN = _grow(OUTLINE, -(RIM_INSET + RIM_W))          # inner edge of the 0.8 mm rim ring
RING = _sub(FULL, RING_IN)
BIG = 1000.0
# 4 layers (the only supported stackup since the electronics moved under the keys): In1 = solid GND (reference plane of
# the USB pair on F.Cu and of every outer signal), In2 = +3V3A plane (sensor / mux supply; every +3V3A pad gets a via),
# F.Cu = signals + the 125 mm USB pair, with a GND pour, B.Cu = signals + a GND pour (+ the ground rim ring).
assert COPPER_LAYERS == 4, "the electronics-under-the-keys board is 4 layers"
zone(pcbnew.In1_Cu, "GND", FULL)
zone(pcbnew.In2_Cu, "+3V3S", FULL)           # rev C: the gated sensor / mux rail; +3V3A keeps VDDA / VREF+ only
zone(pcbnew.F_Cu, "GND", FULL, 0)                 # thermal relief to the SMD pads (hand soldering); pour_relief.SOLID keeps the heat / current pads solid
zone(pcbnew.B_Cu, "GND", FULL, 0)
# Antenna keep-out of the radio module (E73 manual: no copper at the antenna end, on any layer): the antenna strip of
# U800 (+y end of the module) and the board beside and beyond it, ANT_MARGIN wider than the module.
ANT_MARGIN = 1.5
_ux, _uy, _ur = PLACEMENT["wireless"]["U800"]
assert _ur == 180, "the keep-out assumes the antenna end towards the front edge"
_ko = pcbnew.ZONE(board)
_ko.SetIsRuleArea(True)
_ko.SetZoneName("antenna keep-out")
_ls = pcbnew.LSET()
for _l in (pcbnew.F_Cu, pcbnew.In1_Cu, pcbnew.In2_Cu, pcbnew.B_Cu):
    _ls.AddLayer(_l)
_ko.SetLayerSet(_ls)
_ko.SetDoNotAllowTracks(True); _ko.SetDoNotAllowVias(True); _ko.SetDoNotAllowZoneFills(True)
_ko.SetDoNotAllowPads(False); _ko.SetDoNotAllowFootprints(False)
_ko.Outline().NewOutline()
for _x, _y in ((_ux - 6.5 - ANT_MARGIN, _uy + 5.7), (_ux + 6.5 + ANT_MARGIN, _uy + 5.7),
               (_ux + 6.5 + ANT_MARGIN, _uy + 12.0), (_ux - 6.5 - ANT_MARGIN, _uy + 12.0)):
    _v = P(_x, _y)
    _ko.Outline().Append(_v.x, _v.y)
board.Add(_ko)
# LDO heat spreading: +3V3 copper around the SOT-223 tab on the bottom (VOUT = tab)
_tab = max((p for p in board.FindFootprintByReference("U301").Pads() if p.GetNumber() == "2"),
           key=lambda p: p.GetSize().x * p.GetSize().y).GetPosition()      # centred on the tab, clear of pins 1/3
_lcx, _lcy = pcbnew.ToMM(_tab.x) - KX0, pcbnew.ToMM(_tab.y) - KY0
_x0, _x1, _y0, _y1 = LDO_HEAT
zone(pcbnew.B_Cu, "+3V3", _box(_lcx + _x0, _lcy + _y0, _lcx + _x1, _lcy + _y1), 3, clearance=0.25)
import pour_relief  # noqa: E402            (thermal relief on the outer pours, solid overrides for tabs / exposed pads)
pour_relief.apply(board)

# stitching vias along the rim centre line every RIM_VIA_PITCH: rim ring <-> the other GND copper
_cs = _grow(OUTLINE, -(RIM_INSET + RIM_W / 2))       # keep the set alive while its outline is read
_c = _cs.Outline(0)
_cp = [(pcbnew.ToMM(_c.CPoint(i).x) - KX0, pcbnew.ToMM(_c.CPoint(i).y) - KY0) for i in range(_c.PointCount())]
pts, carry = [], 0.0
for (x1, y1), (x2, y2) in zip(_cp, _cp[1:] + _cp[:1]):
    L = math.hypot(x2 - x1, y2 - y1)
    t = carry
    while t <= L:
        pts.append((x1 + (x2 - x1) * t / L, y1 + (y2 - y1) * t / L))
        t += RIM_VIA_PITCH
    carry = t - L
_dd = []                                            # drop near-duplicates (short outline edges at corners)
for q in pts:
    if all(math.dist(q, r) > 2.0 for r in _dd):
        _dd.append(q)
pts = [(x, y) for x, y in _dd if not (abs(x - USB_X) < USB_NOTCH + 1.0 and y < BY + 2.0)]
_cys = [f.GetCourtyard(layer) for f in board.GetFootprints() for layer in (pcbnew.F_CrtYd, pcbnew.B_CrtYd)
        if not f.GetReference().startswith(("SW", "H")) and f.GetCourtyard(layer).OutlineCount()]
pts = [(x, y) for x, y in pts if not any(c.Collide(P(x, y), mm(0.9)) for c in _cys)]   # no rim via next to a part
pts = [(x, y) for x, y in pts if not _ko.Outline().Collide(P(x, y), mm(1.0))]           # nor at the antenna
for x, y in pts:
    v = pcbnew.PCB_VIA(board)
    v.SetPosition(P(x, y))
    v.SetViaType(pcbnew.VIATYPE_THROUGH)
    v.SetWidth(mm(0.6)); v.SetDrill(mm(0.3))
    v.SetNet(net("GND"))
    board.Add(v)
RIM_VIAS = len(pts)
filler = pcbnew.ZONE_FILLER(board)
filler.Fill(board.Zones())

# ================================================================ SILKSCREEN (review S1)
# Bottom silk for hand assembly: every reference designator (per-key cells: fixed spots under each part; the strip:
# a search around each part), labels for the pad pairs, the SWD pins, the test pads, the board name / revision /
# git hash.  JLC silk limits: text >= 0.8 mm high with a 0.15 mm stroke, lines >= 0.15 mm (footprint silk lines
# are widened to 0.15 and dropped where that would touch their own pads).  Clearances: SILK_PAD_GAP to any pad or
# hole, SILK_EDGE_GAP to the board edge, SILK_TEXT_GAP between texts.  Viewed from below the bottom texts read the
# right way round (KiCad mirrors them).  Assembly drawing: kicad/assembly-bottom.pdf (B.Fab + B.SilkS, pcb/HISTORY.md 2.5).
BOARD_REV = "2"                          # board revision printed on the silk (routed revision 2: review-2 fixes)
SILK_REF = (0.9, 0.8)                    # strip references and labels: text height, width (mm)
SILK_KEY = (0.8, 0.65)                   # per-key cells (3.2 mm part pitch)
SILK_T, SILK_LINE_MIN = 0.15, 0.15
SILK_PAD_GAP, SILK_EDGE_GAP, SILK_TEXT_GAP = 0.15, 0.5, 0.35
from silk import PIN1 as PIN1_REFS  # noqa: E402
from silk import TP_LABEL, SWD_LABEL, GROUP_LABEL as PP_LABEL  # noqa: E402  (tools/silk.py owns the pad names and places them)


def _git_rev():
    import subprocess
    try:
        h = subprocess.run(["git", "-C", ROOT, "rev-parse", "--short=7", "HEAD"], capture_output=True, text=True,
                           check=True).stdout.strip()
        dirty = subprocess.run(["git", "-C", ROOT, "status", "--porcelain", "--untracked-files=no", "--", "tools"],
                               capture_output=True, text=True).stdout.strip()
        return "g" + h + (".dirty" if dirty else "")
    except Exception:
        return "nogit"


for _f in board.GetFootprints():                 # library silk: >= 0.15 mm lines, never on the part's own pads
    for _g in list(_f.GraphicalItems()):
        if _g.GetLayer() not in (pcbnew.F_SilkS, pcbnew.B_SilkS) or _g.Type() != pcbnew.PCB_SHAPE_T:
            continue
        if _g.GetWidth() < mm(SILK_LINE_MIN):
            _g.SetWidth(mm(SILK_LINE_MIN))
        if any(_p.GetEffectiveShape(_g.GetLayer() == pcbnew.B_SilkS and pcbnew.B_Cu or pcbnew.F_Cu).Collide(
                _g.GetEffectiveShape(), 0) for _p in _f.Pads()):         # (fabs clip silk at mask openings)
            _f.Remove(_g)

_GRID = 4.0
_why = []
_obst = {}                                       # grid cell -> [(shape, clearance)]


def _cells(bb, pad=0.0):
    x0, y0 = pcbnew.ToMM(bb.GetLeft()) - pad, pcbnew.ToMM(bb.GetTop()) - pad
    x1, y1 = pcbnew.ToMM(bb.GetRight()) + pad, pcbnew.ToMM(bb.GetBottom()) + pad
    for i in range(int(math.floor(x0 / _GRID)), int(math.floor(x1 / _GRID)) + 1):
        for j in range(int(math.floor(y0 / _GRID)), int(math.floor(y1 / _GRID)) + 1):
            yield (i, j)


def _add_obst(shape, clr, owner=None):
    for c in _cells(shape.BBox(), 1.0):
        _obst.setdefault(c, []).append((shape, clr, owner))


for _f in board.GetFootprints():
    for _p in _f.Pads():
        if _p.HasHole():
            _add_obst(_p.GetEffectiveHoleShape(), SILK_PAD_GAP)
        if _p.IsOnLayer(pcbnew.B_Cu):
            _add_obst(_p.GetEffectiveShape(pcbnew.B_Cu), SILK_PAD_GAP)
    for _g in _f.GraphicalItems():
        if _g.GetLayer() == pcbnew.B_SilkS and _g.Type() == pcbnew.PCB_SHAPE_T:
            _add_obst(_g.GetEffectiveShape(), 0.2)
    if len(list(_f.Pads())) > 8 and _f.GetLayer() == pcbnew.B_Cu:     # no foreign label on a big part's body (its
        # courtyard less 0.4 mm: a label may use the courtyard margin behind the pads, which the shallow strip needs)
        _add_obst(_grow(pcbnew.SHAPE_POLY_SET(_f.GetCourtyard(pcbnew.B_CrtYd)), -0.4), 0.0, _f.GetReference())
SILK_INNER = _grow(OUTLINE, -SILK_EDGE_GAP)


def _free(t, own=None):
    sh = t.GetEffectiveShape(pcbnew.B_SilkS)
    bb = sh.BBox()
    for x, y in ((bb.GetLeft(), bb.GetTop()), (bb.GetRight(), bb.GetTop()), (bb.GetLeft(), bb.GetBottom()),
                 (bb.GetRight(), bb.GetBottom())):
        if not SILK_INNER.Contains(VECTOR2I(x, y)):
            _why.append("edge")
            return False
    seen = set()
    for c in _cells(bb, 0.5):
        for o, clr, owner in _obst.get(c, ()):
            if id(o) in seen or (owner is not None and owner == own):
                continue
            seen.add(id(o))
            if o.Collide(sh, mm(clr)):
                _why.append("obst %s" % pcbnew.ToMM(o.BBox().GetX() - mm(KX0)))
                return False
    return True


def _style(t, size, angle):
    t.SetTextSize(VECTOR2I(mm(size[1]), mm(size[0])))
    t.SetTextThickness(mm(SILK_T))
    t.SetTextAngleDegrees(angle)
    t.SetHorizJustify(pcbnew.GR_TEXT_H_ALIGN_CENTER)
    t.SetVertJustify(pcbnew.GR_TEXT_V_ALIGN_CENTER)
    if hasattr(t, "SetKeepUpright"):
        t.SetKeepUpright(False)


def _commit(t):
    _add_obst(t.GetEffectiveShape(pcbnew.B_SilkS), SILK_TEXT_GAP)


def _try(t, spots, own=None):
    """spots: [(x, y, angle)] key-area mm; first free one wins"""
    for x, y, a in spots:
        t.SetTextAngleDegrees(a)
        t.SetPosition(P(x, y))
        if _free(t, own):
            _commit(t)
            return True
    return False


def _around(bb, t, inside=False):
    """candidate spots around a key-area bbox (x0, y0, x1, y1), nearest first"""
    x0, y0, x1, y1 = bb
    cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
    out = []
    if inside:
        out += [(cx, cy, 90 if (y1 - y0) > (x1 - x0) else 0), (cx, cy, 0), (cx, cy, 90)]
    for a in (0, 90):
        t.SetTextAngleDegrees(a); t.SetPosition(P(0, 0))
        tb = t.GetEffectiveShape(pcbnew.B_SilkS).BBox()
        w, h = pcbnew.ToMM(tb.GetWidth()), pcbnew.ToMM(tb.GetHeight())
        for g in (0.1, 0.4, 0.8, 1.3, 2.0, 2.8):
            for f in (0.0, -0.5, 0.5, -1.0, 1.0):
                sx, sy = f * max(0.0, (x1 - x0 + w) / 2), f * max(0.0, (y1 - y0 + h) / 2)
                out += [(cx + sx, y0 - g - h / 2, a), (cx + sx, y1 + g + h / 2, a),
                        (x0 - g - w / 2, cy + sy, a), (x1 + g + w / 2, cy + sy, a)]
    return sorted(out, key=lambda s: math.hypot(s[0] - cx, s[1] - cy) + (0.3 if s[2] else 0.0)) if not inside \
        else out[:3] + sorted(out[3:], key=lambda s: math.hypot(s[0] - cx, s[1] - cy) + (0.3 if s[2] else 0.0))


def _kbb(f, pads_only=False):
    if pads_only:
        bs = [p.GetBoundingBox() for p in f.Pads()]
        return (min(pcbnew.ToMM(q.GetLeft()) for q in bs) - KX0, min(pcbnew.ToMM(q.GetTop()) for q in bs) - KY0,
                max(pcbnew.ToMM(q.GetRight()) for q in bs) - KX0, max(pcbnew.ToMM(q.GetBottom()) for q in bs) - KY0)
    else:
        cy_ = f.GetCourtyard(pcbnew.B_CrtYd if f.GetLayer() == pcbnew.B_Cu else pcbnew.F_CrtYd)
        bb = cy_.BBox() if cy_.OutlineCount() else f.GetBoundingBox(False)
    return (pcbnew.ToMM(bb.GetLeft()) - KX0, pcbnew.ToMM(bb.GetTop()) - KY0,
            pcbnew.ToMM(bb.GetRight()) - KX0, pcbnew.ToMM(bb.GetBottom()) - KY0)


def free_text(txt, size=SILK_REF):
    t = pcbnew.PCB_TEXT(board)
    t.SetText(txt)
    t.SetLayer(pcbnew.B_SilkS)
    t.SetMirrored(True)
    _style(t, size, 0)
    return t


# tools/silk.py marks pin 1 of these with its own dot; the library's small triangle would take the dot's room
for _f in [board.FindFootprintByReference(r_) for r_ in PIN1_REFS]:
    if _f is not None:
        drop_pin1_triangle(_f)
# J2 is a through-hole header in two pours: thermal reliefs, so it can be soldered.  Pad 5 (GND) takes no zone connection at
# all (its reliefs leave one spoke and floating slivers); the routing joins it to a GND via by a track (tools/j2_ground.py)
for _p in board.FindFootprintByReference("J2").Pads():
    _p.SetLocalZoneConnection(pcbnew.ZONE_CONNECTION_NONE if _p.GetNumber() == "5" else pcbnew.ZONE_CONNECTION_THERMAL)
# two MCU decoupling caps the placement search put further than 5 mm from their pins (tools/check_power.py); free spots nearer
for _ref, _x, _y, _rot in (("C313", 170.815, 140.8, 0.0), ("C321", 147.165, 149.05, 180.0)):
    _f = board.FindFootprintByReference(_ref)
    _f.SetPosition(pcbnew.VECTOR2I(pcbnew.FromMM(_x), pcbnew.FromMM(_y)))
    _f.SetOrientationDegrees(_rot)
silk_missing = []
FPS = {f.GetReference(): f for f in board.GetFootprints()}
for _f in board.GetFootprints():
    _f.Reference().SetVisible(False)
    _f.Value().SetVisible(False)
# per-key cells: sensor ref above the sensor, passive refs under their part (key-local spots, turned with the key)
key_refs = set()
for i, key in enumerate(KEYS):
    n = i + 1
    for ref, (lx, ly) in (("U%d" % n, (0.0, -2.5)), ("C%d" % (100 + n), (PASSIVE_DX["Cflt"], 1.8)),
                          ("R%d" % n, (PASSIVE_DX["Rflt"], 1.8)), ("C%d" % n, (PASSIVE_DX["Cdec"], 1.8))):
        key_refs.add(ref)
        t = FPS[ref].Reference()
        t.SetVisible(True)
        _style(t, SILK_KEY, -UK.sensor_rot(key))
        x, y = local(dict(key, rot=UK.sensor_rot(key)), SENSOR_OFFSET[0] + lx, SENSOR_OFFSET[1] + ly)
        if not _try(t, [(x, y, -UK.sensor_rot(key))]) and not _try(t, _around(_kbb(FPS[ref]), t)):
            t.SetVisible(False); silk_missing.append(ref)
# SWD pin names, test pad and pad pair names: placed (again) and checked by tools/silk.py, which route_all.sh / route_delta.sh run
# strip parts and standoffs: reference near (or, for the big bodies, on) each part.  Order: the big parts, then the
# labels (test pads, pad pairs, SWD), then the small parts, most crowded first (they have the fewest free spots).
INSIDE = ("U20", "U21", "U300", "U301", "J1")    # muxes, MCU, LDO, USB-C: ref on the body between the pads


def _ref(ref, f):
    t = f.Reference()
    t.SetVisible(True)
    _style(t, (1.5, 1.3) if ref == "U300" else SILK_REF, 0)
    if not _try(t, _around(_kbb(f), t, inside=ref.startswith(INSIDE)), own=ref):
        _style(t, SILK_KEY, 0)                   # crowded: the smallest JLC text, then a fine search beside the part, then
        x0, y0, x1, y1 = _kbb(f)                 # give up
        fine = [(x, y, 90) for x in [x0 + 0.05 * i for i in range(-30, 0)] + [x1 + 0.05 * i for i in range(1, 31)]
                for y in [(y0 + y1) / 2 + 0.05 * j for j in range(-30, 31)]]
        fine.sort(key=lambda q: math.hypot(q[0] - (x0 + x1) / 2, q[1] - (y0 + y1) / 2))
        if not _try(t, _around(_kbb(f), t), own=ref) and not _try(t, fine, own=ref):
            t.SetVisible(False); silk_missing.append(ref)
            if os.environ.get("SILK_DEBUG"):
                from collections import Counter
                print(ref, Counter(_why[-400:]).most_common(6))


_LEDREFS = {o["ref"] for o in LED_CHAIN} | {c.GetReference() for _, _, c, _ in LED_SITES}     # no printed reference: all alike, chain order in led-chain.json
_strip = {r: f for r, f in FPS.items() if r not in key_refs and r not in _LEDREFS and not r.startswith(("SW", "TP", "PP"))}
_big = [r for r, f in _strip.items() if len(list(f.Pads())) > 4 or r.startswith(("H", "J", "Y"))]
for ref in sorted(_big, key=lambda r: (-len(list(_strip[r].Pads())), r)):
    _ref(ref, _strip[ref])
# labels: test pads (net name), pad pairs, SWD (reserve room; tools/silk.py lays them out for good)
for ref, f in sorted(FPS.items()):
    if ref.startswith("TP"):
        lab = TP_LABEL.get(f.Pads()[0].GetNetname(), f.Pads()[0].GetNetname())
    elif ref in PP_LABEL:
        lab = PP_LABEL[ref]
    else:
        continue
    t = free_text(lab)
    if _try(t, _around(_kbb(f, pads_only=True), t)) or (_style(t, SILK_KEY, 0) or
                                                         _try(t, _around(_kbb(f, pads_only=True), t))):
        board.Add(t)
    else:
        silk_missing.append(ref + " label")


def _crowd(r):
    x0, y0, x1, y1 = _kbb(_strip[r])
    c = ((x0 + x1) / 2, (y0 + y1) / 2)
    return -sum(1 for q, g in _strip.items() if q != r and math.dist(c, kxy_fp(g)) < 4.0)


def kxy_fp(g):
    return pcbnew.ToMM(g.GetPosition().x) - KX0, pcbnew.ToMM(g.GetPosition().y) - KY0


for ref in sorted((r for r in _strip if r not in _big), key=lambda r: (_crowd(r), r)):
    _ref(ref, _strip[ref])
import json as _j  # noqa: E402
BOARD_LABEL = "lykboard rev %s %s" % (BOARD_REV, _git_rev())
t = free_text(BOARD_LABEL, (1.2, 1.0))
_BL = _j.load(open(os.path.join(os.path.dirname(OUT), "fab_spec.json")))["silkscreen"].get("board_label_at")     # sheet mm, centre: clear of the power button (pcb/tools/silk.py keeps it)
if _try(t, ([(_BL[0] - KX0, _BL[1] - KY0, 0)] if _BL else []) + [(x, y, 0) for y in (BY + 1.9, BY + 1.2, BY + 2.6) for x in [USB_X + 20.0 + 2.5 * i for i in range(0, 45)] + [col(2) - 0.075 + 2.5 * i for i in range(-8, 30)]]):
    board.Add(t)
else:
    silk_missing.append("board label")
print("silk: %d texts, missing: %s" % (sum(1 for f in board.GetFootprints() if f.Reference().IsVisible())
                                       + sum(1 for d in board.GetDrawings() if d.Type() == pcbnew.PCB_TEXT_T),
                                       ", ".join(silk_missing) or "none"))


# ================================================================ BOARD SETTINGS / SAVE
os.makedirs(os.path.join(OUT, "renders"), exist_ok=True)
ds = board.GetDesignSettings()
ds.SetBoardThickness(mm(BOARD_THICKNESS))
pcb_path = os.path.join(OUT, "steno.kicad_pcb")
# named rule areas for the documented exceptions of pcb/fab_spec.json: the footprint's courtyard grown by margin_mm, both copper
# layers, no keep-out flags (it only scopes the .kicad_dru exception rule; the router and the exporter ignore it)
import json as _j
for _n, _e in _j.load(open(os.path.join(os.path.dirname(OUT), "fab_spec.json"))).get("exceptions", {}).items():
    _fp = next(f for f in board.GetFootprints() if f.GetReference() == _e["area_around"])
    _bb = _fp.GetBoundingBox(False)
    _m = mm(_e["margin_mm"])
    _z = pcbnew.ZONE(board)
    _z.SetIsRuleArea(True)
    _z.SetZoneName(_n)
    _z.SetLayerSet(pcbnew.LSET.AllCuMask())
    for _f in ("SetDoNotAllowZoneFills", "SetDoNotAllowTracks", "SetDoNotAllowVias", "SetDoNotAllowPads", "SetDoNotAllowFootprints"):
        getattr(_z, _f)(False)
    _o = _z.Outline()
    _o.NewOutline()
    for _x, _y in ((_bb.GetLeft() - _m, _bb.GetTop() - _m), (_bb.GetRight() + _m, _bb.GetTop() - _m),
                   (_bb.GetRight() + _m, _bb.GetBottom() + _m), (_bb.GetLeft() - _m, _bb.GetBottom() + _m)):
        _o.Append(_x, _y)
    board.Add(_z)

import attach_3d_models  # noqa: E402            (3D models for the switch and standoff footprints)
attach_3d_models.attach(board)
board.Save(pcb_path)

# Stackup (mask colour, surface finish) is patched as text: python pcbnew cannot edit the stackup list.
assert abs(sum(t for _, _, t, _, _ in STACKUP) + 2 * MASK_THICKNESS - BOARD_THICKNESS) < 0.1
layers = ['(layer "F.SilkS" (type "Top Silk Screen") (color "White"))',
          '(layer "F.Paste" (type "Top Solder Paste"))',
          '(layer "F.Mask" (type "Top Solder Mask") (color "%s") (thickness %g) (epsilon_r %g))'
          % (MASK_COLOUR, MASK_THICKNESS, MASK_ER)]
for name, typ, t, mat, er in STACKUP:
    if typ == "copper":
        layers.append('(layer "%s" (type "copper") (thickness %g))' % (name, t))
    else:
        layers.append('(layer "%s" (type "%s") (thickness %g) (material "%s") (epsilon_r %g) '
                      '(loss_tangent 0.02))' % (name, typ, t, mat, er))
layers += ['(layer "B.Mask" (type "Bottom Solder Mask") (color "%s") (thickness %g) (epsilon_r %g))'
           % (MASK_COLOUR, MASK_THICKNESS, MASK_ER),
           '(layer "B.Paste" (type "Bottom Solder Paste"))',
           '(layer "B.SilkS" (type "Bottom Silk Screen") (color "White"))']
stackup = ("(stackup " + " ".join(layers) +
           ' (copper_finish "%s") (dielectric_constraints no))' % SURFACE_FINISH)
txt = open(pcb_path).read()
if "(stackup" in txt:
    txt = re.sub(r"\(stackup.*?\n\t\t\)\n", stackup + "\n", txt, count=1, flags=re.S)
else:
    txt = txt.replace("(setup", "(setup\n\t\t" + stackup, 1)
open(pcb_path, "w").write(txt)

# Custom DRC rules: JLC silkscreen limits (pcb/fab_spec.json: text >= 1.0 mm high, 0.15 mm stroke) for every silk text.
import json as _jj
_SS = _jj.load(open(os.path.join(os.path.dirname(OUT), "fab_spec.json"))).get("silkscreen", {})
_SILK_MIN_H, _SILK_MIN_T = _SS.get("fab_min_text_height", 1.0), _SS.get("fab_min_stroke", 0.15)
with open(os.path.join(OUT, "steno.kicad_dru"), "w") as f:
    f.write('(version 1)\n'
            '(rule "silk text: JLC minimum"\n'
            '  (layer "B.SilkS") (condition "A.Type == \'Text\' || A.Type == \'Field\'")\n'
            '  (constraint text_height (min %.2fmm))\n  (constraint text_thickness (min %.2fmm)))\n'
            '(rule "silk text: JLC minimum (top)"\n'
            '  (layer "F.SilkS") (condition "A.Type == \'Text\' || A.Type == \'Field\'")\n'
            '  (constraint text_height (min %.2fmm))\n  (constraint text_thickness (min %.2fmm)))\n'
            % (_SILK_MIN_H, _SILK_MIN_T, _SILK_MIN_H, _SILK_MIN_T))
    # the documented exceptions of pcb/fab_spec.json (the LQFP-100 escape area keeps the fab's regular 0.127 mm); the last matching rule wins
    # an LED's own pads may come to 0.25 mm of its routed window (led_sites.EDGE_PAD; fab minimum 0.2)
    f.write('(rule "LED pads at their window"\n  (condition "A.Type == \'Pad\' && A.memberOfFootprint(\'LED*\')")\n'
            '  (constraint edge_clearance (min %.3fmm)))\n' % LS.EDGE_PAD)
    import json as _json
    for _n, _e in _json.load(open(os.path.join(os.path.dirname(OUT), "fab_spec.json"))).get("exceptions", {}).items():
        _c = "A.insideArea('%s') || B.insideArea('%s')" % (_n, _n)
        for _k in ("clearance", "track_width"):
            f.write('(rule "spec exception %s %s"\n  (condition "%s")\n  (constraint %s (min %.3fmm)))\n' % (_n, _k, _c, _k, _e[_k]))

# Hand-assembly BOM: one line per (value, footprint), DNP parts listed separately.
with open(os.path.join(OUT, "bom.csv"), "w") as f:
    f.write("qty,value,footprint,supplier_pn,populate,refs,note\n")
    groups = {}
    for fp in board.GetFootprints():
        ref = fp.GetReference()
        if ref.startswith(("SW", "H", "TP", "PP")) and fp.GetFPID().GetLibNickname() in ("steno_fp", "TestPoint"):
            continue                       # switches, holes, test pads and pad pairs are not parts
        key = (fp.GetValue(), str(fp.GetFPID().GetLibItemName()), not fp.IsDNP())
        groups.setdefault(key, []).append(ref)
    for (val, fpn, pop), refs in sorted(groups.items(), key=lambda kv: (not kv[0][2], kv[0][1], kv[0][0])):
        refs.sort(key=schematic.natural)
        f.write('%d,"%s",%s,"%s",%s,"%s","%s"\n' % (len(refs), val, fpn, LCSC.get((val, fpn), "?"),
                                                   "yes" if pop else "DNP", " ".join(refs),
                                                   BOM_NOTES.get((val, fpn), "").replace('"', "'")))

# Project libraries: the generated footprints (switch placeholder, standoff, pad pair, hand-solder LQFP-100) saved into steno_fp.pretty, plus lib tables for them and the symbols.
lib_dir = os.path.join(OUT, "steno_fp.pretty")
os.makedirs(lib_dir, exist_ok=True)
sexp_io = pcbnew.PCB_IO_MGR.FindPlugin(pcbnew.PCB_IO_MGR.KICAD_SEXP)
for fp in (switch_placeholder("REF**", "lib"), standoff("REF**"), pad_pair("REF**"), pad_row("REF**", len(BRAIN_LINK)), pad_row("REF**", 5, 1.27),
           esp_footprint(), mcu_footprint(), flash_footprint(),
           xtal_footprint(), led_footprint("REF**"), bq_footprint(), e73_footprint(), xkb5858_footprint()):
    fp.SetReference("REF**")
    fp.SetValue(str(fp.GetFPID().GetLibItemName()))
    sexp_io.FootprintSave(lib_dir, fp)
with open(os.path.join(OUT, "fp-lib-table"), "w") as f:
    f.write('(fp_lib_table (version 7)\n  (lib (name "steno_fp") (type "KiCad") '
            '(uri "${KIPRJMOD}/steno_fp.pretty") (options "") (descr "generated by tools/generate.py"))\n)\n')
with open(os.path.join(OUT, "sym-lib-table"), "w") as f:
    f.write('(sym_lib_table (version 7)\n  (lib (name "steno") (type "KiCad") '
            '(uri "${KIPRJMOD}/steno.kicad_sym") (options "") (descr "generated by tools/generate.py"))\n)\n')

pro = {
    "meta": {"filename": "steno.kicad_pro", "version": 3},
    "board": {"design_settings": {"rules": {"min_clearance": 0.15, "min_track_width": 0.15,
                                                    "min_via_diameter": 0.5, "min_through_hole_diameter": 0.3,      # JLC standard vias: 0.3 mm drill, 0.5 mm pad (anything smaller costs about $40 extra per order)
                                                    "min_hole_clearance": 0.25, "min_hole_to_hole": 0.25, "min_copper_edge_clearance": 0.3,            # NPTH / drill to copper; CONFIRM against the fab capability page before ordering
                                                    "min_via_annular_width": 0.1}}},      # the house spec of pcb/fab_spec.json (tests/test_fab_spec.py)
    "net_settings": {
        "classes": [
            {"name": "Default", "clearance": 0.15, "track_width": 0.2, "via_diameter": 0.6,
             "via_drill": 0.3, "diff_pair_width": 0.2, "diff_pair_gap": 0.15, "priority": 2147483647},
            {"name": "USB_HS", "clearance": 0.15, "track_width": USB_PAIR_WIDTH, "via_diameter": 0.6,
             "via_drill": 0.3, "diff_pair_width": USB_PAIR_WIDTH, "diff_pair_gap": USB_PAIR_GAP,
             "priority": 0},
            # +3V3A: 0.4 mm (1.2 mohm/mm at 1 oz).  On 2 layers each key column has its own trunk (6 sensors,
            # ~4 mA: < 1 mV drop); the strip feed carries ~60-110 mA.  On 4 layers the key area is a pour.
            {"name": "Analog_3V3A", "clearance": 0.2, "track_width": 0.4, "via_diameter": 0.6,
             "via_drill": 0.3, "diff_pair_width": 0.2, "diff_pair_gap": 0.15, "priority": 1},
            {"name": "Power", "clearance": 0.15, "track_width": 0.4, "via_diameter": 0.6,
             "via_drill": 0.3, "diff_pair_width": 0.2, "diff_pair_gap": 0.15, "priority": 2},
            # GND: its own class so tools/fr_roundtrip.py can tell Freerouting not to route it on 2 layers
            {"name": "Ground", "clearance": 0.15, "track_width": 0.3, "via_diameter": 0.6,
             "via_drill": 0.3, "diff_pair_width": 0.2, "diff_pair_gap": 0.15, "priority": 3},
        ],
        "meta": {"version": 4},
        "netclass_patterns": [{"netclass": "USB_HS", "pattern": "USB_D*"},
                              {"netclass": "Analog_3V3A", "pattern": "+3V3A"},
                              {"netclass": "Analog_3V3A", "pattern": "+3V3S"},
                              {"netclass": "Power", "pattern": "VBUS*"},
                              {"netclass": "Power", "pattern": "SYS"},
                              {"netclass": "Power", "pattern": "VBAT*"},
                              {"netclass": "Power", "pattern": "LED_5V"},
                              
                              {"netclass": "Ground", "pattern": "GND"}],
    },
}
json.dump(pro, open(os.path.join(OUT, "steno.kicad_pro"), "w"), indent=2)

# Mux table for the firmware, in libhmk's keyboard.json "analog.mux" layout (key numbers = position in layout.json + 1), plus the ADC channel of each input and the bootloader-entry key.
libhmk = {"mux": {"select": [name[1:] for _, name in MUX_SELECT_PINS],     # "PE7" -> "E7"
                  "input": [name.split("-")[0][1:] for _, name in MUX_INPUT_PINS],
                  "adc": MUX_INPUT_ADC,
                  "matrix": matrix},
          "mcu": MCU_PART, "hse_hz": int(HEXT_FREQ.split()[0]) * 1000000,
          "bootloader_key": {"id": BOOT_KEY, "mux": 0, "channel": 0, "input": MUX_INPUT_PINS[0][1]}}
json.dump(libhmk, open(os.path.join(OUT, "libhmk-analog.json"), "w"), indent=1)
# the plate / case outer outline (PCB outline grown by CASE_GAP + CASE_WALL), key-area mm, read by plate.py and cad/
json.dump({"grow": CASE_GAP + CASE_WALL, "case_gap": CASE_GAP, "case_wall": CASE_WALL,
           "edges": [[e[0]] + [list(q) for q in (e[1:3] if e[0] == "line" else e[1:4])] for e in PLATE_OUTLINE_EDGES]},
          open(os.path.join(OUT, "plate-outline.json"), "w"), indent=1)

with open(os.path.join(OUT, "netlist.md"), "w") as f:
    f.write("# Netlist (generated by tools/generate.py)\n\n"
            "The schematic `steno.kicad_sch` is generated from the same data (tools/schematic.py). "
            "Pin facts and their sources are in generate.py comments and pcb/README.md section 5.\n\n")
    f.write("Per-key sensor nets: `RAW_<id>` (sensor OUT, %s) -> %s -> `SENSE_<id>` (%s X7R to GND) -> mux input.\n\n"
            % (SENSOR_PART["value"], RFLT_VALUE, CFLT_VALUE))
    f.write("MCU %s, HSE %s. Bootloader-entry key: **%s** (U201 Y0 -> %s); the select pull-downs keep every "
            "mux on Y0 from reset, so the bootloader reads that one ADC input.\n\n"
            % (MCU_PART, HEXT_FREQ, BOOT_KEY, MUX_INPUT_PINS[0][1]))
    f.write("Board: %d copper layers, %.1f mm, %s, %s mask; USB pair %.2f / %.2f mm%s -> %.1f ohm differential.\n\n"
            % (COPPER_LAYERS, BOARD_THICKNESS, SURFACE_FINISH, MASK_COLOUR, USB_PAIR_WIDTH, USB_PAIR_GAP,
               (", ground pours %.2f mm either side (coplanar)" % USB_CPW_GAP) if USB_CPW_GAP else "", USB_PAIR_ZDIFF))
    f.write("## Key -> mux channel (libhmk matrix)\n\n"
            "`kicad/libhmk-analog.json` is the mux table in libhmk keyboard.json `analog.mux` layout plus ADC channels and the bootloader key "
            "(matrix is [mux input][select state], value = key number, 0 = spare channel tied to GND).\n\n"
            "| key # | id | ref | mux | channel | MCU pin |\n|---|---|---|---|---|---|\n")
    for i, key in sorted(enumerate(KEYS), key=lambda ik: _KEYNUM[ik[1]["id"]]):   # key # = libhmk's (layout.json order)
        m, ch = mux_slot[i]
        f.write("| %d | %s | U%d | U%d | Y%d | %s |\n" % (_KEYNUM[key["id"]], key["id"], i + 1, 201 + m, ch,
                                                      MUX_INPUT_PINS[m][1]))
    f.write("\n## Nets\n\n| net | pins |\n|---|---|\n")
    for n_, pins_ in sorted(netlist.items()):
        if n_.startswith("RAW_"):
            continue
        f.write("| %s | %s |\n" % (n_, ", ".join(pins_)))

schematic.write(os.path.join(OUT, "steno.kicad_sch"), parts,
                title="lykboard 76-key analog keyboard", power_flags=["VBUS_RAW", "VBUS", "GND", "+3V3A", "+3V3S", "VBAT_CELL"])
import parts_index  # noqa: E402   (hidden LCSC / MPN / Description fields and a Datasheet link on every symbol: KiCad Find, Edit Symbol Fields, BOM export)
parts_index.annotate_schematic(os.path.join(OUT, "steno.kicad_sch"))
print("wrote", pcb_path, "layers", COPPER_LAYERS, "%.1f mm" % BOARD_THICKNESS, "board %.1f x %.1f" % (BOARD_W, BOARD_H), "keys", len(KEYS),
      "nets", len(nets), "parts", len(parts), "rim vias", RIM_VIAS, "usb pair w %.2f s %.2f z %.1f" % (USB_PAIR_WIDTH, USB_PAIR_GAP, USB_PAIR_ZDIFF))
