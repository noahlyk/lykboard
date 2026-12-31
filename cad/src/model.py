"""lykboard parametric CAD: PCB, plate, switches, caps, standoffs, screws, case.

Geometry of the PCB and the plate comes from the KiCad files (pcb/kicad/*.kicad_pcb, through
extract.py and kicad-cli, plus pcb/kicad/plate-outline.json for the case); everything else is built here from the PARAMETERS block below.

Coordinates: millimetres.  X right, Y towards the BACK of the keyboard (USB-C side), Z up.
Origin: front-left corner of the PCB bounding box, Z = 0 on the PCB TOP face (switch side).
A KiCad point (x, y) maps to X = x - x_min, Y = y_max - y.

Values marked UNVERIFIED are placeholders (mostly Gateron KS-33 numbers standing in for the
Gateron Low Profile Magnetic Jade, which has no published drawing).  Change them here when
samples arrive and re-run `make cad`.
"""
import json, math, os, sys

from build123d import (Align, Axis, Box, GeomType, Cone, Cylinder, Edge, Face, Kind, Location, Plane, Solid,
                       RectangleRounded, RegularPolygon, Vector, Wire, extrude, fillet, import_step, offset)

# =====================================================================================
# PARAMETERS  (mm, degrees)
# =====================================================================================
# --- case variant (owner 2026-12-28: committed to 6 mm standoffs) ---
# "slim" (default, what `make cad` writes into cad/): 6.0 mm lower standoffs, the dongle pocket between two key columns with the hook latch
# (latch.py), a 3 mm 304050 cell in a shallow floor recess, local floor pockets under SW700 and J700, countersunk screws top and bottom.  "dongle8": the older 8.0 mm case with the dongle slot and the 4.0 mm cell; `CASE_VARIANT=dongle8 make cad`
# writes it into cad/out/dongle8/ (git-ignored) and leaves the committed files alone.
CASE_VARIANT = os.environ.get("CASE_VARIANT", "slim")
assert CASE_VARIANT in ("slim", "dongle8"), CASE_VARIANT
DONGLE8 = CASE_VARIANT == "dongle8"

# --- boards (thickness is read from the KiCad files and asserted against these) ---
PCB_T = 1.2                       # PCB thickness (pcb/kicad/steno.kicad_pcb stackup)
PLATE_T = 1.2                     # top plate thickness, black FR4 (pcb/kicad/plate.kicad_pcb)
PCB_COPPER_LAYERS = 4             # check: steno.kicad_pcb copper layer count
EDGE_FROM_CAP = 2.5               # check: PCB outline is this far from the nearest keycap edge (= 2.0 beyond the key cells)

# --- switch: Gateron Low Profile Magnetic Jade, KS-33CF10B030NW-D272 ---
# Values marked [SPEC] are from the Gateron spec sheet KS-33CF10B030NW-D272 v2 (2024-08-08), page 7 drawing, as
# summarised in docs/research-hardware-gates.md section 1.  Values marked UNVERIFIED are not on the drawing
# (corner radii, stem well, the stem height above the housing was scaled off the drawing: +-0.2).
SW_TOP_W = 14.60                  # [SPEC] top housing, square, sits on the plate top
SW_TOP_R = 0.8                    # UNVERIFIED corner radius of the top housing
SW_ABOVE_PLATE = 3.35             # [SPEC] housing top to the shoulder (= plate top face)
SW_BOTTOM_W = 13.95               # [SPEC] lower body 14.00 +-0.05 (the low tolerance is modelled) in the 14.00 plate window
SW_BOTTOM_R = 0.6                 # UNVERIFIED corner radius (the plate cut-out has 0.5 mm corner reliefs)
SW_SHOULDER_TO_CASE = 2.50        # [SPEC] shoulder to bottom of the lower case +-0.05 (the drawing's section shows that bottom ON the PCB: plate top 2.50 above the PCB top)
SW_BELOW_PLATE_TOP = SW_SHOULDER_TO_CASE          # plate top face (= shoulder) down to the bottom of the lower case (housing geometry, not the seat)
# THE ONE CONSTANT of the upper stack: PCB top face to plate underside, 1.30 = 2.50 - 1.20 [SPEC].  The switches are clipped INTO the plate from above first:
# the 14.60 rim rests on the plate top, the 14.00 body goes through the window, the clips hold a 1.2 plate, and the lower case ends 2.50 below the rim, on
# the PCB.  Two pegs locate it, nothing is soldered.  History: 3.60 from 2026-12-29 to 12-31, measured on a build whose plate lay on top of the switch rims
# (switches already in the PCB); found and confirmed by the owner on 2026-12-31, one switch tried in the plate clicks in.  If a build ever measures more
# than 1.30 again, look at how it was put together first.  The spacer, the wall height and every Z level follow this number; the top screw is TOP_SCREW_L.
PLATE_GAP = round(SW_SHOULDER_TO_CASE - PLATE_T, 3)                    # 1.30
SW_SEAT_LIFT = round(PLATE_GAP + PLATE_T - SW_SHOULDER_TO_CASE, 3)     # bottom of the switch's lower case above the PCB top: 0 = on the board, as drawn
SW_PEG_D = 1.70                   # [SPEC] two locating pegs, dia 1.70 +-0.05
SW_PEG_X = 5.075                  # [SPEC] at x = +-5.075 from the switch centre, y = 0
SW_PEG_LEN = 3.00                 # [SPEC] pegs below the case bottom
SW_POST_D = 5.0                   # [SPEC] centre post dia 5.00 (through the 5.20 PCB hole)
SW_POST_BELOW_SHOULDER = 6.20     # [SPEC] post end below the shoulder +-0.05
SW_STEM_ARM_L = 4.0               # [SPEC] MX cross stem, 4.00 long
SW_STEM_ARM_W = 1.10              # [SPEC] cross arm 1.10 (the other arm is 1.28)
SW_STEM_ARM_W2 = 1.28             # [SPEC]
SW_CAP_SEAT = 3.6                 # stem top above the housing at rest: scaled off the drawing (+-0.2), also the cap skirt gap
SW_TRAVEL = 3.5                   # total travel, Gateron LP Jade product page / spec
SW_STEM_INSERT = 2.5              # UNVERIFIED stem length inside the cap socket
SW_STEM_WELL = 5.7                # UNVERIFIED square opening in the housing the stem collar (dia 5.70 [SPEC]) slides in (depth = travel + 0.2)
SW_SENSOR_OFFSET = 4.30           # [SPEC] Hall sensor centre 4.30 from the switch centre, toward the logo side
SW_TURN_EXCEPT = ()               # HARD RULE (owner): all 76 switches go in the same way round, as drawn: logo side (Hall sensor,
                                  # SOUTH) to the typist, LED window to the USB-C.  No key is turned 180 deg (thumbs follow their
                                  # 20 deg tilt).  Read from where each key's sensor U<n> sits; check.py fails on any turned key
SW_PCB_PEG_HOLE = 1.70            # [SPEC] PCB holes the drawing asks for: 2 x dia 1.70 for the pegs ...
SW_PCB_POST_HOLE = 5.20           # [SPEC] ... and dia 5.20 for the centre post (check.py compares the KiCad footprint)
PLATE_WINDOW = 14.00              # [SPEC] plate window, square (+0.05 / -0.02); KiCad plate has 0.5 mm corner radii
SW_PCB_HOLE_FIT_MIN = 0.05        # check: radial clearance wanted between a switch peg / post and its PCB hole (WARN below)

# --- keycap: SP Keyboards F5 flat, 1u (docs/keycaps.md) ---
CAP_W = 18.29                     # 0.720 in square (SP Keyboards listing)
CAP_H = 3.8                       # "just over 0.150 in" tall (SP Keyboards listing)
CAP_CORNER_R = 1.0                # UNVERIFIED corner radius in plan view
CAP_TOP_EDGE_R = 0.6              # UNVERIFIED top edge rounding
CAP_WALL = 1.0                    # UNVERIFIED skirt wall
CAP_TOP_T = 1.0                   # UNVERIFIED top thickness
CAP_STEM_OD = 5.5                 # MX-style socket cylinder (F5 stem is flush with the skirt)
CAP_CROSS_L, CAP_CROSS_W = 4.1, 1.31   # MX socket cross
MIN_CAP_GAP = 0.99                # check: neighbouring caps at least this far apart (design gap 1.0)

# --- standoffs and screws (one post per M2 hole in the PCB and the plate) ---
# Each post, from the case floor up:  LOWER standoff (M2 female-female hex, floor to PCB bottom, 4.0 mm stock size)
# -> PCB -> UPPER spacer (PCB top to plate underside) -> plate.  One M2 screw from the plate top goes through the
# plate, the spacer and the PCB hole into the lower standoff; one M2 screw from under the case floor goes into the
# same lower standoff from below.  The case floor therefore never touches the PCB: the posts carry everything.
# STANDOFF_HEIGHT = distance from the PCB TOP face to the plate UNDERSIDE (the upper spacer) = PLATE_GAP (see the switch block): the switch's lower case
# rests on the PCB while its rim sits on the plate.  check.py fails if the levels disagree and WARNs if PLATE_GAP is not the drawing's 1.30.
STANDOFF_HEIGHT = PLATE_GAP                        # 1.30 = 2.50 (shoulder to case bottom) - 1.20 plate
STANDOFF_LOW_H = 8.0 if DONGLE8 else 6.0   # lower standoff, M2 F-F hex length; floor top to PCB bottom (see BOTTOM_CLEARANCE_MIN).
                                  # slim 6.0: the switch posts end 3.5 above the floor, SW700 and J700 need the floor pockets below.
                                  # 8.0 = wireless rev C (docs/wireless.md): receiver pocket (5.6 slot), 4 mm cell, right-angle
                                  # power switch (5.8).  The wired-only case used 3.0 (+ USB floor pocket)
STOCK_STANDOFF_L = [5, 6, 8, 10, 12]   # 6: the owner's assortment (ordered 2026-12-28)  # M2 F-F hex standoff lengths seen STOCKED in the catalogs (Wurth WA-SBRII 970050244 / 970080244 / 970100244 / 970120244,
                                  # DigiKey and RS listings, 2026-12-17).  3, 4, 6, 7 mm may exist (Accu Components lists 4 mm up) but were not seen
                                  # in a catalog page: check.py WARNs on a length that is not in this list
USB_FLOOR_POCKET = True           # pocket in the floor top under the USB-C receptacle (its depth = receptacle height + BOTTOM_CLEARANCE_MIN below
                                  # the PCB), so the lower standoff is set by the next tallest part.  False = the standoff must clear 3.31 + 0.5
USB_POCKET_MARGIN = 0.5           # pocket oversize round the receptacle body (plan view)
STANDOFF_AF = 4.0 if DONGLE8 else 3.0   # slim: the owner's brass M2 x 6 F-F kit does not state it; 3.0 assumed until measured (3.0 and 4.0 both checked).  M2 F-F hex standoff, across flats: the STANDARD size (Wurth WA-SBRII 9700x0244 = 4.0, Essentra 301108040050 = 4.0,
                                  # Accu Components HHTPS-M2 = 4.0; the 3.5 used before was an assumption, no stocked M2 F-F hex has it).  Modelled as a sharp
                                  # hex (corner R = AF / sqrt 3 = 2.31): real parts have turned corners, so the check is conservative
STANDOFF_ROUND = {"H22": 3.0} if DONGLE8 else {}     # slim: no round one in the kit (H22 with 4.0 AF: check.py "standoffs 4.0 AF")
                                  # holes that take a ROUND M2 F-F standoff of this OD instead of the hex (same length; Mac 8 round M2 family, OD 3.0, RS 500-6542 is
                                  # the 3 mm one): the pad of U303 pin 3 (USB D+) is only 1.951 mm from the centre of H22, the 4.0 AF hex reaches 2.00 (it would sit on the pad)
STANDOFF_PAD_MIN = 0.2            # check: a lower standoff stays this far from every copper pad on the PCB underside
STANDOFF_L_TOL = 0.15             # check: the lower standoff may be this much longer / shorter than STANDOFF_LOW_H (DIN 6334 / catalog +-0.1..0.2)
# Upper spacer: one PRINTED ring per post (22, all alike, H22 included), STANDOFF_HEIGHT tall, OD 4.0, printed bore 2.3 (stl/spacer-1.30-plate.stl, 22 + 8
# spares), laid on the board round each screw hole before the plate goes down.  It takes the clamp load of the top screw; without it the screw pulls the
# plate down on the clips of the nearest switches (their rims lie ON the plate and cannot hold it up): snug only until the rings are printed.
# No washer (WASHER_T 0 = none; the older stack was a 1.0 spacer + a 0.3 ISO 7092 washer).
SPACER_H, SPACER_OD = STANDOFF_HEIGHT, 4.0
WASHER_T, WASHER_OD = 0.0, 4.5
WASHER_SWITCH_MIN = 0.1           # check: the washer (widest part of the upper stack) stays this far from a switch bottom housing in plan view
SPACER_PRINT_BORE = 2.3            # bore in the STL (printed holes come out small); the model uses SPACER_BORE
SPACER_STACK_TOL = 0.05           # print the ring this close to STANDOFF_HEIGHT, and all alike
STANDOFF_BORE = 1.6               # M2 thread minor diameter (the screw overlap here is the intended thread fit)
SPACER_BORE = 2.2                 # plain spacer bore (screw passes freely, same as the PCB / plate holes)
SCREW_D = 2.0                     # M2
SCREW_HEAD_D = 3.5                # ISO 7380 M2 low button head: dk 3.5
SCREW_HEAD_K = 1.1                # ISO 7380 M2: k 1.1
SCREW_TIP_GAP = 0.2               # minimum gap left between the two screw tips inside the lower standoff
ENGAGE_MIN = 1.2                  # minimum thread engagement per screw (3 threads at 0.4 pitch); loads here are tiny
TOP_SCREW_L = 6 if DONGLE8 else 5   # plate 1.2 + gap 1.3 + PCB 1.2 = 3.7.  M2x5: 1.34 (length with the head) to 2.24 (head 0.9 extra) of thread in the 6.0
                                  # standoff; M2x8 meets the bottom screw there, M2x6 does when it is sunk flush (check.py "screw lengths").  8 mm variant:
                                  # M2x6, 2.3 mm.  None = longest stock length that leaves SCREW_TIP_GAP above the bottom screw
SCREW_HEAD_EXTRA = 0.0 if DONGLE8 else 0.9   # the owner's screws are sold by the length WITHOUT the head: an "M2x4" is about 4.9 overall.  The model and
                                  # the overlap check use the long reading (L + this); engagement is checked with the short one.  k max 1.2
BOTTOM_SCREW_L = None if DONGLE8 else 4     # None = shortest stock length with ENGAGE_MIN thread past the floor
M2_STANDARD_L = [2, 2.5, 3, 4, 5, 6, 8, 10, 12, 16]

# --- flusher / thinner hardware (ASSEMBLY.md "Thinner and flusher": every option with its saving) ---
# TOP_SCREW_MODE: "button"      ISO 7380 button head on the plate top, SCREW_HEAD_K proud (no machining of the plate)
#                 "countersunk" M2 flat head (ISO 7046 / DIN 965 class, dk 3.8, k 1.2) in a 90 deg countersink cut into the 1.2 plate:
#                               flush (head 0.04 below the face).  CHANGES THE PLATE (cone dia CSK_SINK_D, 0.35 mm land): owner decision
#                 "below"       no screw on the plate top: the plate is bonded to the upper spacers, one long screw from under the floor
#                               threads into the (tapped) spacer.  Plate holes stay open (or the plate is re-ordered without them)
# BOTTOM_SCREW_MODE: "button" head SCREW_HEAD_K below the floor | "counterbore" ISO 7380 head sunk into a counterbore (floor >= K + 0.5)
#                    | "countersunk" flat head in a 90 deg countersink in the floor (printed; flush, 0.85 mm land left)
TOP_SCREW_MODE = "button" if DONGLE8 else "countersunk"   # slim: flat heads on top too; the FR4 plate is countersunk by hand (90 deg, CSK_SINK_D)
BOTTOM_SCREW_MODE = "countersunk"
CSK_HEAD_D = 3.8                  # M2 countersunk head dk (ISO 7046-1 / DIN 965 max; check the supplier's drawing)
CSK_HEAD_K = 1.2                  # listed head height k max; the 90 deg cone itself is (dk - d) / 2 = 0.9 deep
CSK_SINK_D = 3.9                  # countersink diameter at the surface (head dk + 0.1)
CSK_RECESS = 0.04                 # head top sits this far below the surface in the model (real: 0 to 0.05, dk tolerance)
CSK_MIN_LAND = 0.3                # check: material left between the cone and the far face of a countersunk plate / floor

# --- bottom-side part heights (max body height below the PCB), by footprint name ---
# Datasheet maxima where known; the courtyard polygon is used as the plan-view envelope.  No KiCad 3D models
# are installed on this machine (/usr/share/kicad/3dmodels is missing), so these are the packages' JEDEC /
# datasheet maxima, not measurements of the models.
PART_HEIGHT = {
    "USB_C_Receptacle": 3.31,               # fallback for any "USB_C_Receptacle*" footprint (J1); GCT USB4105 3.31 / USB4216 3.16 per docs/research-hardware-gates.md
    "USB_C_Receptacle_GCT_USB4085": 3.31,   # UNVERIFIED (8.94 x 3.26 mm USB-C shell + seat); GCT drawing not read
    "SOT-223-3_TabPin2": 1.8, "SOIC-16_3.9x9.9mm_P1.27mm": 1.75, "TSSOP-16_4.4x5mm_P0.65mm": 1.2, "LQFP-100_14x14mm_P0.5mm_HandSolder": 1.6,
    "SOT-23-6": 1.45, "SOT-23": 1.2, "C_0805_2012Metric": 1.45, "R_0805_2012Metric": 0.7,
    "L_0805_2012Metric": 1.25, "C_0603_1608Metric": 0.95, "R_0603_1608Metric": 0.6,
    "Fuse_1206_3216Metric_Pad1.42x1.75mm_HandSolder": 1.1, "D_SOD-123F": 1.1,
    "Crystal_SMD_3225-4Pin_3.2x2.5mm_ExtPads": 1.0,    # Y1 25 MHz and Y400 40 MHz (YXC X322540MPB4SI): 3225 bodies 0.8-1.0, take 1.0
    # rev B brain (underside): datasheet maxima
    "QFN-56-1EP_7x7mm_P0.4mm_EP4x4mm_HandSolder_Vias": 0.9,   # U400 ESP32-S3R8, QFN-56 7 x 7 x 0.90 max (datasheet v2.2 package outline)
    "MSOP-10_3x3mm_P0.5mm": 1.1,                       # U304 FSUSB42MUX, MSOP-10, 1.10 max
    "WSON-8-1EP_8x6mm_P1.27mm_EP3.4x4.3mm_HandSolder": 0.8,       # U401 W25Q01JV WSON-8 8 x 6, 0.80 max; KiCad has no 3D model for it: box stand-in
    "C_0402_1005Metric": 0.6,                          # 0402 MLCC 0.50 +-0.05, up to 0.6 for 1-10 uF
    "TestPoint_Pad_D1.0mm": 0.1, "TestPoint_OnTrace": 0.1, "PadPair_P2.54mm": 0.1,
    "PadRow_1x10_P1.20mm": 0.1,                        # J400 brain link pads, not fitted (pads only)
    # per-key LEDs and their supply (docs/leds.md)
    "LED_SK6812MINI-E_ThroughBoard": 0.94,             # SK6812MINI-E-012 soldered upside down: 0.94 mm of body below the lead plane (the board's underside); the 0.84 mm lens part is in the cut-out
    "Crystal_SMD_3215-2Pin_3.2x1.5mm": 0.9,            # Y800 32.768 kHz (Epson FC-135: 0.8 typ, 0.9 max)
    "VQFN-16-1EP_3x3mm_P0.5mm_EP1.68x1.68mm_HandSolder": 1.0,      # U700 BQ24075 VQFN-16, 1.00 max
    "SOT-23-5": 1.45,                                  # U501 SN74AHCT1G125DBV (1.45 max, JEDEC SOT-23)
    "C_1206_3216Metric": 1.8,                          # C501 47 uF X5R 1206 (up to 1.8 mm for the 47 uF class; Samsung CL31A476 1.6 +-0.2)
}
DNP_NOTE = "J2 (1x5 1.27 mm SWD header) is DNP: pads only; a fitted header would need about 4 mm under the PCB"
REAL_SEAT = 0.08                  # KiCad exports the underside parts 0.08 mm below its board face (copper + mask); seat them on the face
REAL_MAX_Z = {"LED_SK6812MINI-E_ThroughBoard": 1.0}   # the reverse-mount SK6812MINI-E model: its lens (0.84 above the lead plane) stands in the board's cut-out, so
                                  # the real model reaches 0.84 above the board face; before this every one of the 76 LEDs stayed a courtyard box (5 kinds rejected)
REAL_MATCH_MM = 2.5               # a real model belongs to the footprint whose position is within this of the model's centre
COURTYARD_EXCESS = 0.25           # KiCad courtyard = part + pads + this keep-out margin (IPC nominal, UNVERIFIED per footprint);
                                  # the plan-view envelope of a bottom part is its courtyard shrunk by this
BOTTOM_CLEARANCE_MIN = 0.5        # check: air between the tallest bottom-side part and the floor (STANDOFF_LOW_H - tallest)

# --- case: a TRAY (floor + walls).  The top plate is the top surface: it sits on the wall tops, outer edge flush ---
# Outer outline = pcb/kicad/plate-outline.json (the PCB outline grown by CASE_GAP + CASE_WALL, true arcs); the plate
# has the same outline, so plate edge and wall outer face are one flush surface (no lip, no seam to align).
CASE_GAP = 0.3                    # clearance PCB outline -> inner wall face (asserted against plate-outline.json)
CASE_WALL = 2.0                   # wall thickness (user: as thin as is still reasonable; 5 perimeters at 0.4 mm)
CASE_FLOOR_T = 2.0                # floor: 8 layers at 0.2 / 4 perimeters; carried every ~40 mm by the 20 posts, the
                                  # 1.2 mm PCB above is the stiff part.  M2 bottom screw bears on it
CASE_BOTTOM_EDGE_R = 1.0 if DONGLE8 else 0.55  # outer bottom edge rounding (the top edge stays sharp: flush with the plate).  slim: 0.55, because the
                                  # button counterbore and the USB funnel end 1.1 above the floor underside (1.0 would leave a 0.1 rim at the face)
# local pockets in the floor top (depth below floor_top; 0 = none).  wireless.floor_pockets
SW_POCKET = 0.0 if DONGLE8 else 0.7     # under SW700 (5.8 below the PCB): 0.9 air, floor 1.3; also the way in for the button cap's flange
CONN_POCKET = 0.0 if DONGLE8 else 0.5   # under J700 and its plug (5.6): 0.9 air, floor 1.5
BATT_POCKET = 0.0 if DONGLE8 else 0.5   # the cell bay: floor 1.5 left; 0.55 over the swollen 3.0 cell to the post ends
POCKET_FLOOR_MIN = 1.0                 # check: floor left under every pocket
TAPE_T = 0.0                      # double-sided film tape between wall top and plate underside.  0 = NO TAPE (owner 2026-12-29: the case is opened again and
                                  # again, screws only, nothing bonded).  0.15 brings the tape strip back
PLATE_WALL_GAP = 0.15             # without tape the wall top stays this far under the plate: the 22 posts (and the switches) carry the plate, never a wall
                                  # that printed 0.1 tall.  0.15 = where the tape was: the walls end at the same height as in the 2026-12-28 print set (10.35)
GUIDE_W = 0.2                     # glue guide line on the plate underside (silk): width and print thickness
GUIDE_T = 0.03
TAPE_INSET = 0.3                  # tape strip kept this far from both wall faces (no ooze at the flush edge)
BOSS_HOLE = 2.4 if DONGLE8 else 2.2   # slim: 2.2 (+22 % floor under a 3.0 AF standoff: 4.0 mm2 instead of 3.3).   M2 clearance hole through the case floor (printed)
# a low hex socket on the floor round every lower standoff: it takes a 3.0 to 3.2 mm AF hex, locates it and stops it turning while the second
# screw is tightened.  A raised collar, not a recess: no level changes.  The floor pockets and the latch cut it where they run.  0 = none.
# It does NOT take a 4.0 AF standoff.
STANDOFF_SOCKET_H = 0.0 if DONGLE8 else 0.8
STANDOFF_SOCKET_AF = 3.35         # across flats of the socket (3.0 to 3.2 standoff + print shrink); a UNVERIFIED fit, no part measured
STANDOFF_SOCKET_OD = 5.2          # round outside (0.67 wall at the socket corners)
USB_RECEPTACLE = "GCT USB4105-GF-A-060 (on the PCB; LCSC C3025063)"   # matches the PCB footprint: the cutout check below compares it
USB_CLEARANCE = 0.15              # auto cutout: clearance round the receptacle shell on every side (snug, slightly loose; FDM prints holes small: file or raise if it rubs)
USB_CLEARANCE_MIN = 0.1           # check: the cutout must leave at least this round the shell actually on the PCB
USB_CUTOUT_W = None               # cutout width;  None = receptacle width (KiCad fab outline) + 2 * USB_CLEARANCE (= 9.95 for the USB4085)
USB_CUTOUT_H = None               # cutout height; None = receptacle height (PART_HEIGHT) + 2 * USB_CLEARANCE (= 4.31)
                                  # check.py WARNs when a fixed number differs from the auto value (receptacle changed)
USB_TOP_TAILS = {                 # THT leads poking out of the PCB TOP (the receptacle is on the underside): (signal, shell) mm
    "USB_C_Receptacle_GCT_USB4085": (0.40, 0.90),   # GCT drawing: tails 1.60 / legs 2.10 below the seat, 1.2 board
    "USB_C_Receptacle_GCT_USB4105": (0.0, 0.0),     # -060 stakes 0.60 stay inside the 1.2 board
    "USB_C_Receptacle_GCT_USB4105-xx-A_16P_TopMnt_Horizontal": (0.0, 0.0),   # same part, exact KiCad name (0.6 mm stakes: distributor listing, GCT drawing not read: UNVERIFIED)
}
USB_TOP_TAIL_UNKNOWN = 1.0        # any other THT receptacle: assume 1.0 (conservative) until its drawing is read
USB_CUTOUT_R = None               # cutout corner radius; None = the shell's own corner radius + USB_CLEARANCE, so the opening is the shell outline
                                  # grown evenly (the shell profile is read from the receptacle's real 3D model, USB_SHELL_FALLBACK without one)
USB_SHELL_FALLBACK = (8.94, 3.16, 1.28)   # shell W x H, corner R (USB4105 model: 8.94 x 3.16, R 1.28) when no real model is loaded
USB_CHAMFER = 0.8                 # 45 degree lead-in chamfer on the outside of the cutout (helps a plug overmould find it)
# Plug pocket: a stepped opening, a wide shallow pocket in the outer wall face in front of the receptacle cutout.  The USB4105 mouth sits
# ~1.7 mm behind the case face and a fully mated plug keeps its overmould face >= USB_PLUG_FACE_MIN (GCT drawing, "1.85 Min") in FRONT of the
# mouth, so with the mouth 0.125 behind that the overmould needs no pocket at all; the pocket is the margin for placement tolerance and
# for the footprint overhang question (a mouth deeper than USB_PLUG_FACE_MIN needs overmould depth).  None = off (then USB_CHAMFER applies)
USB_PLUG_FACE_MIN = 1.85          # mated plug overmould face to receptacle mouth, minimum (GCT USB4105 drawing sheet 1)
USB_POCKET_W = 12.6               # pocket width (X), centred on the receptacle; the spec overmould is 12.35 wide at most
USB_POCKET_H = 5.35               # pocket height (Z); its TOP is USB_POCKET_SKIN under the wall top, so the bottom lands USB_POCKET_SKIN above the floor underside
USB_POCKET_D = "flush"            # pocket depth into the wall: "flush" = down to USB_POCKET_FLUSH_GAP in front of the receptacle mouth (the port sits flush
                                  # with the pocket floor), capped at CASE_WALL - USB_POCKET_SKIN; or a number in mm
USB_POCKET_FLUSH_GAP = 0.1        # pocket floor to receptacle mouth with USB_POCKET_D "flush"
USB_POCKET_CENTRED = True         # pocket = the shell outline grown by USB_POCKET_BORDER, centred on the shell (same shape as the port)
USB_POCKET_BORDER = 1.9           # cable relief: the shell outline grown by this much (12.74 x 6.96: a 12.35 x 6.5 spec plug body + 0.2);
                                  # it may break out through the case bottom (a rounded notch); None = as wide as the skins allow, closed
USB_POCKET_R = 2.2                # pocket corner radius (the plug overmould is a rounded rectangle; 2.2 of the 2.875 half height is nearly a stadium)
USB_POCKET_RIM = 0.35             # fillet on the pocket's outer rim (a soft edge instead of a knife edge in the printed wall face; 0 = off)
USB_FUNNEL = (1.8, 1.8, 0.8)      # lead-in dish round the cable relief (owner: a plug should find the port): grows the relief outline by 1.8 each side and 1.8 DOWN (the top stays under the wall top) at the wall face, tapering to the relief outline 0.8 deep; None = off
USB_POCKET_SKIN = 0.6             # check: material kept above and behind the pocket (printed; under the plate), and below it unless it breaks out
USB_POCKET_OPEN_BOTTOM = False    # True: pocket runs out through the floor underside (no skin below): admits 6.4 mm tall overmoulds, costs the floor edge strip
USB_PLUG_CLEAR = 0.2              # check: plug overmould to pocket wall, each side
USB_PLUGS = (("compact 10 x 5", 10.0, 5.0), ("common 12 x 6.5", 12.0, 6.5), ("USB-C spec maximum 12.35 x 6.5", 12.35, 6.5))   # overmould W x H, centred on the shell
SPLIT_X_OFFSET = None             # None = chosen by the build: closest to the board centre where the lap joint clears
                                  # every post and the USB cutout (model.choose_split); a number = fixed offset
SPLIT_LAP = 8.0                   # lap joint length: floor lower half and wall outer half of the left part reach under/over the right
SPLIT_FIT_GAP = 0.2              # print clearance in the lap joint
SPLIT_POST_CLEAR = 3.0            # lap zone stays this far from a post centre (hex corner radius is 2.02) and ...
SPLIT_USB_CLEAR = 2.0             # ... this far from the USB opening and the wireless features (switch boss, cell bay, pocket)
FOOT_D = 10.0                     # UNVERIFIED adhesive pads, diameter
FOOT_H = 0.6                      # pad height (was 2.0 bumpers).  Must be >= the bottom head proud + FOOT_MIN_CLEAR (flush heads: 0.3).  0 = no feet
FOOT_RECESS = 0.0                 # pocket in the floor underside the pad sits in (0 = none); floor left under it >= FOOT_FLOOR_MIN
FOOT_MIN_CLEAR = 0.3              # check: pad protrudes at least this much beyond the lowest screw head
FOOT_FLOOR_MIN = 1.0              # check: floor left under a foot pocket / the USB pocket (printed)
FOOT_MIN_EDGE = 3.0               # foot stays this far inside the outer outline
PLATE_LIGAMENT_MIN = 0.4          # check: plate material left between a countersink rim and a switch window / the plate edge

# --- wireless (rev C, docs/wireless.md sections 5, 7, 9) ---
# Power switch XKB5858-Z-F: right angle latching, under the PCB, plunger out of the back wall (pcb/tools/part_models.py,
# from drawing X-XKB5858-Z-F; check a sample).  PWR_SW_AT is THE one position parameter: centre of SW700 in key-area mm
# (the frame of pcb/tools/placement.json "wireless"); check.py FAILs if the board's SW700 is elsewhere.  The NC leads
# 5 / 6 have no pads (clip them): they would sit on standoff H2.
PWR_SW_AT = (134.5, 4.5)
PWR_SW_BODY = (5.8, 5.1, 5.8)     # width, depth, height below the PCB (drawing X-XKB5858-Z-F rev A1: 5.80 +-0.10 x 5.10 +-0.10 x 5.80)
PWR_SW_GUIDE = (3.6, 2.45, 3.0)   # the keystake's thick stem in front of the body (MOVES with the tip; called "bushing" before): width 3.60, height 3.00 [drawing], length 2.45 (scaled off the drawing: 2.36 in the plan view, 2.52 in the side view; not dimensioned)
PWR_SW_PLUNGER = (2.0, 2.65, 2.0) # plunger: 2.00 high [drawing], 2.0 wide (scaled), 2.65 long past the bushing (guide + plunger = 5.10 [drawing, +-0.2], the split is scaled)
PWR_SW_AXIS = 2.9                 # plunger axis below the PCB bottom
PWR_SW_LATCH = 1.5                # latched position, mm further in [drawing: lock stroke 1.5 +-0.2]
PWR_SW_FULL = 2.0                 # full push [drawing: full stroke 2.0 +-0.2]
PWR_SW_TOL = 0.2                  # the drawing's tolerance on both strokes and on the 5.10 plunger projection (X.xx +-0.20)
# Button (redesigned 2026-12-29: the old cap sat on the plunger with a 0.2 mm dimple and a 0.55 flange, so it turned and fell off the part).
# What the drawing X-XKB5858-Z-F rev A1 shows: the "keystake" (item 1) is ONE moving piece, a 3.60 x 3.00 stem that slides into the 5.8 x 5.8 body and a
# 2.0 x 2.0 tip, 2.65 long, with two grooves (the detail view draws the tip's end about 2.4 wide over a 2.0 neck: caliper it, ASSEMBLY.md).  PWR_SW_GUIDE
# above is that stem: it MOVES with the tip, so nothing of the cap has to clear it.
# The cap is carried BY THE SWITCH: a square socket PWR_CAP_SOCKET deep goes over the whole tip (the tip end bottoms in it; a shorter tip lets the cap's rear
# sit on the stem's shoulder instead), so the square tip keys it against turning and it cannot tip over.  It floats in the case: a round bore through the
# plain 2.0 wall with PWR_BORE_D - PWR_CAP_D of play (board to case position error), and behind the wall a rectangular key block between two cheeks that
# rise from the floor.  The block cannot pass the bore: the cap can neither come out nor stand proud, and with a loose socket the cheeks still stop it
# turning.  Nothing is glued or snapped: push the cap onto the switch, then put the board in (it tilts in, back edge first; the cap enters the bore from inside).
# Depths are from the wall face.  The plunger tip is t_tip = 1.15 behind the wall face (switch bought, PCB ordered): face recess = t_tip - PWR_CAP_FACE_T.
PWR_CAP_D = 5.4                   # button diameter (limited by the PCB: the plunger axis is only 2.9 under it)
PWR_CAP_FACE_T = 0.84             # solid face in front of the plunger tip (4 layers at 0.2): the face sits 0.31 behind the wall face
PWR_CAP_RECESS = None             # face behind the wall face when released = t_tip - PWR_CAP_FACE_T (0.31); a number overrides
PWR_CAP_SOCKET = 2.45             # socket depth over the 2.65 tip (0.2 short of the stem's shoulder: the tip end carries the push)
PWR_CAP_SOCKET_FIT = 0.10         # per side on the 2.0 x 2.0 tip (the +0.1 / +0.2 variants: 0.20 / 0.30, the last one also takes a 2.4 tip end)
PWR_CAP_SOCKET_LEAD = 0.3         # 45 degree lead-in at the socket mouth (also takes the first layer's elephant foot: the mouth is on the bed)
PWR_KEY_W, PWR_KEY_UP, PWR_KEY_DOWN = 7.2, 2.2, 2.7      # key block behind the wall: width, height above / below the plunger axis (top 0.7 under the PCB)
PWR_KEY_FIT = 0.3                 # per side, block to cheek (at least the bore's play: the cap follows the board, not the case)
PWR_FLANGE_GAP = 0.10             # key block to the wall's inner face when released (< recess, so the face can never be proud)
PWR_BORE_D = 5.9                  # round bore through the wall (0.25 radial play round the 5.4 button; under 6.0 so a 6 mm ball does not go down it)
PWR_DISH = (8.0, 8.0)             # finger counterbore in the wall face: a straight round bore of this diameter (W x H, equal), centred on the button, PWR_CB_T deep, flat floor;
PWR_CB_T = 1.0                    # ... then the straight bore through the rest of the wall.  No funnel, no ceiling step: nothing overhangs the cap (owner 2026-12-28)
PWR_CHEEK_T = 1.2                 # the two cheeks beside the key block: thickness; they run from the wall to PWR_CHEEK_CLEAR past the block at full push + tolerance
PWR_CHEEK_CLEAR = 0.1
PWR_BODY_CLEAR = 0.1              # check: cap rear to the switch body front at full push + tolerance
PWR_BOSS_BACK = 3.5               # the SW700 floor pocket starts this far behind the wall face
PWR_BOSS_HALF = PWR_KEY_W / 2 + PWR_KEY_FIT + PWR_CHEEK_T     # outer faces of the cheeks, each side of the axis (5.1)
PWR_BOSS_TOP = -1.3               # cheek tops: 0.1 under the PCB
PWR_FINGER_R = 5.0                # check: a soft fingertip pad modelled as a ball of this radius (10 wide) reaches the button (the pad gives up to PWR_FINGER_GIVE)
PWR_FINGER_GIVE = 0.5             # soft pad compression allowed at full push
PWR_BALL_D, PWR_ROD_D = 6.0, 3.0  # anti-toggle probes: a 6 mm ball and a 3 mm rod pressed from outside

# Cell: YDL 403450 protected LiPo 3.7 V 650 mAh, 4.0 x 34 x 52 mm INCLUDING its protection board, 50 mm 26 AWG leads (red +, black -),
# JST PH 2.0 (PHR-2) plug fitted (seller's figures, nothing measured yet).  The protection board is the short end the leads leave from.
# J700 pin 1 (+, net VBAT_CELL) is its +X pin: looking into the mouth from the keyboard's front it is the RIGHT pin, so a lead that
# arrives straight from the front puts red on the right (pcb/kicad/steno.kicad_pcb pads: 1 at x 117.75, 2 at 115.75).  PH plugs are
# not polarity keyed: check red / black against the board with a meter before the first charge (docs/wireless.md 9.4).
# slim: the bay is for a 304050 (3.0 x 40 x 50, about 600-650 mAh, JST PH; no part picked yet: change these when one is).  A 303450 (34 wide) also
# goes in (tape holds it; push it against one side).  The 4.0 mm 403450 does NOT fit.
BATT_L, BATT_W, BATT_T = (52.0, 34.0, 4.0) if DONGLE8 else (50.0, 40.0, 3.0)
BATT_W_ALT = 34.0                  # the narrower cell the slim bay also takes
BATT_TAPE = 0.0 if DONGLE8 else 0.15       # double-sided tape under the cell (slim: it holds the cell; no lips over it)
CELL_POST_AIR = 0.8 if DONGLE8 else 0.5    # check: air between the SWOLLEN cell and the switch post ends
BATT_LIPS = DONGLE8
# length (lead axis, key-area +Y = towards the front), width, thickness
BATT_SWELL = 0.10                 # typical thickness growth over life (LiPo, 10 %): the bay, lips and clearances are for the swollen cell
BATT_AT = (108.5, 78.3) if DONGLE8 else (111.0, 79.0)           # centre, key-area mm: right of J700, between H9 / H20 and the H8 / H14 column; the lead end (+Y) is at y 104.3
BATT_FIT_X, BATT_FIT_Y = 0.4, 0.3  # play per side across the width / along the length
BATT_RIB_T, BATT_RIB_H = 0.8, 2.5
BATT_LIP = 1.6                    # overhang of the two retaining lips over the west long edge (0.5 chamfer under, the rest flat)
BATT_LIP_T = 0.7                  # lip thickness (top stays under the switch post ends)
BATT_LIP_GAP = 0.3                # air between the SWOLLEN cell top and the lips
BATT_EXIT_W = 8.0                 # lead exit in the front (+Y) end rib: the leads leave the protection board about in the middle, +-3 allowed
BATT_LEAD_L = 50.0                # lead length, cell end to the plug's back (seller's figure, 50 mm 26 AWG)
BATT_LEAD_OFF = 0.0               # lead position on the cell end, across the width from the centre (UNVERIFIED, +-3 absorbed by the exit gap)
BATT_WIRE_D = 2.8                 # two 26 AWG leads side by side (1.4 each, UNVERIFIED)
BATT_BEND_MIN = 5.0               # rule: the inner lead's bend radius is at least this many lead diameters
BATT_BEND_R = 7.8                 # centre line radius of the pair: inner lead 7.1 = 5.07 x 1.4
BATT_PLUG_OUT = 1.5               # the plug's back (where the leads leave it) sits this far in front of J700's mouth (UNVERIFIED)
# Positions decided on the PCB side but not in the committed board yet (key-area mm).  The case is built for these;
# check.py WARNs while the board differs.  J700's mouth faces the keyboard front, 6 mm free in front of it for the plug.
PCB_PENDING = {}                  # e.g. {"J700": (74.75, 99.25)}
DROPPED_REFS = ()                 # refs still on the committed board that the case ignores
BATT_CONN_BODY = (9.9, 7.6, 5.6)  # J700 JST S2B-PH-SM4-TB envelope: X, Y, height below the PCB
RADIO_BODY = (13.0, 18.0, 3.0)    # U800 Ebyte E73-2G4M08S1C, antenna at the front end
RADIO_ANT_L = 3.1                 # antenna strip of the module
RADIO_ANT_CLEAR = 10.0            # check: no metal this close to the antenna

# Receiver pocket in the BACK wall (USB-C side, +Y; the owner's call, 2026-12-17: the right wall had the dongle sticking out sideways): our dongle (board v3, cad/receiver/shell.py), plug first, tail flush.  The shell's own numbers come
# from cad/receiver/shell.json, which shell.py writes after measuring the board's STEP (rerun it after any placement change, then `make cad`);
# the defaults here are the v3 placement (2026-12-16: 13.6 x 5.0 x 37.5, BC840M, HRO TYPE-C-31-G-03).
_RX = dict(W=13.6, T=5.0, L=37.5, NOSE=6.8, TAIL_S=26.25, Z0=-1.1, PLUG_W=8.25, PLUG_H=2.40, PLUG_Z=2.14, DIMPLE_FROM_TAIL=1.0, DIMPLE_Z=2.5)
try:
    with open(os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "receiver", "shell.json")) as _f:
        _RX.update(json.load(_f))
except (OSError, ValueError):
    pass
RX_W, RX_T, RX_L = _RX["W"], _RX["T"], _RX["L"]   # dongle shell: walls 0.9 to 1.0 mm (was 16.9 x 6.0 x 45.15 for the E73 board v2)
RX_NOSE = _RX["NOSE"]             # bare plug in front of the shell
RX_PLUG = (_RX["PLUG_W"], _RX["PLUG_H"])          # USB-C plug shell W x H (the plug's STEP: 8.25 x 2.40 = the USB-C spec shell)
RX_PLUG_Z = _RX["PLUG_Z"]         # plug axis above the shell bottom
RX_SHELL_TAIL, RX_SHELL_Z0 = _RX["TAIL_S"], _RX["Z0"]    # the shell STEP's frame: tail at s, bottom at z (to seat the real halves in the pocket)
RX_DIMPLE_FROM_TAIL, RX_DIMPLE_Z, RX_DIMPLE_DEPTH, RX_DIMPLE_R = _RX["DIMPLE_FROM_TAIL"], _RX["DIMPLE_Z"], 0.45, 1.0
RX_NOTCH_AT, RX_NOTCH_D, RX_NOTCH_OPEN, RX_NOTCH_FLOOR = _RX.get("NOTCH_AT", 2.2), _RX.get("NOTCH_D", 0.55), _RX.get("NOTCH_OPEN", 2.4), _RX.get("NOTCH_FLOOR", 1.3)  # snap notch on both side walls, mm behind the nose face
RX_CLEAR_SIDE, RX_CLEAR_UP, RX_CLEAR_END = 0.15, 0.15, 0.15     # slot over the shell: per side, above, at the plug end (print tolerance is the open question)
RX_SLOT_W, RX_SLOT_H, RX_SLOT_DEPTH = round(RX_W + 2 * RX_CLEAR_SIDE, 3), round(RX_T + RX_CLEAR_UP, 3), round(RX_L + RX_CLEAR_END, 3)
RX_SLOT_X = 45.0                  # centre of the slot along the back wall, CAD X (= board x, origin at the PCB's front-left corner).  Chosen with cad/src/rx_search.py:
#                                   the middle of the widest free stretch between standoffs H5 and H1; check.py 'receiver pocket position' re-runs the search
RX_SLOT_RECESS = 0.8              # slot floor below the case floor top (1.2 of the 1.6 floor left; the slot top, floor + RX_SLOT_H, stays under the switch posts, Z -3.7)
RX_ROOF_MIN = 1.0                # roof over the slot (owner 2026-12-18: the dongle must not lift or rattle): at least this thick (JLC3DP wall for a small area) ...
RX_ROOF_MAX = 1.2                # ... and at most this thick
RX_ROOF_POST_AIR = 0.1           # roof top stays this far under the switch post ends (plate top - SW_POST_BELOW_SHOULDER, spec +-0.05)
RX_SLOT_WALL = 1.2                # side walls and end stop
RX_SCOOP_W, RX_SCOOP_H, RX_SCOOP_D = 13.6, 3.0, 1.6     # finger dish over the mouth: ellipse 13.6 wide (inside the slot's 13.8, clear of the latch arm) x 3.0 up from 0.3 under the mouth top, 1.6 deep
RX_LATCH_L, RX_LATCH_T = 12.0, 1.2                      # cantilever arm (prints from the bed, flexes in plane)
RX_LATCH_BUMP, RX_LATCH_BUMP_H = 0.4, 0.8
RX_LATCH_SLIT = 0.8   # DFM: 0.8 = the narrowest engraved slot JLC3DP lists (0.6 could fuse shut)
RX_RIB, RX_RIB_AT = 0.30, (6.0, 22.0)                  # crush ribs on the other wall, distance from the outer face
# --- dongle latch (owner 2026-12-17): "pushpush" = heart-cam push-push eject (the default, the committed outputs), "arm" = the older click arm.
# Select the older arm with the environment variable RX_LATCH=arm make cad.
RX_LATCH = os.environ.get("RX_LATCH", "pushpush")
assert RX_LATCH in ("arm", "pushpush"), RX_LATCH
PP_PROUD, PP_PUSH = 5.0, 1.5      # dongle tail out of the wall face when ejected (grip length), and the extra push that releases it
PP_CARRIER_L, PP_CARRIER_W, PP_CARRIER_H = 11.0, 13.4, 4.9    # printed carrier: prongs push the shell nose, the plug passes through the window
PP_WINDOW = (8.65, 3.4, 8.8)      # plug window in the carrier: W x H x deep (plug 8.25 x 2.40, tip 6.8 in front of the nose, +1.5 push, 0.5 gap)
PP_C_LATCH = 3.5                  # latch notch of the groove, mm behind the carrier front
PP_GROOVE = dict(w=0.69, depth=1.2, shallow=0.8, deep=1.2, top=0.4, plateau=0.9, zA=1.6, zL=0.0)           # heart cam groove on the carrier's +y side face: width, depth, A/B height, notch height
PP_PIN_D, PP_PIN_LEVER = 0.5, 20.0    # steel follower wire (music wire / paperclip piece), free lever length along the wall
PP_SPRING = dict(od=3.56, wire=0.36, free=16.0, na=12, g=79300.0)    # generic music-wire spring, family: Lee Spring LC 014 (0.140 in OD x 0.014 in wire); part number NOT verified
PP_PRELOAD = 3.0                  # spring compression when ejected
PP_WALL_EXTRA = 0.6               # the +y slot wall is 0.6 thicker over the pin channel
# Snap arm (v2, 2026-12-28): the carrier is a PERMANENT part of the case pocket; the dongle shell only has a vertical notch (RX_NOTCH_*) on BOTH side walls
# near the nose, so it stays smooth, flush and reversible.  ONE arm on the carrier's -y side (the asymmetry), root at the carrier's rear, free over its length,
# a trapezoid bump at its tip snaps into the notch of the -y side wall (the +y side notch only serves reversibility and the cam side).
PP_ARM_T, PP_ARM_SLIT, PP_ARM_H = 1.6, 0.5, 4.2      # arm thickness, slit between carrier body and arm (the arm bends into it), arm height (z)
PP_ARM_TIP = 3.8                  # arm tip beyond the carrier front face (bump centre at RX_NOTCH_AT, tip = bump + 1.2 + 0.4)
PP_BUMP = dict(base=2.4, tip=0.6, h=0.8, z=4.0)       # bump on the arm: base width, tip width, height above the arm face, height (z)
PP_GUIDE_R, PP_GUIDE_L, PP_SEAT_L = 1.3, 4.0, 2.0      # spring guide: pin on the carrier (r 1.3 in the spring's 1.42 inner radius, 4.0 long) and seat boss on the end wall (2.0): the spring is guided at both ends
PP_ARM_BEND = 0.6                 # sideways deflection while the bump rides over the shell wall (0.5 wall + 0.1)
PP_ARM_PLAY = 0.15                # arm (bent) to pocket wall
PP_WIDE_NEG = round(PP_CARRIER_W / 2 + PP_ARM_SLIT + PP_ARM_T + PP_ARM_BEND + PP_ARM_PLAY, 3)    # half width of the pocket over the arm's zone, -y side: 9.6
PP_U_WALL = PP_SPRING["free"] - PP_PRELOAD + (PP_CARRIER_L - PP_PROUD)     # shell nose face to the spring seat on the end wall: 19.0
PP_SLOT_X = 208.8                 # centre of the pushpush pocket: middle of the free stretch 196.8 .. 222.8 between standoffs H6 and H4 (26 wide; the other stretch is 51.3 .. 68.3, middle 59.8)
if RX_LATCH == "pushpush":
    RX_SLOT_DEPTH = round(RX_L - RX_NOSE + PP_U_WALL, 3)
    RX_SLOT_X = PP_SLOT_X
# --- default case: the dongle pocket between two key columns + the hook latch (latch.py, owner 2026-12-28) ---
# The dongle lies under the PCB BETWEEN two post columns (19.29 pitch, posts 5.0: 14.29 free), on a floor recessed LB_RECESS, no roof: the
# ceiling is the locating pegs and the underside parts (1.8 below the PCB).  Its own shell: cad/receiver/shell.py (13.3 x 4.6).
LB_SLOT_X = 59.875                # CAD x: middle of the column gap between the keys at x 50.22 and 69.52 (no standoff, tall part or post in it)
LB_RECESS = 0.8                   # slot floor below the floor top: 1.2 left
LB_WALL = 1.2                     # side and end walls
LB_UNDER_POSTS = 0.3              # arm, walls and rails end this far under the switch post ends
LB_ARM_T, LB_ARM_ROOT, LB_ARM_TIP = 1.4, -23.0, -1.0      # arm thickness, root and free end (x from the wall face)
LB_SLIT, LB_ROOM = 0.7, 1.1       # slit between slot floor and arm; room outboard of the arm
LB_HOOK = 0.7                     # hook beyond the slot side face (0.55 into the dongle's ledge)
LB_PLAY = 0.1
LB_RELEASE = 0.9                  # outward travel of the hook when released
LB_FLAG_X = -10.0                 # the flag's 45 degree face starts here at the arm's outer face
LB_BUTTON_GAP, LB_BUTTON_W = 2.0, 3.0      # button inner face from the arm's outer face; button width
LB_BUTTON_RECESS = 0.1            # button face behind the wall face
LB_NOSE_GAP = 0.15                # button nose to flag at rest
LB_RAIL = (-4.8, -3.2)            # guide rails behind the wall (x range)
LB_EJECT = 5.0                    # the dongle comes this far out
LB_PRONG, LB_BLOCK, LB_PRONG_IN, LB_PUSHER_H, LB_EAR = 8.1, 4.0, 4.6, 4.0, 0.85   # pusher: prong length, block, prong inner |y| (plug is 4.13), height, ears
LB_SPRING_LATCHED = 10.0          # spring length with the dongle latched (+LB_EJECT ejected)
LB_SPRING_FREE, LB_SPRING_RATE, LB_SPRING_OD = 18.0, 0.2, 4.5      # a ballpoint-pen class compression spring: ASSUMED free length and rate, not a part
LB_SPRING_Z, LB_BOSS = 2.4, 2.4   # spring axis above the slot floor; square guide boss at both ends
if not DONGLE8:
    with open(os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "receiver", "slim", "shell.json")) as _f:
        _S = json.load(_f)
    RX_W, RX_T, RX_L, RX_NOSE = _S["W"], _S["T"], _S["L"], _S["NOSE"]
    RX_PLUG, RX_PLUG_Z, RX_SHELL_TAIL, RX_SHELL_Z0 = (_S["PLUG_W"], _S["PLUG_H"]), _S["PLUG_Z"], _S["TAIL_S"], _S["Z0"]
    RX_LATCH_S0, RX_LATCH_S1, RX_LATCH_D, RX_LATCH_H, RX_LATCH_RAKE = [_S[k] for k in ("LATCH_S0", "LATCH_S1", "LATCH_D", "LATCH_H", "LATCH_RAKE")]
    RX_SLOT_W, RX_SLOT_H = round(RX_W + 2 * RX_CLEAR_SIDE, 3), round(RX_T + RX_CLEAR_UP, 3)
    RX_SLOT_X, RX_SLOT_RECESS = LB_SLOT_X, LB_RECESS
    RX_SLOT_DEPTH = round(RX_L - RX_NOSE + LB_PRONG + LB_BLOCK + LB_SPRING_LATCHED, 3)
    RECEIVER_DIR = "receiver/slim"
    RX_LATCH = "hook"
else:
    RECEIVER_DIR = "receiver"
# =====================================================================================

SRC = os.path.dirname(os.path.abspath(__file__))
HERE = os.path.dirname(SRC)                      # cad/ (params.json, step/, stl/, renders/, out/)
ROOT = os.path.dirname(HERE)
OUTPUT = os.path.join(HERE, "out", "dongle8") if DONGLE8 else HERE      # step/, stl/, renders/, params.json of this variant
OUT = os.path.join(OUTPUT, "work") if DONGLE8 else os.path.join(HERE, "out")    # intermediates and check-report.txt

# EVERYTHING WE DESIGN is black (owner 2026-12-17): case and halves, button cap, dongle shell, spacers, standoffs, feet, cell-bay ribs / lips / clips (part of the case).
# Bought parts keep their natural colours (green PCB, switches, cell, connectors).  The colours of the parts as ordered: green main PCB (JLC green mask), black plate (black mask), black case (stealth black build, decided 2026-11-29:
# the owner wants an all-black look) and black caps, Gateron Jade switches (clear upper housing, mint-teal base, white
# stem; the teal is sampled from the maker's photo), black standoffs, screws and spacers (stealth hardware), a white glue guide line on the plate underside
COLORS = {"pcb": (0.05, 0.38, 0.19), "plate": (0.035, 0.035, 0.04), "case": (0.07, 0.07, 0.075),
          "switch": (0.60, 0.86, 0.78), "switch_top": (0.80, 0.94, 0.90, 0.45), "stem": (0.93, 0.94, 0.96),
          "cap": (0.06, 0.06, 0.065),
          "standoff": (0.05, 0.05, 0.055), "washer": (0.06, 0.06, 0.065), "screw": (0.05, 0.05, 0.055), "part": (0.20, 0.19, 0.18),
          "usb": (0.78, 0.78, 0.80), "foot": (0.06, 0.06, 0.06), "spacer": (0.06, 0.06, 0.065),
          "tape": (0.04, 0.04, 0.045), "guide": (0.95, 0.95, 0.95), "usb_tail": (0.80, 0.80, 0.78),
          "cell": (0.55, 0.60, 0.70), "receiver": (0.05, 0.05, 0.055)}

if RX_LATCH in ("pushpush", "hook"):
    COLORS["metal"] = (0.78, 0.79, 0.82)            # spring and follower wire: natural steel (only in the variant, so params.json of the default does not change)


def part_color(fp):
    """colour of an underside component from its footprint name"""
    f = fp.upper()
    if f.startswith("C_"):
        return (0.62, 0.47, 0.28)                       # MLCC: tan
    if f.startswith(("R_", "D_", "SOT", "SOIC", "TSSOP", "LQFP")):
        return (0.08, 0.08, 0.09)                       # resistors, diodes, ICs: black
    if f.startswith("CRYSTAL"):
        return (0.75, 0.75, 0.78)                       # metal can
    if f.startswith("FUSE"):
        return (0.80, 0.72, 0.50)                       # PTC: beige
    if f.startswith("L_"):
        return (0.30, 0.30, 0.32)                       # ferrite
    return (0.85, 0.70, 0.30)                           # test points, pad pairs: gold


def part_height(fp):
    h = PART_HEIGHT.get(fp)
    if h is None and fp.startswith("USB_C_Receptacle"):
        h = PART_HEIGHT["USB_C_Receptacle"]
    return h


def std_len(L, down=True):
    c = [s for s in M2_STANDARD_L if (s <= L + 1e-9 if down else s >= L - 1e-9)]
    return (max(c) if down else min(c)) if c else None


sys.path.insert(0, SRC)
import wireless as W                  # noqa: E402
import wireless as W_                 # noqa: E402  (build_case has a local W = USB cutout width)


class Model:
    """Builds every part.  `parts` is a list of dicts:
    name, group, shape (base solid), locs (list of Location or None = placed), color."""

    def __init__(self, data_path=os.path.join(OUT, "board.json"), kicad_steps=None):
        self.data = json.load(open(data_path))
        self.kicad_steps = kicad_steps or {"pcb": os.path.join(OUT, "kicad-pcb.step"),
                                           "plate": os.path.join(OUT, "kicad-plate.step"),
                                           "full": os.path.join(OUT, "kicad-full.step")}
        b = self.data["board"]
        xs = [p[0] for p in b["outline"]]
        ys = [p[1] for p in b["outline"]]
        self.kx0, self.ky1 = min(xs), max(ys)
        self.BW, self.BH = max(xs) - min(xs), max(ys) - min(ys)
        assert abs(b["thickness"] - PCB_T) < 1e-6 and abs(self.data["plate"]["thickness"] - PLATE_T) < 1e-6
        self.notes = []
        self.parts = []
        self._levels()

    # ---------- coordinates ----------
    def xy(self, x, y):
        return (x - self.kx0, self.ky1 - y)

    def _levels(self):
        SH = STANDOFF_HEIGHT
        L = {}
        L["pcb_bot"], L["pcb_top"] = -PCB_T, 0.0
        L["plate_bot"], L["plate_top"] = SH, SH + PLATE_T
        L["sw_foot"] = L["plate_top"] - SW_BELOW_PLATE_TOP          # bottom of the lower case: SW_SEAT_LIFT above the PCB top
        L["post_end"] = L["pcb_top"] - (SW_POST_BELOW_SHOULDER - SW_BELOW_PLATE_TOP)     # switch post end with the switch SEATED as drawn (-3.70): the lowest
                                                                    # it can be; everything under the board is designed against this, not against the lifted model
        L["sw_top"] = L["plate_top"] + SW_ABOVE_PLATE
        L["cap_bot"] = L["sw_top"] + SW_CAP_SEAT
        L["cap_top"] = L["cap_bot"] + CAP_H
        self.tallest = self._tallest_bottom()
        self.tallest_open = self._tallest_bottom(skip_usb=True) if USB_FLOOR_POCKET else self.tallest   # what the standoff must clear
        self.floor_gap = STANDOFF_LOW_H                      # PCB bottom -> floor top = the lower standoff
        L["floor_top"] = L["pcb_bot"] - STANDOFF_LOW_H
        L["floor_bot"] = L["floor_top"] - CASE_FLOOR_T
        L["wall_top"] = L["plate_bot"] - (TAPE_T if TAPE_T > 0 else PLATE_WALL_GAP)
        L["foot_bot"] = L["floor_bot"] + FOOT_RECESS - FOOT_H
        # floor pocket under the USB-C receptacle: its floor is BOTTOM_CLEARANCE_MIN below the receptacle body
        self.j1_h = getattr(self, "_j1_h", self.tallest[1])
        self.pocket_z = None
        if USB_FLOOR_POCKET and L["pcb_bot"] - self.j1_h - BOTTOM_CLEARANCE_MIN < L["floor_top"] - 1e-9:
            self.pocket_z = L["pcb_bot"] - self.j1_h - BOTTOM_CLEARANCE_MIN
        self.L = L
        assert TOP_SCREW_MODE in ("button", "countersunk", "below"), TOP_SCREW_MODE
        assert BOTTOM_SCREW_MODE in ("button", "counterbore", "countersunk"), BOTTOM_SCREW_MODE
        # head bearing depth (tip depth = L + this) and how far the head crown stands proud of the face (< 0: recessed)
        self.bot_head_depth = {"button": 0.0, "counterbore": SCREW_HEAD_K, "countersunk": CSK_RECESS}[BOTTOM_SCREW_MODE]
        self.bot_head_proud = {"button": SCREW_HEAD_K, "counterbore": 0.0, "countersunk": -CSK_RECESS}[BOTTOM_SCREW_MODE]
        self.top_head_depth = {"button": 0.0, "countersunk": CSK_RECESS, "below": 0.0}[TOP_SCREW_MODE]
        self.top_head_proud = {"button": SCREW_HEAD_K, "countersunk": -CSK_RECESS, "below": None}[TOP_SCREW_MODE]
        self.top_stack = L["plate_bot"] - L["pcb_bot"] + PLATE_T                    # plate + spacer + PCB above the standoff
        # screws: the bottom one is as short as possible (ENGAGE_MIN past the floor), the top one as long as the shared
        # lower standoff allows.  "below": one long bottom screw into the tapped upper spacer, no top screw
        if TOP_SCREW_MODE == "below":
            plate_top_depth = CASE_FLOOR_T + STANDOFF_LOW_H + PCB_T + STANDOFF_HEIGHT + PLATE_T      # from the floor underside
            self.bot_screw_l = BOTTOM_SCREW_L if BOTTOM_SCREW_L is not None else \
                std_len(plate_top_depth - 0.2 - self.bot_head_depth)                              # tip stops 0.2 under the plate top face
            self.top_screw_l = None
            self.bot_engage = min(self.bot_screw_l + self.bot_head_depth, plate_top_depth - PLATE_T) - \
                (CASE_FLOOR_T + STANDOFF_LOW_H + PCB_T)                                           # thread in the spacer
            self.top_engage = None
        else:
            self.bot_screw_l = BOTTOM_SCREW_L if BOTTOM_SCREW_L is not None else \
                std_len(CASE_FLOOR_T + ENGAGE_MIN - self.bot_head_depth, down=False)
            self.bot_engage = self.bot_screw_l + self.bot_head_depth - CASE_FLOOR_T
            self.top_screw_l = TOP_SCREW_L if TOP_SCREW_L is not None else \
                std_len(self.top_stack + (STANDOFF_LOW_H - self.bot_engage - SCREW_TIP_GAP) - self.top_head_depth)
            self.top_engage = self.top_screw_l + self.top_head_depth - self.top_stack

    def floor_pocket(self, name):
        """depth of the floor pocket under the rev C part `name` (a key of bottom_heights); 0 = flat floor"""
        return {"SW700 power switch": SW_POCKET, "J700 cell connector": CONN_POCKET}.get(name, 0.0)

    def least_air(self):
        """(air, name, height): the underside part with the least room between it and the floor (pocket floors counted)"""
        return min((STANDOFF_LOW_H + self.floor_pocket(n) - h, n, h) for n, h in self.bottom_heights.items()
                   if self.pocket_z is None or n != self.tallest[0].split()[-1])

    def _tallest_bottom(self, skip_usb=False):
        # AS DRAWN (switch seated on the PCB), whatever SW_SEAT_LIFT says (0 now; with a lift the posts and pegs end higher,
        # but every clearance under the board has to hold for seated switches)
        peg_h = SW_PEG_LEN - PCB_T
        post_h = SW_POST_BELOW_SHOULDER - (SW_BELOW_PLATE_TOP + PCB_T)
        best = ("switch post", post_h)
        self.unknown_heights = set()
        heights = {"switch post": post_h, "switch pegs": peg_h}
        for n, h in (("SW700 power switch", PWR_SW_BODY[2]), ("J700 cell connector", BATT_CONN_BODY[2]), ("U800 radio", RADIO_BODY[2])):
            heights[n] = h                                  # rev C stand-ins (wireless.py)
            if h > best[1]:
                best = (n, h)
        if not skip_usb:
            self.bottom_heights = heights
        for p in self.data["board"]["parts"]:
            if p["side"] != "B" or p["dnp"] or p["ref"] in W.REV_C_REFS + DROPPED_REFS:
                continue
            h = part_height(p["fp"])
            if h is None:
                self.unknown_heights.add(p["fp"])
                h = 2.0
            if p["ref"] == "J1":
                if skip_usb:
                    continue
                self._j1_h = h
            heights[p["fp"]] = h
            if h > best[1]:
                best = (p["ref"] + " " + p["fp"], h)
        return best

    def add(self, name, group, shape, color, locs=None, **kw):
        self.parts.append(dict(name=name, group=group, shape=shape, locs=locs, color=COLORS[color], **kw))

    # ---------- real 3D models of the underside parts ----------
    def real_models(self):
        """KiCad's own export of the whole board (kicad-full.step) with the library's 3D models: the underside parts as
        [label, centre (x, y) in CAD coords, solid in CAD coords].  The box stand-ins stay what the checks use; these replace
        them in the assembly STEP.  Empty when the file is missing (a build without the 3D library)."""
        path = self.kicad_steps.get("full")
        if not path or not os.path.exists(path):
            return []
        out = []
        kids = list(import_step(path).children)
        for ch in kids:
            ch.parent = None            # detach: Shape.moved() deep-copies the parent too, i.e. the whole board per part (7 GB)
        for ch in kids:
            bb = ch.bounding_box()
            if bb.max.Z > 1.0 or ch.label.endswith("_PCB"):          # the board itself and everything on the top side
                continue
            out.append([ch.label, (bb.center().X - self.kx0, bb.center().Y + self.ky1), ch])       # moved into the CAD frame only when matched (memory)
        return out

    def to_cad(self, shape):
        """a model in KiCad's STEP frame -> the CAD frame (the board's bottom face: KiCad z 0 -> pcb_bot)"""
        return shape.moved(Location((-self.kx0, self.ky1, self.L["pcb_bot"] + REAL_SEAT)))

    @staticmethod
    def real_fits(real, box, h, zmax=0.3):
        """a real part model belongs to its stand-in when it lies inside the stand-in's plan outline (0.8 mm slack for pads and leads) and
        hangs below the PCB face by about the stand-in's height (it starts at the face, +-0.3)"""
        a, b = real.bounding_box(), box.bounding_box()
        return (a.min.X >= b.min.X - 0.8 and a.max.X <= b.max.X + 0.8 and a.min.Y >= b.min.Y - 0.8 and a.max.Y <= b.max.Y + 0.8
                and a.max.Z <= zmax and a.min.Z >= -h - 0.6)

    def real_for(self, pool, X, Y, label=None):
        """the model of the part at CAD (X, Y): the nearest unused one (or the one called `label`); None if there is none close"""
        best = None
        for r in pool:
            if label is not None and not r[0].startswith(label):
                continue
            d = math.hypot(r[1][0] - X, r[1][1] - Y)
            if best is None or d < best[0]:
                best = (d, r)
        if best is None or (label is None and best[0] > REAL_MATCH_MM):
            return None
        pool.remove(best[1])
        return best[1]

    # ---------- boards ----------
    def board_solid(self, key, z0, thick):
        """KiCad's own STEP body (exact outline, arcs and holes), re-extruded to the full thickness
        (kicad-cli exports only the dielectric: 1.13 / 1.10 mm)."""
        s = import_step(self.kicad_steps[key])
        sol = s.solids()[0]
        bot = sol.faces().sort_by(Axis.Z)[0]
        assert abs(bot.normal_at().Z) > 0.999
        f = bot.moved(Location((-self.kx0, self.ky1, -bot.center().Z)))
        return extrude(f, amount=thick, dir=(0, 0, 1)).moved(Location((0, 0, z0)))

    def outline_face(self, pts):
        return Face(_poly_wire([self.xy(*p) for p in pts]))

    # ---------- parts ----------
    def switch_shape(self, peg_local):
        L = self.L
        top = Box(SW_TOP_W, SW_TOP_W, SW_ABOVE_PLATE, align=(Align.CENTER, Align.CENTER, Align.MIN))
        top = fillet(top.edges().filter_by(Axis.Z), SW_TOP_R).moved(Location((0, 0, L["plate_top"])))
        bot = Box(SW_BOTTOM_W, SW_BOTTOM_W, SW_BELOW_PLATE_TOP, align=(Align.CENTER, Align.CENTER, Align.MIN))
        bot = fillet(bot.edges().filter_by(Axis.Z), SW_BOTTOM_R).moved(Location((0, 0, L["sw_foot"])))
        stem_h = SW_CAP_SEAT + SW_STEM_INSERT
        stem = (Box(SW_STEM_ARM_L, SW_STEM_ARM_W, stem_h, align=(Align.CENTER, Align.CENTER, Align.MIN)) +
                Box(SW_STEM_ARM_W2, SW_STEM_ARM_L, stem_h, align=(Align.CENTER, Align.CENTER, Align.MIN)))
        stem = stem.moved(Location((0, 0, L["sw_top"])))
        self.stem = stem
        well = Box(SW_STEM_WELL, SW_STEM_WELL, SW_TRAVEL + 0.2, align=(Align.CENTER, Align.CENTER, Align.MAX)).moved(
            Location((0, 0, L["sw_top"])))
        s = top + bot - well
        base = bot - well                                  # the lower (teal) housing with the pegs and the post
        for (px, py) in peg_local:
            peg = Cylinder(SW_PEG_D / 2, SW_PEG_LEN, align=(Align.CENTER, Align.CENTER, Align.MAX)).moved(
                Location((px, py, L["sw_foot"])))
            s += peg
            base += peg
        post_len = SW_POST_BELOW_SHOULDER - SW_BELOW_PLATE_TOP          # below the case bottom (3.70)
        post = Cylinder(SW_POST_D / 2, post_len, align=(Align.CENTER, Align.CENTER, Align.MAX)).moved(Location((0, 0, L["sw_foot"])))
        s += post
        base += post
        self.switch_split = (top - well, base)             # the clear upper housing and the teal base: only the STEP assembly (colours) uses them
        return s

    def cap_shape(self):
        L = self.L
        body = Box(CAP_W, CAP_W, CAP_H, align=(Align.CENTER, Align.CENTER, Align.MIN))
        body = fillet(body.edges().filter_by(Axis.Z), CAP_CORNER_R)
        body = fillet(body.edges().group_by(Axis.Z)[-1], CAP_TOP_EDGE_R)
        ih = CAP_H - CAP_TOP_T
        inner = Box(CAP_W - 2 * CAP_WALL, CAP_W - 2 * CAP_WALL, ih, align=(Align.CENTER, Align.CENTER, Align.MIN))
        inner = fillet(inner.edges().filter_by(Axis.Z), max(CAP_CORNER_R - CAP_WALL, 0.3))
        body -= inner
        body += Cylinder(CAP_STEM_OD / 2, ih, align=(Align.CENTER, Align.CENTER, Align.MIN))
        body -= Box(CAP_CROSS_L, CAP_CROSS_W, ih, align=(Align.CENTER, Align.CENTER, Align.MIN))
        body -= Box(CAP_CROSS_W, CAP_CROSS_L, ih, align=(Align.CENTER, Align.CENTER, Align.MIN))
        return body.moved(Location((0, 0, L["cap_bot"])))

    def screw_shape(self, length, head_up, kind="button"):
        """M2 screw; head_up=True: head on top, shank pointing down from z=0 (the bearing face for a button head, the head crown
        for a countersunk one); head_up=False: the same turned over.  kind: "button" ISO 7380 low button head, "csk" flat 90 deg head"""
        if kind == "csk":
            hk = (CSK_HEAD_D - SCREW_D) / 2                                  # 90 deg cone: 0.9 deep
            head = Cone(SCREW_D / 2, CSK_HEAD_D / 2, hk, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(Location((0, 0, -hk)))
            head -= extrude(RegularPolygon(1.5 / math.sqrt(3), 6), amount=0.7).moved(Location((0, 0, -0.7)))
            shank = Cylinder(SCREW_D / 2, length, align=(Align.CENTER, Align.CENTER, Align.MAX))
            s = head + shank
        else:
            head = Cylinder(SCREW_HEAD_D / 2, SCREW_HEAD_K, align=(Align.CENTER, Align.CENTER, Align.MIN))
            head = fillet(head.edges().group_by(Axis.Z)[-1], SCREW_HEAD_K * 0.6)
            head -= extrude(RegularPolygon(1.3 / math.sqrt(3), 6), amount=0.7).moved(Location((0, 0, SCREW_HEAD_K - 0.7)))
            shank = Cylinder(SCREW_D / 2, length, align=(Align.CENTER, Align.CENTER, Align.MAX))
            s = head + shank
        if not head_up:
            s = s.rotate(Axis.X, 180)
        return s

    def round_shape(self, od, height, bore):
        """plain round spacer / washer: OD od, bore, height (no rotation: round)"""
        return Cylinder(od / 2, height, align=(Align.CENTER, Align.CENTER, Align.MIN)) - \
            Cylinder(bore / 2, height, align=(Align.CENTER, Align.CENTER, Align.MIN))

    def standoff_shape(self, rot, height, bore):
        h = extrude(RegularPolygon(STANDOFF_AF / math.sqrt(3), 6), amount=height)
        h -= Cylinder(bore / 2, height, align=(Align.CENTER, Align.CENTER, Align.MIN))
        return h.rotate(Axis.Z, rot)

    # ---------- build ----------
    def build(self):
        d, L = self.data, self.L
        b = d["board"]
        # boards
        self.pcb = self.board_solid("pcb", L["pcb_bot"], PCB_T)
        self.plate = self.board_solid("plate", L["plate_bot"], PLATE_T)
        self.plate_holes = [dict(ref=h["ref"], X=self.xy(h["x"], h["y"])[0], Y=self.xy(h["x"], h["y"])[1], drill=h["drill"])
                            for h in d["plate"]["standoffs"]]
        self.csk_plate = None
        if TOP_SCREW_MODE == "countersunk":                    # 90 deg countersink from the plate top, cone dia CSK_SINK_D at the face
            for h in self.plate_holes:
                dep = (CSK_SINK_D - h["drill"]) / 2
                cone = Cone(h["drill"] / 2, CSK_SINK_D / 2 + 0.2, dep + 0.2, align=(Align.CENTER, Align.CENTER, Align.MIN))
                self.plate -= cone.moved(Location((h["X"], h["Y"], L["plate_top"] - dep)))
            self.csk_plate = dict(depth=(CSK_SINK_D - self.plate_holes[0]["drill"]) / 2, d=CSK_SINK_D)
        self.add("pcb", "pcb", self.pcb, "pcb")
        self.add("plate", "plate", self.plate, "plate")
        self.board_face = self.outline_face(b["outline"])

        # switches and caps (positions and rotations from the PCB footprints)
        self.keys = []
        sw_locs = []
        peg_local = [(-SW_PEG_X, 0.0), (SW_PEG_X, 0.0)]       # [SPEC]; symmetric, so a switch turned 180 deg is the same solid
        lay = self.data["layout"]["keys"]
        r1 = next(s for s in b["switches"] if s["ref"] == "SW1")
        k1 = next(k for k in lay if k["id"] == "R1C1")
        lox, loy = r1["x"] - k1["x"], r1["y"] - k1["y"]          # key-area origin in KiCad mm (SW1 sits on R1C1)
        sensors = [p for p in b["parts"] if p["side"] == "B" and p["ref"].startswith("U") and p["fp"] == "SOT-23"]
        for s in b["switches"]:
            X, Y = self.xy(s["x"], s["y"])
            a = s["rot"]                              # KiCad CCW (screen) == CAD CCW seen from +Z
            kid = min(lay, key=lambda q: math.hypot(s["x"] - lox - q["x"], s["y"] - loy - q["y"]))["id"]
            # the key's Hall sensor (nearest SOT-23 on the bottom) tells which way round the switch is mounted:
            # key-local CAD offset (0, -4.30) = logo side to the front = as drawn; (0, +4.30) = turned 180 deg
            u = min(sensors, key=lambda p: math.hypot(p["x"] - s["x"], p["y"] - s["y"]))
            UX, UY = self.xy(u["x"], u["y"])
            ca, sa = math.cos(math.radians(a)), math.sin(math.radians(a))
            lx, ly = (UX - X) * ca + (UY - Y) * sa, -(UX - X) * sa + (UY - Y) * ca
            turn = 180.0 if ly > 0 else 0.0
            self.keys.append(dict(ref=s["ref"], id=kid, X=X, Y=Y, rot=a, turn=turn, sensor=u["ref"], sensor_local=(lx, ly)))
            sw_locs.append(Location((X, Y, 0), (0, 0, a + turn)))
        self.peg_local = peg_local
        sw_shape = self.switch_shape(peg_local)
        self.add("switch", "switch", sw_shape, "switch", sw_locs, refs=[k["ref"] for k in self.keys], split=self.switch_split,
                 split_names=("top (clear)", "base (teal)"), split_colors=(COLORS["switch_top"], COLORS["switch"]))
        self.add("stem", "stem", self.stem, "stem", sw_locs, refs=[k["ref"] for k in self.keys])
        self.add("cap", "cap", self.cap_shape(), "cap", sw_locs, refs=[k["ref"] for k in self.keys])

        # bottom-side parts (courtyard envelope x datasheet height), USB-C body from its fab outline
        protos = {}
        real_pool = self.real_models()
        self.real_used = 0
        self.real_rejected = []
        for p in b["parts"]:
            if p["side"] != "B" or p["dnp"] or p["ref"] in W.REV_C_REFS + DROPPED_REFS:
                continue
            h = part_height(p["fp"]) or 2.0
            if p["ref"] == "J1":
                x0, y0, x1, y1 = p["fab_bbox"]
                x0, y0, x1, y1 = x0 + 0.05, y0 + 0.05, x1 - 0.05, y1 - 0.05    # fab line width
                X0, Y1 = self.xy(x0, y0)
                X1, Y0 = self.xy(x1, y1)
                self.usb = dict(X=(X0 + X1) / 2, W=X1 - X0, Y_mouth=Y1, Y_in=Y0, H=h,
                                Zc=L["pcb_bot"] - h / 2)
                shape = Box(X1 - X0, Y1 - Y0, h, align=(Align.MIN, Align.MIN, Align.MAX)).moved(
                    Location((X0, Y0, L["pcb_bot"])))
                self.add("J1", "usb", shape, "usb", ref="J1", height=h)
                r = self.real_for(real_pool, 0, 0, label="USB_C_Receptacle")
                sw, shh, sr = USB_SHELL_FALLBACK
                self.usb_shell = dict(X=self.usb["X"], Z=self.usb["Zc"], W=sw, H=shh, R=sr, src="fallback")
                if r:
                    self.parts[-1]["real"] = self.to_cad(r[2])
                    self.real_used += 1
                    # the shell's cross-section 0.5 mm behind the mouth: outline, centre and outer corner radius
                    sec = self.parts[-1]["real"] & Box(40, 0.02, 40).moved(Location((self.usb["X"], self.usb["Y_mouth"] - 0.5, self.usb["Zc"])))
                    if sec.faces():
                        sb = sec.bounding_box()
                        arcs = [e.radius for e in sec.edges() if e.geom_type == GeomType.CIRCLE]
                        self.usb_shell = dict(X=sb.center().X, Z=sb.center().Z, W=sb.size.X, H=sb.size.Z,
                                              R=max(arcs) if arcs else sr, src="model")
                # THT leads that come out of the PCB top (into the 1.30 gap under the plate / switch cases)
                tht = [q for q in p["holes"] if not q.get("npth")]
                t_sig, t_sh = USB_TOP_TAILS.get(p["fp"], (USB_TOP_TAIL_UNKNOWN,) * 2 if tht else (0.0, 0.0))
                self.usb_tails = dict(fp=p["fp"], signal=t_sig, shell=t_sh, known=p["fp"] in USB_TOP_TAILS, n=0)
                tail = None
                for q in tht:
                    th = t_sh if q["num"] == "SH" else t_sig
                    if th <= 0:
                        continue
                    QX, QY = self.xy(q["x"], q["y"])
                    tw, tl = q["dx"] * 0.9, q["dy"] * 0.9          # lead a little smaller than the hole / slot
                    piece = (Cylinder(tw / 2, th, align=(Align.CENTER, Align.CENTER, Align.MIN)) if abs(q["dx"] - q["dy"]) < 1e-6
                             else Box(tw, tl, th, align=(Align.CENTER, Align.CENTER, Align.MIN))).moved(Location((QX, QY, L["pcb_top"])))
                    tail = piece if tail is None else tail + piece
                    self.usb_tails["n"] += 1
                if tail is not None:
                    self.add("J1 tails", "usb_tail", tail, "usb_tail", ref="J1")
                continue
            # one prototype per (footprint, rotation), placed by translation: keeps the STEP small
            X, Y = self.xy(p["x"], p["y"])
            key = "%s@%g" % (p["fp"], round(p["rot"], 3))
            r = self.real_for(real_pool, X, Y)
            if key not in protos:
                assert len(p["courtyard"]) <= 1, p["ref"]
                if p["courtyard"]:
                    shape = Face(_poly_wire([(q[0] - X, q[1] - Y) for q in self.part_outline(p)]))
                else:                                   # test pads without a courtyard: 1.2 mm square
                    shape = Face(_poly_wire([(-0.6, -0.6), (0.6, -0.6), (0.6, 0.6), (-0.6, 0.6)]))
                protos[key] = dict(name="part " + key, group="part", shape=extrude(shape, amount=h, dir=(0, 0, -1)),
                                   locs=[], refs=[], color=part_color(p["fp"]), height=h, fp=p["fp"])
                if r:
                    real = self.to_cad(r[2]).moved(Location((-X, -Y, -L["pcb_bot"])))      # in the prototype's own frame
                    if self.real_fits(real, protos[key]["shape"], h, REAL_MAX_Z.get(p["fp"], 0.3)):
                        protos[key]["real"] = real
                        protos[key]["real_label"] = r[0]
                    else:
                        self.real_rejected.append((p["ref"], r[0]))
                        r = None
                self.parts.append(protos[key])
            elif r and "real_label" not in protos[key]:
                r = None                                    # the first of this kind did not fit: all stay boxes
            elif r:
                assert protos[key].get("real_label") == r[0], (p["ref"], r[0], protos[key].get("real_label"))   # same footprint, same model
            if r:
                self.real_used += 1
            protos[key]["locs"].append(Location((X, Y, L["pcb_bot"])))
            protos[key]["refs"].append(p["ref"])

        self.real_pool = real_pool                      # what is left: the rev C parts (wireless.add_parts picks their models)

        # posts + screws at the M2 holes
        self.holes = [dict(ref=h["ref"], X=self.xy(h["x"], h["y"])[0], Y=self.xy(h["x"], h["y"])[1], drill=h["drill"],
                           pads=[(q["name"], [self.xy(*p) for p in q["pts"]]) for q in h.get("pads", [])])
                      for h in b["standoffs"]]
        lo_shapes, up_shapes, lo_locs, up_locs, ts_locs, bs_locs, wa_locs = {}, {}, {}, {}, {}, [], []
        spacer_bore = STANDOFF_BORE if TOP_SCREW_MODE == "below" else SPACER_BORE           # "below": the spacer is tapped
        for h in self.holes:
            h["rot_up"] = self._upper_rot(h)
            h["rot_lo"] = self._lower_rot(h)
            key = ("round", STANDOFF_ROUND[h["ref"]]) if h["ref"] in STANDOFF_ROUND else h["rot_lo"]
            lo_shapes.setdefault(key, self.round_shape(key[1], STANDOFF_LOW_H, STANDOFF_BORE) if isinstance(key, tuple)
                                 else self.standoff_shape(h["rot_lo"], STANDOFF_LOW_H, STANDOFF_BORE))
            up_shapes.setdefault(0, self.round_shape(SPACER_OD, SPACER_H, spacer_bore))
            lo_locs.setdefault(key, []).append((h["ref"], Location((h["X"], h["Y"], L["floor_top"]))))
            up_locs.setdefault(0, []).append((h["ref"], Location((h["X"], h["Y"], L["pcb_top"]))))
            if WASHER_T > 0:
                wa_locs.append(Location((h["X"], h["Y"], L["pcb_top"] + SPACER_H)))
            ts_locs[h["ref"]] = Location((h["X"], h["Y"], L["plate_top"] - self.top_head_depth))
            bs_locs.append(Location((h["X"], h["Y"], L["floor_bot"] + (CSK_RECESS if BOTTOM_SCREW_MODE == "countersunk" else
                                                                       SCREW_HEAD_K if BOTTOM_SCREW_MODE == "counterbore" else 0.0))))
        for rot, shp in lo_shapes.items():
            self.add("standoff_%s" % (rot if not isinstance(rot, tuple) else "round%g" % rot[1]), "standoff", shp, "standoff", [l for r, l in lo_locs[rot]],
                     refs=[r for r, l in lo_locs[rot]])
        for rot, shp in up_shapes.items():
            self.add("spacer_%d" % rot, "spacer", shp, "spacer", [l for r, l in up_locs[rot]],
                     refs=[r for r, l in up_locs[rot]])
        if WASHER_T > 0:
            self.add("washer", "washer", self.round_shape(WASHER_OD, WASHER_T, SPACER_BORE), "washer", wa_locs, refs=[h["ref"] for h in self.holes])
        if TOP_SCREW_MODE != "below":
            self.add("screw_top", "screw_top", self.screw_shape(self.top_screw_l + SCREW_HEAD_EXTRA, True, "csk" if TOP_SCREW_MODE == "countersunk" else "button"),
                     "screw", [ts_locs[h["ref"]] for h in self.holes], refs=[h["ref"] for h in self.holes])
        self.add("screw_bottom", "screw_bottom", self.screw_shape(self.bot_screw_l + SCREW_HEAD_EXTRA, False, "csk" if BOTTOM_SCREW_MODE == "countersunk" else "button"),
                 "screw", bs_locs, refs=[h["ref"] for h in self.holes])

        # case, tape, feet
        self.case = self.build_case()
        self.add("case", "case", self.case, "case")
        # J1 stand-in: the body box only behind the wall, the shell's real rounded outline where it runs through the opening
        j1 = next(p for p in self.parts if p["name"] == "J1")
        s, u = self.usb_shell, self.usb
        y_wall = self.case_box[3] - CASE_WALL - CASE_GAP                  # the PCB edge side of the wall gap
        rear = Box(u["W"], y_wall - u["Y_in"], u["H"], align=(Align.CENTER, Align.MIN, Align.MAX)).moved(
            Location((u["X"], u["Y_in"], L["pcb_bot"])))
        front = extrude(RectangleRounded(s["W"], s["H"], s["R"]), amount=u["Y_mouth"] - u["Y_in"]).moved(
            Location(Plane(origin=(s["X"], u["Y_in"], s["Z"]), x_dir=(1, 0, 0), z_dir=(0, 1, 0))))
        j1["shape"] = rear + front
        if TAPE_T > 0:
            self.tape = self.build_tape()
            self.add("tape", "tape", self.tape, "tape")
        self.add("guide", "guide", self.build_guide(), "guide")
        self.case_left, self.case_right = self.split_case(self.case)
        if FOOT_H > 0:
            foot = Cylinder(FOOT_D / 2, FOOT_H, align=(Align.CENTER, Align.CENTER, Align.MAX))
            self.add("foot", "foot", foot, "foot", [Location((x, y, L["floor_bot"] + FOOT_RECESS)) for x, y in self.feet])
        W.add_parts(sys.modules[__name__], self)
        return self

    def _hex(self, h, rot):
        r = STANDOFF_AF / math.sqrt(3)
        return [(h["X"] + r * math.cos(math.radians(rot + 60 * i)), h["Y"] + r * math.sin(math.radians(rot + 60 * i)))
                for i in range(6)]

    def _upper_rot(self, h):
        """the upper stack is round (spacer OD 4.0, washer OD 4.5): no rotation; stores the plan-view clearance of the widest part (the washer)
        to the nearest switch bottom housing"""
        r = max(SPACER_OD, WASHER_OD if WASHER_T > 0 else 0.0) / 2
        h["standoff_clear_2d"] = min(_square_dist((h["X"], h["Y"]), k, SW_BOTTOM_W / 2) for k in self.keys
                                     if math.hypot(k["X"] - h["X"], k["Y"] - h["Y"]) < 20) - r
        return 0

    def part_outline(self, p):
        """plan-view envelope of a bottom part (CAD coords): its KiCad courtyard shrunk by COURTYARD_EXCESS, so it is
        the part body + pads rather than the courtyard with its keep-out margin"""
        pts = [self.xy(*q) for q in p["courtyard"][0]]
        if COURTYARD_EXCESS <= 0:
            return pts
        f = _off(Face(_poly_wire(pts)), -COURTYARD_EXCESS, kind=Kind.INTERSECTION)
        return [(v.X, v.Y) for v in f.outer_wire().vertices()] if False else _wire_pts(f.outer_wire())

    def _bottom_obstacles(self):
        """plan-view obstacles under the PCB: part courtyard polygons (CAD coords) and switch peg circles."""
        if hasattr(self, "_obst"):
            return self._obst
        polys = []
        for p in self.data["board"]["parts"]:
            if p["side"] != "B" or p["dnp"] or p["ref"] in W.REV_C_REFS + DROPPED_REFS:
                continue
            if p["courtyard"]:
                polys.append((p["ref"], self.part_outline(p)))
        pegs = []
        for k in self.keys:
            ca, sa = math.cos(math.radians(k["rot"])), math.sin(math.radians(k["rot"]))
            for px, py in self.peg_local:
                pegs.append(("peg " + k["ref"], (k["X"] + px * ca - py * sa, k["Y"] + px * sa + py * ca)))
        self._obst = (polys, pegs)
        return self._obst

    def lower_poly(self, h, rot):
        """plan-view outline of the lower standoff at hole h: the hex turned by rot, or the round one of STANDOFF_ROUND"""
        r = STANDOFF_ROUND.get(h["ref"])
        if r:
            return [(h["X"] + r / 2 * math.cos(math.radians(a)), h["Y"] + r / 2 * math.sin(math.radians(a))) for a in range(0, 360, 10)]
        return self._hex(h, rot)

    def lower_clearance(self, h, rot):
        """plan-view distance from the lower hex standoff to the nearest bottom part courtyard / switch peg (mm)"""
        hexp = self.lower_poly(h, rot)
        polys, pegs = self._bottom_obstacles()
        best = (1e9, None)
        for name, poly in h.get("pads", []):               # copper pads under the standoff's top face
            d = _poly_dist(hexp, poly)
            if d < best[0]:
                best = (d, "pad " + name)
        for ref, poly in polys:
            xs = [q[0] for q in poly]
            ys = [q[1] for q in poly]
            if min(xs) - 8 > h["X"] or max(xs) + 8 < h["X"] or min(ys) - 8 > h["Y"] or max(ys) + 8 < h["Y"]:
                continue
            d = _poly_dist(hexp, poly)
            if d < best[0]:
                best = (d, ref)
        for ref, c in pegs:
            if math.hypot(c[0] - h["X"], c[1] - h["Y"]) > 8:
                continue
            d = _poly_point_dist(hexp, c) - SW_PEG_D / 2
            if d < best[0]:
                best = (d, ref)
        return best

    def _lower_rot(self, h):
        best = None
        for rot in (0, 30):
            c = self.lower_clearance(h, rot)
            if best is None or c[0] > best[1][0] + 1e-9:
                best = (rot, c)
        h["lower_clear_2d"], h["lower_nearest"] = best[1]
        return best[0]

    # ---------- case ----------
    def outline_wire(self):
        """the case / plate outer outline from plate-outline.json (true arcs), in CAD coordinates"""
        co = self.data["case_outline"]
        ox, oy = co["origin"]
        P = lambda q: Vector(*self.xy(ox + q[0], oy + q[1]), 0)       # noqa: E731
        edges = []
        for e in co["edges"]:
            if e[0] == "line":
                edges.append(Edge.make_line(P(e[1]), P(e[2])))
            else:
                edges.append(Edge.make_three_point_arc(P(e[1]), P(e[2]), P(e[3])))
        assert abs(co["grow"] - (CASE_GAP + CASE_WALL)) < 1e-9, "plate-outline.json grow != CASE_GAP + CASE_WALL"
        assert abs(co["case_gap"] - CASE_GAP) < 1e-9 and abs(co["case_wall"] - CASE_WALL) < 1e-9
        return Wire(edges)

    def build_case(self):
        L = self.L
        self.outer_face = Face(self.outline_wire())
        bb = self.outer_face.bounding_box()
        self.case_box = (bb.min.X, bb.min.Y, bb.max.X, bb.max.Y)
        self.feet = self.place_feet()
        H = L["wall_top"] - L["floor_bot"]
        outer = extrude(self.outer_face, amount=H, dir=(0, 0, 1)).moved(Location((0, 0, L["floor_bot"])))
        outer = fillet(outer.faces().sort_by(Axis.Z)[0].edges(), CASE_BOTTOM_EDGE_R)
        self.cavity_face = _off(self.outer_face, -CASE_WALL)
        assert len(self.cavity_face.inner_wires()) == 0
        cavity = extrude(self.cavity_face, amount=H, dir=(0, 0, 1)).moved(Location((0, 0, L["floor_top"])))
        case = outer - cavity
        for h in self.holes:
            case -= Cylinder(BOSS_HOLE / 2, CASE_FLOOR_T + 2, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(
                Location((h["X"], h["Y"], L["floor_bot"] - 1)))
            if BOTTOM_SCREW_MODE == "countersunk":           # 90 deg countersink from the floor underside
                dep = (CSK_SINK_D - BOSS_HOLE) / 2
                case -= Cone(CSK_SINK_D / 2 + 0.2, BOSS_HOLE / 2, dep + 0.2, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(
                    Location((h["X"], h["Y"], L["floor_bot"] - 0.2)))
            elif BOTTOM_SCREW_MODE == "counterbore":          # flat counterbore, the head ends flush with the floor underside
                case -= Cylinder((SCREW_HEAD_D + 0.4) / 2, SCREW_HEAD_K + 1, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(
                    Location((h["X"], h["Y"], L["floor_bot"] - 1)))
        if FOOT_H > 0 and FOOT_RECESS > 0:                    # pad pockets in the floor underside
            for fx, fy in self.feet:
                case -= Cylinder(FOOT_D / 2 + 0.2, FOOT_RECESS + 1, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(
                    Location((fx, fy, L["floor_bot"] - 1)))
        # USB-C opening in the back wall: receptacle shell + clearance, centred on the connector, 45 degree lead-in
        u = self.usb
        yb = self.case_box[3]                                     # outer face of the back wall at the connector
        s = self.usb_shell                                       # the shell outline: the opening and the pocket are it, grown evenly
        W = USB_CUTOUT_W if USB_CUTOUT_W is not None else s["W"] + 2 * USB_CLEARANCE
        Hh = USB_CUTOUT_H if USB_CUTOUT_H is not None else s["H"] + 2 * USB_CLEARANCE
        cr = USB_CUTOUT_R if USB_CUTOUT_R is not None else min(s["R"] + USB_CLEARANCE, Hh / 2 - 0.01)
        pl = Plane(origin=(s["X"], yb, s["Z"]), x_dir=(1, 0, 0), z_dir=(0, -1, 0))        # normal into the case, local y = +Z
        depth = CASE_WALL + CASE_GAP + 1.0
        pocket_on = None not in (USB_POCKET_W, USB_POCKET_H, USB_POCKET_D)
        chamfer = 0.0 if pocket_on else USB_CHAMFER                 # the pocket is the lead-in; a chamfer would break through the 0.6 skin
        straight = extrude(RectangleRounded(W, Hh, cr), amount=depth + 1).moved(Location((0, 0, -1))).moved(Location(pl))
        e = 0.2                                             # start the lead-in outside the wall, no coplanar skin
        case -= straight
        if not pocket_on:
            lead = extrude(RectangleRounded(W + 2 * (chamfer + e), Hh + 2 * (chamfer + e), cr + chamfer + e),
                           amount=chamfer + e, taper=45).moved(Location((0, 0, -e))).moved(Location(pl))
            case -= lead
        self.usb_recess = None
        if pocket_on:                                         # plug pocket in the wall face, top anchored under the wall top
            if USB_POCKET_D == "flush":
                pd = min(yb - u["Y_mouth"] - USB_POCKET_FLUSH_GAP, CASE_WALL - USB_POCKET_SKIN)
            else:
                pd = USB_POCKET_D
            pw, px = USB_POCKET_W, u["X"]
            if USB_POCKET_CENTRED and not USB_POCKET_OPEN_BOTTOM:   # the shell outline grown evenly: same shape as the port
                top = L["wall_top"] - USB_POCKET_SKIN - (s["Z"] + s["H"] / 2)
                room = min(top, (s["Z"] - s["H"] / 2) - (L["floor_bot"] + USB_POCKET_SKIN))
                bord = room if USB_POCKET_BORDER is None else min(USB_POCKET_BORDER, top)
                z0, z1 = s["Z"] - s["H"] / 2 - bord, s["Z"] + s["H"] / 2 + bord
                open_bottom = z0 < L["floor_bot"] + USB_POCKET_SKIN - 1e-6        # breaks out through the case bottom
                pw, px = s["W"] + 2 * bord, s["X"]
            else:
                z1 = L["wall_top"] - USB_POCKET_SKIN
                z0 = L["floor_bot"] - 1.0 if USB_POCKET_OPEN_BOTTOM else z1 - USB_POCKET_H
                open_bottom = USB_POCKET_OPEN_BOTTOM
            # rounded pocket: a rounded rectangle (not a sharp box) extruded out through the wall face; when it runs out
            # through the floor underside the bottom corners are simply cut off by the floor
            if USB_POCKET_CENTRED and not USB_POCKET_OPEN_BOTTOM:
                rr = min(s["R"] + bord, (z1 - z0) / 2 - 0.01)
            else:
                rr = min(USB_POCKET_R, (z1 - z0) / 2 - 0.05, pw / 2 - 0.05)
            ppl = Plane(origin=(px, yb - pd, (z0 + z1) / 2), x_dir=(1, 0, 0), z_dir=(0, 1, 0))
            case -= extrude(RectangleRounded(pw, z1 - z0, rr), amount=pd + 1.0).moved(Location(ppl))
            if USB_POCKET_RIM > 0:
                rim = [e for e in case.edges().filter_by_position(Axis.Y, yb - 0.02, yb + 0.02)
                       if abs(e.center().X - px) < pw / 2 + 0.1 and z0 - 0.1 < e.center().Z < z1 + 0.1
                       and not (abs(e.center().X - px) < W / 2 + 0.1 and abs(e.center().Z - s["Z"]) < Hh / 2 + 0.1 and e.length < 1e-6)]
                rim = [e for e in rim if e.bounding_box().size.X < pw + 0.3 and e.bounding_box().size.Z < (z1 - z0) + 0.3]
                try:
                    case = fillet(rim, USB_POCKET_RIM)
                except Exception as ex:            # never fail the build over a cosmetic fillet; check.py reports it
                    print("USB pocket rim fillet skipped:", ex)
            self.usb_recess = dict(X=px, W=pw, D=pd, R=rr, z0=z0, z1=z1, y_floor=yb - pd, open_bottom=open_bottom)
            self.usb_funnel = None
            if USB_FUNNEL:
                gs, gd, fd = USB_FUNNEL
                fd = min(fd, pd - 0.05)

                def sect(depth, w, h, r, zc):
                    pl = Plane(origin=(px, yb - depth, zc), x_dir=(1, 0, 0), z_dir=(0, 1, 0))
                    return RectangleRounded(w, h, min(r, h / 2 - 0.01, w / 2 - 0.01)).faces()[0].outer_wire().moved(Location(pl))
                w_face = sect(0.0, pw + 2 * gs, (z1 - z0) + gd, rr + gs, (z0 - gd + z1) / 2)
                w_deep = sect(fd, pw, z1 - z0, rr, (z0 + z1) / 2)
                fun = Solid.make_loft([w_face, w_deep], True)
                fun += extrude(Face(w_face), amount=1.0, dir=(0, 1, 0))
                case -= fun
                self.usb_funnel = dict(X=px, W=pw + 2 * gs, z0=z0 - gd, z1=z1, depth=fd)
        self.usb_pocket = None
        if self.pocket_z is not None:                         # floor pocket under the receptacle, same floor level as the opening
            s = self.usb_shell                                # the real shell may reach a hair lower than the box stand-in
            self.pocket_z = min(self.pocket_z, s["Z"] - s["H"] / 2 - BOTTOM_CLEARANCE_MIN)
            px0, px1 = u["X"] - u["W"] / 2 - USB_POCKET_MARGIN, u["X"] + u["W"] / 2 + USB_POCKET_MARGIN
            py0, py1 = u["Y_in"] - USB_POCKET_MARGIN, yb - CASE_WALL
            dz = L["floor_top"] - self.pocket_z + 0.5
            case -= Box(px1 - px0, py1 - py0, dz, align=(Align.MIN, Align.MIN, Align.MIN)).moved(Location((px0, py0, self.pocket_z)))
            self.usb_pocket = dict(x0=px0, x1=px1, y0=py0, y1=py1, z=self.pocket_z)
        case = W_.case_features(sys.modules[__name__], self, case)
        self.usb_cut = dict(X=s["X"], Z=s["Z"], W=W, H=Hh, R=cr, chamfer=chamfer, y_outer=yb, shell=s,
                            half_x=max(W / 2 + chamfer, self.usb_recess["W"] / 2 if self.usb_recess else 0.0),
                            W_auto=s["W"] + 2 * USB_CLEARANCE, H_auto=s["H"] + 2 * USB_CLEARANCE,
                            fixed=USB_CUTOUT_W is not None or USB_CUTOUT_H is not None)
        return case

    def build_tape(self):
        L = self.L
        a = _off(self.outer_face, -TAPE_INSET, kind=Kind.ARC)
        b = _off(self.outer_face, -(CASE_WALL - TAPE_INSET), kind=Kind.ARC)
        t = extrude(a, amount=TAPE_T, dir=(0, 0, 1)) - extrude(b, amount=TAPE_T, dir=(0, 0, 1))
        return t.moved(Location((0, 0, L["wall_top"])))

    def build_guide(self):
        """the white line printed on the underside of the plate at the inner face of the case wall (plate.py writes it as
        silk): a 0.2 mm wide, 0.03 mm thick ring, so it shows where the wall lands and where to aim the glue"""
        L = self.L
        a = _off(self.outer_face, -(CASE_WALL - GUIDE_W / 2), kind=Kind.ARC)
        b = _off(self.outer_face, -(CASE_WALL + GUIDE_W / 2), kind=Kind.ARC)
        g = extrude(a, amount=GUIDE_T, dir=(0, 0, 1)) - extrude(b, amount=GUIDE_T, dir=(0, 0, 1))
        return g.moved(Location((0, 0, L["plate_bot"] - GUIDE_T)))

    def choose_split(self):
        """X of the lap joint plane: closest to the board centre where [s, s + lap] clears every post and the USB opening"""
        if SPLIT_X_OFFSET is not None:
            return self.BW / 2 + SPLIT_X_OFFSET
        u = self.usb_cut
        lap = SPLIT_LAP + SPLIT_FIT_GAP
        x0, x1 = self.case_box[0], self.case_box[2]
        c = self.BW / 2
        for k in range(0, 4000):
            for sg in (1, -1):
                s = c + sg * k * 0.1
                if s < x0 + 20 or s + lap > x1 - 20:
                    continue
                if all(not (s - SPLIT_POST_CLEAR < h["X"] < s + lap + SPLIT_POST_CLEAR) for h in self.holes) and \
                   all(not (s - SPLIT_USB_CLEAR < b and a < s + lap + SPLIT_USB_CLEAR)
                       for a, b in [(u["X"] - u["half_x"], u["X"] + u["half_x"])] + W.keep_out_spans(sys.modules[__name__], self)):
                    return round(s, 1)
        raise RuntimeError("no clear split plane")

    def split_regions(self, gap):
        L = self.L
        cx0, cy0, cx1, cy1 = self.case_box
        s = self.split_x
        zl, zh = L["floor_bot"] - 5, L["wall_top"] + 5
        yl, yh = cy0 - 5, cy1 + 5

        def box(x0, x1, y0, y1, z0, z1):
            return Box(x1 - x0, y1 - y0, z1 - z0, align=(Align.MIN, Align.MIN, Align.MIN)).moved(Location((x0, y0, z0)))
        g = gap
        reg = box(cx0 - 5, s + g, yl, yh, zl, zh)
        # lap: lower half of the floor ...
        reg += box(s, s + SPLIT_LAP + g, yl, yh, zl, L["floor_bot"] + CASE_FLOOR_T / 2 + g)
        # ... and the outer half of the walls (a band that follows the outline)
        big = _off(self.outer_face, 5.0, kind=Kind.INTERSECTION)
        inner = _off(self.outer_face, -(CASE_WALL / 2 + g), kind=Kind.ARC)
        band = extrude(big, amount=zh - zl, dir=(0, 0, 1)).moved(Location((0, 0, zl))) - extrude(inner, amount=zh - zl, dir=(0, 0, 1)).moved(Location((0, 0, zl)))
        reg += band & box(s, s + SPLIT_LAP + g, yl, yh, zl, zh)
        return reg

    def split_case(self, case):
        self.split_x = self.choose_split()
        left = case & self.split_regions(0.0)
        right = case - self.split_regions(SPLIT_FIT_GAP)
        return left, right

    def place_feet(self):
        """six feet on a 3 x 2 grid over the case, each nudged to the nearest spot where the foot disc lies inside the
        outline (FOOT_MIN_EDGE) and clear of the bottom screw heads"""
        cx0, cy0, cx1, cy1 = self.case_box
        u = self.usb
        inside = _off(self.outer_face, -(FOOT_D / 2 + FOOT_MIN_EDGE), kind=Kind.ARC)
        out = []
        for fx in (0.17, 0.5, 0.83):
            for fy in (0.2, 0.8):
                tx, ty = cx0 + fx * (cx1 - cx0), cy0 + fy * (cy1 - cy0)
                best = None
                for ix in range(-40, 41):
                    for iy in range(-40, 41):
                        x, y = tx + ix * 1.5, ty + iy * 1.5
                        if not inside.is_inside(Vector(x, y, 0)):
                            continue
                        if any(math.hypot(x - h["X"], y - h["Y"]) < FOOT_D / 2 + max(SCREW_HEAD_D, CSK_SINK_D) / 2 + 1.0 for h in self.holes):
                            continue
                        if abs(x - u["X"]) < u["W"] / 2 + FOOT_D / 2 + 2 and y > u["Y_in"] - FOOT_D / 2 - 2:     # keep off the USB pocket
                            continue
                        if any(x0 - FOOT_D / 2 - 1 < x < x1 + FOOT_D / 2 + 1 and y0 - FOOT_D / 2 - 1 < y < y1 + FOOT_D / 2 + 1
                               for x0, x1, y0, y1 in W.rx_slits(sys.modules[__name__], self)):          # keep off the latch slits
                            continue
                        if any(math.hypot(x - ox, y - oy) < FOOT_D + 5 for ox, oy in out):
                            continue
                        d = math.hypot(ix, iy)
                        if best is None or d < best[0]:
                            best = (d, x, y)
                assert best, "no place for a foot"
                out.append((best[1], best[2]))
        return out

    # ---------- helpers for exporters / checks ----------
    def instances(self, groups=None):
        """yield (instance name, group, located solid, color, ref, prototype dict)"""
        for p in self.parts:
            if groups and p["group"] not in groups:
                continue
            if p["locs"] is None:
                yield p["name"], p["group"], p["shape"], p["color"], p.get("ref", p["name"]), p
            else:
                refs = p.get("refs") or [str(i) for i in range(len(p["locs"]))]
                base = p["group"] if p["group"] in ("part", "standoff", "spacer") else p["name"]
                for loc, r in zip(p["locs"], refs):
                    yield "%s %s" % (base, r), p["group"], p["shape"].moved(loc), p["color"], r, p

    def summary(self):
        L = self.L
        cx0, cy0, cx1, cy1 = self.case_box
        return dict(levels=L, floor_gap=self.floor_gap, tallest_bottom=self.tallest,
                    case_size=(cx1 - cx0, cy1 - cy0, L["wall_top"] - L["floor_bot"]),
                    board=(self.BW, self.BH), bot_screw_l=self.bot_screw_l,
                    split_x=self.split_x, usb=self.usb, usb_cut=self.usb_cut, usb_tails=getattr(self, "usb_tails", None),
                    switches_not_turned=sorted(k["id"] for k in self.keys if not k["turn"]),
                    overall_height=L["cap_top"] - L["foot_bot"], height_no_feet=L["cap_top"] - L["floor_bot"],
                    overall_height_before=sum(v for n, v in stack_items(BASELINE["STANDOFF_LOW_H"], BASELINE["CASE_FLOOR_T"],
                                                                        BASELINE["FOOT_H"], BASELINE["FOOT_RECESS"])),
                    enclosure_height=L["plate_top"] - L["foot_bot"], top_screw_l=self.top_screw_l,
                    modes=dict(top=TOP_SCREW_MODE, bottom=BOTTOM_SCREW_MODE, pocket_z=self.pocket_z))


BASELINE = dict(STANDOFF_LOW_H=4.0, FOOT_H=2.0, FOOT_RECESS=0.0, CASE_FLOOR_T=1.6,
                top="button (ISO 7380, 1.1 proud)", bottom="button (1.1 below the floor)")   # the design before the flush / thin options


def stack_items(standoff=None, floor=None, foot=None, recess=None):
    """every contributor to the overall thickness, cap top to the underside of the feet (mm); defaults = current parameters"""
    standoff = STANDOFF_LOW_H if standoff is None else standoff
    floor = CASE_FLOOR_T if floor is None else floor
    foot = FOOT_H if foot is None else foot
    recess = FOOT_RECESS if recess is None else recess
    return [("keycap F5 (skirt to top)", CAP_H), ("cap seat above the housing (stem exposed, bottom-out margin)", SW_CAP_SEAT),
            ("switch housing above the plate", SW_ABOVE_PLATE), ("plate", PLATE_T),
            ("upper spacer zone (plate underside to PCB top)", STANDOFF_HEIGHT), ("PCB", PCB_T),
            ("lower standoff (PCB bottom to floor top)", standoff), ("case floor", floor),
            ("feet below the floor", max(foot - recess, 0.0))]


def _wire_pts(w):
    """ordered corner points of a polygonal wire"""
    pts = []
    for e in w.order_edges() if hasattr(w, "order_edges") else w.edges():
        pts.append((e.start_point().X, e.start_point().Y))
    return pts


def _off(face, amount, kind=Kind.ARC):
    """planar offset of a face as a Face (build123d returns a Sketch)"""
    r = offset(face, amount, kind=kind)
    fs = r.faces()
    assert len(fs) == 1, "offset %.2f made %d faces" % (amount, len(fs))
    return fs[0]


def _poly_wire(pts):
    from build123d import Wire, Edge
    pts = [Vector(x, y, 0) for x, y in pts]
    if (pts[0] - pts[-1]).length < 1e-9:
        pts = pts[:-1]
    return Wire([Edge.make_line(pts[i], pts[(i + 1) % len(pts)]) for i in range(len(pts))])


def _square_dist(p, k, half):
    """plan-view distance from point p to the (rotated) square of half-width `half` round key k"""
    a = math.radians(k["rot"])
    dx, dy = p[0] - k["X"], p[1] - k["Y"]
    lx, ly = dx * math.cos(a) + dy * math.sin(a), -dx * math.sin(a) + dy * math.cos(a)
    ox, oy = abs(lx) - half, abs(ly) - half
    if ox <= 0 and oy <= 0:
        return max(ox, oy)
    return math.hypot(max(ox, 0), max(oy, 0))


def _poly_point_dist(poly, p):
    """distance from point p to the polygon (0 inside)"""
    inside = False
    n = len(poly)
    d = 1e9
    for i in range(n):
        a, b = poly[i], poly[(i + 1) % n]
        if (a[1] > p[1]) != (b[1] > p[1]) and p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]:
            inside = not inside
        d = min(d, _seg_dist(p, a, b))
    return 0.0 if inside else d


def _seg_dist(p, a, b):
    dx, dy = b[0] - a[0], b[1] - a[1]
    t = max(0.0, min(1.0, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy))) if dx or dy else 0.0
    return math.hypot(p[0] - a[0] - t * dx, p[1] - a[1] - t * dy)


def _poly_dist(P, Q):
    """distance between two simple polygons (0 if they overlap)"""
    if any(_poly_point_dist(Q, p) == 0 for p in P) or any(_poly_point_dist(P, q) == 0 for q in Q):
        return 0.0
    d = 1e9
    for A, B in ((P, Q), (Q, P)):
        for p in A:
            for i in range(len(B)):
                d = min(d, _seg_dist(p, B[i], B[(i + 1) % len(B)]))
    return d
